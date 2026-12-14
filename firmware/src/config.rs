//! Fixed timing of the firmware. What a user may want to change (WiFi,
//! language, time zone, brightness, alarm, ...) is in the settings instead:
//! see `crate::settings` and `config.example.toml`.

use embassy_time::Duration;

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

/// Minimum time between two alarms.
pub const ALARM_COOLDOWN: Duration = Duration::from_secs(5 * 60);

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

/// Retry of a failed location lookup.
pub const LOCATION_RETRY: Duration = Duration::from_secs(5 * 60);

/// Weather refresh (current + forecast).
pub const WEATHER_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Retry of a failed weather request.
pub const WEATHER_RETRY: Duration = Duration::from_secs(30);
/// Older weather is not shown as current any more.
pub const WEATHER_STALE: Duration = Duration::from_secs(30 * 60);

/// History push to InfluxDB (if configured on the settings page or in config.toml).
pub const INFLUX_INTERVAL: Duration = Duration::from_secs(30);
