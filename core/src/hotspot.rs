//! When the setup hotspot opens while networks are saved.
//!
//! The hotspot opens after the saved networks were unreachable for a fixed
//! time. [`Fallback`] holds the moment that wait started; the WiFi task
//! restarts it whenever the situation changes (connected, disconnected, the
//! list was edited, the hotspot closed). Forgetting a restart is a bug that
//! needs hardware to show: after the hotspot closes on reaching a network the
//! old moment would open it again at once, so the restart lives here, next to
//! the test that pins it.

/// The wait before the hotspot opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fallback {
    since_ms: u64,
    after_ms: u64,
}

impl Fallback {
    /// A wait of `after_ms` that starts at `now_ms`.
    #[must_use]
    pub const fn new(after_ms: u64, now_ms: u64) -> Self {
        Self { since_ms: now_ms, after_ms }
    }

    /// The wait starts over at `now_ms`.
    pub fn restart(&mut self, now_ms: u64) {
        self.since_ms = now_ms;
    }

    /// The hotspot has to open now: it is closed and the wait is over.
    #[must_use]
    pub fn is_due(&self, now_ms: u64, hotspot_open: bool) -> bool {
        !hotspot_open && now_ms.saturating_sub(self.since_ms) >= self.after_ms
    }

    /// The moment the hotspot is due, while it is closed; `None` while open
    /// (no waiting is capped then).
    #[must_use]
    pub fn deadline_ms(&self, hotspot_open: bool) -> Option<u64> {
        (!hotspot_open).then(|| self.since_ms.saturating_add(self.after_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AFTER: u64 = 60_000;

    #[test]
    fn opens_after_the_wait_and_not_before() {
        let f = Fallback::new(AFTER, 1_000);
        assert!(!f.is_due(1_000, false));
        assert!(!f.is_due(60_999, false));
        assert!(f.is_due(61_000, false));
        assert_eq!(f.deadline_ms(false), Some(61_000));
    }

    #[test]
    fn an_open_hotspot_is_never_due_and_caps_nothing() {
        let f = Fallback::new(AFTER, 0);
        assert!(!f.is_due(1_000_000, true));
        assert_eq!(f.deadline_ms(true), None);
    }

    #[test]
    fn reaching_a_network_while_open_does_not_reopen_it_at_once() {
        // Router down for two minutes: the hotspot opened at 60 s.
        let mut f = Fallback::new(AFTER, 0);
        assert!(f.is_due(60_000, false));
        // The router is back at 130 s; the task closes the hotspot and
        // restarts the wait. Without the restart the next loop would be due.
        assert!(f.is_due(130_000, false), "stale wait would reopen at once");
        f.restart(130_000);
        assert!(!f.is_due(130_000, false));
        assert!(!f.is_due(189_999, false));
        assert!(f.is_due(190_000, false));
    }

    #[test]
    fn a_clock_before_the_start_is_not_due() {
        let f = Fallback::new(AFTER, 5_000);
        assert!(!f.is_due(0, false));
    }
}
