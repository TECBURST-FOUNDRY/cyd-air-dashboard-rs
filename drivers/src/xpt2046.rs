//! XPT2046 resistive touch controller over SPI (max. 2.5 MHz).
//!
//! Each conversion is one 3-byte transfer: the command byte, then a 12-bit
//! result left-aligned in the next two bytes. A touch counts when the
//! measured pressure exceeds a threshold; position is mapped to screen
//! coordinates with a [`Calibration`].

use embedded_hal::spi::SpiDevice;

/// Conversion commands: differential mode, PD1:PD0 = 00, so the controller
/// powers down between conversions and the pen interrupt stays armed.
mod cmd {
    pub const X: u8 = 0xD0;
    pub const Y: u8 = 0x90;
    pub const Z1: u8 = 0xB0;
    pub const Z2: u8 = 0xC0;
}

/// Raw 12-bit readings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawTouch {
    /// X channel, 0..=4095.
    pub x: u16,
    /// Y channel, 0..=4095.
    pub y: u16,
    /// Pressure estimate (higher = firmer), 0..=4095.
    pub pressure: u16,
}

/// Mapping from raw readings to screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calibration {
    /// Raw value at the left edge.
    pub x_min: u16,
    /// Raw value at the right edge.
    pub x_max: u16,
    /// Raw value at the top edge.
    pub y_min: u16,
    /// Raw value at the bottom edge.
    pub y_max: u16,
    /// Screen width in pixels.
    pub width: u16,
    /// Screen height in pixels.
    pub height: u16,
    /// Pressure below this is no touch.
    pub min_pressure: u16,
}

impl Calibration {
    /// Values for the ESP32-2432S028R in landscape (320×240).
    #[must_use]
    pub const fn cyd_landscape() -> Self {
        Self {
            x_min: 200,
            x_max: 3900,
            y_min: 200,
            y_max: 3900,
            width: 320,
            height: 240,
            min_pressure: 300,
        }
    }

    /// Screen position of a raw reading, clamped to the screen.
    #[must_use]
    pub fn to_screen(&self, raw: RawTouch) -> (u16, u16) {
        (
            scale(raw.x, self.x_min, self.x_max, self.width),
            scale(raw.y, self.y_min, self.y_max, self.height),
        )
    }
}

fn scale(raw: u16, min: u16, max: u16, size: u16) -> u16 {
    let span = u32::from(max.saturating_sub(min)).max(1);
    let pos = u32::from(raw.clamp(min, max) - min) * u32::from(size) / span;
    (pos as u16).min(size.saturating_sub(1))
}

/// XPT2046 driver.
pub struct Xpt2046<SPI> {
    spi: SPI,
    calibration: Calibration,
}

impl<SPI: SpiDevice> Xpt2046<SPI> {
    /// Wraps an SPI device (with its chip select) and a calibration.
    pub fn new(spi: SPI, calibration: Calibration) -> Self {
        Self { spi, calibration }
    }

    /// One 12-bit conversion.
    fn convert(&mut self, command: u8) -> Result<u16, SPI::Error> {
        let mut buf = [command, 0, 0];
        self.spi.transfer_in_place(&mut buf)?;
        Ok((u16::from(buf[1]) << 8 | u16::from(buf[2])) >> 3)
    }

    /// Raw reading; `None` when the panel is not pressed.
    pub fn read_raw(&mut self) -> Result<Option<RawTouch>, SPI::Error> {
        let z1 = self.convert(cmd::Z1)?;
        let z2 = self.convert(cmd::Z2)?;
        let pressure = (z1 + 4095).saturating_sub(z2).min(4095);
        if pressure < self.calibration.min_pressure {
            return Ok(None);
        }
        let x = self.convert(cmd::X)?;
        let y = self.convert(cmd::Y)?;
        Ok(Some(RawTouch { x, y, pressure }))
    }

    /// Screen position of the current touch, if any.
    pub fn read(&mut self) -> Result<Option<(u16, u16)>, SPI::Error> {
        Ok(self.read_raw()?.map(|raw| self.calibration.to_screen(raw)))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use embedded_hal_mock::eh1::spi::{Mock, Transaction as T};
    use std::vec;
    use std::vec::Vec;

    /// One conversion returning `value` (12 bit, left-aligned by 3).
    fn conv(command: u8, value: u16) -> Vec<T<u8>> {
        let v = value << 3;
        vec![
            T::transaction_start(),
            T::transfer_in_place(vec![command, 0, 0], vec![0, (v >> 8) as u8, v as u8]),
            T::transaction_end(),
        ]
    }

    #[test]
    fn no_touch_when_pressure_is_low() {
        let mut t = conv(cmd::Z1, 0);
        t.extend(conv(cmd::Z2, 4095));
        let mut spi = Mock::new(&t);
        let mut touch = Xpt2046::new(spi.clone(), Calibration::cyd_landscape());
        assert_eq!(touch.read().unwrap(), None);
        spi.done();
    }

    #[test]
    fn touch_in_the_middle_maps_to_screen_centre() {
        let mut t = conv(cmd::Z1, 800);
        t.extend(conv(cmd::Z2, 3000));
        t.extend(conv(cmd::X, 2050));
        t.extend(conv(cmd::Y, 2050));
        let mut spi = Mock::new(&t);
        let mut touch = Xpt2046::new(spi.clone(), Calibration::cyd_landscape());
        assert_eq!(touch.read().unwrap(), Some((160, 120)));
        spi.done();
    }

    #[test]
    fn positions_are_clamped_to_the_screen() {
        let c = Calibration::cyd_landscape();
        assert_eq!(
            c.to_screen(RawTouch {
                x: 0,
                y: 4095,
                pressure: 4000
            }),
            (0, 239)
        );
    }
}
