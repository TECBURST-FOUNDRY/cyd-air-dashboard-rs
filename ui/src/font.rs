//! Anti-aliased bitmap fonts and text drawing.
//!
//! Glyphs are rasterised from Noto Sans at build time (see `build.rs`) with
//! 8-bit coverage. Drawing blends each glyph pixel between the text colour
//! and a known background colour and sends the glyph's bounding box in one
//! [`DrawTarget::fill_contiguous`] call — one SPI window per glyph instead of
//! one per pixel.

use embedded_graphics::{pixelcolor::Rgb565, prelude::*, primitives::Rectangle};

/// One rasterised character.
#[derive(Debug)]
pub struct Glyph {
    /// The character.
    pub ch: char,
    /// Horizontal advance in pixels.
    pub advance: i32,
    /// Bitmap offset from the pen position.
    pub left: i32,
    /// Bitmap offset from the top of the line box.
    pub top: i32,
    /// Bitmap width.
    pub width: usize,
    /// Bitmap height.
    pub height: usize,
    /// Start of the bitmap in [`Font::coverage`].
    pub offset: usize,
}

/// A font: glyph table sorted by character plus coverage data.
#[derive(Debug)]
pub struct Font {
    /// Height of the line box (ascent + descent).
    pub height: i32,
    /// Distance from the top of the line box to the baseline.
    pub ascent: i32,
    /// Glyphs, sorted by [`Glyph::ch`].
    pub glyphs: &'static [Glyph],
    /// Coverage values 0..=255, row by row, for all glyphs.
    pub coverage: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/fonts.rs"));

impl Font {
    /// Glyph for `ch`, falling back to `?` for characters the font lacks.
    #[must_use]
    pub fn glyph(&self, ch: char) -> Option<&Glyph> {
        let find = |c: char| self.glyphs.binary_search_by(|g| g.ch.cmp(&c)).ok().map(|i| &self.glyphs[i]);
        find(ch).or_else(|| find('?'))
    }

    /// Width of `text` in pixels.
    #[must_use]
    pub fn width(&self, text: &str) -> u32 {
        let w: i32 = text.chars().filter_map(|c| self.glyph(c)).map(|g| g.advance).sum();
        w.max(0) as u32
    }
}

/// Horizontal anchor of a text position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// `x` is the left edge.
    Left,
    /// `x` is the centre.
    Center,
    /// `x` is the right edge.
    Right,
}

/// Blends `fg` over `bg` with coverage `a` (0..=255), per RGB565 channel.
#[must_use]
pub fn blend(fg: Rgb565, bg: Rgb565, a: u8) -> Rgb565 {
    match a {
        0 => bg,
        255 => fg,
        _ => {
            let a = u16::from(a);
            let mix = |f: u8, b: u8| ((u16::from(f) * a + u16::from(b) * (255 - a) + 127) / 255) as u8;
            Rgb565::new(mix(fg.r(), bg.r()), mix(fg.g(), bg.g()), mix(fg.b(), bg.b()))
        }
    }
}

/// How to draw a piece of text.
#[derive(Clone, Copy, Debug)]
pub struct TextStyle<'a> {
    /// Font to use.
    pub font: &'a Font,
    /// Text colour.
    pub color: Rgb565,
    /// Colour already on screen behind the text: edges are blended against
    /// it, nothing is read back from the display.
    pub background: Rgb565,
    /// Meaning of the `x` position.
    pub align: Align,
}

/// Draws `text` with its line box starting at `y`; returns the text width.
pub fn draw_text<D: DrawTarget<Color = Rgb565>>(
    target: &mut D,
    text: &str,
    x: i32,
    y: i32,
    style: &TextStyle<'_>,
) -> Result<u32, D::Error> {
    let font = style.font;
    let width = font.width(text);
    let mut pen = match style.align {
        Align::Left => x,
        Align::Center => x - width as i32 / 2,
        Align::Right => x - width as i32,
    };
    for ch in text.chars() {
        let Some(g) = font.glyph(ch) else { continue };
        if g.width > 0 && g.height > 0 {
            let area = Rectangle::new(
                Point::new(pen + g.left, y + g.top),
                Size::new(g.width as u32, g.height as u32),
            );
            let bitmap = &font.coverage[g.offset..g.offset + g.width * g.height];
            target.fill_contiguous(&area, bitmap.iter().map(|&a| blend(style.color, style.background, a)))?;
        }
        pen += g.advance;
    }
    Ok(width)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn every_font_has_sorted_glyphs_with_valid_bitmaps() {
        for font in [&SMALL, &TITLE, &NUMBERS] {
            assert!(font.glyphs.windows(2).all(|w| w[0].ch < w[1].ch));
            for g in font.glyphs {
                assert!(g.offset + g.width * g.height <= font.coverage.len(), "{:?}", g.ch);
            }
        }
    }

    #[test]
    fn text_fonts_cover_german_letters_and_degree_sign() {
        for font in [&SMALL, &TITLE] {
            for ch in "AZaz09°ÄÖÜäöüß".chars() {
                assert_eq!(font.glyph(ch).map(|g| g.ch), Some(ch));
            }
        }
        for ch in "-12,5 °C %".chars() {
            assert_eq!(NUMBERS.glyph(ch).map(|g| g.ch), Some(ch));
        }
    }

    #[test]
    fn unknown_characters_fall_back_to_question_mark() {
        assert_eq!(SMALL.glyph('€').map(|g| g.ch), Some('?'));
    }

    #[test]
    fn widths_grow_with_text_and_size() {
        assert_eq!(SMALL.width(""), 0);
        assert!(SMALL.width("Humidity") > SMALL.width("Hum"));
        assert!(TITLE.width("GOOD") > SMALL.width("GOOD"));
    }

    #[test]
    fn blending_hits_both_ends_and_the_middle() {
        assert_eq!(blend(Rgb565::WHITE, Rgb565::BLACK, 0), Rgb565::BLACK);
        assert_eq!(blend(Rgb565::WHITE, Rgb565::BLACK, 255), Rgb565::WHITE);
        assert_eq!(blend(Rgb565::WHITE, Rgb565::BLACK, 128), Rgb565::new(16, 32, 16));
    }
}
