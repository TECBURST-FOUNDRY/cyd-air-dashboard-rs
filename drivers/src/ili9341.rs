//! ILI9341 TFT controller (240×320, RGB565) over 4-wire SPI.
//!
//! Compared to general-purpose crates this driver is deliberately small and
//! adds one thing they lack: [`Ili9341::read_rect`] reads pixels back from the
//! controller's frame memory, which the firmware uses to stream screenshots
//! over the serial port.
//!
//! Reading needs a slow SPI clock (the ILI9341 allows about 6.6 MHz for
//! reads); the caller lowers the bus frequency around `read_rect`, see
//! [`Ili9341::bus_mut`].

use embedded_graphics::{
    Pixel,
    pixelcolor::{Rgb565, raw::RawU16},
    prelude::*,
    primitives::Rectangle,
};
use embedded_hal::{delay::DelayNs, digital::OutputPin, spi::SpiBus};

/// Controller commands used by this driver.
mod cmd {
    pub const SWRESET: u8 = 0x01;
    pub const SLPOUT: u8 = 0x11;
    pub const INVON: u8 = 0x21;
    pub const DISPON: u8 = 0x29;
    pub const CASET: u8 = 0x2A;
    pub const PASET: u8 = 0x2B;
    pub const RAMWR: u8 = 0x2C;
    pub const RAMRD: u8 = 0x2E;
    pub const MADCTL: u8 = 0x36;
    pub const COLMOD: u8 = 0x3A;
}

/// Power, gamma and timing setup sent after the reset, as `(command, data)`.
///
/// Taken byte for byte from TFT_eSPI's `ILI9341_2_DRIVER` sequence, which the
/// CYD needs: its Display Function Control (0xB6 = 08 82 27) sets the REV bit,
/// so the panel shows correct colours only together with INVON, and its
/// defaults define which MADCTL value is upright landscape.
const INIT_SEQUENCE: &[(u8, &[u8])] = &[
    (0xCF, &[0x00, 0xC1, 0x30]),
    (0xED, &[0x64, 0x03, 0x12, 0x81]),
    (0xE8, &[0x85, 0x00, 0x78]),
    (0xCB, &[0x39, 0x2C, 0x00, 0x34, 0x02]),
    (0xF7, &[0x20]),
    (0xEA, &[0x00, 0x00]),
    (0xC0, &[0x10]),       // power control 1
    (0xC1, &[0x00]),       // power control 2
    (0xC5, &[0x30, 0x30]), // VCOM control 1
    (0xC7, &[0xB7]),       // VCOM control 2
    (cmd::COLMOD, &[0x55]),
    (cmd::MADCTL, &[0x08]),
    (0xB1, &[0x00, 0x1A]),       // frame rate
    (0xB6, &[0x08, 0x82, 0x27]), // display function control
    (0xF2, &[0x00]),             // 3-gamma off
    (0x26, &[0x01]),             // gamma curve 1
    (
        0xE0,
        &[
            0x0F, 0x2A, 0x28, 0x08, 0x0E, 0x08, 0x54, 0xA9, 0x43, 0x0A, 0x0F, 0x00, 0x00, 0x00,
            0x00,
        ],
    ),
    (
        0xE1,
        &[
            0x00, 0x15, 0x17, 0x07, 0x11, 0x06, 0x2B, 0x56, 0x3C, 0x05, 0x10, 0x0F, 0x3F, 0x3F,
            0x0F,
        ],
    ),
    (cmd::PASET, &[0x00, 0x00, 0x01, 0x3F]),
    (cmd::CASET, &[0x00, 0x00, 0x00, 0xEF]),
];

/// MADCTL bits.
mod madctl {
    /// Row/column exchange: landscape.
    pub const MV: u8 = 0x20;
    /// Blue-green-red panel order.
    pub const BGR: u8 = 0x08;
}

/// Panel orientation and colour handling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Value written to MADCTL (scan direction and colour order).
    pub madctl: u8,
    /// Send INVON (the CYD panel shows inverted colours without it).
    pub invert: bool,
    /// Width in pixels after rotation.
    pub width: u16,
    /// Height in pixels after rotation.
    pub height: u16,
}

impl Config {
    /// Landscape 320×240 as used by the ESP32-2432S028R — TFT_eSPI rotation 1
    /// (row/column exchange, BGR) with colour inversion, the configuration the
    /// C++ firmware runs with. Only correct together with [`INIT_SEQUENCE`].
    #[must_use]
    pub const fn cyd_landscape() -> Self {
        Self {
            madctl: madctl::MV | madctl::BGR,
            invert: true,
            width: 320,
            height: 240,
        }
    }
}

/// Bus or pin failure.
#[derive(Debug, PartialEq, Eq)]
pub enum Error<S, P> {
    /// SPI transfer failed.
    Spi(S),
    /// Chip-select or data/command pin failed.
    Pin(P),
}

/// ILI9341 driver owning the SPI bus, chip select and data/command pins.
pub struct Ili9341<SPI, CS, DC> {
    spi: SPI,
    cs: CS,
    dc: DC,
    config: Config,
}

type Result<T, SPI, PIN> = core::result::Result<
    T,
    Error<
        <SPI as embedded_hal::spi::ErrorType>::Error,
        <PIN as embedded_hal::digital::ErrorType>::Error,
    >,
>;

/// Bytes buffered per SPI write while streaming pixels.
const CHUNK: usize = 128;

impl<SPI, CS, DC, PE> Ili9341<SPI, CS, DC>
where
    SPI: SpiBus,
    CS: OutputPin<Error = PE>,
    DC: OutputPin<Error = PE>,
{
    /// Wraps the bus and pins; call [`Self::init`] before drawing.
    pub fn new(spi: SPI, cs: CS, dc: DC, config: Config) -> Self {
        Self {
            spi,
            cs,
            dc,
            config,
        }
    }

    /// Resets the controller, runs [`INIT_SEQUENCE`], wakes it up and applies
    /// inversion and orientation from the [`Config`] (in TFT_eSPI's order).
    pub fn init(&mut self, delay: &mut impl DelayNs) -> Result<(), SPI, CS> {
        self.command(cmd::SWRESET, &[])?;
        delay.delay_ms(150);
        for (command, data) in INIT_SEQUENCE {
            self.command(*command, data)?;
        }
        self.command(cmd::SLPOUT, &[])?;
        delay.delay_ms(120);
        self.command(cmd::DISPON, &[])?;
        if self.config.invert {
            self.command(cmd::INVON, &[])?;
        }
        self.command(cmd::MADCTL, &[self.config.madctl])?;
        Ok(())
    }

    /// The SPI bus, e.g. to lower its clock around [`Self::read_rect`].
    pub fn bus_mut(&mut self) -> &mut SPI {
        &mut self.spi
    }

    /// Fills `area` (clipped to the screen) with pixels from `colors`.
    pub fn write_area(
        &mut self,
        area: &Rectangle,
        colors: impl IntoIterator<Item = Rgb565>,
    ) -> Result<(), SPI, CS> {
        let Some((x0, y0, x1, y1)) = self.clip(area) else {
            return Ok(());
        };
        self.set_window(x0, y0, x1, y1, cmd::RAMWR)?;
        self.stream(colors)
    }

    /// Reads `area` from the frame memory into `out` (row by row, at most
    /// `out.len()` pixels). Returns the number of pixels read.
    ///
    /// The controller answers with one dummy byte and then 18-bit colour as
    /// three bytes (upper 6 bits used); they are converted back to RGB565.
    pub fn read_rect(&mut self, area: &Rectangle, out: &mut [Rgb565]) -> Result<usize, SPI, CS> {
        let Some((x0, y0, x1, y1)) = self.clip(area) else {
            return Ok(0);
        };
        let count = (usize::from(x1 - x0) + 1) * (usize::from(y1 - y0) + 1);
        let count = count.min(out.len());

        self.command(cmd::CASET, &window_bytes(x0, x1))?;
        self.command(cmd::PASET, &window_bytes(y0, y1))?;

        self.select()?;
        let read = self.read_pixels(&mut out[..count]);
        self.deselect(read)?;
        Ok(count)
    }

    /// Reads the pixels of the window set before, with CS already low.
    fn read_pixels(&mut self, out: &mut [Rgb565]) -> Result<(), SPI, CS> {
        self.dc.set_low().map_err(Error::Pin)?;
        self.spi.write(&[cmd::RAMRD]).map_err(Error::Spi)?;
        self.spi.flush().map_err(Error::Spi)?;
        self.dc.set_high().map_err(Error::Pin)?;

        let mut dummy = [0u8; 1];
        self.spi.read(&mut dummy).map_err(Error::Spi)?;
        let mut rgb = [0u8; 3];
        for px in out.iter_mut() {
            self.spi.read(&mut rgb).map_err(Error::Spi)?;
            *px = rgb666_to_rgb565(rgb);
        }
        self.spi.flush().map_err(Error::Spi)
    }

    /// Pulls chip select low.
    fn select(&mut self) -> Result<(), SPI, CS> {
        self.cs.set_low().map_err(Error::Pin)
    }

    /// Releases chip select after a transfer, also when it failed: the
    /// transfer's error wins over a pin error.
    fn deselect(&mut self, transfer: Result<(), SPI, CS>) -> Result<(), SPI, CS> {
        let released = self.cs.set_high().map_err(Error::Pin);
        transfer.and(released)
    }

    fn clip(&self, area: &Rectangle) -> Option<(u16, u16, u16, u16)> {
        let screen = Rectangle::new(
            Point::zero(),
            Size::new(u32::from(self.config.width), u32::from(self.config.height)),
        );
        let visible = area.intersection(&screen);
        let bottom_right = visible.bottom_right()?;
        // Coordinates are inside the screen, so they fit into u16.
        Some((
            visible.top_left.x as u16,
            visible.top_left.y as u16,
            bottom_right.x as u16,
            bottom_right.y as u16,
        ))
    }

    fn set_window(
        &mut self,
        x0: u16,
        y0: u16,
        x1: u16,
        y1: u16,
        memory_cmd: u8,
    ) -> Result<(), SPI, CS> {
        self.command(cmd::CASET, &window_bytes(x0, x1))?;
        self.command(cmd::PASET, &window_bytes(y0, y1))?;
        self.command(memory_cmd, &[])
    }

    /// Sends pixels after RAMWR, chunked into fixed-size SPI writes.
    fn stream(&mut self, colors: impl IntoIterator<Item = Rgb565>) -> Result<(), SPI, CS> {
        self.select()?;
        let sent = self.send_pixels(colors);
        self.deselect(sent)
    }

    fn send_pixels(&mut self, colors: impl IntoIterator<Item = Rgb565>) -> Result<(), SPI, CS> {
        self.dc.set_high().map_err(Error::Pin)?;
        let mut buf = [0u8; CHUNK];
        let mut len = 0;
        for color in colors {
            let raw = RawU16::from(color).into_inner().to_be_bytes();
            buf[len] = raw[0];
            buf[len + 1] = raw[1];
            len += 2;
            if len == CHUNK {
                self.spi.write(&buf).map_err(Error::Spi)?;
                len = 0;
            }
        }
        if len > 0 {
            self.spi.write(&buf[..len]).map_err(Error::Spi)?;
        }
        self.spi.flush().map_err(Error::Spi)
    }

    fn command(&mut self, command: u8, data: &[u8]) -> Result<(), SPI, CS> {
        self.select()?;
        let sent = self.send_command(command, data);
        self.deselect(sent)
    }

    fn send_command(&mut self, command: u8, data: &[u8]) -> Result<(), SPI, CS> {
        self.dc.set_low().map_err(Error::Pin)?;
        self.spi.write(&[command]).map_err(Error::Spi)?;
        self.spi.flush().map_err(Error::Spi)?;
        if !data.is_empty() {
            self.dc.set_high().map_err(Error::Pin)?;
            self.spi.write(data).map_err(Error::Spi)?;
            self.spi.flush().map_err(Error::Spi)?;
        }
        Ok(())
    }
}

/// Start/end coordinates as sent with CASET/PASET.
fn window_bytes(start: u16, end: u16) -> [u8; 4] {
    let s = start.to_be_bytes();
    let e = end.to_be_bytes();
    [s[0], s[1], e[0], e[1]]
}

/// Converts the controller's 18-bit read-back format to RGB565.
#[must_use]
pub fn rgb666_to_rgb565(rgb: [u8; 3]) -> Rgb565 {
    Rgb565::new(rgb[0] >> 3, rgb[1] >> 2, rgb[2] >> 3)
}

impl<SPI, CS, DC, PE> OriginDimensions for Ili9341<SPI, CS, DC>
where
    SPI: SpiBus,
    CS: OutputPin<Error = PE>,
    DC: OutputPin<Error = PE>,
{
    fn size(&self) -> Size {
        Size::new(u32::from(self.config.width), u32::from(self.config.height))
    }
}

impl<SPI, CS, DC, PE> DrawTarget for Ili9341<SPI, CS, DC>
where
    SPI: SpiBus,
    CS: OutputPin<Error = PE>,
    DC: OutputPin<Error = PE>,
{
    type Color = Rgb565;
    type Error = Error<SPI::Error, PE>;

    fn draw_iter<I>(&mut self, pixels: I) -> core::result::Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(point, color) in pixels {
            self.write_area(&Rectangle::new(point, Size::new(1, 1)), [color])?;
        }
        Ok(())
    }

    fn fill_contiguous<I>(
        &mut self,
        area: &Rectangle,
        colors: I,
    ) -> core::result::Result<(), Self::Error>
    where
        I: IntoIterator<Item = Self::Color>,
    {
        let visible = area.intersection(&self.bounding_box());
        if visible == *area {
            return self.write_area(area, colors);
        }
        // Partly off-screen: drop the hidden pixels, keep the order.
        let width = area.size.width as i32;
        let filtered = colors.into_iter().enumerate().filter_map(|(i, c)| {
            let p = area.top_left + Point::new(i as i32 % width, i as i32 / width);
            visible.contains(p).then_some(c)
        });
        self.write_area(&visible, filtered)
    }

    fn fill_solid(
        &mut self,
        area: &Rectangle,
        color: Self::Color,
    ) -> core::result::Result<(), Self::Error> {
        let n = area.intersection(&self.bounding_box()).size;
        let count = (n.width * n.height) as usize;
        self.write_area(area, core::iter::repeat_n(color, count))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use embedded_hal_mock::eh1::delay::NoopDelay;
    use embedded_hal_mock::eh1::digital::{Mock as PinMock, State, Transaction as PinTx};
    use embedded_hal_mock::eh1::spi::{Mock as SpiMock, Transaction as SpiTx};
    use std::vec;
    use std::vec::Vec;

    /// Pin transactions for one command with optional data.
    fn cmd_pins(with_data: bool) -> (Vec<PinTx>, Vec<PinTx>) {
        let cs = vec![PinTx::set(State::Low), PinTx::set(State::High)];
        let mut dc = vec![PinTx::set(State::Low)];
        if with_data {
            dc.push(PinTx::set(State::High));
        }
        (cs, dc)
    }

    fn cmd_spi(command: u8, data: &[u8]) -> Vec<SpiTx<u8>> {
        let mut t = vec![SpiTx::write_vec(vec![command]), SpiTx::flush()];
        if !data.is_empty() {
            t.push(SpiTx::write_vec(data.to_vec()));
            t.push(SpiTx::flush());
        }
        t
    }

    #[test]
    fn init_matches_the_tft_espi_sequence_then_inversion_and_rotation_1() {
        let mut steps: Vec<(u8, &[u8])> = vec![(cmd::SWRESET, &[])];
        steps.extend(INIT_SEQUENCE.iter().copied());
        steps.extend([
            (cmd::SLPOUT, &[][..]),
            (cmd::DISPON, &[]),
            (cmd::INVON, &[]),
            (cmd::MADCTL, &[0x28]),
        ]);
        let (mut spi_t, mut cs_t, mut dc_t) = (Vec::new(), Vec::new(), Vec::new());
        for (c, d) in steps {
            spi_t.extend(cmd_spi(c, d));
            let (cs, dc) = cmd_pins(!d.is_empty());
            cs_t.extend(cs);
            dc_t.extend(dc);
        }
        let (mut spi, mut cs, mut dc) = (
            SpiMock::new(&spi_t),
            PinMock::new(&cs_t),
            PinMock::new(&dc_t),
        );
        let mut lcd = Ili9341::new(spi.clone(), cs.clone(), dc.clone(), Config::cyd_landscape());
        lcd.init(&mut NoopDelay::new()).unwrap();
        spi.done();
        cs.done();
        dc.done();
    }

    #[test]
    fn fill_solid_sets_window_and_streams_big_endian_pixels() {
        let color = Rgb565::new(31, 0, 0); // 0xF800
        let mut spi_t = Vec::new();
        spi_t.extend(cmd_spi(cmd::CASET, &[0, 10, 0, 11]));
        spi_t.extend(cmd_spi(cmd::PASET, &[0, 20, 0, 20]));
        spi_t.extend(cmd_spi(cmd::RAMWR, &[]));
        spi_t.push(SpiTx::write_vec(vec![0xF8, 0x00, 0xF8, 0x00]));
        spi_t.push(SpiTx::flush());
        let mut cs_t = Vec::new();
        let mut dc_t = Vec::new();
        for with_data in [true, true, false] {
            let (cs, dc) = cmd_pins(with_data);
            cs_t.extend(cs);
            dc_t.extend(dc);
        }
        cs_t.extend([PinTx::set(State::Low), PinTx::set(State::High)]);
        dc_t.push(PinTx::set(State::High));

        let (mut spi, mut cs, mut dc) = (
            SpiMock::new(&spi_t),
            PinMock::new(&cs_t),
            PinMock::new(&dc_t),
        );
        let mut lcd = Ili9341::new(spi.clone(), cs.clone(), dc.clone(), Config::cyd_landscape());
        lcd.fill_solid(&Rectangle::new(Point::new(10, 20), Size::new(2, 1)), color)
            .unwrap();
        spi.done();
        cs.done();
        dc.done();
    }

    /// A bus on which every write fails.
    struct DeadSpi;

    impl embedded_hal::spi::ErrorType for DeadSpi {
        type Error = embedded_hal::spi::ErrorKind;
    }

    impl SpiBus for DeadSpi {
        fn read(&mut self, _: &mut [u8]) -> core::result::Result<(), Self::Error> {
            Err(embedded_hal::spi::ErrorKind::Other)
        }
        fn write(&mut self, _: &[u8]) -> core::result::Result<(), Self::Error> {
            Err(embedded_hal::spi::ErrorKind::Other)
        }
        fn transfer(&mut self, _: &mut [u8], _: &[u8]) -> core::result::Result<(), Self::Error> {
            Err(embedded_hal::spi::ErrorKind::Other)
        }
        fn transfer_in_place(&mut self, _: &mut [u8]) -> core::result::Result<(), Self::Error> {
            Err(embedded_hal::spi::ErrorKind::Other)
        }
        fn flush(&mut self) -> core::result::Result<(), Self::Error> {
            Ok(())
        }
    }

    #[test]
    fn chip_select_is_released_after_an_spi_error() {
        // A command, a pixel stream and a read-back each fail on the first write.
        let cs_t = [PinTx::set(State::Low), PinTx::set(State::High)];
        let dc_t = [PinTx::set(State::Low)];
        let mut cs = PinMock::new(&cs_t);
        let mut dc = PinMock::new(&dc_t);
        let mut lcd = Ili9341::new(DeadSpi, cs.clone(), dc.clone(), Config::cyd_landscape());
        assert!(matches!(lcd.command(cmd::SWRESET, &[]), Err(Error::Spi(_))));
        cs.done();
        dc.done();

        let cs_t = [PinTx::set(State::Low), PinTx::set(State::High)];
        let dc_t = [PinTx::set(State::High)];
        let mut cs = PinMock::new(&cs_t);
        let mut dc = PinMock::new(&dc_t);
        let mut lcd = Ili9341::new(DeadSpi, cs.clone(), dc.clone(), Config::cyd_landscape());
        assert!(matches!(lcd.stream([Rgb565::WHITE]), Err(Error::Spi(_))));
        cs.done();
        dc.done();
    }

    #[test]
    fn drawing_outside_the_screen_is_clipped_away() {
        let (mut spi, mut cs, mut dc) = (SpiMock::new(&[]), PinMock::new(&[]), PinMock::new(&[]));
        let mut lcd = Ili9341::new(spi.clone(), cs.clone(), dc.clone(), Config::cyd_landscape());
        lcd.fill_solid(
            &Rectangle::new(Point::new(400, 10), Size::new(5, 5)),
            Rgb565::WHITE,
        )
        .unwrap();
        spi.done();
        cs.done();
        dc.done();
    }

    #[test]
    fn read_rect_skips_dummy_byte_and_converts_rgb666() {
        let mut spi_t = Vec::new();
        spi_t.extend(cmd_spi(cmd::CASET, &[0, 0, 0, 1]));
        spi_t.extend(cmd_spi(cmd::PASET, &[0, 0, 0, 0]));
        spi_t.push(SpiTx::write_vec(vec![cmd::RAMRD]));
        spi_t.push(SpiTx::flush());
        spi_t.push(SpiTx::read_vec(vec![0x00]));
        spi_t.push(SpiTx::read_vec(vec![0xFC, 0x00, 0x00])); // red
        spi_t.push(SpiTx::read_vec(vec![0x00, 0x00, 0xFC])); // blue
        spi_t.push(SpiTx::flush());
        let mut cs_t = Vec::new();
        let mut dc_t = Vec::new();
        for _ in 0..2 {
            let (cs, dc) = cmd_pins(true);
            cs_t.extend(cs);
            dc_t.extend(dc);
        }
        cs_t.extend([PinTx::set(State::Low), PinTx::set(State::High)]);
        dc_t.extend([PinTx::set(State::Low), PinTx::set(State::High)]);

        let (mut spi, mut cs, mut dc) = (
            SpiMock::new(&spi_t),
            PinMock::new(&cs_t),
            PinMock::new(&dc_t),
        );
        let mut lcd = Ili9341::new(spi.clone(), cs.clone(), dc.clone(), Config::cyd_landscape());
        let mut out = [Rgb565::BLACK; 2];
        let n = lcd
            .read_rect(&Rectangle::new(Point::zero(), Size::new(2, 1)), &mut out)
            .unwrap();
        assert_eq!(n, 2);
        assert_eq!(out, [Rgb565::new(31, 0, 0), Rgb565::new(0, 0, 31)]);
        spi.done();
        cs.done();
        dc.done();
    }

    #[test]
    fn rgb666_conversion_keeps_the_top_bits() {
        assert_eq!(rgb666_to_rgb565([0xFC, 0xFC, 0xFC]), Rgb565::WHITE);
        assert_eq!(
            rgb666_to_rgb565([0x84, 0x80, 0x84]),
            Rgb565::new(16, 32, 16)
        );
    }
}
