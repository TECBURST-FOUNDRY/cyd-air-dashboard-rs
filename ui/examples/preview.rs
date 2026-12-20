//! Renders every screen with sample data into PNG files:
//! `cargo run --example preview -- <output dir>`

use cyd_core::{air::SensorState, text::Lang, time::LocalDateTime};
use cyd_ui::{
    screens::Dashboard,
    view::{
        Air, Climate, Connection, DeviceInfo, Forecast, LoginCode, LoginScreen, Screen, SetupInfo, SunEvent,
        View, Weather, WeatherReason,
    },
};
use embedded_graphics::{pixelcolor::Rgb565, prelude::*};
use embedded_graphics_simulator::{OutputSettingsBuilder, SimulatorDisplay};
use heapless::{String, Vec};

fn s<const N: usize>(t: &str) -> String<N> {
    let mut x = String::new();
    x.push_str(t).unwrap();
    x
}

fn sample(lang: Lang, screen: Screen) -> View {
    let mut forecast = Vec::new();
    for (hour, temp, pop, icon) in
        [(5, 8.0, 0.0, b"03"), (8, 9.2, 0.35, b"10"), (11, 11.4, 0.31, b"10"), (14, 12.0, 0.2, b"04")]
    {
        forecast.push(Forecast { hour, temp, pop, icon: *icon }).unwrap();
    }
    View {
        lang,
        screen,
        clock: Some(LocalDateTime {
            year: 2026,
            month: 10,
            day: 18,
            hour: 1,
            minute: 56,
            second: 0,
            weekday: 0,
            is_dst: true,
        }),
        connection: Connection::Online,
        climate: Some(Climate { temperature: 20.7, humidity: 71.0 }),
        air: Air { state: SensorState::Ok, eco2: 629, tvoc: 152, warmup_minutes_left: 0 },
        weather: Ok(Weather {
            temperature: 8.4,
            feels_like: 7.1,
            humidity: 90,
            wind: 1.9,
            description: s(if lang == Lang::De { "mäßig bewölkt" } else { "scattered clouds" }),
            sun: Some(SunEvent { rise: true, hour: 7, minute: 57 }),
            forecast,
        }),
        city: s("Berlin"),
        device: DeviceInfo {
            url: s("http://192.168.1.50/"),
            network: s("Home WiFi"),
            rssi: Some(-55),
            version: "0.1.0",
            hotspot: None,
        },
        setup: None,
        login: None,
    }
}

fn setup_sample() -> View {
    let mut v = sample(Lang::De, Screen::Overview);
    v.setup = Some(SetupInfo { ssid: s("CYD-Air-1A2B"), url: s("http://192.168.4.1/") });
    v
}

fn save(view: &View, path: &str) {
    let mut display = SimulatorDisplay::<Rgb565>::new(Size::new(320, 240));
    let mut dash = Dashboard::new();
    dash.render(&mut display, view).unwrap();
    display.to_rgb_output_image(&OutputSettingsBuilder::new().build()).save_png(path).unwrap();
    println!("{path}");
}

fn main() {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("usage: cargo run --example preview -- <output dir>");
        std::process::exit(2);
    };
    std::fs::create_dir_all(&dir).expect("cannot create the output directory");
    for lang in [Lang::En, Lang::De] {
        let tag = if lang == Lang::De { "de" } else { "en" };
        for (screen, name) in [
            (Screen::Overview, "overview"),
            (Screen::Air, "air"),
            (Screen::Weather, "weather"),
            (Screen::Device, "device"),
        ] {
            save(&sample(lang, screen), &format!("{dir}/{name}-{tag}.png"));
        }
        let mut setup = sample(lang, Screen::Overview);
        setup.setup = Some(SetupInfo { ssid: s("CYD-Air-1A2B"), url: s("http://192.168.4.1/") });
        save(&setup, &format!("{dir}/setup-{tag}.png"));
        let mut login = sample(lang, Screen::Weather);
        login.login = Some(LoginScreen::Code(LoginCode { code: 12_345, seconds_left: 102 }));
        save(&login, &format!("{dir}/login-{tag}.png"));
        let mut locked = sample(lang, Screen::Weather);
        locked.login = Some(LoginScreen::Locked { minutes_left: 10 });
        save(&locked, &format!("{dir}/login-locked-{tag}.png"));
    }
    // Edge cases: warming up and offline, stuffy air
    let mut warm = sample(Lang::En, Screen::Overview);
    warm.air = Air { state: SensorState::WarmUp, eco2: 0, tvoc: 0, warmup_minutes_left: 2 };
    warm.connection = Connection::Offline;
    warm.weather = Err((WeatherReason::NoWifi, None));
    save(&warm, &format!("{dir}/overview-warmup-offline.png"));
    let mut stuffy = sample(Lang::En, Screen::Air);
    stuffy.air.eco2 = 1650;
    stuffy.air.tvoc = 700;
    save(&stuffy, &format!("{dir}/air-stuffy.png"));
    let mut offline = sample(Lang::En, Screen::Device);
    offline.connection = Connection::Offline;
    offline.device = DeviceInfo {
        url: String::new(),
        network: String::new(),
        rssi: None,
        version: "0.1.0",
        hotspot: None,
    };
    save(&offline, &format!("{dir}/device-offline.png"));
    let mut weak = sample(Lang::De, Screen::Device);
    weak.device.rssi = Some(-78);
    weak.device.url = s("http://cyd-air-quality-living-room.local/");
    save(&weak, &format!("{dir}/device-weak-long.png"));
    for lang in [Lang::En, Lang::De] {
        let mut fallback = sample(lang, Screen::Device);
        fallback.connection = Connection::Offline;
        fallback.device = DeviceInfo {
            url: String::new(),
            network: String::new(),
            rssi: None,
            version: "0.1.0",
            hotspot: Some(SetupInfo { ssid: s("CYD-Air-1A2B"), url: s("http://192.168.4.1/") }),
        };
        let tag = if lang == Lang::De { "de" } else { "en" };
        save(&fallback, &format!("{dir}/device-fallback-hotspot-{tag}.png"));
    }
    let mut login_setup = setup_sample();
    login_setup.login = Some(LoginScreen::Code(LoginCode { code: 987_654, seconds_left: 7 }));
    save(&login_setup, &format!("{dir}/login-over-setup.png"));
}
