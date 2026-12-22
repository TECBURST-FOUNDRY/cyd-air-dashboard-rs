//! Renders every screen on the host and checks the incremental redraw.

use cyd_core::{air::SensorState, text::Lang, time::LocalDateTime};
use cyd_ui::{
    screens::Dashboard,
    view::{
        Air, Climate, Connection, DeviceInfo, Forecast, LoginCode, LoginScreen, Screen, SetupInfo, SunEvent,
        View, Weather, WeatherReason,
    },
};
use embedded_graphics::{pixelcolor::Rgb565, prelude::*, primitives::Rectangle};
use heapless::{String, Vec};

/// Counts how many pixels a render writes.
struct Counter {
    pixels: usize,
}

impl OriginDimensions for Counter {
    fn size(&self) -> Size {
        Size::new(320, 240)
    }
}

impl DrawTarget for Counter {
    type Color = Rgb565;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = Pixel<Rgb565>>>(&mut self, pixels: I) -> Result<(), Self::Error> {
        self.pixels += pixels.into_iter().count();
        Ok(())
    }

    fn fill_solid(&mut self, area: &Rectangle, _: Rgb565) -> Result<(), Self::Error> {
        self.pixels += (area.size.width * area.size.height) as usize;
        Ok(())
    }
}

fn s<const N: usize>(t: &str) -> String<N> {
    let mut x = String::new();
    x.push_str(t).unwrap();
    x
}

fn view(lang: Lang, screen: Screen) -> View {
    let mut forecast = Vec::new();
    forecast.push(Forecast { hour: 15, temp: 12.0, pop: 0.4, icon: *b"10" }).unwrap();
    View {
        lang,
        screen,
        clock: Some(LocalDateTime {
            year: 2026,
            month: 10,
            day: 18,
            hour: 14,
            minute: 5,
            second: 0,
            weekday: 0,
            is_dst: true,
        }),
        connection: Connection::Online,
        climate: Some(Climate { temperature: 21.3, humidity: 52.0 }),
        air: Air { state: SensorState::Ok, eco2: 650, tvoc: 120, warmup_minutes_left: 0 },
        weather: Ok(Weather {
            temperature: 8.4,
            feels_like: 7.0,
            humidity: 81,
            wind: 3.0,
            description: s("light rain"),
            sun: Some(SunEvent { rise: false, hour: 18, minute: 24 }),
            forecast,
        }),
        city: s("Berlin"),
        device: DeviceInfo {
            url: s("http://192.168.1.50/"),
            network: s("Home WiFi"),
            rssi: Some(-55),
            version: "0.2.1",
            hotspot: None,
        },
        setup: None,
        login: None,
    }
}

fn login_view(lang: Lang, screen: Screen, seconds_left: u16) -> View {
    let mut v = view(lang, screen);
    v.login = Some(LoginScreen::Code(LoginCode { code: 12_345, seconds_left }));
    v
}

fn setup_view(lang: Lang) -> View {
    let mut v = view(lang, Screen::Overview);
    v.setup = Some(SetupInfo { ssid: s("CYD-Air-1A2B"), url: s("http://192.168.4.1/") });
    v
}

#[test]
fn every_screen_renders_in_every_language() {
    for lang in [Lang::En, Lang::De] {
        for screen in [Screen::Overview, Screen::Air, Screen::Weather, Screen::Device] {
            let mut d = Counter { pixels: 0 };
            Dashboard::new().render(&mut d, &view(lang, screen)).unwrap();
            assert!(d.pixels >= 320 * 240, "{lang:?} {screen:?} drew {}", d.pixels);
        }
        let mut d = Counter { pixels: 0 };
        Dashboard::new().render(&mut d, &setup_view(lang)).unwrap();
        assert!(d.pixels >= 320 * 240, "{lang:?} setup drew {}", d.pixels);
    }
}

/// The weather comes over plain HTTP, so its numbers can be anything.
#[test]
fn absurd_values_do_not_panic() {
    for v in [f32::MAX, f32::MIN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 1e10, -1e10] {
        for lang in [Lang::En, Lang::De] {
            for screen in [Screen::Overview, Screen::Air, Screen::Weather, Screen::Device] {
                let mut view = view(lang, screen);
                view.climate = Some(Climate { temperature: v, humidity: v });
                let weather = view.weather.as_mut().unwrap();
                (weather.temperature, weather.feels_like, weather.wind) = (v, v, v);
                weather.humidity = u8::MAX;
                weather.sun = Some(SunEvent { rise: true, hour: u8::MAX, minute: u8::MAX });
                weather.description = s(&"W".repeat(48));
                weather.forecast.clear();
                while !weather.forecast.is_full() {
                    let f = Forecast { hour: u8::MAX, temp: v, pop: v, icon: [0xFF; 2] };
                    weather.forecast.push(f).unwrap();
                }
                Dashboard::new().render(&mut Counter { pixels: 0 }, &view).unwrap();
            }
        }
    }
}

#[test]
fn tapping_through_the_screens_visits_all_four() {
    let mut screen = Screen::Overview;
    let mut seen = std::vec![screen];
    for _ in 0..4 {
        screen = screen.next();
        seen.push(screen);
    }
    assert_eq!(seen, [Screen::Overview, Screen::Air, Screen::Weather, Screen::Device, Screen::Overview]);
}

#[test]
fn unchanged_device_and_setup_views_draw_nothing() {
    for v in [view(Lang::De, Screen::Device), setup_view(Lang::De)] {
        let mut dash = Dashboard::new();
        dash.render(&mut Counter { pixels: 0 }, &v).unwrap();
        let mut again = Counter { pixels: 0 };
        dash.render(&mut again, &v).unwrap();
        assert_eq!(again.pixels, 0);
    }
}

#[test]
fn device_screen_without_an_address_renders_and_recovers() {
    let mut dash = Dashboard::new();
    let mut v = view(Lang::En, Screen::Device);
    dash.render(&mut Counter { pixels: 0 }, &v).unwrap();
    v.device = DeviceInfo {
        url: String::new(),
        network: String::new(),
        rssi: None,
        version: "0.2.1",
        hotspot: None,
    };
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &v).unwrap();
    assert!(d.pixels > 0);
    // Connecting again redraws the code
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &view(Lang::En, Screen::Device)).unwrap();
    assert!(d.pixels > 116 * 116, "drew {}", d.pixels);
}

#[test]
fn a_changed_signal_redraws_the_network_lines_but_not_the_qr_code() {
    let mut dash = Dashboard::new();
    let mut v = view(Lang::En, Screen::Device);
    dash.render(&mut Counter { pixels: 0 }, &v).unwrap();
    v.device.rssi = Some(-75);
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &v).unwrap();
    // The bottom panel's text area is about 16 000 pixels; the code alone 13 500.
    assert!(d.pixels > 0 && d.pixels < 25_000, "redrew {} pixels", d.pixels);
}

/// The fallback: a saved network is out of reach, so the hotspot is open
/// while the display keeps its normal screens.
fn fallback_view(lang: Lang, screen: Screen) -> View {
    let mut v = view(lang, screen);
    v.connection = Connection::Offline;
    v.device = DeviceInfo {
        url: String::new(),
        network: String::new(),
        rssi: None,
        version: "0.2.1",
        hotspot: Some(SetupInfo { ssid: s("CYD-Air-1A2B"), url: s("http://192.168.4.1/") }),
    };
    v
}

#[test]
fn the_fallback_hotspot_is_on_the_device_screen_and_the_others_stay() {
    for lang in [Lang::En, Lang::De] {
        let mut dash = Dashboard::new();
        // The air quality screen is still the air quality screen.
        let mut air = Counter { pixels: 0 };
        dash.render(&mut air, &fallback_view(lang, Screen::Air)).unwrap();
        let mut plain = Counter { pixels: 0 };
        Dashboard::new().render(&mut plain, &view(lang, Screen::Air)).unwrap();
        assert!(air.pixels >= 320 * 240 && plain.pixels >= 320 * 240);
        // The device screen draws the hotspot (a code and its text), not the no-WiFi message.
        let mut hot = Counter { pixels: 0 };
        let mut offline = view(lang, Screen::Device);
        offline.device = DeviceInfo {
            url: String::new(),
            network: String::new(),
            rssi: None,
            version: "0.2.1",
            hotspot: None,
        };
        Dashboard::new().render(&mut hot, &fallback_view(lang, Screen::Device)).unwrap();
        let mut message = Counter { pixels: 0 };
        Dashboard::new().render(&mut message, &offline).unwrap();
        assert!(hot.pixels >= 320 * 240, "{lang:?} drew {}", hot.pixels);
        assert_ne!(hot.pixels, message.pixels, "{lang:?}");
    }
}

#[test]
fn the_fallback_hotspot_redraws_only_when_it_changes() {
    let mut dash = Dashboard::new();
    let v = fallback_view(Lang::En, Screen::Device);
    dash.render(&mut Counter { pixels: 0 }, &v).unwrap();
    let mut again = Counter { pixels: 0 };
    dash.render(&mut again, &v).unwrap();
    assert_eq!(again.pixels, 0);
    // Joining a network closes the hotspot: the settings address takes its place.
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &view(Lang::En, Screen::Device)).unwrap();
    assert!(d.pixels > 116 * 116, "drew {}", d.pixels);
    // And back: a hotspot with another name redraws the code.
    dash.render(&mut Counter { pixels: 0 }, &v).unwrap();
    let mut other = v.clone();
    other.device.hotspot.as_mut().unwrap().ssid = s("CYD-Air-FFFF");
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &other).unwrap();
    assert!(d.pixels > 0);
}

#[test]
fn the_first_start_still_has_the_full_setup_screen() {
    // No saved network: `setup` is set and wins over the screens; the hotspot in the device data is ignored.
    let mut v = fallback_view(Lang::En, Screen::Air);
    v.setup = v.device.hotspot.clone();
    v.connection = Connection::Online;
    let mut with_setup = Counter { pixels: 0 };
    Dashboard::new().render(&mut with_setup, &v).unwrap();
    let mut setup_only = Counter { pixels: 0 };
    Dashboard::new().render(&mut setup_only, &setup_view(Lang::En)).unwrap();
    assert_eq!(with_setup.pixels, setup_only.pixels);
}

#[test]
fn a_long_hotspot_name_still_renders() {
    let mut v = fallback_view(Lang::De, Screen::Device);
    v.device.hotspot.as_mut().unwrap().ssid = s("CYD-Air-with-a-very-long-name-12");
    let mut d = Counter { pixels: 0 };
    Dashboard::new().render(&mut d, &v).unwrap();
    assert!(d.pixels >= 320 * 240);
}

#[test]
fn leaving_setup_returns_to_the_selected_screen() {
    let mut dash = Dashboard::new();
    dash.render(&mut Counter { pixels: 0 }, &setup_view(Lang::En)).unwrap();
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &view(Lang::En, Screen::Overview)).unwrap();
    assert!(d.pixels >= 320 * 240);
}

#[test]
fn unchanged_data_draws_nothing() {
    let mut dash = Dashboard::new();
    let v = view(Lang::En, Screen::Overview);
    dash.render(&mut Counter { pixels: 0 }, &v).unwrap();
    let mut again = Counter { pixels: 0 };
    dash.render(&mut again, &v).unwrap();
    assert_eq!(again.pixels, 0);
}

#[test]
fn a_changed_value_redraws_only_its_region() {
    let mut dash = Dashboard::new();
    let mut v = view(Lang::En, Screen::Overview);
    dash.render(&mut Counter { pixels: 0 }, &v).unwrap();
    v.climate = Some(Climate { temperature: 23.0, humidity: 52.0 });
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &v).unwrap();
    assert!(d.pixels > 0 && d.pixels < 320 * 240 / 8, "redrew {} pixels", d.pixels);
}

#[test]
fn missing_data_and_sensor_states_render() {
    for state in [SensorState::WarmUp, SensorState::StartUp, SensorState::Invalid, SensorState::Missing] {
        for screen in [Screen::Overview, Screen::Air, Screen::Weather, Screen::Device] {
            let mut v = view(Lang::De, screen);
            v.air.state = state;
            v.climate = None;
            v.connection = Connection::Degraded;
            v.weather = Err((WeatherReason::Stale, Some((13, 45))));
            Dashboard::new().render(&mut Counter { pixels: 0 }, &v).unwrap();
        }
    }
}

#[test]
fn stuffy_air_does_not_blink() {
    let mut dash = Dashboard::new();
    let mut v = view(Lang::En, Screen::Air);
    v.air.eco2 = 1650;
    v.air.tvoc = 700;
    dash.render(&mut Counter { pixels: 0 }, &v).unwrap();
    // Same data again: nothing on screen may change, no frame, no blinking.
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &v).unwrap();
    assert_eq!(d.pixels, 0);
}

#[test]
fn the_login_screen_renders_over_every_screen_in_every_language() {
    for lang in [Lang::En, Lang::De] {
        for screen in [Screen::Overview, Screen::Air, Screen::Weather, Screen::Device] {
            let mut d = Counter { pixels: 0 };
            Dashboard::new().render(&mut d, &login_view(lang, screen, 102)).unwrap();
            assert!(d.pixels >= 320 * 240, "{lang:?} {screen:?} login drew {}", d.pixels);
        }
        // Over the setup screen too.
        let mut v = setup_view(lang);
        v.login = Some(LoginScreen::Code(LoginCode { code: 999_999, seconds_left: 120 }));
        let mut d = Counter { pixels: 0 };
        Dashboard::new().render(&mut d, &v).unwrap();
        assert!(d.pixels >= 320 * 240, "{lang:?} login over setup drew {}", d.pixels);
    }
}

#[test]
fn the_login_screen_hides_what_is_under_it_and_ignores_the_selected_screen() {
    let mut dash = Dashboard::new();
    dash.render(&mut Counter { pixels: 0 }, &view(Lang::En, Screen::Weather)).unwrap();
    dash.render(&mut Counter { pixels: 0 }, &login_view(Lang::En, Screen::Weather, 100)).unwrap();
    // Another screen selected underneath (a tap) changes nothing on the login screen.
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &login_view(Lang::En, Screen::Air, 100)).unwrap();
    assert_eq!(d.pixels, 0);
}

#[test]
fn only_the_time_left_is_redrawn_each_second() {
    let mut dash = Dashboard::new();
    dash.render(&mut Counter { pixels: 0 }, &login_view(Lang::De, Screen::Overview, 100)).unwrap();
    let mut same = Counter { pixels: 0 };
    dash.render(&mut same, &login_view(Lang::De, Screen::Overview, 100)).unwrap();
    assert_eq!(same.pixels, 0);
    let mut tick = Counter { pixels: 0 };
    dash.render(&mut tick, &login_view(Lang::De, Screen::Overview, 99)).unwrap();
    assert!(tick.pixels > 0 && tick.pixels < 320 * 40, "redrew {} pixels", tick.pixels);
}

#[test]
fn leaving_the_login_returns_to_the_screen_underneath() {
    let mut dash = Dashboard::new();
    dash.render(&mut Counter { pixels: 0 }, &login_view(Lang::En, Screen::Air, 10)).unwrap();
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &view(Lang::En, Screen::Air)).unwrap();
    assert!(d.pixels >= 320 * 240);
    // And a new login starts from a clean screen again.
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &login_view(Lang::En, Screen::Air, 120)).unwrap();
    assert!(d.pixels >= 320 * 240);
}

#[test]
fn a_new_code_redraws_the_digits() {
    let mut dash = Dashboard::new();
    dash.render(&mut Counter { pixels: 0 }, &login_view(Lang::En, Screen::Overview, 120)).unwrap();
    let mut v = login_view(Lang::En, Screen::Overview, 120);
    v.login = Some(LoginScreen::Code(LoginCode { code: 54_321, seconds_left: 120 }));
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &v).unwrap();
    assert!(d.pixels > 0 && d.pixels < 320 * 100, "redrew {} pixels", d.pixels);
}

fn locked_view(lang: Lang, screen: Screen, minutes_left: u16) -> View {
    let mut v = view(lang, screen);
    v.login = Some(LoginScreen::Locked { minutes_left });
    v
}

#[test]
fn the_lock_notice_renders_over_every_screen_in_every_language() {
    for lang in [Lang::En, Lang::De] {
        for screen in [Screen::Overview, Screen::Air, Screen::Weather, Screen::Device] {
            let mut d = Counter { pixels: 0 };
            Dashboard::new().render(&mut d, &locked_view(lang, screen, 10)).unwrap();
            assert!(d.pixels >= 320 * 240, "{lang:?} {screen:?} lock drew {}", d.pixels);
        }
        let mut v = setup_view(lang);
        v.login = Some(LoginScreen::Locked { minutes_left: 1 });
        let mut d = Counter { pixels: 0 };
        Dashboard::new().render(&mut d, &v).unwrap();
        assert!(d.pixels >= 320 * 240, "{lang:?} lock over setup drew {}", d.pixels);
    }
}

#[test]
fn the_lock_notice_replaces_the_code_and_only_the_minutes_are_redrawn() {
    let mut dash = Dashboard::new();
    dash.render(&mut Counter { pixels: 0 }, &login_view(Lang::En, Screen::Overview, 3)).unwrap();
    // The code screen turns into the notice without a full clear.
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &locked_view(Lang::En, Screen::Overview, 10)).unwrap();
    assert!(d.pixels > 0 && d.pixels < 320 * 240, "redrew {} pixels", d.pixels);
    let mut same = Counter { pixels: 0 };
    dash.render(&mut same, &locked_view(Lang::En, Screen::Air, 10)).unwrap();
    assert_eq!(same.pixels, 0);
    let mut tick = Counter { pixels: 0 };
    dash.render(&mut tick, &locked_view(Lang::En, Screen::Overview, 9)).unwrap();
    assert!(tick.pixels > 0 && tick.pixels < 320 * 100, "redrew {} pixels", tick.pixels);
    // Back to a code: the digits come back.
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &login_view(Lang::En, Screen::Overview, 120)).unwrap();
    assert!(d.pixels > 0 && d.pixels < 320 * 240, "redrew {} pixels", d.pixels);
}
