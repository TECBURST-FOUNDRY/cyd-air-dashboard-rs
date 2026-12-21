//! Login to the settings: a code on the display proves presence.
//!
//! The state machine behind `docs/design/settings-login.md`. Time (`now_ms`,
//! milliseconds since start-up) and randomness (a closure returning random
//! `u32`s) come in as arguments, so every rule is tested on the host and the
//! type holds no clock or hardware.
//!
//! | Rule | Value |
//! |---|---|
//! | code | [`CODE_DIGITS`] digits, uniform ([`random_code`]) |
//! | a code is valid for | [`CODE_TTL_MS`], or until the right one is entered |
//! | asking again while a code is shown | same code, same expiry |
//! | wrong codes before the lock | [`MAX_FAILURES`], counted over all browsers; a new code does not reset the count |
//! | lock | [`LOCK_MS`], doubled with every further lock up to [`LOCK_DOUBLINGS`] times, until a login or a restart: no codes, no logins; ends the count; the display shows a notice for the first [`LOCK_NOTICE_MS`] |
//! | session | 128-bit token, [`SESSION_IDLE_MS`] without a request, [`MAX_SESSIONS`] at a time (the oldest is replaced) |
//!
//! Codes and tokens are compared in constant time ([`ct_eq`]).

use core::fmt::Write as _;

use heapless::{String, Vec};

/// Digits of a login code.
pub const CODE_DIGITS: usize = 6;
/// How long a code can be entered (2 minutes).
pub const CODE_TTL_MS: u64 = 2 * 60 * 1000;
/// Wrong codes after which the lock starts.
pub const MAX_FAILURES: u8 = 6;
/// How long the first lock lasts (10 minutes).
pub const LOCK_MS: u64 = 10 * 60 * 1000;
/// How often the lock doubles while nobody logs in: up to 1280 minutes, so
/// guessing around the clock succeeds with about 0.2 % a year.
pub const LOCK_DOUBLINGS: u8 = 7;
/// How long the display shows the lock notice after the lock starts
/// (2 minutes, as long as a code).
pub const LOCK_NOTICE_MS: u64 = CODE_TTL_MS;
/// A session ends after this long without a request (30 minutes).
pub const SESSION_IDLE_MS: u64 = 30 * 60 * 1000;
/// Sessions at a time.
pub const MAX_SESSIONS: usize = 2;
/// Bytes of a session token (128 bit).
pub const TOKEN_BYTES: usize = 16;
/// Characters of a session token in hex (the cookie value).
pub const TOKEN_HEX: usize = TOKEN_BYTES * 2;

/// Codes are below this number.
const CODE_SPACE: u32 = 1_000_000;
/// Largest multiple of [`CODE_SPACE`] in `u32`: draws from this up are
/// discarded, so every code is equally likely.
const CODE_LIMIT: u32 = u32::MAX - u32::MAX % CODE_SPACE;
/// A working RNG needs one draw in 70 000 more than once; after this many
/// the draw is used as it is rather than looping on a broken generator.
const MAX_DRAWS: usize = 32;

/// A uniform number below [`CODE_SPACE`] from `rng`, by rejection sampling.
pub fn random_code(rng: &mut impl FnMut() -> u32) -> u32 {
    let mut draw = rng();
    for _ in 1..MAX_DRAWS {
        if draw < CODE_LIMIT {
            break;
        }
        draw = rng();
    }
    draw % CODE_SPACE
}

/// `true` if the two slices are equal. Takes the same time wherever they
/// differ (not for different lengths, which are not secret here).
#[must_use]
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A session token, as sent in the cookie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token([u8; TOKEN_BYTES]);

impl Token {
    /// The cookie value: 32 lowercase hex digits.
    #[must_use]
    pub fn to_hex(&self) -> String<TOKEN_HEX> {
        let mut s = String::new();
        for b in self.0 {
            let _ = write!(s, "{b:02x}");
        }
        s
    }

    /// Parses a cookie value; `None` unless it is exactly 32 hex digits.
    #[must_use]
    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.as_bytes();
        if s.len() != TOKEN_HEX {
            return None;
        }
        let mut bytes = [0u8; TOKEN_BYTES];
        for (byte, pair) in bytes.iter_mut().zip(s.chunks_exact(2)) {
            let hi = char::from(pair[0]).to_digit(16)?;
            let lo = char::from(pair[1]).to_digit(16)?;
            *byte = u8::try_from(hi * 16 + lo).ok()?;
        }
        Some(Self(bytes))
    }
}

#[derive(Clone, Copy, Debug)]
struct Code {
    /// ASCII digits.
    digits: [u8; CODE_DIGITS],
    expires_ms: u64,
}

#[derive(Clone, Copy, Debug)]
struct Session {
    token: Token,
    last_seen_ms: u64,
}

/// What a browser may do right now; it decides which login page it gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// No code is shown and nothing is locked.
    Idle,
    /// A code is on the display.
    CodeShown,
    /// Locked after too many wrong codes.
    Locked {
        /// Whole minutes left, rounded up (at least 1).
        minutes_left: u16,
    },
}

/// What the display shows for the login; see [`Auth::visible_login`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisibleLogin {
    /// A code to read, and the whole seconds (at least 1) it can still be
    /// entered.
    Code {
        /// The code, 0 to 999 999.
        code: u32,
        /// Whole seconds left.
        seconds_left: u16,
    },
    /// The lock has just started: a notice, so whoever is at the device sees
    /// why no code comes any more.
    Locked {
        /// Whole minutes left, rounded up (at least 1).
        minutes_left: u16,
    },
}

/// Answer to [`Auth::request_code`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeRequest {
    /// The code is on the display (a new one, or the one already shown).
    Shown,
    /// No code while locked.
    Locked {
        /// Whole minutes left, rounded up (at least 1).
        minutes_left: u16,
    },
}

/// Answer to [`Auth::login`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Login {
    /// Right code: the session for the cookie.
    Granted(Token),
    /// Wrong code; this many tries are left before the lock.
    Wrong {
        /// Tries left.
        attempts_left: u8,
    },
    /// No code is shown (never asked for, or it expired).
    NoCode,
    /// Locked; also the answer to the wrong code that started the lock.
    Locked {
        /// Whole minutes left, rounded up (at least 1).
        minutes_left: u16,
    },
}

/// Codes, wrong tries, lock and sessions. Everything is lost on restart, on
/// purpose.
#[derive(Clone, Debug)]
pub struct Auth {
    code: Option<Code>,
    failures: u8,
    locked_until_ms: Option<u64>,
    /// Locks since the last login or start-up, the running one included.
    locks: u8,
    /// In login order: the first is the oldest.
    sessions: Vec<Session, MAX_SESSIONS>,
}

impl Default for Auth {
    fn default() -> Self {
        Self::new()
    }
}

impl Auth {
    /// Nothing shown, nothing locked, nobody logged in.
    #[must_use]
    pub const fn new() -> Self {
        Self { code: None, failures: 0, locked_until_ms: None, locks: 0, sessions: Vec::new() }
    }

    /// Ends what has run out by `now_ms`: an expired code, a finished lock
    /// (which also resets the count), idle sessions.
    fn expire(&mut self, now_ms: u64) {
        if self.code.is_some_and(|c| now_ms >= c.expires_ms) {
            self.code = None;
        }
        if self.locked_until_ms.is_some_and(|t| now_ms >= t) {
            self.locked_until_ms = None;
            self.failures = 0;
        }
        self.sessions.retain(|s| now_ms.saturating_sub(s.last_seen_ms) < SESSION_IDLE_MS);
    }

    /// Length of the latest lock.
    fn lock_ms(&self) -> u64 {
        LOCK_MS << self.locks.saturating_sub(1).min(LOCK_DOUBLINGS)
    }

    fn minutes_left(&self, now_ms: u64) -> Option<u16> {
        let until = self.locked_until_ms?;
        let ms = until.saturating_sub(now_ms);
        Some(u16::try_from(ms.div_ceil(60_000).max(1)).unwrap_or(u16::MAX))
    }

    /// What a browser without a session would see now.
    #[must_use]
    pub fn status(&self, now_ms: u64) -> Status {
        if self.locked_until_ms.is_some_and(|t| now_ms < t) {
            return Status::Locked { minutes_left: self.minutes_left(now_ms).unwrap_or(1) };
        }
        if self.code.is_some_and(|c| now_ms < c.expires_ms) {
            return Status::CodeShown;
        }
        Status::Idle
    }

    /// What the display shows now, if anything: the code while one is valid,
    /// or for [`LOCK_NOTICE_MS`] after the lock started a notice that it did.
    /// Later in the lock the display is left alone, so requests that only
    /// ask for codes cannot light it up.
    #[must_use]
    pub fn visible_login(&self, now_ms: u64) -> Option<VisibleLogin> {
        if let Some(until) = self.locked_until_ms.filter(|t| now_ms < *t) {
            let started = until.saturating_sub(self.lock_ms());
            return (now_ms < started.saturating_add(LOCK_NOTICE_MS))
                .then(|| VisibleLogin::Locked { minutes_left: self.minutes_left(now_ms).unwrap_or(1) });
        }
        let code = self.code.filter(|c| now_ms < c.expires_ms)?;
        let code_number = code.digits.iter().fold(0u32, |n, d| n * 10 + u32::from(d - b'0'));
        let seconds = (code.expires_ms - now_ms).div_ceil(1000).clamp(1, u64::from(u16::MAX));
        Some(VisibleLogin::Code {
            code: code_number,
            seconds_left: u16::try_from(seconds).unwrap_or(u16::MAX),
        })
    }

    /// A browser asks for a code. While one is shown it stays the same, with
    /// its expiry; otherwise a new one is drawn. Nothing while locked.
    pub fn request_code(&mut self, now_ms: u64, rng: &mut impl FnMut() -> u32) -> CodeRequest {
        self.expire(now_ms);
        if let Some(minutes_left) = self.minutes_left(now_ms) {
            return CodeRequest::Locked { minutes_left };
        }
        if self.code.is_none() {
            let mut digits = [b'0'; CODE_DIGITS];
            let mut n = random_code(rng);
            for d in digits.iter_mut().rev() {
                *d = b'0' + (n % 10) as u8;
                n /= 10;
            }
            self.code = Some(Code { digits, expires_ms: now_ms.saturating_add(CODE_TTL_MS) });
        }
        CodeRequest::Shown
    }

    /// A browser enters `entered` (spaces are ignored). The right code ends
    /// the code, resets the count and starts a session; a wrong one counts,
    /// and the [`MAX_FAILURES`]th starts the lock and ends the code.
    pub fn login(&mut self, entered: &str, now_ms: u64, rng: &mut impl FnMut() -> u32) -> Login {
        self.expire(now_ms);
        if let Some(minutes_left) = self.minutes_left(now_ms) {
            return Login::Locked { minutes_left };
        }
        let Some(code) = self.code else { return Login::NoCode };

        // Spaces away, then compare against the code whatever was entered,
        // so a wrong guess takes as long as a right one.
        let mut typed = [0u8; CODE_DIGITS];
        let mut count = 0;
        let mut overflow = false;
        for b in entered.bytes().filter(|b| *b != b' ') {
            match typed.get_mut(count) {
                Some(slot) => *slot = b,
                None => overflow = true,
            }
            count += 1;
        }
        let right = ct_eq(&typed, &code.digits) & (count == CODE_DIGITS) & !overflow;
        if right {
            self.code = None;
            self.failures = 0;
            self.locks = 0;
            let token = new_token(rng);
            if self.sessions.is_full() {
                self.sessions.remove(0);
            }
            let _ = self.sessions.push(Session { token, last_seen_ms: now_ms });
            return Login::Granted(token);
        }

        self.failures += 1;
        if self.failures >= MAX_FAILURES {
            self.code = None;
            self.locks = self.locks.saturating_add(1);
            self.locked_until_ms = Some(now_ms.saturating_add(self.lock_ms()));
            return Login::Locked { minutes_left: self.minutes_left(now_ms).unwrap_or(1) };
        }
        Login::Wrong { attempts_left: MAX_FAILURES - self.failures }
    }

    /// `true` if `cookie` is a live session; the request counts as activity,
    /// which keeps the session from idling out.
    pub fn touch_session(&mut self, cookie: &str, now_ms: u64) -> bool {
        self.expire(now_ms);
        let Some(token) = Token::from_hex(cookie) else { return false };
        let mut found = false;
        // No early exit: the time does not say which session matched.
        for s in &mut self.sessions {
            if ct_eq(&s.token.0, &token.0) {
                s.last_seen_ms = now_ms;
                found = true;
            }
        }
        found
    }

    /// Ends the session of `cookie`, if there is one.
    pub fn logout(&mut self, cookie: &str, now_ms: u64) {
        self.expire(now_ms);
        let Some(token) = Token::from_hex(cookie) else { return };
        self.sessions.retain(|s| !ct_eq(&s.token.0, &token.0));
    }

    /// Sessions that are open.
    #[must_use]
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }
}

fn new_token(rng: &mut impl FnMut() -> u32) -> Token {
    let mut bytes = [0u8; TOKEN_BYTES];
    for chunk in bytes.chunks_exact_mut(4) {
        chunk.copy_from_slice(&rng().to_le_bytes());
    }
    Token(bytes)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::collections::BTreeSet;

    /// An RNG that hands out the given numbers in turn.
    fn seq(values: &'static [u32]) -> impl FnMut() -> u32 {
        let mut i = 0;
        move || {
            let v = values[i % values.len()];
            i += 1;
            v
        }
    }

    /// A counter that never repeats, for tokens.
    fn counter() -> impl FnMut() -> u32 {
        let mut n = 0u32;
        move || {
            n = n.wrapping_add(0x9E37_79B9);
            n
        }
    }

    const MIN: u64 = 60_000;

    fn shown(a: &mut Auth, now: u64, code: u32) -> String<6> {
        let mut rng = move || code;
        assert_eq!(a.request_code(now, &mut rng), CodeRequest::Shown);
        let Some(VisibleLogin::Code { code: n, .. }) = a.visible_login(now) else { panic!("no code") };
        let mut s = String::new();
        write!(s, "{n:06}").unwrap();
        s
    }

    fn token(l: Login) -> Token {
        match l {
            Login::Granted(t) => t,
            other => panic!("not granted: {other:?}"),
        }
    }

    // --- random codes -------------------------------------------------------------------------

    #[test]
    fn codes_are_six_digits_with_leading_zeros() {
        let mut a = Auth::new();
        assert_eq!(shown(&mut a, 0, 42).as_str(), "000042");
        let mut a = Auth::new();
        assert_eq!(shown(&mut a, 0, 999_999).as_str(), "999999");
        let mut a = Auth::new();
        assert_eq!(shown(&mut a, 0, 1_234_567).as_str(), "234567");
    }

    #[test]
    fn draws_in_the_biased_tail_are_discarded() {
        assert_eq!(CODE_LIMIT, 4_294_000_000);
        // Two numbers from the tail are skipped; the third is used.
        let mut rng = seq(&[u32::MAX, CODE_LIMIT, 123_456]);
        assert_eq!(random_code(&mut rng), 123_456);
        // The last accepted number and the first rejected one.
        assert_eq!(random_code(&mut seq(&[CODE_LIMIT - 1])), 999_999);
        let mut rng = seq(&[CODE_LIMIT, 7]);
        assert_eq!(random_code(&mut rng), 7);
    }

    #[test]
    fn a_stuck_generator_does_not_hang() {
        let mut rng = || u32::MAX;
        assert!(random_code(&mut rng) < CODE_SPACE);
    }

    #[test]
    fn the_codes_are_spread_evenly_enough() {
        // A cheap generator over the whole u32 range: all ten digits must
        // show up in every position, in about the same numbers.
        let mut x = 0x1234_5678u32;
        let mut rng = move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        let mut counts = [[0u32; 10]; CODE_DIGITS];
        for _ in 0..20_000 {
            let n = random_code(&mut rng);
            let mut v = n;
            for pos in (0..CODE_DIGITS).rev() {
                counts[pos][(v % 10) as usize] += 1;
                v /= 10;
            }
        }
        for pos in counts {
            for c in pos {
                assert!((1_700..2_300).contains(&c), "{pos:?}");
            }
        }
    }

    // --- the code -----------------------------------------------------------------------------

    #[test]
    fn asking_again_keeps_the_code_and_its_expiry() {
        let mut a = Auth::new();
        assert_eq!(shown(&mut a, 1_000, 111_111).as_str(), "111111");
        assert_eq!(a.visible_login(1_000), Some(VisibleLogin::Code { code: 111_111, seconds_left: 120 }));
        // Another browser asks 30 s later: the same code, the same end.
        assert_eq!(shown(&mut a, 31_000, 222_222).as_str(), "111111");
        assert_eq!(a.visible_login(31_000), Some(VisibleLogin::Code { code: 111_111, seconds_left: 90 }));
        assert_eq!(a.visible_login(121_000 - 1), Some(VisibleLogin::Code { code: 111_111, seconds_left: 1 }));
    }

    #[test]
    fn a_code_expires_after_two_minutes() {
        let mut a = Auth::new();
        shown(&mut a, 0, 123_456);
        assert_eq!(a.status(CODE_TTL_MS - 1), Status::CodeShown);
        assert_eq!(a.status(CODE_TTL_MS), Status::Idle);
        assert_eq!(a.visible_login(CODE_TTL_MS), None);
        // Entered a moment late: no code, and it does not count as a wrong one.
        assert_eq!(a.login("123456", CODE_TTL_MS, &mut counter()), Login::NoCode);
        assert_eq!(a.failures, 0);
        // A new request draws a new code.
        assert_eq!(shown(&mut a, CODE_TTL_MS + 5, 654_321).as_str(), "654321");
    }

    #[test]
    fn the_seconds_left_round_up_and_never_show_zero() {
        let mut a = Auth::new();
        shown(&mut a, 0, 5);
        assert_eq!(a.visible_login(0), Some(VisibleLogin::Code { code: 5, seconds_left: 120 }));
        assert_eq!(a.visible_login(1), Some(VisibleLogin::Code { code: 5, seconds_left: 120 }));
        assert_eq!(a.visible_login(1_000), Some(VisibleLogin::Code { code: 5, seconds_left: 119 }));
        assert_eq!(a.visible_login(119_001), Some(VisibleLogin::Code { code: 5, seconds_left: 1 }));
        assert_eq!(a.visible_login(119_999), Some(VisibleLogin::Code { code: 5, seconds_left: 1 }));
    }

    #[test]
    fn the_right_code_logs_in_once() {
        let mut a = Auth::new();
        shown(&mut a, 0, 123_456);
        let t = token(a.login("123456", 5_000, &mut counter()));
        assert_eq!(a.visible_login(5_000), None, "the code goes away");
        assert_eq!(a.status(5_000), Status::Idle);
        assert!(a.touch_session(&t.to_hex(), 5_001));
        // The same code does not work again.
        assert_eq!(a.login("123456", 6_000, &mut counter()), Login::NoCode);
    }

    #[test]
    fn spaces_in_the_entered_code_are_ignored_other_input_is_wrong() {
        for ok in ["123456", "123 456", " 1 2 3 4 5 6 ", "123456  "] {
            let mut a = Auth::new();
            shown(&mut a, 0, 123_456);
            assert!(matches!(a.login(ok, 1, &mut counter()), Login::Granted(_)), "{ok:?}");
        }
        for bad in [
            "",
            "12345",
            "1234567",
            "123457",
            "123456x",
            "x123456",
            "12345\u{200b}6",
            "１２３４５６",
            "123456\n",
            "\0",
        ] {
            let mut a = Auth::new();
            shown(&mut a, 0, 123_456);
            assert_eq!(a.login(bad, 1, &mut counter()), Login::Wrong { attempts_left: 5 }, "{bad:?}");
        }
        // A very long entry is wrong and cannot overflow anything.
        let mut a = Auth::new();
        shown(&mut a, 0, 123_456);
        let long = "1".repeat(5_000);
        assert_eq!(a.login(&long, 1, &mut counter()), Login::Wrong { attempts_left: 5 });
        // Extra digits after the right ones are wrong too.
        assert_eq!(a.login("1234560", 2, &mut counter()), Login::Wrong { attempts_left: 4 });
    }

    #[test]
    fn no_code_no_login() {
        let mut a = Auth::new();
        assert_eq!(a.login("000000", 0, &mut counter()), Login::NoCode);
        assert_eq!(a.failures, 0);
        assert_eq!(a.session_count(), 0);
    }

    // --- wrong codes and the lock ------------------------------------------------------------

    #[test]
    fn six_wrong_codes_lock_for_ten_minutes() {
        let mut a = Auth::new();
        shown(&mut a, 0, 123_456);
        for left in (1..MAX_FAILURES).rev() {
            assert_eq!(a.login("000000", 1_000, &mut counter()), Login::Wrong { attempts_left: left });
            // The code stays valid after a wrong try.
            assert_eq!(a.status(1_000), Status::CodeShown);
        }
        assert_eq!(a.login("000000", 1_000, &mut counter()), Login::Locked { minutes_left: 10 });
        // The lock ends the code, shown or typed.
        assert_eq!(a.visible_login(1_000), Some(VisibleLogin::Locked { minutes_left: 10 }));
        assert_eq!(a.login("123456", 2_000, &mut counter()), Login::Locked { minutes_left: 10 });
        assert_eq!(a.session_count(), 0);
        assert_eq!(a.request_code(2_000, &mut counter()), CodeRequest::Locked { minutes_left: 10 });
        assert_eq!(
            a.visible_login(2_000),
            Some(VisibleLogin::Locked { minutes_left: 10 }),
            "the lock is shown, no code appears"
        );
    }

    #[test]
    fn every_further_lock_is_twice_as_long_until_someone_logs_in() {
        let mut a = Auth::new();
        let mut now = 0;
        let lock = |a: &mut Auth, now: u64| {
            shown(a, now, 1);
            for _ in 1..MAX_FAILURES {
                a.login("2", now, &mut counter());
            }
            a.login("2", now, &mut counter())
        };
        for minutes in [10, 20, 40, 80, 160, 320, 640, 1280, 1280, 1280] {
            assert_eq!(lock(&mut a, now), Login::Locked { minutes_left: minutes });
            // The notice stays at 2 minutes however long the lock is.
            assert!(a.visible_login(now + LOCK_NOTICE_MS - 1).is_some());
            assert_eq!(a.visible_login(now + LOCK_NOTICE_MS), None);
            now += u64::from(minutes) * MIN;
            assert_eq!(a.status(now - 1), Status::Locked { minutes_left: 1 });
            assert_eq!(a.status(now), Status::Idle);
        }
        shown(&mut a, now, 777_777);
        assert!(matches!(a.login("777777", now, &mut counter()), Login::Granted(_)));
        assert_eq!(lock(&mut a, now), Login::Locked { minutes_left: 10 });
    }

    #[test]
    fn the_lock_is_shown_for_two_minutes_then_the_display_is_left_alone() {
        let mut a = Auth::new();
        shown(&mut a, 5_000, 1);
        for _ in 0..MAX_FAILURES {
            a.login("2", 10_000, &mut counter());
        }
        // The 6th wrong code lights the notice at once, not a dark display.
        assert_eq!(a.visible_login(10_000), Some(VisibleLogin::Locked { minutes_left: 10 }));
        assert_eq!(
            a.visible_login(10_000 + LOCK_NOTICE_MS - 1),
            Some(VisibleLogin::Locked { minutes_left: 9 })
        );
        // Then dark for the rest of the lock, whatever is requested.
        assert_eq!(a.visible_login(10_000 + LOCK_NOTICE_MS), None);
        assert_eq!(
            a.request_code(10_000 + LOCK_NOTICE_MS + 1, &mut counter()),
            CodeRequest::Locked { minutes_left: 8 }
        );
        assert_eq!(a.visible_login(10_000 + LOCK_NOTICE_MS + 1), None);
        assert_eq!(a.visible_login(10_000 + LOCK_MS - 1), None);
        assert_eq!(a.visible_login(10_000 + LOCK_MS), None);
        // A new code after the lock shows as usual.
        shown(&mut a, 10_000 + LOCK_MS, 9);
        assert!(matches!(a.visible_login(10_000 + LOCK_MS), Some(VisibleLogin::Code { .. })));
    }

    #[test]
    fn the_lock_counts_down_in_minutes_rounded_up_and_ends() {
        let mut a = Auth::new();
        shown(&mut a, 0, 1);
        for _ in 0..MAX_FAILURES {
            a.login("2", 0, &mut counter());
        }
        assert_eq!(a.status(0), Status::Locked { minutes_left: 10 });
        assert_eq!(a.status(MIN), Status::Locked { minutes_left: 9 });
        assert_eq!(a.status(MIN + 1), Status::Locked { minutes_left: 9 });
        assert_eq!(a.status(9 * MIN + 1), Status::Locked { minutes_left: 1 });
        assert_eq!(a.status(LOCK_MS - 1), Status::Locked { minutes_left: 1 });
        assert_eq!(a.status(LOCK_MS), Status::Idle);
        // After the lock: codes work again and the count starts from zero.
        assert_eq!(shown(&mut a, LOCK_MS, 777_777).as_str(), "777777");
        assert_eq!(a.login("0", LOCK_MS, &mut counter()), Login::Wrong { attempts_left: 5 });
        assert!(matches!(a.login("777777", LOCK_MS + 1, &mut counter()), Login::Granted(_)));
    }

    #[test]
    fn a_new_code_does_not_reset_the_count() {
        let mut a = Auth::new();
        shown(&mut a, 0, 111_111);
        for _ in 0..3 {
            a.login("0", 1, &mut counter());
        }
        // The code expires, a new one is drawn, three more wrong tries lock.
        shown(&mut a, CODE_TTL_MS + 1, 222_222);
        assert_eq!(a.login("0", CODE_TTL_MS + 2, &mut counter()), Login::Wrong { attempts_left: 2 });
        assert_eq!(a.login("0", CODE_TTL_MS + 3, &mut counter()), Login::Wrong { attempts_left: 1 });
        assert_eq!(a.login("0", CODE_TTL_MS + 4, &mut counter()), Login::Locked { minutes_left: 10 });
    }

    #[test]
    fn the_count_is_shared_by_all_browsers() {
        // Nothing in `login` says who is asking: three tries from "one
        // browser", three from "another" lock the same counter.
        let mut a = Auth::new();
        shown(&mut a, 0, 123_456);
        for _ in 0..3 {
            a.login("1", 0, &mut counter());
        }
        for _ in 0..2 {
            a.login("2", 0, &mut counter());
        }
        assert_eq!(a.login("3", 0, &mut counter()), Login::Locked { minutes_left: 10 });
    }

    #[test]
    fn a_login_resets_the_count() {
        let mut a = Auth::new();
        shown(&mut a, 0, 123_456);
        for _ in 0..5 {
            a.login("0", 1, &mut counter());
        }
        assert!(matches!(a.login("123456", 2, &mut counter()), Login::Granted(_)));
        shown(&mut a, 3, 654_321);
        assert_eq!(a.login("0", 4, &mut counter()), Login::Wrong { attempts_left: 5 });
    }

    #[test]
    fn a_restart_ends_everything() {
        let mut a = Auth::new();
        shown(&mut a, 0, 1);
        for _ in 0..MAX_FAILURES {
            a.login("2", 0, &mut counter());
        }
        assert!(matches!(a.status(1), Status::Locked { .. }));
        // The state lives in RAM only: a restart is a fresh value.
        let mut a = Auth::new();
        assert_eq!(a.status(0), Status::Idle);
        assert_eq!(a.session_count(), 0);
        assert_eq!(shown(&mut a, 0, 5).as_str(), "000005");
    }

    #[test]
    fn a_lock_leaves_open_sessions_alone() {
        let mut a = Auth::new();
        shown(&mut a, 0, 123_456);
        let t = token(a.login("123456", 1, &mut counter())).to_hex();
        shown(&mut a, 2, 111_111);
        for _ in 0..MAX_FAILURES {
            a.login("0", 3, &mut counter());
        }
        assert!(matches!(a.status(4), Status::Locked { .. }));
        assert!(a.touch_session(&t, 5));
    }

    // --- sessions -----------------------------------------------------------------------------

    fn login(a: &mut Auth, now: u64, rng: &mut impl FnMut() -> u32) -> Token {
        shown(a, now, 123_456);
        token(a.login("123456", now, rng))
    }

    #[test]
    fn tokens_are_32_hex_digits_and_round_trip() {
        let mut a = Auth::new();
        let t = login(&mut a, 0, &mut counter());
        let hex = t.to_hex();
        assert_eq!(hex.len(), 32);
        assert!(hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(Token::from_hex(&hex), Some(t));
        assert_eq!(Token::from_hex(&hex.to_uppercase()), Some(t));
        for bad in [
            "",
            "abc",
            &hex[..31],
            &std::format!("{hex}0"),
            &hex.replace(&hex[..1], "g"),
            "zz".repeat(16).as_str(),
        ] {
            assert_eq!(Token::from_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn every_token_is_filled_from_four_draws() {
        let mut a = Auth::new();
        shown(&mut a, 0, 123_456);
        let mut rng = seq(&[0x0403_0201, 0x0807_0605, 0x0C0B_0A09, 0x100F_0E0D]);
        let t = token(a.login("123456", 0, &mut rng));
        assert_eq!(t.to_hex().as_str(), "0102030405060708090a0b0c0d0e0f10");
    }

    #[test]
    fn a_session_works_until_it_idles_for_thirty_minutes() {
        let mut a = Auth::new();
        let hex = login(&mut a, 0, &mut counter()).to_hex();
        assert!(a.touch_session(&hex, 1));
        assert!(a.touch_session(&hex, SESSION_IDLE_MS));
        // Every request moves the end: 29 minutes later is still fine, and
        // so is 29 more after that.
        let t = SESSION_IDLE_MS;
        assert!(a.touch_session(&hex, t + SESSION_IDLE_MS - 1));
        let t = t + SESSION_IDLE_MS - 1;
        assert!(!a.touch_session(&hex, t + SESSION_IDLE_MS));
        // Gone for good, also for a later request.
        assert!(!a.touch_session(&hex, t + SESSION_IDLE_MS + 1));
        assert_eq!(a.session_count(), 0);
    }

    #[test]
    fn unknown_or_malformed_tokens_do_not_pass() {
        let mut a = Auth::new();
        let hex = login(&mut a, 0, &mut counter()).to_hex();
        let mut other = String::<32>::try_from(hex.as_str()).unwrap();
        // Flip the last digit.
        let last = if hex.ends_with('0') { "1" } else { "0" };
        other.truncate(31);
        other.push_str(last).unwrap();
        assert!(!a.touch_session(&other, 1));
        assert!(!a.touch_session("", 1));
        assert!(!a.touch_session("00000000000000000000000000000000", 1));
        assert!(a.touch_session(&hex, 2));
    }

    #[test]
    fn a_third_login_ends_the_oldest_session() {
        let mut a = Auth::new();
        let mut rng = counter();
        let first = login(&mut a, 0, &mut rng).to_hex();
        let second = login(&mut a, 10, &mut rng).to_hex();
        // The first one is the most recently used, but still the oldest login.
        assert!(a.touch_session(&first, 20));
        let third = login(&mut a, 30, &mut rng).to_hex();
        assert_eq!(a.session_count(), MAX_SESSIONS);
        assert!(!a.touch_session(&first, 40));
        assert!(a.touch_session(&second, 40));
        assert!(a.touch_session(&third, 40));
        // And the next one takes the second.
        let fourth = login(&mut a, 50, &mut rng).to_hex();
        assert!(!a.touch_session(&second, 60));
        assert!(a.touch_session(&third, 60) && a.touch_session(&fourth, 60));
    }

    #[test]
    fn logout_ends_only_that_session() {
        let mut a = Auth::new();
        let mut rng = counter();
        let first = login(&mut a, 0, &mut rng).to_hex();
        let second = login(&mut a, 1, &mut rng).to_hex();
        a.logout(&first, 2);
        assert!(!a.touch_session(&first, 3));
        assert!(a.touch_session(&second, 3));
        // Unknown and malformed values do nothing.
        a.logout("nonsense", 4);
        a.logout(&first, 4);
        assert_eq!(a.session_count(), 1);
    }

    #[test]
    fn sessions_are_all_different() {
        let mut a = Auth::new();
        let mut rng = counter();
        let mut seen: BTreeSet<std::string::String> = BTreeSet::new();
        for i in 0..20 {
            assert!(seen.insert(login(&mut a, i, &mut rng).to_hex().as_str().into()));
        }
    }

    // --- constant time ------------------------------------------------------------------------

    #[test]
    fn ct_eq_compares_every_byte() {
        assert!(ct_eq(b"", b""));
        assert!(ct_eq(b"123456", b"123456"));
        assert!(!ct_eq(b"123456", b"123457"));
        assert!(!ct_eq(b"123456", b"023456"));
        assert!(!ct_eq(b"12345", b"123456"));
        assert!(!ct_eq(b"123456", b""));
    }
}
