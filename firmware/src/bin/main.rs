//! Firmware entry point: hardware bring-up for the ESP32 Cheap Yellow Display.

#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use core::cell::RefCell;
use cyd_drivers::{
    aht21::Aht21,
    ens160::{self, Ens160, OpMode},
    ili9341::{Config as PanelConfig, Ili9341},
    xpt2046::{Calibration, Xpt2046},
};
use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_10X20},
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle},
    text::Text,
};
use embedded_hal_bus::{i2c::RefCellDevice, spi::ExclusiveDevice};
use esp_backtrace as _;
use esp_hal::{
    clock::CpuClock,
    delay::Delay,
    gpio::{Input, InputConfig, Level, Output, OutputConfig},
    i2c::master::{Config as I2cConfig, I2c},
    spi::{
        Mode,
        master::{Config as SpiConfig, Spi},
    },
    time::Rate,
    timer::timg::TimerGroup,
    uart::{Config as UartConfig, Uart},
};
use log::info;

extern crate alloc;

esp_bootloader_esp_idf::esp_app_desc!();

/// Display write clock; reads need a much slower clock (ILI9341 limit ~6.6 MHz).
const SPI_WRITE: Rate = Rate::from_mhz(40);
const SPI_READ: Rate = Rate::from_mhz(6);

#[allow(
    clippy::large_stack_frames,
    reason = "it's not unusual to allocate larger buffers etc. in main"
)]
#[esp_rtos::main]
async fn main(_spawner: Spawner) -> ! {
    esp_println::logger::init_logger_from_env();
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 98768);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    // Display on SPI2 (HSPI, native pins 12/13/14), backlight on GPIO21.
    let spi = Spi::new(
        peripherals.SPI2,
        SpiConfig::default()
            .with_frequency(SPI_WRITE)
            .with_mode(Mode::_0),
    )
    .expect("display SPI")
    .with_sck(peripherals.GPIO14)
    .with_mosi(peripherals.GPIO13)
    .with_miso(peripherals.GPIO12);
    let cs = Output::new(peripherals.GPIO15, Level::High, OutputConfig::default());
    let dc = Output::new(peripherals.GPIO2, Level::High, OutputConfig::default());
    let _backlight = Output::new(peripherals.GPIO21, Level::High, OutputConfig::default());

    let mut lcd = Ili9341::new(spi, cs, dc, PanelConfig::cyd_landscape());
    lcd.init(&mut Delay::new()).expect("display init");
    draw_test_pattern(&mut lcd);
    info!("Display ready");

    // Sensors on I2C0 (CN1: SDA 22, SCL 27), shared by both drivers.
    let i2c = I2c::new(
        peripherals.I2C0,
        I2cConfig::default().with_frequency(Rate::from_khz(100)),
    )
    .expect("I2C0")
    .with_sda(peripherals.GPIO22)
    .with_scl(peripherals.GPIO27);
    let bus = RefCell::new(i2c);
    let mut delay = Delay::new();
    let mut aht = match Aht21::new(RefCellDevice::new(&bus), &mut delay) {
        Ok(a) => Some(a),
        Err((_, e)) => {
            info!("AHT21: {e:?}");
            None
        }
    };
    let mut ens = [ens160::ADDRESS_LOW, ens160::ADDRESS_HIGH]
        .into_iter()
        .find_map(|a| Ens160::probe(RefCellDevice::new(&bus), a).ok());
    if let Some(e) = ens.as_mut() {
        info!("ENS160 at {:#04x}", e.address());
        let _ = e.set_mode(OpMode::Standard);
    }

    // Touch on SPI3 (VSPI): CLK 25, MOSI 32, MISO 39, CS 33, IRQ 36.
    let touch_spi = Spi::new(
        peripherals.SPI3,
        SpiConfig::default()
            .with_frequency(Rate::from_mhz(2))
            .with_mode(Mode::_0),
    )
    .expect("touch SPI")
    .with_sck(peripherals.GPIO25)
    .with_mosi(peripherals.GPIO32)
    .with_miso(peripherals.GPIO39);
    let touch_cs = Output::new(peripherals.GPIO33, Level::High, OutputConfig::default());
    let _touch_irq = Input::new(peripherals.GPIO36, InputConfig::default());
    let mut touch = Xpt2046::new(
        ExclusiveDevice::new_no_delay(touch_spi, touch_cs).expect("touch CS"),
        Calibration::cyd_landscape(),
    );

    let mut uart = Uart::new(
        peripherals.UART0,
        UartConfig::default().with_baudrate(115_200),
    )
    .expect("UART0")
    .with_rx(peripherals.GPIO3)
    .with_tx(peripherals.GPIO1);

    let mut ticks: u32 = 0;
    loop {
        if let Ok(Some((x, y))) = touch.read() {
            info!("touch {x},{y}");
        }
        if ticks.is_multiple_of(250) {
            if let Some(a) = aht.as_mut() {
                info!("AHT21 frame {:02x?}", a.measure_raw(&mut delay));
            }
            if let Some(e) = ens.as_mut() {
                info!(
                    "ENS160 status {:02x?} data {:?}",
                    e.status(),
                    e.measurement()
                );
            }
        }
        ticks = ticks.wrapping_add(1);
        let mut cmd = [0u8; 1];
        while uart.read_ready() {
            if uart.read(&mut cmd).is_ok() && cmd[0] == b's' {
                send_screenshot(&mut lcd, &mut uart);
            }
        }
        Timer::after(Duration::from_millis(20)).await;
    }
}

fn draw_test_pattern<D: DrawTarget<Color = Rgb565>>(d: &mut D) {
    let _ = d.clear(Rgb565::BLACK);
    let colors = [
        Rgb565::RED,
        Rgb565::GREEN,
        Rgb565::BLUE,
        Rgb565::YELLOW,
        Rgb565::CYAN,
    ];
    for (i, c) in colors.iter().enumerate() {
        let _ = Rectangle::new(Point::new(10 + 60 * i as i32, 150), Size::new(50, 50))
            .into_styled(PrimitiveStyle::with_fill(*c))
            .draw(d);
    }
    let style = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);
    let _ = Text::new("cyd-air-dashboard-rs", Point::new(10, 40), style).draw(d);
    let _ = Text::new("ILI9341 driver, Rust", Point::new(10, 70), style).draw(d);
}

#[allow(
    clippy::large_stack_frames,
    reason = "one row of pixels, only while a screenshot is sent"
)]
/// Streams the frame memory as "SCREENSHOT <w> <h>\n" followed by RGB565
/// big-endian pixels, one row at a time (same format as tools/screenshot.py).
fn send_screenshot(
    lcd: &mut Ili9341<Spi<'static, esp_hal::Blocking>, Output<'static>, Output<'static>>,
    uart: &mut Uart<'static, esp_hal::Blocking>,
) {
    let _ = lcd.bus_mut().apply_config(
        &SpiConfig::default()
            .with_frequency(SPI_READ)
            .with_mode(Mode::_0),
    );
    let _ = uart.write(b"SCREENSHOT 320 240\n");
    let mut row = [Rgb565::BLACK; 320];
    let mut bytes = [0u8; 640];
    for y in 0..240 {
        let area = Rectangle::new(Point::new(0, y), Size::new(320, 1));
        let n = lcd.read_rect(&area, &mut row).unwrap_or(0);
        for (i, px) in row.iter().take(n).enumerate() {
            let raw = embedded_graphics::pixelcolor::raw::RawU16::from(*px)
                .into_inner()
                .to_be_bytes();
            bytes[2 * i] = raw[0];
            bytes[2 * i + 1] = raw[1];
        }
        let mut sent = 0;
        while sent < bytes.len() {
            sent += uart.write(&bytes[sent..]).unwrap_or(0);
        }
    }
    let _ = uart.flush();
    let _ = uart.write(b"\nSCREENSHOT END\n");
    let _ = lcd.bus_mut().apply_config(
        &SpiConfig::default()
            .with_frequency(SPI_WRITE)
            .with_mode(Mode::_0),
    );
}
