//! AHT21 temperature and humidity sensor: frame decoding.
//!
//! A measurement is read as seven bytes: status, 20 bits of humidity,
//! 20 bits of temperature and a CRC-8. Only the pure decoding lives here; the
//! I2C transfer (with a timeout) belongs to the firmware.

use core::fmt;

/// A decoded AHT21 measurement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClimateReading {
    /// Temperature in degrees Celsius, as measured at the sensor.
    pub temperature: f32,
    /// Relative humidity in percent, as measured at the sensor.
    pub humidity: f32,
}

/// Why a frame could not be turned into a [`ClimateReading`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aht21Error {
    /// The busy bit is set: the measurement is not finished yet. A failed bus
    /// that reads all ones also shows up here and must never pass as a value.
    Busy,
    /// The checksum does not match the data bytes.
    BadCrc,
}

impl fmt::Display for Aht21Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("AHT21 measurement not finished"),
            Self::BadCrc => f.write_str("AHT21 checksum mismatch"),
        }
    }
}

impl core::error::Error for Aht21Error {}

/// CRC-8 with polynomial `0x31` and initial value `0xFF`, as in the AHT21
/// data sheet.
#[must_use]
pub fn crc8(data: &[u8]) -> u8 {
    let mut crc = 0xFF_u8;
    for &byte in data {
        crc ^= byte;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 { (crc << 1) ^ 0x31 } else { crc << 1 };
        }
    }
    crc
}

/// Decodes the seven bytes read from the sensor (status, data, CRC).
///
/// # Errors
///
/// [`Aht21Error::Busy`] when the busy bit is set and [`Aht21Error::BadCrc`]
/// when the checksum over the first six bytes does not match the seventh.
pub fn decode(data: &[u8; 7]) -> Result<ClimateReading, Aht21Error> {
    if data[0] & 0x80 != 0 {
        return Err(Aht21Error::Busy);
    }
    if crc8(&data[..6]) != data[6] {
        return Err(Aht21Error::BadCrc);
    }

    let raw_humidity = (u32::from(data[1]) << 12) | (u32::from(data[2]) << 4) | u32::from(data[3] >> 4);
    let raw_temperature = (u32::from(data[3] & 0x0F) << 16) | (u32::from(data[4]) << 8) | u32::from(data[5]);
    const FULL_SCALE: f32 = 1_048_576.0; // 2^20
    Ok(ClimateReading {
        humidity: raw_humidity as f32 * 100.0 / FULL_SCALE,
        temperature: raw_temperature as f32 * 200.0 / FULL_SCALE - 50.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Appends the CRC to a six-byte frame.
    fn with_crc(mut frame: [u8; 7]) -> [u8; 7] {
        frame[6] = crc8(&frame[..6]);
        frame
    }

    #[test]
    fn crc_reference_value() {
        assert_eq!(crc8(b"123456789"), 0xF7);
        assert_eq!(crc8(&[]), 0xFF);
    }

    #[test]
    fn convert_midscale() {
        // Status, humidity 0x80000, temperature 0x80000
        let frame = with_crc([0x1C, 0x80, 0x00, 0x08, 0x00, 0x00, 0x00]);
        let reading = decode(&frame).unwrap();
        assert!((reading.humidity - 50.0).abs() < 0.01);
        assert!((reading.temperature - 50.0).abs() < 0.01);
    }

    #[test]
    fn convert_room_values() {
        // 39.5 % RH and 30.2 degrees C, as measured on the warm sensor
        let rh = (0.395_f64 * 1_048_576.0 + 0.5) as u32;
        let t = ((30.2_f64 + 50.0) / 200.0 * 1_048_576.0 + 0.5) as u32;
        let frame = with_crc([
            0x1C,
            (rh >> 12) as u8,
            (rh >> 4) as u8,
            (((rh & 0x0F) << 4) | (t >> 16)) as u8,
            (t >> 8) as u8,
            t as u8,
            0,
        ]);
        let reading = decode(&frame).unwrap();
        assert!((reading.humidity - 39.5).abs() < 0.01);
        assert!((reading.temperature - 30.2).abs() < 0.01);
    }

    #[test]
    fn busy_and_bad_crc_are_rejected() {
        let busy = with_crc([0x9C, 0x80, 0x00, 0x08, 0x00, 0x00, 0x00]);
        assert_eq!(decode(&busy), Err(Aht21Error::Busy));

        let mut bad = with_crc([0x1C, 0x80, 0x00, 0x08, 0x00, 0x00, 0x00]);
        bad[6] ^= 0x01;
        assert_eq!(decode(&bad), Err(Aht21Error::BadCrc));
    }

    /// A failed bus reads 0xFF - that must never pass as a measurement (the
    /// vendor library hung on exactly this: busy bit set forever).
    #[test]
    fn bus_failure_pattern_is_rejected() {
        assert!(decode(&[0xFF; 7]).is_err());
    }
}
