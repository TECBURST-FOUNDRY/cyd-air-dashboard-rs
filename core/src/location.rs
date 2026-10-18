//! IP geolocation from ip-api.com.
//!
//! The request is
//! `http://ip-api.com/json/?fields=status,message,country,countryCode,city,lat,lon`.

use core::fmt;

use heapless::String;
use serde::Deserialize;

use crate::json::{Text, from_slice};

/// A location determined from the public IP address.
#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    /// Latitude in degrees, north positive.
    pub latitude: f32,
    /// Longitude in degrees, east positive.
    pub longitude: f32,
    /// City name, cut to 32 bytes (`"Unknown"` if missing).
    pub city: String<32>,
    /// ISO 3166-1 country code such as `"DE"` (`"XX"` if missing).
    pub country_code: String<8>,
}

/// Why a response could not be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocationError {
    /// Not valid JSON.
    Json,
    /// The service answered with a `status` other than `success`, for example
    /// for a private address.
    Failed,
    /// The answer is a success but carries no coordinates.
    MissingCoordinates,
}

impl fmt::Display for LocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Json => "malformed JSON",
            Self::Failed => "geolocation service reported a failure",
            Self::MissingCoordinates => "geolocation answer has no coordinates",
        })
    }
}

impl core::error::Error for LocationError {}

#[derive(Deserialize)]
struct Response {
    status: Option<Text<16>>,
    lat: Option<f32>,
    lon: Option<f32>,
    city: Option<Text<32>>,
    #[serde(rename = "countryCode")]
    country_code: Option<Text<8>>,
}

/// Parses an ip-api.com response.
///
/// # Errors
///
/// [`LocationError::Json`] for malformed JSON, [`LocationError::Failed`] if
/// `status` is not `"success"`, [`LocationError::MissingCoordinates`] if
/// `lat` or `lon` is absent.
pub fn parse_ip_api(body: &[u8]) -> Result<Location, LocationError> {
    let response: Response = from_slice(body).map_err(|_| LocationError::Json)?;
    if response.status.as_ref().map(|s| s.0.as_str()) != Some("success") {
        return Err(LocationError::Failed);
    }
    let (Some(latitude), Some(longitude)) = (response.lat, response.lon) else {
        return Err(LocationError::MissingCoordinates);
    };
    Ok(Location {
        latitude,
        longitude,
        city: response.city.map_or_else(|| String::try_from("Unknown").unwrap_or_default(), |t| t.0),
        country_code: response
            .country_code
            .map_or_else(|| String::try_from("XX").unwrap_or_default(), |t| t.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUCCESS: &[u8] = include_bytes!("../tests/fixtures/ip_api_success.json");
    const FAIL: &[u8] = include_bytes!("../tests/fixtures/ip_api_fail.json");

    #[test]
    fn parses_a_successful_answer() {
        let location = parse_ip_api(SUCCESS).unwrap();
        assert!((location.latitude - 52.52).abs() < 1e-4);
        assert!((location.longitude - 13.405).abs() < 1e-4);
        assert_eq!(location.city, "Berlin");
        assert_eq!(location.country_code, "DE");
    }

    #[test]
    fn a_failure_status_is_an_error() {
        assert_eq!(parse_ip_api(FAIL), Err(LocationError::Failed));
        assert_eq!(parse_ip_api(br#"{"lat":1.0,"lon":2.0}"#), Err(LocationError::Failed));
    }

    #[test]
    fn coordinates_are_required() {
        assert_eq!(
            parse_ip_api(br#"{"status":"success","city":"Berlin"}"#),
            Err(LocationError::MissingCoordinates)
        );
        assert_eq!(
            parse_ip_api(br#"{"status":"success","lat":52.5}"#),
            Err(LocationError::MissingCoordinates)
        );
    }

    #[test]
    fn missing_names_get_the_old_defaults() {
        let location = parse_ip_api(br#"{"status":"success","lat":-33.9,"lon":151.2}"#).unwrap();
        assert_eq!(location.city, "Unknown");
        assert_eq!(location.country_code, "XX");
        assert!(location.latitude < 0.0);
    }

    #[test]
    fn escaped_city_names_are_resolved() {
        let body = br#"{"status":"success","lat":48.1,"lon":11.6,"city":"M\u00fcnchen","countryCode":"DE"}"#;
        assert_eq!(parse_ip_api(body).unwrap().city, "München");
    }

    #[test]
    fn malformed_json_is_an_error() {
        assert_eq!(parse_ip_api(b""), Err(LocationError::Json));
        assert_eq!(parse_ip_api(b"<html>"), Err(LocationError::Json));
    }
}
