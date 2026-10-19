//! A DNS answer for the captive portal.
//!
//! While the setup hotspot is open, every name resolves to the device itself,
//! so a phone's connectivity check lands on the settings page. Only what that
//! needs is implemented: standard queries with one question, answered with
//! one `A` record (or with no record for other types).

/// Time to live of the answer in seconds (short, so phones forget it after
/// leaving the hotspot).
const TTL: u32 = 60;

const HEADER: usize = 12;

/// Builds the answer to a DNS `query` into `out` and returns its length.
///
/// For a standard query (not a response, opcode 0, exactly one question) the
/// answer repeats the question; for type `A`, class `IN` it carries one
/// record pointing at `ip`, for any other type no record at all (so
/// `AAAA` lookups fall back to IPv4).
///
/// `None` for malformed packets, responses, several questions, compressed
/// names in the question, or an `out` that is too small.
#[must_use]
pub fn captive_answer(query: &[u8], ip: [u8; 4], out: &mut [u8]) -> Option<usize> {
    let header = query.get(..HEADER)?;
    let flags = u16::from_be_bytes([header[2], header[3]]);
    let questions = u16::from_be_bytes([header[4], header[5]]);
    let answers = u16::from_be_bytes([header[6], header[7]]);
    let authorities = u16::from_be_bytes([header[8], header[9]]);
    if flags & 0xF800 != 0 || questions != 1 || answers != 0 || authorities != 0 {
        return None; // response, other opcode, or not a plain single question
    }

    // QNAME: labels up to the root label; no compression in a query.
    let mut pos = HEADER;
    loop {
        let len = usize::from(*query.get(pos)?);
        if len == 0 {
            pos += 1;
            break;
        }
        if len > 63 {
            return None;
        }
        pos += 1 + len;
        if pos - HEADER > 255 {
            return None;
        }
    }
    let tail = query.get(pos..pos + 4)?;
    let question_end = pos + 4;
    let is_a = tail == [0, 1, 0, 1];

    let total = question_end + if is_a { 16 } else { 0 };
    let out = out.get_mut(..total)?;
    out[..question_end].copy_from_slice(&query[..question_end]);
    // QR, AA, copy RD, RA; RCODE 0.
    let rd = header[2] & 0x01;
    out[2] = 0x84 | rd;
    out[3] = 0x80;
    out[6..8].copy_from_slice(&u16::from(is_a).to_be_bytes());
    out[8..12].fill(0);
    if is_a {
        let record = &mut out[question_end..];
        record[0..2].copy_from_slice(&[0xC0, 0x0C]); // pointer to the name at offset 12
        record[2..6].copy_from_slice(&[0, 1, 0, 1]);
        record[6..10].copy_from_slice(&TTL.to_be_bytes());
        record[10..12].copy_from_slice(&4u16.to_be_bytes());
        record[12..16].copy_from_slice(&ip);
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    const IP: [u8; 4] = [192, 168, 4, 1];

    /// A query as Android sends it for its connectivity check.
    fn query(qtype: u16, qclass: u16) -> Vec<u8> {
        let mut q = std::vec![0x4a, 0x2b, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in ["connectivitycheck", "gstatic", "com"] {
            q.push(u8::try_from(label.len()).unwrap());
            q.extend_from_slice(label.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&qtype.to_be_bytes());
        q.extend_from_slice(&qclass.to_be_bytes());
        q
    }

    #[test]
    fn a_query_gets_the_device_address() {
        let q = query(1, 1);
        let mut out = [0u8; 512];
        let n = captive_answer(&q, IP, &mut out).unwrap();
        let a = &out[..n];
        assert_eq!(n, q.len() + 16);
        assert_eq!(&a[0..2], &[0x4a, 0x2b], "id is echoed");
        assert_eq!(&a[2..4], &[0x85, 0x80], "response, authoritative, RD copied, RA");
        assert_eq!(&a[4..12], &[0, 1, 0, 1, 0, 0, 0, 0]);
        assert_eq!(&a[12..q.len()], &q[12..], "question repeated");
        assert_eq!(&a[q.len()..], &[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 168, 4, 1]);
    }

    #[test]
    fn other_types_get_an_empty_answer() {
        let q = query(28, 1); // AAAA
        let mut out = [0u8; 512];
        let n = captive_answer(&q, IP, &mut out).unwrap();
        assert_eq!(n, q.len());
        assert_eq!(&out[6..8], &[0, 0]);
        assert_eq!(out[3] & 0x0F, 0, "NOERROR");
        assert_eq!(out[2] & 0x80, 0x80);

        // Class other than IN is not an A answer either.
        let n = captive_answer(&query(1, 3), IP, &mut out).unwrap();
        assert_eq!(&out[6..8], &[0, 0]);
        assert_eq!(n, query(1, 3).len());
    }

    #[test]
    fn recursion_desired_is_copied_only_when_set() {
        let mut q = query(1, 1);
        q[2] = 0;
        let mut out = [0u8; 512];
        captive_answer(&q, IP, &mut out).unwrap();
        assert_eq!(out[2], 0x84);
    }

    #[test]
    fn trailing_additional_data_is_ignored() {
        let mut q = query(1, 1);
        q[11] = 1; // one additional record (EDNS), appended after the question
        q.extend_from_slice(&[0, 0, 41, 16, 0, 0, 0, 0, 0, 0, 0]);
        let mut out = [0u8; 512];
        let n = captive_answer(&q, IP, &mut out).unwrap();
        assert_eq!(n, query(1, 1).len() + 16);
        assert_eq!(&out[10..12], &[0, 0], "no additional records in the answer");
    }

    #[test]
    fn garbage_is_dropped() {
        let mut out = [0u8; 512];
        let q = query(1, 1);
        assert_eq!(captive_answer(&[], IP, &mut out), None);
        assert_eq!(captive_answer(&q[..11], IP, &mut out), None);
        for cut in 12..q.len() {
            assert_eq!(captive_answer(&q[..cut], IP, &mut out), None, "cut at {cut}");
        }
        // A response, not a query.
        let mut r = q.clone();
        r[2] |= 0x80;
        assert_eq!(captive_answer(&r, IP, &mut out), None);
        // Other opcode (status).
        let mut r = q.clone();
        r[2] |= 0x10;
        assert_eq!(captive_answer(&r, IP, &mut out), None);
        // Zero or two questions.
        for count in [0u8, 2] {
            let mut r = q.clone();
            r[5] = count;
            assert_eq!(captive_answer(&r, IP, &mut out), None);
        }
        // Compression pointer / oversized label in the question.
        let mut r = q.clone();
        r[12] = 0xC0;
        assert_eq!(captive_answer(&r, IP, &mut out), None);
        // Name that never ends.
        let mut r = std::vec![0u8; 12];
        r[5] = 1;
        r.extend(core::iter::repeat_n(63u8, 400));
        assert_eq!(captive_answer(&r, IP, &mut out), None);
    }

    #[test]
    fn small_output_buffer_is_refused() {
        let q = query(1, 1);
        let mut out = [0u8; 512];
        assert!(captive_answer(&q, IP, &mut out[..q.len() + 15]).is_none());
        assert!(captive_answer(&q, IP, &mut out[..q.len() + 16]).is_some());
        // AAAA needs only the question.
        let q = query(28, 1);
        assert!(captive_answer(&q, IP, &mut out[..q.len()]).is_some());
        assert!(captive_answer(&q, IP, &mut out[..q.len() - 1]).is_none());
    }
}
