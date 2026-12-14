//! Number, date and text formatting for the display.
//!
//! Every function returns a [`heapless::String`] (the short formatters a
//! [`Text`]); nothing allocates. If an output ever exceeded its capacity it is
//! cut at a character boundary rather than failing, which cannot happen for
//! the value ranges of this application.
//!
//! The display fonts contain only ASCII and `° Ä Ö Ü ß ä ö ü`; everything
//! produced here stays within that set.

use core::fmt::{self, Display, Write};

use heapless::String;

use crate::text::{Lang, strings};

/// Capacity of the strings returned by the short formatters.
pub const TEXT_CAPACITY: usize = 64;

/// A short display string.
pub type Text = String<TEXT_CAPACITY>;

/// Appends as many whole characters of `src` to `dst` as fit.
fn push_lossy<const N: usize>(dst: &mut String<N>, src: &str) {
    for c in src.chars() {
        if dst.push(c).is_err() {
            break;
        }
    }
}

/// Runs `build` on a fresh string; a capacity overflow keeps what fitted.
fn build<const N: usize>(build: impl FnOnce(&mut String<N>) -> fmt::Result) -> String<N> {
    let mut out = String::new();
    // An overflow leaves the already written prefix in place, by design.
    let _ = build(&mut out);
    out
}

/// Rounds half away from zero, like C's `lroundf`.
///
/// Use this wherever a value is compared with what is displayed, so both
/// round the same way. Values outside the `i32` range saturate.
#[must_use]
pub fn round_to_int(v: f32) -> i32 {
    libm::roundf(v) as i32
}

/// Writes `v` with a fixed number of decimals (at most 6), rounding half
/// away from zero and never printing a negative zero.
pub(crate) fn write_decimal(out: &mut impl Write, v: f32, decimals: u8, separator: char) -> fmt::Result {
    let decimals = u32::from(decimals.min(6));
    let scale = 10_u64.pow(decimals);
    // Round ourselves (half away from zero): a printf-style formatter would
    // round 12.5 to 12 and the same temperature would read differently in two
    // places. `f32` to `f64` and the scaling by a power of ten are exact for
    // the magnitudes used here.
    let scaled = libm::round(f64::from(v) * scale as f64);
    let magnitude = libm::fabs(scaled) as u64;
    if scaled < 0.0 && magnitude != 0 {
        out.write_char('-')?;
    }
    write!(out, "{}", magnitude / scale)?;
    if decimals > 0 {
        out.write_char(separator)?;
        write!(out, "{:0width$}", magnitude % scale, width = decimals as usize)?;
    }
    Ok(())
}

const fn separator(lang: Lang) -> char {
    match lang {
        Lang::En => '.',
        Lang::De => ',',
    }
}

/// Formats a number with `decimals` decimals: `"21.5"` in English, `"21,5"`
/// in German. Rounds half away from zero and never yields `"-0"`.
#[must_use]
pub fn decimal(v: f32, decimals: u8, lang: Lang) -> Text {
    build(|out| write_decimal(out, v, decimals, separator(lang)))
}

/// Formats a temperature: `"21.5 °C"`, or `"-- °C"` if not `valid`.
#[must_use]
pub fn temperature(v: f32, valid: bool, decimals: u8, lang: Lang) -> Text {
    build(|out| {
        if valid {
            write_decimal(out, v, decimals, separator(lang))?;
        } else {
            out.write_str("--")?;
        }
        out.write_str(" °C")
    })
}

/// Formats a percentage: `"53 %"`, or `"-- %"` if not `valid`.
#[must_use]
pub fn percent(v: f32, valid: bool) -> Text {
    build(|out| {
        if valid {
            write_decimal(out, v, 0, '.')?;
        } else {
            out.write_str("--")?;
        }
        out.write_str(" %")
    })
}

/// Converts a wind speed in m/s to whole km/h.
#[must_use]
pub fn wind_kmh(meters_per_second: f32) -> i32 {
    round_to_int(meters_per_second * 3.6)
}

/// Formats a wind speed: `"11 km/h"`, or `"-- km/h"` if not `valid`.
#[must_use]
pub fn wind(meters_per_second: f32, valid: bool) -> Text {
    build(|out| {
        if valid {
            write!(out, "{}", wind_kmh(meters_per_second))?;
        } else {
            out.write_str("--")?;
        }
        out.write_str(" km/h")
    })
}

/// Formats a rain probability (`0.0..=1.0`): from 10 % `"40 % rain"` /
/// `"40 % Regen"`, below that `"dry"` / `"trocken"`.
#[must_use]
pub fn rain_chance(probability: f32, lang: Lang) -> Text {
    let s = strings(lang);
    let percent = round_to_int(probability * 100.0);
    build(|out| if percent < 10 { out.write_str(s.dry) } else { write!(out, "{percent} % {}", s.rain) })
}

/// Formats a time of day as `"07:05"`.
#[must_use]
pub fn clock(hour: u8, minute: u8) -> Text {
    build(|out| write!(out, "{:02}:{:02}", hour % 24, minute % 60))
}

/// Formats a login code as two groups of three digits: `"012 345"`. Numbers
/// above 999 999 show their last six digits.
#[must_use]
pub fn login_code(code: u32) -> Text {
    let code = code % 1_000_000;
    build(|out| write!(out, "{:03} {:03}", code / 1000, code % 1000))
}

/// Formats seconds as `"1:42"` (minutes without a leading zero); at most
/// `"1092:15"`, the largest value of a `u16`.
#[must_use]
pub fn minutes_seconds(seconds: u16) -> Text {
    build(|out| write!(out, "{}:{:02}", seconds / 60, seconds % 60))
}

/// Formats a full hour: `"15:00"` in English, `"15 Uhr"` in German.
#[must_use]
pub fn hour(hour: u8, lang: Lang) -> Text {
    build(|out| match lang {
        Lang::En => write!(out, "{:02}:00", hour % 24),
        Lang::De => write!(out, "{} Uhr", hour % 24),
    })
}

/// Formats a date: `"Sat 18 Oct"` in English, `"Sa 18.10."` in German.
///
/// `weekday` counts from Sunday (0), `month0` from January (0); both wrap
/// around, so out-of-range values cannot panic.
#[must_use]
pub fn date(weekday: u8, mday: u8, month0: u8, lang: Lang) -> Text {
    let s = strings(lang);
    let day_name = s.weekdays[usize::from(weekday % 7)];
    let month = month0 % 12;
    build(|out| match lang {
        Lang::En => write!(out, "{day_name} {mday} {}", s.months[usize::from(month)]),
        Lang::De => write!(out, "{day_name} {mday}.{}.", month + 1),
    })
}

/// Replaces the number placeholder of a two-part template: with
/// `["CO2 approx. ", " ppm"]` and `650` this gives `"CO2 approx. 650 ppm"`.
/// The templates are the `[&str; 2]` fields of [`Strings`](crate::text::Strings).
#[must_use]
pub fn with_number(template: [&str; 2], number: impl Display) -> String<TEXT_CAPACITY> {
    build(|out| write!(out, "{}{number}{}", template[0], template[1]))
}

/// Capitalises the first letter (ASCII and `ä ö ü`).
///
/// The result is cut at a character boundary if it exceeds `N` bytes.
#[must_use]
pub fn capitalize_first<const N: usize>(s: &str) -> String<N> {
    let mut out = String::new();
    let mut chars = s.chars();
    if let Some(first) = chars.next() {
        let upper = match first {
            'a'..='z' => first.to_ascii_uppercase(),
            'ä' => 'Ä',
            'ö' => 'Ö',
            'ü' => 'Ü',
            other => other,
        };
        if out.push(upper).is_ok() {
            push_lossy(&mut out, chars.as_str());
        }
    }
    out
}

/// Shortens `s` to at most `max_width` pixels, ending in `"..."` when
/// something was cut. Cuts on character boundaries, never splits UTF-8.
///
/// `measure` returns the pixel width of a text (on the device: the TFT's
/// `textWidth`). Returns an empty string if not even one character plus the
/// dots fits.
#[must_use]
pub fn truncate_to_width<const N: usize>(
    s: &str,
    max_width: u32,
    measure: impl Fn(&str) -> u32,
) -> String<N> {
    let mut out = String::new();
    if measure(s) <= max_width {
        push_lossy(&mut out, s);
        return out;
    }
    // Keep ever fewer characters (at least one) until the text plus dots fits.
    for (len, _) in s.char_indices().rev() {
        if len == 0 {
            break;
        }
        let kept = s[..len].trim_end_matches(' ');
        let mut candidate: String<N> = String::new();
        push_lossy(&mut candidate, kept);
        push_lossy(&mut candidate, "...");
        if measure(&candidate) <= max_width {
            return candidate;
        }
    }
    out
}

/// Fits `s` into two lines of at most `max_width` pixels.
///
/// As many whole words as possible go into the first line; the rest is
/// truncated with [`truncate_to_width`] into the second. A text that fits on
/// one line leaves the second empty; a single over-long word is truncated on
/// the first line.
#[must_use]
pub fn wrap_two_lines<const N: usize>(
    s: &str,
    max_width: u32,
    measure: impl Fn(&str) -> u32,
) -> (String<N>, String<N>) {
    let mut line1 = String::new();
    let mut line2 = String::new();
    if measure(s) <= max_width {
        push_lossy(&mut line1, s);
        return (line1, line2);
    }

    // The last space such that everything before it still fits.
    let mut split = None;
    for (position, _) in s.match_indices(' ') {
        if measure(&s[..position]) > max_width {
            break;
        }
        split = Some(position);
    }

    match split {
        None => (truncate_to_width(s, max_width, &measure), line2),
        Some(position) => {
            push_lossy(&mut line1, &s[..position]);
            line2 = truncate_to_width(&s[position + 1..], max_width, &measure);
            (line1, line2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Lang::{De, En};

    /// Width = number of characters x 10 px (enough to test cutting and wrapping).
    fn fake_width(s: &str) -> u32 {
        s.chars().count() as u32 * 10
    }

    #[test]
    fn decimal_uses_language_separator() {
        assert_eq!(decimal(21.46, 1, De), "21,5");
        assert_eq!(decimal(21.46, 1, En), "21.5");
        assert_eq!(decimal(-3.0, 1, De), "-3,0");
        assert_eq!(decimal(-3.0, 1, En), "-3.0");
        assert_eq!(decimal(21.6, 0, De), "22");
        assert_eq!(decimal(7.0, 2, En), "7.00");
        assert_eq!(decimal(0.05, 2, En), "0.05");
    }

    #[test]
    fn no_negative_zero() {
        assert_eq!(decimal(-0.4, 0, De), "0");
        assert_eq!(decimal(-0.04, 1, De), "0,0");
        assert_eq!(decimal(-0.04, 1, En), "0.0");
        assert_eq!(decimal(-0.0, 0, En), "0");
    }

    #[test]
    fn temperature_formats() {
        assert_eq!(temperature(21.4, true, 0, De), "21 °C");
        assert_eq!(temperature(21.44, true, 1, De), "21,4 °C");
        assert_eq!(temperature(21.44, true, 1, En), "21.4 °C");
        assert_eq!(temperature(0.0, false, 0, De), "-- °C");
        assert_eq!(temperature(0.0, false, 1, En), "-- °C");
    }

    #[test]
    fn percent_formats() {
        assert_eq!(percent(52.6, true), "53 %");
        assert_eq!(percent(0.0, false), "-- %");
    }

    /// Round the same everywhere: halves always away from zero.
    #[test]
    fn decimal_rounds_half_away_from_zero() {
        assert_eq!(decimal(12.5, 0, De), "13");
        assert_eq!(decimal(-12.5, 0, De), "-13");
        assert_eq!(decimal(21.25, 1, De), "21,3");
        assert_eq!(decimal(12.5, 0, En).as_str(), std::format!("{}", round_to_int(12.5)));
    }

    #[test]
    fn rounding_matches_display() {
        // A cache comparison must round like the display does
        assert_eq!(round_to_int(54.6), 55);
        assert_eq!(round_to_int(54.4), 54);
        assert_eq!(round_to_int(-2.6), -3);
    }

    #[test]
    fn wind_in_kmh() {
        assert_eq!(wind_kmh(3.0), 11); // 10.8 km/h
        assert_eq!(wind_kmh(0.0), 0);
        assert_eq!(wind(3.0, true), "11 km/h");
        assert_eq!(wind(3.0, false), "-- km/h");
    }

    #[test]
    fn capitalize_first_letter() {
        let cap = |s| capitalize_first::<48>(s);
        assert_eq!(cap("leichter Regen"), "Leichter Regen");
        assert_eq!(cap("überwiegend bewölkt"), "Überwiegend bewölkt");
        assert_eq!(cap("ändernd"), "Ändernd");
        assert_eq!(cap("öl"), "Öl");
        assert_eq!(cap("Klar"), "Klar");
        assert_eq!(cap(""), "");
        assert_eq!(cap("ßen"), "ßen");
        assert_eq!(cap("1 test"), "1 test");
    }

    #[test]
    fn capitalize_first_cuts_at_char_boundary() {
        assert_eq!(capitalize_first::<3>("äöü"), "Ä");
        assert_eq!(capitalize_first::<4>("abcdef"), "Abcd");
    }

    #[test]
    fn rain_chance_formats() {
        assert_eq!(rain_chance(0.4, De), "40 % Regen");
        assert_eq!(rain_chance(0.4, En), "40 % rain");
        assert_eq!(rain_chance(1.0, De), "100 % Regen");
        assert_eq!(rain_chance(0.05, De), "trocken");
        assert_eq!(rain_chance(0.05, En), "dry");
        assert_eq!(rain_chance(0.10, En), "10 % rain");
        assert_eq!(rain_chance(0.09, En), "dry");
    }

    #[test]
    fn login_codes_have_two_groups_and_leading_zeros() {
        assert_eq!(login_code(123_456).as_str(), "123 456");
        assert_eq!(login_code(12_345).as_str(), "012 345");
        assert_eq!(login_code(0).as_str(), "000 000");
        assert_eq!(login_code(999_999).as_str(), "999 999");
        assert_eq!(login_code(1_234_567).as_str(), "234 567");
        assert_eq!(login_code(u32::MAX).as_str(), "967 295");
    }

    #[test]
    fn time_left_is_minutes_and_seconds() {
        assert_eq!(minutes_seconds(120).as_str(), "2:00");
        assert_eq!(minutes_seconds(102).as_str(), "1:42");
        assert_eq!(minutes_seconds(59).as_str(), "0:59");
        assert_eq!(minutes_seconds(1).as_str(), "0:01");
        assert_eq!(minutes_seconds(0).as_str(), "0:00");
        assert_eq!(minutes_seconds(u16::MAX).as_str(), "1092:15");
    }

    #[test]
    fn clock_and_date() {
        assert_eq!(clock(7, 5), "07:05");
        assert_eq!(hour(15, De), "15 Uhr");
        assert_eq!(hour(0, De), "0 Uhr");
        assert_eq!(hour(15, En), "15:00");
        assert_eq!(hour(0, En), "00:00");
        // weekday 6 = Saturday, month0 9 = October
        assert_eq!(date(6, 18, 9, De), "Sa 18.10.");
        assert_eq!(date(6, 18, 9, En), "Sat 18 Oct");
        assert_eq!(date(0, 1, 2, De), "So 1.3.");
        assert_eq!(date(0, 1, 2, En), "Sun 1 Mar");
        // out-of-range input wraps instead of panicking
        assert_eq!(date(13, 1, 14, En), "Sat 1 Mar");
    }

    #[test]
    fn number_templates() {
        let s = strings(De);
        assert_eq!(with_number(s.eco2_summary, 650), "CO2 ca. 650 ppm");
        assert_eq!(with_number(strings(En).tvoc_summary, 42), "Gases 42 ppb");
        assert_eq!(with_number(s.detail_warming_up, 3), "Luftsensor: Werte in ca. 3 Min. verlässlich");
    }

    #[test]
    fn truncate_keeps_short_text() {
        assert_eq!(truncate_to_width::<32>("Regen", 100, fake_width), "Regen");
    }

    #[test]
    fn truncate_adds_ellipsis_on_codepoints() {
        // 10 px per character, 80 px -> 5 characters + "..."
        assert_eq!(truncate_to_width::<32>("Überwiegend bewölkt", 80, fake_width), "Überw...");
        assert_eq!(truncate_to_width::<32>("abc", 0, fake_width), "");
    }

    #[test]
    fn truncate_drops_trailing_space_before_dots() {
        assert_eq!(truncate_to_width::<32>("Mit Regen", 60, fake_width), "Mit...");
    }

    #[test]
    fn wrap_two_lines_cases() {
        let wrap = |s, w| wrap_two_lines::<32>(s, w, fake_width);

        let (l1, l2) = wrap("Überwiegend bewölkt", 120);
        assert_eq!((l1.as_str(), l2.as_str()), ("Überwiegend", "bewölkt"));

        let (l1, l2) = wrap("Klarer Himmel", 200);
        assert_eq!((l1.as_str(), l2.as_str()), ("Klarer Himmel", ""));

        // second line too long -> truncated
        let (l1, l2) = wrap("Gewitter mit starkem Regen", 100);
        assert_eq!((l1.as_str(), l2.as_str()), ("Gewitter", "mit sta..."));

        // a single over-long word is truncated on the first line
        let (l1, l2) = wrap("Gewitterwarnung", 80);
        assert_eq!((l1.as_str(), l2.as_str()), ("Gewit...", ""));
    }
}
