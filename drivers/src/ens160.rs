//! ScioSense ENS160 metal-oxide gas sensor over I²C.
//!
//! Reads the device status, TVOC (ppb), equivalent CO₂ (ppm, estimated from
//! gases — not an NDIR measurement) and the on-chip AQI, and writes the
//! ambient temperature/humidity used for compensation.
//!
//! Interpreting the status byte (warm-up, start-up, errors) is pure logic and
//! lives in the `cyd-core` crate; this driver only moves bytes.

use embedded_hal::i2c::I2c;

/// I²C addresses the module can be strapped to.
pub const ADDRESS_LOW: u8 = 0x52;
/// Alternative address (ADDR pin high) — the common ENS160+AHT21 boards use it.
pub const ADDRESS_HIGH: u8 = 0x53;

/// Expected content of the PART_ID register.
pub const PART_ID: u16 = 0x0160;

mod reg {
    pub const PART_ID: u8 = 0x00;
    pub const OPMODE: u8 = 0x10;
    pub const TEMP_IN: u8 = 0x13;
    pub const DEVICE_STATUS: u8 = 0x20;
    pub const DATA_AQI: u8 = 0x21;
}

/// DEVICE_STATUS bit: new measurement data available.
pub const STATUS_NEWDAT: u8 = 0x02;

/// Operating modes (OPMODE register).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum OpMode {
    /// Lowest power, no measurement.
    DeepSleep = 0x00,
    /// Low power, no measurement.
    Idle = 0x01,
    /// Gas sensing, one result per second.
    Standard = 0x02,
}

/// One set of measurement registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Measurement {
    /// Air quality index according to UBA, 1 (excellent) … 5 (unhealthy).
    pub aqi_uba: u8,
    /// Total volatile organic compounds in ppb.
    pub tvoc_ppb: u16,
    /// Equivalent CO₂ in ppm (estimated).
    pub eco2_ppm: u16,
}

/// ENS160 errors.
#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// I²C transfer failed.
    I2c(E),
    /// PART_ID did not match [`PART_ID`]: no ENS160 at this address.
    WrongPartId(u16),
}

/// ENS160 driver.
pub struct Ens160<I2C> {
    i2c: I2C,
    address: u8,
}

impl<I2C: I2c> Ens160<I2C> {
    /// Probes `address` and returns the driver if an ENS160 answers.
    pub fn probe(mut i2c: I2C, address: u8) -> Result<Self, (I2C, Error<I2C::Error>)> {
        let mut id = [0u8; 2];
        match i2c.write_read(address, &[reg::PART_ID], &mut id) {
            Ok(()) if u16::from_le_bytes(id) == PART_ID => Ok(Self { i2c, address }),
            Ok(()) => Err((i2c, Error::WrongPartId(u16::from_le_bytes(id)))),
            Err(e) => Err((i2c, Error::I2c(e))),
        }
    }

    /// The I²C address in use.
    #[must_use]
    pub fn address(&self) -> u8 {
        self.address
    }

    /// Selects an operating mode.
    pub fn set_mode(&mut self, mode: OpMode) -> Result<(), Error<I2C::Error>> {
        self.i2c
            .write(self.address, &[reg::OPMODE, mode as u8])
            .map_err(Error::I2c)
    }

    /// Writes the ambient conditions at the sensor for compensation.
    ///
    /// The registers take Kelvin × 64 and %RH × 512 — passing plain degrees
    /// would make the sensor compensate for about −273 °C.
    pub fn set_compensation(
        &mut self,
        celsius: f32,
        humidity: f32,
    ) -> Result<(), Error<I2C::Error>> {
        let t = to_register((celsius + 273.15) * 64.0);
        let rh = to_register(humidity * 512.0);
        let [t0, t1] = t.to_le_bytes();
        let [h0, h1] = rh.to_le_bytes();
        self.i2c
            .write(self.address, &[reg::TEMP_IN, t0, t1, h0, h1])
            .map_err(Error::I2c)
    }

    /// Reads the DEVICE_STATUS register.
    pub fn status(&mut self) -> Result<u8, Error<I2C::Error>> {
        let mut s = [0u8; 1];
        self.i2c
            .write_read(self.address, &[reg::DEVICE_STATUS], &mut s)
            .map_err(Error::I2c)?;
        Ok(s[0])
    }

    /// Reads AQI, TVOC and eCO₂ in one transfer.
    pub fn measurement(&mut self) -> Result<Measurement, Error<I2C::Error>> {
        let mut d = [0u8; 5];
        self.i2c
            .write_read(self.address, &[reg::DATA_AQI], &mut d)
            .map_err(Error::I2c)?;
        Ok(Measurement {
            aqi_uba: d[0] & 0x07,
            tvoc_ppb: u16::from_le_bytes([d[1], d[2]]),
            eco2_ppm: u16::from_le_bytes([d[3], d[4]]),
        })
    }

    /// Gives the bus back.
    pub fn release(self) -> I2C {
        self.i2c
    }
}

/// Rounds and clamps a register value.
fn to_register(value: f32) -> u16 {
    if value <= 0.0 {
        0
    } else if value >= f32::from(u16::MAX) {
        u16::MAX
    } else {
        (value + 0.5) as u16
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use embedded_hal_mock::eh1::i2c::{Mock, Transaction as T};
    use std::vec;

    const A: u8 = ADDRESS_HIGH;

    #[test]
    fn probe_accepts_the_part_id() {
        let mut i2c = Mock::new(&[T::write_read(A, vec![0x00], vec![0x60, 0x01])]);
        let ens = Ens160::probe(i2c.clone(), A).ok().unwrap();
        assert_eq!(ens.address(), A);
        i2c.done();
    }

    #[test]
    fn probe_rejects_another_chip() {
        let mut i2c = Mock::new(&[T::write_read(A, vec![0x00], vec![0x61, 0x01])]);
        let (_, err) = Ens160::probe(i2c.clone(), A).err().unwrap();
        assert_eq!(err, Error::WrongPartId(0x0161));
        i2c.done();
    }

    #[test]
    fn compensation_uses_register_units() {
        // 22 °C → 295.15 K × 64 = 18889.6 → 18890 = 0x49CA; 52 % × 512 = 26624 = 0x6800
        let mut i2c = Mock::new(&[
            T::write_read(A, vec![0x00], vec![0x60, 0x01]),
            T::write(A, vec![0x13, 0xCA, 0x49, 0x00, 0x68]),
        ]);
        let mut ens = Ens160::probe(i2c.clone(), A).ok().unwrap();
        ens.set_compensation(22.0, 52.0).unwrap();
        i2c.done();
    }

    #[test]
    fn measurement_decodes_little_endian_registers() {
        let mut i2c = Mock::new(&[
            T::write_read(A, vec![0x00], vec![0x60, 0x01]),
            T::write(A, vec![0x10, 0x02]),
            T::write_read(A, vec![0x20], vec![0x82]),
            T::write_read(A, vec![0x21], vec![0x02, 0x2A, 0x00, 0x8A, 0x02]),
        ]);
        let mut ens = Ens160::probe(i2c.clone(), A).ok().unwrap();
        ens.set_mode(OpMode::Standard).unwrap();
        assert_eq!(ens.status().unwrap() & STATUS_NEWDAT, STATUS_NEWDAT);
        assert_eq!(
            ens.measurement().unwrap(),
            Measurement {
                aqi_uba: 2,
                tvoc_ppb: 42,
                eco2_ppm: 650
            }
        );
        i2c.done();
    }

    #[test]
    fn register_values_are_clamped() {
        assert_eq!(to_register(-5.0), 0);
        assert_eq!(to_register(1.0e9), u16::MAX);
    }
}
