//! Building blocks for forgiving, allocation-free JSON parsing.
//!
//! The web services return far more than the dashboard needs, with strings of
//! unknown length and arrays of varying size. These types let the derived
//! `Deserialize` implementations accept all of that without failing:
//! over-long strings are cut, surplus array elements are skipped.

use core::fmt;

use heapless::{String, Vec};
use serde::Deserialize;
use serde::de::{self, DeserializeOwned, IgnoredAny, SeqAccess, Visitor};

/// Scratch space for strings with escape sequences (unicode escapes, `\"`).
/// A single string that contains escapes and is longer than this after
/// unescaping fails the parse, even if the parser would ignore it; strings
/// without escapes are not limited. The services used here send short, mostly
/// unescaped strings.
const UNESCAPE_BUFFER: usize = 256;

/// Deepest nesting of arrays and objects accepted; the services used here
/// stay below 6.
const MAX_DEPTH: usize = 16;

/// `true` if arrays and objects nest deeper than `max`, or if a bare value
/// (number, `true`, ...) contains a quote, an opening bracket or a colon, or a
/// colon follows anything but a string.
///
/// The other rules keep this scan in step with the parser: it skips a bare
/// value it does not need up to the next `,`, `}` or `]`, quotes included. In
/// `[1",[[[[` it sees no string, so neither may this scan.
fn too_deep(body: &[u8], max: usize) -> bool {
    let (mut depth, mut in_string, mut escaped, mut bare) = (0_usize, false, false, false);
    // The last thing but white space was a string: only then may a colon follow.
    let mut after_string = false;
    for b in body {
        if in_string {
            match b {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => (in_string, after_string) = (false, true),
                _ => {}
            }
            continue;
        }
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            continue;
        }
        let key = core::mem::take(&mut after_string);
        match b {
            b'"' | b'[' | b'{' | b':' if bare => return true,
            b':' if !key => return true,
            b'"' => in_string = true,
            b'[' | b'{' => {
                depth += 1;
                if depth > max {
                    return true;
                }
            }
            b']' | b'}' => {
                depth = depth.saturating_sub(1);
                bare = false;
            }
            b',' => bare = false,
            b':' => {}
            _ => bare = true,
        }
    }
    false
}

/// Parses a JSON document from bytes, resolving string escapes.
///
/// The parser calls itself once per nesting level, without a limit, and the
/// answers come over plain HTTP: a forged `[[[[...` would overflow the stack
/// and restart the device, so such a document is refused first.
pub(crate) fn from_slice<T: DeserializeOwned>(body: &[u8]) -> Result<T, serde_json_core::de::Error> {
    if too_deep(body, MAX_DEPTH) {
        return Err(serde_json_core::de::Error::CustomError);
    }
    let mut scratch = [0_u8; UNESCAPE_BUFFER];
    serde_json_core::from_slice_escaped(body, &mut scratch).map(|(value, _consumed)| value)
}

/// A string that is cut at a character boundary if it exceeds `N` bytes,
/// instead of failing the whole parse.
#[derive(Clone, Debug, Default)]
pub(crate) struct Text<const N: usize>(pub String<N>);

impl<'de, const N: usize> Deserialize<'de> for Text<N> {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TextVisitor<const N: usize>;

        impl<const N: usize> Visitor<'_> for TextVisitor<N> {
            type Value = Text<N>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Text<N>, E> {
                let mut out = String::new();
                for c in value.chars() {
                    if out.push(c).is_err() {
                        break;
                    }
                }
                Ok(Text(out))
            }
        }

        deserializer.deserialize_str(TextVisitor)
    }
}

/// The first element of a JSON array; the others are skipped.
#[derive(Clone, Debug)]
pub(crate) struct First<T>(pub Option<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for First<T> {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FirstVisitor<T>(core::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for FirstVisitor<T> {
            type Value = First<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an array")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<First<T>, A::Error> {
                let first = seq.next_element::<T>()?;
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(First(first))
            }
        }

        deserializer.deserialize_seq(FirstVisitor(core::marker::PhantomData))
    }
}

/// Up to `N` leading elements of a JSON array; the others are skipped.
#[derive(Clone, Debug)]
pub(crate) struct Capped<T, const N: usize>(pub Vec<T, N>);

impl<'de, T: Deserialize<'de>, const N: usize> Deserialize<'de> for Capped<T, N> {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct CappedVisitor<T, const N: usize>(core::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for CappedVisitor<T, N> {
            type Value = Capped<T, N>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an array")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Capped<T, N>, A::Error> {
                let mut items = Vec::new();
                while items.len() < N {
                    match seq.next_element::<T>()? {
                        Some(item) => {
                            // Cannot fail: the length was checked above.
                            let _ = items.push(item);
                        }
                        None => return Ok(Capped(items)),
                    }
                }
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Capped(items))
            }
        }

        deserializer.deserialize_seq(CappedVisitor(core::marker::PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;

    #[derive(Debug, Deserialize)]
    struct Known {
        a: u8,
    }

    fn nested(open: &str, close: &str, levels: usize) -> std::string::String {
        format!("{{\"x\":{}1{},\"a\":7}}", open.repeat(levels), close.repeat(levels))
    }

    #[test]
    fn deep_nesting_is_refused_before_the_parser_recurses() {
        // The object itself is one level.
        assert_eq!(from_slice::<Known>(nested("[", "]", MAX_DEPTH - 1).as_bytes()).unwrap().a, 7);
        assert!(from_slice::<Known>(nested("[", "]", MAX_DEPTH).as_bytes()).is_err());
        assert!(from_slice::<Known>(nested("{\"y\":", "}", MAX_DEPTH).as_bytes()).is_err());
        // As large as the weather buffer, never closed.
        let flood = format!("{{\"x\":{}", "[".repeat(6000));
        assert!(from_slice::<Known>(flood.as_bytes()).is_err());
    }

    #[test]
    fn brackets_in_strings_and_side_by_side_are_not_nesting() {
        let text = format!("{{\"x\":\"\\\"{}\",\"a\":7}}", "[".repeat(100));
        assert_eq!(from_slice::<Known>(text.as_bytes()).unwrap().a, 7);
        let wide = format!("{{\"x\":[{}[]],\"a\":7}}", "[],".repeat(100));
        assert_eq!(from_slice::<Known>(wide.as_bytes()).unwrap().a, 7);
        // An escaped quote does not end the string and hide what follows it.
        let hidden = format!("{{\"x\":\"\\\\\",\"y\":{}", "[".repeat(100));
        assert!(too_deep(hidden.as_bytes(), MAX_DEPTH));
    }

    std::thread_local! {
        /// Depth the parser is at, and the deepest it has been.
        static DEPTH: core::cell::Cell<(usize, usize)> = const { core::cell::Cell::new((0, 0)) };
    }

    /// Skipped like an unknown value, but counts how deep the parser goes.
    struct Probe;

    impl<'de> Deserialize<'de> for Probe {
        fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct ProbeVisitor;

            fn enter() {
                DEPTH.with(|d| d.set((d.get().0 + 1, d.get().1.max(d.get().0 + 1))));
            }

            fn leave() {
                DEPTH.with(|d| d.set((d.get().0 - 1, d.get().1)));
            }

            impl<'de> Visitor<'de> for ProbeVisitor {
                type Value = Probe;

                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("anything")
                }

                fn visit_unit<E>(self) -> Result<Probe, E> {
                    Ok(Probe)
                }

                fn visit_str<E>(self, _: &str) -> Result<Probe, E> {
                    Ok(Probe)
                }

                fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Probe, A::Error> {
                    enter();
                    while seq.next_element::<Probe>()?.is_some() {}
                    leave();
                    Ok(Probe)
                }

                fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Probe, A::Error> {
                    enter();
                    while map.next_key::<IgnoredAny>()?.is_some() {
                        map.next_value::<Probe>()?;
                    }
                    leave();
                    Ok(Probe)
                }
            }

            deserializer.deserialize_ignored_any(ProbeVisitor)
        }
    }

    fn parser_depth(body: &[u8]) -> usize {
        DEPTH.with(|d| d.set((0, 0)));
        let _ = serde_json_core::from_slice_escaped::<Probe>(body, &mut [0; 16]);
        DEPTH.with(|d| d.get().1)
    }

    #[test]
    fn the_scan_and_the_parser_agree_on_what_is_a_string() {
        // A quote in a skipped value: not a string for the parser.
        for start in ["[1\",", "[1{\",", "[1:\",", "[1 \",", "[:\",", "[\\\","] {
            let body = format!("{start}{}", "[".repeat(50));
            assert_eq!(parser_depth(body.as_bytes()), 51, "{start}");
            assert!(too_deep(body.as_bytes(), MAX_DEPTH), "{start}");
        }
        // Every text of up to 6 of these: what passes never nests deeper.
        const BYTES: &[u8] = b"[{]},:\"\\1 ";
        let (mut checked, mut deep) = (0, 0);
        for len in 1..=6_u32 {
            for n in 0..BYTES.len().pow(len) {
                let mut body = [0_u8; 6];
                let mut rest = n;
                for b in &mut body[..len as usize] {
                    *b = BYTES[rest % BYTES.len()];
                    rest /= BYTES.len();
                }
                let body = &body[..len as usize];
                let depth = parser_depth(body);
                assert!(depth <= 2 || too_deep(body, 2), "{:?}", core::str::from_utf8(body));
                checked += 1;
                deep += usize::from(depth > 2);
            }
        }
        assert!(checked > 1_000_000 && deep > 1000, "{checked} checked, {deep} deep");
    }
}
