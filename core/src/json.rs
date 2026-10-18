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

/// Parses a JSON document from bytes, resolving string escapes.
pub(crate) fn from_slice<T: DeserializeOwned>(body: &[u8]) -> Result<T, serde_json_core::de::Error> {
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
