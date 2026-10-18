//! InfluxDB line protocol for the latest measurements.
//!
//! Only valid fields are written, so a sensor that is warming up or missing
//! never shows up as zeros in Grafana. The output has one line per
//! measurement (`indoor`, `outdoor`), separated by `\n`:
//!
//! ```text
//! indoor temperature=21.5,humidity=52.7,co2=650i,tvoc=42i,aqi=1i
//! outdoor temperature=12.3,humidity=81i,wind_speed=3.3,pressure=1013i
//! ```

use core::fmt::{self, Write};

use heapless::String;

use crate::format::write_decimal;

/// Latest indoor values.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IndoorSample {
    /// The AHT21 delivers values (`temperature` and `humidity` are valid).
    pub climate_valid: bool,
    /// Room temperature in degrees Celsius.
    pub temperature: f32,
    /// Relative humidity in percent.
    pub humidity: f32,
    /// The ENS160 is in normal operation (`eco2`, `tvoc`, `air_index` are valid).
    pub air_valid: bool,
    /// Estimated CO2 in ppm.
    pub eco2: u16,
    /// TVOC in ppb.
    pub tvoc: u16,
    /// Air rating from 1 (very good) to 5 (very poor), see
    /// [`AirLevel::index`](crate::air::AirLevel::index).
    pub air_index: u8,
}

/// Latest outdoor values from the weather service.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OutdoorSample {
    /// The values are current and valid.
    pub valid: bool,
    /// Temperature in degrees Celsius.
    pub temperature: f32,
    /// Relative humidity in percent.
    pub humidity: u8,
    /// Wind speed in m/s.
    pub wind_speed: f32,
    /// Air pressure in hPa.
    pub pressure: u16,
}

/// The output buffer was too small (or the writer refused the text); what was
/// written so far must be discarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overflow;

impl fmt::Display for Overflow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("line protocol does not fit into the buffer")
    }
}

impl core::error::Error for Overflow {}

impl From<fmt::Error> for Overflow {
    fn from(_: fmt::Error) -> Self {
        Self
    }
}

/// Writes a `,` before every field except the first.
struct Fields<'a, W: Write> {
    out: &'a mut W,
    first: bool,
}

impl<W: Write> Fields<'_, W> {
    fn separator(&mut self) -> fmt::Result {
        if !self.first {
            self.out.write_char(',')?;
        }
        self.first = false;
        Ok(())
    }

    /// `name=1.5`, one decimal.
    fn float(&mut self, name: &str, value: f32) -> fmt::Result {
        self.separator()?;
        write!(self.out, "{name}=")?;
        write_decimal(self.out, value, 1, '.')
    }

    /// `name=42i`.
    fn integer(&mut self, name: &str, value: impl fmt::Display) -> fmt::Result {
        self.separator()?;
        write!(self.out, "{name}={value}i")
    }
}

/// Writes the line protocol for the valid parts of the samples to `out`.
///
/// Returns `Ok(true)` if something was written and `Ok(false)` if nothing is
/// valid (nothing is written then). On `Err(Overflow)` the writer may hold a
/// partial result that the caller must discard; [`build_line_protocol`] does
/// that for you.
///
/// # Errors
///
/// [`Overflow`] if `out` refuses part of the text.
pub fn write_line_protocol(
    out: &mut impl Write,
    indoor: &IndoorSample,
    outdoor: &OutdoorSample,
) -> Result<bool, Overflow> {
    let mut wrote = false;

    if indoor.climate_valid || indoor.air_valid {
        out.write_str("indoor ")?;
        let mut fields = Fields { out, first: true };
        if indoor.climate_valid {
            fields.float("temperature", indoor.temperature)?;
            fields.float("humidity", indoor.humidity)?;
        }
        if indoor.air_valid {
            fields.integer("co2", indoor.eco2)?;
            fields.integer("tvoc", indoor.tvoc)?;
            fields.integer("aqi", indoor.air_index)?;
        }
        wrote = true;
    }

    if outdoor.valid {
        if wrote {
            out.write_char('\n')?;
        }
        out.write_str("outdoor ")?;
        let mut fields = Fields { out, first: true };
        fields.float("temperature", outdoor.temperature)?;
        fields.integer("humidity", outdoor.humidity)?;
        fields.float("wind_speed", outdoor.wind_speed)?;
        fields.integer("pressure", outdoor.pressure)?;
        wrote = true;
    }

    Ok(wrote)
}

/// Builds the line protocol into a fixed-capacity string.
///
/// The string is empty if nothing is valid; if `N` bytes do not suffice the
/// result is [`Overflow`] and nothing half-written is returned.
///
/// # Errors
///
/// [`Overflow`] if the text is longer than `N` bytes.
pub fn build_line_protocol<const N: usize>(
    indoor: &IndoorSample,
    outdoor: &OutdoorSample,
) -> Result<String<N>, Overflow> {
    let mut out = String::new();
    write_line_protocol(&mut out, indoor, outdoor)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(indoor: &IndoorSample, outdoor: &OutdoorSample) -> String<256> {
        build_line_protocol(indoor, outdoor).unwrap()
    }

    fn indoor_all() -> IndoorSample {
        IndoorSample {
            climate_valid: true,
            temperature: 21.46,
            humidity: 52.71,
            air_valid: true,
            eco2: 650,
            tvoc: 42,
            air_index: 1,
        }
    }

    fn outdoor_all() -> OutdoorSample {
        OutdoorSample { valid: true, temperature: 12.34, humidity: 81, wind_speed: 3.26, pressure: 1013 }
    }

    #[test]
    fn full_payload() {
        assert_eq!(
            build(&indoor_all(), &outdoor_all()),
            "indoor temperature=21.5,humidity=52.7,co2=650i,tvoc=42i,aqi=1i\n\
             outdoor temperature=12.3,humidity=81i,wind_speed=3.3,pressure=1013i"
        );
    }

    /// Issue #7: invalid values must not end up as zeros in Grafana.
    #[test]
    fn invalid_outdoor_is_skipped() {
        let outdoor = OutdoorSample { valid: false, ..outdoor_all() };
        assert_eq!(
            build(&indoor_all(), &outdoor),
            "indoor temperature=21.5,humidity=52.7,co2=650i,tvoc=42i,aqi=1i"
        );
    }

    #[test]
    fn air_values_skipped_while_warming_up() {
        let indoor = IndoorSample { air_valid: false, ..indoor_all() };
        let outdoor = OutdoorSample { valid: false, ..outdoor_all() };
        assert_eq!(build(&indoor, &outdoor), "indoor temperature=21.5,humidity=52.7");
    }

    #[test]
    fn climate_skipped_without_aht21() {
        let indoor = IndoorSample { climate_valid: false, ..indoor_all() };
        let outdoor = OutdoorSample { valid: false, ..outdoor_all() };
        assert_eq!(build(&indoor, &outdoor), "indoor co2=650i,tvoc=42i,aqi=1i");
    }

    #[test]
    fn outdoor_only() {
        assert_eq!(
            build(&IndoorSample::default(), &outdoor_all()),
            "outdoor temperature=12.3,humidity=81i,wind_speed=3.3,pressure=1013i"
        );
    }

    #[test]
    fn nothing_valid_gives_empty_payload() {
        assert_eq!(build(&IndoorSample::default(), &OutdoorSample::default()), "");
        let mut out = String::<64>::new();
        assert_eq!(
            write_line_protocol(&mut out, &IndoorSample::default(), &OutdoorSample::default()),
            Ok(false)
        );
        assert!(out.is_empty());
    }

    #[test]
    fn write_reports_that_something_was_written() {
        let mut out = String::<256>::new();
        assert_eq!(write_line_protocol(&mut out, &indoor_all(), &outdoor_all()), Ok(true));
        assert!(out.starts_with("indoor "));
    }

    #[test]
    fn negative_temperatures_keep_their_sign() {
        let outdoor = OutdoorSample { temperature: -3.04, ..outdoor_all() };
        assert!(build(&IndoorSample::default(), &outdoor).starts_with("outdoor temperature=-3.0,"));
    }

    /// Too small a buffer: never send half a payload.
    #[test]
    fn too_small_buffer_is_an_error() {
        assert_eq!(build_line_protocol::<20>(&indoor_all(), &outdoor_all()), Err(Overflow));
        // The full payload is 130 bytes: that fits exactly, one byte less does not.
        assert_eq!(build_line_protocol::<130>(&indoor_all(), &outdoor_all()).map(|s| s.len()), Ok(130));
        assert_eq!(build_line_protocol::<129>(&indoor_all(), &outdoor_all()), Err(Overflow));
    }
}
