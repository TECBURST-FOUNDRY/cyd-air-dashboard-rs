//! Calendar conversion, time zones and retry timing.
//!
//! The firmware keeps Unix time (seconds) from NTP and a POSIX `TZ` rule such
//! as [`TIMEZONE_GERMANY`]; [`TzRule::to_local`] turns one into the other
//! including daylight saving time. No operating system and no `tzdata` is
//! involved.
//!
//! Intervals are plain `u64` millisecond arithmetic (for example Embassy's
//! `Instant::as_millis`); a `u64` millisecond counter does not wrap in any
//! realistic uptime.

use core::fmt;

/// Central European Time with automatic daylight saving time (POSIX `TZ`
/// rule): summer time from the last Sunday in March 02:00 to the last Sunday
/// in October 03:00.
pub const TIMEZONE_GERMANY: &str = "CET-1CEST,M3.5.0,M10.5.0/3";

const SECONDS_PER_DAY: i64 = 86_400;

// ---------------------------------------------------------------------------
// Civil calendar (proleptic Gregorian), after Howard Hinnant's algorithms.
// ---------------------------------------------------------------------------

/// Whether `year` is a leap year.
#[must_use]
pub const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Number of days in `month` (1..=12) of `year`; `0` for an invalid month.
#[must_use]
pub const fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 for a civil date (`month` 1..=12, `day` 1..=31).
#[must_use]
pub const fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let month = month as i64;
    let year = year as i64 - if month <= 2 { 1 } else { 0 };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day as i64 - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Civil date `(year, month 1..=12, day 1..=31)` for days since 1970-01-01.
#[must_use]
pub const fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    (year as i32, month as u8, day as u8)
}

/// Weekday for days since 1970-01-01, `0` = Sunday ... `6` = Saturday.
#[must_use]
pub const fn weekday_from_days(days: i64) -> u8 {
    // 1970-01-01 was a Thursday (4).
    (days + 4).rem_euclid(7) as u8
}

/// A civil date and time in some zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    /// Year, e.g. `2026`.
    pub year: i32,
    /// Month, `1` (January) to `12`.
    pub month: u8,
    /// Day of the month, `1` to `31`.
    pub day: u8,
    /// Hour, `0` to `23`.
    pub hour: u8,
    /// Minute, `0` to `59`.
    pub minute: u8,
    /// Second, `0` to `59`.
    pub second: u8,
    /// Weekday, `0` = Sunday ... `6` = Saturday.
    pub weekday: u8,
    /// Whether daylight saving time is in effect.
    pub is_dst: bool,
}

impl LocalDateTime {
    /// The month counted from `0` (January), as [`crate::format::date`]
    /// expects it.
    #[must_use]
    pub const fn month0(&self) -> u8 {
        self.month - 1
    }

    /// Converts Unix seconds to UTC civil time (`is_dst` is `false`).
    #[must_use]
    pub const fn from_unix_utc(unix_secs: i64) -> Self {
        Self::from_unix_offset(unix_secs, 0, false)
    }

    const fn from_unix_offset(unix_secs: i64, offset_secs: i32, is_dst: bool) -> Self {
        let local = unix_secs + offset_secs as i64;
        let days = local.div_euclid(SECONDS_PER_DAY);
        let second_of_day = local.rem_euclid(SECONDS_PER_DAY) as u32;
        let (year, month, day) = civil_from_days(days);
        Self {
            year,
            month,
            day,
            hour: (second_of_day / 3600) as u8,
            minute: (second_of_day % 3600 / 60) as u8,
            second: (second_of_day % 60) as u8,
            weekday: weekday_from_days(days),
            is_dst,
        }
    }
}

// ---------------------------------------------------------------------------
// POSIX TZ rules
// ---------------------------------------------------------------------------

/// Why a `TZ` string could not be parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TzError {
    /// A zone abbreviation is missing or malformed (letters, at least three,
    /// or quoted in `<...>`).
    InvalidName,
    /// A UTC offset is missing or malformed.
    InvalidOffset,
    /// A daylight saving rule is malformed or out of range.
    InvalidRule,
    /// A rule form other than `Mm.w.d` (`Jn` and `n`) is not supported.
    UnsupportedRule,
    /// Characters remain after a complete rule.
    TrailingInput,
}

impl fmt::Display for TzError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidName => "invalid zone name in TZ string",
            Self::InvalidOffset => "invalid UTC offset in TZ string",
            Self::InvalidRule => "invalid daylight saving rule in TZ string",
            Self::UnsupportedRule => "only Mm.w.d daylight saving rules are supported",
            Self::TrailingInput => "unexpected characters at the end of TZ string",
        })
    }
}

impl core::error::Error for TzError {}

/// One daylight saving transition: "week `week` of `month`, on `weekday`, at
/// `time` seconds after midnight local wall-clock time".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Transition {
    month: u8,
    /// 1..=5, where 5 means the last such weekday of the month.
    week: u8,
    /// 0 = Sunday.
    weekday: u8,
    /// Seconds after local midnight; may be negative or beyond a day.
    time: i32,
}

impl Transition {
    /// Days since 1970-01-01 of the transition date in `year`.
    fn day_in(&self, year: i32) -> i64 {
        let first = days_from_civil(year, self.month, 1);
        let first_weekday = i64::from(weekday_from_days(first));
        let until_weekday = (i64::from(self.weekday) - first_weekday).rem_euclid(7);
        let mut day = 1 + until_weekday + (i64::from(self.week) - 1) * 7;
        if day > i64::from(days_in_month(year, self.month)) {
            day -= 7; // "5" means the last one
        }
        first + day - 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Dst {
    /// Seconds east of UTC while daylight saving time is in effect.
    offset: i32,
    start: Transition,
    end: Transition,
}

/// A POSIX time zone rule: a standard offset and optionally yearly daylight
/// saving time.
///
/// Supported syntax: `STDoffset[DST[offset][,start[/time],end[/time]]]` with
/// `Mm.w.d` rules, for example `"CET-1CEST,M3.5.0,M10.5.0/3"`,
/// `"EST5EDT,M3.2.0,M11.1.0"`, `"UTC0"` or `"JST-9"`. Zone abbreviations are
/// validated but not kept. Without explicit rules the US rules
/// (`M3.2.0,M11.1.0`) apply, as in glibc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TzRule {
    /// Seconds east of UTC in standard time.
    std_offset: i32,
    dst: Option<Dst>,
}

struct Parser<'a> {
    rest: &'a [u8],
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.rest.first().copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.rest = &self.rest[1..];
            true
        } else {
            false
        }
    }

    /// Reads one to `max_digits` decimal digits.
    fn number(&mut self, max_digits: usize) -> Option<u32> {
        let digits = self.rest.iter().take(max_digits).take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        let value = self.rest[..digits].iter().fold(0_u32, |acc, b| acc * 10 + u32::from(b - b'0'));
        self.rest = &self.rest[digits..];
        Some(value)
    }

    /// A zone abbreviation: three or more letters, or text in `<...>`.
    fn name(&mut self) -> Result<(), TzError> {
        if self.eat(b'<') {
            let len = self
                .rest
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || **b == b'+' || **b == b'-')
                .count();
            if len == 0 {
                return Err(TzError::InvalidName);
            }
            self.rest = &self.rest[len..];
            return if self.eat(b'>') { Ok(()) } else { Err(TzError::InvalidName) };
        }
        let len = self.rest.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        if len < 3 {
            return Err(TzError::InvalidName);
        }
        self.rest = &self.rest[len..];
        Ok(())
    }

    /// `[+-]hh[:mm[:ss]]` in seconds, hours up to `max_hours`.
    fn clock_time(&mut self, max_hours: u32) -> Option<i32> {
        let negative = if self.eat(b'-') {
            true
        } else {
            self.eat(b'+');
            false
        };
        let hours = self.number(3)?;
        let (minutes, seconds) = if self.eat(b':') {
            let minutes = self.number(2)?;
            let seconds = if self.eat(b':') { self.number(2)? } else { 0 };
            (minutes, seconds)
        } else {
            (0, 0)
        };
        if hours > max_hours || minutes > 59 || seconds > 59 {
            return None;
        }
        let total = (hours * 3600 + minutes * 60 + seconds) as i32;
        Some(if negative { -total } else { total })
    }

    /// A UTC offset in POSIX notation (positive = west of Greenwich) as
    /// seconds east of UTC.
    fn utc_offset(&mut self) -> Result<i32, TzError> {
        self.clock_time(24).map(|west| -west).ok_or(TzError::InvalidOffset)
    }

    fn transition(&mut self) -> Result<Transition, TzError> {
        if !self.eat(b'M') {
            return match self.peek() {
                Some(b'J' | b'0'..=b'9') => Err(TzError::UnsupportedRule),
                _ => Err(TzError::InvalidRule),
            };
        }
        let month = self.number(2).ok_or(TzError::InvalidRule)?;
        if !self.eat(b'.') {
            return Err(TzError::InvalidRule);
        }
        let week = self.number(1).ok_or(TzError::InvalidRule)?;
        if !self.eat(b'.') {
            return Err(TzError::InvalidRule);
        }
        let weekday = self.number(1).ok_or(TzError::InvalidRule)?;
        if !(1..=12).contains(&month) || !(1..=5).contains(&week) || weekday > 6 {
            return Err(TzError::InvalidRule);
        }
        let time = if self.eat(b'/') { self.clock_time(167).ok_or(TzError::InvalidRule)? } else { 2 * 3600 };
        Ok(Transition { month: month as u8, week: week as u8, weekday: weekday as u8, time })
    }
}

impl TzRule {
    /// A zone without daylight saving time, `offset_secs` east of UTC.
    #[must_use]
    pub const fn fixed(offset_secs: i32) -> Self {
        Self { std_offset: offset_secs, dst: None }
    }

    /// Parses a POSIX `TZ` string.
    ///
    /// # Errors
    ///
    /// A [`TzError`] describing the first problem found; see the type
    /// documentation for the supported syntax.
    pub fn parse(rule: &str) -> Result<Self, TzError> {
        let mut p = Parser { rest: rule.as_bytes() };

        p.name()?;
        let std_offset = p.utc_offset()?;
        if p.peek().is_none() {
            return Ok(Self::fixed(std_offset));
        }

        p.name()?;
        let dst_offset = match p.peek() {
            Some(b'+' | b'-' | b'0'..=b'9') => p.utc_offset()?,
            _ => std_offset + 3600,
        };
        let (start, end) = if p.peek().is_none() {
            // No rules given: the US rules, as glibc does.
            let default = |month, week| Transition { month, week, weekday: 0, time: 2 * 3600 };
            (default(3, 2), default(11, 1))
        } else {
            if !p.eat(b',') {
                return Err(TzError::InvalidRule);
            }
            let start = p.transition()?;
            if !p.eat(b',') {
                return Err(TzError::InvalidRule);
            }
            (start, p.transition()?)
        };
        if p.peek().is_some() {
            return Err(TzError::TrailingInput);
        }

        Ok(Self { std_offset, dst: Some(Dst { offset: dst_offset, start, end }) })
    }

    /// Whether daylight saving time is in effect at `unix_secs`.
    #[must_use]
    pub fn is_dst(&self, unix_secs: i64) -> bool {
        let Some(dst) = self.dst else {
            return false;
        };
        let (year, _, _) =
            civil_from_days((unix_secs + i64::from(self.std_offset)).div_euclid(SECONDS_PER_DAY));
        // The start is given in standard time, the end in daylight time.
        let start =
            dst.start.day_in(year) * SECONDS_PER_DAY + i64::from(dst.start.time) - i64::from(self.std_offset);
        let end = dst.end.day_in(year) * SECONDS_PER_DAY + i64::from(dst.end.time) - i64::from(dst.offset);
        match start.cmp(&end) {
            core::cmp::Ordering::Less => unix_secs >= start && unix_secs < end,
            // Southern hemisphere: daylight saving time spans the new year.
            core::cmp::Ordering::Greater => unix_secs >= start || unix_secs < end,
            core::cmp::Ordering::Equal => false,
        }
    }

    /// Seconds east of UTC at `unix_secs`.
    #[must_use]
    pub fn utc_offset_at(&self, unix_secs: i64) -> i32 {
        match self.dst {
            Some(dst) if self.is_dst(unix_secs) => dst.offset,
            _ => self.std_offset,
        }
    }

    /// Converts Unix seconds to local civil time.
    #[must_use]
    pub fn to_local(&self, unix_secs: i64) -> LocalDateTime {
        let is_dst = self.is_dst(unix_secs);
        LocalDateTime::from_unix_offset(unix_secs, self.utc_offset_at(unix_secs), is_dst)
    }
}

// ---------------------------------------------------------------------------
// Intervals and backoff
// ---------------------------------------------------------------------------

/// `true` if at least `interval_ms` have passed since `last_ms`.
#[must_use]
pub const fn is_due(now_ms: u64, last_ms: u64, interval_ms: u64) -> bool {
    now_ms.saturating_sub(last_ms) >= interval_ms
}

/// Whole minutes between `since_ms` and `now_ms`.
#[must_use]
pub const fn age_minutes(now_ms: u64, since_ms: u64) -> u64 {
    now_ms.saturating_sub(since_ms) / 60_000
}

/// A delay that doubles on every failure, up to a maximum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backoff {
    min: u64,
    max: u64,
    current: u64,
}

impl Backoff {
    /// A backoff starting at `min` milliseconds and capped at `max`.
    #[must_use]
    pub const fn new(min: u64, max: u64) -> Self {
        Self { min, max, current: min }
    }

    /// The current delay in milliseconds.
    #[must_use]
    pub const fn current(&self) -> u64 {
        self.current
    }

    /// Doubles the delay (up to the maximum) and returns the new value.
    ///
    /// Named `next` for symmetry with `current` and `reset`; a backoff is not
    /// an iterator.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> u64 {
        self.current = if self.current > self.max / 2 { self.max } else { self.current * 2 };
        self.current
    }

    /// Goes back to the minimum after a success.
    pub fn reset(&mut self) {
        self.current = self.min;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(y: i32, mo: u8, d: u8, h: i64, mi: i64, s: i64) -> i64 {
        days_from_civil(y, mo, d) * SECONDS_PER_DAY + h * 3600 + mi * 60 + s
    }

    fn local(rule: &str, unix: i64) -> (u8, u8, u8, bool) {
        let t = TzRule::parse(rule).unwrap().to_local(unix);
        (t.day, t.hour, t.minute, t.is_dst)
    }

    #[test]
    fn civil_conversion_round_trips() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        for days in (-800_000..800_000).step_by(37) {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
            assert!((1..=12).contains(&m) && (1..=days_in_month(y, m)).contains(&d));
        }
    }

    #[test]
    fn utc_conversion_matches_reference_values() {
        let t = LocalDateTime::from_unix_utc(-1);
        assert_eq!(
            (t.year, t.month, t.day, t.hour, t.minute, t.second, t.weekday),
            (1969, 12, 31, 23, 59, 59, 3)
        );
        let t = LocalDateTime::from_unix_utc(951_825_600);
        assert_eq!((t.year, t.month, t.day, t.hour, t.weekday), (2000, 2, 29, 12, 2));
        let t = LocalDateTime::from_unix_utc(1_709_251_199);
        assert_eq!(
            (t.year, t.month, t.day, t.hour, t.minute, t.second, t.weekday),
            (2024, 2, 29, 23, 59, 59, 4)
        );
        let t = LocalDateTime::from_unix_utc(4_107_542_400);
        assert_eq!((t.year, t.month, t.day, t.weekday), (2100, 3, 1, 1)); // 2100 is not a leap year
        let t = LocalDateTime::from_unix_utc(1_792_326_896);
        assert_eq!(
            (t.year, t.month, t.day, t.hour, t.minute, t.second, t.weekday),
            (2026, 10, 18, 12, 34, 56, 0)
        );
        assert_eq!(t.month0(), 9);
        assert!(!t.is_dst);
    }

    #[test]
    fn leap_years() {
        assert!(is_leap_year(2000) && is_leap_year(2024));
        assert!(!is_leap_year(1900) && !is_leap_year(2100) && !is_leap_year(2026));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 13), 0);
    }

    // Issue #3: summer and winter time must switch automatically
    #[test]
    fn timezone_switches_dst() {
        let rule = TzRule::parse(TIMEZONE_GERMANY).unwrap();

        let summer = rule.to_local(utc(2026, 7, 1, 12, 0, 0));
        assert_eq!((summer.hour, summer.is_dst), (14, true));

        let winter = rule.to_local(utc(2026, 12, 1, 12, 0, 0));
        assert_eq!((winter.hour, winter.is_dst), (13, false));

        // End of summer time, 25.10.2026 01:00 UTC: 02:59 CEST -> 02:00 CET
        let before = rule.to_local(utc(2026, 10, 25, 0, 59, 0));
        assert_eq!((before.hour, before.minute, before.is_dst), (2, 59, true));
        let after = rule.to_local(utc(2026, 10, 25, 1, 0, 0));
        assert_eq!((after.hour, after.minute, after.is_dst), (2, 0, false));

        // Start of summer time, 29.03.2026 01:00 UTC: 01:59 CET -> 03:00 CEST
        let before = rule.to_local(utc(2026, 3, 29, 0, 59, 59));
        assert_eq!((before.hour, before.minute, before.is_dst), (1, 59, false));
        let after = rule.to_local(utc(2026, 3, 29, 1, 0, 0));
        assert_eq!((after.hour, after.minute, after.is_dst), (3, 0, true));
        assert_eq!(after.weekday, 0); // Sunday
    }

    #[test]
    fn eu_transitions_in_other_years() {
        // Last Sunday of March 2027 is the 28th, last Sunday of October 2027 the 31st.
        assert_eq!(local(TIMEZONE_GERMANY, utc(2027, 3, 28, 0, 59, 59)), (28, 1, 59, false));
        assert_eq!(local(TIMEZONE_GERMANY, utc(2027, 3, 28, 1, 0, 0)), (28, 3, 0, true));
        assert_eq!(local(TIMEZONE_GERMANY, utc(2027, 10, 31, 0, 59, 59)), (31, 2, 59, true));
        assert_eq!(local(TIMEZONE_GERMANY, utc(2027, 10, 31, 1, 0, 0)), (31, 2, 0, false));
    }

    #[test]
    fn us_transitions() {
        let est = "EST5EDT,M3.2.0,M11.1.0";
        // 8 March 2026, 02:00 EST = 07:00 UTC
        assert_eq!(local(est, utc(2026, 3, 8, 6, 59, 59)), (8, 1, 59, false));
        assert_eq!(local(est, utc(2026, 3, 8, 7, 0, 0)), (8, 3, 0, true));
        // 1 November 2026, 02:00 EDT = 06:00 UTC
        assert_eq!(local(est, utc(2026, 11, 1, 5, 59, 59)), (1, 1, 59, true));
        assert_eq!(local(est, utc(2026, 11, 1, 6, 0, 0)), (1, 1, 0, false));
        // The default rules are the US rules
        assert_eq!(TzRule::parse("EST5EDT"), TzRule::parse(est));
    }

    #[test]
    fn southern_hemisphere_spans_new_year() {
        let sydney = "AEST-10AEDT,M10.1.0,M4.1.0/3";
        assert_eq!(local(sydney, utc(2026, 10, 3, 15, 59, 59)), (4, 1, 59, false));
        assert_eq!(local(sydney, utc(2026, 10, 3, 16, 0, 0)), (4, 3, 0, true));
        assert_eq!(local(sydney, utc(2026, 4, 4, 15, 59, 59)), (5, 2, 59, true));
        assert_eq!(local(sydney, utc(2026, 4, 4, 16, 0, 0)), (5, 2, 0, false));
        // January is summer, July winter
        assert_eq!(local(sydney, utc(2026, 1, 15, 12, 0, 0)), (15, 23, 0, true));
        assert_eq!(local(sydney, utc(2026, 7, 15, 12, 0, 0)), (15, 22, 0, false));
        // right after New Year in the south the rule from the previous start is still active
        assert!(TzRule::parse(sydney).unwrap().is_dst(utc(2027, 1, 1, 0, 0, 0)));
    }

    #[test]
    fn fixed_zones() {
        assert_eq!(local("UTC0", utc(2026, 10, 18, 23, 59, 59)), (18, 23, 59, false));
        assert_eq!(local("JST-9", utc(2026, 7, 1, 12, 0, 0)), (1, 21, 0, false));
        assert_eq!(local("<+0530>-5:30", utc(2026, 7, 1, 12, 0, 0)), (1, 17, 30, false));
        assert_eq!(local("NST3:30", utc(2026, 7, 1, 12, 0, 0)), (1, 8, 30, false));
        assert_eq!(TzRule::parse("JST-9").unwrap(), TzRule::fixed(9 * 3600));
    }

    #[test]
    fn explicit_dst_offset_and_negative_times() {
        // Lord Howe style half-hour shift
        let rule = TzRule::parse("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0").unwrap();
        assert_eq!(rule.utc_offset_at(utc(2026, 1, 15, 0, 0, 0)), 11 * 3600);
        assert_eq!(rule.utc_offset_at(utc(2026, 7, 15, 0, 0, 0)), 10 * 3600 + 1800);
        // Transition time may be negative (extended POSIX)
        assert!(TzRule::parse("CET-1CEST,M3.5.0/-1,M10.5.0/3").is_ok());
    }

    #[test]
    fn invalid_strings_are_rejected() {
        assert_eq!(TzRule::parse(""), Err(TzError::InvalidName));
        assert_eq!(TzRule::parse("CE"), Err(TzError::InvalidName));
        assert_eq!(TzRule::parse("CET"), Err(TzError::InvalidOffset));
        assert_eq!(TzRule::parse("CET-x"), Err(TzError::InvalidOffset));
        assert_eq!(TzRule::parse("CET-99"), Err(TzError::InvalidOffset));
        assert_eq!(TzRule::parse("CET-1:99"), Err(TzError::InvalidOffset));
        assert_eq!(TzRule::parse("<CET-1"), Err(TzError::InvalidName));
        assert_eq!(TzRule::parse("CET-1CEST,M3.5.0"), Err(TzError::InvalidRule));
        assert_eq!(TzRule::parse("CET-1CEST;M3.5.0,M10.5.0"), Err(TzError::InvalidRule));
        assert_eq!(TzRule::parse("CET-1CEST,M13.5.0,M10.5.0"), Err(TzError::InvalidRule));
        assert_eq!(TzRule::parse("CET-1CEST,M3.6.0,M10.5.0"), Err(TzError::InvalidRule));
        assert_eq!(TzRule::parse("CET-1CEST,M3.5.7,M10.5.0"), Err(TzError::InvalidRule));
        assert_eq!(TzRule::parse("CET-1CEST,M3.5.0/,M10.5.0"), Err(TzError::InvalidRule));
        assert_eq!(TzRule::parse("CET-1CEST,J60,J300"), Err(TzError::UnsupportedRule));
        assert_eq!(TzRule::parse("CET-1CEST,60,300"), Err(TzError::UnsupportedRule));
        assert_eq!(TzRule::parse("CET-1CEST,M3.5.0,M10.5.0x"), Err(TzError::TrailingInput));
        assert_eq!(TzRule::parse("UTC0 "), Err(TzError::InvalidName));
    }

    #[test]
    fn is_due_compares_elapsed_time() {
        assert!(is_due(1000, 0, 1000));
        assert!(!is_due(999, 0, 1000));
        // a clock that is somehow behind never counts as due
        assert!(!is_due(5, 10, 1));
    }

    #[test]
    fn age_in_minutes() {
        assert_eq!(age_minutes(60_000, 30_000), 0);
        assert_eq!(age_minutes(20 * 60_000 + 5, 0), 20);
    }

    #[test]
    fn backoff_doubles_up_to_max() {
        let mut b = Backoff::new(30_000, 300_000);
        assert_eq!(b.current(), 30_000);
        assert_eq!(b.next(), 60_000);
        assert_eq!(b.next(), 120_000);
        assert_eq!(b.next(), 240_000);
        assert_eq!(b.next(), 300_000);
        assert_eq!(b.next(), 300_000);
        b.reset();
        assert_eq!(b.current(), 30_000);
    }
}
