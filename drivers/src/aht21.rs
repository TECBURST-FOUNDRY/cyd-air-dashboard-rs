//! Aosong AHT21 temperature/humidity sensor over I²C.
//!
//! The driver only runs the bus protocol — trigger a measurement, wait for
//! it with a bounded number of polls, read the 7-byte frame. Decoding the
//! frame (20-bit values, CRC-8) is pure logic in `cyd-core`.
//!
//! The common Adafruit driver polls the busy bit without a limit; a bus that
//! reads back 0xFF keeps that bit set forever and freezes the firmware. Here
//! every wait is bounded.

use embedded_hal::{delay::DelayNs, i2c::I2c};

/// Fixed I²C address.
pub const ADDRESS: u8 = 0x38;

/// Status bit: measurement in progress.
pub const STATUS_BUSY: u8 = 0x80;
/// Status bit: calibration coefficients loaded.
pub const STATUS_CALIBRATED: u8 = 0x08;

/// Typical conversion time from the datasheet.
pub const MEASURE_MS: u32 = 80;
/// Retries after the first read, 10 ms apart: the frame is read at most
/// `MAX_POLLS + 1` times before giving up.
pub const MAX_POLLS: u32 = 12;

/// AHT21 errors.
#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// I²C transfer failed.
    I2c(E),
    /// Still busy after the polling budget (bus stuck or sensor hung).
    Timeout,
    /// The sensor did not report calibration after initialisation.
    NotCalibrated,
}

/// AHT21 driver.
pub struct Aht21<I2C> {
    i2c: I2C,
}

impl<I2C: I2c> Aht21<I2C> {
    /// Soft-resets the sensor and makes sure calibration is loaded.
    pub fn new(i2c: I2C, delay: &mut impl DelayNs) -> Result<Self, (I2C, Error<I2C::Error>)> {
        let mut sensor = Self { i2c };
        match sensor.init(delay) {
            Ok(()) => Ok(sensor),
            Err(e) => Err((sensor.i2c, e)),
        }
    }

    fn init(&mut self, delay: &mut impl DelayNs) -> Result<(), Error<I2C::Error>> {
        self.i2c.write(ADDRESS, &[0xBA]).map_err(Error::I2c)?; // soft reset
        delay.delay_ms(20);
        if self.status()? & STATUS_CALIBRATED == 0 {
            self.i2c
                .write(ADDRESS, &[0xBE, 0x08, 0x00])
                .map_err(Error::I2c)?;
            delay.delay_ms(10);
            if self.status()? & STATUS_CALIBRATED == 0 {
                return Err(Error::NotCalibrated);
            }
        }
        Ok(())
    }

    fn status(&mut self) -> Result<u8, Error<I2C::Error>> {
        let mut s = [0u8; 1];
        self.i2c.read(ADDRESS, &mut s).map_err(Error::I2c)?;
        Ok(s[0])
    }

    /// Starts a measurement; the frame is ready after about [`MEASURE_MS`].
    ///
    /// Together with [`Aht21::read_frame`] this lets an async caller wait
    /// without blocking; [`Aht21::measure_raw`] does both with a blocking
    /// delay.
    pub fn trigger(&mut self) -> Result<(), Error<I2C::Error>> {
        self.i2c
            .write(ADDRESS, &[0xAC, 0x33, 0x00])
            .map_err(Error::I2c)
    }

    /// Reads the 7-byte frame (status, humidity/temperature bits, CRC);
    /// `None` while the sensor is still busy.
    pub fn read_frame(&mut self) -> Result<Option<[u8; 7]>, Error<I2C::Error>> {
        let mut frame = [0u8; 7];
        self.i2c.read(ADDRESS, &mut frame).map_err(Error::I2c)?;
        Ok((frame[0] & STATUS_BUSY == 0).then_some(frame))
    }

    /// Triggers a measurement and returns the raw 7-byte frame, waiting at
    /// most [`MEASURE_MS`] + ([`MAX_POLLS`] + 1) × 10 ms.
    pub fn measure_raw(&mut self, delay: &mut impl DelayNs) -> Result<[u8; 7], Error<I2C::Error>> {
        self.trigger()?;
        delay.delay_ms(MEASURE_MS);
        for _ in 0..=MAX_POLLS {
            if let Some(frame) = self.read_frame()? {
                return Ok(frame);
            }
            delay.delay_ms(10);
        }
        Err(Error::Timeout)
    }

    /// Gives the bus back.
    pub fn release(self) -> I2C {
        self.i2c
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use embedded_hal_mock::eh1::delay::NoopDelay;
    use embedded_hal_mock::eh1::i2c::{Mock, Transaction as T};
    use std::vec;
    use std::vec::Vec;

    fn init_ok() -> Vec<T> {
        vec![T::write(ADDRESS, vec![0xBA]), T::read(ADDRESS, vec![0x18])]
    }

    #[test]
    fn init_loads_calibration_when_missing() {
        let mut i2c = Mock::new(&[
            T::write(ADDRESS, vec![0xBA]),
            T::read(ADDRESS, vec![0x10]),
            T::write(ADDRESS, vec![0xBE, 0x08, 0x00]),
            T::read(ADDRESS, vec![0x18]),
        ]);
        assert!(Aht21::new(i2c.clone(), &mut NoopDelay::new()).is_ok());
        i2c.done();
    }

    #[test]
    fn measure_returns_the_frame_once_not_busy() {
        let mut t = init_ok();
        t.push(T::write(ADDRESS, vec![0xAC, 0x33, 0x00]));
        t.push(T::read(ADDRESS, vec![0x9C, 0, 0, 0, 0, 0, 0]));
        t.push(T::read(
            ADDRESS,
            vec![0x1C, 0x80, 0x00, 0x08, 0x00, 0x00, 0x42],
        ));
        let mut i2c = Mock::new(&t);
        let mut aht = Aht21::new(i2c.clone(), &mut NoopDelay::new()).ok().unwrap();
        assert_eq!(
            aht.measure_raw(&mut NoopDelay::new()).unwrap(),
            [0x1C, 0x80, 0x00, 0x08, 0x00, 0x00, 0x42]
        );
        i2c.done();
    }

    // A dead bus reads 0xFF: the busy bit never clears. This must end.
    #[test]
    fn stuck_busy_bit_times_out() {
        let mut t = init_ok();
        t.push(T::write(ADDRESS, vec![0xAC, 0x33, 0x00]));
        for _ in 0..=MAX_POLLS {
            t.push(T::read(ADDRESS, vec![0xFF; 7]));
        }
        let mut i2c = Mock::new(&t);
        let mut aht = Aht21::new(i2c.clone(), &mut NoopDelay::new()).ok().unwrap();
        assert_eq!(aht.measure_raw(&mut NoopDelay::new()), Err(Error::Timeout));
        i2c.done();
    }
}
