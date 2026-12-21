//! The settings web pages, rendered on the device.
//!
//! The settings are split into several [`Page`]s, each served at its own path
//! and posting only its own fields to that same path (see
//! [`form`](crate::form)). The pages are plain server-rendered HTML without
//! JavaScript. One markup has two shapes, made by [`STYLE`]: on a phone a
//! top bar with a way back and an overview that is the menu, on a desktop a
//! sidebar and panes.
//!
//! The style sheet is not part of the rendered page: the page has an empty
//! `<style>` element, and the server sends [`STYLE`] from flash between the
//! two halves of [`split_at_style`], so it takes no memory.
//!
//! The language of a page follows the browser ([`page_lang`] on the
//! `Accept-Language` header) and has nothing to do with the display language,
//! which is a setting like any other.
//!
//! Secrets (WiFi passwords, API key, InfluxDB token) are never written into
//! a page: it only shows whether they are set, and a checkbox clears them.
//! Every other value is HTML-escaped.
//!
//! Every settings page has a *Log out* button, and [`write_login`] renders
//! the page a browser without a session gets instead (see
//! [`auth`](crate::auth)).

use core::fmt::{self, Write};

use crate::air::{SensorState, rate_air};
use crate::format::decimal;
use crate::nearby::{Kind, Nearby};
use crate::settings::{Field, FieldError, Location, MAX_NETWORKS, Problem, Settings};
use crate::text::Lang;
use crate::time::TIMEZONE_GERMANY;

/// Where the login page lives (`GET` shows it, `POST` asks for a code or
/// sends one).
pub const LOGIN_PATH: &str = "/login";
/// `POST` here ends the session.
pub const LOGOUT_PATH: &str = "/logout";

/// One page of the settings site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// `/`: a summary of every area with links; no form.
    Home,
    /// `/wifi`: the list of saved networks.
    Wifi,
    /// `/weather`: API key and location.
    Weather,
    /// `/display`: display language, time zone, brightness.
    Display,
    /// `/alarm`: room sensor offset, buzzer, click, quiet hours.
    Alarm,
    /// `/history`: InfluxDB.
    History,
}

impl Page {
    /// Every page, in the order of the navigation row.
    pub const ALL: [Self; 6] =
        [Self::Home, Self::Wifi, Self::Weather, Self::Display, Self::Alarm, Self::History];

    /// The page served at a request target: the path, with a query string
    /// ignored and one trailing slash tolerated (`/wifi/`). `None` for every
    /// other path; paths are case-sensitive.
    #[must_use]
    pub fn from_path(path: &str) -> Option<Self> {
        let path = path.split_once('?').map_or(path, |(p, _)| p);
        if path == "/" {
            return Some(Self::Home);
        }
        let path = path.strip_suffix('/').unwrap_or(path);
        Self::ALL.into_iter().skip(1).find(|p| p.path() == path)
    }

    /// The path of the page, e.g. `/wifi`.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Home => "/",
            Self::Wifi => "/wifi",
            Self::Weather => "/weather",
            Self::Display => "/display",
            Self::Alarm => "/alarm",
            Self::History => "/history",
        }
    }
}

/// The language for a page: German if the most preferred language of an
/// `Accept-Language` header (highest `q`, the first of equals) is `de` or
/// `de-*`, English for everything else, including no header, `*` and
/// unparsable values. Entries with `q=0` are not acceptable and skipped.
#[must_use]
pub fn page_lang(accept_language: Option<&str>) -> Lang {
    let mut best: Option<(u16, &str)> = None;
    for entry in accept_language.unwrap_or("").split(',') {
        let mut parts = entry.split(';');
        let tag = parts.next().unwrap_or("").trim();
        if tag.is_empty() {
            continue;
        }
        let mut weight = 1000;
        for param in parts {
            let param = param.trim();
            if let Some((name, value)) = param.split_once('=')
                && name.trim().eq_ignore_ascii_case("q")
            {
                weight = quality(value.trim());
            }
        }
        if weight > 0 && best.is_none_or(|(w, _)| weight > w) {
            best = Some((weight, tag));
        }
    }
    let is_german = best.is_some_and(|(_, tag)| {
        let primary = tag.split('-').next().unwrap_or("");
        primary.eq_ignore_ascii_case("de")
    });
    if is_german { Lang::De } else { Lang::En }
}

/// A `qvalue` in thousandths; anything that is not `0`..`1` with up to three
/// decimals counts as 0 (not acceptable).
fn quality(v: &str) -> u16 {
    let (whole, frac) = v.split_once('.').unwrap_or((v, ""));
    if frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    let frac_value =
        frac.bytes().chain(core::iter::repeat(b'0')).take(3).fold(0, |a, b| a * 10 + u16::from(b - b'0'));
    match whole {
        "1" if frac_value == 0 => 1000,
        "0" => frac_value,
        _ => 0,
    }
}

/// Common time zones as (label, POSIX rule), in the order of the select box.
/// The form refers to them by index.
pub const TIMEZONES: &[(&str, &str)] = &[
    ("Europe/Berlin", TIMEZONE_GERMANY),
    ("Europe/London", "GMT0BST,M3.5.0/1,M10.5.0"),
    ("Europe/Lisbon", "WET0WEST,M3.5.0/1,M10.5.0"),
    ("Europe/Helsinki", "EET-2EEST,M3.5.0/3,M10.5.0/4"),
    ("Europe/Moscow", "MSK-3"),
    ("Africa/Johannesburg", "SAST-2"),
    ("America/New_York", "EST5EDT,M3.2.0,M11.1.0"),
    ("America/Chicago", "CST6CDT,M3.2.0,M11.1.0"),
    ("America/Denver", "MST7MDT,M3.2.0,M11.1.0"),
    ("America/Los_Angeles", "PST8PDT,M3.2.0,M11.1.0"),
    ("America/Anchorage", "AKST9AKDT,M3.2.0,M11.1.0"),
    ("America/Mexico_City", "CST6"),
    ("America/Sao_Paulo", "<-03>3"),
    ("Pacific/Honolulu", "HST10"),
    ("Asia/Dubai", "<+04>-4"),
    ("Asia/Kolkata", "IST-5:30"),
    ("Asia/Singapore", "<+08>-8"),
    ("Asia/Shanghai", "CST-8"),
    ("Asia/Tokyo", "JST-9"),
    ("Asia/Seoul", "KST-9"),
    ("Australia/Sydney", "AEST-10AEDT,M10.1.0,M4.1.0/3"),
    ("Pacific/Auckland", "NZST-12NZDT,M9.5.0,M4.1.0/3"),
    ("UTC", "UTC0"),
];

/// Something to tell the user at the top of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// The settings were saved (and are in effect).
    Saved,
    /// Nothing was saved, because of this problem.
    Error(FieldError),
    /// The list of WiFi networks is full ([`MAX_NETWORKS`]).
    NetworksFull,
}

/// The networks in range, as the WiFi page lists them.
#[derive(Clone, Copy, Debug)]
pub struct ScanView<'a> {
    /// Strongest first (see [`nearby::build`](crate::nearby::build)); empty
    /// while nothing was found or the first search is still running.
    pub list: &'a [Nearby],
    /// Seconds since the list was taken; `None` while there is no result yet
    /// (the page says it is searching).
    pub age_secs: Option<u32>,
    /// The last search failed (the list is from an earlier one, if any).
    pub failed: bool,
}

/// The latest readings, for the top of the overview.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    /// Degrees Celsius and relative humidity in percent.
    pub climate: Option<(f32, f32)>,
    /// State of the gas sensor; the gas values count only while it is usable.
    pub state: SensorState,
    /// Estimated CO₂ in ppm.
    pub eco2: u16,
    /// TVOC in ppb.
    pub tvoc: u16,
}

/// What a page shows besides the settings.
#[derive(Clone, Copy, Debug)]
pub struct PageInfo<'a> {
    /// Firmware version.
    pub version: &'a str,
    /// Address of this page, e.g. `192.168.1.20`.
    pub address: &'a str,
    /// The WiFi network the device is connected to, if any.
    pub network: Option<&'a str>,
    /// Signal strength of that connection in dBm, if known.
    pub signal: Option<i8>,
    /// A message for the top of the page.
    pub notice: Option<Notice>,
    /// The networks in range, listed on the WiFi page; without it the page
    /// has no such section.
    pub scan: Option<ScanView<'a>>,
    /// The room air, shown on the overview; without it there is no such panel.
    pub room: Option<Room>,
}

/// Writes `s` with `& < > " '` replaced, safe in text and in quoted
/// attributes.
///
/// # Errors
///
/// Whatever `out` reports, e.g. a full buffer.
pub fn escape(out: &mut impl Write, s: &str) -> fmt::Result {
    let mut start = 0;
    for (i, c) in s.char_indices() {
        let entity = match c {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#39;",
            _ => continue,
        };
        out.write_str(&s[start..i])?;
        out.write_str(entity)?;
        start = i + c.len_utf8();
    }
    out.write_str(&s[start..])
}

/// All visible words of the pages in one language. Strings are HTML and may
/// contain entities.
struct Words {
    html_lang: &'static str,
    app: &'static str,
    /// Navigation labels, in the order of [`Page::ALL`].
    nav: [&'static str; 6],
    /// Page titles, in the order of [`Page::ALL`].
    titles: [&'static str; 6],
    save: &'static str,
    saved: &'static str,
    not_saved: &'static str,
    /// Texts for [`Problem`], in declaration order.
    problems: [&'static str; 7],
    request: &'static str,
    version: &'static str,
    address: &'static str,
    stored: &'static str,
    is_set: &'static str,
    is_not_set: &'static str,
    clear: &'static str,
    on: &'static str,
    off: &'static str,
    // Room air
    room: &'static str,
    temperature: &'static str,
    humidity: &'static str,
    eco2: &'static str,
    /// Warming up, learning, error, missing.
    sensor: [&'static str; 4],
    // WiFi
    saved_title: &'static str,
    wifi_hint: &'static str,
    no_networks: &'static str,
    password_set: &'static str,
    open_network: &'static str,
    connected: &'static str,
    remove: &'static str,
    add_network: &'static str,
    add: &'static str,
    ssid: &'static str,
    password: &'static str,
    password_hint: &'static str,
    full_before: &'static str,
    full_after: &'static str,
    nearby: &'static str,
    searching: &'static str,
    /// Before and after the seconds of "Searched 12 s ago".
    ago_s: [&'static str; 2],
    /// Before and after the minutes.
    ago_min: [&'static str; 2],
    scan_again: &'static str,
    scan_failed: &'static str,
    nothing_nearby: &'static str,
    saved_network: &'static str,
    /// Open, needs a password, cannot be joined.
    kinds: [&'static str; 3],
    // Weather
    owm_key: &'static str,
    location: &'static str,
    auto: &'static str,
    auto_hint: &'static str,
    fixed: &'static str,
    city: &'static str,
    latitude: &'static str,
    longitude: &'static str,
    // Display
    display_language: &'static str,
    display_language_hint: &'static str,
    timezone: &'static str,
    custom: &'static str,
    custom_rule: &'static str,
    brightness: &'static str,
    night_brightness: &'static str,
    // Alarm
    offset: &'static str,
    offset_short: &'static str,
    offset_hint: &'static str,
    buzzer: &'static str,
    click: &'static str,
    quiet_from: &'static str,
    quiet_to: &'static str,
    // History
    history_hint: &'static str,
    url: &'static str,
    org: &'static str,
    bucket: &'static str,
    token: &'static str,
    // Home
    connected_to: &'static str,
    not_connected: &'static str,
    /// From strong to weak.
    signal: [&'static str; 4],
    network_one: &'static str,
    network_many: &'static str,
    saved_networks: &'static str,
    api_key: &'static str,
    day: &'static str,
    night: &'static str,
    quiet_hours: &'static str,
    none: &'static str,
    history_state: &'static str,
    // Login
    log_out: &'static str,
    login_title: &'static str,
    login_intro: &'static str,
    show_code: &'static str,
    code_shown: &'static str,
    code_label: &'static str,
    log_in: &'static str,
    /// "Wrong code. " + tries + text, for several tries.
    wrong: [&'static str; 2],
    wrong_one: &'static str,
    expired: &'static str,
    /// "Too many ..." + minutes + text.
    locked: [&'static str; 2],
    locked_hint: &'static str,
}

const EN: Words = Words {
    html_lang: "en",
    app: "CYD Air Dashboard",
    nav: ["Home", "WiFi", "Weather", "Display", "Alarm", "History"],
    titles: ["Settings", "WiFi", "Weather", "Display", "Sensor &amp; alarm", "History (InfluxDB)"],
    save: "Save",
    saved: "Saved. The new settings are in effect.",
    not_saved: "Not saved",
    problems: [
        "is required",
        "is too long",
        "is not a number",
        "is out of range",
        "is not valid",
        "cannot be added: the list is full",
        "must be entered for the new server",
    ],
    request: "Request",
    version: "Version",
    address: "Address",
    stored: "Stored value",
    is_set: "set",
    is_not_set: "not set",
    clear: "Delete the stored value",
    on: "on",
    off: "off",
    room: "Room air",
    temperature: "Temperature",
    humidity: "Humidity",
    eco2: "CO\u{2082} (estimated)",
    sensor: ["Warming up", "Learning", "Sensor error", "No sensor"],
    saved_title: "Saved networks",
    wifi_hint: "The device joins the strongest saved network in range.",
    no_networks: "No network saved yet.",
    password_set: "password set",
    open_network: "open network",
    connected: "connected",
    remove: "Remove",
    add_network: "Add network",
    add: "Add",
    ssid: "Name (SSID)",
    password: "Password",
    password_hint: "Leave empty for an open network. Adding a name that is already saved replaces its password.",
    full_before: "At most ",
    full_after: " networks can be saved. Remove one to add another.",
    nearby: "Networks nearby",
    searching: "Searching\u{2026}",
    ago_s: ["Searched ", " s ago"],
    ago_min: ["Searched ", " min ago"],
    scan_again: "Search again",
    scan_failed: "The search failed. Try again.",
    nothing_nearby: "No networks found.",
    saved_network: "saved",
    kinds: ["open", "password needed", "cannot be joined"],
    owm_key: "OpenWeatherMap API key",
    location: "Location",
    auto: "Automatic",
    auto_hint: "Automatic finds the place from the IP address.",
    fixed: "Fixed",
    city: "City name",
    latitude: "Latitude",
    longitude: "Longitude",
    display_language: "Display language",
    display_language_hint: "The language on the device's screen. This web page follows your browser.",
    timezone: "Time zone",
    custom: "Custom",
    custom_rule: "Custom rule (POSIX TZ)",
    brightness: "Brightness by day (5\u{2011}100\u{a0}%)",
    night_brightness: "Brightness at night (0\u{2011}100\u{a0}%)",
    offset: "Temperature offset (\u{b0}C)",
    offset_short: "Temperature offset",
    offset_hint: "Added to the room temperature to make up for the sensor's own heat.",
    buzzer: "Buzzer",
    click: "Click on touch",
    quiet_from: "Quiet from (hour)",
    quiet_to: "Quiet until (hour)",
    history_hint: "Without a token nothing is sent.",
    url: "URL (http://host:8086)",
    org: "Organisation",
    bucket: "Bucket",
    token: "Token",
    connected_to: "Connected to",
    not_connected: "Not connected",
    signal: ["excellent", "good", "fair", "weak"],
    network_one: "saved network",
    network_many: "saved networks",
    saved_networks: "Saved",
    api_key: "API key",
    day: "day",
    night: "night",
    quiet_hours: "Quiet hours",
    none: "none",
    history_state: "History",
    log_out: "Log out",
    login_title: "Log in",
    login_intro: "Settings can only be changed with a code that the device shows on its display. \
                  That way only someone at the device can log in.",
    show_code: "Show code on the device",
    code_shown: "The code is on the device's display for 2 minutes. Enter it here.",
    code_label: "Code",
    log_in: "Log in",
    wrong: ["Wrong code. ", " tries left."],
    wrong_one: "Wrong code. 1 try left.",
    expired: "The code has expired. Ask for a new one.",
    locked: ["Too many wrong codes. Login is locked for about ", " min."],
    locked_hint: "Restarting the device (unplug and plug in) ends the lock at once.",
};

const DE: Words = Words {
    html_lang: "de",
    app: "CYD Luftqualit\u{e4}t",
    nav: ["Start", "WLAN", "Wetter", "Anzeige", "Alarm", "Verlauf"],
    titles: ["Einstellungen", "WLAN", "Wetter", "Anzeige", "Sensor &amp; Alarm", "Verlauf (InfluxDB)"],
    save: "Speichern",
    saved: "Gespeichert. Die neuen Einstellungen gelten sofort.",
    not_saved: "Nicht gespeichert",
    problems: [
        "ist erforderlich",
        "ist zu lang",
        "ist keine Zahl",
        "liegt au\u{df}erhalb des Bereichs",
        "ist ung\u{fc}ltig",
        "kann nicht hinzugef\u{fc}gt werden: die Liste ist voll",
        "muss f\u{fc}r den neuen Server eingegeben werden",
    ],
    request: "Anfrage",
    version: "Version",
    address: "Adresse",
    stored: "Gespeicherter Wert",
    is_set: "gesetzt",
    is_not_set: "nicht gesetzt",
    clear: "Gespeicherten Wert l\u{f6}schen",
    on: "an",
    off: "aus",
    room: "Raumluft",
    temperature: "Temperatur",
    humidity: "Luftfeuchte",
    eco2: "CO\u{2082} (gesch\u{e4}tzt)",
    sensor: ["W\u{e4}rmt auf", "Lernt ein", "Sensorfehler", "Kein Sensor"],
    saved_title: "Gespeicherte Netze",
    wifi_hint: "Das Ger\u{e4}t verbindet sich mit dem st\u{e4}rksten gespeicherten Netz in Reichweite.",
    no_networks: "Noch kein Netz gespeichert.",
    password_set: "Passwort gesetzt",
    open_network: "offenes Netz",
    connected: "verbunden",
    remove: "Entfernen",
    add_network: "Netz hinzuf\u{fc}gen",
    add: "Hinzuf\u{fc}gen",
    ssid: "Name (SSID)",
    password: "Passwort",
    password_hint: "Leer lassen f\u{fc}r ein offenes Netz. Ein bereits gespeicherter Name ersetzt dessen Passwort.",
    full_before: "Es k\u{f6}nnen h\u{f6}chstens ",
    full_after: " Netze gespeichert werden. Erst eines entfernen.",
    nearby: "WLANs in der N\u{e4}he",
    searching: "Suche l\u{e4}uft\u{2026}",
    ago_s: ["Vor ", " s gesucht"],
    ago_min: ["Vor ", " min gesucht"],
    scan_again: "Neu suchen",
    scan_failed: "Die Suche ist fehlgeschlagen. Bitte noch einmal versuchen.",
    nothing_nearby: "Keine WLANs gefunden.",
    saved_network: "gespeichert",
    kinds: ["offen", "Passwort n\u{f6}tig", "nicht verbindbar"],
    owm_key: "OpenWeatherMap-API-Schl\u{fc}ssel",
    location: "Standort",
    auto: "Automatisch",
    auto_hint: "Automatisch ermittelt den Ort \u{fc}ber die IP-Adresse.",
    fixed: "Fest",
    city: "Ortsname",
    latitude: "Breitengrad",
    longitude: "L\u{e4}ngengrad",
    display_language: "Sprache der Anzeige",
    display_language_hint: "Die Sprache auf dem Bildschirm des Ger\u{e4}ts. Diese Webseite folgt dem Browser.",
    timezone: "Zeitzone",
    custom: "Eigene",
    custom_rule: "Eigene Regel (POSIX TZ)",
    brightness: "Helligkeit tags (5\u{2011}100\u{a0}%)",
    night_brightness: "Helligkeit nachts (0\u{2011}100\u{a0}%)",
    offset: "Temperatur-Korrektur (\u{b0}C)",
    offset_short: "Temperatur-Korrektur",
    offset_hint: "Wird zur Raumtemperatur addiert und gleicht die Eigenw\u{e4}rme des Sensors aus.",
    buzzer: "Summer",
    click: "Klick bei Ber\u{fc}hrung",
    quiet_from: "Ruhe ab (Uhr)",
    quiet_to: "Ruhe bis (Uhr)",
    history_hint: "Ohne Token wird nichts gesendet.",
    url: "URL (http://host:8086)",
    org: "Organisation",
    bucket: "Bucket",
    token: "Token",
    connected_to: "Verbunden mit",
    not_connected: "Nicht verbunden",
    signal: ["sehr gut", "gut", "m\u{e4}\u{df}ig", "schwach"],
    network_one: "gespeichertes Netz",
    network_many: "gespeicherte Netze",
    saved_networks: "Gespeichert",
    api_key: "API-Schl\u{fc}ssel",
    day: "tags",
    night: "nachts",
    quiet_hours: "Ruhezeit",
    none: "keine",
    history_state: "Verlauf",
    log_out: "Abmelden",
    login_title: "Anmelden",
    login_intro: "Einstellungen lassen sich nur mit einem Code \u{e4}ndern, den das Ger\u{e4}t auf seinem Display zeigt. \
                  So kann sich nur anmelden, wer am Ger\u{e4}t steht.",
    show_code: "Code am Ger\u{e4}t anzeigen",
    code_shown: "Der Code steht 2 Minuten lang auf dem Display des Ger\u{e4}ts. Hier eingeben.",
    code_label: "Code",
    log_in: "Anmelden",
    wrong: ["Falscher Code. Noch ", " Versuche."],
    wrong_one: "Falscher Code. Noch 1 Versuch.",
    expired: "Der Code ist abgelaufen. Einen neuen anfordern.",
    locked: ["Zu viele falsche Codes. Die Anmeldung ist noch etwa ", " min gesperrt."],
    locked_hint: "Ein Neustart des Ger\u{e4}ts (Strom trennen und wieder einstecken) hebt die Sperre sofort auf.",
};

const fn words(lang: Lang) -> &'static Words {
    match lang {
        Lang::En => &EN,
        Lang::De => &DE,
    }
}

/// The style sheet of every page. Contains no `</style`.
pub const STYLE: &str = include_str!("web.css");

/// The two halves of a rendered page between which [`STYLE`] belongs, or
/// `None` for a text without a place for it. Nothing in front of that place
/// comes from the settings or the network.
#[must_use]
pub fn split_at_style(page: &str) -> Option<(&str, &str)> {
    const OPEN: &str = "<style>";
    page.find(OPEN).map(|at| page.split_at(at + OPEN.len()))
}

/// Everything up to and including `<header>`. `class` is the shape of the
/// page: `ho` the overview, `lg` the login, empty for the rest.
fn doc_start(out: &mut impl Write, w: &Words, title: &str, class: &str) -> fmt::Result {
    write!(
        out,
        "<!doctype html><html lang=\"{}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1,viewport-fit=cover\">\
         <meta name=\"theme-color\" content=\"#0a0f1d\" media=\"(prefers-color-scheme:dark)\">\
         <meta name=\"theme-color\" content=\"#f3f5f9\" media=\"(prefers-color-scheme:light)\">\
         <title>{title} - {}</title><style></style></head><body class=\"{class}\"><header>",
        w.html_lang, w.app
    )
}

/// The top bar (with the way back, except on the overview) and the sidebar
/// for wide windows, up to and including `<main>`.
fn head(out: &mut impl Write, w: &Words, page: Page) -> fmt::Result {
    let title = w.titles[page as usize];
    doc_start(out, w, title, if page == Page::Home { "ho" } else { "" })?;
    if page != Page::Home {
        write!(out, "<a class=\"b\" href=\"/\" aria-label=\"{}\"></a>", w.titles[Page::Home as usize])?;
    }
    write!(out, "<h1>{title}</h1></header><nav><b>{}</b>", w.app)?;
    for p in Page::ALL {
        let current = if p == page { " aria-current=\"page\"" } else { "" };
        write!(out, "<a href=\"{}\"{current}>{}</a>", p.path(), w.nav[p as usize])?;
    }
    out.write_str("</nav><main>")
}

fn field_name(out: &mut impl Write, w: &Words, field: Field) -> fmt::Result {
    out.write_str(match field {
        Field::Ssid => w.ssid,
        Field::Password => w.password,
        Field::OwmKey => w.owm_key,
        Field::Location => w.location,
        Field::City => w.city,
        Field::Latitude => w.latitude,
        Field::Longitude => w.longitude,
        Field::Lang => w.display_language,
        Field::Timezone => w.timezone,
        Field::Brightness => w.brightness,
        Field::NightBrightness => w.night_brightness,
        Field::TempOffset => w.offset,
        Field::QuietFrom => w.quiet_from,
        Field::QuietTo => w.quiet_to,
        Field::InfluxUrl => w.url,
        Field::InfluxOrg => w.org,
        Field::InfluxBucket => w.bucket,
        Field::InfluxToken => w.token,
        Field::Request => w.request,
    })
}

fn networks_full(out: &mut impl Write, w: &Words) -> fmt::Result {
    write!(out, "{}{MAX_NETWORKS}{}", w.full_before, w.full_after)
}

fn notice(out: &mut impl Write, w: &Words, notice: Option<Notice>) -> fmt::Result {
    match notice {
        None => Ok(()),
        Some(Notice::Saved) => write!(out, "<p class=\"n ok\" role=\"status\">{}</p>", w.saved),
        Some(Notice::NetworksFull) => {
            out.write_str("<p class=\"n e\" role=\"alert\">")?;
            networks_full(out, w)?;
            out.write_str("</p>")
        }
        Some(Notice::Error(e)) => {
            write!(out, "<p class=\"n e\" role=\"alert\"><b>{}:</b> ", w.not_saved)?;
            field_name(out, w, e.field)?;
            let problem = match e.problem {
                Problem::Required => 0,
                Problem::TooLong => 1,
                Problem::NotANumber => 2,
                Problem::OutOfRange => 3,
                Problem::Invalid => 4,
                Problem::Full => 5,
                Problem::TokenForNewHost => 6,
            };
            write!(out, " {}</p>", w.problems[problem])
        }
    }
}

/// `<label>text<input ...></label>` with an escaped value.
fn text_input(
    out: &mut impl Write,
    label: &str,
    name: &str,
    value: &str,
    max: usize,
    extra: &str,
) -> fmt::Result {
    write!(out, "<label>{label}<input type=\"text\" name=\"{name}\" maxlength=\"{max}\"{extra} value=\"")?;
    escape(out, value)?;
    out.write_str("\"></label>")
}

/// A password field; it never has a value.
fn password_input(
    out: &mut impl Write,
    label: &str,
    name: &str,
    max: usize,
    autocomplete: &str,
) -> fmt::Result {
    write!(
        out,
        "<label>{label}<input type=\"password\" name=\"{name}\" maxlength=\"{max}\" value=\"\" autocomplete=\"{autocomplete}\"></label>"
    )
}

fn number_input(out: &mut impl Write, label: &str, name: &str, value: u8, min: u8, max: u8) -> fmt::Result {
    write!(
        out,
        "<label>{label}<input type=\"number\" name=\"{name}\" min=\"{min}\" max=\"{max}\" value=\"{value}\"></label>"
    )
}

fn decimal_input(out: &mut impl Write, label: &str, name: &str, value: Option<f32>) -> fmt::Result {
    write!(out, "<label>{label}<input type=\"text\" inputmode=\"decimal\" name=\"{name}\" value=\"")?;
    if let Some(v) = value {
        write!(out, "{v}")?;
    }
    out.write_str("\"></label>")
}

fn checkbox(out: &mut impl Write, label: &str, name: &str, checked: bool) -> fmt::Result {
    let checked = if checked { " checked" } else { "" };
    write!(out, "<label class=\"c\"><input type=\"checkbox\" name=\"{name}\"{checked}>{label}</label>")
}

/// A write-only value: its status and, if there is one, the switch that clears it.
fn secret_status(out: &mut impl Write, w: &Words, is_set: bool, clear_name: &str) -> fmt::Result {
    let status = if is_set { w.is_set } else { w.is_not_set };
    write!(out, "<p class=\"s\">{}: <b>{status}</b></p>", w.stored)?;
    if is_set { checkbox(out, w.clear, clear_name, false) } else { Ok(()) }
}

fn select(out: &mut impl Write, label: &str, name: &str) -> fmt::Result {
    write!(out, "<label>{label}<select name=\"{name}\">")
}

fn option(out: &mut impl Write, value: &str, text: &str, selected: bool) -> fmt::Result {
    let selected = if selected { " selected" } else { "" };
    write!(out, "<option value=\"{value}\"{selected}>{text}</option>")
}

/// One half of an either-or control.
fn radio(out: &mut impl Write, name: &str, value: &str, text: &str, checked: bool) -> fmt::Result {
    let checked = if checked { " checked" } else { "" };
    write!(out, "<label><input type=\"radio\" name=\"{name}\" value=\"{value}\"{checked}>{text}</label>")
}

fn form_start(out: &mut impl Write, page: Page) -> fmt::Result {
    write!(out, "<form method=\"post\" action=\"{}\">", page.path())
}

fn form_end(out: &mut impl Write, w: &Words) -> fmt::Result {
    write!(out, "<div class=\"v\"><button type=\"submit\">{}</button></div></form>", w.save)
}

/// Writes one settings page, in `lang` (the browser's language, see
/// [`page_lang`]; the language setting in `s` is only shown on the display
/// page).
///
/// The forms always show the values of `s`. Secrets are not part of any page.
///
/// # Errors
///
/// Whatever `out` reports, e.g. a full buffer.
pub fn write_page(
    out: &mut impl Write,
    page: Page,
    lang: Lang,
    s: &Settings,
    info: &PageInfo<'_>,
) -> fmt::Result {
    let w = words(lang);
    head(out, w, page)?;
    notice(out, w, info.notice)?;
    match page {
        Page::Home => home(out, w, lang, s, info)?,
        Page::Wifi => wifi(out, w, s, info)?,
        Page::Weather => weather(out, w, s)?,
        Page::Display => display(out, w, s)?,
        Page::Alarm => alarm(out, w, s)?,
        Page::History => history(out, w, s)?,
    }
    write!(
        out,
        "</main><footer><form class=\"lo\" method=\"post\" action=\"{LOGOUT_PATH}\"><button type=\"submit\">{}</button></form>",
        w.log_out
    )?;
    footer(out, w, info)
}

/// Like [`write_page`], but never leaves a cut-off page: a page that does not
/// fit `out` is written again with fewer of the networks nearby, down to none,
/// and as the last resort without that section. The buffer is empty again
/// when this fails.
///
/// # Errors
///
/// `fmt::Error` when even the page without the list does not fit.
pub fn write_page_fitting<const N: usize>(
    out: &mut heapless::String<N>,
    page: Page,
    lang: Lang,
    s: &Settings,
    info: &PageInfo<'_>,
) -> fmt::Result {
    out.clear();
    if write_page(out, page, lang, s, info).is_ok() {
        return Ok(());
    }
    if let Some(scan) = info.scan {
        for keep in (0..scan.list.len()).rev() {
            out.clear();
            let shorter = PageInfo { scan: Some(ScanView { list: &scan.list[..keep], ..scan }), ..*info };
            if write_page(out, page, lang, s, &shorter).is_ok() {
                return Ok(());
            }
        }
        out.clear();
        let bare = PageInfo { scan: None, ..*info };
        if write_page(out, page, lang, s, &bare).is_ok() {
            return Ok(());
        }
    }
    out.clear();
    Err(fmt::Error)
}

fn footer(out: &mut impl Write, w: &Words, info: &PageInfo<'_>) -> fmt::Result {
    write!(out, "<p class=\"f\">{} ", w.version)?;
    escape(out, info.version)?;
    write!(out, " \u{b7} {} ", w.address)?;
    escape(out, info.address)?;
    out.write_str("</p></footer></body></html>")
}

/// What the login page tells a browser without a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginView {
    /// Nothing asked yet: one button, *Show code on the device*.
    Start,
    /// A code is on the display: ask for it.
    CodeShown,
    /// The code entered was wrong; this many tries are left.
    Wrong {
        /// Tries before the lock.
        attempts_left: u8,
    },
    /// There is no code any more (it ran out): ask for a new one.
    Expired,
    /// Locked after too many wrong codes.
    Locked {
        /// Whole minutes left.
        minutes_left: u16,
    },
}

/// Writes the login page in `lang` (`info` supplies the footer only).
///
/// # Errors
///
/// Whatever `out` reports, e.g. a full buffer.
pub fn write_login(out: &mut impl Write, lang: Lang, view: LoginView, info: &PageInfo<'_>) -> fmt::Result {
    let w = words(lang);
    doc_start(out, w, w.login_title, "lg")?;
    write!(out, "<p class=\"f\">{}</p><h1>{}</h1></header><main>", w.app, w.login_title)?;
    match view {
        LoginView::Start | LoginView::CodeShown => {}
        LoginView::Wrong { attempts_left: 1 } => {
            write!(out, "<p class=\"n e\" role=\"alert\">{}</p>", w.wrong_one)?
        }
        LoginView::Wrong { attempts_left } => {
            write!(out, "<p class=\"n e\" role=\"alert\">{}{attempts_left}{}</p>", w.wrong[0], w.wrong[1])?;
        }
        LoginView::Expired => write!(out, "<p class=\"n e\" role=\"alert\">{}</p>", w.expired)?,
        LoginView::Locked { minutes_left } => write!(
            out,
            "<p class=\"n e\" role=\"alert\">{}{minutes_left}{}</p><p class=\"h\">{}</p>",
            w.locked[0], w.locked[1], w.locked_hint
        )?,
    }
    match view {
        LoginView::Start | LoginView::Expired => {
            write!(out, "<section><p class=\"h\">{}</p>", w.login_intro)?;
            write!(
                out,
                "<form method=\"post\" action=\"{LOGIN_PATH}\"><button name=\"request\" value=\"1\">{}</button></form></section>",
                w.show_code
            )?;
        }
        LoginView::CodeShown | LoginView::Wrong { .. } => {
            write!(out, "<section><p class=\"h\">{}</p>", w.code_shown)?;
            write!(
                out,
                "<form method=\"post\" action=\"{LOGIN_PATH}\"><label>{}<input type=\"text\" name=\"code\" \
                 inputmode=\"numeric\" pattern=\"[0-9 ]*\" maxlength=\"12\" autocomplete=\"off\" autofocus required></label>\
                 <button type=\"submit\">{}</button></form></section>",
                w.code_label, w.log_in
            )?;
        }
        LoginView::Locked { .. } => {}
    }
    out.write_str("</main><footer>")?;
    footer(out, w, info)
}

/// Description of a signal strength in dBm.
fn signal_word(w: &Words, dbm: i8) -> &str {
    match dbm {
        -55.. => w.signal[0],
        -67..=-56 => w.signal[1],
        -75..=-68 => w.signal[2],
        _ => w.signal[3],
    }
}

fn card(out: &mut impl Write, w: &Words, page: Page) -> fmt::Result {
    write!(
        out,
        "<a class=\"k\" href=\"{}\"><div><h2>{}</h2><div class=\"y\">",
        page.path(),
        w.titles[page as usize]
    )
}

/// The room air: the rating with its advice, then the four values. What is
/// not known shows as `--`, never as a number.
fn room(out: &mut impl Write, w: &Words, lang: Lang, r: &Room) -> fmt::Result {
    let level = r.state.usable().then(|| rate_air(r.eco2, r.tvoc));
    let sensor = match r.state {
        SensorState::Ok | SensorState::WarmUp => 0,
        SensorState::StartUp => 1,
        SensorState::Invalid => 2,
        SensorState::Missing => 3,
    };
    match level {
        Some(l) => write!(
            out,
            "<section class=\"m m{}\"><h2>{}</h2><p class=\"q1\">{}</p><p class=\"h\">{}</p>",
            l.position(),
            w.room,
            l.word(lang),
            l.advice(lang)
        )?,
        None => write!(
            out,
            "<section class=\"m\"><h2>{}</h2><p class=\"q1\">{}</p><p class=\"h\">{}</p>",
            w.room,
            w.sensor[sensor],
            r.state.advice(lang).unwrap_or("")
        )?,
    }
    let climate = |v: Option<f32>, decimals| v.map(|v| decimal(v, decimals, lang));
    let gas = |v: u16| level.map(|_| decimal(f32::from(v), 0, lang));
    out.write_str("<dl>")?;
    for (name, value, unit) in [
        (w.temperature, climate(r.climate.map(|c| c.0), 1), "\u{b0}C"),
        (w.humidity, climate(r.climate.map(|c| c.1), 0), "%"),
        (w.eco2, gas(r.eco2), "ppm"),
        ("TVOC", gas(r.tvoc), "ppb"),
    ] {
        let value = value.as_deref().unwrap_or("--");
        write!(out, "<div><dt>{name}</dt><dd>{value} <small>{unit}</small></dd></div>")?;
    }
    out.write_str("</dl></section>")
}

fn on_off(w: &Words, v: bool) -> &str {
    if v { w.on } else { w.off }
}

fn home(out: &mut impl Write, w: &Words, lang: Lang, s: &Settings, info: &PageInfo<'_>) -> fmt::Result {
    if let Some(r) = &info.room {
        room(out, w, lang, r)?;
    }
    out.write_str("<div class=\"ks\">")?;

    // WiFi
    card(out, w, Page::Wifi)?;
    out.write_str("<p>")?;
    match info.network {
        Some(n) => {
            write!(out, "{} <b>", w.connected_to)?;
            escape(out, n)?;
            out.write_str("</b>")?;
            if let Some(dbm) = info.signal {
                write!(out, ", {}", signal_word(w, dbm))?;
            }
        }
        None => out.write_str(w.not_connected)?,
    }
    let n = s.networks.len();
    write!(
        out,
        "</p><p>{}: {n} {}</p></div></div></a>",
        w.saved_networks,
        if n == 1 { w.network_one } else { w.network_many }
    )?;

    // Weather
    card(out, w, Page::Weather)?;
    write!(
        out,
        "<p>{}: {}</p><p>{}: ",
        w.api_key,
        if s.owm_key.is_empty() { w.is_not_set } else { w.is_set },
        w.location
    )?;
    match &s.location {
        Location::Auto => out.write_str(w.auto)?,
        Location::Fixed { city, .. } => escape(out, city)?,
    }
    out.write_str("</p></div></div></a>")?;

    // Display
    card(out, w, Page::Display)?;
    let zone = TIMEZONES.iter().find(|(_, rule)| *rule == s.timezone.as_str()).map(|(label, _)| *label);
    write!(out, "<p>{}: {}</p><p>{}: ", w.display_language, lang_name(s.lang), w.timezone)?;
    escape(out, zone.unwrap_or(&s.timezone))?;
    write!(
        out,
        "</p><p>{} % {}, {} % {}</p></div></div></a>",
        s.brightness, w.day, s.night_brightness, w.night
    )?;

    // Sensor & alarm
    card(out, w, Page::Alarm)?;
    write!(
        out,
        "<p>{}: {} \u{b0}C</p><p>{}: {}</p><p>{}: ",
        w.offset_short,
        s.temp_offset,
        w.buzzer,
        on_off(w, s.buzzer),
        w.quiet_hours
    )?;
    if s.quiet_from == s.quiet_to {
        out.write_str(w.none)?;
    } else {
        write!(out, "{:02}:00 - {:02}:00", s.quiet_from, s.quiet_to)?;
    }
    out.write_str("</p></div></div></a>")?;

    // History
    card(out, w, Page::History)?;
    write!(out, "<p>{}: {}</p></div></div></a></div>", w.history_state, on_off(w, !s.influx.token.is_empty()))
}

fn lang_name(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "English",
        Lang::De => "Deutsch",
    }
}

fn wifi(out: &mut impl Write, w: &Words, s: &Settings, info: &PageInfo<'_>) -> fmt::Result {
    write!(out, "<div class=\"w2\"><section><h2>{}</h2><p class=\"h\">{}</p>", w.saved_title, w.wifi_hint)?;
    if s.networks.is_empty() {
        write!(out, "<p class=\"s\">{}</p>", w.no_networks)?;
    } else {
        // A row opens to its remove button, so one stray tap removes nothing.
        out.write_str("<ul class=\"l\">")?;
        for (i, n) in s.networks.iter().enumerate() {
            out.write_str("<li><details name=\"n\"><summary><span><b>")?;
            escape(out, &n.ssid)?;
            write!(
                out,
                "</b><small>{}",
                if n.password.is_empty() { w.open_network } else { w.password_set }
            )?;
            if info.network == Some(n.ssid.as_str()) {
                write!(out, " \u{b7} <em>{}</em>", w.connected)?;
            }
            write!(
                out,
                "</small></span></summary><form method=\"post\" action=\"{}\"><input type=\"hidden\" name=\"index\" value=\"{i}\">\
                 <button class=\"d\" name=\"action\" value=\"remove\">{}</button></form></details></li>",
                Page::Wifi.path(),
                w.remove
            )?;
        }
        out.write_str("</ul>")?;
    }
    if s.networks.is_full() {
        out.write_str("</section><p class=\"n\">")?;
        networks_full(out, w)?;
        return out.write_str("</p></div>");
    }
    out.write_str("</section>")?;
    if let Some(scan) = &info.scan {
        nearby(out, w, s, info, scan)?;
    }
    // With networks to choose from, typing a name is the exception: folded.
    let open = if info.scan.is_some_and(|scan| !scan.list.is_empty()) { "" } else { " open" };
    write!(out, "<section><details class=\"z\"{open}><summary><h2>{}</h2></summary>", w.add_network)?;
    form_start(out, Page::Wifi)?;
    out.write_str("<input type=\"hidden\" name=\"action\" value=\"add\">")?;
    text_input(out, w.ssid, "ssid", "", 32, " required autocapitalize=\"none\" autocomplete=\"off\"")?;
    password_input(out, w.password, "pass", 63, "new-password")?;
    write!(
        out,
        "<p class=\"h\">{}</p><button class=\"w\" type=\"submit\">{}</button></form></details></section></div>",
        w.password_hint, w.add
    )
}

/// Filled bars for a signal strength, 4 (excellent) to 1 (weak); the limits
/// are those of [`signal_word`].
fn signal_bars(dbm: i8) -> u8 {
    match dbm {
        -55.. => 4,
        -67..=-56 => 3,
        -75..=-68 => 2,
        _ => 1,
    }
}

/// "Networks nearby": every network in range with the way to add it, and the
/// button that searches again. Names come from strangers and are escaped.
fn nearby(
    out: &mut impl Write,
    w: &Words,
    s: &Settings,
    info: &PageInfo<'_>,
    scan: &ScanView<'_>,
) -> fmt::Result {
    write!(
        out,
        "<section class=\"nb\"><div class=\"t\"><h2>{}</h2><form method=\"post\" action=\"{}\">\
         <input type=\"hidden\" name=\"action\" value=\"scan\"><button class=\"o\" type=\"submit\">{}</button></form></div><p class=\"h\">",
        w.nearby,
        Page::Wifi.path(),
        w.scan_again
    )?;
    match scan.age_secs {
        None if scan.failed => {}
        None => out.write_str(w.searching)?,
        Some(age) if age < 60 => write!(out, "{}{age}{}", w.ago_s[0], w.ago_s[1])?,
        Some(age) => write!(out, "{}{}{}", w.ago_min[0], age / 60, w.ago_min[1])?,
    }
    out.write_str("</p>")?;
    if scan.failed {
        write!(out, "<p class=\"n e\" role=\"alert\">{}</p>", w.scan_failed)?;
    }
    if scan.age_secs.is_some() && !scan.failed && scan.list.is_empty() {
        write!(out, "<p class=\"s\">{}</p>", w.nothing_nearby)?;
    } else if !scan.list.is_empty() {
        out.write_str("<ul class=\"l\">")?;
        for n in scan.list {
            let saved = s.networks.iter().any(|saved| saved.ssid == n.ssid);
            // A saved network has no form; neither has one that cannot be joined.
            // (The section is not shown at all while the saved list is full.)
            let joinable = !saved && n.kind != Kind::Unsupported;
            // A protected network opens to its password field.
            let folds = joinable && n.kind == Kind::Password;
            out.write_str(if folds { "<li><details name=\"n\"><summary>" } else { "<li><div>" })?;
            write!(out, "<i class=\"i i{}\"></i><span><b>", signal_bars(n.rssi))?;
            escape(out, &n.ssid)?;
            let kind = match n.kind {
                Kind::Open => w.kinds[0],
                Kind::Password => w.kinds[1],
                Kind::Unsupported => w.kinds[2],
            };
            write!(out, "</b><small>{} \u{b7} ", signal_word(w, n.rssi))?;
            if saved {
                out.write_str(w.saved_network)?;
                if info.network == Some(n.ssid.as_str()) {
                    write!(out, " \u{b7} <em>{}</em>", w.connected)?;
                }
            } else {
                out.write_str(kind)?;
            }
            out.write_str(if folds { "</small></span></summary>" } else { "</small></span>" })?;
            if joinable {
                write!(
                    out,
                    "<form class=\"a\" method=\"post\" action=\"{}\"><input type=\"hidden\" name=\"ssid\" value=\"",
                    Page::Wifi.path()
                )?;
                escape(out, &n.ssid)?;
                out.write_str("\">")?;
                if folds {
                    write!(
                        out,
                        "<label>{}<input type=\"password\" name=\"pass\" minlength=\"8\" maxlength=\"63\" required autocomplete=\"new-password\"></label>",
                        w.password
                    )?;
                }
                // The button carries the action, so no hidden field for it.
                write!(out, "<button name=\"action\" value=\"add\">{}</button></form>", w.add)?;
            }
            out.write_str(if folds { "</details></li>" } else { "</div></li>" })?;
        }
        out.write_str("</ul>")?;
    }
    out.write_str("</section>")
}

fn weather(out: &mut impl Write, w: &Words, s: &Settings) -> fmt::Result {
    form_start(out, Page::Weather)?;
    out.write_str("<section>")?;
    password_input(out, w.owm_key, "owm_key", 64, "off")?;
    secret_status(out, w, !s.owm_key.is_empty(), "clear_owm_key")?;

    write!(out, "</section><section><fieldset><legend>{}</legend><div class=\"g\">", w.location)?;
    let (fixed, city, lat, lon) = match &s.location {
        Location::Auto => (false, "", None, None),
        Location::Fixed { city, latitude, longitude } => {
            (true, city.as_str(), Some(*latitude), Some(*longitude))
        }
    };
    radio(out, "loc", "auto", w.auto, !fixed)?;
    radio(out, "loc", "fixed", w.fixed, fixed)?;
    // The style hides the fields of `x` while "automatic" is chosen.
    write!(out, "</div></fieldset><p class=\"h\">{}</p><div class=\"x\">", w.auto_hint)?;
    text_input(out, w.city, "city", city, 32, "")?;
    out.write_str("<div class=\"r\">")?;
    decimal_input(out, w.latitude, "lat", lat)?;
    decimal_input(out, w.longitude, "lon", lon)?;
    out.write_str("</div></div></section>")?;
    form_end(out, w)
}

fn display(out: &mut impl Write, w: &Words, s: &Settings) -> fmt::Result {
    form_start(out, Page::Display)?;
    out.write_str("<section>")?;
    select(out, w.display_language, "lang")?;
    option(out, "en", lang_name(Lang::En), s.lang == Lang::En)?;
    option(out, "de", lang_name(Lang::De), s.lang == Lang::De)?;
    write!(out, "</select></label><p class=\"h\">{}</p></section><section>", w.display_language_hint)?;
    let known = TIMEZONES.iter().position(|(_, rule)| *rule == s.timezone.as_str());
    select(out, w.timezone, "tz")?;
    for (i, (label, _)) in TIMEZONES.iter().enumerate() {
        write!(
            out,
            "<option value=\"{i}\"{}>{label}</option>",
            if known == Some(i) { " selected" } else { "" }
        )?;
    }
    option(out, "custom", w.custom, known.is_none())?;
    out.write_str("</select></label>")?;
    text_input(out, w.custom_rule, "tz_custom", if known.is_none() { &s.timezone } else { "" }, 64, "")?;
    out.write_str("</section><section><div class=\"r\">")?;
    number_input(out, w.brightness, "bright", s.brightness, 5, 100)?;
    number_input(out, w.night_brightness, "night_bright", s.night_brightness, 0, 100)?;
    out.write_str("</div></section>")?;
    form_end(out, w)
}

fn alarm(out: &mut impl Write, w: &Words, s: &Settings) -> fmt::Result {
    form_start(out, Page::Alarm)?;
    out.write_str("<section>")?;
    decimal_input(out, w.offset, "offset", Some(s.temp_offset))?;
    write!(out, "<p class=\"h\">{}</p></section><section>", w.offset_hint)?;
    checkbox(out, w.buzzer, "buzzer", s.buzzer)?;
    checkbox(out, w.click, "click", s.touch_click)?;
    out.write_str("<div class=\"r\">")?;
    number_input(out, w.quiet_from, "quiet_from", s.quiet_from, 0, 23)?;
    number_input(out, w.quiet_to, "quiet_to", s.quiet_to, 0, 23)?;
    out.write_str("</div></section>")?;
    form_end(out, w)
}

fn history(out: &mut impl Write, w: &Words, s: &Settings) -> fmt::Result {
    form_start(out, Page::History)?;
    out.write_str("<section>")?;
    text_input(out, w.url, "influx_url", &s.influx.url, 96, "")?;
    text_input(out, w.org, "influx_org", &s.influx.org, 32, "")?;
    text_input(out, w.bucket, "influx_bucket", &s.influx.bucket, 32, "")?;
    out.write_str("</section><section>")?;
    password_input(out, w.token, "influx_token", 128, "off")?;
    write!(out, "<p class=\"h\">{}</p>", w.history_hint)?;
    secret_status(out, w, !s.influx.token.is_empty(), "clear_influx_token")?;
    out.write_str("</section>")?;
    form_end(out, w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::form::{LoginForm, apply, parse_login};
    use crate::nearby::MAX_NEARBY;
    use crate::settings::{Influx, Network};
    use crate::time::TzRule;
    use heapless::String;
    use std::collections::BTreeSet;
    use std::string::String as Text;
    use std::vec::Vec;

    fn s<const N: usize>(v: &str) -> String<N> {
        String::try_from(v).unwrap()
    }

    const INFO: PageInfo<'static> = PageInfo {
        version: "1.2.3",
        address: "192.168.1.20",
        network: None,
        signal: None,
        notice: None,
        scan: None,
        room: None,
    };

    fn with(notice: Notice) -> PageInfo<'static> {
        PageInfo { notice: Some(notice), ..INFO }
    }

    fn net(ssid: &str, pw: &str) -> Network {
        Network { ssid: s(ssid), password: s(pw) }
    }

    fn filled() -> Settings {
        let mut st = Settings::default();
        for (ssid, pw) in
            [("Home WiFi", "hunter2hunter2"), ("Office", "office-secret"), ("Caf\u{e9} & Bar", "")]
        {
            st.networks.push(net(ssid, pw)).unwrap();
        }
        st.owm_key = s("0123456789abcdef0123456789abcdef");
        st.location = Location::Fixed { city: s("Berlin"), latitude: 52.52, longitude: 13.40 };
        st.lang = Lang::De;
        st.timezone = s("<-03>3");
        st.brightness = 55;
        st.night_brightness = 0;
        st.temp_offset = 3.5;
        st.buzzer = false;
        st.quiet_from = 23;
        st.quiet_to = 6;
        st.influx = Influx {
            url: s("http://192.168.178.99:8086"),
            org: s("home"),
            bucket: s("air-quality"),
            token: s("INFLUX-TOKEN-xyz=="),
        };
        st
    }

    /// Twenty networks with the longest names and passwords, and every other
    /// field at its maximum.
    fn maximal() -> Settings {
        let mut st = filled();
        st.networks.clear();
        for i in 0..MAX_NETWORKS {
            st.networks
                .push(net(
                    &std::format!("{i:02}{}", "S".repeat(30)),
                    &std::format!("{i:02}{}", "p".repeat(61)),
                ))
                .unwrap();
        }
        st.owm_key = s(&"k".repeat(64));
        st.location = Location::Fixed { city: s(&"c".repeat(32)), latitude: -12.3456, longitude: 123.4567 };
        st.timezone = s("<+0330>-3:30<+0430>,M3.5.0/0,M9.3.0/0");
        st.influx = Influx {
            url: s(&std::format!("http://{}:65535", "h".repeat(63))),
            org: s(&"o".repeat(32)),
            bucket: s(&"b".repeat(32)),
            token: s(&"t".repeat(128)),
        };
        st
    }

    /// Renders into a buffer of exactly the size the firmware has.
    fn render(page: Page, lang: Lang, st: &Settings, info: &PageInfo<'_>) -> Text {
        let mut out: String<12288> = String::new();
        write_page(&mut out, page, lang, st, info).expect("page fits 12 KiB");
        Text::from(out.as_str())
    }

    fn page(page: Page, st: &Settings) -> Text {
        render(page, Lang::En, st, &INFO)
    }

    const LANGS: [Lang; 2] = [Lang::En, Lang::De];

    #[test]
    fn every_timezone_rule_parses() {
        for (label, rule) in TIMEZONES {
            assert!(TzRule::parse(rule).is_ok(), "{label}: {rule}");
        }
        assert_eq!(TIMEZONES[0], ("Europe/Berlin", TIMEZONE_GERMANY));
        let labels: BTreeSet<_> = TIMEZONES.iter().map(|z| z.0).collect();
        let rules: BTreeSet<_> = TIMEZONES.iter().map(|z| z.1).collect();
        assert_eq!((labels.len(), rules.len()), (TIMEZONES.len(), TIMEZONES.len()));
        for needed in [
            "Europe/London",
            "Europe/Helsinki",
            "Europe/Moscow",
            "America/New_York",
            "America/Chicago",
            "America/Denver",
            "America/Los_Angeles",
            "America/Sao_Paulo",
            "Asia/Dubai",
            "Asia/Kolkata",
            "Asia/Singapore",
            "Asia/Shanghai",
            "Asia/Tokyo",
            "Australia/Sydney",
            "Pacific/Auckland",
            "UTC",
        ] {
            assert!(labels.contains(needed), "{needed}");
        }
    }

    #[test]
    fn escape_neutralises_markup() {
        let mut out = Text::new();
        escape(&mut out, "\"><script>alert('x&y')</script>").unwrap();
        assert_eq!(out, "&quot;&gt;&lt;script&gt;alert(&#39;x&amp;y&#39;)&lt;/script&gt;");
        let mut out = Text::new();
        escape(&mut out, "plain \u{e4}\u{f6}\u{fc} text").unwrap();
        assert_eq!(out, "plain \u{e4}\u{f6}\u{fc} text");
        let mut out = Text::new();
        escape(&mut out, "").unwrap();
        assert_eq!(out, "");
        // A full buffer is reported, not truncated silently.
        let mut tiny: String<4> = String::new();
        assert!(escape(&mut tiny, "<<<<").is_err());
    }

    // --- routing and language ------------------------------------------------------------------

    #[test]
    fn paths_map_to_pages() {
        for (path, page) in [
            ("/", Page::Home),
            ("/wifi", Page::Wifi),
            ("/weather", Page::Weather),
            ("/display", Page::Display),
            ("/alarm", Page::Alarm),
            ("/history", Page::History),
            // Query strings are ignored, a trailing slash is tolerated.
            ("/?saved=1", Page::Home),
            ("/wifi?x=1&y=2", Page::Wifi),
            ("/wifi/", Page::Wifi),
            ("/weather/?a", Page::Weather),
            ("/history?", Page::History),
            ("/?/wifi", Page::Home),
        ] {
            assert_eq!(Page::from_path(path), Some(page), "{path}");
        }
        for bad in [
            "",
            "wifi",
            "//",
            "/wifi//",
            "/WiFi",
            "/wifi.html",
            "/wifi/x",
            "/wifi?/",
            "/index.html",
            "/generate_204",
            "/hotspot-detect.html",
            "/ wifi",
            "/wifi ",
            "/\u{e4}",
        ] {
            let expected = if bad == "/wifi?/" { Some(Page::Wifi) } else { None };
            assert_eq!(Page::from_path(bad), expected, "{bad:?}");
        }
    }

    #[test]
    fn page_paths_round_trip() {
        assert_eq!(Page::ALL.len(), 6);
        let mut seen = BTreeSet::new();
        for p in Page::ALL {
            assert_eq!(Page::from_path(p.path()), Some(p));
            assert!(seen.insert(p.path()));
            assert!(p.path().starts_with('/'));
        }
        assert_eq!(Page::ALL[0], Page::Home);
        for (i, p) in Page::ALL.into_iter().enumerate() {
            assert_eq!(p as usize, i, "the discriminant indexes the word tables");
        }
    }

    #[test]
    fn the_page_language_follows_the_browser() {
        let lang = |h: &str| page_lang(Some(h));
        // Real headers.
        assert_eq!(lang("de-DE,de;q=0.9,en;q=0.8"), Lang::De);
        assert_eq!(lang("en-US,en;q=0.9,de;q=0.8"), Lang::En);
        assert_eq!(lang("fr"), Lang::En);
        assert_eq!(lang("*"), Lang::En);
        assert_eq!(lang(""), Lang::En);
        assert_eq!(page_lang(None), Lang::En);
        // The highest q wins; equal weights keep the order.
        assert_eq!(lang("en;q=0.5,de;q=0.9"), Lang::De);
        assert_eq!(lang("de;q=0.5,en;q=0.9"), Lang::En);
        assert_eq!(lang("de,en"), Lang::De);
        assert_eq!(lang("en,de"), Lang::En);
        assert_eq!(lang("fr;q=0.9, de;q=0.9, en;q=0.9"), Lang::En);
        assert_eq!(lang("fr;q=0.8, de;q=0.9"), Lang::De);
        // Spelling: case, spaces, regions and look-alikes.
        assert_eq!(lang("DE"), Lang::De);
        assert_eq!(lang("de-AT"), Lang::De);
        assert_eq!(lang("de-CH, fr;q=0.5"), Lang::De);
        assert_eq!(lang(" de ; q = 0.7 , en;q=0.2"), Lang::De);
        assert_eq!(lang("de;Q=0.7,en;q=0.8"), Lang::En);
        assert_eq!(lang("deu"), Lang::En);
        assert_eq!(lang("dev"), Lang::En);
        assert_eq!(lang("nds,de;q=0.5"), Lang::En);
        // q=0 means "not acceptable"; bad weights count as 0.
        assert_eq!(lang("en;q=0,de;q=0.1"), Lang::De);
        assert_eq!(lang("de;q=0,en;q=0.1"), Lang::En);
        assert_eq!(lang("de;q=abc,en;q=0.1"), Lang::En);
        assert_eq!(lang("de;q=1.5,fr;q=0.2"), Lang::En);
        assert_eq!(lang("de;q=0.1234,fr;q=0.2"), Lang::En);
        assert_eq!(lang("de;q=1.000,fr;q=0.2"), Lang::De);
        assert_eq!(lang("fr;q=1,de;q=0.999"), Lang::En);
        // Junk does not panic and falls back to English.
        for junk in [",,,", ";;;", "q=1", ";q=1", "de;q", "de;=", "\u{e4}\u{f6}", "-", "de-", ";q=0.5,,de"] {
            let _ = lang(junk);
        }
        assert_eq!(lang(",,,"), Lang::En);
        assert_eq!(lang("de-"), Lang::De);
    }

    // --- every page ----------------------------------------------------------------------------

    #[test]
    fn every_page_has_navigation_title_and_footer() {
        for lang in LANGS {
            for p in Page::ALL {
                let html = render(p, lang, &filled(), &INFO);
                assert!(html.starts_with("<!doctype html><html lang=\""), "{p:?}");
                assert!(html.contains("name=\"viewport\""));
                assert!(!html.contains("<script"));
                assert!(html.ends_with("</footer></body></html>"));
                // Navigation lists every page once; only the current one is marked.
                let nav = &html[html.find("<nav>").unwrap()..html.find("</nav>").unwrap()];
                for q in Page::ALL {
                    assert_eq!(nav.matches(&std::format!("href=\"{}\"", q.path())).count(), 1, "{q:?}");
                }
                assert_eq!(nav.matches("aria-current=\"page\"").count(), 1);
                let marked = tags(nav, "<a ").find(|a| a.contains("aria-current")).unwrap();
                assert_eq!(attr(&marked, "href").unwrap(), p.path());
                // One heading, also in the <title>; footer with version and address.
                assert_eq!(html.matches("<h1>").count(), 1);
                let h1 = &html[html.find("<h1>").unwrap() + 4..html.find("</h1>").unwrap()];
                assert!(html.contains(&std::format!("<title>{h1} - ")), "{h1}");
                assert!(html.contains("1.2.3") && html.contains("192.168.1.20"));
                // No page has more than the forms it needs (Home none), plus the log-out button.
                let forms = html.matches("<form ").count() - html.matches("<form class=\"lo\"").count();
                assert_eq!(forms == 0, p == Page::Home, "{p:?}");
                assert_eq!(html.matches("<form class=\"lo\"").count(), 1, "{p:?}");
            }
        }
    }

    #[test]
    fn the_language_is_the_browsers_not_the_setting() {
        let de_setting = Settings { lang: Lang::De, ..Settings::default() };
        let en_setting = Settings { lang: Lang::En, ..Settings::default() };
        let en = render(Page::Display, Lang::En, &de_setting, &INFO);
        assert!(en.contains("<html lang=\"en\">") && en.contains("Brightness by day"), "{en}");
        assert!(!en.contains("Helligkeit"));
        let de = render(Page::Display, Lang::De, &en_setting, &INFO);
        assert!(
            de.contains("<html lang=\"de\">") && de.contains("Helligkeit tags") && !de.contains("Brightness")
        );
        // The setting itself is what the select shows.
        assert!(en.contains("<option value=\"de\" selected>Deutsch</option>"));
        assert!(de.contains("<option value=\"en\" selected>English</option>"));
        // Titles and navigation are translated on every page.
        for p in Page::ALL {
            assert_ne!(tags(&render(p, Lang::En, &en_setting, &INFO), "<a ").count(), 0, "{p:?} has links");
        }
        let home = render(Page::Home, Lang::De, &en_setting, &INFO);
        assert!(home.contains("<h1>Einstellungen</h1>") && home.contains(">WLAN</a>"));
        let home = render(Page::Home, Lang::En, &de_setting, &INFO);
        assert!(home.contains("<h1>Settings</h1>") && home.contains(">WiFi</a>"));
        assert!(page(Page::Alarm, &en_setting).contains("<h1>Sensor &amp; alarm</h1>"));
        assert!(render(Page::Alarm, Lang::De, &en_setting, &INFO).contains("<h1>Sensor &amp; Alarm</h1>"));
    }

    #[test]
    fn notices_appear_at_the_top() {
        let st = Settings::default();
        assert!(!page(Page::Home, &st).contains("class=\"n "));
        for p in Page::ALL {
            let en = render(p, Lang::En, &st, &with(Notice::Saved));
            assert!(en.contains("<p class=\"n ok\" role=\"status\">Saved."), "{p:?}");
            let de = render(p, Lang::De, &st, &with(Notice::Saved));
            assert!(de.contains("<p class=\"n ok\" role=\"status\">Gespeichert."));
            // Between the heading and the content.
            assert!(en.find("</h1>").unwrap() < en.find("class=\"n ok\"").unwrap());
        }
        let full = render(Page::Wifi, Lang::En, &st, &with(Notice::NetworksFull));
        assert!(full.contains("role=\"alert\">At most 20 networks can be saved."), "{full}");
        let full = render(Page::Wifi, Lang::De, &st, &with(Notice::NetworksFull));
        assert!(full.contains("Es k\u{f6}nnen h\u{f6}chstens 20 Netze gespeichert werden."));
    }

    #[test]
    fn an_error_names_the_field_and_the_problem_in_the_page_language() {
        let e = |field, problem| with(Notice::Error(FieldError { field, problem }));
        let en =
            render(Page::Weather, Lang::En, &Settings::default(), &e(Field::Latitude, Problem::OutOfRange));
        assert!(en.contains("role=\"alert\"><b>Not saved:</b> Latitude is out of range"), "{en}");
        let en = render(Page::Wifi, Lang::En, &Settings::default(), &e(Field::Ssid, Problem::Invalid));
        assert!(en.contains("Not saved:</b> Name (SSID) is not valid"));
        let en = render(Page::Wifi, Lang::En, &Settings::default(), &e(Field::Ssid, Problem::Full));
        assert!(en.contains("Name (SSID) cannot be added: the list is full"));
        let de =
            render(Page::History, Lang::De, &Settings::default(), &e(Field::InfluxUrl, Problem::Required));
        assert!(de.contains("Nicht gespeichert:</b> URL (http://host:8086) ist erforderlich"));
        let de = render(Page::Display, Lang::De, &Settings::default(), &e(Field::Lang, Problem::Invalid));
        assert!(de.contains("Nicht gespeichert:</b> Sprache der Anzeige ist ung\u{fc}ltig"));
        let token =
            render(Page::History, Lang::En, &Settings::default(), &e(Field::InfluxToken, Problem::TooLong));
        assert!(token.contains("Token is too long"));
        let new_host = render(
            Page::History,
            Lang::En,
            &Settings::default(),
            &e(Field::InfluxToken, Problem::TokenForNewHost),
        );
        assert!(new_host.contains("Not saved:</b> Token must be entered for the new server"), "{new_host}");
        let new_host = render(
            Page::History,
            Lang::De,
            &Settings::default(),
            &e(Field::InfluxToken, Problem::TokenForNewHost),
        );
        assert!(new_host.contains("Token muss f\u{fc}r den neuen Server eingegeben werden"), "{new_host}");
        // Every field and problem has words, in both languages.
        let fields = [
            Field::Ssid,
            Field::Password,
            Field::OwmKey,
            Field::Location,
            Field::City,
            Field::Latitude,
            Field::Longitude,
            Field::Lang,
            Field::Timezone,
            Field::Brightness,
            Field::NightBrightness,
            Field::TempOffset,
            Field::QuietFrom,
            Field::QuietTo,
            Field::InfluxUrl,
            Field::InfluxOrg,
            Field::InfluxBucket,
            Field::InfluxToken,
            Field::Request,
        ];
        let problems = [
            Problem::Required,
            Problem::TooLong,
            Problem::NotANumber,
            Problem::OutOfRange,
            Problem::Full,
            Problem::Invalid,
            Problem::TokenForNewHost,
        ];
        for lang in LANGS {
            for f in fields {
                for p in problems {
                    let html = render(Page::Alarm, lang, &Settings::default(), &e(f, p));
                    let alert = &html[html.find("role=\"alert\">").unwrap()..];
                    let alert = &alert[..alert.find("</p>").unwrap()];
                    assert!(alert.len() > 30, "{alert}");
                }
            }
        }
        // The form still shows the current values next to the message.
        let with_error = render(Page::Display, Lang::En, &filled(), &e(Field::Brightness, Problem::Invalid));
        assert!(with_error.contains("value=\"55\""));
    }

    #[test]
    fn the_home_page_summarises_every_area() {
        let st = filled();
        let info = PageInfo { network: Some("Home WiFi"), signal: Some(-60), ..INFO };
        let en = render(Page::Home, Lang::En, &st, &info);
        // Every area is a link card to its page.
        for p in &Page::ALL[1..] {
            assert_eq!(en.matches(&std::format!("class=\"k\" href=\"{}\"", p.path())).count(), 1, "{p:?}");
        }
        assert!(en.contains("Connected to <b>Home WiFi</b>, good"), "{en}");
        assert!(en.contains("Saved: 3 saved networks"));
        assert!(en.contains("API key: set") && en.contains("Location: Berlin"));
        assert!(en.contains("Display language: Deutsch") && en.contains("Time zone: America/Sao_Paulo"));
        assert!(en.contains("55 % day, 0 % night"));
        assert!(en.contains("Temperature offset: 3.5 \u{b0}C") && en.contains("Buzzer: off"));
        assert!(en.contains("Quiet hours: 23:00 - 06:00"));
        assert!(en.contains("History: on"));
        let de = render(Page::Home, Lang::De, &st, &info);
        assert!(
            de.contains("Verbunden mit <b>Home WiFi</b>, gut")
                && de.contains("Gespeichert: 3 gespeicherte Netze")
        );
        assert!(de.contains("API-Schl\u{fc}ssel: gesetzt") && de.contains("Verlauf: an"));
        assert!(de.contains("55 % tags, 0 % nachts") && de.contains("Summer: aus"));

        // Defaults and the other branches.
        let st = Settings { quiet_to: 22, ..Settings::default() };
        let html = page(Page::Home, &st);
        assert!(html.contains("Not connected") && html.contains("Saved: 0 saved networks"));
        assert!(html.contains("API key: not set") && html.contains("Location: Automatic"));
        assert!(html.contains("Time zone: Europe/Berlin") && html.contains("Quiet hours: none"));
        assert!(html.contains("History: off") && html.contains("Buzzer: on"));
        let one =
            Settings { networks: heapless::Vec::from_slice(&[net("A", "")]).unwrap(), ..Settings::default() };
        assert!(page(Page::Home, &one).contains("Saved: 1 saved network<"));
        let odd = Settings { timezone: s("CET-1"), ..Settings::default() };
        assert!(page(Page::Home, &odd).contains("Time zone: CET-1"));
        // Signal words, strong to weak.
        for (dbm, word) in [
            (-30, "excellent"),
            (-55, "excellent"),
            (-56, "good"),
            (-67, "good"),
            (-68, "fair"),
            (-75, "fair"),
            (-76, "weak"),
            (-100, "weak"),
        ] {
            let info = PageInfo { network: Some("N"), signal: Some(dbm), ..INFO };
            let html = render(Page::Home, Lang::En, &Settings::default(), &info);
            assert!(html.contains(&std::format!("<b>N</b>, {word}</p>")), "{dbm}: {word}");
        }
        let no_signal = PageInfo { network: Some("N"), ..INFO };
        assert!(render(Page::Home, Lang::En, &Settings::default(), &no_signal).contains("<b>N</b></p>"));
    }

    #[test]
    fn the_wifi_page_lists_networks_with_a_remove_button_each() {
        let st = filled();
        let info = PageInfo { network: Some("Office"), ..INFO };
        let html = render(Page::Wifi, Lang::En, &st, &info);
        assert_eq!(html.matches("<li>").count(), 3);
        assert!(html.contains("<b>Home WiFi</b><small>password set</small>"), "{html}");
        assert!(html.contains("<b>Office</b><small>password set \u{b7} <em>connected</em></small>"));
        assert!(html.contains("<b>Caf\u{e9} &amp; Bar</b><small>open network</small>"));
        assert_eq!(html.matches("<em>").count(), 1, "only the connected network is marked");
        assert!(html.contains("strongest saved network"));
        // Each remove button is its own form with the index of its row.
        let all = forms(&html);
        let removes: Vec<_> =
            all.iter().filter(|f| f.fields.iter().any(|(k, v)| k == "action" && v == "remove")).collect();
        assert_eq!(removes.len(), 3);
        for (i, f) in removes.iter().enumerate() {
            assert_eq!(f.action, "/wifi");
            assert_eq!(f.fields, [("index".into(), std::format!("{i}")), ("action".into(), "remove".into())]);
        }
        // The add form has an SSID, a password and the add action.
        let add = all.last().unwrap();
        assert_eq!(add.action, "/wifi");
        let names: Vec<_> = add.fields.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(names, ["action", "ssid", "pass"]);
        assert!(html.contains("Add network") && html.contains("open network. Adding a name"));
        let empty = page(Page::Wifi, &Settings::default());
        assert!(empty.contains("No network saved yet.") && !empty.contains("<ul"));
        assert_eq!(forms(&empty).len(), 1);
        let de = render(Page::Wifi, Lang::De, &st, &info);
        assert!(de.contains("Entfernen") && de.contains("verbunden") && de.contains("Netz hinzuf\u{fc}gen"));
    }

    #[test]
    fn a_full_list_has_no_add_form() {
        let st = maximal();
        for lang in LANGS {
            let html = render(Page::Wifi, lang, &st, &INFO);
            assert_eq!(html.matches("<li>").count(), MAX_NETWORKS);
            assert_eq!(forms(&html).len(), MAX_NETWORKS, "only the remove forms");
            assert!(!html.contains("name=\"ssid\""));
            assert!(html.contains("20"), "{lang:?}");
        }
        let mut one_less = maximal();
        one_less.networks.pop();
        let html = page(Page::Wifi, &one_less);
        assert_eq!(forms(&html).len(), MAX_NETWORKS, "19 remove forms and the add form");
        assert!(html.contains("name=\"ssid\""));
    }

    // --- networks nearby -----------------------------------------------------------------------

    fn near(ssid: &str, rssi: i8, kind: Kind) -> Nearby {
        Nearby { ssid: s(ssid), rssi, kind }
    }

    fn scanned(list: &[Nearby], age_secs: Option<u32>) -> PageInfo<'_> {
        PageInfo { scan: Some(ScanView { list, age_secs, failed: false }), ..INFO }
    }

    #[test]
    fn nearby_networks_are_listed_with_the_way_to_add_each() {
        let st = filled();
        let list = [
            near("Hotel Open", -50, Kind::Open),
            near("Neighbour", -62, Kind::Password),
            near("Home WiFi", -70, Kind::Password),
            near("Campus", -80, Kind::Unsupported),
        ];
        let info = PageInfo { network: Some("Home WiFi"), ..scanned(&list, Some(12)) };
        let html = render(Page::Wifi, Lang::En, &st, &info);
        assert!(html.contains("<h2>Networks nearby</h2>") && html.contains("Searched 12 s ago"), "{html}");
        let nearby_part = &html[html.find("Networks nearby").unwrap()..html.find("Add network").unwrap()];
        assert_eq!(nearby_part.matches("<li>").count(), 4);
        assert!(nearby_part.contains("<b>Hotel Open</b><small>excellent \u{b7} open</small>"));
        assert!(nearby_part.contains("<b>Neighbour</b><small>good \u{b7} password needed</small>"));
        assert!(nearby_part.contains("<b>Campus</b><small>weak \u{b7} cannot be joined</small>"));
        assert!(
            nearby_part
                .contains("<b>Home WiFi</b><small>fair \u{b7} saved \u{b7} <em>connected</em></small>")
        );
        // Forms: saved (3) + scan + open + password + manual; none for the saved or unsupported entry.
        let all = forms(&html);
        let adds: Vec<_> = all[3..].iter().map(|f| f.names().into_iter().collect::<Vec<_>>()).collect();
        assert_eq!(adds.len(), 4);
        assert_eq!(adds[0], ["action"], "search again");
        assert_eq!(adds[1], ["action", "ssid"], "open: one button");
        assert_eq!(adds[2], ["action", "pass", "ssid"], "password: a field and the button");
        assert_eq!(adds[3], ["action", "pass", "ssid"], "manual entry stays");
        assert!(all.iter().all(|f| f.action == "/wifi"));
        // Each form does what its row says.
        let got = apply(Page::Wifi, &st, all[4].body().as_bytes()).unwrap();
        assert_eq!(got.settings.networks.last().unwrap(), &net("Hotel Open", ""));
        let typed = all[5].body().replace("pass=", "pass=neighbour-pw");
        let got = apply(Page::Wifi, &st, typed.as_bytes()).unwrap();
        assert_eq!(got.settings.networks.last().unwrap(), &net("Neighbour", "neighbour-pw"));
        let again = apply(Page::Wifi, &st, all[3].body().as_bytes()).unwrap();
        assert!(again.scan && !again.wifi_changed && again.settings == st);
        assert!(html.contains("type=\"password\" name=\"pass\"") && html.contains(" required"));
    }

    #[test]
    fn the_password_of_a_nearby_network_is_required_and_hidden() {
        let list = [near("Neighbour", -62, Kind::Password)];
        let html = render(Page::Wifi, Lang::En, &Settings::default(), &scanned(&list, Some(1)));
        let field = tags(&html, "<input type=\"password\" name=\"pass\" minlength=\"8\" maxlength=\"63\"")
            .next()
            .unwrap();
        assert!(field.contains(" required") && !field.contains("value="), "{field}");
    }

    #[test]
    fn the_list_says_when_it_is_searching_old_or_empty() {
        let none = render(Page::Wifi, Lang::En, &Settings::default(), &scanned(&[], None));
        assert!(none.contains("Searching\u{2026}") && !none.contains("No networks found"));
        assert!(none.contains("Search again") && !none.contains("<ul"));
        let empty = render(Page::Wifi, Lang::En, &Settings::default(), &scanned(&[], Some(3)));
        assert!(empty.contains("No networks found.") && empty.contains("Searched 3 s ago"));
        let old = render(Page::Wifi, Lang::En, &Settings::default(), &scanned(&[], Some(125)));
        assert!(old.contains("Searched 2 min ago"));
        let de = render(Page::Wifi, Lang::De, &Settings::default(), &scanned(&[], Some(7)));
        assert!(
            de.contains("WLANs in der N\u{e4}he")
                && de.contains("Vor 7 s gesucht")
                && de.contains("Neu suchen")
        );
        // Without scan data (nothing to show) the section is not there.
        let plain = page(Page::Wifi, &Settings::default());
        assert!(!plain.contains("Networks nearby") && !plain.contains("Search again"));
        // Other pages never list networks.
        let list = [near("X", -50, Kind::Open)];
        for p in [Page::Home, Page::Weather, Page::Display, Page::Alarm, Page::History] {
            let html = render(p, Lang::En, &filled(), &scanned(&list, Some(1)));
            assert!(!html.contains("Networks nearby"), "{p:?}");
        }
    }

    #[test]
    fn a_full_list_has_no_nearby_section_and_no_add_form() {
        let list = [near("Hotel", -50, Kind::Open)];
        let html = render(Page::Wifi, Lang::En, &maximal(), &scanned(&list, Some(1)));
        assert!(!html.contains("Hotel") && !html.contains("Search again"));
        assert_eq!(forms(&html).len(), MAX_NETWORKS);
    }

    /// Names of 32 bytes made of the characters with the longest escapes. Never a
    /// name made by [`worst_saved`] (those have no `&` or `<`).
    fn hostile_name(i: usize) -> Text {
        let pick = |n: usize| ['"', '&', '<'][n % 3];
        let i = i + 1;
        let mut name: Text = "\"".repeat(29);
        name.extend([pick(i), pick(i / 3), pick(i / 9)]);
        name
    }

    #[test]
    fn a_hostile_name_never_appears_unescaped() {
        let evil = "\"><script>alert(1)</script>'&";
        let list = [near(evil, -40, Kind::Open), near(&evil.replace("1", "2"), -41, Kind::Password)];
        for lang in LANGS {
            let html = render(Page::Wifi, lang, &Settings::default(), &scanned(&list, Some(1)));
            assert!(!html.contains("<script"), "{html}");
            assert!(!html.contains("alert(1)</script>"));
            // The browser reads the name back exactly: the hidden value is the name.
            let hidden: Vec<_> = tags(&html, "<input type=\"hidden\" name=\"ssid\"")
                .map(|t| attr(&t, "value").unwrap())
                .collect();
            assert_eq!(hidden, [evil, evil.replace("1", "2").as_str()]);
            // Posting the open entry back saves exactly that name.
            let all = forms(&html);
            let got = apply(Page::Wifi, &Settings::default(), all[1].body().as_bytes()).unwrap();
            assert_eq!(got.settings.networks[0].ssid.as_str(), evil);
        }
    }

    /// The firmware's page buffer (`PAGE_MAX` in `firmware/src/web.rs`).
    const PAGE_MAX: usize = 12 * 1024;

    /// 19 saved networks (one more and the list is full: no forms), 32 bytes of
    /// `"` each, only the last five characters tell them apart.
    fn worst_saved() -> Settings {
        let mut st = maximal();
        st.networks.clear();
        for i in 0..MAX_NETWORKS - 1 {
            let tail: Text = (0..5).map(|bit| if i >> bit & 1 == 1 { '\'' } else { '"' }).collect();
            let ssid = std::format!("{}{tail}", "\"".repeat(27));
            st.networks.push(Network { ssid: s(&ssid), password: s(&"p".repeat(63)) }).unwrap();
        }
        assert_eq!(st.networks.len(), 19);
        st
    }

    /// The longest notice the WiFi page can carry, in `lang`.
    fn longest_notice(lang: Lang) -> Notice {
        let w = words(lang);
        let fields = [
            Field::Ssid,
            Field::Password,
            Field::OwmKey,
            Field::Location,
            Field::City,
            Field::Latitude,
            Field::Longitude,
            Field::Lang,
            Field::Timezone,
            Field::Brightness,
            Field::NightBrightness,
            Field::TempOffset,
            Field::QuietFrom,
            Field::QuietTo,
            Field::InfluxUrl,
            Field::InfluxOrg,
            Field::InfluxBucket,
            Field::InfluxToken,
            Field::Request,
        ];
        let problems = [
            Problem::Required,
            Problem::TooLong,
            Problem::NotANumber,
            Problem::OutOfRange,
            Problem::Full,
            Problem::Invalid,
            Problem::TokenForNewHost,
        ];
        let mut all = std::vec![Notice::Saved, Notice::NetworksFull];
        for field in fields {
            all.extend(problems.map(|problem| Notice::Error(FieldError { field, problem })));
        }
        all.into_iter()
            .max_by_key(|n| {
                let mut out: String<1024> = String::new();
                notice(&mut out, w, Some(*n)).unwrap();
                out.len()
            })
            .unwrap()
    }

    /// The page with everything at its worst: returns what the firmware's
    /// strategy ([`write_page_fitting`]) made and how many nearby rows it kept.
    fn worst_page(lang: Lang, list: &[Nearby]) -> (String<PAGE_MAX>, usize) {
        let address = "http://255.255.255.255/";
        let connected = worst_saved().networks[7].ssid.clone();
        let info = PageInfo {
            address,
            network: Some(&connected),
            signal: Some(-70),
            notice: Some(longest_notice(lang)),
            scan: Some(ScanView { list, age_secs: Some(u32::MAX), failed: true }),
            ..INFO
        };
        let mut out: String<PAGE_MAX> = String::new();
        write_page_fitting(&mut out, Page::Wifi, lang, &worst_saved(), &info).expect("a page always fits");
        let rows = out.matches("<form class=\"a\"").count();
        (out, rows)
    }

    #[test]
    fn the_worst_case_page_is_complete_and_within_the_buffer() {
        let list: Vec<_> = (0..MAX_NEARBY).map(|i| near(&hostile_name(i), -40, Kind::Password)).collect();
        assert_eq!(list.len(), MAX_NEARBY);
        assert!(list.iter().all(|n| n.ssid.len() == 32));
        for lang in LANGS {
            let (out, rows) = worst_page(lang, &list);
            std::println!(
                "worst case {lang:?}: {} of {PAGE_MAX} bytes, {rows} of {MAX_NEARBY} nearby rows",
                out.len()
            );
            assert!(out.ends_with("</footer></body></html>"), "{lang:?}: cut off");
            assert!(out.contains("action=\"/logout\"") && out.contains("name=\"ssid\""), "{lang:?}");
            // Nothing is cut: every kept row is a whole <li>.
            assert_eq!(out.matches("<li>").count(), out.matches("</li>").count());
            // The unaided page may overflow; the strategy is what saves it.
            let mut plain: String<PAGE_MAX> = String::new();
            let overflowed = write_page(
                &mut plain,
                Page::Wifi,
                lang,
                &worst_saved(),
                &PageInfo {
                    scan: Some(ScanView { list: &list, age_secs: Some(u32::MAX), failed: true }),
                    ..INFO
                },
            )
            .is_err();
            let mut big = Text::new();
            let view = ScanView { list: &list, age_secs: Some(u32::MAX), failed: true };
            let all = PageInfo { scan: Some(view), ..INFO };
            write_page(&mut Limited(&mut big, usize::MAX), Page::Wifi, lang, &worst_saved(), &all).unwrap();
            std::println!("  unaided overflow: {overflowed}, every row would take {} bytes", big.len());
        }
    }

    /// A buffer that holds `N` bytes of a much bigger one, to try small limits.
    struct Limited<'a>(&'a mut Text, usize);

    impl Write for Limited<'_> {
        fn write_str(&mut self, x: &str) -> fmt::Result {
            if self.0.len() + x.len() > self.1 {
                return Err(fmt::Error);
            }
            self.0.push_str(x);
            Ok(())
        }
    }

    #[test]
    fn rows_that_do_not_fit_are_left_out_whole() {
        let list: Vec<_> = (0..MAX_NEARBY).map(|i| near(&hostile_name(i), -40, Kind::Password)).collect();
        let st = worst_saved();
        let info = |n: usize| PageInfo {
            scan: Some(ScanView { list: &list[..n], age_secs: Some(1), failed: false }),
            ..INFO
        };
        let size = |n: usize| {
            let mut out = Text::new();
            write_page(&mut Limited(&mut out, usize::MAX), Page::Wifi, Lang::En, &st, &info(n)).unwrap();
            out.len()
        };
        // Each row adds to the page, so a limit between two sizes lets exactly that many rows in.
        for n in 0..MAX_NEARBY {
            assert!(size(n) < size(n + 1));
        }
        for keep in 0..MAX_NEARBY {
            let limit = size(keep) + 1;
            let mut out = Text::new();
            assert!(
                write_page(&mut Limited(&mut out, limit), Page::Wifi, Lang::En, &st, &info(keep)).is_ok()
            );
            let mut out = Text::new();
            assert!(
                write_page(&mut Limited(&mut out, limit), Page::Wifi, Lang::En, &st, &info(keep + 1))
                    .is_err()
            );
        }
    }

    #[test]
    fn the_normal_case_shows_the_whole_list() {
        let normal: Vec<_> = (0..MAX_NEARBY)
            .map(|i| {
                near(&std::format!("Neighbour network {i:02}, quite long"), -40 - i as i8, Kind::Password)
            })
            .collect();
        for lang in LANGS {
            let info = PageInfo {
                scan: Some(ScanView { list: &normal, age_secs: Some(5), failed: false }),
                network: Some("Home WiFi"),
                ..INFO
            };
            let mut out: String<PAGE_MAX> = String::new();
            write_page(&mut out, Page::Wifi, lang, &filled(), &info).unwrap();
            assert_eq!(out.matches("<form class=\"a\"").count(), MAX_NEARBY, "{lang:?}");
            std::println!("normal case {lang:?}: {} of {PAGE_MAX} bytes", out.len());
        }
    }

    #[test]
    fn hostile_values_cannot_break_out_of_the_pages() {
        let evil = "\"><script>alert(1)</script>";
        let mut st = Settings::default();
        st.networks.push(net(evil, "")).unwrap();
        st.networks.push(net("</li><b onload=x>", "")).unwrap();
        st.location = Location::Fixed { city: s("</title><b onload=x>"), latitude: 0.0, longitude: 0.0 };
        st.timezone = s("\"><i>");
        st.influx.url = s("javascript:\"'");
        let info = PageInfo { network: Some(evil), version: "<v>", address: "\"a\"", ..INFO };
        for lang in LANGS {
            for p in Page::ALL {
                let html = render(p, lang, &st, &info);
                assert!(!html.contains("<script"), "{p:?}: {html}");
                assert!(!html.contains("<b onload"), "{p:?}");
                assert!(!html.contains("<i>"), "{p:?}");
                assert!(!html.contains("<v>") && !html.contains("\"a\""), "{p:?}");
                assert!(!html.contains("javascript:\"'"));
            }
            let wifi = render(Page::Wifi, lang, &st, &info);
            assert!(wifi.contains("<b>&quot;&gt;&lt;script&gt;alert(1)&lt;/script&gt;</b>"));
            assert!(wifi.contains("<b>&lt;/li&gt;&lt;b onload=x&gt;</b>"));
            assert_eq!(wifi.matches("<li>").count(), 2);
            let home = render(Page::Home, lang, &st, &info);
            assert!(home.contains("<b>&quot;&gt;&lt;script&gt;alert(1)&lt;/script&gt;</b>"), "{home}");
            assert!(home.contains("&lt;/title&gt;&lt;b onload=x&gt;"));
            assert!(home.contains("&quot;&gt;&lt;i&gt;"));
        }
        // The page title never contains user data, the display page shows the custom rule escaped.
        let display = page(Page::Display, &st);
        assert!(display.contains("value=\"&quot;&gt;&lt;i&gt;\""));
        assert!(page(Page::History, &st).contains("value=\"javascript:&quot;&#39;\""));
    }

    // --- secrets -------------------------------------------------------------------------------

    #[test]
    fn secrets_are_never_in_any_page() {
        let mut st = filled();
        st.networks[0].password = s("hunter2hunter2");
        for lang in LANGS {
            for display_lang in LANGS {
                for p in Page::ALL {
                    let html = render(p, lang, &Settings { lang: display_lang, ..st.clone() }, &INFO);
                    for secret in ["hunter2hunter2", "office-secret", "0123456789abcdef", "INFLUX-TOKEN"] {
                        assert!(!html.contains(secret), "{secret} leaked on {p:?}");
                    }
                    // Every password input is empty.
                    for tag in
                        tags(&html, "<input ").filter(|t| attr(t, "type").as_deref() == Some("password"))
                    {
                        assert_eq!(attr(&tag, "value").as_deref(), Some(""), "{tag}");
                    }
                }
            }
        }
        let max = maximal();
        for p in Page::ALL {
            let html = render(p, Lang::En, &max, &INFO);
            assert!(
                !html.contains(&"p".repeat(20))
                    && !html.contains(&"t".repeat(20))
                    && !html.contains(&"k".repeat(20))
            );
        }
    }

    #[test]
    fn secret_status_is_shown() {
        let en = page(Page::Weather, &filled());
        assert_eq!(en.matches("<b>set</b>").count(), 1);
        let en = page(Page::History, &filled());
        assert_eq!(en.matches("<b>set</b>").count(), 1);
        let de = render(Page::Weather, Lang::De, &filled(), &INFO);
        assert_eq!(de.matches("<b>gesetzt</b>").count(), 1);
        let empty = page(Page::Weather, &Settings::default());
        assert_eq!(empty.matches("<b>not set</b>").count(), 1);
        let empty = render(Page::History, Lang::De, &Settings::default(), &INFO);
        assert_eq!(empty.matches("<b>nicht gesetzt</b>").count(), 1);
    }

    // --- sizes ---------------------------------------------------------------------------------

    #[test]
    fn every_page_fits_12_kib_even_with_everything_at_its_maximum() {
        let mut worst_case = 0;
        let full_error =
            with(Notice::Error(FieldError { field: Field::InfluxBucket, problem: Problem::Invalid }));
        for st in [
            filled(),
            maximal(),
            Settings {
                timezone: s(&"T".repeat(64)),
                influx: Influx { url: s(&"u".repeat(96)), ..maximal().influx },
                ..maximal()
            },
            Settings::default(),
        ] {
            for lang in LANGS {
                for p in Page::ALL {
                    for info in [
                        &INFO,
                        &full_error,
                        &PageInfo { network: Some(&"N".repeat(32)), signal: Some(-70), ..INFO },
                    ] {
                        let html = render(p, lang, &st, info);
                        assert!(html.len() < 12288);
                        worst_case = worst_case.max(html.len());
                    }
                }
            }
        }
        std::println!("largest page: {worst_case} bytes");
    }

    #[test]
    fn twenty_networks_whose_names_all_need_escaping_still_fit() {
        let mut st = maximal();
        for n in &mut st.networks {
            // 32 bytes that each grow to 5 bytes: "&#39;" is the longest entity.
            // (Duplicate names are not valid settings; this is only about the size of the page.)
            n.ssid = s(&"'".repeat(32));
        }
        for lang in LANGS {
            let html = render(Page::Wifi, lang, &st, &PageInfo { network: Some(&"'".repeat(32)), ..INFO });
            std::println!("escaped worst case {lang:?}: {} bytes", html.len());
            assert!(html.len() < 12288);
        }
    }

    // --- structure -----------------------------------------------------------------------------

    #[test]
    fn the_time_zone_is_preselected_or_custom() {
        let html = page(Page::Display, &Settings::default());
        assert!(html.contains("<option value=\"0\" selected>Europe/Berlin</option>"));
        assert_eq!(html.matches(" selected>").count(), 2, "zone and language: {html}");
        assert!(html.contains("name=\"tz_custom\" maxlength=\"64\" value=\"\""));

        let html = page(Page::Display, &Settings { timezone: s("<-04>4"), ..Settings::default() });
        assert!(html.contains("<option value=\"custom\" selected>Custom</option>"));
        assert!(html.contains("name=\"tz_custom\" maxlength=\"64\" value=\"&lt;-04&gt;4\""));

        let odd = page(Page::Display, &Settings { timezone: s("CET-1"), ..Settings::default() });
        assert!(odd.contains("<option value=\"custom\" selected>") && odd.contains("value=\"CET-1\""));
        let weather = page(Page::Weather, &Settings::default());
        assert!(weather.contains("name=\"loc\" value=\"auto\" checked>"));
        assert_eq!(weather.matches(" checked>").count(), 1, "the location kind");
    }

    // --- the pages and the form agree ----------------------------------------------------------

    /// Everything between `open` and the next `>`.
    fn tags<'a>(html: &'a str, open: &'a str) -> impl Iterator<Item = Text> + 'a {
        html.match_indices(open).map(move |(i, _)| {
            let rest = &html[i..];
            Text::from(&rest[..rest.find('>').unwrap()])
        })
    }

    fn unescape(v: &str) -> Text {
        v.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&amp;", "&")
    }

    /// Value of `name="..."` inside one tag, unescaped.
    fn attr(tag: &str, name: &str) -> Option<Text> {
        let needle = std::format!(" {name}=\"");
        let start = tag.find(&needle)? + needle.len();
        let len = tag[start..].find('"')?;
        Some(unescape(&tag[start..start + len]))
    }

    fn percent(v: &str) -> Text {
        v.bytes()
            .map(
                |b| {
                    if b.is_ascii_alphanumeric() {
                        Text::from(char::from(b))
                    } else {
                        std::format!("%{b:02X}")
                    }
                },
            )
            .collect()
    }

    /// One `<form>` of a page, as a browser would submit it.
    struct Form {
        action: Text,
        /// Every named control with the selected option or the entered value,
        /// checked boxes only; a named button counts as the one clicked.
        fields: Vec<(Text, Text)>,
    }

    impl Form {
        fn body(&self) -> Text {
            self.fields.iter().map(|(k, v)| std::format!("{k}={}", percent(v))).collect::<Vec<_>>().join("&")
        }

        fn names(&self) -> BTreeSet<&str> {
            self.fields.iter().map(|f| f.0.as_str()).collect()
        }
    }

    fn forms(html: &str) -> Vec<Form> {
        let mut found = Vec::new();
        for (start, _) in html.match_indices("<form ") {
            let end = start + html[start..].find("</form>").unwrap();
            let form = &html[start..end];
            let open = &form[..form.find('>').unwrap()];
            assert_eq!(attr(open, "method").as_deref(), Some("post"), "{open}");
            // The log-out button is on every page and has its own test.
            if attr(open, "action").as_deref() == Some(LOGOUT_PATH) {
                continue;
            }
            let mut fields = Vec::new();
            // Walk the form in order so selects and inputs keep their order.
            let mut pos = 0;
            while let Some(rel) = form[pos..].find('<') {
                let at = pos + rel;
                let tag_end = at + form[at..].find('>').unwrap();
                let tag = &form[at..tag_end];
                pos = tag_end;
                if tag.starts_with("<input ") {
                    let name = attr(tag, "name").unwrap();
                    let kind = attr(tag, "type");
                    if matches!(kind.as_deref(), Some("checkbox" | "radio")) {
                        if tag.ends_with(" checked") {
                            fields.push((name, attr(tag, "value").unwrap_or_else(|| "on".into())));
                        }
                    } else {
                        fields.push((name, attr(tag, "value").unwrap_or_default()));
                    }
                } else if tag.starts_with("<select ") {
                    let name = attr(tag, "name").unwrap();
                    let close = form[tag_end..].find("</select>").unwrap() + tag_end;
                    let options: Vec<_> = tags(&form[tag_end..close], "<option ").collect();
                    let chosen = options.iter().find(|o| o.ends_with(" selected")).unwrap_or(&options[0]);
                    fields.push((name, attr(chosen, "value").unwrap()));
                    pos = close;
                } else if tag.starts_with("<button ")
                    && let Some(name) = attr(tag, "name")
                {
                    fields.push((name, attr(tag, "value").unwrap()));
                }
            }
            found.push(Form { action: attr(open, "action").unwrap(), fields });
        }
        found
    }

    fn set(names: &[&'static str]) -> BTreeSet<&'static str> {
        names.iter().copied().collect()
    }

    #[test]
    fn each_form_posts_to_its_own_page_with_exactly_its_fields() {
        let expected: [(Page, &[&str]); 4] = [
            (Page::Weather, &["owm_key", "clear_owm_key", "loc", "city", "lat", "lon"]),
            (Page::Display, &["lang", "tz", "tz_custom", "bright", "night_bright"]),
            (Page::Alarm, &["offset", "buzzer", "click", "quiet_from", "quiet_to"]),
            (
                Page::History,
                &["influx_url", "influx_org", "influx_bucket", "influx_token", "clear_influx_token"],
            ),
        ];
        // The page with all checkboxes on, so every name shows up in a submission.
        let st = Settings { buzzer: true, touch_click: true, ..filled() };
        for (p, names) in expected {
            let html = page(p, &st);
            // Names in the markup, not only in the submission (unchecked boxes are not submitted).
            let mut markup: BTreeSet<Text> = BTreeSet::new();
            for t in tags(&html, "<input ").chain(tags(&html, "<select ")) {
                let is_new = markup.insert(attr(&t, "name").unwrap());
                assert!(is_new || attr(&t, "type").as_deref() == Some("radio"), "duplicate name in {t}");
            }
            let markup: BTreeSet<&str> = markup.iter().map(Text::as_str).collect();
            assert_eq!(markup, set(names), "{p:?}");
            let all = forms(&html);
            assert_eq!(all.len(), 1, "{p:?}");
            assert_eq!(all[0].action, p.path());
        }
        let html = page(Page::Wifi, &filled());
        for f in forms(&html) {
            assert_eq!(f.action, "/wifi");
            assert!(f.names() == set(&["index", "action"]) || f.names() == set(&["action", "ssid", "pass"]));
        }
    }

    #[test]
    fn submitting_a_page_untouched_changes_nothing() {
        let mut variants = std::vec![Settings::default(), filled(), maximal()];
        variants.push(Settings { timezone: s("CET-1"), ..filled() });
        variants.push(Settings { temp_offset: -0.05, buzzer: true, touch_click: true, ..filled() });
        let mut evil = filled();
        evil.networks[0].ssid = s("\"><script>&amp; 'x'");
        evil.influx.org = s("o&o<>");
        evil.location =
            Location::Fixed { city: s("<Z\u{fc}rich> & \"Co\""), latitude: -33.5, longitude: 0.0 };
        variants.push(evil);
        for st in variants {
            for lang in LANGS {
                for display_lang in LANGS {
                    let st = Settings { lang: display_lang, ..st.clone() };
                    for p in &Page::ALL[2..] {
                        let html = render(*p, lang, &st, &INFO);
                        let all = forms(&html);
                        assert_eq!(all.len(), 1);
                        assert_eq!(all[0].action, p.path());
                        let got = apply(*p, &st, all[0].body().as_bytes())
                            .unwrap_or_else(|e| panic!("{p:?}: {e:?}\n{html}"));
                        assert_eq!(got.settings, st, "{p:?}");
                        assert!(!got.wifi_changed);
                    }
                }
            }
        }
    }

    #[test]
    fn the_wifi_forms_add_and_remove_what_they_say() {
        let st = filled();
        let html = page(Page::Wifi, &st);
        let all = forms(&html);
        // Untouched, the add form is refused because the name is empty.
        let add = all.last().unwrap();
        let e = apply(Page::Wifi, &st, add.body().as_bytes()).unwrap_err();
        assert_eq!((e.field, e.problem), (Field::Ssid, Problem::Required));
        // Each remove button removes its own row.
        for (i, f) in all[..3].iter().enumerate() {
            let got = apply(Page::Wifi, &st, f.body().as_bytes()).unwrap();
            assert!(got.wifi_changed);
            assert_eq!(got.settings.networks.len(), 2);
            assert!(got.settings.networks.iter().all(|n| n.ssid != st.networks[i].ssid));
            assert_eq!(Settings { networks: st.networks.clone(), ..got.settings }, st);
        }
        // Typing into the add form adds a network, which then shows up with its remove button.
        let body = add.body().replace("ssid=", "ssid=Neues%20Netz").replace("pass=", "pass=geheim-123");
        let got = apply(Page::Wifi, &st, body.as_bytes()).unwrap();
        assert_eq!(got.settings.networks.len(), 4);
        let again = page(Page::Wifi, &got.settings);
        assert!(again.contains("<b>Neues Netz</b><small>password set</small>"));
        assert!(!again.contains("geheim-123"));
        assert_eq!(forms(&again).len(), 5);
    }

    #[test]
    fn secrets_typed_into_the_pages_are_stored() {
        let st = filled();
        let body =
            forms(&page(Page::History, &st))[0].body().replace("influx_token=", "influx_token=new%20tok");
        let got = apply(Page::History, &st, body.as_bytes()).unwrap();
        assert_eq!(got.settings.influx.token.as_str(), "new tok");
        let body = forms(&page(Page::Weather, &st))[0].body().replace("owm_key=", "owm_key=freshkey");
        let got = apply(Page::Weather, &st, body.as_bytes()).unwrap();
        assert_eq!(got.settings.owm_key.as_str(), "freshkey");
        assert_eq!(got.settings.influx, st.influx, "other pages are untouched");
    }

    // --- style and room air --------------------------------------------------------------------

    #[test]
    fn the_style_goes_into_its_empty_element() {
        assert!(!STYLE.contains("</"), "nothing in the style may end the element");
        let mut pages: Vec<Text> = Page::ALL.iter().map(|p| render(*p, Lang::En, &filled(), &INFO)).collect();
        pages.push(login(Lang::De, LoginView::Start));
        for html in pages {
            assert_eq!(html.matches("<style>").count(), 1);
            let (before, after) = split_at_style(&html).unwrap();
            assert!(before.ends_with("<style>") && after.starts_with("</style></head><body"));
        }
        assert_eq!(split_at_style("Forbidden"), None);
        // An icon for every page.
        for p in Page::ALL {
            assert!(STYLE.contains(&std::format!("[href=\"{}\"]", p.path())), "{p:?}");
        }
    }

    #[test]
    fn the_overview_shows_the_room_air() {
        let room = Room { climate: Some((21.54, 47.6)), state: SensorState::Ok, eco2: 640, tvoc: 30 };
        let html = |lang, room| render(Page::Home, lang, &filled(), &PageInfo { room: Some(room), ..INFO });
        let en = html(Lang::En, room);
        assert!(en.contains("class=\"m m1\"") && en.contains(">good</p>") && en.contains("All fine"), "{en}");
        for value in ["21.5 <small>\u{b0}C", "48 <small>%", "640 <small>ppm", "30 <small>ppb"] {
            assert!(en.contains(value), "{value}");
        }
        assert!(html(Lang::De, room).contains("21,5 <small>"));
        // Without a usable sensor there is no rating and no number.
        for (state, name) in [
            (SensorState::WarmUp, "Warming up"),
            (SensorState::StartUp, "Learning"),
            (SensorState::Invalid, "Sensor error"),
            (SensorState::Missing, "No sensor"),
        ] {
            let en = html(Lang::En, Room { climate: None, state, ..room });
            assert!(en.contains(name) && en.contains("class=\"m\""), "{en}");
            assert_eq!(en.matches("<dd>-- ").count(), 4);
            assert!(!en.contains("640"));
        }
        // Only the overview has the panel, and only with readings.
        assert!(!page(Page::Home, &filled()).contains("<dl>"));
        let wifi = render(Page::Wifi, Lang::En, &filled(), &PageInfo { room: Some(room), ..INFO });
        assert!(!wifi.contains("<dl>"));
    }

    // --- login ---------------------------------------------------------------------------------

    fn login(lang: Lang, view: LoginView) -> Text {
        let mut out: String<12288> = String::new();
        write_login(&mut out, lang, view, &INFO).expect("login page fits");
        Text::from(out.as_str())
    }

    const VIEWS: [LoginView; 6] = [
        LoginView::Start,
        LoginView::CodeShown,
        LoginView::Wrong { attempts_left: 4 },
        LoginView::Wrong { attempts_left: 1 },
        LoginView::Expired,
        LoginView::Locked { minutes_left: 9 },
    ];

    #[test]
    fn every_login_state_is_a_complete_page_in_both_languages() {
        for lang in LANGS {
            for view in VIEWS {
                let html = login(lang, view);
                assert!(html.starts_with("<!doctype html><html lang=\""), "{view:?}");
                assert!(html.ends_with("</footer></body></html>"));
                assert!(html.contains("name=\"viewport\"") && !html.contains("<script"));
                // No settings navigation, no log-out, no settings.
                assert!(!html.contains("<nav>") && !html.contains(LOGOUT_PATH));
                assert_eq!(html.matches("<h1>").count(), 1);
                assert!(html.contains("1.2.3") && html.contains("192.168.1.20"));
                // Every form posts to the login page.
                for f in forms(&html) {
                    assert_eq!(f.action, LOGIN_PATH);
                }
            }
        }
        assert!(login(Lang::En, LoginView::Start).contains("<html lang=\"en\">"));
        assert!(login(Lang::De, LoginView::Start).contains("<html lang=\"de\">"));
    }

    #[test]
    fn the_start_page_has_one_button_that_asks_for_a_code() {
        for (lang, text) in [(Lang::En, "Show code on the device"), (Lang::De, "Code am Ger\u{e4}t anzeigen")]
        {
            for view in [LoginView::Start, LoginView::Expired] {
                let html = login(lang, view);
                let all = forms(&html);
                assert_eq!(all.len(), 1, "{view:?}");
                assert_eq!(all[0].body(), "request=1");
                assert!(html.contains(&std::format!(">{text}</button>")));
                assert!(!html.contains("name=\"code\""));
            }
        }
    }

    #[test]
    fn the_code_page_has_one_numeric_field() {
        for lang in LANGS {
            for view in [LoginView::CodeShown, LoginView::Wrong { attempts_left: 3 }] {
                let html = login(lang, view);
                let all = forms(&html);
                assert_eq!(all.len(), 1);
                assert_eq!(all[0].names(), set(&["code"]));
                let input = tags(&html, "<input ").next().unwrap();
                assert_eq!(attr(&input, "inputmode").as_deref(), Some("numeric"));
                assert_eq!(attr(&input, "autocomplete").as_deref(), Some("off"));
                assert_eq!(attr(&input, "type").as_deref(), Some("text"));
                assert!(!html.contains("request"));
                // What the browser posts is what the login form reads.
                let typed = all[0].body().replace("code=", "code=123456");
                assert_eq!(parse_login(typed.as_bytes()), Ok(LoginForm::Code(s("123456"))));
            }
        }
        let start = login(Lang::En, LoginView::Start);
        assert!(forms(&start)[0].body().starts_with("request="));
        assert_eq!(parse_login(forms(&start)[0].body().as_bytes()), Ok(LoginForm::RequestCode));
    }

    #[test]
    fn the_login_page_says_what_happened() {
        let en = |v| login(Lang::En, v);
        let de = |v| login(Lang::De, v);
        assert!(en(LoginView::CodeShown).contains("The code is on the device's display for 2 minutes"));
        assert!(de(LoginView::CodeShown).contains("Der Code steht 2 Minuten lang auf dem Display"));
        assert!(!en(LoginView::CodeShown).contains("class=\"n e\""));
        assert!(!en(LoginView::Start).contains("class=\"n e\""));
        let wrong = en(LoginView::Wrong { attempts_left: 4 });
        assert!(wrong.contains("role=\"alert\">Wrong code. 4 tries left.</p>"), "{wrong}");
        assert!(en(LoginView::Wrong { attempts_left: 1 }).contains("Wrong code. 1 try left."));
        assert!(de(LoginView::Wrong { attempts_left: 5 }).contains("Falscher Code. Noch 5 Versuche."));
        assert!(de(LoginView::Wrong { attempts_left: 1 }).contains("Falscher Code. Noch 1 Versuch."));
        assert!(en(LoginView::Expired).contains("The code has expired"));
        assert!(de(LoginView::Expired).contains("Der Code ist abgelaufen"));
        let locked = en(LoginView::Locked { minutes_left: 9 });
        assert!(locked.contains("Login is locked for about 9 min."), "{locked}");
        assert!(locked.contains("Restarting the device") && locked.contains("ends the lock at once"));
        let locked = de(LoginView::Locked { minutes_left: 1 });
        assert!(locked.contains("noch etwa 1 min gesperrt"), "{locked}");
        assert!(locked.contains("Ein Neustart des Ger\u{e4}ts"));
        // A locked page offers no way to ask for or enter a code.
        assert!(forms(&locked).is_empty());
        assert!(forms(&en(LoginView::Locked { minutes_left: 5 })).is_empty());
    }

    #[test]
    fn every_settings_page_has_a_log_out_button() {
        for lang in LANGS {
            for p in Page::ALL {
                let html = render(p, lang, &filled(), &INFO);
                assert_eq!(html.matches(LOGOUT_PATH).count(), 1, "{p:?}");
                let at = html.find("<form class=\"lo\"").unwrap();
                let form = &html[at..at + html[at..].find("</form>").unwrap()];
                assert_eq!(attr(form, "action").as_deref(), Some("/logout"));
                assert_eq!(attr(form, "method").as_deref(), Some("post"));
                assert!(!form.contains("name="), "no fields");
                let label = if lang == Lang::En { ">Log out</button>" } else { ">Abmelden</button>" };
                assert!(form.ends_with(label), "{form}");
                // After the settings, before the footer.
                assert!(at < html.find("<p class=\"f\">").unwrap());
            }
        }
    }

    #[test]
    fn the_paths_of_the_login_do_not_collide_with_pages() {
        assert_eq!(Page::from_path(LOGIN_PATH), None);
        assert_eq!(Page::from_path(LOGOUT_PATH), None);
    }
}
