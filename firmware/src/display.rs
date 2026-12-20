//! Display, touch, backlight and the serial screenshot.
//!
//! Tap: next screen (or wake the display). Hold for 2 s: backlight off/on.
//! Sensors keep running while the backlight is off; only a tap or a hold
//! switches it back on.
//!
//! While someone logs in to the settings, the login screen with its code (or,
//! for 2 minutes after the lock started, the lock notice) is up and the
//! backlight is on, whatever it was before; touch is ignored, also a press
//! that began then and is still held afterwards, and afterwards the screen
//! and the backlight are as they were.

use crate::{
    clock, config,
    online::{INTERNET, WEATHER, WeatherState},
    settings,
    state::{AUTH, READINGS, SOUND, Sound},
    wifi,
};
use core::fmt::Write as _;
use cyd_core::{air, auth::VisibleLogin};
use cyd_drivers::{ili9341::Ili9341, xpt2046::Xpt2046};
use cyd_ui::{
    input::{Gesture, TouchTracker},
    screens::Dashboard,
    view::{
        Connection, DeviceInfo, Forecast, LoginCode, LoginScreen, Screen, SetupInfo, SunEvent,
        View, Weather, WeatherReason,
    },
};
use embassy_time::{Instant, Timer};
use embedded_graphics::{
    pixelcolor::{Rgb565, raw::RawU16},
    prelude::*,
    primitives::Rectangle,
};
use embedded_hal_bus::spi::{ExclusiveDevice, NoDelay};
use esp_hal::{
    Blocking,
    gpio::Output,
    ledc::{
        LowSpeed,
        channel::{Channel, ChannelIFace},
    },
    spi::{
        Mode,
        master::{Config as SpiConfig, Spi},
    },
    time::Rate,
    uart::Uart,
};
use heapless::{String, Vec};
use log::{info, warn};

/// Panel write clock; reads need a much slower one (ILI9341 limit ~6.6 MHz).
pub const SPI_WRITE: Rate = Rate::from_mhz(40);
const SPI_READ: Rate = Rate::from_mhz(6);
/// Lowest backlight (percent) while the login screen is up, by day and at
/// night (the night level may be 0): the code has to be readable.
const LOGIN_MIN_BRIGHTNESS: u8 = 20;

/// The panel on SPI2.
pub type Lcd = Ili9341<Spi<'static, Blocking>, Output<'static>, Output<'static>>;
/// The touch controller on SPI3.
pub type Touch = Xpt2046<ExclusiveDevice<Spi<'static, Blocking>, Output<'static>, NoDelay>>;

/// Hardware owned by the display task.
pub struct Hardware {
    /// Panel, already initialised.
    pub lcd: Lcd,
    /// Touch controller.
    pub touch: Touch,
    /// Backlight PWM on GPIO21.
    pub backlight: Channel<'static, LowSpeed>,
    /// UART0: `s` sends a screenshot, `n` shows the next screen.
    pub uart: Uart<'static, Blocking>,
}

/// Draws the dashboard and handles touch forever.
#[embassy_executor::task]
pub async fn run(mut hw: Hardware) {
    let mut dash = Dashboard::new();
    let mut tracker = TouchTracker::new();
    let mut screen = Screen::Overview;
    let mut lit = true;
    let mut was_logging_in = false;
    let mut next_frame = Instant::now();
    info!("Dashboard ready: tap for the next screen, hold 2 s to switch the display off");

    loop {
        let now = Instant::now();
        let pressed = matches!(hw.touch.read(), Ok(Some(_)));
        let mut redraw = false;
        let login = AUTH.get().visible_login(now.as_millis()).map(|v| match v {
            VisibleLogin::Code { code, seconds_left } => {
                LoginScreen::Code(LoginCode { code, seconds_left })
            }
            VisibleLogin::Locked { minutes_left } => LoginScreen::Locked { minutes_left },
        });
        // The code appears (or goes) at once, not with the next frame.
        redraw |= login.is_some() != was_logging_in;
        was_logging_in = login.is_some();
        // A touch does not dismiss the login screen, and a press that began
        // during it must not act afterwards: it must not change what is
        // restored.
        let gesture = tracker.update_unless(pressed, now.as_millis(), login.is_some());
        if let Some(g) = gesture {
            info!("Touch: {g:?}");
        }
        match gesture {
            Some(Gesture::Tap) if lit => {
                screen = screen.next();
                redraw = true;
                click();
            }
            Some(Gesture::Tap) => {
                lit = true;
                click();
            }
            Some(Gesture::LongPress) => {
                lit = !lit;
                click();
            }
            None => {}
        }
        match serial_command(&mut hw.uart) {
            Some(b's') => send_screenshot(&mut hw.lcd, &mut hw.uart),
            Some(b'n') => {
                screen = screen.next();
                redraw = true;
            }
            _ => {}
        }

        let (quiet_from, quiet_to, day, night_level) =
            settings::with(|s| (s.quiet_from, s.quiet_to, s.brightness, s.night_brightness));
        let hour = clock::local_now().map(|t| t.hour);
        let night = air::is_quiet_hour(hour, quiet_from, quiet_to);
        let duty = match (lit || login.is_some(), night) {
            (false, _) => 0,
            (true, true) => night_level,
            (true, false) => day,
        };
        let duty = if login.is_some() {
            duty.max(LOGIN_MIN_BRIGHTNESS)
        } else {
            duty
        };
        let _ = hw.backlight.set_duty(duty);

        // Keep drawing while dark: only changed regions go out, and the
        // screen is current the moment the light comes back.
        if redraw || now >= next_frame {
            if let Err(e) = dash.render(&mut hw.lcd, &view(screen, login)) {
                warn!("display: {e:?}");
            }
            next_frame = now + config::FRAME_INTERVAL;
        }
        Timer::after(config::TOUCH_POLL).await;
    }
}

fn click() {
    if settings::with(|s| s.touch_click) {
        SOUND.signal(Sound::Click);
    }
}

/// Builds what the screen shows from the shared state.
fn view(screen: Screen, login: Option<LoginScreen>) -> View {
    let r = READINGS.get();
    let link = wifi::LINK.get();
    let w = WEATHER.get();
    View {
        lang: settings::with(|s| s.lang),
        screen,
        clock: clock::local_now(),
        connection: match (link, INTERNET.get()) {
            (false, _) => Connection::Offline,
            (true, Some(false)) => Connection::Degraded,
            (true, _) => Connection::Online,
        },
        climate: r.climate,
        air: r.air,
        weather: weather(&w, link),
        city: w.city,
        device: device(),
        setup: setup(),
        login,
    }
}

/// Address of the settings page, the WiFi connection and, while the
/// fallback hotspot is open, how to join it.
fn device() -> DeviceInfo {
    let mut url = String::new();
    if let Some([a, b, c, d]) = wifi::ADDRESS.get() {
        let _ = write!(url, "http://{a}.{b}.{c}.{d}/");
    }
    let signal = wifi::SIGNAL.get();
    DeviceInfo {
        url,
        network: signal
            .as_ref()
            .map(|(ssid, _)| ssid.clone())
            .unwrap_or_default(),
        rssi: signal.map(|(_, rssi)| rssi),
        version: env!("CARGO_PKG_VERSION"),
        hotspot: hotspot(),
    }
}

/// The open hotspot with its address.
fn hotspot() -> Option<SetupInfo> {
    let ssid = wifi::HOTSPOT.get().filter(|_| !wifi::LINK.get())?;
    let [a, b, c, d] = wifi::HOTSPOT_IP;
    let mut url = String::new();
    let _ = write!(url, "http://{a}.{b}.{c}.{d}/");
    Some(SetupInfo { ssid, url })
}

/// The full setup screen: first start, no network saved yet. With a saved
/// network that is out of reach the normal screens stay and the device
/// screen shows the hotspot.
fn setup() -> Option<SetupInfo> {
    if settings::with(|s| !s.networks.is_empty()) {
        return None;
    }
    hotspot()
}

/// Fresh weather, or why there is none and when the last data came in.
fn weather(w: &WeatherState, link: bool) -> Result<Weather, (WeatherReason, Option<(u8, u8)>)> {
    let tz = clock::zone();
    let fetched = w.current.as_ref().and_then(|(_, unix, _)| *unix).map(|t| {
        let l = tz.to_local(t);
        (l.hour, l.minute)
    });
    let Some((current, _, _)) = w
        .current
        .as_ref()
        .filter(|(_, _, at)| at.elapsed() < config::WEATHER_STALE)
    else {
        let reason = if settings::with(|s| s.owm_key.is_empty()) {
            WeatherReason::NoKey
        } else if !link {
            WeatherReason::NoWifi
        } else if w.bad_key {
            WeatherReason::BadKey
        } else if w.current.is_some() {
            WeatherReason::Stale
        } else if w.failed {
            WeatherReason::Failed
        } else {
            WeatherReason::Loading
        };
        return Err((reason, fetched));
    };
    let now = clock::unix_now();
    let sun = now.and_then(|now| {
        let (rise, t) = if now < current.sunrise {
            (true, current.sunrise)
        } else if now < current.sunset {
            (false, current.sunset)
        } else {
            (true, current.sunrise + 24 * 3600)
        };
        (current.sunrise > 0).then(|| {
            let l = tz.to_local(t);
            SunEvent {
                rise,
                hour: l.hour,
                minute: l.minute,
            }
        })
    });
    let mut forecast = Vec::new();
    for slot in w.forecast.iter().flatten() {
        if now.is_some_and(|now| slot.dt <= now) {
            continue;
        }
        let hour = tz.to_local(slot.dt).hour;
        let _ = forecast.push(Forecast {
            hour,
            temp: slot.temp,
            pop: slot.pop,
            icon: slot.icon,
        });
    }
    Ok(Weather {
        temperature: current.temp,
        feels_like: current.feels_like,
        humidity: current.humidity,
        wind: current.wind_speed,
        description: current.description.clone(),
        sun,
        forecast,
    })
}

/// The last byte received on the serial port, if any.
fn serial_command(uart: &mut Uart<'static, Blocking>) -> Option<u8> {
    let mut last = None;
    let mut byte = [0u8; 1];
    while uart.read_ready() {
        if uart.read(&mut byte).is_ok() {
            last = Some(byte[0]);
        }
    }
    last
}

/// Streams the frame memory as `SCREENSHOT <w> <h>\n` followed by RGB565
/// big-endian pixels row by row, then `\nSCREENSHOT END\n`
/// (read by `tools/screenshot.py`).
///
/// Blocks the whole task, and with it the others on this core, for about
/// 13 s (reading the panel back and the UART at 115200 baud); any `s` byte
/// on UART0 starts it.
fn send_screenshot(lcd: &mut Lcd, uart: &mut Uart<'static, Blocking>) {
    let spi = |f| SpiConfig::default().with_frequency(f).with_mode(Mode::_0);
    let _ = lcd.bus_mut().apply_config(&spi(SPI_READ));
    let size = lcd.size();
    let mut header: String<32> = String::new();
    let _ = core::fmt::write(
        &mut header,
        format_args!("SCREENSHOT {} {}\n", size.width, size.height),
    );
    write_all(uart, header.as_bytes());
    let mut row = [Rgb565::BLACK; 320];
    let mut bytes = [0u8; 640];
    for y in 0..size.height as i32 {
        let area = Rectangle::new(Point::new(0, y), Size::new(size.width, 1));
        let n = lcd.read_rect(&area, &mut row).unwrap_or(0);
        for (i, px) in row.iter().take(n).enumerate() {
            let [hi, lo] = RawU16::from(*px).into_inner().to_be_bytes();
            bytes[2 * i] = hi;
            bytes[2 * i + 1] = lo;
        }
        write_all(uart, &bytes[..2 * n]);
    }
    let _ = uart.flush();
    write_all(uart, b"\nSCREENSHOT END\n");
    let _ = lcd.bus_mut().apply_config(&spi(SPI_WRITE));
}

fn write_all(uart: &mut Uart<'static, Blocking>, mut data: &[u8]) {
    while !data.is_empty() {
        match uart.write(data) {
            Ok(n) => data = &data[n..],
            Err(_) => return,
        }
    }
}
