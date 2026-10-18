//! OpenWeatherMap responses (`/data/2.5/weather` and `/data/2.5/forecast`,
//! `units=metric`).
//!
//! The parsers take the raw response body and keep only what the dashboard
//! shows. Unknown fields are ignored, strings are unescaped and cut to fit,
//! and nothing allocates.

use core::fmt;

use heapless::String;
use serde::Deserialize;

use crate::json::{Capped, First, Text, from_slice};

/// Why a response could not be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Not valid JSON, or required fields are missing or of the wrong type.
    Json,
    /// The forecast holds fewer than four future entries.
    TooFewEntries,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Json => "malformed or incomplete JSON",
            Self::TooFewEntries => "forecast has fewer than four future entries",
        })
    }
}

impl core::error::Error for ParseError {}

impl From<serde_json_core::de::Error> for ParseError {
    fn from(_: serde_json_core::de::Error) -> Self {
        Self::Json
    }
}

/// The current weather.
#[derive(Clone, Debug, PartialEq)]
pub struct CurrentWeather {
    /// Temperature in degrees Celsius.
    pub temp: f32,
    /// Apparent temperature in degrees Celsius (the temperature if the
    /// service does not report one).
    pub feels_like: f32,
    /// Relative humidity in percent (`0` if missing).
    pub humidity: u8,
    /// Air pressure in hPa (`0` if missing).
    pub pressure: u16,
    /// Wind speed in m/s (`0.0` if missing).
    pub wind_speed: f32,
    /// Weather description in the requested language, cut to 48 bytes
    /// (`"N/A"` if missing).
    pub description: String<48>,
    /// OpenWeatherMap icon code such as `"04d"` (empty if missing).
    pub icon: String<4>,
    /// Sunrise, Unix seconds UTC (`0` if missing).
    pub sunrise: i64,
    /// Sunset, Unix seconds UTC (`0` if missing).
    pub sunset: i64,
}

#[derive(Deserialize)]
struct CurrentResponse {
    main: CurrentMain,
    weather: First<Condition>,
    wind: Option<Wind>,
    sys: Option<Sys>,
}

#[derive(Deserialize)]
struct CurrentMain {
    temp: f32,
    feels_like: Option<f32>,
    humidity: Option<u8>,
    pressure: Option<u16>,
}

#[derive(Deserialize)]
struct Condition {
    description: Option<Text<48>>,
    icon: Option<Text<4>>,
}

#[derive(Deserialize)]
struct Wind {
    speed: Option<f32>,
}

#[derive(Deserialize)]
struct Sys {
    sunrise: Option<i64>,
    sunset: Option<i64>,
}

/// Parses a `/data/2.5/weather` response.
///
/// The temperature and the `weather` array are required; every other value
/// falls back to a neutral default as documented on [`CurrentWeather`].
///
/// # Errors
///
/// [`ParseError::Json`] if the body is not valid JSON or lacks `main.temp` or
/// `weather`.
pub fn parse_current(body: &[u8]) -> Result<CurrentWeather, ParseError> {
    let response: CurrentResponse = from_slice(body)?;
    let condition = response.weather.0;
    let description = condition
        .as_ref()
        .and_then(|c| c.description.as_ref())
        .map_or_else(|| String::try_from("N/A").unwrap_or_default(), |t| t.0.clone());
    let icon = condition.and_then(|c| c.icon).map_or_else(String::new, |t| t.0);

    let main = response.main;
    Ok(CurrentWeather {
        temp: main.temp,
        feels_like: main.feels_like.unwrap_or(main.temp),
        humidity: main.humidity.unwrap_or(0),
        pressure: main.pressure.unwrap_or(0),
        wind_speed: response.wind.and_then(|w| w.speed).unwrap_or(0.0),
        description,
        icon,
        sunrise: response.sys.as_ref().and_then(|s| s.sunrise).unwrap_or(0),
        sunset: response.sys.and_then(|s| s.sunset).unwrap_or(0),
    })
}

/// One entry of the 3-hour forecast.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ForecastSlot {
    /// Time of the forecast, Unix seconds UTC.
    pub dt: i64,
    /// Temperature in degrees Celsius.
    pub temp: f32,
    /// Probability of precipitation, `0.0..=1.0`.
    pub pop: f32,
    /// First two characters of the OpenWeatherMap icon code, e.g. `*b"10"`;
    /// zero bytes if the entry has none.
    pub icon: [u8; 2],
}

impl ForecastSlot {
    /// The icon code as text (`"10"`), or `""` if there is none.
    #[must_use]
    pub fn icon_code(&self) -> &str {
        let len = self.icon.iter().position(|byte| *byte == 0).unwrap_or(self.icon.len());
        core::str::from_utf8(&self.icon[..len]).unwrap_or("")
    }
}

#[derive(Deserialize)]
struct ForecastResponse {
    list: Capped<ForecastEntry, MAX_ENTRIES>,
}

#[derive(Deserialize)]
struct ForecastEntry {
    dt: Option<i64>,
    main: Option<ForecastMain>,
    pop: Option<f32>,
    weather: Option<First<IconOnly>>,
}

#[derive(Deserialize)]
struct ForecastMain {
    temp: Option<f32>,
}

#[derive(Deserialize)]
struct IconOnly {
    icon: Option<Text<4>>,
}

/// How many leading forecast entries are looked at. The firmware asks for six
/// (`cnt=6`); the surplus covers a full day when a longer list is returned.
const MAX_ENTRIES: usize = 16;

/// Number of forecast slots shown.
pub const FORECAST_SLOTS: usize = 4;

/// Parses a `/data/2.5/forecast` response into the next four entries.
///
/// Entries whose time is not after `now_unix` are skipped (all entries count
/// if the time is not known yet), as are entries without time or
/// temperature. A missing probability of precipitation counts as `0.0`.
///
/// # Errors
///
/// [`ParseError::Json`] for malformed JSON or a missing `list`;
/// [`ParseError::TooFewEntries`] if fewer than four usable entries remain.
pub fn parse_forecast(
    body: &[u8],
    now_unix: Option<i64>,
) -> Result<[ForecastSlot; FORECAST_SLOTS], ParseError> {
    let response: ForecastResponse = from_slice(body)?;

    let mut slots = [ForecastSlot { dt: 0, temp: 0.0, pop: 0.0, icon: [0; 2] }; FORECAST_SLOTS];
    let mut filled = 0;
    for entry in response.list.0 {
        if filled == FORECAST_SLOTS {
            break;
        }
        let (Some(dt), Some(temp)) = (entry.dt, entry.main.and_then(|m| m.temp)) else {
            continue;
        };
        if dt == 0 || now_unix.is_some_and(|now| dt <= now) {
            continue;
        }
        let mut icon = [0_u8; 2];
        if let Some(code) = entry.weather.and_then(|w| w.0).and_then(|w| w.icon) {
            for (target, source) in icon.iter_mut().zip(code.0.bytes()) {
                *target = source;
            }
        }
        slots[filled] = ForecastSlot { dt, temp, pop: entry.pop.unwrap_or(0.0), icon };
        filled += 1;
    }

    if filled < FORECAST_SLOTS {
        return Err(ParseError::TooFewEntries);
    }
    Ok(slots)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CURRENT_DE: &[u8] = include_bytes!("../tests/fixtures/owm_current_de.json");
    const FORECAST_DE: &[u8] = include_bytes!("../tests/fixtures/owm_forecast_de.json");
    /// 2026-10-18 12:34:56 UTC, the time of the fixtures' "current" response.
    const NOW: i64 = 1_792_326_896;

    #[test]
    fn current_weather_from_fixture() {
        let w = parse_current(CURRENT_DE).unwrap();
        assert!((w.temp - 12.34).abs() < 1e-4);
        assert!((w.feels_like - 11.52).abs() < 1e-4);
        assert_eq!(w.humidity, 81);
        assert_eq!(w.pressure, 1013);
        assert!((w.wind_speed - 3.26).abs() < 1e-4);
        assert_eq!(w.description, "Mäßig bewölkt");
        assert_eq!(w.icon, "04d");
        assert_eq!(w.sunrise, 1_792_301_460);
        assert_eq!(w.sunset, 1_792_339_320);
    }

    #[test]
    fn current_weather_defaults_for_missing_values() {
        let w = parse_current(br#"{"main":{"temp":-2.5},"weather":[]}"#).unwrap();
        assert_eq!(w.temp, -2.5);
        assert_eq!(w.feels_like, -2.5);
        assert_eq!((w.humidity, w.pressure), (0, 0));
        assert_eq!(w.wind_speed, 0.0);
        assert_eq!(w.description, "N/A");
        assert_eq!(w.icon, "");
        assert_eq!((w.sunrise, w.sunset), (0, 0));
    }

    #[test]
    fn current_weather_takes_the_first_condition() {
        let body = br#"{"main":{"temp":1},"weather":[
            {"description":"Schneeregen","icon":"13n"},
            {"description":"Nebel","icon":"50n"}]}"#;
        let w = parse_current(body).unwrap();
        assert_eq!((w.description.as_str(), w.icon.as_str()), ("Schneeregen", "13n"));
    }

    #[test]
    fn current_weather_resolves_escapes_and_cuts_long_text() {
        let body =
            br#"{"main":{"temp":1},"weather":[{"description":"M\u00e4\u00dfig bew\u00f6lkt","icon":"04d"}]}"#;
        assert_eq!(parse_current(body).unwrap().description, "Mäßig bewölkt");

        // 60 bytes of text do not fit into 48: cut, not an error
        let long = "ä".repeat(30);
        let body =
            std::format!(r#"{{"main":{{"temp":1}},"weather":[{{"description":"{long}","icon":"04d"}}]}}"#);
        let w = parse_current(body.as_bytes()).unwrap();
        assert_eq!(w.description.len(), 48);
        assert_eq!(w.description.as_str(), "ä".repeat(24));
    }

    /// Strings the parser does not look at may be long, with or without escapes.
    #[test]
    fn long_unrelated_strings_do_not_matter() {
        let name = "\\u00fc".repeat(100); // 200 bytes once unescaped
        let plain = "x".repeat(2000);
        let body = std::format!(
            r#"{{"name":"{name}","plain":"{plain}","main":{{"temp":7.5}},"weather":[{{"icon":"01d"}}]}}"#
        );
        let w = parse_current(body.as_bytes()).unwrap();
        assert_eq!(w.temp, 7.5);
        assert_eq!(w.icon, "01d");
    }

    #[test]
    fn current_weather_rejects_bad_input() {
        assert_eq!(parse_current(b""), Err(ParseError::Json));
        assert_eq!(parse_current(b"not json"), Err(ParseError::Json));
        assert_eq!(parse_current(br#"{"cod":401,"message":"Invalid API key"}"#), Err(ParseError::Json));
        assert_eq!(parse_current(br#"{"main":{"temp":1}}"#), Err(ParseError::Json)); // no weather array
        assert_eq!(parse_current(br#"{"main":{},"weather":[]}"#), Err(ParseError::Json)); // no temp
        assert_eq!(parse_current(br#"{"main":{"temp":1},"weather":["#), Err(ParseError::Json)); // cut off
    }

    #[test]
    fn forecast_skips_past_entries() {
        let slots = parse_forecast(FORECAST_DE, Some(NOW)).unwrap();
        // The fixture starts at 12:00 UTC, which is in the past at 12:34:56.
        let times: [i64; 4] = core::array::from_fn(|i| slots[i].dt);
        assert_eq!(times, [1_792_335_600, 1_792_346_400, 1_792_357_200, 1_792_368_000]);
        assert!((slots[0].temp - 12.4).abs() < 1e-4);
        assert!((slots[0].pop - 0.45).abs() < 1e-4);
        assert_eq!(slots[0].icon, *b"10");
        assert_eq!(slots[0].icon_code(), "10");
        assert_eq!(slots[1].icon_code(), "04");
        assert_eq!(slots[2].pop, 0.0);
        assert_eq!(slots[3].icon_code(), "01");
    }

    #[test]
    fn forecast_without_known_time_takes_the_first_entries() {
        let slots = parse_forecast(FORECAST_DE, None).unwrap();
        assert_eq!(slots[0].dt, 1_792_324_800);
        assert_eq!(slots[3].dt, 1_792_324_800 + 3 * 10_800);
    }

    #[test]
    fn forecast_entry_exactly_at_now_is_in_the_past() {
        let slots = parse_forecast(FORECAST_DE, Some(1_792_324_800)).unwrap();
        assert_eq!(slots[0].dt, 1_792_335_600);
    }

    #[test]
    fn forecast_needs_four_future_entries() {
        // 3 usable entries after the time of the fixture's 3rd entry
        assert_eq!(parse_forecast(FORECAST_DE, Some(1_792_346_400)), Err(ParseError::TooFewEntries));
        assert_eq!(parse_forecast(br#"{"list":[]}"#, None), Err(ParseError::TooFewEntries));
        assert_eq!(parse_forecast(br#"{"cod":"401"}"#, None), Err(ParseError::Json));
        assert_eq!(parse_forecast(b"", None), Err(ParseError::Json));
    }

    #[test]
    fn forecast_ignores_unusable_entries_and_tolerates_missing_fields() {
        let body = br#"{"list":[
            {"main":{"temp":1.0}},
            {"dt":0,"main":{"temp":1.0}},
            {"dt":100,"weather":[{"icon":"01d"}]},
            {"dt":200,"main":{"temp":2.0},"weather":[]},
            {"dt":300,"main":{"temp":3.0},"pop":0.5,"weather":[{"icon":"9"}]},
            {"dt":400,"main":{"temp":4.0},"weather":[{"icon":"13n"},{"icon":"50n"}]},
            {"dt":500,"main":{"temp":5.0},"pop":1,"weather":[{"icon":"11d"}]},
            {"dt":600,"main":{"temp":6.0}}]}"#;
        let slots = parse_forecast(body, None).unwrap();
        assert_eq!(slots.map(|s| s.dt), [200, 300, 400, 500]);
        assert_eq!((slots[0].pop, slots[0].icon_code()), (0.0, ""));
        assert_eq!(slots[1].icon_code(), "9"); // a short code is kept as it is
        assert_eq!(slots[2].icon_code(), "13");
        assert_eq!((slots[3].pop, slots[3].icon_code()), (1.0, "11"));
    }

    #[test]
    fn forecast_copes_with_a_full_five_day_list() {
        let mut body = std::string::String::from(r#"{"list":["#);
        for i in 0..40 {
            if i > 0 {
                body.push(',');
            }
            body.push_str(&std::format!(
                r#"{{"dt":{},"main":{{"temp":{}.5,"humidity":80}},"weather":[{{"icon":"04d","description":"Bedeckt"}}],"pop":0.1,"dt_txt":"x"}}"#,
                1000 + i * 10_800,
                i
            ));
        }
        body.push_str("]}");
        let slots = parse_forecast(body.as_bytes(), Some(1000)).unwrap();
        assert_eq!(slots[0].dt, 1000 + 10_800);
        assert_eq!(slots[3].dt, 1000 + 4 * 10_800);
        assert!((slots[3].temp - 4.5).abs() < 1e-4);
    }
}
