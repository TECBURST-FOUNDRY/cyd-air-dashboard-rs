//! Renders every screen on the host and checks the incremental redraw.

use cyd_core::{air::SensorState, text::Lang, time::LocalDateTime};
use cyd_ui::{
    screens::Dashboard,
    view::{Air, Climate, Connection, Forecast, Screen, SunEvent, View, Weather, WeatherReason},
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
        alarm: false,
    }
}

#[test]
fn every_screen_renders_in_every_language() {
    for lang in [Lang::En, Lang::De] {
        for screen in [Screen::Overview, Screen::Air, Screen::Weather] {
            let mut d = Counter { pixels: 0 };
            Dashboard::new().render(&mut d, &view(lang, screen)).unwrap();
            assert!(d.pixels >= 320 * 240, "{lang:?} {screen:?} drew {}", d.pixels);
        }
    }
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
        for screen in [Screen::Overview, Screen::Air, Screen::Weather] {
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
fn alarm_frame_blinks() {
    let mut dash = Dashboard::new();
    let mut v = view(Lang::En, Screen::Air);
    v.air.eco2 = 1600;
    v.alarm = true;
    dash.render(&mut Counter { pixels: 0 }, &v).unwrap();
    // Same data, but the frame toggles on every render while the alarm lasts.
    let mut d = Counter { pixels: 0 };
    dash.render(&mut d, &v).unwrap();
    assert!(d.pixels > 0);
}
