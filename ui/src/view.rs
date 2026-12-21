//! What the screens show: plain data the firmware fills in.
//!
//! The renderer never talks to hardware or the network; the firmware turns
//! its state into a [`View`] once per second.

use cyd_core::{air::SensorState, text::Lang, time::LocalDateTime};
use heapless::{String, Vec};

/// The four screens, in tap order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Screen {
    /// Outside, inside and the air rating.
    #[default]
    Overview,
    /// Every air reading with its own rating.
    Air,
    /// Current weather and forecast.
    Weather,
    /// Address of the settings page, WiFi network and firmware.
    Device,
}

impl Screen {
    /// The next screen when tapping.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Overview => Self::Air,
            Self::Air => Self::Weather,
            Self::Weather => Self::Device,
            Self::Device => Self::Overview,
        }
    }

    /// Position for the page dots.
    #[must_use]
    pub fn index(self) -> usize {
        self as usize
    }

    /// Number of screens (page dots).
    pub const COUNT: usize = 4;
}

/// Connection shown by the header dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Connection {
    /// WiFi and internet work.
    Online,
    /// WiFi works, the internet does not.
    Degraded,
    /// No WiFi.
    #[default]
    Offline,
}

/// Temperature and humidity in the room (already corrected for self-heating).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Climate {
    /// Degrees Celsius.
    pub temperature: f32,
    /// Relative humidity in percent.
    pub humidity: f32,
}

/// The gas sensor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Air {
    /// Operating state; only [`SensorState::Ok`] gives a rating.
    pub state: SensorState,
    /// Estimated CO₂ in ppm.
    pub eco2: u16,
    /// TVOC in ppb.
    pub tvoc: u16,
    /// Minutes until warm-up is over (shown while warming up).
    pub warmup_minutes_left: u8,
}

/// Why there is no fresh weather.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeatherReason {
    /// No WiFi.
    NoWifi,
    /// The API key was rejected.
    BadKey,
    /// No API key is configured.
    NoKey,
    /// The last data is too old.
    Stale,
    /// The last request failed.
    Failed,
    /// Nothing fetched yet.
    Loading,
}

/// Next sunrise or sunset in local time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SunEvent {
    /// `true` for sunrise, `false` for sunset.
    pub rise: bool,
    /// Local hour.
    pub hour: u8,
    /// Local minute.
    pub minute: u8,
}

/// One forecast column (only times still ahead).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Forecast {
    /// Local hour.
    pub hour: u8,
    /// Degrees Celsius.
    pub temp: f32,
    /// Probability of precipitation 0..=1.
    pub pop: f32,
    /// First two characters of the OpenWeatherMap icon code.
    pub icon: [u8; 2],
}

/// Fresh weather data.
#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    /// Degrees Celsius.
    pub temperature: f32,
    /// Apparent temperature.
    pub feels_like: f32,
    /// Relative humidity in percent.
    pub humidity: u8,
    /// Wind speed in m/s.
    pub wind: f32,
    /// Description in the display language.
    pub description: String<48>,
    /// Next sunrise or sunset, if known.
    pub sun: Option<SunEvent>,
    /// Up to four upcoming forecast times.
    pub forecast: Vec<Forecast, 4>,
}

/// What the device screen shows about the device itself.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    /// Address of the settings page, e.g. `http://192.168.1.50/`; empty
    /// while there is no IP address.
    pub url: String<48>,
    /// Name (SSID) of the WiFi network; empty when not connected.
    pub network: String<32>,
    /// Signal strength in dBm, if connected.
    pub rssi: Option<i8>,
    /// Firmware version, e.g. `0.1.0`.
    pub version: &'static str,
    /// The setup hotspot while it is open as a fallback (a saved network is
    /// out of reach): the device screen then shows its name and a QR code to
    /// join it, in place of the settings address. Unlike [`View::setup`] it
    /// leaves the other screens as they are.
    pub hotspot: Option<SetupInfo>,
}

/// The setup hotspot: the first setup over it, or the fallback.
#[derive(Clone, Debug, PartialEq)]
pub struct SetupInfo {
    /// Name (SSID) of the open hotspot.
    pub ssid: String<32>,
    /// Address of the setup page, e.g. `http://192.168.4.1/`.
    pub url: String<48>,
}

/// A login in progress: the code someone must read here and type into the
/// settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoginCode {
    /// The code, 0 to 999 999; shown with leading zeros as `012 345`.
    pub code: u32,
    /// Whole seconds it can still be entered.
    pub seconds_left: u16,
}

/// What the login screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginScreen {
    /// A code to read here and type into the settings page.
    Code(LoginCode),
    /// The login is locked after too many wrong codes; shown for a while
    /// when the lock starts, so whoever is at the device sees it.
    Locked {
        /// Whole minutes until it unlocks (at least 1).
        minutes_left: u16,
    },
}

/// Everything one frame shows.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// Display language.
    pub lang: Lang,
    /// Screen to draw.
    pub screen: Screen,
    /// Local time, if the clock is set.
    pub clock: Option<LocalDateTime>,
    /// Header connection state.
    pub connection: Connection,
    /// Room climate, if the climate sensor delivers.
    pub climate: Option<Climate>,
    /// Gas sensor.
    pub air: Air,
    /// Weather, or why there is none (with the time of the last data).
    pub weather: Result<Weather, (WeatherReason, Option<(u8, u8)>)>,
    /// Place shown on the weather screen.
    pub city: String<32>,
    /// Data of the device screen.
    pub device: DeviceInfo,
    /// While `Some`, the setup screen replaces whatever `screen` says (first
    /// start: no network saved yet).
    pub setup: Option<SetupInfo>,
    /// While `Some`, the login screen replaces everything else, the setup
    /// screen included.
    pub login: Option<LoginScreen>,
}
