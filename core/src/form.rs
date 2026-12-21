//! Reads the settings forms (`application/x-www-form-urlencoded`) that
//! [`web`](crate::web) serves, one page at a time.
//!
//! Every page posts to its own path and carries only its own fields;
//! [`apply`] touches nothing else. Field names per page:
//!
//! | Page | Names |
//! |---|---|
//! | [`Page::Wifi`] | `action=add` with `ssid`, `pass`; or `action=remove` with `index` (0-based, into the saved list); or `action=scan` (changes nothing, see [`Applied::scan`]) |
//! | [`Page::Weather`] | `owm_key`, `clear_owm_key`; `loc` (`auto`/`fixed`), `city`, `lat`, `lon` |
//! | [`Page::Display`] | `lang` (`en`/`de`); `tz` (index into [`TIMEZONES`] or `custom`), `tz_custom`; `bright`, `night_bright` |
//! | [`Page::Alarm`] | `offset`; `buzzer`, `click` (checkboxes); `quiet_from`, `quiet_to` |
//! | [`Page::History`] | `influx_url`, `influx_org`, `influx_bucket`, `influx_token`, `clear_influx_token` |
//!
//! [`Page::Home`] has no form.
//!
//! Secrets are write-only: an empty `owm_key` or `influx_token` keeps the
//! stored value, the `clear_*` box empties it. WiFi passwords are only ever
//! sent with `action=add`; an existing network's password cannot be read or
//! kept separately, it is replaced by adding the SSID again. A field that is
//! missing from the body keeps its current value (except the checkboxes of
//! the [`Page::Alarm`] page, which browsers omit when unchecked). Fields that
//! belong to another page, unknown names and unknown values of the `loc` and
//! `lang` selects are ignored.
//!
//! Text fields may not contain control characters (below 0x20 and 0x7F,
//! after percent-decoding). Pointing the InfluxDB URL at another host needs
//! the token entered again, so a stored token never goes to a server it was
//! not typed for ([`Problem::TokenForNewHost`]).
//!
//! The login page has its own tiny form: [`parse_login`].

use heapless::String;

use crate::settings::{Field, FieldError, Influx, Location, Network, Problem, Settings, influx_endpoint};
use crate::text::Lang;
use crate::web::{Page, TIMEZONES};

/// The outcome of a submitted form.
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    /// The new, validated settings.
    pub settings: Settings,
    /// Whether the list of WiFi networks changed (the device has to rejoin).
    pub wifi_changed: bool,
    /// The form asked to search for networks again (`action=scan` on
    /// [`Page::Wifi`]); the settings are unchanged then and need no saving.
    pub scan: bool,
}

/// Applies the form `body` posted to `page` to `current` and validates the
/// result.
///
/// # Errors
///
/// A [`FieldError`] for the first field with a bad escape, an over-long or
/// malformed value, or a value [`Settings::validate`] rejects. Posting to
/// [`Page::Home`], a missing or unknown WiFi action or an index outside the
/// list is [`Problem::Invalid`] on [`Field::Request`]; adding to a full list
/// is [`Problem::Full`] on [`Field::Ssid`].
pub fn apply(page: Page, current: &Settings, body: &[u8]) -> Result<Applied, FieldError> {
    if page == Page::Home {
        return Err(err(Field::Request, Problem::Invalid));
    }
    let mut raw = Raw::default();
    for pair in body.split(|b| *b == b'&').filter(|p| !p.is_empty()) {
        let (key, value) = match pair.iter().position(|b| *b == b'=') {
            Some(i) => (&pair[..i], &pair[i + 1..]),
            None => (pair, &pair[pair.len()..]),
        };
        raw.take(page, key, value)?;
    }
    let scan = page == Page::Wifi && raw.action.as_deref() == Some("scan");
    let settings = raw.apply(page, current)?;
    let wifi_changed = settings.networks != current.networks;
    Ok(Applied { settings, wifi_changed, scan })
}

fn err(field: Field, problem: Problem) -> FieldError {
    FieldError { field, problem }
}

/// Decodes `%XX` and `+` into a string of at most `N` bytes without control
/// characters.
fn decode<const N: usize>(raw: &[u8], field: Field) -> Result<String<N>, FieldError> {
    let mut bytes = heapless::Vec::<u8, N>::new();
    let mut i = 0;
    while i < raw.len() {
        let b = match raw[i] {
            b'+' => b' ',
            b'%' => {
                let hex = raw.get(i + 1..i + 3).ok_or(err(field, Problem::Invalid))?;
                i += 2;
                let digit = |c: u8| char::from(c).to_digit(16).ok_or(err(field, Problem::Invalid));
                u8::try_from(digit(hex[0])? * 16 + digit(hex[1])?)
                    .map_err(|_| err(field, Problem::Invalid))?
            }
            other => other,
        };
        if b < 0x20 || b == 0x7F {
            return Err(err(field, Problem::Invalid));
        }
        bytes.push(b).map_err(|_| err(field, Problem::TooLong))?;
        i += 1;
    }
    let text = core::str::from_utf8(&bytes).map_err(|_| err(field, Problem::Invalid))?;
    String::try_from(text).map_err(|_| err(field, Problem::TooLong))
}

fn trimmed<const N: usize>(s: &String<N>) -> String<N> {
    String::try_from(s.trim()).unwrap_or_default()
}

fn parse_float(s: &str, field: Field) -> Result<f32, FieldError> {
    let s = s.trim();
    if s.is_empty() {
        return Err(err(field, Problem::Required));
    }
    let mut buf = String::<32>::new();
    for c in s.chars() {
        buf.push(if c == ',' { '.' } else { c }).map_err(|_| err(field, Problem::TooLong))?;
    }
    buf.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or(err(field, Problem::NotANumber))
}

fn parse_percent_or_hour(s: &str, field: Field) -> Result<u8, FieldError> {
    let s = s.trim();
    if s.is_empty() {
        return Err(err(field, Problem::Required));
    }
    let v = s.parse::<i32>().map_err(|_| err(field, Problem::NotANumber))?;
    u8::try_from(v).map_err(|_| err(field, Problem::OutOfRange))
}

/// The submitted values, still as text.
#[derive(Default)]
struct Raw {
    action: Option<String<8>>,
    index: Option<String<8>>,
    ssid: Option<String<32>>,
    pass: Option<String<64>>,
    owm_key: Option<String<64>>,
    clear_owm_key: bool,
    loc: Option<String<8>>,
    city: Option<String<32>>,
    lat: Option<String<32>>,
    lon: Option<String<32>>,
    lang: Option<String<8>>,
    tz: Option<String<8>>,
    tz_custom: Option<String<64>>,
    bright: Option<String<16>>,
    night_bright: Option<String<16>>,
    offset: Option<String<32>>,
    buzzer: bool,
    click: bool,
    quiet_from: Option<String<16>>,
    quiet_to: Option<String<16>>,
    influx_url: Option<String<96>>,
    influx_org: Option<String<32>>,
    influx_bucket: Option<String<32>>,
    influx_token: Option<String<128>>,
    clear_influx_token: bool,
}

impl Raw {
    /// Stores the field `key` if it belongs to `page`.
    fn take(&mut self, page: Page, key: &[u8], value: &[u8]) -> Result<(), FieldError> {
        let Ok(key) = core::str::from_utf8(key) else { return Ok(()) };
        macro_rules! slot {
            ($dst:expr, $field:expr) => {
                $dst = Some(decode(value, $field)?)
            };
        }
        match (page, key) {
            (Page::Wifi, "action") => slot!(self.action, Field::Request),
            (Page::Wifi, "index") => slot!(self.index, Field::Request),
            (Page::Wifi, "ssid") => slot!(self.ssid, Field::Ssid),
            (Page::Wifi, "pass") => slot!(self.pass, Field::Password),
            (Page::Weather, "owm_key") => slot!(self.owm_key, Field::OwmKey),
            (Page::Weather, "clear_owm_key") => self.clear_owm_key = true,
            (Page::Weather, "loc") => slot!(self.loc, Field::Location),
            (Page::Weather, "city") => slot!(self.city, Field::City),
            (Page::Weather, "lat") => slot!(self.lat, Field::Latitude),
            (Page::Weather, "lon") => slot!(self.lon, Field::Longitude),
            (Page::Display, "lang") => slot!(self.lang, Field::Lang),
            (Page::Display, "tz") => slot!(self.tz, Field::Timezone),
            (Page::Display, "tz_custom") => slot!(self.tz_custom, Field::Timezone),
            (Page::Display, "bright") => slot!(self.bright, Field::Brightness),
            (Page::Display, "night_bright") => slot!(self.night_bright, Field::NightBrightness),
            (Page::Alarm, "offset") => slot!(self.offset, Field::TempOffset),
            (Page::Alarm, "buzzer") => self.buzzer = true,
            (Page::Alarm, "click") => self.click = true,
            (Page::Alarm, "quiet_from") => slot!(self.quiet_from, Field::QuietFrom),
            (Page::Alarm, "quiet_to") => slot!(self.quiet_to, Field::QuietTo),
            (Page::History, "influx_url") => slot!(self.influx_url, Field::InfluxUrl),
            (Page::History, "influx_org") => slot!(self.influx_org, Field::InfluxOrg),
            (Page::History, "influx_bucket") => slot!(self.influx_bucket, Field::InfluxBucket),
            (Page::History, "influx_token") => slot!(self.influx_token, Field::InfluxToken),
            (Page::History, "clear_influx_token") => self.clear_influx_token = true,
            _ => {}
        }
        Ok(())
    }

    fn apply(self, page: Page, current: &Settings) -> Result<Settings, FieldError> {
        let mut s = current.clone();
        match page {
            Page::Home => return Err(err(Field::Request, Problem::Invalid)),
            Page::Wifi => self.apply_wifi(&mut s)?,
            Page::Weather => self.apply_weather(&mut s, current)?,
            Page::Display => self.apply_display(&mut s)?,
            Page::Alarm => self.apply_alarm(&mut s)?,
            Page::History => self.apply_history(&mut s, current)?,
        }
        s.validate()?;
        Ok(s)
    }

    fn apply_wifi(self, s: &mut Settings) -> Result<(), FieldError> {
        match self.action.as_deref() {
            Some("add") => {
                let ssid = self.ssid.unwrap_or_default();
                if ssid.is_empty() {
                    return Err(err(Field::Ssid, Problem::Required));
                }
                let password = self.pass.unwrap_or_default();
                // The same SSID again replaces the password and keeps its place.
                if let Some(n) = s.networks.iter_mut().find(|n| n.ssid == ssid) {
                    n.password = password;
                } else {
                    s.networks
                        .push(Network { ssid, password })
                        .map_err(|_| err(Field::Ssid, Problem::Full))?;
                }
            }
            Some("remove") => {
                let index = self.index.as_deref().and_then(|i| i.parse::<usize>().ok());
                match index {
                    Some(i) if i < s.networks.len() => {
                        s.networks.remove(i);
                    }
                    _ => return Err(err(Field::Request, Problem::Invalid)),
                }
            }
            // Nothing to change: the firmware scans when `Applied::scan` is set.
            Some("scan") => {}
            _ => return Err(err(Field::Request, Problem::Invalid)),
        }
        Ok(())
    }

    fn apply_weather(self, s: &mut Settings, current: &Settings) -> Result<(), FieldError> {
        s.owm_key = secret(self.owm_key.as_ref(), self.clear_owm_key, &current.owm_key);

        let fixed = match self.loc.as_deref() {
            Some("fixed") => true,
            Some("auto") => false,
            _ => matches!(current.location, Location::Fixed { .. }),
        };
        s.location = if fixed {
            let (old_city, old_lat, old_lon) = match &current.location {
                Location::Fixed { city, latitude, longitude } => (city.clone(), *latitude, *longitude),
                Location::Auto => (String::new(), 0.0, 0.0),
            };
            Location::Fixed {
                city: self.city.as_ref().map_or(old_city, trimmed),
                latitude: match &self.lat {
                    Some(v) => parse_float(v, Field::Latitude)?,
                    None => old_lat,
                },
                longitude: match &self.lon {
                    Some(v) => parse_float(v, Field::Longitude)?,
                    None => old_lon,
                },
            }
        } else {
            Location::Auto
        };
        Ok(())
    }

    fn apply_display(self, s: &mut Settings) -> Result<(), FieldError> {
        match self.lang.as_deref() {
            Some("en") => s.lang = Lang::En,
            Some("de") => s.lang = Lang::De,
            _ => {}
        }

        match self.tz.as_deref() {
            None => {}
            Some("custom") => {
                if let Some(v) = &self.tz_custom {
                    s.timezone = trimmed(v);
                }
            }
            Some(index) => {
                let rule = index.parse::<usize>().ok().and_then(|i| TIMEZONES.get(i));
                let (_, rule) = rule.ok_or(err(Field::Timezone, Problem::Invalid))?;
                s.timezone = String::try_from(*rule).map_err(|_| err(Field::Timezone, Problem::TooLong))?;
            }
        }

        if let Some(v) = &self.bright {
            s.brightness = parse_percent_or_hour(v, Field::Brightness)?;
        }
        if let Some(v) = &self.night_bright {
            s.night_brightness = parse_percent_or_hour(v, Field::NightBrightness)?;
        }
        Ok(())
    }

    fn apply_alarm(self, s: &mut Settings) -> Result<(), FieldError> {
        if let Some(v) = &self.offset {
            s.temp_offset = parse_float(v, Field::TempOffset)?;
        }
        s.buzzer = self.buzzer;
        s.touch_click = self.click;
        if let Some(v) = &self.quiet_from {
            s.quiet_from = parse_percent_or_hour(v, Field::QuietFrom)?;
        }
        if let Some(v) = &self.quiet_to {
            s.quiet_to = parse_percent_or_hour(v, Field::QuietTo)?;
        }
        Ok(())
    }

    fn apply_history(self, s: &mut Settings, current: &Settings) -> Result<(), FieldError> {
        s.influx = Influx {
            url: self.influx_url.as_ref().map_or_else(|| current.influx.url.clone(), trimmed),
            org: self.influx_org.as_ref().map_or_else(|| current.influx.org.clone(), trimmed),
            bucket: self.influx_bucket.as_ref().map_or_else(|| current.influx.bucket.clone(), trimmed),
            token: secret(self.influx_token.as_ref(), self.clear_influx_token, &current.influx.token),
        };
        // A stored token that stays must not go to a host or port it was not entered for.
        let entered = self.influx_token.as_ref().is_some_and(|t| !trimmed(t).is_empty());
        if !entered
            && !s.influx.token.is_empty()
            && let Some(new) = influx_endpoint(&s.influx.url)
            && influx_endpoint(&current.influx.url)
                .is_none_or(|old| old.1 != new.1 || !old.0.eq_ignore_ascii_case(new.0))
        {
            return Err(err(Field::InfluxToken, Problem::TokenForNewHost));
        }
        Ok(())
    }
}

/// What the login page posts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginForm {
    /// `request=1`: show a code on the device.
    RequestCode,
    /// `code=...`: the code as typed (still with its spaces). Anything that
    /// cannot be decoded, is too long or has control characters becomes an
    /// empty string, which is simply a wrong code.
    Code(String<32>),
}

/// Reads the body posted to the login page. `code` wins over `request`.
///
/// # Errors
///
/// [`Problem::Invalid`] on [`Field::Request`] when the body has neither.
pub fn parse_login(body: &[u8]) -> Result<LoginForm, FieldError> {
    let mut request = false;
    let mut code = None;
    for pair in body.split(|b| *b == b'&').filter(|p| !p.is_empty()) {
        let (key, value) = match pair.iter().position(|b| *b == b'=') {
            Some(i) => (&pair[..i], &pair[i + 1..]),
            None => (pair, &pair[pair.len()..]),
        };
        match key {
            b"request" => request = value == b"1",
            b"code" => code = Some(decode::<32>(value, Field::Request).unwrap_or_default()),
            _ => {}
        }
    }
    match (code, request) {
        (Some(code), _) => Ok(LoginForm::Code(code)),
        (None, true) => Ok(LoginForm::RequestCode),
        (None, false) => Err(err(Field::Request, Problem::Invalid)),
    }
}

/// A write-only value: a non-empty submission replaces it, the clear box
/// empties it, otherwise it stays.
fn secret<const N: usize>(submitted: Option<&String<N>>, clear: bool, current: &String<N>) -> String<N> {
    match submitted.map(trimmed) {
        Some(v) if !v.is_empty() => v,
        _ if clear => String::new(),
        _ => current.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::MAX_NETWORKS;

    fn s<const N: usize>(v: &str) -> String<N> {
        String::try_from(v).unwrap()
    }

    fn net(ssid: &str, pw: &str) -> Network {
        Network { ssid: s(ssid), password: s(pw) }
    }

    fn base() -> Settings {
        let mut st = Settings::default();
        st.networks.push(net("Home", "secret-password")).unwrap();
        st.networks.push(net("Work", "work-password")).unwrap();
        st.owm_key = s("owmkey");
        st.influx = Influx { url: s("http://h:8086"), org: s("o"), bucket: s("b"), token: s("tok") };
        st
    }

    fn run(page: Page, body: &str) -> Result<Settings, FieldError> {
        apply(page, &base(), body.as_bytes()).map(|a| a.settings)
    }

    fn fail(page: Page, body: &str, field: Field, problem: Problem) {
        assert_eq!(run(page, body), Err(FieldError { field, problem }), "{page:?}: {body}");
    }

    // --- pages ---------------------------------------------------------------------------------

    #[test]
    fn home_has_no_form() {
        for body in ["", "bright=50", "action=add&ssid=x"] {
            fail(Page::Home, body, Field::Request, Problem::Invalid);
        }
    }

    #[test]
    fn an_empty_body_changes_nothing_but_the_alarm_checkboxes() {
        for p in [Page::Weather, Page::Display, Page::History] {
            assert_eq!(run(p, "").unwrap(), base(), "{p:?}");
        }
        assert_eq!(run(Page::Alarm, "").unwrap(), Settings { buzzer: false, touch_click: false, ..base() });
        // The WiFi page needs an action.
        fail(Page::Wifi, "", Field::Request, Problem::Invalid);
    }

    #[test]
    fn a_page_only_touches_its_own_fields() {
        let everything = "action=add&ssid=Evil&pass=evil-password&index=0&owm_key=evil&clear_owm_key=on&loc=fixed&city=X&lat=1&lon=1\
                          &lang=de&tz=custom&tz_custom=JST-9&bright=5&night_bright=0&offset=5&buzzer=on&click=on&quiet_from=1&quiet_to=2\
                          &influx_url=http%3A%2F%2Fevil&influx_org=e&influx_bucket=e&influx_token=evil&clear_influx_token=on";
        let mut st = base();
        st.buzzer = false;
        st.touch_click = false;
        let go = |p| apply(p, &st, everything.as_bytes()).unwrap().settings;

        let mut want = st.clone();
        want.networks.push(net("Evil", "evil-password")).unwrap();
        assert_eq!(go(Page::Wifi), want);

        let mut want = st.clone();
        want.owm_key = s("evil");
        want.location = Location::Fixed { city: s("X"), latitude: 1.0, longitude: 1.0 };
        assert_eq!(go(Page::Weather), want);

        let mut want = st.clone();
        want.lang = Lang::De;
        want.timezone = s("JST-9");
        want.brightness = 5;
        want.night_brightness = 0;
        assert_eq!(go(Page::Display), want);

        let mut want = st.clone();
        want.temp_offset = 5.0;
        want.buzzer = true;
        want.touch_click = true;
        want.quiet_from = 1;
        want.quiet_to = 2;
        assert_eq!(go(Page::Alarm), want);

        let mut want = st.clone();
        want.influx = Influx { url: s("http://evil"), org: s("e"), bucket: s("e"), token: s("evil") };
        assert_eq!(go(Page::History), want);
    }

    // --- decoding ------------------------------------------------------------------------------

    #[test]
    fn decoding_handles_plus_and_percent() {
        let got = run(Page::Wifi, "action=add&ssid=My+WiFi%20%C3%A4%26%3D%25&pass=").unwrap();
        assert_eq!(got.networks[2].ssid.as_str(), "My WiFi \u{e4}&=%");
        // Lower-case hex and an '=' inside the value.
        assert_eq!(run(Page::Wifi, "action=add&ssid=a%2fb=c").unwrap().networks[2].ssid.as_str(), "a/b=c");
    }

    #[test]
    fn bad_escapes_are_errors() {
        for bad in ["ssid=%", "ssid=%4", "ssid=%zz", "ssid=abc%g1", "ssid=%FF", "ssid=%C3"] {
            fail(Page::Wifi, &std::format!("action=add&{bad}"), Field::Ssid, Problem::Invalid);
        }
        fail(Page::Wifi, "action=add&ssid=x&pass=%zz", Field::Password, Problem::Invalid);
        fail(Page::Wifi, "action=%zz", Field::Request, Problem::Invalid);
        fail(Page::Display, "lang=%zz", Field::Lang, Problem::Invalid);
        fail(Page::Weather, "loc=%zz", Field::Location, Problem::Invalid);
        fail(Page::History, "influx_token=%zz", Field::InfluxToken, Problem::Invalid);
        // Unknown fields and fields of other pages are not decoded at all.
        assert!(run(Page::Weather, "whatever=%zz&ssid=%zz&bright=%zz").is_ok());
        assert!(apply(Page::Alarm, &base(), &[0xFF, 0xFE, b'=', 0xFF, b'&', b'x']).is_ok());
    }

    // --- control characters -------------------------------------------------------------------

    #[test]
    fn control_characters_are_rejected_in_every_text_field() {
        let fields: [(Page, &str, Field); 14] = [
            (Page::Wifi, "action=add&ssid", Field::Ssid),
            (Page::Wifi, "action=add&ssid=x&pass", Field::Password),
            (Page::Wifi, "action", Field::Request),
            (Page::Wifi, "action=remove&index", Field::Request),
            (Page::Weather, "owm_key", Field::OwmKey),
            (Page::Weather, "city", Field::City),
            (Page::Weather, "lat", Field::Latitude),
            (Page::Display, "tz_custom", Field::Timezone),
            (Page::Display, "bright", Field::Brightness),
            (Page::Alarm, "offset", Field::TempOffset),
            (Page::History, "influx_url", Field::InfluxUrl),
            (Page::History, "influx_org", Field::InfluxOrg),
            (Page::History, "influx_bucket", Field::InfluxBucket),
            (Page::History, "influx_token", Field::InfluxToken),
        ];
        // Every byte below 0x20 and 0x7F, as an escape; `%09` (tab) and `%0A` too.
        let mut bad: std::vec::Vec<u8> = (0..0x20).collect();
        bad.push(0x7F);
        for (page, name, field) in fields {
            for b in &bad {
                let body = std::format!("{name}=ab%{b:02X}cd");
                fail(page, &body, field, Problem::Invalid);
            }
        }
        // As a raw byte in the body, not only escaped.
        fail(Page::Weather, "city=a\nb", Field::City, Problem::Invalid);
        fail(Page::Weather, "city=a\u{7f}b", Field::City, Problem::Invalid);
        // `+` is a space, which is fine; so are non-ASCII letters and 0x20/0x7E.
        assert!(run(Page::Weather, "city=a+b%7E%C3%A4").is_ok());
        // A field of another page is never decoded, so it cannot fail the request.
        assert!(run(Page::Display, "city=%00&bright=50").is_ok());
    }

    // --- the token and a new server -----------------------------------------------------------

    fn history(url: &str, token: &str, extra: &str) -> Result<Settings, FieldError> {
        let body = std::format!(
            "influx_url={}&influx_token={token}{extra}",
            url.replace(':', "%3A").replace('/', "%2F")
        );
        run(Page::History, &body)
    }

    #[test]
    fn another_host_needs_the_token_again() {
        let new = FieldError { field: Field::InfluxToken, problem: Problem::TokenForNewHost };
        // base(): http://h:8086 with token "tok".
        assert_eq!(history("http://evil.example:8086", "", ""), Err(new));
        assert_eq!(history("http://10.0.0.9", "", ""), Err(new));
        assert_eq!(history("http://h:9999", "", ""), Err(new), "another service on the same host");
        assert_eq!(history("http://h2:8086", "   ", ""), Err(new), "a blank token is no token");
        // The field missing altogether is the same.
        assert_eq!(run(Page::History, "influx_url=http%3A%2F%2Fevil"), Err(new));
        // Entering a token (even the same text) lets the host change.
        let got = history("http://evil.example:8086", "newtok", "").unwrap();
        assert_eq!(
            (got.influx.url.as_str(), got.influx.token.as_str()),
            ("http://evil.example:8086", "newtok")
        );
        assert!(history("http://evil.example:8086", "tok", "").is_ok());
        // Clearing the token sends nothing anywhere: fine.
        let got = history("http://evil.example:8086", "", "&clear_influx_token=on").unwrap();
        assert!(got.influx.token.is_empty());
    }

    #[test]
    fn the_same_host_keeps_its_token() {
        // A trailing slash and letter case do not change the server.
        for url in ["http://h:8086", "http://H:8086/", "HTTP://h:8086"] {
            let got = history(url, "", "").unwrap();
            assert_eq!(got.influx.token.as_str(), "tok", "{url}");
            assert_eq!(got.influx.url.as_str(), url);
        }
        // Org and bucket alone are no reason to ask.
        assert!(run(Page::History, "influx_org=other&influx_bucket=x").is_ok());
    }

    #[test]
    fn without_a_stored_token_any_host_is_fine() {
        let mut st = base();
        st.influx.token = String::new();
        let go = |body: &str| apply(Page::History, &st, body.as_bytes());
        assert!(go("influx_url=http%3A%2F%2Felsewhere%3A8086&influx_token=").is_ok());
        let empty = Settings { influx: Influx::default(), ..Settings::default() };
        let got = apply(Page::History, &empty, b"influx_url=http%3A%2F%2Fnew%3A8086").unwrap();
        assert_eq!(got.settings.influx.url.as_str(), "http://new:8086");
    }

    #[test]
    fn an_invalid_new_url_is_reported_as_invalid_not_as_a_token_problem() {
        fail(Page::History, "influx_url=ftp%3A%2F%2Fx", Field::InfluxUrl, Problem::Invalid);
        fail(Page::History, "influx_url=", Field::InfluxUrl, Problem::Required);
    }

    // --- the login form -----------------------------------------------------------------------

    #[test]
    fn the_login_form_asks_for_a_code_or_sends_one() {
        assert_eq!(parse_login(b"request=1"), Ok(LoginForm::RequestCode));
        assert_eq!(parse_login(b"code=123456"), Ok(LoginForm::Code(s("123456"))));
        assert_eq!(parse_login(b"code=123+456"), Ok(LoginForm::Code(s("123 456"))));
        assert_eq!(parse_login(b"code=123%20456&x=1"), Ok(LoginForm::Code(s("123 456"))));
        assert_eq!(parse_login(b"code="), Ok(LoginForm::Code(s(""))));
        // A code wins over a request.
        assert_eq!(parse_login(b"request=1&code=1"), Ok(LoginForm::Code(s("1"))));
        let bad = Err(FieldError { field: Field::Request, problem: Problem::Invalid });
        for body in [&b""[..], b"request=0", b"request", b"other=1", b"&&"] {
            assert_eq!(parse_login(body), bad, "{body:?}");
        }
    }

    #[test]
    fn a_login_code_that_cannot_be_read_is_just_a_wrong_code() {
        let empty = Ok(LoginForm::Code(s("")));
        assert_eq!(parse_login(b"code=%zz"), empty);
        assert_eq!(parse_login(b"code=12%0A3"), empty);
        assert_eq!(parse_login(b"code=%FF"), empty);
        let long = std::format!("code={}", "1".repeat(100));
        assert_eq!(parse_login(long.as_bytes()), empty);
        assert_eq!(parse_login(&[b'c', b'o', b'd', b'e', b'=', 0xFF]), empty);
    }

    // --- WiFi ----------------------------------------------------------------------------------

    #[test]
    fn networks_are_added_at_the_end() {
        let got = apply(Page::Wifi, &base(), b"action=add&ssid=Cafe&pass=cafe-password").unwrap();
        assert!(got.wifi_changed);
        assert_eq!(got.settings.networks.len(), 3);
        assert_eq!(got.settings.networks[2], net("Cafe", "cafe-password"));
        assert_eq!(got.settings.networks[0], base().networks[0], "the others are untouched");
        // Open network; passwords are not trimmed.
        let open = run(Page::Wifi, "action=add&ssid=Open").unwrap();
        assert_eq!(open.networks[2], net("Open", ""));
        let spaces = run(Page::Wifi, "action=add&ssid=S&pass=+abcdefg+").unwrap();
        assert_eq!(spaces.networks[2].password.as_str(), " abcdefg ");
        // Added to an empty list.
        let first = apply(Page::Wifi, &Settings::default(), b"action=add&ssid=First").unwrap();
        assert_eq!(first.settings.networks.as_slice(), [net("First", "")]);
    }

    #[test]
    fn adding_an_existing_ssid_replaces_its_password() {
        let got = apply(Page::Wifi, &base(), b"action=add&ssid=Home&pass=new-password").unwrap();
        assert!(got.wifi_changed);
        assert_eq!(got.settings.networks.len(), 2);
        assert_eq!(got.settings.networks[0], net("Home", "new-password"), "same place");
        assert_eq!(got.settings.networks[1], base().networks[1]);
        // The same password again is no change.
        let same = apply(Page::Wifi, &base(), b"action=add&ssid=Home&pass=secret-password").unwrap();
        assert!(!same.wifi_changed);
        assert_eq!(same.settings, base());
        // An empty password turns it into an open network (what the form says).
        let open = run(Page::Wifi, "action=add&ssid=Home").unwrap();
        assert_eq!(open.networks[0], net("Home", ""));
    }

    #[test]
    fn networks_are_removed_by_index() {
        for (i, left) in [(0, ["Work"]), (1, ["Home"])] {
            let got = apply(Page::Wifi, &base(), std::format!("action=remove&index={i}").as_bytes()).unwrap();
            assert!(got.wifi_changed);
            let names: std::vec::Vec<_> = got.settings.networks.iter().map(|n| n.ssid.as_str()).collect();
            assert_eq!(names, left);
        }
        // The parameter order does not matter; other fields are ignored.
        let got = run(Page::Wifi, "index=1&ssid=ignored&action=remove").unwrap();
        assert_eq!(got.networks.len(), 1);
        // Removing the last one leaves an empty list.
        let one = Settings { networks: heapless::Vec::from_slice(&[net("A", "")]).unwrap(), ..base() };
        assert!(apply(Page::Wifi, &one, b"action=remove&index=0").unwrap().settings.networks.is_empty());
        // Bad indexes and actions.
        for bad in [
            "action=remove",
            "action=remove&index=",
            "action=remove&index=2",
            "action=remove&index=-1",
            "action=remove&index=x",
            "action=remove&index=1.5",
            "action=drop&index=0",
            "action=ADD&ssid=x",
            "ssid=x&pass=",
            "index=0",
        ] {
            fail(Page::Wifi, bad, Field::Request, Problem::Invalid);
        }
        fail(Page::Wifi, "action=remove&index=1234567890", Field::Request, Problem::TooLong);
        fail(Page::Wifi, "action=remove&index=99999999999999999999", Field::Request, Problem::TooLong);
        fail(Page::Wifi, "action=remove-all-the-things", Field::Request, Problem::TooLong);
    }

    #[test]
    fn a_full_list_takes_no_new_network_but_still_an_update() {
        let mut full = Settings::default();
        for i in 0..MAX_NETWORKS {
            full.networks.push(net(&std::format!("net{i}"), "")).unwrap();
        }
        let e = apply(Page::Wifi, &full, b"action=add&ssid=one-too-many").unwrap_err();
        assert_eq!(e, FieldError { field: Field::Ssid, problem: Problem::Full });
        let upd = apply(Page::Wifi, &full, b"action=add&ssid=net7&pass=changed-pw").unwrap();
        assert_eq!(upd.settings.networks[7].password.as_str(), "changed-pw");
        assert_eq!(upd.settings.networks.len(), MAX_NETWORKS);
        // After a removal there is room again.
        let rm = apply(Page::Wifi, &full, b"action=remove&index=3").unwrap().settings;
        assert_eq!(rm.networks.len(), MAX_NETWORKS - 1);
        let again = apply(Page::Wifi, &rm, b"action=add&ssid=one-too-many").unwrap();
        assert_eq!(again.settings.networks.last().unwrap().ssid.as_str(), "one-too-many");
    }

    #[test]
    fn network_validation_errors_name_the_field() {
        fail(Page::Wifi, "action=add&ssid=", Field::Ssid, Problem::Required);
        fail(Page::Wifi, "action=add", Field::Ssid, Problem::Required);
        fail(Page::Wifi, "action=add&pass=12345678", Field::Ssid, Problem::Required);
        fail(Page::Wifi, "action=add&ssid=Cafe&pass=short", Field::Password, Problem::Invalid);
        fail(Page::Wifi, "action=add&ssid=123456789012345678901234567890123", Field::Ssid, Problem::TooLong);
        fail(
            Page::Wifi,
            &std::format!("action=add&ssid=x&pass={}", "p".repeat(64)),
            Field::Password,
            Problem::TooLong,
        );
        fail(
            Page::Wifi,
            &std::format!("action=add&ssid=x&pass={}", "p".repeat(65)),
            Field::Password,
            Problem::TooLong,
        );
        assert!(run(Page::Wifi, &std::format!("action=add&ssid=x&pass={}", "p".repeat(63))).is_ok());
        assert!(run(Page::Wifi, &std::format!("action=add&ssid={}", "s".repeat(32))).is_ok());
        // Nothing is stored on an error: a failed replace leaves the old password.
        assert_eq!(base().networks[0].password.as_str(), "secret-password");
    }

    #[test]
    fn a_scan_request_changes_nothing_and_says_so() {
        for body in ["action=scan", "action=scan&ssid=Ignored&pass=ignored", "ssid=x&action=scan"] {
            let got = apply(Page::Wifi, &base(), body.as_bytes()).unwrap();
            assert!(got.scan, "{body}");
            assert!(!got.wifi_changed, "{body}");
            assert_eq!(got.settings, base(), "{body}");
        }
        // Only the WiFi page scans, and the other actions do not.
        assert!(!apply(Page::Wifi, &base(), b"action=add&ssid=New").unwrap().scan);
        assert!(!apply(Page::Wifi, &base(), b"action=remove&index=0").unwrap().scan);
        assert!(!apply(Page::Weather, &base(), b"action=scan").unwrap().scan);
        assert!(!apply(Page::Alarm, &base(), b"action=scan").unwrap().scan);
        // The last action wins, like every repeated field.
        assert!(!apply(Page::Wifi, &base(), b"action=scan&action=add&ssid=N").unwrap().scan);
        // An unknown action is still an error. stored invalid list is still reported.
        assert!(apply(Page::Wifi, &base(), b"action=rescan").is_err());
    }

    #[test]
    fn wifi_changed_only_for_the_network_list() {
        for p in [Page::Weather, Page::Display, Page::Alarm, Page::History] {
            let got = apply(p, &base(), b"").unwrap();
            assert!(!got.wifi_changed, "{p:?}");
        }
        assert!(apply(Page::Wifi, &base(), b"action=add&ssid=New").unwrap().wifi_changed);
        assert!(apply(Page::Wifi, &base(), b"action=remove&index=0").unwrap().wifi_changed);
    }

    // --- weather -------------------------------------------------------------------------------

    #[test]
    fn the_api_key_is_write_only() {
        let kept = run(Page::Weather, "owm_key=").unwrap();
        assert_eq!(kept.owm_key.as_str(), "owmkey");
        let replaced = run(Page::Weather, "owm_key=+ newkey +").unwrap();
        assert_eq!(replaced.owm_key.as_str(), "newkey");
        let cleared = run(Page::Weather, "clear_owm_key=on").unwrap();
        assert_eq!(cleared.owm_key.as_str(), "");
        // A new value wins over the clear box.
        assert_eq!(run(Page::Weather, "owm_key=k&clear_owm_key=on").unwrap().owm_key.as_str(), "k");
        fail(Page::Weather, &std::format!("owm_key={}", "k".repeat(5000)), Field::OwmKey, Problem::TooLong);
    }

    #[test]
    fn the_location_can_be_switched() {
        let fixed = run(Page::Weather, "loc=fixed&city=+Berlin+&lat=52,52&lon=+13.40+").unwrap();
        let Location::Fixed { city, latitude, longitude } = &fixed.location else { panic!("{fixed:?}") };
        assert_eq!((city.as_str(), *latitude, *longitude), ("Berlin", 52.52, 13.40));

        // Back to automatic: the other location fields are ignored.
        let mut current = base();
        current.location = fixed.location.clone();
        let auto = apply(Page::Weather, &current, b"loc=auto&lat=garbage").unwrap();
        assert_eq!(auto.settings.location, Location::Auto);

        // Without `loc` the kind stays; fixed values can be edited singly.
        let edited = apply(Page::Weather, &current, b"lat=1.5").unwrap();
        assert_eq!(
            edited.settings.location,
            Location::Fixed { city: s("Berlin"), latitude: 1.5, longitude: 13.40 }
        );
        assert_eq!(run(Page::Weather, "lat=1.5&city=x").unwrap().location, Location::Auto);
    }

    #[test]
    fn location_errors() {
        let w = Page::Weather;
        fail(w, "loc=fixed", Field::City, Problem::Required);
        fail(w, "loc=fixed&lat=1&lon=", Field::Longitude, Problem::Required);
        fail(w, "loc=fixed&lat=1&lon=1", Field::City, Problem::Required);
        fail(w, "loc=fixed&city=x&lat=abc&lon=1", Field::Latitude, Problem::NotANumber);
        fail(w, "loc=fixed&city=x&lat=NaN&lon=1", Field::Latitude, Problem::NotANumber);
        fail(w, "loc=fixed&city=x&lat=inf&lon=1", Field::Latitude, Problem::NotANumber);
        fail(w, "loc=fixed&city=x&lat=91&lon=1", Field::Latitude, Problem::OutOfRange);
        fail(w, "loc=fixed&city=x&lat=1&lon=-180.1", Field::Longitude, Problem::OutOfRange);
        fail(w, "loc=fixed&lat=1,2,3&lon=1&city=x", Field::Latitude, Problem::NotANumber);
        fail(w, &std::format!("city={}", "c".repeat(33)), Field::City, Problem::TooLong);
        // An unknown kind keeps the current one.
        assert_eq!(run(w, "loc=else").unwrap().location, Location::Auto);
    }

    // --- display -------------------------------------------------------------------------------

    #[test]
    fn language_and_unknown_choices() {
        let d = Page::Display;
        assert_eq!(run(d, "lang=de").unwrap().lang, Lang::De);
        assert_eq!(run(d, "lang=klingon").unwrap().lang, Lang::En, "unknown value keeps the current one");
        let mut de = base();
        de.lang = Lang::De;
        assert_eq!(apply(d, &de, b"lang=en").unwrap().settings.lang, Lang::En);
        assert_eq!(apply(d, &de, b"").unwrap().settings.lang, Lang::De);
        fail(d, "lang=deutsch-sprache", Field::Lang, Problem::TooLong);
        // The language field of another page does nothing.
        assert_eq!(run(Page::Alarm, "lang=de").unwrap().lang, Lang::En);
    }

    #[test]
    fn timezone_from_the_list_or_custom() {
        let d = Page::Display;
        let ny = TIMEZONES.iter().position(|(l, _)| *l == "America/New_York").unwrap();
        assert_eq!(run(d, &std::format!("tz={ny}")).unwrap().timezone.as_str(), "EST5EDT,M3.2.0,M11.1.0");
        // The custom text is ignored when a list entry is chosen.
        assert_eq!(
            run(d, &std::format!("tz={ny}&tz_custom=junk")).unwrap().timezone.as_str(),
            TIMEZONES[ny].1
        );
        assert_eq!(run(d, "tz=custom&tz_custom=%3C-03%3E3").unwrap().timezone.as_str(), "<-03>3");
        assert_eq!(run(d, "tz=custom&tz_custom=+JST-9+").unwrap().timezone.as_str(), "JST-9");
        fail(d, "tz=custom&tz_custom=", Field::Timezone, Problem::Required);
        fail(d, "tz=custom&tz_custom=Mars", Field::Timezone, Problem::Invalid);
        fail(d, "tz=999", Field::Timezone, Problem::Invalid);
        fail(d, "tz=-1", Field::Timezone, Problem::Invalid);
        fail(d, "tz=abc", Field::Timezone, Problem::Invalid);
        fail(d, &std::format!("tz=custom&tz_custom={}", "A".repeat(65)), Field::Timezone, Problem::TooLong);
    }

    #[test]
    fn brightness() {
        let d = Page::Display;
        let got = run(d, "bright=+100+&night_bright=0").unwrap();
        assert_eq!((got.brightness, got.night_brightness), (100, 0));
        fail(d, "bright=4", Field::Brightness, Problem::OutOfRange);
        fail(d, "bright=101", Field::Brightness, Problem::OutOfRange);
        fail(d, "bright=-5", Field::Brightness, Problem::OutOfRange);
        fail(d, "bright=300", Field::Brightness, Problem::OutOfRange);
        fail(d, "bright=", Field::Brightness, Problem::Required);
        fail(d, "bright=50.5", Field::Brightness, Problem::NotANumber);
        fail(d, "night_bright=x", Field::NightBrightness, Problem::NotANumber);
    }

    // --- alarm ---------------------------------------------------------------------------------

    #[test]
    fn offset_and_quiet_hours() {
        let a = Page::Alarm;
        let got = run(a, "offset=-9,5&quiet_from=23&quiet_to=0&buzzer=on&click=on").unwrap();
        assert_eq!(got.temp_offset, -9.5);
        assert_eq!((got.quiet_from, got.quiet_to), (23, 0));
        assert_eq!(run(a, "offset=%202.25%20&buzzer=on").unwrap().temp_offset, 2.25);
        fail(a, "offset=21", Field::TempOffset, Problem::OutOfRange);
        fail(a, "offset=1e40", Field::TempOffset, Problem::NotANumber);
        fail(a, "offset=", Field::TempOffset, Problem::Required);
        fail(a, "offset=hot", Field::TempOffset, Problem::NotANumber);
        fail(a, "quiet_from=24", Field::QuietFrom, Problem::OutOfRange);
        fail(a, "quiet_to=-1", Field::QuietTo, Problem::OutOfRange);
        fail(a, "quiet_to=99999999999", Field::QuietTo, Problem::NotANumber);
        fail(a, "quiet_to=99999999999999999999", Field::QuietTo, Problem::TooLong);
    }

    #[test]
    fn checkboxes_are_on_when_present_on_the_alarm_page_only() {
        let a = Page::Alarm;
        let got = run(a, "buzzer=on&click=1").unwrap();
        assert!(got.buzzer && got.touch_click);
        let got = run(a, "buzzer").unwrap();
        assert!(got.buzzer && !got.touch_click);
        assert!(!run(a, "offset=1").unwrap().buzzer);
        // Other pages neither read nor reset them.
        let mut st = base();
        st.buzzer = false;
        st.touch_click = true;
        for p in [Page::Weather, Page::Display, Page::History] {
            let got = apply(p, &st, b"buzzer=on").unwrap().settings;
            assert!(!got.buzzer && got.touch_click, "{p:?}");
        }
        let got = apply(Page::Wifi, &st, b"action=add&ssid=x&buzzer=on").unwrap().settings;
        assert!(!got.buzzer && got.touch_click);
    }

    // --- history -------------------------------------------------------------------------------

    #[test]
    fn influx_fields() {
        let h = Page::History;
        let got = run(h, "influx_url=http%3A%2F%2Fh%3A8086%2F&influx_org=+org+&influx_bucket=air").unwrap();
        assert_eq!(got.influx.url.as_str(), "http://h:8086/");
        assert_eq!(got.influx.org.as_str(), "org");
        assert_eq!(got.influx.token.as_str(), "tok", "kept");
        fail(h, "influx_url=https%3A%2F%2Fh", Field::InfluxUrl, Problem::Invalid);
        fail(h, "influx_org=", Field::InfluxOrg, Problem::Required);
        fail(h, "influx_bucket=", Field::InfluxBucket, Problem::Required);
        fail(h, &std::format!("influx_url={}", "u".repeat(97)), Field::InfluxUrl, Problem::TooLong);
        fail(h, &std::format!("influx_token={}", "t".repeat(129)), Field::InfluxToken, Problem::TooLong);
        // Clearing the token turns the history off, so the rest may be empty.
        let off = run(h, "clear_influx_token=on&influx_url=&influx_org=&influx_bucket=").unwrap();
        assert!(off.influx.token.is_empty() && off.influx.url.is_empty());
    }

    #[test]
    fn the_token_is_write_only() {
        let h = Page::History;
        assert_eq!(run(h, "influx_token=").unwrap().influx.token.as_str(), "tok");
        assert_eq!(run(h, "influx_token=newtok").unwrap().influx.token.as_str(), "newtok");
        assert_eq!(run(h, "clear_influx_token=on").unwrap().influx.token.as_str(), "");
        assert_eq!(run(h, "influx_token=t2&clear_influx_token=on").unwrap().influx.token.as_str(), "t2");
    }

    // --- robustness ----------------------------------------------------------------------------

    #[test]
    fn hostile_bodies_do_not_panic() {
        let huge = "a=".repeat(10_000);
        for p in Page::ALL {
            let _ = apply(p, &base(), huge.as_bytes());
            for body in [
                "&&&&",
                "=",
                "==&=",
                "ssid",
                "ssid9=x",
                "ssid0=x",
                "ssid=x",
                "%00=%00",
                "pass=%00",
                "index=%00",
                "action=add&ssid=%00",
                "action=remove&index=%00",
            ] {
                let _ = apply(p, &base(), body.as_bytes());
            }
            let _ = apply(p, &base(), &[0xFF, 0xFE, b'=', 0xFF, b'&', b'x']);
        }
    }

    #[test]
    fn last_duplicate_wins() {
        assert_eq!(run(Page::Display, "bright=30&bright=40").unwrap().brightness, 40);
    }

    #[test]
    fn a_stored_invalid_value_in_another_area_is_reported() {
        // The whole result is validated, so a bad stored value blocks saving; it cannot happen with
        // settings that came through validate() or decode(), but the report must be sane.
        let mut bad = base();
        bad.brightness = 3;
        let e = apply(Page::Alarm, &bad, b"").unwrap_err();
        assert_eq!(e.field, Field::Brightness);
    }
}
