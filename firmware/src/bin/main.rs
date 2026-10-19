//! Firmware entry point: brings up the hardware of the ESP32 Cheap Yellow
//! Display and starts one task per device.

#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use cyd_air_dashboard::{
    buzzer, captive, display,
    display::{Hardware, SPI_WRITE},
    online, sensors, settings,
    web::{self, Side},
    wifi,
};
use cyd_drivers::{
    ili9341::{Config as PanelConfig, Ili9341},
    xpt2046::{Calibration, Xpt2046},
};
use cyd_ui::theme;
use embassy_executor::Spawner;
use embassy_net::{Ipv4Address, Ipv4Cidr, StackResources, StaticConfigV4};
use embedded_graphics::prelude::*;
use embedded_hal_bus::spi::ExclusiveDevice;
use esp_backtrace as _;
use esp_hal::{
    clock::CpuClock,
    delay::Delay,
    gpio::{DriveMode, Level, Output, OutputConfig},
    i2c::master::{Config as I2cConfig, I2c},
    ledc::{
        LSGlobalClkSource, Ledc, LowSpeed,
        channel::{self, ChannelIFace},
        timer::{self, Timer, TimerIFace},
    },
    rng::Rng,
    spi::{
        Mode,
        master::{Config as SpiConfig, Spi},
    },
    time::Rate,
    timer::timg::TimerGroup,
    uart::{Config as UartConfig, Uart},
};
use esp_radio::wifi::Interface;
use esp_storage::FlashStorage;
use log::info;
use static_cell::StaticCell;

extern crate alloc;

esp_bootloader_esp_idf::esp_app_desc!();

static BACKLIGHT_TIMER: StaticCell<Timer<'static, LowSpeed>> = StaticCell::new();
static BUZZER_TIMER: StaticCell<Timer<'static, LowSpeed>> = StaticCell::new();
/// Home network sockets: DHCP, DNS, one outgoing request, the settings page.
static HOME_RESOURCES: StaticCell<StackResources<6>> = StaticCell::new();
/// Hotspot sockets: DHCP server, DNS server, the settings page.
static HOTSPOT_RESOURCES: StaticCell<StackResources<5>> = StaticCell::new();

#[allow(
    clippy::large_stack_frames,
    reason = "it's not unusual to allocate larger buffers etc. in main"
)]
#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    esp_println::logger::init_logger_from_env();
    // 80 MHz is plenty for the dashboard and leaves headroom on a USB
    // supply: at 240 MHz the radio's first full calibration cut the power
    // and the board restarted over and over. Less heat for the AHT21, too.
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::_80MHz));
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 98768);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    info!("cyd-air-dashboard {}", env!("CARGO_PKG_VERSION"));

    // PWM: backlight on GPIO21 (dimmable), passive buzzer on GPIO26.
    let mut ledc = Ledc::new(peripherals.LEDC);
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
    let pwm_timer = |number, frequency| {
        let mut t = ledc.timer::<LowSpeed>(number);
        t.configure(timer::config::Config {
            duty: timer::config::Duty::Duty10Bit,
            clock_source: timer::LSClockSource::APBClk,
            frequency,
        })
        .expect("LEDC timer");
        t
    };
    let backlight_timer = BACKLIGHT_TIMER.init(pwm_timer(timer::Number::Timer0, Rate::from_khz(5)));
    let buzzer_timer = BUZZER_TIMER.init(pwm_timer(timer::Number::Timer1, Rate::from_hz(2000)));
    let mut backlight = ledc.channel(channel::Number::Channel0, peripherals.GPIO21);
    backlight
        .configure(channel::config::Config {
            timer: backlight_timer,
            duty_pct: 0,
            drive_mode: DriveMode::PushPull,
        })
        .expect("backlight PWM");
    let mut beeper = ledc.channel(channel::Number::Channel1, peripherals.GPIO26);
    beeper
        .configure(channel::config::Config {
            timer: buzzer_timer,
            duty_pct: 0,
            drive_mode: DriveMode::PushPull,
        })
        .expect("buzzer PWM");

    // Settings from flash, then the radio while backlight, display and gas
    // sensor still draw nothing.
    settings::load(FlashStorage::new(peripherals.FLASH));
    let radio = wifi::start_radio(peripherals.WIFI);

    // Display on SPI2 (HSPI pins 12/13/14). The backlight stays dark until
    // the panel shows the background, so nothing flashes at boot.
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
    let mut lcd = Ili9341::new(spi, cs, dc, PanelConfig::cyd_landscape());
    lcd.init(&mut Delay::new()).expect("display init");
    let _ = lcd.clear(theme::BG);

    // Touch on SPI3 (VSPI): CLK 25, MOSI 32, MISO 39, CS 33.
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
    let touch = Xpt2046::new(
        ExclusiveDevice::new_no_delay(touch_spi, touch_cs).expect("touch CS"),
        Calibration::cyd_landscape(),
    );

    let uart = Uart::new(
        peripherals.UART0,
        UartConfig::default().with_baudrate(115_200),
    )
    .expect("UART0")
    .with_rx(peripherals.GPIO3)
    .with_tx(peripherals.GPIO1);

    // Sensors on I2C0 (connector CN1: SDA 22, SCL 27).
    let i2c = I2c::new(
        peripherals.I2C0,
        I2cConfig::default().with_frequency(Rate::from_khz(100)),
    )
    .expect("I2C0")
    .with_sda(peripherals.GPIO22)
    .with_scl(peripherals.GPIO27);

    spawner.spawn(sensors::run(i2c).expect("sensor task"));
    spawner.spawn(buzzer::run(beeper).expect("buzzer task"));
    spawner.spawn(
        display::run(Hardware {
            lcd,
            touch,
            backlight,
            uart,
        })
        .expect("display task"),
    );

    // Two IP stacks: the station in the home network (DHCP), and the setup
    // hotspot with a fixed address. Both serve the settings page.
    let rng = Rng::new();
    let seed = || u64::from(rng.random()) << 32 | u64::from(rng.random());
    let (home, home_runner) = embassy_net::new(
        Interface::station(),
        embassy_net::Config::dhcpv4(Default::default()),
        HOME_RESOURCES.init(StackResources::new()),
        seed(),
    );
    let hotspot_if = Interface::access_point();
    let hotspot_name = wifi::hotspot_name(hotspot_if.mac_address());
    let [a, b, c, d] = wifi::HOTSPOT_IP;
    let (hotspot, hotspot_runner) = embassy_net::new(
        hotspot_if,
        embassy_net::Config::ipv4_static(StaticConfigV4 {
            address: Ipv4Cidr::new(Ipv4Address::new(a, b, c, d), 24),
            gateway: None,
            dns_servers: Default::default(),
        }),
        HOTSPOT_RESOURCES.init(StackResources::new()),
        seed(),
    );
    if let Some(controller) = radio {
        spawner.spawn(wifi::connection(controller, hotspot_name).expect("WiFi task"));
    }
    spawner.spawn(wifi::stack(home_runner).expect("network stack task"));
    spawner.spawn(wifi::stack(hotspot_runner).expect("hotspot stack task"));
    spawner.spawn(online::run(home).expect("network jobs task"));
    for _ in 0..web::LISTENERS {
        spawner.spawn(web::serve(home, Side::Home).expect("settings page task"));
        spawner.spawn(web::serve(hotspot, Side::Hotspot).expect("hotspot settings page task"));
    }
    spawner.spawn(captive::dhcp(hotspot).expect("DHCP server task"));
    spawner.spawn(captive::dns(hotspot).expect("DNS server task"));

    loop {
        embassy_time::Timer::after(embassy_time::Duration::from_secs(3600)).await;
    }
}
