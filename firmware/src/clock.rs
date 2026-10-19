//! Wall clock: Unix time from the network, kept by the monotonic timer.

use crate::{settings, state::Shared};
use cyd_core::time::{LocalDateTime, TzRule};
use embassy_time::Instant;

/// Unix seconds at `Instant` zero, once the time is known.
static UNIX_AT_BOOT: Shared<Option<i64>> = Shared::new(None);

/// Sets the clock from a Unix timestamp taken now.
pub fn set(unix_secs: i64) {
    UNIX_AT_BOOT.set(Some(unix_secs - Instant::now().as_secs() as i64));
}

/// Current Unix time, if the clock was set.
#[must_use]
pub fn unix_now() -> Option<i64> {
    UNIX_AT_BOOT
        .get()
        .map(|boot| boot + Instant::now().as_secs() as i64)
}

/// The configured time zone (UTC if the rule does not parse).
#[must_use]
pub fn zone() -> TzRule {
    settings::with(|s| TzRule::parse(&s.timezone)).unwrap_or(TzRule::fixed(0))
}

/// Current local time, if the clock was set.
#[must_use]
pub fn local_now() -> Option<LocalDateTime> {
    unix_now().map(|t| zone().to_local(t))
}
