//! Settings that are not secret. WiFi, API keys and the InfluxDB server live
//! in `secrets.toml` (see `secrets.example.toml`).

use cyd_core::{air::AlarmConfig, text::Lang, time::TIMEZONE_GERMANY};
use embassy_time::Duration;

/// Display language.
pub const LANG: Lang = Lang::En;
/// POSIX time zone rule for the clock.
pub const TIMEZONE: &str = TIMEZONE_GERMANY;

/// The AHT21 sits next to the warm ENS160 heater and the ESP32 and reads too
/// high. Calibrate against a reference thermometer: actual − shown.
pub const INDOOR_TEMP_OFFSET: f32 = -9.8;

/// Air and climate readings.
pub const SENSOR_INTERVAL: Duration = Duration::from_secs(10);
/// Readings while the gas sensor warms up, so the countdown moves smoothly.
pub const WARMUP_INTERVAL: Duration = Duration::from_secs(5);
/// Without new gas data for this long the old values no longer count.
pub const ENS160_SILENT: Duration = Duration::from_secs(30);
/// At most one restart of the gas measurement per this time.
pub const ENS160_RESTART: Duration = Duration::from_secs(60);
/// The ENS160 warms up for about 3 minutes after power-on…
pub const WARMUP: Duration = Duration::from_secs(3 * 60);
/// …and learns for about an hour on its very first start.
pub const STARTUP: Duration = Duration::from_secs(60 * 60);

/// Buzzer: cooldown between alarms and quiet hours (local time).
pub const ALARM: AlarmConfig = AlarmConfig {
    cooldown_ms: 5 * 60 * 1000,
    quiet_from: 22,
    quiet_to: 7,
};
/// Set to `false` to silence the buzzer completely.
pub const BUZZER_ENABLED: bool = true;
/// Short click on every tap.
pub const TOUCH_CLICK: bool = true;

/// Backlight in percent. The panel is a TN type: its black always glows a
/// little, and less light makes black look darker.
pub const BRIGHTNESS: u8 = 70;
/// Backlight during the quiet hours.
pub const NIGHT_BRIGHTNESS: u8 = 20;

/// Screen refresh (only changed regions are drawn).
pub const FRAME_INTERVAL: Duration = Duration::from_secs(1);
/// Touch polling.
pub const TOUCH_POLL: Duration = Duration::from_millis(20);

/// Time server.
pub const NTP_SERVER: &str = "pool.ntp.org";
/// Clock sync; retried sooner while the time is unknown.
pub const TIME_SYNC: Duration = Duration::from_secs(60 * 60);
/// Retry of a failed clock sync.
pub const TIME_RETRY: Duration = Duration::from_secs(60);

/// Weather location: `None` finds it from the public IP address
/// (ip-api.com); set `Some((latitude, longitude, "City"))` to fix it.
pub const LOCATION: Option<(f32, f32, &str)> = None;
/// Retry of a failed location lookup.
pub const LOCATION_RETRY: Duration = Duration::from_secs(5 * 60);

/// Weather refresh (current + forecast).
pub const WEATHER_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Retry of a failed weather request.
pub const WEATHER_RETRY: Duration = Duration::from_secs(30);
/// Older weather is not shown as current any more.
pub const WEATHER_STALE: Duration = Duration::from_secs(30 * 60);

/// History push to InfluxDB (if configured in secrets.toml).
pub const INFLUX_INTERVAL: Duration = Duration::from_secs(30);
