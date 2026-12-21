//! Writes every settings page with sample data as HTML files, to look at the
//! web interface without a device:
//!
//! `cargo run --example web_preview -- target/web-preview`

use cyd_core::{
    air::SensorState,
    nearby::{Kind, Nearby},
    settings::{Location, Network, Settings},
    text::Lang,
    web::{self, LoginView, Notice, Page, PageInfo, Room, STYLE, ScanView},
};
use heapless::String;
use std::{fs, io, path::Path};

const PAGE_MAX: usize = 12 * 1024;

fn text<const N: usize>(s: &str) -> String<N> {
    String::try_from(s).expect("sample fits")
}

fn write(dir: &Path, name: &str, page: &str) -> io::Result<()> {
    let (before, after) = web::split_at_style(page).expect("a page has a place for the style");
    fs::write(dir.join(name), format!("{before}{STYLE}{after}"))
}

fn main() -> io::Result<()> {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "target/web-preview".into());
    let dir = Path::new(&dir);
    fs::create_dir_all(dir)?;

    let mut settings = Settings {
        owm_key: text("sample"),
        location: Location::Fixed { city: text("Berlin"), latitude: 52.52, longitude: 13.4 },
        ..Settings::default()
    };
    for (ssid, password) in [("Home", "sample-password"), ("Caf\u{e9} & Bar", "")] {
        let network = Network { ssid: text(ssid), password: text(password) };
        settings.networks.push(network).expect("sample fits");
    }
    let near = |ssid, rssi, kind| Nearby { ssid: text(ssid), rssi, kind };
    let list = [
        near("Home", -48, Kind::Password),
        near("Hotel Guest", -61, Kind::Open),
        near("Neighbour with a very long name", -70, Kind::Password),
        near("Campus", -84, Kind::Unsupported),
    ];
    let info = PageInfo {
        version: env!("CARGO_PKG_VERSION"),
        address: "http://192.168.1.52/",
        network: Some("Home"),
        signal: Some(-48),
        notice: None,
        scan: Some(ScanView { list: &list, age_secs: Some(12), failed: false }),
        room: Some(Room { climate: Some((21.5, 47.0)), state: SensorState::Ok, eco2: 640, tvoc: 82 }),
    };

    let mut page: String<PAGE_MAX> = String::new();
    for (lang, code) in [(Lang::En, "en"), (Lang::De, "de")] {
        for p in Page::ALL {
            web::write_page_fitting(&mut page, p, lang, &settings, &info).expect("page fits");
            let name = if p == Page::Home { "home" } else { &p.path()[1..] };
            write(dir, &format!("{code}-{name}.html"), &page)?;
        }
        let saved = PageInfo { notice: Some(Notice::Saved), ..info };
        web::write_page_fitting(&mut page, Page::Alarm, lang, &settings, &saved).expect("page fits");
        write(dir, &format!("{code}-saved.html"), &page)?;
        for (view, name) in [
            (LoginView::Start, "login"),
            (LoginView::Wrong { attempts_left: 4 }, "login-code"),
            (LoginView::Locked { minutes_left: 9 }, "login-locked"),
        ] {
            page.clear();
            web::write_login(&mut page, lang, view, &info).expect("page fits");
            write(dir, &format!("{code}-{name}.html"), &page)?;
        }
    }
    println!("wrote {}", dir.display());
    Ok(())
}
