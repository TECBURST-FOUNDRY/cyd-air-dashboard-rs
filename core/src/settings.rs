//! The user-changeable settings of the device, their validation and their
//! on-flash representation.
//!
//! # Storage slot
//!
//! One slot is one 4 KiB flash sector:
//!
//! ```text
//! "CYDS" | format u16 LE (=1) | sequence u32 LE | payload length u16 LE | CRC-32 u32 LE of payload | payload
//! ```
//!
//! The firmware alternates between two slots; [`newest`] picks the valid one
//! with the higher sequence, so a power cut during a save keeps the previous
//! settings. The unused rest of a slot is `0xFF` (erased flash).
//!
//! # Payload
//!
//! A list of `tag u8, length u8, bytes` entries. Unknown tags are skipped and
//! missing or invalid values take their default, so later versions can add
//! fields without a migration. Strings are UTF-8, floats are `f32` bits
//! little-endian, booleans one byte (0/1), [`Lang`] one byte (0 = English,
//! 1 = German). If a tag occurs twice, the last one wins.
//!
//! | Tag | Content |
//! |---|---|
//! | 1..=3 | legacy: SSID of network 0..=2 (read only, see below) |
//! | 4..=6 | legacy: password of network 0..=2 (belongs to the SSID with the same index) |
//! | 7 | OpenWeatherMap API key |
//! | 8 | location kind: 0 = automatic, 1 = fixed |
//! | 9 | fixed location: city |
//! | 10 | fixed location: latitude (`f32`) |
//! | 11 | fixed location: longitude (`f32`) |
//! | 12 | language |
//! | 13 | time zone (POSIX rule) |
//! | 14 | brightness in percent |
//! | 15 | night brightness in percent |
//! | 16 | temperature offset (`f32`) |
//! | 17 | buzzer |
//! | 18 | touch click |
//! | 19 | quiet hours from |
//! | 20 | quiet hours to |
//! | 21 | InfluxDB URL |
//! | 22 | InfluxDB organisation |
//! | 23 | InfluxDB bucket |
//! | 24 | InfluxDB token |
//! | 25 | one WiFi network, repeated once per network: `ssid_len u8`, SSID, password (the rest of the entry; empty = open network) |
//!
//! # WiFi networks
//!
//! Up to [`MAX_NETWORKS`] networks are stored, one tag-25 entry each, in
//! order of preference. Older firmware stored three networks in the tags
//! 1..=6; those are still read (networks with a non-empty SSID, in index
//! order) and come first, followed by the tag-25 entries. Saving always writes
//! tag-25 entries only, so the format number stays 1. Entries beyond
//! [`MAX_NETWORKS`], with an empty or over-long SSID or with invalid UTF-8 are
//! dropped; a repeated SSID keeps its first entry.

use heapless::{String, Vec};

use crate::crc::crc32;
use crate::text::Lang;
use crate::time::{TIMEZONE_GERMANY, TzRule};

/// How many WiFi networks can be stored. Twenty networks with the longest
/// possible names and passwords take about 2 KiB of the 4 KiB slot.
pub const MAX_NETWORKS: usize = 20;

/// Size of one storage slot (one flash sector) in bytes.
pub const SLOT_SIZE: usize = 4096;

/// A WiFi network to join.
#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    /// Network name (1 to 32 bytes).
    pub ssid: String<32>,
    /// WPA2 passphrase; empty for an open network.
    pub password: String<64>,
}

/// Where the weather is looked up.
#[derive(Clone, Debug, PartialEq)]
pub enum Location {
    /// Determined from the public IP address.
    Auto,
    /// A fixed place.
    Fixed {
        /// Name shown on the weather screen.
        city: String<32>,
        /// Degrees north.
        latitude: f32,
        /// Degrees east.
        longitude: f32,
    },
}

/// InfluxDB connection (plain HTTP, API v2).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Influx {
    /// `http://host[:port]`.
    pub url: String<96>,
    /// Organisation.
    pub org: String<32>,
    /// Bucket.
    pub bucket: String<32>,
    /// API token; empty switches the history off.
    pub token: String<128>,
}

/// Everything the user can change.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// WiFi networks in order of preference.
    pub networks: Vec<Network, MAX_NETWORKS>,
    /// OpenWeatherMap API key; empty = no weather.
    pub owm_key: String<64>,
    /// Weather location.
    pub location: Location,
    /// Display language.
    pub lang: Lang,
    /// POSIX time zone rule.
    pub timezone: String<64>,
    /// Day brightness in percent, 5..=100.
    pub brightness: u8,
    /// Night brightness in percent, 0..=100.
    pub night_brightness: u8,
    /// Correction added to the room temperature in °C, -20.0..=20.0.
    pub temp_offset: f32,
    /// Whether the alarm may sound.
    pub buzzer: bool,
    /// Whether a tap clicks.
    pub touch_click: bool,
    /// First hour (0..=23) without alarm tone.
    pub quiet_from: u8,
    /// Hour (0..=23) when the alarm tone is allowed again; equal to
    /// `quiet_from` means no quiet hours.
    pub quiet_to: u8,
    /// InfluxDB history.
    pub influx: Influx,
}

fn small<const N: usize>(s: &str) -> String<N> {
    String::try_from(s).unwrap_or_default()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            networks: Vec::new(),
            owm_key: String::new(),
            location: Location::Auto,
            lang: Lang::En,
            timezone: small(TIMEZONE_GERMANY),
            brightness: 70,
            night_brightness: 20,
            temp_offset: -9.8,
            buzzer: true,
            touch_click: true,
            quiet_from: 22,
            quiet_to: 7,
            influx: Influx::default(),
        }
    }
}

/// The output buffer is too small.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overflow;

impl core::fmt::Display for Overflow {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("output buffer too small")
    }
}

impl core::error::Error for Overflow {}

/// The setting a [`FieldError`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// SSID of a WiFi network. Errors in the stored list do not say which
    /// network: the list is edited one network at a time.
    Ssid,
    /// Password of a WiFi network.
    Password,
    /// OpenWeatherMap API key.
    OwmKey,
    /// Location kind (automatic or fixed).
    Location,
    /// City of a fixed location.
    City,
    /// Latitude of a fixed location.
    Latitude,
    /// Longitude of a fixed location.
    Longitude,
    /// Display language.
    Lang,
    /// Time zone.
    Timezone,
    /// Day brightness.
    Brightness,
    /// Night brightness.
    NightBrightness,
    /// Temperature offset.
    TempOffset,
    /// Start of the quiet hours.
    QuietFrom,
    /// End of the quiet hours.
    QuietTo,
    /// InfluxDB URL.
    InfluxUrl,
    /// InfluxDB organisation.
    InfluxOrg,
    /// InfluxDB bucket.
    InfluxBucket,
    /// InfluxDB token.
    InfluxToken,
    /// The request itself: wrong page, missing or unknown action, bad index.
    Request,
}

/// What is wrong with a [`Field`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// A value is needed but empty.
    Required,
    /// More bytes than the field holds.
    TooLong,
    /// Not a (finite) number.
    NotANumber,
    /// A number outside the allowed range.
    OutOfRange,
    /// A list that cannot take another entry.
    Full,
    /// Anything else: bad syntax, too short, duplicate.
    Invalid,
    /// The InfluxDB URL points to another host but the stored token would
    /// stay: it must be entered again for the new server.
    TokenForNewHost,
}

/// The first problem found in a [`Settings`] value or a submitted form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldError {
    /// Where.
    pub field: Field,
    /// What.
    pub problem: Problem,
}

impl core::fmt::Display for FieldError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}: {:?}", self.field, self.problem)
    }
}

impl core::error::Error for FieldError {}

const fn err(field: Field, problem: Problem) -> FieldError {
    FieldError { field, problem }
}

// ---------------------------------------------------------------------------
// TLV
// ---------------------------------------------------------------------------

mod tag {
    pub const LEGACY_SSID: u8 = 1; // 1..=3
    pub const LEGACY_PASSWORD: u8 = 4; // 4..=6
    pub const OWM_KEY: u8 = 7;
    pub const LOC_KIND: u8 = 8;
    pub const CITY: u8 = 9;
    pub const LATITUDE: u8 = 10;
    pub const LONGITUDE: u8 = 11;
    pub const LANG: u8 = 12;
    pub const TIMEZONE: u8 = 13;
    pub const BRIGHTNESS: u8 = 14;
    pub const NIGHT_BRIGHTNESS: u8 = 15;
    pub const TEMP_OFFSET: u8 = 16;
    pub const BUZZER: u8 = 17;
    pub const TOUCH_CLICK: u8 = 18;
    pub const QUIET_FROM: u8 = 19;
    pub const QUIET_TO: u8 = 20;
    pub const INFLUX_URL: u8 = 21;
    pub const INFLUX_ORG: u8 = 22;
    pub const INFLUX_BUCKET: u8 = 23;
    pub const INFLUX_TOKEN: u8 = 24;
    pub const NETWORK: u8 = 25;
}

struct Writer<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl Writer<'_> {
    fn put(&mut self, tag: u8, bytes: &[u8]) -> Result<(), Overflow> {
        let len = u8::try_from(bytes.len()).map_err(|_| Overflow)?;
        let end = self.pos + 2 + bytes.len();
        let dst = self.buf.get_mut(self.pos..end).ok_or(Overflow)?;
        dst[0] = tag;
        dst[1] = len;
        dst[2..].copy_from_slice(bytes);
        self.pos = end;
        Ok(())
    }

    fn put_f32(&mut self, tag: u8, v: f32) -> Result<(), Overflow> {
        self.put(tag, &v.to_bits().to_le_bytes())
    }
}

/// `true` if `s` has a control character (below 0x20 or 0x7F): it would break
/// a request line or a header if it got that far.
pub(crate) fn has_control(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7F)
}

/// Stored text; `None` (so the default) for bad UTF-8, a value that is too
/// long, or one with a control character, like every other invalid value.
fn text<const N: usize>(bytes: &[u8]) -> Option<String<N>> {
    let s = core::str::from_utf8(bytes).ok().filter(|s| !has_control(s))?;
    String::try_from(s).ok()
}

/// How many networks the legacy tags 1..=6 can carry.
const LEGACY_NETWORKS: usize = 3;

/// `ssid_len, ssid, password` of a tag-25 entry.
fn network_entry(bytes: &[u8]) -> Option<Network> {
    let (&len, rest) = bytes.split_first()?;
    let (ssid, password) = rest.split_at_checked(usize::from(len))?;
    let ssid = text::<32>(ssid).filter(|s| !s.is_empty())?;
    Some(Network { ssid, password: text(password)? })
}

fn float(bytes: &[u8]) -> Option<f32> {
    let v = f32::from_bits(u32::from_le_bytes(bytes.try_into().ok()?));
    v.is_finite().then_some(v)
}

fn flag(bytes: &[u8]) -> Option<bool> {
    match bytes {
        [0] => Some(false),
        [1] => Some(true),
        _ => None,
    }
}

fn byte_in(bytes: &[u8], range: core::ops::RangeInclusive<u8>) -> Option<u8> {
    match bytes {
        [v] if range.contains(v) => Some(*v),
        _ => None,
    }
}

impl Settings {
    /// Serialises the settings as a tag-length-value payload and returns its
    /// length.
    ///
    /// # Errors
    ///
    /// [`Overflow`] if `out` is too small.
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Overflow> {
        let mut w = Writer { buf: out, pos: 0 };
        for n in &self.networks {
            let mut entry = Vec::<u8, 97>::new();
            let ssid_len = u8::try_from(n.ssid.len()).map_err(|_| Overflow)?;
            entry.push(ssid_len).map_err(|_| Overflow)?;
            entry.extend_from_slice(n.ssid.as_bytes()).map_err(|_| Overflow)?;
            entry.extend_from_slice(n.password.as_bytes()).map_err(|_| Overflow)?;
            w.put(tag::NETWORK, &entry)?;
        }
        w.put(tag::OWM_KEY, self.owm_key.as_bytes())?;
        match &self.location {
            Location::Auto => w.put(tag::LOC_KIND, &[0])?,
            Location::Fixed { city, latitude, longitude } => {
                w.put(tag::LOC_KIND, &[1])?;
                w.put(tag::CITY, city.as_bytes())?;
                w.put_f32(tag::LATITUDE, *latitude)?;
                w.put_f32(tag::LONGITUDE, *longitude)?;
            }
        }
        w.put(tag::LANG, &[u8::from(self.lang == Lang::De)])?;
        w.put(tag::TIMEZONE, self.timezone.as_bytes())?;
        w.put(tag::BRIGHTNESS, &[self.brightness])?;
        w.put(tag::NIGHT_BRIGHTNESS, &[self.night_brightness])?;
        w.put_f32(tag::TEMP_OFFSET, self.temp_offset)?;
        w.put(tag::BUZZER, &[u8::from(self.buzzer)])?;
        w.put(tag::TOUCH_CLICK, &[u8::from(self.touch_click)])?;
        w.put(tag::QUIET_FROM, &[self.quiet_from])?;
        w.put(tag::QUIET_TO, &[self.quiet_to])?;
        w.put(tag::INFLUX_URL, self.influx.url.as_bytes())?;
        w.put(tag::INFLUX_ORG, self.influx.org.as_bytes())?;
        w.put(tag::INFLUX_BUCKET, self.influx.bucket.as_bytes())?;
        w.put(tag::INFLUX_TOKEN, self.influx.token.as_bytes())?;
        Ok(w.pos)
    }

    /// Reads a payload written by [`encode`](Self::encode), as leniently as
    /// possible: unknown tags are skipped, a truncated tail is ignored, and a
    /// missing or invalid value takes its default.
    #[must_use]
    pub fn decode(payload: &[u8]) -> Self {
        let mut s = Self::default();
        let mut ssids: [Option<String<32>>; LEGACY_NETWORKS] = [None, None, None];
        let mut passwords: [Option<String<64>>; LEGACY_NETWORKS] = [None, None, None];
        let mut listed = Vec::<Network, MAX_NETWORKS>::new();
        let (mut fixed, mut city, mut lat, mut lon) = (false, None::<String<32>>, None, None);

        let mut rest = payload;
        while let [t, len, tail @ ..] = rest {
            let len = usize::from(*len);
            let Some((value, next)) = tail.split_at_checked(len) else { break };
            rest = next;
            match *t {
                t @ 1..=3 => ssids[usize::from(t - tag::LEGACY_SSID)] = text(value),
                t @ 4..=6 => passwords[usize::from(t - tag::LEGACY_PASSWORD)] = text(value),
                tag::NETWORK => {
                    if let Some(n) = network_entry(value) {
                        // Full list: further entries are dropped.
                        let _ = listed.push(n);
                    }
                }
                tag::OWM_KEY => s.owm_key = text(value).unwrap_or_default(),
                tag::LOC_KIND => fixed = value == [1],
                tag::CITY => city = text(value),
                tag::LATITUDE => lat = float(value).filter(|v| (-90.0..=90.0).contains(v)),
                tag::LONGITUDE => lon = float(value).filter(|v| (-180.0..=180.0).contains(v)),
                tag::LANG => {
                    s.lang = match value {
                        [1] => Lang::De,
                        _ => Lang::En,
                    }
                }
                tag::TIMEZONE => {
                    if let Some(tz) = text::<64>(value).filter(|tz| TzRule::parse(tz).is_ok()) {
                        s.timezone = tz;
                    }
                }
                tag::BRIGHTNESS => s.brightness = byte_in(value, 5..=100).unwrap_or(s.brightness),
                tag::NIGHT_BRIGHTNESS => {
                    s.night_brightness = byte_in(value, 0..=100).unwrap_or(s.night_brightness)
                }
                tag::TEMP_OFFSET => {
                    s.temp_offset =
                        float(value).filter(|v| (-20.0..=20.0).contains(v)).unwrap_or(s.temp_offset);
                }
                tag::BUZZER => s.buzzer = flag(value).unwrap_or(s.buzzer),
                tag::TOUCH_CLICK => s.touch_click = flag(value).unwrap_or(s.touch_click),
                tag::QUIET_FROM => s.quiet_from = byte_in(value, 0..=23).unwrap_or(s.quiet_from),
                tag::QUIET_TO => s.quiet_to = byte_in(value, 0..=23).unwrap_or(s.quiet_to),
                tag::INFLUX_URL => s.influx.url = text(value).unwrap_or_default(),
                tag::INFLUX_ORG => s.influx.org = text(value).unwrap_or_default(),
                tag::INFLUX_BUCKET => s.influx.bucket = text(value).unwrap_or_default(),
                tag::INFLUX_TOKEN => s.influx.token = text(value).unwrap_or_default(),
                _ => {}
            }
        }

        let legacy = ssids.into_iter().zip(passwords).filter_map(|(ssid, password)| {
            let ssid = ssid.filter(|s| !s.is_empty())?;
            Some(Network { ssid, password: password.unwrap_or_default() })
        });
        for n in legacy.chain(listed) {
            if !s.networks.iter().any(|o| o.ssid == n.ssid) {
                // Dropped when the list is full.
                let _ = s.networks.push(n);
            }
        }
        if let (true, Some(city), Some(latitude), Some(longitude)) = (fixed, city, lat, lon)
            && !city.is_empty()
        {
            s.location = Location::Fixed { city, latitude, longitude };
        }
        s
    }

    /// Checks every field and reports the first problem found.
    ///
    /// # Errors
    ///
    /// A [`FieldError`] naming the field and what is wrong with it.
    pub fn validate(&self) -> Result<(), FieldError> {
        self.check_text()?;
        for (i, n) in self.networks.iter().enumerate() {
            if n.ssid.is_empty() {
                return Err(err(Field::Ssid, Problem::Required));
            }
            if self.networks[..i].iter().any(|o| o.ssid == n.ssid) {
                return Err(err(Field::Ssid, Problem::Invalid));
            }
            match n.password.len() {
                0 | 8..=63 => {}
                64.. => return Err(err(Field::Password, Problem::TooLong)),
                _ => return Err(err(Field::Password, Problem::Invalid)),
            }
        }
        if let Location::Fixed { city, latitude, longitude } = &self.location {
            if city.is_empty() {
                return Err(err(Field::City, Problem::Required));
            }
            check_float(*latitude, 90.0, Field::Latitude)?;
            check_float(*longitude, 180.0, Field::Longitude)?;
        }
        if self.timezone.is_empty() {
            return Err(err(Field::Timezone, Problem::Required));
        }
        if TzRule::parse(&self.timezone).is_err() {
            return Err(err(Field::Timezone, Problem::Invalid));
        }
        check_range(self.brightness, 5, 100, Field::Brightness)?;
        check_range(self.night_brightness, 0, 100, Field::NightBrightness)?;
        check_float(self.temp_offset, 20.0, Field::TempOffset)?;
        check_range(self.quiet_from, 0, 23, Field::QuietFrom)?;
        check_range(self.quiet_to, 0, 23, Field::QuietTo)?;
        if !self.influx.token.is_empty() {
            if self.influx.url.is_empty() {
                return Err(err(Field::InfluxUrl, Problem::Required));
            }
            if influx_endpoint(&self.influx.url).is_none() {
                return Err(err(Field::InfluxUrl, Problem::Invalid));
            }
            if self.influx.org.is_empty() {
                return Err(err(Field::InfluxOrg, Problem::Required));
            }
            if self.influx.bucket.is_empty() {
                return Err(err(Field::InfluxBucket, Problem::Required));
            }
        }
        Ok(())
    }
}

impl Settings {
    /// No text field has a control character (below 0x20, 0x7F), so a stored
    /// value can never reach a request line or header.
    fn check_text(&self) -> Result<(), FieldError> {
        let bad = |s: &str, field| if has_control(s) { Err(err(field, Problem::Invalid)) } else { Ok(()) };
        for n in &self.networks {
            bad(&n.ssid, Field::Ssid)?;
            bad(&n.password, Field::Password)?;
        }
        bad(&self.owm_key, Field::OwmKey)?;
        if let Location::Fixed { city, .. } = &self.location {
            bad(city, Field::City)?;
        }
        bad(&self.timezone, Field::Timezone)?;
        bad(&self.influx.url, Field::InfluxUrl)?;
        bad(&self.influx.org, Field::InfluxOrg)?;
        bad(&self.influx.bucket, Field::InfluxBucket)?;
        bad(&self.influx.token, Field::InfluxToken)
    }
}

fn check_range(v: u8, min: u8, max: u8, field: Field) -> Result<(), FieldError> {
    if (min..=max).contains(&v) { Ok(()) } else { Err(err(field, Problem::OutOfRange)) }
}

/// Accepts `-limit..=limit`.
fn check_float(v: f32, limit: f32, field: Field) -> Result<(), FieldError> {
    if !v.is_finite() {
        Err(err(field, Problem::NotANumber))
    } else if v.abs() > limit {
        Err(err(field, Problem::OutOfRange))
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Slot
// ---------------------------------------------------------------------------

const MAGIC: &[u8; 4] = b"CYDS";
const FORMAT: u16 = 1;
const HEADER: usize = 16;

/// Writes `settings` as a complete storage slot with the given sequence
/// number; the unused rest is filled with `0xFF`.
///
/// # Errors
///
/// [`Overflow`] if the payload does not fit (it always does for valid
/// settings).
pub fn write_slot(settings: &Settings, sequence: u32, out: &mut [u8; SLOT_SIZE]) -> Result<(), Overflow> {
    out.fill(0xFF);
    let len = settings.encode(&mut out[HEADER..])?;
    let crc = crc32(&out[HEADER..HEADER + len]);
    out[0..4].copy_from_slice(MAGIC);
    out[4..6].copy_from_slice(&FORMAT.to_le_bytes());
    out[6..10].copy_from_slice(&sequence.to_le_bytes());
    out[10..12].copy_from_slice(&u16::try_from(len).map_err(|_| Overflow)?.to_le_bytes());
    out[12..16].copy_from_slice(&crc.to_le_bytes());
    Ok(())
}

/// Reads a storage slot. `None` unless magic, format, length and CRC are
/// right (erased, torn or foreign data).
#[must_use]
pub fn read_slot(slot: &[u8]) -> Option<(u32, Settings)> {
    let head = slot.get(..HEADER)?;
    if &head[0..4] != MAGIC || u16::from_le_bytes([head[4], head[5]]) != FORMAT {
        return None;
    }
    let sequence = u32::from_le_bytes([head[6], head[7], head[8], head[9]]);
    let len = usize::from(u16::from_le_bytes([head[10], head[11]]));
    let crc = u32::from_le_bytes([head[12], head[13], head[14], head[15]]);
    let payload = slot.get(HEADER..HEADER + len)?;
    (crc32(payload) == crc).then(|| (sequence, Settings::decode(payload)))
}

/// Picks the slot with the higher sequence number. The comparison survives
/// the counter wrapping around.
#[must_use]
pub fn newest(a: Option<(u32, Settings)>, b: Option<(u32, Settings)>) -> Option<(u32, Settings)> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if b.0.wrapping_sub(a.0).cast_signed() > 0 { b } else { a }),
        (a, b) => a.or(b),
    }
}

// ---------------------------------------------------------------------------
// InfluxDB endpoint
// ---------------------------------------------------------------------------

/// Splits `http://host[:port][/]` into host and port (default 80). `None` for
/// `https`, paths, IPv6 literals and anything else that is not that shape.
#[must_use]
pub fn influx_endpoint(url: &str) -> Option<(&str, u16)> {
    let scheme = url.get(..7)?;
    if !scheme.eq_ignore_ascii_case("http://") {
        return None;
    }
    let rest = &url[7..];
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = match rest.split_once(':') {
        Some((host, port)) => {
            let ok = !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit());
            (host, if ok { port.parse::<u16>().ok().filter(|p| *p != 0)? } else { return None })
        }
        None => (rest, 80),
    };
    let host_ok = !host.is_empty()
        && host.len() <= 63
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    host_ok.then_some((host, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s<const N: usize>(v: &str) -> String<N> {
        String::try_from(v).unwrap()
    }

    fn net(ssid: &str, pw: &str) -> Network {
        Network { ssid: s(ssid), password: s(pw) }
    }

    fn filled() -> Settings {
        let mut st = Settings::default();
        st.networks.push(net("Home", "hunter2hunter2")).unwrap();
        st.networks.push(net("Büro Gast", "")).unwrap();
        st.networks.push(net("Café", "pässwörd-ü")).unwrap();
        st.owm_key = s("0123456789abcdef0123456789abcdef");
        st.location = Location::Fixed { city: s("Berlin"), latitude: 52.52, longitude: 13.40 };
        st.lang = Lang::De;
        st.timezone = s("EST5EDT,M3.2.0,M11.1.0");
        st.brightness = 55;
        st.night_brightness = 0;
        st.temp_offset = 3.5;
        st.buzzer = false;
        st.touch_click = false;
        st.quiet_from = 23;
        st.quiet_to = 6;
        st.influx = Influx {
            url: s("http://192.168.1.5:8086"),
            org: s("home"),
            bucket: s("air"),
            token: s("tok_ABC=="),
        };
        st
    }

    #[test]
    fn default_values_match_the_design() {
        let d = Settings::default();
        assert!(d.networks.is_empty());
        assert_eq!(d.location, Location::Auto);
        assert_eq!(d.lang, Lang::En);
        assert_eq!(d.timezone.as_str(), TIMEZONE_GERMANY);
        assert_eq!((d.brightness, d.night_brightness), (70, 20));
        assert!((d.temp_offset + 9.8).abs() < 1e-6);
        assert!(d.buzzer && d.touch_click);
        assert_eq!((d.quiet_from, d.quiet_to), (22, 7));
        assert!(d.influx.token.is_empty());
        assert_eq!(d.validate(), Ok(()));
    }

    #[test]
    fn payload_round_trips() {
        for st in [Settings::default(), filled()] {
            let mut buf = [0u8; 1024];
            let n = st.encode(&mut buf).unwrap();
            assert_eq!(Settings::decode(&buf[..n]), st);
        }
    }

    #[test]
    fn worst_case_payload_fits_a_slot() {
        let mut st = Settings::default();
        for i in 0..MAX_NETWORKS {
            // Distinct, maximum-length SSIDs and passwords.
            let ssid = std::format!("{i:02}{}", "s".repeat(30));
            let password = std::format!("{i:02}{}", "p".repeat(61));
            st.networks.push(Network { ssid: s(&ssid), password: s(&password) }).unwrap();
        }
        assert_eq!(st.networks.len(), 20);
        assert!(st.networks.iter().all(|n| n.ssid.len() == 32 && n.password.len() == 63));
        st.owm_key = s(&"k".repeat(64));
        st.location = Location::Fixed { city: s(&"c".repeat(32)), latitude: -12.3456, longitude: 123.4567 };
        st.timezone = s(&"T".repeat(64));
        st.influx = Influx {
            url: s(&"u".repeat(96)),
            org: s(&"o".repeat(32)),
            bucket: s(&"b".repeat(32)),
            token: s(&"t".repeat(128)),
        };
        let mut buf = [0u8; SLOT_SIZE];
        let used = st.encode(&mut buf[HEADER..]).unwrap();
        std::println!("worst case payload: {used} of {} bytes", SLOT_SIZE - HEADER);
        assert!(used < SLOT_SIZE - HEADER);
        let mut slot = [0u8; SLOT_SIZE];
        write_slot(&st, 1, &mut slot).unwrap();
        let (_, back) = read_slot(&slot).unwrap();
        // The time zone is replaced by the default on decode (not a valid rule); everything else survives.
        assert_eq!(back.networks, st.networks);
        assert_eq!(back.influx, st.influx);
        assert_eq!(back.owm_key, st.owm_key);
    }

    #[test]
    fn more_than_the_maximum_is_an_error_on_push_and_dropped_on_decode() {
        let mut st = Settings::default();
        for i in 0..MAX_NETWORKS {
            st.networks.push(net(&std::format!("n{i}"), "")).unwrap();
        }
        assert!(st.networks.push(net("extra", "")).is_err());
        // A payload with more entries than fit keeps the first MAX_NETWORKS.
        let mut payload = std::vec::Vec::new();
        for i in 0..MAX_NETWORKS + 3 {
            let name = std::format!("n{i}");
            payload.extend_from_slice(&[
                tag::NETWORK,
                u8::try_from(name.len() + 1).unwrap(),
                u8::try_from(name.len()).unwrap(),
            ]);
            payload.extend_from_slice(name.as_bytes());
        }
        let got = Settings::decode(&payload);
        assert_eq!(got.networks.len(), MAX_NETWORKS);
        assert_eq!(got.networks[MAX_NETWORKS - 1].ssid.as_str(), "n19");
    }

    #[test]
    fn slots_written_with_the_legacy_network_tags_still_decode() {
        // What the previous format wrote for three networks, byte for byte.
        let mut payload = std::vec::Vec::new();
        let mut put = |t: u8, v: &[u8]| {
            payload.extend_from_slice(&[t, u8::try_from(v.len()).unwrap()]);
            payload.extend_from_slice(v);
        };
        put(1, b"Home");
        put(4, b"hunter2hunter2");
        put(2, b"Guest");
        put(5, b"");
        put(3, b"Caf\xc3\xa9");
        put(6, b"p\xc3\xa4ssw\xc3\xb6rd");
        put(tag::BRIGHTNESS, &[40]);
        let mut slot = [0xFFu8; SLOT_SIZE];
        slot[HEADER..HEADER + payload.len()].copy_from_slice(&payload);
        slot[0..4].copy_from_slice(b"CYDS");
        slot[4..6].copy_from_slice(&1u16.to_le_bytes());
        slot[6..10].copy_from_slice(&7u32.to_le_bytes());
        slot[10..12].copy_from_slice(&u16::try_from(payload.len()).unwrap().to_le_bytes());
        slot[12..16].copy_from_slice(&crc32(&payload).to_le_bytes());

        let (seq, st) = read_slot(&slot).unwrap();
        assert_eq!(seq, 7);
        assert_eq!(st.brightness, 40);
        assert_eq!(
            st.networks.as_slice(),
            [net("Home", "hunter2hunter2"), net("Guest", ""), net("Caf\u{e9}", "p\u{e4}ssw\u{f6}rd")]
        );

        // Re-saving converts to the new tags, and adding networks on top works.
        let mut more = st.clone();
        more.networks.push(net("Fourth", "12345678")).unwrap();
        let mut out = [0u8; SLOT_SIZE];
        write_slot(&more, 8, &mut out).unwrap();
        assert_eq!(read_slot(&out), Some((8, more)));
        // A mixed payload: legacy networks first, then the new entries; a repeated SSID is dropped.
        let mut mixed = payload.clone();
        mixed.extend_from_slice(&[tag::NETWORK, 5, 4, b'H', b'o', b'm', b'e']);
        mixed.extend_from_slice(&[tag::NETWORK, 3, 2, b'N', b'w']);
        let got = Settings::decode(&mixed);
        let names: std::vec::Vec<_> = got.networks.iter().map(|n| n.ssid.as_str()).collect();
        assert_eq!(names, ["Home", "Guest", "Caf\u{e9}", "Nw"]);
        assert_eq!(got.networks[0].password.as_str(), "hunter2hunter2");
    }

    #[test]
    fn network_entries_carry_ssid_and_password() {
        let mut st = Settings::default();
        st.networks.push(net("A", "")).unwrap();
        st.networks.push(net("B\u{fc}ro", "12345678")).unwrap();
        let mut buf = [0u8; 1024];
        let n = st.encode(&mut buf).unwrap();
        // tag 25, length, ssid_len, ssid ... (then the remaining fields)
        assert_eq!(&buf[..5], &[25, 2, 1, b'A', 25]);
        assert_eq!(buf[5], 1 + 5 + 8);
        assert_eq!(Settings::decode(&buf[..n]).networks, st.networks);
    }

    #[test]
    fn encode_reports_overflow() {
        let mut small = [0u8; 20];
        assert_eq!(filled().encode(&mut small), Err(Overflow));
        assert_eq!(Settings::default().encode(&mut []), Err(Overflow));
    }

    #[test]
    fn decode_skips_unknown_tags_and_ignores_a_truncated_tail() {
        let st = filled();
        let mut buf = [0u8; 1024];
        buf[0] = 200; // unknown tag first
        buf[1] = 3;
        buf[2..5].copy_from_slice(b"xyz");
        let n = st.encode(&mut buf[5..]).unwrap() + 5;
        assert_eq!(Settings::decode(&buf[..n]), st);

        // A truncated last entry (the token) is dropped, everything before survives.
        let cut = Settings::decode(&buf[..n - 3]);
        assert_eq!(cut.influx.token.as_str(), "");
        assert_eq!(cut.influx.bucket.as_str(), "air");
        // Declared length beyond the end.
        assert_eq!(Settings::decode(&[tag::BRIGHTNESS, 200, 1]), Settings::default());
        assert_eq!(Settings::decode(&[tag::BRIGHTNESS]), Settings::default());
        assert_eq!(Settings::decode(&[]), Settings::default());
    }

    #[test]
    fn decode_replaces_invalid_values_by_defaults() {
        let mut p = std::vec::Vec::new();
        let mut put = |t: u8, v: &[u8]| {
            p.push(t);
            p.push(u8::try_from(v.len()).unwrap());
            p.extend_from_slice(v);
        };
        put(tag::BRIGHTNESS, &[3]); // below 5
        put(tag::NIGHT_BRIGHTNESS, &[101]);
        put(tag::TEMP_OFFSET, &f32::NAN.to_bits().to_le_bytes());
        put(tag::BUZZER, &[7]);
        put(tag::QUIET_FROM, &[24]);
        put(tag::QUIET_TO, &[1, 2]);
        put(tag::TIMEZONE, b"not a zone");
        put(tag::OWM_KEY, &[0xFF, 0xFE]); // not UTF-8
        put(tag::LOC_KIND, &[1]);
        put(tag::CITY, b"Nowhere");
        put(tag::LATITUDE, &123.0f32.to_bits().to_le_bytes());
        put(tag::LONGITUDE, &10.0f32.to_bits().to_le_bytes());
        put(tag::LEGACY_SSID, b""); // empty SSID is no network
        put(tag::LEGACY_SSID + 1, b"Ok");
        put(tag::NETWORK, &[0, b'x']); // empty SSID in a new entry
        put(tag::NETWORK, &[9, b'x']); // SSID longer than the entry
        put(tag::NETWORK, &[33; 34]); // SSID longer than 32
        put(tag::NETWORK, &[]); // no length byte
        assert_eq!(
            Settings::decode(&p),
            Settings { networks: Vec::from_slice(&[net("Ok", "")]).unwrap(), ..Settings::default() }
        );
    }

    #[test]
    fn last_tag_wins() {
        let p = [tag::BRIGHTNESS, 1, 30, tag::BRIGHTNESS, 1, 40];
        assert_eq!(Settings::decode(&p).brightness, 40);
    }

    #[test]
    fn validate_networks() {
        let mut st = Settings::default();
        st.networks.push(net("A", "")).unwrap();
        st.networks.push(net("A", "")).unwrap();
        assert_eq!(st.validate(), Err(err(Field::Ssid, Problem::Invalid)));
        st.networks[1] = net("", "");
        assert_eq!(st.validate(), Err(err(Field::Ssid, Problem::Required)));
        st.networks[1] = net("B", "short");
        assert_eq!(st.validate(), Err(err(Field::Password, Problem::Invalid)));
        st.networks[1] = net("B", "1234567");
        assert_eq!(st.validate(), Err(err(Field::Password, Problem::Invalid)));
        st.networks[1] = net("B", "12345678");
        assert_eq!(st.validate(), Ok(()));
        st.networks[1] = net("B", &"x".repeat(63));
        assert_eq!(st.validate(), Ok(()));
        st.networks[1] = net("B", &"x".repeat(64));
        assert_eq!(st.validate(), Err(err(Field::Password, Problem::TooLong)));
    }

    #[test]
    fn validate_location() {
        let mut st = Settings::default();
        let fixed =
            |city: &str, la: f32, lo: f32| Location::Fixed { city: s(city), latitude: la, longitude: lo };
        st.location = fixed("", 1.0, 1.0);
        assert_eq!(st.validate(), Err(err(Field::City, Problem::Required)));
        st.location = fixed("X", 90.5, 1.0);
        assert_eq!(st.validate(), Err(err(Field::Latitude, Problem::OutOfRange)));
        st.location = fixed("X", f32::NAN, 1.0);
        assert_eq!(st.validate(), Err(err(Field::Latitude, Problem::NotANumber)));
        st.location = fixed("X", 1.0, -180.5);
        assert_eq!(st.validate(), Err(err(Field::Longitude, Problem::OutOfRange)));
        st.location = fixed("X", -90.0, 180.0);
        assert_eq!(st.validate(), Ok(()));
    }

    #[test]
    fn validate_ranges_and_timezone() {
        let ok = Settings::default();
        let check = |f: fn(&mut Settings), e: FieldError| {
            let mut st = ok.clone();
            f(&mut st);
            assert_eq!(st.validate(), Err(e));
        };
        check(|s| s.brightness = 4, err(Field::Brightness, Problem::OutOfRange));
        check(|s| s.brightness = 101, err(Field::Brightness, Problem::OutOfRange));
        check(|s| s.night_brightness = 101, err(Field::NightBrightness, Problem::OutOfRange));
        check(|s| s.temp_offset = 20.5, err(Field::TempOffset, Problem::OutOfRange));
        check(|s| s.temp_offset = f32::INFINITY, err(Field::TempOffset, Problem::NotANumber));
        check(|s| s.quiet_from = 24, err(Field::QuietFrom, Problem::OutOfRange));
        check(|s| s.quiet_to = 24, err(Field::QuietTo, Problem::OutOfRange));
        check(|s| s.timezone = s_empty(), err(Field::Timezone, Problem::Required));
        check(|s| s.timezone = super::small("Mars/Olympus"), err(Field::Timezone, Problem::Invalid));
        let mut st = ok;
        st.brightness = 5;
        st.night_brightness = 0;
        st.temp_offset = -20.0;
        st.quiet_from = 7;
        st.quiet_to = 7;
        assert_eq!(st.validate(), Ok(()));
    }

    #[test]
    fn validate_rejects_control_characters_in_every_text_field() {
        for bad in ["a\nb", "a\rb", "a\0b", "a\tb", "a\x1fb", "a\x7fb", "\n"] {
            let check = |f: fn(&mut Settings, &str), field: Field| {
                let mut st = filled();
                f(&mut st, bad);
                assert_eq!(st.validate(), Err(err(field, Problem::Invalid)), "{field:?} {bad:?}");
            };
            check(|st, v| st.networks[0].ssid = s(v), Field::Ssid);
            check(|st, v| st.networks[0].password = s(v), Field::Password);
            check(|st, v| st.owm_key = s(v), Field::OwmKey);
            check(
                |st, v| st.location = Location::Fixed { city: s(v), latitude: 1.0, longitude: 2.0 },
                Field::City,
            );
            check(|st, v| st.timezone = s(v), Field::Timezone);
            check(|st, v| st.influx.url = s(v), Field::InfluxUrl);
            check(|st, v| st.influx.org = s(v), Field::InfluxOrg);
            check(|st, v| st.influx.bucket = s(v), Field::InfluxBucket);
            check(|st, v| st.influx.token = s(v), Field::InfluxToken);
        }
        // Printable characters, also non-ASCII, are fine.
        let mut st = filled();
        st.networks[0].ssid = s("Caf\u{e9} ~");
        assert_eq!(st.validate(), Ok(()));
    }

    #[test]
    fn decode_drops_text_with_control_characters() {
        let mut p = std::vec::Vec::new();
        let mut put = |t: u8, v: &[u8]| {
            p.push(t);
            p.push(u8::try_from(v.len()).unwrap());
            p.extend_from_slice(v);
        };
        put(tag::OWM_KEY, b"key\r\nHost: x");
        put(tag::INFLUX_TOKEN, b"t\x7f");
        put(tag::INFLUX_ORG, b"org");
        put(tag::NETWORK, &[2, b'a', b'b', b'p', b'\n', b'w']); // bad password
        put(tag::NETWORK, &[3, b'a', b'\0', b'b']); // bad SSID
        put(tag::NETWORK, &[2, b'o', b'k', b'p', b'w', b'1', b'2', b'3', b'4', b'5', b'6']);
        let st = Settings::decode(&p);
        assert_eq!(st.owm_key.as_str(), "");
        assert_eq!(st.influx.token.as_str(), "");
        assert_eq!(st.influx.org.as_str(), "org");
        assert_eq!(st.networks.as_slice(), &[net("ok", "pw123456")]);
        assert_eq!(st.validate(), Ok(()));
    }

    fn s_empty() -> String<64> {
        String::new()
    }

    #[test]
    fn validate_influx_only_when_a_token_is_set() {
        let mut st = Settings::default();
        st.influx.url = s("garbage"); // ignored: history is off
        assert_eq!(st.validate(), Ok(()));
        st.influx.token = s("t");
        assert_eq!(st.validate(), Err(err(Field::InfluxUrl, Problem::Invalid)));
        st.influx.url = s("https://host:8086");
        assert_eq!(st.validate(), Err(err(Field::InfluxUrl, Problem::Invalid)));
        st.influx.url = s("");
        assert_eq!(st.validate(), Err(err(Field::InfluxUrl, Problem::Required)));
        st.influx.url = s("http://host:8086");
        assert_eq!(st.validate(), Err(err(Field::InfluxOrg, Problem::Required)));
        st.influx.org = s("o");
        assert_eq!(st.validate(), Err(err(Field::InfluxBucket, Problem::Required)));
        st.influx.bucket = s("b");
        assert_eq!(st.validate(), Ok(()));
        assert_eq!(filled().validate(), Ok(()));
    }

    #[test]
    fn slot_round_trips_and_pads_with_ff() {
        let st = filled();
        let mut slot = [0u8; SLOT_SIZE];
        write_slot(&st, 41, &mut slot).unwrap();
        assert_eq!(&slot[..4], b"CYDS");
        assert_eq!(read_slot(&slot), Some((41, st)));
        assert!(slot[HEADER + 400..].iter().all(|b| *b == 0xFF));
        assert_eq!(read_slot(&slot[..HEADER + 400]).map(|r| r.0), Some(41));
    }

    #[test]
    fn damaged_slots_are_rejected() {
        let mut slot = [0u8; SLOT_SIZE];
        write_slot(&filled(), 1, &mut slot).unwrap();

        assert_eq!(read_slot(&[0xFF; SLOT_SIZE]), None); // erased flash
        assert_eq!(read_slot(&[]), None);
        assert_eq!(read_slot(&slot[..10]), None);
        assert_eq!(read_slot(&slot[..HEADER + 5]), None); // payload cut off

        for index in [0, 4, 11, 12, HEADER, HEADER + 100] {
            let mut bad = slot;
            bad[index] ^= 0x01;
            assert_eq!(read_slot(&bad), None, "byte {index}");
        }
        let mut huge = slot;
        huge[10..12].copy_from_slice(&u16::MAX.to_le_bytes());
        assert_eq!(read_slot(&huge), None);
    }

    #[test]
    fn newest_prefers_the_higher_sequence_even_across_wrap() {
        let a = Settings { brightness: 10, ..Settings::default() };
        let b = Settings { brightness: 20, ..Settings::default() };
        let pick =
            |sa: u32, sb: u32| newest(Some((sa, a.clone())), Some((sb, b.clone()))).unwrap().1.brightness;
        assert_eq!(pick(1, 2), 20);
        assert_eq!(pick(2, 1), 10);
        assert_eq!(pick(u32::MAX, 0), 20);
        assert_eq!(pick(0, u32::MAX), 10);
        assert_eq!(pick(5, 5), 10);
        assert_eq!(newest(None, Some((3, b.clone()))).map(|r| r.0), Some(3));
        assert_eq!(newest(Some((3, a)), None).map(|r| r.0), Some(3));
        assert_eq!(newest(None, None), None);
    }

    #[test]
    fn influx_endpoint_accepts_plain_http() {
        assert_eq!(influx_endpoint("http://192.168.1.5:8086"), Some(("192.168.1.5", 8086)));
        assert_eq!(influx_endpoint("http://influx.local/"), Some(("influx.local", 80)));
        assert_eq!(influx_endpoint("HTTP://Host:1/"), Some(("Host", 1)));
        assert_eq!(influx_endpoint("http://a-b.c:65535"), Some(("a-b.c", 65535)));
    }

    #[test]
    fn influx_endpoint_rejects_everything_else() {
        for bad in [
            "https://host",
            "host:8086",
            "http://",
            "http:///",
            "http://:8086",
            "http://host:",
            "http://host:0",
            "http://host:65536",
            "http://host:80a",
            "http://host/path",
            "http://host//",
            "http://us er",
            "http://[::1]:8086",
            "http://host:80/x",
            "http://.host",
            "http://host-",
            "http://u:p@host",
            "ftp://host",
            "",
            "http:/",
        ] {
            assert_eq!(influx_endpoint(bad), None, "{bad}");
        }
    }
}
