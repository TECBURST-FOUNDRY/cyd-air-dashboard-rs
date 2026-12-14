//! Every user-visible string of the dashboard, in English and German.
//!
//! All texts live in one [`Strings`] table per [`Lang`], obtained with
//! [`strings`]. The table holds only `&'static str` values and fixed arrays of
//! them, so it costs nothing at run time and lives in flash.
//!
//! The display fonts contain ASCII plus `° Ä Ö Ü ß ä ö ü` and nothing else
//! (for example no subscript two: always write "CO2"); a test walks every
//! string of both languages to enforce that.

use crate::air::{AirLevel, HumidityLevel, SensorState, TempLevel};

/// Display language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lang {
    /// English (the default).
    #[default]
    En,
    /// German.
    De,
}

/// Visits every string of one table entry.
trait Visit {
    fn visit(&self, f: &mut dyn FnMut(&'static str));
}

impl Visit for &'static str {
    fn visit(&self, f: &mut dyn FnMut(&'static str)) {
        f(self);
    }
}

impl<const N: usize> Visit for [&'static str; N] {
    fn visit(&self, f: &mut dyn FnMut(&'static str)) {
        for text in self {
            f(text);
        }
    }
}

/// Defines [`Strings`] together with [`Strings::for_each_str`], so the
/// visitor can never miss a field.
macro_rules! define_strings {
    ($($(#[$doc:meta])* $name:ident: $ty:ty,)*) => {
        /// All texts of one language.
        ///
        /// Fields named `*_words`, `*_names` and the like are indexed by the
        /// position of the corresponding level enum; see the accessors such as
        /// [`AirLevel::name`](crate::air::AirLevel::name). Fields typed
        /// `[&str; 2]` with a name ending in a quantity are templates: the
        /// number goes between the two parts.
        #[derive(Debug)]
        pub struct Strings {
            $($(#[$doc])* pub $name: $ty,)*
        }

        impl Strings {
            /// Calls `f` with every string of the table (arrays element by
            /// element).
            pub fn for_each_str(&self, mut f: impl FnMut(&'static str)) {
                $(Visit::visit(&self.$name, &mut f);)*
            }
        }
    };
}

define_strings! {
    /// Language code for the OpenWeatherMap `lang` parameter.
    api_lang: &'static str,

    /// Big air quality headings, indexed by [`AirLevel::position`].
    level_names: [&'static str; 5],
    /// Short air quality words for single values, indexed by [`AirLevel::position`].
    level_words: [&'static str; 5],
    /// Advice per air level, indexed by [`AirLevel::position`].
    level_advice: [&'static str; 5],
    /// Humidity ratings, indexed by [`HumidityLevel::position`].
    humidity_words: [&'static str; 5],
    /// Temperature ratings, indexed by [`TempLevel::position`].
    temp_words: [&'static str; 5],

    /// Forecast labels for the OpenWeatherMap icon codes in [`FORECAST_ICONS`] (same order).
    forecast_labels: [&'static str; 9],
    /// Forecast label for an unknown icon code.
    forecast_unknown: &'static str,
    /// Short weekday names, Sunday first.
    weekdays: [&'static str; 7],
    /// Short month names, January first.
    months: [&'static str; 12],

    /// Title of the overview screen.
    title_overview: &'static str,
    /// Title of the air quality screen.
    title_air: &'static str,
    /// Title of the weather screen.
    title_weather: &'static str,
    /// Title of the device screen.
    title_device: &'static str,
    /// Title of the first-setup screen.
    title_setup: &'static str,
    /// Title of the settings login screen.
    title_login: &'static str,
    /// Login screen, first line: someone is logging in to the settings.
    login_hint: &'static str,
    /// Login screen, second line: where to enter the code.
    login_hint2: &'static str,
    /// Prefix before the time left on the login screen ("1:42").
    login_valid: &'static str,
    /// Lock notice, first line: the login is locked.
    login_locked: &'static str,
    /// Lock notice, second line: why.
    login_locked2: &'static str,
    /// Lock notice: prefix before the minutes left ("Unlocks in 10 min").
    login_unlocks: &'static str,
    /// Lock notice: unit after the minutes left.
    login_minutes: &'static str,
    /// Lock notice, last line: the way to end the lock sooner.
    login_restart: &'static str,
    /// Heading of the outdoor column.
    outside: &'static str,
    /// Heading of the indoor column.
    inside: &'static str,
    /// Left end label of the air quality scale.
    scale_good: &'static str,
    /// Right end label of the air quality scale.
    scale_bad: &'static str,
    /// Status text when the internet connection is down.
    offline: &'static str,

    /// Heading while the gas sensor warms up.
    sensor_warming_up: &'static str,
    /// Heading while a new gas sensor learns its environment.
    sensor_learning: &'static str,
    /// Heading when the gas sensor delivers no valid values.
    sensor_error: &'static str,
    /// Heading when no gas sensor was found.
    sensor_missing: &'static str,
    /// Advice while waiting for the sensor.
    advice_wait: &'static str,
    /// Advice when there is nothing to rate.
    advice_no_rating: &'static str,
    /// Warm-up detail line; the remaining minutes go between the two parts.
    detail_warming_up: [&'static str; 2],
    /// Detail line while a new sensor learns.
    detail_learning: &'static str,
    /// Detail line when the sensor returns invalid values.
    detail_invalid: &'static str,
    /// Detail line when the sensor is missing.
    detail_missing: &'static str,

    /// Info line under the indoor values when the climate sensor is silent.
    inside_no_data: &'static str,
    /// Info line when the indoor humidity is ideal.
    humidity_ideal_info: &'static str,
    /// Prefix before a humidity word: "Air " + "too dry".
    humidity_info_prefix: &'static str,
    /// Summary of the CO2 value; the ppm number goes between the two parts.
    eco2_summary: [&'static str; 2],
    /// Summary of the TVOC value; the ppb number goes between the two parts.
    tvoc_summary: [&'static str; 2],

    /// Label of the estimated CO2 cell.
    cell_co2: &'static str,
    /// Label of the TVOC cell.
    cell_tvoc: &'static str,
    /// Label of the temperature cell.
    cell_temperature: &'static str,
    /// Label of the humidity cell.
    cell_humidity: &'static str,
    /// Cell remark while the gas sensor is still measuring.
    cell_measuring: &'static str,
    /// Cell remark when there is no gas sensor.
    cell_no_sensor: &'static str,
    /// Cell remark when the climate sensor has no value.
    cell_no_reading: &'static str,

    /// Weather unavailable: no WiFi.
    reason_no_wifi: &'static str,
    /// Weather unavailable: the API key was rejected.
    reason_bad_key: &'static str,
    /// Weather unavailable: no API key configured.
    reason_no_key: &'static str,
    /// Weather unavailable: the data is too old.
    reason_stale: &'static str,
    /// Weather unavailable: the last request failed.
    reason_failed: &'static str,
    /// Weather unavailable: still loading.
    reason_loading: &'static str,
    /// Placeholder when there is no weather data at all.
    no_data: &'static str,
    /// Prefix before the apparent temperature.
    feels_like: &'static str,
    /// Prefix before the time of the last update.
    as_of: &'static str,
    /// Age of the last update; the minutes go between the two parts.
    as_of_ago: [&'static str; 2],
    /// Prefix before the wind speed.
    wind: &'static str,
    /// Prefix before the sunrise time.
    sunrise: &'static str,
    /// Prefix before the sunset time.
    sunset: &'static str,
    /// Prefix before the humidity on the weather screen.
    humidity_label: &'static str,
    /// Forecast panel text while the forecast is loading.
    forecast_loading: &'static str,
    /// Forecast panel text when there is no forecast.
    no_forecast: &'static str,
    /// Word after the rain probability: "40 % rain".
    rain: &'static str,
    /// Text for a negligible rain probability.
    dry: &'static str,

    /// Heading above the settings address on the device screen.
    device_heading: &'static str,
    /// Hint above the settings address.
    device_hint: &'static str,
    /// Device screen text when there is no WiFi connection (no address).
    device_no_wifi: &'static str,
    /// Prefix before the WiFi network name.
    device_network: &'static str,
    /// Prefix before the signal quality word: "Signal good".
    signal_prefix: &'static str,
    /// Signal quality words: good, fair, weak.
    signal_words: [&'static str; 3],
    /// Prefix before the firmware version.
    device_version: &'static str,
    /// Setup step 1: join the device's hotspot (its name follows below).
    setup_step_join: &'static str,
    /// Setup step 2: open the settings page (the address follows below).
    setup_step_open: &'static str,
    /// Setup step 3: enter the home WiFi.
    setup_step_enter: &'static str,

    /// Start screen headline.
    startup_title: &'static str,
    /// Start screen sub headline; the firmware version follows directly.
    startup_subtitle: &'static str,
    /// Start message: initialising.
    startup_init: &'static str,
    /// Start message: looking for sensors.
    startup_sensors: &'static str,
    /// Start message prefix before the list of sensors found.
    startup_sensors_found: &'static str,
    /// Entry in the list of sensors found: the gas sensor.
    startup_sensor_air: &'static str,
    /// Entry in the list of sensors found: the climate sensor.
    startup_sensor_climate: &'static str,
    /// Start message: no sensor found.
    startup_no_sensors: &'static str,
    /// Start message: connecting to WiFi.
    startup_wifi: &'static str,
    /// Start message: WiFi connected.
    startup_wifi_ok: &'static str,
    /// Start message: no WiFi, running offline.
    startup_wifi_offline: &'static str,
    /// Start message: determining the location.
    startup_location: &'static str,
    /// Start message: fetching the weather.
    startup_weather: &'static str,
}

/// The first two characters of the OpenWeatherMap icon codes that have a
/// forecast label, in the order of [`Strings::forecast_labels`].
pub const FORECAST_ICONS: [&str; 9] = ["01", "02", "03", "04", "09", "10", "11", "13", "50"];

static EN: Strings = Strings {
    api_lang: "en",

    level_names: ["FRESH AIR", "GOOD", "GETTING STUFFY", "STUFFY", "UNHEALTHY"],
    level_words: ["very good", "good", "fair", "poor", "very poor"],
    level_advice: ["Excellent", "All fine", "Ventilate soon", "Ventilate now!", "Open windows!"],
    humidity_words: ["too dry", "a bit dry", "ideal", "a bit humid", "too humid"],
    temp_words: ["cold", "cool", "comfortable", "warm", "hot"],

    forecast_labels: ["Clear", "Fair", "Cloudy", "Overcast", "Showers", "Rain", "Storm", "Snow", "Fog"],
    forecast_unknown: "--",
    weekdays: ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
    months: ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],

    title_overview: "OVERVIEW",
    title_air: "AIR QUALITY",
    title_weather: "WEATHER",
    title_device: "DEVICE",
    title_setup: "SETUP",
    title_login: "LOGIN",
    login_hint: "Someone is logging in to the settings.",
    login_hint2: "Enter this code in the browser.",
    login_valid: "Valid for ",
    login_locked: "Settings login locked.",
    login_locked2: "Too many wrong codes.",
    login_unlocks: "Unlocks in ",
    login_minutes: " min",
    login_restart: "Or restart the device.",
    outside: "OUTSIDE",
    inside: "INSIDE",
    scale_good: "good",
    scale_bad: "bad",
    offline: "offline",

    sensor_warming_up: "WARMING UP",
    sensor_learning: "LEARNING",
    sensor_error: "SENSOR ERROR",
    sensor_missing: "NO SENSOR",
    advice_wait: "Please wait",
    advice_no_rating: "No rating",
    detail_warming_up: ["Air sensor: reliable in about ", " min"],
    detail_learning: "New air sensor: learns for up to 1 hour",
    detail_invalid: "Air sensor returns no valid values",
    detail_missing: "Check the wiring (SDA 22, SCL 27)",

    inside_no_data: "Sensor returns nothing",
    humidity_ideal_info: "Humidity ideal",
    humidity_info_prefix: "Air ",
    eco2_summary: ["CO2 approx. ", " ppm"],
    tvoc_summary: ["Gases ", " ppb"],

    cell_co2: "CO2 (estimated)",
    cell_tvoc: "Gases (TVOC)",
    cell_temperature: "Temperature",
    cell_humidity: "Humidity",
    cell_measuring: "measuring",
    cell_no_sensor: "no sensor",
    cell_no_reading: "no reading",

    reason_no_wifi: "no WiFi",
    reason_bad_key: "API key invalid",
    reason_no_key: "no API key",
    reason_stale: "data too old",
    reason_failed: "fetch failed",
    reason_loading: "loading...",
    no_data: "No data",
    feels_like: "feels like ",
    as_of: "as of ",
    as_of_ago: ["updated ", " min ago"],
    wind: "Wind ",
    sunrise: "rises ",
    sunset: "sets ",
    humidity_label: "Humidity ",
    forecast_loading: "Forecast loading...",
    no_forecast: "No forecast",
    rain: "rain",
    dry: "dry",

    device_heading: "Settings",
    device_hint: "Open in a browser on your WiFi:",
    device_no_wifi: "Not connected to WiFi",
    device_network: "WiFi: ",
    signal_prefix: "Signal ",
    signal_words: ["good", "fair", "weak"],
    device_version: "Firmware ",
    setup_step_join: "Scan or join the WiFi",
    setup_step_open: "Open",
    setup_step_enter: "Enter your WiFi and save",

    startup_title: "SMART HOME",
    startup_subtitle: "Air quality monitor v",
    startup_init: "Initializing...",
    startup_sensors: "Sensors...",
    startup_sensors_found: "Sensors:",
    startup_sensor_air: " Air",
    startup_sensor_climate: " Climate",
    startup_no_sensors: "No sensors found",
    startup_wifi: "WiFi...",
    startup_wifi_ok: "WiFi: OK",
    startup_wifi_offline: "No WiFi, running offline",
    startup_location: "Locating...",
    startup_weather: "Weather...",
};

static DE: Strings = Strings {
    api_lang: "de",

    level_names: ["FRISCHE LUFT", "GUT", "WIRD STICKIG", "STICKIG", "UNGESUND"],
    level_words: ["sehr gut", "gut", "mäßig", "schlecht", "sehr schlecht"],
    level_advice: ["Alles bestens", "Alles in Ordnung", "Bald lüften", "Jetzt lüften!", "Fenster öffnen!"],
    humidity_words: ["zu trocken", "etwas trocken", "ideal", "etwas feucht", "zu feucht"],
    temp_words: ["kalt", "kühl", "angenehm", "warm", "heiß"],

    forecast_labels: [
        "Klar", "Heiter", "Wolkig", "Bedeckt", "Schauer", "Regen", "Gewitter", "Schnee", "Nebel",
    ],
    forecast_unknown: "--",
    weekdays: ["So", "Mo", "Di", "Mi", "Do", "Fr", "Sa"],
    months: ["Jan", "Feb", "Mär", "Apr", "Mai", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dez"],

    title_overview: "ÜBERSICHT",
    title_air: "LUFTQUALITÄT",
    title_weather: "WETTER",
    title_device: "GERÄT",
    title_setup: "EINRICHTUNG",
    title_login: "ANMELDUNG",
    login_hint: "Anmeldung bei den Einstellungen.",
    login_hint2: "Diesen Code im Browser eingeben.",
    login_valid: "Noch gültig: ",
    login_locked: "Anmeldung gesperrt.",
    login_locked2: "Zu viele falsche Codes.",
    login_unlocks: "Entsperrt in ",
    login_minutes: " Min.",
    login_restart: "Oder Gerät neu starten.",
    outside: "DRAUSSEN",
    inside: "DRINNEN",
    scale_good: "gut",
    scale_bad: "schlecht",
    offline: "offline",

    sensor_warming_up: "WÄRMT AUF",
    sensor_learning: "LERNT EIN",
    sensor_error: "SENSORFEHLER",
    sensor_missing: "KEIN SENSOR",
    advice_wait: "Bitte warten",
    advice_no_rating: "Keine Bewertung",
    detail_warming_up: ["Luftsensor: Werte in ca. ", " Min. verlässlich"],
    detail_learning: "Luftsensor neu: lernt bis zu 1 Stunde ein",
    detail_invalid: "Luftsensor liefert keine gültigen Werte",
    detail_missing: "Verkabelung prüfen (SDA 22, SCL 27)",

    inside_no_data: "Sensor liefert nichts",
    humidity_ideal_info: "Luftfeuchte ideal",
    humidity_info_prefix: "Luft ",
    eco2_summary: ["CO2 ca. ", " ppm"],
    tvoc_summary: ["Gase ", " ppb"],

    cell_co2: "CO2 (geschätzt)",
    cell_tvoc: "Gase (TVOC)",
    cell_temperature: "Temperatur",
    cell_humidity: "Luftfeuchte",
    cell_measuring: "wird gemessen",
    cell_no_sensor: "kein Sensor",
    cell_no_reading: "kein Messwert",

    reason_no_wifi: "kein WLAN",
    reason_bad_key: "API-Schlüssel ungültig",
    reason_no_key: "kein API-Schlüssel",
    reason_stale: "Daten zu alt",
    reason_failed: "Abruf fehlgeschlagen",
    reason_loading: "wird geladen...",
    no_data: "Keine Daten",
    feels_like: "gefühlt ",
    as_of: "Stand ",
    as_of_ago: ["Stand vor ", " Min."],
    wind: "Wind ",
    sunrise: "ab ",
    sunset: "bis ",
    humidity_label: "Feuchte ",
    forecast_loading: "Vorhersage wird geladen...",
    no_forecast: "Keine Vorhersage",
    rain: "Regen",
    dry: "trocken",

    device_heading: "Einstellungen",
    device_hint: "Im WLAN im Browser öffnen:",
    device_no_wifi: "Nicht mit dem WLAN verbunden",
    device_network: "WLAN: ",
    signal_prefix: "Signal ",
    signal_words: ["gut", "mittel", "schwach"],
    device_version: "Firmware ",
    setup_step_join: "WLAN scannen oder beitreten",
    setup_step_open: "Öffnen",
    setup_step_enter: "WLAN eintragen und speichern",

    startup_title: "SMART HOME",
    startup_subtitle: "Luftqualitäts-Monitor v",
    startup_init: "Initialisiere...",
    startup_sensors: "Sensoren...",
    startup_sensors_found: "Sensoren:",
    startup_sensor_air: " Luft",
    startup_sensor_climate: " Klima",
    startup_no_sensors: "Keine Sensoren gefunden",
    startup_wifi: "WLAN...",
    startup_wifi_ok: "WLAN: OK",
    startup_wifi_offline: "Kein WLAN, läuft offline weiter",
    startup_location: "Standort...",
    startup_weather: "Wetter...",
};

/// The string table of a language.
#[must_use]
pub const fn strings(lang: Lang) -> &'static Strings {
    match lang {
        Lang::En => &EN,
        Lang::De => &DE,
    }
}

impl AirLevel {
    /// The big heading for this level, e.g. "FRESH AIR".
    #[must_use]
    pub fn name(self, lang: Lang) -> &'static str {
        strings(lang).level_names[self.position()]
    }

    /// A short word for single values, e.g. "very good".
    #[must_use]
    pub fn word(self, lang: Lang) -> &'static str {
        strings(lang).level_words[self.position()]
    }

    /// The advice for this level, e.g. "Ventilate soon".
    #[must_use]
    pub fn advice(self, lang: Lang) -> &'static str {
        strings(lang).level_advice[self.position()]
    }
}

impl HumidityLevel {
    /// The rating as a word, e.g. "too dry".
    #[must_use]
    pub fn word(self, lang: Lang) -> &'static str {
        strings(lang).humidity_words[self.position()]
    }
}

impl TempLevel {
    /// The rating as a word, e.g. "comfortable".
    #[must_use]
    pub fn word(self, lang: Lang) -> &'static str {
        strings(lang).temp_words[self.position()]
    }
}

impl SensorState {
    /// The heading shown instead of an air rating, or `None` in normal
    /// operation ([`SensorState::Ok`]).
    #[must_use]
    pub fn name(self, lang: Lang) -> Option<&'static str> {
        let s = strings(lang);
        match self {
            Self::Ok => None,
            Self::WarmUp => Some(s.sensor_warming_up),
            Self::StartUp => Some(s.sensor_learning),
            Self::Invalid => Some(s.sensor_error),
            Self::Missing => Some(s.sensor_missing),
        }
    }

    /// The advice shown instead of an air rating, or `None` in normal
    /// operation ([`SensorState::Ok`]).
    #[must_use]
    pub fn advice(self, lang: Lang) -> Option<&'static str> {
        let s = strings(lang);
        match self {
            Self::Ok => None,
            Self::WarmUp | Self::StartUp => Some(s.advice_wait),
            Self::Invalid | Self::Missing => Some(s.advice_no_rating),
        }
    }
}

/// The forecast label for an OpenWeatherMap icon code such as `"10"` or
/// `"10d"` (only the first two characters count), or `"--"` if unknown.
#[must_use]
pub fn forecast_label(icon: &str, lang: Lang) -> &'static str {
    let s = strings(lang);
    let code = icon.as_bytes().get(..2);
    FORECAST_ICONS
        .iter()
        .position(|known| Some(known.as_bytes()) == code)
        .map_or(s.forecast_unknown, |index| s.forecast_labels[index])
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANGS: [Lang; 2] = [Lang::En, Lang::De];

    /// The display fonts contain ASCII and `° Ä Ö Ü ß ä ö ü` only.
    fn in_font_charset(text: &str) -> bool {
        text.chars().all(|c| c.is_ascii() || "°ÄÖÜßäöü".contains(c))
    }

    #[test]
    fn every_string_fits_the_font_charset_and_is_not_empty() {
        for lang in LANGS {
            let mut count = 0;
            strings(lang).for_each_str(|text| {
                count += 1;
                assert!(!text.is_empty(), "empty string in {lang:?}");
                assert!(in_font_charset(text), "{text:?} in {lang:?} has a character the font lacks");
            });
            // Guards against the visitor silently covering nothing.
            assert!(count > 100, "only {count} strings visited");
        }
        // The subscript two is missing in the font
        assert!(!in_font_charset("CO\u{2082}"));
    }

    #[test]
    fn both_languages_have_the_same_number_of_strings() {
        let count = |lang| {
            let mut n = 0;
            strings(lang).for_each_str(|_| n += 1);
            n
        };
        assert_eq!(count(Lang::En), count(Lang::De));
    }

    #[test]
    fn default_language_is_english() {
        assert_eq!(Lang::default(), Lang::En);
        assert_eq!(strings(Lang::En).api_lang, "en");
        assert_eq!(strings(Lang::De).api_lang, "de");
    }

    #[test]
    fn texts_exist_for_every_air_level() {
        for lang in LANGS {
            for level in AirLevel::ALL {
                assert!(!level.name(lang).is_empty());
                assert!(!level.word(lang).is_empty());
                assert!(!level.advice(lang).is_empty());
            }
        }
        assert_eq!(AirLevel::VeryGood.name(Lang::De), "FRISCHE LUFT");
        assert_eq!(AirLevel::Moderate.name(Lang::De), "WIRD STICKIG");
        assert_eq!(AirLevel::VeryPoor.name(Lang::De), "UNGESUND");
        assert_eq!(AirLevel::Moderate.advice(Lang::De), "Bald lüften");
        assert_eq!(AirLevel::Poor.advice(Lang::De), "Jetzt lüften!");
        assert_eq!(AirLevel::VeryPoor.advice(Lang::De), "Fenster öffnen!");
        assert_eq!(AirLevel::VeryGood.name(Lang::En), "FRESH AIR");
        assert_eq!(AirLevel::Moderate.name(Lang::En), "GETTING STUFFY");
        assert_eq!(AirLevel::Moderate.word(Lang::En), "fair");
        assert_eq!(AirLevel::VeryPoor.advice(Lang::En), "Open windows!");
        assert_eq!(AirLevel::VeryPoor.word(Lang::De), "sehr schlecht");
    }

    #[test]
    fn humidity_and_temperature_words() {
        assert_eq!(HumidityLevel::TooDry.word(Lang::De), "zu trocken");
        assert_eq!(HumidityLevel::Ideal.word(Lang::De), "ideal");
        assert_eq!(HumidityLevel::SlightlyHumid.word(Lang::En), "a bit humid");
        assert_eq!(HumidityLevel::TooHumid.word(Lang::En), "too humid");
        assert_eq!(TempLevel::Comfortable.word(Lang::De), "angenehm");
        assert_eq!(TempLevel::Cool.word(Lang::De), "kühl");
        assert_eq!(TempLevel::Hot.word(Lang::De), "heiß");
        assert_eq!(TempLevel::Cold.word(Lang::En), "cold");
    }

    #[test]
    fn sensor_state_headings() {
        assert_eq!(SensorState::Ok.name(Lang::En), None);
        assert_eq!(SensorState::Ok.advice(Lang::De), None);
        assert_eq!(SensorState::WarmUp.name(Lang::De), Some("WÄRMT AUF"));
        assert_eq!(SensorState::StartUp.name(Lang::En), Some("LEARNING"));
        assert_eq!(SensorState::Invalid.name(Lang::En), Some("SENSOR ERROR"));
        assert_eq!(SensorState::Missing.name(Lang::De), Some("KEIN SENSOR"));
        assert_eq!(SensorState::WarmUp.advice(Lang::En), Some("Please wait"));
        assert_eq!(SensorState::Missing.advice(Lang::De), Some("Keine Bewertung"));
    }

    #[test]
    fn forecast_labels_de() {
        let label = |icon| forecast_label(icon, Lang::De);
        assert_eq!(label("01"), "Klar");
        assert_eq!(label("02"), "Heiter");
        assert_eq!(label("03"), "Wolkig");
        assert_eq!(label("04"), "Bedeckt");
        assert_eq!(label("09"), "Schauer");
        assert_eq!(label("10"), "Regen");
        assert_eq!(label("11"), "Gewitter");
        assert_eq!(label("13"), "Schnee");
        assert_eq!(label("50"), "Nebel");
        assert_eq!(label("99"), "--");
        assert_eq!(label(""), "--");
    }

    #[test]
    fn forecast_labels_en_and_full_icon_codes() {
        let label = |icon| forecast_label(icon, Lang::En);
        assert_eq!(label("01"), "Clear");
        assert_eq!(label("10d"), "Rain");
        assert_eq!(label("11n"), "Storm");
        assert_eq!(label("50"), "Fog");
        assert_eq!(label("1"), "--");
        assert_eq!(label("ä0"), "--");
    }
}
