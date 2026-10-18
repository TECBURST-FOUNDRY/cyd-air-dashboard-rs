//! Colours, taken from the C++ firmware's palette.

use embedded_graphics::pixelcolor::Rgb565;

const fn c(raw: u16) -> Rgb565 {
    Rgb565::new((raw >> 11) as u8, ((raw >> 5) & 0x3F) as u8, (raw & 0x1F) as u8)
}

/// Screen background.
pub const BG: Rgb565 = c(0x0000);
/// Panel background.
pub const PANEL: Rgb565 = c(0x1082);
/// Separators and the empty scale.
pub const PANEL_LIGHT: Rgb565 = c(0x2104);
/// Primary text.
pub const TEXT: Rgb565 = c(0xFFFF);
/// Labels and secondary text (#989898, readable on the panels).
pub const TEXT_DIM: Rgb565 = c(0x9CD3);
/// Titles and accents.
pub const HEADER: Rgb565 = c(0x07FF);
/// Rating: very good / ideal.
pub const GOOD: Rgb565 = c(0x07E0);
/// Rating: good.
pub const OK: Rgb565 = c(0xAFE5);
/// Rating: moderate / slightly off.
pub const MODERATE: Rgb565 = c(0xFFE0);
/// Rating: poor / off.
pub const WARN: Rgb565 = c(0xFD20);
/// Rating: very poor.
pub const BAD: Rgb565 = c(0xF800);
/// Temperatures.
pub const TEMP: Rgb565 = c(0xFD20);
/// Humidity and rain.
pub const HUMIDITY: Rgb565 = c(0x07FF);
