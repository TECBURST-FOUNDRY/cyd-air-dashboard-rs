//! SNTP (RFC 4330) client packets: one request, one reply, whole seconds.
//!
//! A display clock needs no sub-second accuracy and no round-trip
//! correction; the transmit timestamp of the reply is good enough.

/// Size of an NTP packet without extensions.
pub const PACKET_LEN: usize = 48;
/// UDP port of NTP servers.
pub const PORT: u16 = 123;

/// Seconds from 1900-01-01 (NTP era 0) to 1970-01-01.
const NTP_TO_UNIX: i64 = 2_208_988_800;
/// NTP seconds of 2020-01-01: the dashboard was written in 2026, so earlier
/// times cannot occur. From here to the end of era 0 (2036-02-07) the
/// timestamp is taken as era 0.
const ERA_PIVOT: u32 = 3_786_825_600;
/// Timestamps below [`ERA_PIVOT`] are era 1 (from 2036-02-07 on), but only up
/// to about 2067. Anything between this and the pivot would be a time before
/// 2020 (a server that has lost its clock, or a corrupt reply), which would
/// otherwise show up as a year in the 2070s to 2150s.
const ERA_1_END: u32 = 1_000_000_000;

/// Why a reply was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SntpError {
    /// Shorter than [`PACKET_LEN`].
    Short,
    /// Not a server reply (mode 4) or not version 3/4.
    NotAReply,
    /// Stratum 0: the server refuses ("kiss of death") or is unsynchronised.
    Refused,
    /// The transmit timestamp is zero.
    NoTime,
    /// The time lies before 2020 or far in the future.
    Implausible,
}

/// A client request (version 4, mode 3), all other fields zero.
#[must_use]
pub const fn request() -> [u8; PACKET_LEN] {
    let mut p = [0u8; PACKET_LEN];
    p[0] = (4 << 3) | 3;
    p
}

/// Unix seconds from a server reply.
///
/// # Errors
///
/// See [`SntpError`].
pub fn parse_reply(reply: &[u8]) -> Result<i64, SntpError> {
    if reply.len() < PACKET_LEN {
        return Err(SntpError::Short);
    }
    let version = (reply[0] >> 3) & 0x07;
    let mode = reply[0] & 0x07;
    if mode != 4 || !(3..=4).contains(&version) {
        return Err(SntpError::NotAReply);
    }
    if reply[1] == 0 {
        return Err(SntpError::Refused);
    }
    let secs = u32::from_be_bytes([reply[40], reply[41], reply[42], reply[43]]);
    if secs == 0 {
        return Err(SntpError::NoTime);
    }
    let era = if secs >= ERA_PIVOT {
        0
    } else if secs < ERA_1_END {
        1_i64 << 32
    } else {
        return Err(SntpError::Implausible);
    };
    Ok(i64::from(secs) + era - NTP_TO_UNIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(first: u8, stratum: u8, secs: u32) -> [u8; PACKET_LEN] {
        let mut p = [0u8; PACKET_LEN];
        p[0] = first;
        p[1] = stratum;
        p[40..44].copy_from_slice(&secs.to_be_bytes());
        p
    }

    #[test]
    fn request_is_a_version_4_client_packet() {
        let r = request();
        assert_eq!(r[0], 0x23);
        assert!(r[1..].iter().all(|&b| b == 0));
    }

    #[test]
    fn reply_gives_unix_seconds() {
        // 2026-10-18 00:00:00 UTC = 1_792_281_600
        let ntp = (1_792_281_600_i64 + NTP_TO_UNIX) as u32;
        assert_eq!(parse_reply(&reply(0x24, 2, ntp)), Ok(1_792_281_600));
    }

    #[test]
    fn times_after_2036_roll_into_era_1() {
        // 2040-01-01 00:00:00 UTC = 2_208_988_800 Unix seconds
        let unix = 2_208_988_800_i64;
        let ntp = ((unix + NTP_TO_UNIX) & 0xFFFF_FFFF) as u32;
        assert_eq!(parse_reply(&reply(0x24, 1, ntp)), Ok(unix));
    }

    #[test]
    fn times_before_2020_are_rejected_instead_of_landing_in_2100() {
        // 1970-01-01, 2000-01-01 and 2019-12-31 23:59:59 UTC
        for unix in [0_i64, 946_684_800, 1_577_836_799] {
            let ntp = (unix + NTP_TO_UNIX) as u32;
            assert_eq!(parse_reply(&reply(0x24, 2, ntp)), Err(SntpError::Implausible), "{unix}");
        }
        // 2020-01-01 is the first accepted second.
        let ntp = (1_577_836_800_i64 + NTP_TO_UNIX) as u32;
        assert_eq!(parse_reply(&reply(0x24, 2, ntp)), Ok(1_577_836_800));
    }

    #[test]
    fn bad_replies_are_rejected() {
        assert_eq!(parse_reply(&[0x24; 20]), Err(SntpError::Short));
        assert_eq!(parse_reply(&reply(0x23, 2, 1)), Err(SntpError::NotAReply));
        assert_eq!(parse_reply(&reply(0x14, 2, 1)), Err(SntpError::NotAReply));
        assert_eq!(parse_reply(&reply(0x24, 0, 3_970_000_000)), Err(SntpError::Refused));
        assert_eq!(parse_reply(&reply(0x24, 2, 0)), Err(SntpError::NoTime));
    }
}
