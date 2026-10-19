//! QR codes for the device and setup screens.
//!
//! The code is encoded into small stack buffers (no allocator) and sent to
//! the display in a single [`DrawTarget::fill_contiguous`] call: one SPI
//! window for the whole square, quiet zone included. Dark modules are black
//! on white, which is what phone cameras expect.

use embedded_graphics::{pixelcolor::Rgb565, prelude::*, primitives::Rectangle};
use heapless::String;
use qrcodegen_no_heap::{QrCode, QrCodeEcc, Version};

/// Light margin around the code, in modules.
const QUIET_ZONE: u32 = 2;
/// Largest version used: 45 x 45 modules, 154 bytes at the lowest correction.
const MAX_VERSION: Version = Version::new(7);
const BUFFER_LEN: usize = MAX_VERSION.buffer_len();

/// The text of a QR code that makes a phone join the open WiFi `ssid`.
///
/// Format `WIFI:T:nopass;S:<ssid>;;` with `\ ; , : "` escaped by a
/// backslash. An SSID made only of hex digits is put in quotes, as the
/// format requires so that it is not read as hex.
#[must_use]
pub fn wifi_join(ssid: &str) -> String<96> {
    let mut out = String::new();
    // 32 characters escaped are at most 64 bytes plus the 19 of the frame;
    // anything longer is cut, never panics.
    let _ = out.push_str("WIFI:T:nopass;S:");
    let quote = !ssid.is_empty() && ssid.chars().all(|c| c.is_ascii_hexdigit());
    if quote {
        let _ = out.push('"');
    }
    for c in ssid.chars() {
        if matches!(c, '\\' | ';' | ',' | ':' | '"') {
            let _ = out.push('\\');
        }
        let _ = out.push(c);
    }
    if quote {
        let _ = out.push('"');
    }
    let _ = out.push_str(";;");
    out
}

/// Encodes `text`, using the best error correction that does not need a
/// larger version than the data does anyway. `None` if it is too long.
fn encode<'a>(text: &str, temp: &mut [u8; BUFFER_LEN], out: &'a mut [u8; BUFFER_LEN]) -> Option<QrCode<'a>> {
    QrCode::encode_text(text, temp, out, QrCodeEcc::Low, Version::MIN, MAX_VERSION, None, true).ok()
}

/// Side of the square [`draw_qr`] would draw for `text` within `max_size`
/// pixels (quiet zone included); `0` if nothing can be drawn.
#[must_use]
pub fn qr_size(text: &str, max_size: u32) -> u32 {
    let (mut temp, mut out) = ([0; BUFFER_LEN], [0; BUFFER_LEN]);
    let Some(code) = encode(text, &mut temp, &mut out) else { return 0 };
    let modules = code.size() as u32 + 2 * QUIET_ZONE;
    modules * (max_size / modules)
}

/// Draws a QR code for `text` with its top left corner at `top_left`.
///
/// The code gets the largest whole number of pixels per module that fits
/// `max_size` including a two-module white quiet zone. Returns the side of
/// the drawn square, or `0` (nothing drawn) if the text is too long or
/// `max_size` is too small for one pixel per module.
pub fn draw_qr<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    text: &str,
    top_left: Point,
    max_size: u32,
) -> Result<u32, D::Error> {
    let (mut temp, mut out) = ([0; BUFFER_LEN], [0; BUFFER_LEN]);
    let Some(code) = encode(text, &mut temp, &mut out) else { return Ok(0) };
    let modules = code.size() as u32 + 2 * QUIET_ZONE;
    let scale = max_size / modules;
    if scale == 0 {
        return Ok(0);
    }
    let side = modules * scale;
    let quiet = (QUIET_ZONE * scale) as i32;
    let pixels = (0..side * side).map(|i| {
        let (x, y) = ((i % side) as i32 - quiet, (i / side) as i32 - quiet);
        let (mx, my) = (x.div_euclid(scale as i32), y.div_euclid(scale as i32));
        // Out of range (quiet zone) is light.
        if x >= 0 && y >= 0 && code.get_module(mx, my) { Rgb565::BLACK } else { Rgb565::WHITE }
    });
    d.fill_contiguous(&Rectangle::new(top_left, Size::new(side, side)), pixels)?;
    Ok(side)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use embedded_graphics_simulator::SimulatorDisplay;

    use super::*;

    const URL48: &str = "http://192.168.1.50/settings/aaaaaaaaaaaaaaaaaaa";

    fn canvas() -> SimulatorDisplay<Rgb565> {
        let mut d = SimulatorDisplay::new(Size::new(260, 260));
        d.clear(Rgb565::RED).unwrap();
        d
    }

    #[test]
    fn a_48_byte_url_encodes_and_never_exceeds_the_limit() {
        assert_eq!(URL48.len(), 48);
        for max in [40, 60, 99, 116, 131, 132, 200, 250] {
            let mut d = canvas();
            let side = draw_qr(&mut d, URL48, Point::new(3, 5), max).unwrap();
            assert!(side <= max, "{side} > {max}");
            assert_eq!(side, qr_size(URL48, max));
            if max >= 3 * 33 {
                assert!(side >= 3 * 33, "at least 3 px per module for {max}: {side}");
            }
        }
    }

    #[test]
    fn only_the_returned_square_is_touched_and_it_is_black_and_white() {
        let mut d = canvas();
        let (origin, side) = (Point::new(10, 20), 132);
        let drawn = draw_qr(&mut d, URL48, origin, side).unwrap();
        assert!(drawn > 0);
        let mut dark = 0;
        for y in 0..260 {
            for x in 0..260 {
                let p = Point::new(x, y);
                let inside = x >= 10 && y >= 20 && x < 10 + drawn as i32 && y < 20 + drawn as i32;
                let c = d.get_pixel(p);
                if inside {
                    assert!(c == Rgb565::BLACK || c == Rgb565::WHITE, "{p:?}");
                    dark += i32::from(c == Rgb565::BLACK);
                } else {
                    assert_eq!(c, Rgb565::RED, "{p:?} outside the square was touched");
                }
            }
        }
        assert!(dark > 100);
        // Quiet zone: the corner is white; the finder pattern starts after it.
        assert_eq!(d.get_pixel(origin), Rgb565::WHITE);
        let scale = drawn / qr_modules(URL48);
        let finder = origin + Point::new((2 * scale) as i32, (2 * scale) as i32);
        assert_eq!(d.get_pixel(finder), Rgb565::BLACK);
    }

    fn qr_modules(text: &str) -> u32 {
        let (mut t, mut o) = ([0; BUFFER_LEN], [0; BUFFER_LEN]);
        encode(text, &mut t, &mut o).unwrap().size() as u32 + 2 * QUIET_ZONE
    }

    #[test]
    fn too_small_or_too_long_draws_nothing() {
        let mut d = canvas();
        assert_eq!(draw_qr(&mut d, URL48, Point::zero(), 20).unwrap(), 0);
        let long = "x".repeat(400);
        assert_eq!(draw_qr(&mut d, &long, Point::zero(), 250).unwrap(), 0);
        assert_eq!(d.get_pixel(Point::zero()), Rgb565::RED);
    }

    #[test]
    fn the_join_string_escapes_special_characters() {
        assert_eq!(wifi_join("CYD-Air-1A2B").as_str(), "WIFI:T:nopass;S:CYD-Air-1A2B;;");
        assert_eq!(wifi_join(r#"a;b,c:d"e\f"#).as_str(), r#"WIFI:T:nopass;S:a\;b\,c\:d\"e\\f;;"#);
        assert_eq!(wifi_join("cafe").as_str(), r#"WIFI:T:nopass;S:"cafe";;"#);
        // The longest SSID, every character escaped, still fits
        let worst = "\\".repeat(32);
        assert!(wifi_join(&worst).ends_with("\\\\;;"));
    }

    #[test]
    fn a_wifi_join_string_fits_a_big_scale() {
        let side = qr_size("WIFI:T:nopass;S:CYD-Air-1A2B;;", 132);
        assert!(side >= 4 * 29, "{side}");
    }
}
