//! Touch gestures from raw "is the panel pressed" samples.
//!
//! The resistive panel drops out for a sample now and then while a finger
//! rests on it. A release only counts after [`RELEASE_MS`] without contact,
//! so one press never turns into two taps.

/// Time without contact before a press counts as released.
pub const RELEASE_MS: u64 = 60;
/// Holding this long is a long press instead of a tap.
pub const LONG_PRESS_MS: u64 = 2_000;

/// What a press meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// Short press, reported on release.
    Tap,
    /// Held for [`LONG_PRESS_MS`], reported while still held; the release
    /// that follows reports nothing.
    LongPress,
}

/// Turns pressed/released samples into [`Gesture`]s.
#[derive(Clone, Copy, Debug, Default)]
pub struct TouchTracker {
    down_since: Option<u64>,
    released_since: Option<u64>,
    long_reported: bool,
}

impl TouchTracker {
    /// No press in progress.
    #[must_use]
    pub const fn new() -> Self {
        Self { down_since: None, released_since: None, long_reported: false }
    }

    /// Feeds one sample taken at `now_ms` (monotonic).
    pub fn update(&mut self, pressed: bool, now_ms: u64) -> Option<Gesture> {
        if pressed {
            self.released_since = None;
            let since = *self.down_since.get_or_insert_with(|| {
                self.long_reported = false;
                now_ms
            });
            if !self.long_reported && now_ms.saturating_sub(since) >= LONG_PRESS_MS {
                self.long_reported = true;
                return Some(Gesture::LongPress);
            }
            return None;
        }
        self.down_since?;
        let released = *self.released_since.get_or_insert(now_ms);
        if now_ms.saturating_sub(released) < RELEASE_MS {
            return None;
        }
        self.down_since = None;
        self.released_since = None;
        (!self.long_reported).then_some(Gesture::Tap)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    /// Runs `samples` of (pressed, duration ms) at a 20 ms poll rate.
    fn run(samples: &[(bool, u64)]) -> Vec<(u64, Gesture)> {
        let mut t = TouchTracker::new();
        let mut now = 0;
        let mut out = Vec::new();
        for &(pressed, ms) in samples {
            let end = now + ms;
            while now < end {
                if let Some(g) = t.update(pressed, now) {
                    out.push((now, g));
                }
                now += 20;
            }
        }
        out
    }

    #[test]
    fn idle_reports_nothing() {
        assert!(run(&[(false, 5_000)]).is_empty());
    }

    #[test]
    fn short_press_is_one_tap_after_release() {
        let g = run(&[(true, 200), (false, 200)]);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].1, Gesture::Tap);
        assert!(g[0].0 >= 200 + RELEASE_MS);
    }

    #[test]
    fn a_dropout_inside_a_press_does_not_split_it() {
        let g = run(&[(true, 100), (false, 20), (true, 100), (false, 200)]);
        assert_eq!(g.iter().map(|x| x.1).collect::<Vec<_>>(), [Gesture::Tap]);
    }

    #[test]
    fn holding_reports_one_long_press_and_no_tap() {
        let g = run(&[(true, 3_000), (false, 200)]);
        assert_eq!(g.iter().map(|x| x.1).collect::<Vec<_>>(), [Gesture::LongPress]);
        assert!(g[0].0 >= LONG_PRESS_MS && g[0].0 < LONG_PRESS_MS + 40);
    }

    #[test]
    fn presses_after_a_long_press_work_again() {
        let g = run(&[(true, 2_500), (false, 200), (true, 100), (false, 200)]);
        assert_eq!(g.iter().map(|x| x.1).collect::<Vec<_>>(), [Gesture::LongPress, Gesture::Tap]);
    }
}
