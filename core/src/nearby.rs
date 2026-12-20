//! The WiFi networks in range, as the settings page lists them.
//!
//! The firmware hands over what a scan found (`(name bytes, signal, kind)`
//! per access point, in no particular order and with repeats: one network
//! often has several access points). [`build`] drops what cannot be shown
//! safely and returns at most [`MAX_NEARBY`] networks, strongest first.
//!
//! Names are chosen by strangers. A name is dropped when it is empty (hidden
//! network), longer than 32 bytes, not UTF-8 or has a control character; the
//! page escapes every one that is kept.

use heapless::{String, Vec};

use crate::settings::has_control;

/// Networks kept. The settings page has to stay within its buffer when every
/// name needs the longest escapes (see the test in [`web`](crate::web)).
pub const MAX_NEARBY: usize = 6;

/// What joining a network takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// No password.
    Open,
    /// WPA, WPA2 or WPA3 with a password.
    Password,
    /// Cannot be joined by this device: WEP, Enterprise, WAPI, OWE or an
    /// unknown method.
    Unsupported,
}

/// One network in range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nearby {
    /// Network name (1 to 32 bytes, no control characters).
    pub ssid: String<32>,
    /// Signal strength in dBm.
    pub rssi: i8,
    /// How to join it.
    pub kind: Kind,
}

/// `true` if `a` goes before `b`: stronger first, then by name, so the order
/// does not depend on the order of the scan.
fn before(a: &Nearby, b: &Nearby) -> bool {
    (a.rssi, &b.ssid) > (b.rssi, &a.ssid)
}

/// The list for the page from raw scan entries.
///
/// A name seen several times keeps its strongest entry (and that entry's
/// kind). The result is sorted strongest first and holds at most
/// [`MAX_NEARBY`] names, the strongest ones however many there were.
#[must_use]
pub fn build<'a>(found: impl IntoIterator<Item = (&'a [u8], i8, Kind)>) -> Vec<Nearby, MAX_NEARBY> {
    let mut list: Vec<Nearby, MAX_NEARBY> = Vec::new();
    for (name, rssi, kind) in found {
        let Ok(name) = core::str::from_utf8(name) else { continue };
        if name.is_empty() || has_control(name) {
            continue;
        }
        let Ok(ssid) = String::try_from(name) else { continue };
        let entry = Nearby { ssid, rssi, kind };
        if let Some(seen) = list.iter_mut().find(|n| n.ssid == entry.ssid) {
            if before(&entry, seen) {
                *seen = entry;
            }
        } else if list.push(entry.clone()).is_err() {
            // Full: the entry replaces the weakest one if it is better.
            if let Some(weakest) = list.iter_mut().reduce(|a, b| if before(a, b) { b } else { a })
                && before(&entry, weakest)
            {
                *weakest = entry;
            }
        }
    }
    list.sort_unstable_by(|a, b| {
        if before(a, b) {
            core::cmp::Ordering::Less
        } else if before(b, a) {
            core::cmp::Ordering::Greater
        } else {
            core::cmp::Ordering::Equal
        }
    });
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::vec::Vec as StdVec;

    fn raw(name: &str, rssi: i8, kind: Kind) -> (StdVec<u8>, i8, Kind) {
        (name.as_bytes().to_vec(), rssi, kind)
    }

    fn run(entries: &[(StdVec<u8>, i8, Kind)]) -> Vec<Nearby, MAX_NEARBY> {
        build(entries.iter().map(|(n, r, k)| (n.as_slice(), *r, *k)))
    }

    fn names(list: &[Nearby]) -> StdVec<&str> {
        list.iter().map(|n| n.ssid.as_str()).collect()
    }

    #[test]
    fn the_strongest_comes_first() {
        let list = run(&[
            raw("weak", -80, Kind::Password),
            raw("strong", -40, Kind::Open),
            raw("middle", -60, Kind::Unsupported),
        ]);
        assert_eq!(names(&list), ["strong", "middle", "weak"]);
        assert_eq!(
            list[0],
            Nearby { ssid: String::try_from("strong").unwrap(), rssi: -40, kind: Kind::Open }
        );
    }

    #[test]
    fn equal_signals_are_ordered_by_name() {
        let a = run(&[raw("b", -50, Kind::Open), raw("a", -50, Kind::Open)]);
        let b = run(&[raw("a", -50, Kind::Open), raw("b", -50, Kind::Open)]);
        assert_eq!(names(&a), ["a", "b"]);
        assert_eq!(a, b);
    }

    #[test]
    fn hidden_networks_are_dropped() {
        assert!(run(&[raw("", -40, Kind::Open)]).is_empty());
    }

    #[test]
    fn names_with_control_characters_are_dropped() {
        for bad in ["a\nb", "a\rb", "tab\there", "nul\0", "del\x7f", "\x1b[31m"] {
            assert!(run(&[raw(bad, -40, Kind::Open)]).is_empty(), "{bad:?}");
        }
        // Spaces and other printable characters stay.
        assert_eq!(names(&run(&[raw("Caf\u{e9} \"&<>' 1", -40, Kind::Open)])), ["Caf\u{e9} \"&<>' 1"]);
    }

    #[test]
    fn names_that_are_not_utf8_or_too_long_are_dropped() {
        let list = run(&[
            (std::vec![0xff, 0xfe, b'x'], -40, Kind::Open),
            (std::vec![b'a'; 33], -40, Kind::Open),
            (std::vec![b'a'; 32], -50, Kind::Open),
        ]);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].ssid.len(), 32);
    }

    #[test]
    fn a_name_seen_twice_keeps_the_strongest_entry() {
        let list = run(&[
            raw("Hotel", -70, Kind::Open),
            raw("Hotel", -45, Kind::Password),
            raw("Hotel", -60, Kind::Open),
        ]);
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].rssi, list[0].kind), (-45, Kind::Password));
    }

    #[test]
    fn names_differ_by_case_and_spaces() {
        let list = run(&[
            raw("hotel", -50, Kind::Open),
            raw("Hotel", -51, Kind::Open),
            raw("Hotel ", -52, Kind::Open),
        ]);
        assert_eq!(list.len(), 3);
    }

    #[test]
    fn only_the_strongest_are_kept_in_any_order() {
        let total = MAX_NEARBY + 7;
        let mut entries: StdVec<_> =
            (0..total).map(|i| raw(&format!("n{i:02}"), -30 - i as i8, Kind::Open)).collect();
        let forward = run(&entries);
        entries.reverse();
        let backward = run(&entries);
        assert_eq!(forward.len(), MAX_NEARBY);
        assert_eq!(forward, backward);
        assert_eq!(forward[0].ssid.as_str(), "n00");
        assert_eq!(forward[MAX_NEARBY - 1].ssid.as_str(), format!("n{:02}", MAX_NEARBY - 1));
        // A name that was pushed out and comes back stronger gets in again.
        let mut again = StdVec::new();
        again.extend((0..total).rev().map(|i| raw(&format!("n{i:02}"), -30 - i as i8, Kind::Open)));
        again.push(raw("n16", -20, Kind::Open));
        let list = run(&again);
        assert_eq!(list[0].ssid.as_str(), "n16");
        assert_eq!(list.len(), MAX_NEARBY);
    }

    #[test]
    fn many_entries_of_one_name_make_one() {
        let entries: StdVec<_> = (0..100).map(|i| raw("Mesh", -90 + (i % 50) as i8, Kind::Open)).collect();
        let list = run(&entries);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].rssi, -41);
    }

    #[test]
    fn nothing_found_is_an_empty_list() {
        assert!(run(&[]).is_empty());
    }
}
