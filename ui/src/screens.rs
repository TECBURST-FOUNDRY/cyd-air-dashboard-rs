//! The screens: overview, air quality, weather, device, the first-setup
//! screen that replaces them while the device has no WiFi to join, and the
//! login screen that replaces everything while someone logs in to the
//! settings.
//!
//! [`Dashboard::render`] draws a [`View`]. Every changing area is a region
//! with a hash of what it shows (text, colour, value); a region is cleared
//! and drawn again only when that hash changes, so nothing flickers and the
//! SPI bus stays idle most of the time. Static parts (panels, labels) are
//! drawn once per screen switch.
//!
//! Layout values are cap heights: `y` is the top of a capital letter.

use core::fmt::Write as _;

use cyd_core::{
    air::{
        AirLevel, HumidityLevel, SensorState, TempLevel, rate_air, rate_eco2, rate_humidity, rate_room_temp,
        rate_tvoc,
    },
    format,
    text::{Lang, Strings, forecast_label, strings},
};
use embedded_graphics::{
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{Circle, CornerRadii, Line, PrimitiveStyle, Rectangle, RoundedRectangle, Triangle},
};
use heapless::String;

use crate::{
    font::{Align, Font, NUMBERS, SMALL, TITLE, TextStyle, draw_text},
    qr::{draw_qr, qr_size, wifi_join},
    theme,
    view::{
        Air, Climate, Connection, DeviceInfo, LoginCode, LoginScreen, Screen, SetupInfo, View, WeatherReason,
    },
};

const W: i32 = 320;
const DOTS_Y: i32 = 233;

/// Changing areas. Each has its own hash.
#[derive(Clone, Copy)]
enum Region {
    Title,
    Clock,
    Status,
    Dots,
    OutHum,
    OutTemp,
    OutInfo,
    InHum,
    InTemp,
    InInfo,
    AirName,
    AirAdvice,
    AirScale,
    AirValues,
    Cell0,
    Cell1,
    Cell2,
    Cell3,
    WxTemp,
    WxDesc,
    WxDetails,
    WxForecast,
    DevInfo,
    DevQr,
    DevNet,
    SetupQr,
    SetupSteps,
    LoginText,
    LoginCode,
    LoginTime,
}

const REGIONS: usize = Region::LoginTime as usize + 1;

/// FNV-1a, enough to notice a change.
#[derive(Clone, Copy)]
struct Hasher(u32);

impl Hasher {
    fn new() -> Self {
        Self(0x811C_9DC5)
    }

    fn bytes(mut self, data: &[u8]) -> Self {
        for b in data {
            self.0 ^= u32::from(*b);
            self.0 = self.0.wrapping_mul(0x0100_0193);
        }
        // separator, so "ab"+"c" differs from "a"+"bc"
        self.0 ^= 0xFF;
        self.0 = self.0.wrapping_mul(0x0100_0193);
        self
    }

    fn str(self, s: &str) -> Self {
        self.bytes(s.as_bytes())
    }

    fn color(self, c: Rgb565) -> Self {
        self.bytes(&[c.r(), c.g(), c.b()])
    }

    fn num(self, n: i32) -> Self {
        self.bytes(&n.to_le_bytes())
    }
}

/// What is on screen: one of the four screens, the setup screen or the login
/// screen.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    Screen(Screen),
    Setup,
    Login,
}

/// Draw state: which screen is up and what each region shows.
pub struct Dashboard {
    screen: Option<Shown>,
    hashes: [Option<u32>; REGIONS],
}

impl Default for Dashboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Dashboard {
    /// Nothing drawn yet; the first [`Self::render`] draws everything.
    #[must_use]
    pub const fn new() -> Self {
        Self { screen: None, hashes: [None; REGIONS] }
    }

    /// Forgets what is on screen, e.g. after the backlight was off.
    pub fn invalidate(&mut self) {
        self.screen = None;
    }

    /// Draws `view`, touching only regions whose content changed.
    pub fn render<D: DrawTarget<Color = Rgb565>>(&mut self, d: &mut D, view: &View) -> Result<(), D::Error> {
        let shown = if view.login.is_some() {
            Shown::Login
        } else if view.setup.is_some() {
            Shown::Setup
        } else {
            Shown::Screen(view.screen)
        };
        if self.screen != Some(shown) {
            d.clear(theme::BG)?;
            self.hashes = [None; REGIONS];
            self.screen = Some(shown);
            match shown {
                Shown::Screen(Screen::Overview) => overview_chrome(d, view.lang)?,
                Shown::Screen(Screen::Air) => air_chrome(d, view.lang)?,
                Shown::Screen(Screen::Weather) => weather_chrome(d)?,
                Shown::Screen(Screen::Device) => device_chrome(d)?,
                Shown::Setup | Shown::Login => panel(d, 4, 34, 312, 192)?,
            }
        }
        self.header(d, view, shown)?;
        match (shown, &view.setup, &view.login) {
            (Shown::Screen(Screen::Overview), ..) => self.overview(d, view)?,
            (Shown::Screen(Screen::Air), ..) => self.air(d, view)?,
            (Shown::Screen(Screen::Weather), ..) => self.weather(d, view)?,
            (Shown::Screen(Screen::Device), ..) => self.device(d, view.lang, &view.device)?,
            (Shown::Setup, Some(setup), _) => self.setup(d, view.lang, setup)?,
            (Shown::Login, _, Some(LoginScreen::Code(login))) => self.login(d, view.lang, *login)?,
            (Shown::Login, _, Some(LoginScreen::Locked { minutes_left })) => {
                self.login_locked(d, view.lang, *minutes_left)?;
            }
            (Shown::Setup, None, _) | (Shown::Login, _, None) => {}
        }
        if let Shown::Screen(screen) = shown {
            self.dots(d, screen)?;
        }
        Ok(())
    }

    /// `true` (and the area cleared) when the region's content changed.
    fn changed<D: DrawTarget<Color = Rgb565>>(
        &mut self,
        d: &mut D,
        region: Region,
        hash: Hasher,
        area: Rectangle,
        bg: Rgb565,
    ) -> Result<bool, D::Error> {
        let slot = &mut self.hashes[region as usize];
        if *slot == Some(hash.0) {
            return Ok(false);
        }
        *slot = Some(hash.0);
        d.fill_solid(&area, bg)?;
        Ok(true)
    }

    // ── Header ────────────────────────────────────────────────────────

    fn header<D: DrawTarget<Color = Rgb565>>(
        &mut self,
        d: &mut D,
        view: &View,
        shown: Shown,
    ) -> Result<(), D::Error> {
        let s = strings(view.lang);
        let title = match shown {
            Shown::Screen(Screen::Overview) => s.title_overview,
            Shown::Screen(Screen::Air) => s.title_air,
            Shown::Screen(Screen::Weather) => s.title_weather,
            Shown::Screen(Screen::Device) => s.title_device,
            Shown::Setup => s.title_setup,
            Shown::Login => s.title_login,
        };
        if self.changed(d, Region::Title, Hasher::new().str(title), rect(4, 2, 140, 28), theme::BG)? {
            text(d, &TITLE, title, 8, 9, Align::Left, theme::HEADER, theme::BG)?;
        }

        let clock = view.clock.map_or_else(|| fixed("--:--"), |t| format::clock(t.hour, t.minute));
        if self.changed(d, Region::Clock, Hasher::new().str(&clock), rect(238, 2, 62, 28), theme::BG)? {
            text(d, &TITLE, &clock, 298, 9, Align::Right, theme::TEXT, theme::BG)?;
        }

        let (info, info_color, dot) = match view.connection {
            Connection::Online => (
                view.clock
                    .map_or_else(|| fixed(""), |t| format::date(t.weekday, t.day, t.month0(), view.lang)),
                theme::TEXT_DIM,
                theme::GOOD,
            ),
            Connection::Degraded => (fixed(s.offline), theme::WARN, theme::WARN),
            Connection::Offline => (fixed(s.offline), theme::BAD, theme::BAD),
        };
        let hash = Hasher::new().str(&info).color(info_color).color(dot);
        if self.changed(d, Region::Status, hash, rect(146, 2, 92, 28), theme::BG)? {
            let shown = fit(&SMALL, &info, 88);
            text(d, &SMALL, &shown, 234, 11, Align::Right, info_color, theme::BG)?;
            // The dot sits outside the cleared area; a filled circle fully
            // replaces the previous one.
            Circle::with_center(Point::new(W - 10, 15), 11)
                .into_styled(PrimitiveStyle::with_fill(dot))
                .draw(d)?;
        }
        Ok(())
    }

    fn dots<D: DrawTarget<Color = Rgb565>>(&mut self, d: &mut D, screen: Screen) -> Result<(), D::Error> {
        let hash = Hasher::new().num(screen.index() as i32);
        if !self.changed(d, Region::Dots, hash, rect(120, DOTS_Y - 6, 80, 13), theme::BG)? {
            return Ok(());
        }
        let count = Screen::COUNT as i32;
        for i in 0..count {
            let center = Point::new(W / 2 - 10 * (count - 1) + 20 * i, DOTS_Y);
            if i as usize == screen.index() {
                Circle::with_center(center, 11)
                    .into_styled(PrimitiveStyle::with_fill(theme::HEADER))
                    .draw(d)?;
            } else {
                Circle::with_center(center, 9)
                    .into_styled(PrimitiveStyle::with_stroke(theme::TEXT_DIM, 1))
                    .draw(d)?;
            }
        }
        Ok(())
    }

    // ── Overview ──────────────────────────────────────────────────────

    fn overview<D: DrawTarget<Color = Rgb565>>(&mut self, d: &mut D, view: &View) -> Result<(), D::Error> {
        let lang = view.lang;
        let s = strings(lang);

        // Outside
        let (out_valid, out_temp, out_hum, out_info): (bool, f32, f32, String<64>) = match &view.weather {
            Ok(w) => (true, w.temperature, f32::from(w.humidity), format::capitalize_first(&w.description)),
            Err((reason, _)) => (false, 0.0, 0.0, fixed64(reason_text(s, *reason))),
        };
        self.column(d, OverviewColumn::Outside, out_valid, out_temp, out_hum, &out_info, theme::TEXT)?;

        // Inside
        let (in_info, in_color) = match view.climate {
            Some(c) => {
                let level = rate_humidity(c.humidity);
                let mut info: String<64> = String::new();
                if level == HumidityLevel::Ideal {
                    let _ = info.push_str(s.humidity_ideal_info);
                } else {
                    let _ = write!(info, "{}{}", s.humidity_info_prefix, level.word(lang));
                }
                (info, humidity_color(level))
            }
            None => (fixed64(s.inside_no_data), theme::WARN),
        };
        let (t, h) = view.climate.map_or((0.0, 0.0), |c| (c.temperature, c.humidity));
        self.column(d, OverviewColumn::Inside, view.climate.is_some(), t, h, &in_info, in_color)?;

        // Air
        let air = air_view(&view.air, lang);
        let hash = Hasher::new().str(air.name).color(air.color);
        if self.changed(d, Region::AirName, hash, rect(10, 129, 174, 30), theme::PANEL)? {
            let name = fit(&TITLE, air.name, 172);
            text(d, &TITLE, &name, 12, 136, Align::Left, air.color, theme::PANEL)?;
        }
        let hash = Hasher::new().str(air.advice).color(air.color);
        if self.changed(d, Region::AirAdvice, hash, rect(186, 129, 126, 26), theme::PANEL)? {
            let advice = fit(&SMALL, air.advice, 122);
            text(d, &SMALL, &advice, 308, 138, Align::Right, air.color, theme::PANEL)?;
        }
        let hash = Hasher::new().num(air.level.map_or(-1, |l| l.position() as i32));
        if self.changed(d, Region::AirScale, hash, rect(SCALE_X - 2, 159, SCALE_W + 4, 24), theme::PANEL)? {
            scale(d, 172, air.level)?;
        }

        let a = &view.air;
        let (left, right, lc, rc): (String<64>, String<64>, Rgb565, Rgb565) = if air.level.is_some() {
            (
                format::with_number(s.eco2_summary, a.eco2),
                format::with_number(s.tvoc_summary, a.tvoc),
                level_color(rate_eco2(a.eco2)),
                level_color(rate_tvoc(a.tvoc)),
            )
        } else {
            (air.detail.clone(), String::new(), theme::TEXT_DIM, theme::TEXT_DIM)
        };
        let hash = Hasher::new().str(&left).str(&right).color(lc).color(rc);
        if self.changed(d, Region::AirValues, hash, rect(8, 186, 304, 24), theme::PANEL)? {
            let shown = if right.is_empty() { fit(&SMALL, &left, 296) } else { left.clone() };
            text(d, &SMALL, &shown, 12, 192, Align::Left, lc, theme::PANEL)?;
            if !right.is_empty() {
                text(d, &SMALL, &right, 308, 192, Align::Right, rc, theme::PANEL)?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments, reason = "one call per column, values are plain")]
    fn column<D: DrawTarget<Color = Rgb565>>(
        &mut self,
        d: &mut D,
        which: OverviewColumn,
        valid: bool,
        temperature: f32,
        humidity: f32,
        info: &str,
        info_color: Rgb565,
    ) -> Result<(), D::Error> {
        let (x, regions) = match which {
            OverviewColumn::Outside => (4, [Region::OutHum, Region::OutTemp, Region::OutInfo]),
            OverviewColumn::Inside => (162, [Region::InHum, Region::InTemp, Region::InInfo]),
        };
        let cx = x + PANEL_W / 2;

        let hum = if valid { format::percent(humidity, true) } else { fixed("--") };
        if self.changed(
            d,
            regions[0],
            Hasher::new().str(&hum),
            rect(x + 84, 36, PANEL_W - 88, 24),
            theme::PANEL,
        )? {
            let w = SMALL.width(&hum) as i32;
            text(d, &SMALL, &hum, x + PANEL_W - 8, 42, Align::Right, theme::HUMIDITY, theme::PANEL)?;
            drop_icon(d, x + PANEL_W - 8 - w - 8, 41, theme::HUMIDITY)?;
        }

        let mut big: String<16> = String::new();
        if valid {
            let _ = write!(big, "{}", format::round_to_int(temperature));
        } else {
            let _ = big.push_str("--");
        }
        if self.changed(
            d,
            regions[1],
            Hasher::new().str(&big),
            rect(x + 3, 60, PANEL_W - 6, 44),
            theme::PANEL,
        )? {
            let w = NUMBERS.width(&big) as i32;
            let color = if valid { theme::TEMP } else { theme::TEXT_DIM };
            text(d, &NUMBERS, &big, cx - 10, 62, Align::Center, color, theme::PANEL)?;
            text(d, &SMALL, "°C", cx - 10 + w / 2 + 3, 64, Align::Left, theme::TEXT_DIM, theme::PANEL)?;
        }

        let hash = Hasher::new().str(info).color(info_color);
        if self.changed(d, regions[2], hash, rect(x + 3, 104, PANEL_W - 6, 22), theme::PANEL)? {
            let shown = fit(&SMALL, info, (PANEL_W - 12) as u32);
            text(d, &SMALL, &shown, cx, 110, Align::Center, info_color, theme::PANEL)?;
        }
        Ok(())
    }

    // ── Device ────────────────────────────────────────────────────────

    fn device<D: DrawTarget<Color = Rgb565>>(
        &mut self,
        d: &mut D,
        lang: Lang,
        info: &DeviceInfo,
    ) -> Result<(), D::Error> {
        let s = strings(lang);
        let linked = !info.url.is_empty();

        // While the fallback hotspot is open the panel shows how to join it
        // instead of the settings address.
        let hotspot = info.hotspot.as_ref().filter(|_| !linked);
        let (hot_ssid, hot_url) = hotspot.map_or(("", ""), |h| (h.ssid.as_str(), h.url.as_str()));
        let shows_code = linked || hotspot.is_some();

        // Texts beside the QR code. Drawn before the QR region, which spans
        // the whole panel while there is nothing to join and shows the message.
        let hash = Hasher::new()
            .str(&info.url)
            .str(s.device_heading)
            .str(s.device_hint)
            .str(hot_ssid)
            .str(hot_url)
            .str(s.setup_step_join)
            .str(s.setup_step_open);
        if self.changed(d, Region::DevInfo, hash, rect(DEV_TEXT_X - 4, 38, 180, 120), theme::PANEL)? {
            if let Some(h) = hotspot {
                // "Scan or join the WiFi", the name, "Open", the address.
                let (l1, l2): (String<64>, String<64>) =
                    format::wrap_two_lines(s.setup_step_join, DEV_TEXT_W, |t| SMALL.width(t));
                let mut y = 46;
                text(d, &SMALL, &l1, DEV_TEXT_X, y, Align::Left, theme::TEXT_DIM, theme::PANEL)?;
                if !l2.is_empty() {
                    y += 18;
                    text(d, &SMALL, &l2, DEV_TEXT_X, y, Align::Left, theme::TEXT_DIM, theme::PANEL)?;
                }
                let name: String<64> = fit(&TITLE, &h.ssid, DEV_TEXT_W);
                text(d, &TITLE, &name, DEV_TEXT_X, y + 20, Align::Left, theme::HEADER, theme::PANEL)?;
                text(
                    d,
                    &SMALL,
                    s.setup_step_open,
                    DEV_TEXT_X,
                    y + 48,
                    Align::Left,
                    theme::TEXT_DIM,
                    theme::PANEL,
                )?;
                let url: String<64> = fit(&TITLE, display_url(&h.url), DEV_TEXT_W);
                text(d, &TITLE, &url, DEV_TEXT_X, y + 66, Align::Left, theme::HEADER, theme::PANEL)?;
            } else if linked {
                text(d, &TITLE, s.device_heading, DEV_TEXT_X, 46, Align::Left, theme::TEXT, theme::PANEL)?;
                let (l1, l2): (String<64>, String<64>) =
                    format::wrap_two_lines(s.device_hint, DEV_TEXT_W, |t| SMALL.width(t));
                text(d, &SMALL, &l1, DEV_TEXT_X, 76, Align::Left, theme::TEXT_DIM, theme::PANEL)?;
                text(d, &SMALL, &l2, DEV_TEXT_X, 94, Align::Left, theme::TEXT_DIM, theme::PANEL)?;
                // The address in big letters, without "http://" and the final
                // slash; every browser accepts it that way. Falls back to the
                // small font when it is too long for the big one.
                let short = display_url(&info.url);
                if TITLE.width(short) <= DEV_TEXT_W {
                    text(d, &TITLE, short, DEV_TEXT_X, 124, Align::Left, theme::HEADER, theme::PANEL)?;
                } else {
                    text(
                        d,
                        &SMALL,
                        &fit(&SMALL, short, DEV_TEXT_W),
                        DEV_TEXT_X,
                        126,
                        Align::Left,
                        theme::HEADER,
                        theme::PANEL,
                    )?;
                }
            }
        }

        let hash = Hasher::new().str(&info.url).str(hot_ssid).num(i32::from(shows_code)).str(if shows_code {
            ""
        } else {
            s.device_no_wifi
        });
        let area = if shows_code { rect(8, 38, 120, 120) } else { rect(8, 38, 304, 120) };
        if self.changed(d, Region::DevQr, hash, area, theme::PANEL)? {
            if shows_code {
                // The address of the settings page, or a code that joins the hotspot.
                let content: String<96> = if hotspot.is_some() {
                    wifi_join(hot_ssid)
                } else {
                    let mut c = String::new();
                    let _ = c.push_str(&info.url);
                    c
                };
                let size = qr_size(&content, DEV_QR_MAX);
                let offset = ((DEV_QR_MAX - size) / 2) as i32;
                draw_qr(d, &content, Point::new(10 + offset, 40 + offset), DEV_QR_MAX)?;
            } else {
                let (l1, l2): (String<64>, String<64>) =
                    format::wrap_two_lines(s.device_no_wifi, 290, |t| TITLE.width(t));
                text(d, &TITLE, &l1, W / 2, 84, Align::Center, theme::WARN, theme::PANEL)?;
                text(d, &TITLE, &l2, W / 2, 110, Align::Center, theme::WARN, theme::PANEL)?;
            }
        }

        // Network, signal, firmware
        let network: &str = if info.network.is_empty() { "--" } else { &info.network };
        let (signal, signal_color): (String<48>, Rgb565) = match info.rssi {
            Some(rssi) => {
                let (word, color) = signal_quality(s, rssi);
                let mut t = String::new();
                let _ = write!(t, "{}{} ({} dBm)", s.signal_prefix, word, rssi);
                (t, color)
            }
            None => {
                let mut t = String::new();
                let _ = write!(t, "{}--", s.signal_prefix);
                (t, theme::TEXT_DIM)
            }
        };
        let hash = Hasher::new()
            .str(network)
            .str(&signal)
            .color(signal_color)
            .str(info.version)
            .str(s.device_network)
            .str(s.device_version);
        if self.changed(d, Region::DevNet, hash, rect(8, 168, 304, 54), theme::PANEL)? {
            let prefix_w = SMALL.width(s.device_network);
            text(d, &SMALL, s.device_network, 12, 176, Align::Left, theme::TEXT_DIM, theme::PANEL)?;
            let name = fit(&SMALL, network, 296 - prefix_w);
            text(d, &SMALL, &name, 12 + prefix_w as i32, 176, Align::Left, theme::TEXT, theme::PANEL)?;

            text(d, &SMALL, &signal, 12, 202, Align::Left, signal_color, theme::PANEL)?;
            let mut version: String<48> = String::new();
            let _ = write!(version, "{}{}", s.device_version, info.version);
            text(d, &SMALL, &version, 308, 202, Align::Right, theme::TEXT_DIM, theme::PANEL)?;
        }
        Ok(())
    }

    // ── Setup ─────────────────────────────────────────────────────────

    fn setup<D: DrawTarget<Color = Rgb565>>(
        &mut self,
        d: &mut D,
        lang: Lang,
        info: &SetupInfo,
    ) -> Result<(), D::Error> {
        let s = strings(lang);

        let hash = Hasher::new().str(&info.ssid);
        if self.changed(d, Region::SetupQr, hash, rect(8, 38, 128, 184), theme::PANEL)? {
            let join = wifi_join(&info.ssid);
            let size = qr_size(&join, SETUP_QR_MAX);
            let top = 38 + ((184 - size as i32) / 2).max(0);
            let left = 8 + ((128 - size as i32) / 2).max(0);
            draw_qr(d, &join, Point::new(left, top), SETUP_QR_MAX)?;
        }

        let hash = Hasher::new()
            .str(&info.ssid)
            .str(&info.url)
            .str(s.setup_step_join)
            .str(s.setup_step_open)
            .str(s.setup_step_enter);
        if self.changed(d, Region::SetupSteps, hash, rect(138, 38, 174, 184), theme::PANEL)? {
            // Each step: a label of one or two lines and, for the first two,
            // a value in bold below it. Stacked with equal gaps and centred
            // vertically in the panel.
            let value_1: String<64> = fit(&TITLE, &info.ssid, SETUP_TEXT_W);
            let value_2: String<64> = fit(&TITLE, display_url(&info.url), SETUP_TEXT_W);
            let steps: [(&str, Option<&str>); 3] = [
                (s.setup_step_join, Some(&value_1)),
                (s.setup_step_open, Some(&value_2)),
                (s.setup_step_enter, None),
            ];
            let wrapped = steps.map(|(label, value)| {
                let (l1, l2) = format::wrap_two_lines::<64>(label, SETUP_TEXT_W, |t| SMALL.width(t));
                (l1, l2, value)
            });
            // Offsets of the cap tops from the start of the block.
            let layout = |start: i32| {
                let mut y = start;
                let mut rows = [(0, 0, 0); 3];
                for (row, (_, l2, value)) in rows.iter_mut().zip(&wrapped) {
                    let second = y + 18;
                    let mut end = if l2.is_empty() { y + 11 } else { second + 11 };
                    let value_y = end + 8;
                    if value.is_some() {
                        end = value_y + 14;
                    }
                    *row = (y, second, value_y);
                    y = end + 26;
                }
                (rows, y - 26 - start)
            };
            let (_, height) = layout(0);
            let (rows, _) = layout(38 + (184 - height) / 2);
            for (n, ((l1, l2, value), (y, second, value_y))) in wrapped.iter().zip(rows).enumerate() {
                step_badge(d, n as u8 + 1, y)?;
                text(d, &SMALL, l1, SETUP_TEXT_X, y, Align::Left, theme::TEXT, theme::PANEL)?;
                text(d, &SMALL, l2, SETUP_TEXT_X, second, Align::Left, theme::TEXT, theme::PANEL)?;
                if let Some(value) = value {
                    text(d, &TITLE, value, SETUP_TEXT_X, value_y, Align::Left, theme::HEADER, theme::PANEL)?;
                }
            }
        }
        Ok(())
    }

    // ── Login ─────────────────────────────────────────────────────────

    fn login<D: DrawTarget<Color = Rgb565>>(
        &mut self,
        d: &mut D,
        lang: Lang,
        login: LoginCode,
    ) -> Result<(), D::Error> {
        let s = strings(lang);

        let hash = Hasher::new().str(s.login_hint).str(s.login_hint2);
        if self.changed(d, Region::LoginText, hash, rect(8, 38, 304, 56), theme::PANEL)? {
            let (l1, l2) = (fit(&SMALL, s.login_hint, 296), fit(&SMALL, s.login_hint2, 296));
            text(d, &SMALL, &l1, W / 2, 52, Align::Center, theme::TEXT, theme::PANEL)?;
            text(d, &SMALL, &l2, W / 2, 74, Align::Center, theme::TEXT, theme::PANEL)?;
        }

        let digits = format::login_code(login.code);
        let hash = Hasher::new().str(&digits);
        if self.changed(d, Region::LoginCode, hash, rect(8, 98, 304, 70), theme::PANEL)? {
            text(d, &NUMBERS, &digits, W / 2, 114, Align::Center, theme::HEADER, theme::PANEL)?;
        }

        let left = format::minutes_seconds(login.seconds_left);
        let hash = Hasher::new().str(s.login_valid).str(&left);
        if self.changed(d, Region::LoginTime, hash, rect(8, 176, 304, 36), theme::PANEL)? {
            let mut line: String<64> = String::new();
            let _ = write!(line, "{}{left}", s.login_valid);
            text(d, &SMALL, &line, W / 2, 188, Align::Center, theme::TEXT_DIM, theme::PANEL)?;
        }
        Ok(())
    }

    /// The lock notice, in the places of the code screen.
    fn login_locked<D: DrawTarget<Color = Rgb565>>(
        &mut self,
        d: &mut D,
        lang: Lang,
        minutes_left: u16,
    ) -> Result<(), D::Error> {
        let s = strings(lang);

        let hash = Hasher::new().str(s.login_locked).str(s.login_locked2);
        if self.changed(d, Region::LoginText, hash, rect(8, 38, 304, 56), theme::PANEL)? {
            let (l1, l2) = (fit(&SMALL, s.login_locked, 296), fit(&SMALL, s.login_locked2, 296));
            text(d, &SMALL, &l1, W / 2, 52, Align::Center, theme::TEXT, theme::PANEL)?;
            text(d, &SMALL, &l2, W / 2, 74, Align::Center, theme::TEXT, theme::PANEL)?;
        }

        let mut line: String<64> = String::new();
        let _ = write!(line, "{}{minutes_left}{}", s.login_unlocks, s.login_minutes);
        let hash = Hasher::new().str(&line);
        if self.changed(d, Region::LoginCode, hash, rect(8, 98, 304, 70), theme::PANEL)? {
            text(d, &TITLE, &fit(&TITLE, &line, 296), W / 2, 124, Align::Center, theme::WARN, theme::PANEL)?;
        }

        let hash = Hasher::new().str(s.login_restart);
        if self.changed(d, Region::LoginTime, hash, rect(8, 176, 304, 36), theme::PANEL)? {
            let l = fit(&SMALL, s.login_restart, 296);
            text(d, &SMALL, &l, W / 2, 188, Align::Center, theme::TEXT_DIM, theme::PANEL)?;
        }
        Ok(())
    }

    // ── Air quality ───────────────────────────────────────────────────

    fn air<D: DrawTarget<Color = Rgb565>>(&mut self, d: &mut D, view: &View) -> Result<(), D::Error> {
        let lang = view.lang;
        let s = strings(lang);
        let air = air_view(&view.air, lang);

        let hash = Hasher::new().str(air.name).color(air.color);
        if self.changed(d, Region::AirName, hash, rect(4, 34, 180, 30), theme::BG)? {
            text(d, &TITLE, &fit(&TITLE, air.name, 176), 8, 41, Align::Left, air.color, theme::BG)?;
        }
        let sub: &str = if air.level.is_some() { air.advice } else { &air.detail };
        let sub_color = if air.level.is_some() { air.color } else { theme::TEXT_DIM };
        let hash = Hasher::new().str(sub).color(sub_color);
        if self.changed(d, Region::AirAdvice, hash, rect(186, 34, 130, 30), theme::BG)? {
            // Long sensor messages do not fit beside the name: shortened here,
            // the full text is on the overview.
            text(d, &SMALL, &fit(&SMALL, sub, 126), 312, 43, Align::Right, sub_color, theme::BG)?;
        }
        let hash = Hasher::new().num(air.level.map_or(-1, |l| l.position() as i32));
        if self.changed(d, Region::AirScale, hash, rect(SCALE_X - 2, 63, SCALE_W + 4, 24), theme::BG)? {
            scale(d, 76, air.level)?;
        }

        let a = &view.air;
        let waiting = if a.state == SensorState::Missing { s.cell_no_sensor } else { s.cell_measuring };
        if air.level.is_some() {
            let (l2, lt) = (rate_eco2(a.eco2), rate_tvoc(a.tvoc));
            let co2: String<16> = number_unit(a.eco2, "ppm");
            let tvoc: String<16> = number_unit(a.tvoc, "ppb");
            self.cell(d, 0, s.cell_co2, &co2, level_color(l2), l2.word(lang), level_color(l2))?;
            self.cell(d, 1, s.cell_tvoc, &tvoc, level_color(lt), lt.word(lang), level_color(lt))?;
        } else {
            self.cell(d, 0, s.cell_co2, "-- ppm", theme::TEXT_DIM, waiting, theme::TEXT_DIM)?;
            self.cell(d, 1, s.cell_tvoc, "-- ppb", theme::TEXT_DIM, waiting, theme::TEXT_DIM)?;
        }
        match view.climate {
            Some(Climate { temperature, humidity }) => {
                let (tl, hl) = (rate_room_temp(temperature), rate_humidity(humidity));
                let t = format::temperature(temperature, true, 1, lang);
                let h = format::percent(humidity, true);
                self.cell(d, 2, s.cell_temperature, &t, theme::TEMP, tl.word(lang), temp_color(tl))?;
                self.cell(d, 3, s.cell_humidity, &h, theme::HUMIDITY, hl.word(lang), humidity_color(hl))?;
            }
            None => {
                let t = format::temperature(0.0, false, 1, lang);
                self.cell(d, 2, s.cell_temperature, &t, theme::TEXT_DIM, s.cell_no_reading, theme::WARN)?;
                self.cell(d, 3, s.cell_humidity, "-- %", theme::TEXT_DIM, s.cell_no_reading, theme::WARN)?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments, reason = "one call per cell, values are plain")]
    fn cell<D: DrawTarget<Color = Rgb565>>(
        &mut self,
        d: &mut D,
        index: usize,
        label: &str,
        value: &str,
        value_color: Rgb565,
        rating: &str,
        rating_color: Rgb565,
    ) -> Result<(), D::Error> {
        const REGIONS: [Region; 4] = [Region::Cell0, Region::Cell1, Region::Cell2, Region::Cell3];
        let (col, row) = ((index % 2) as i32, (index / 2) as i32);
        let x = 4 + col * CELL_W;
        let y = GRID_Y + row * CELL_H;
        let cx = x + CELL_W / 2;
        let hash = Hasher::new().str(value).color(value_color).str(rating).color(rating_color);
        if !self.changed(d, REGIONS[index], hash, rect(x + 3, y + 2, CELL_W - 6, CELL_H - 3), theme::PANEL)? {
            return Ok(());
        }
        text(d, &SMALL, label, cx, y + 8, Align::Center, theme::TEXT_DIM, theme::PANEL)?;
        text(d, &TITLE, value, cx, y + 30, Align::Center, value_color, theme::PANEL)?;
        text(d, &SMALL, rating, cx, y + 52, Align::Center, rating_color, theme::PANEL)?;
        Ok(())
    }

    // ── Weather ───────────────────────────────────────────────────────

    fn weather<D: DrawTarget<Color = Rgb565>>(&mut self, d: &mut D, view: &View) -> Result<(), D::Error> {
        let lang = view.lang;
        let s = strings(lang);

        // Big temperature and "feels like" / age of the data
        let (big, sub, sub_color): (String<16>, String<64>, Rgb565) = match &view.weather {
            Ok(w) => {
                let mut big = String::new();
                let _ = write!(big, "{}", format::round_to_int(w.temperature));
                let mut sub = String::new();
                let _ = write!(sub, "{}{}", s.feels_like, format::temperature(w.feels_like, true, 0, lang));
                (big, sub, theme::TEXT_DIM)
            }
            Err((_, as_of)) => {
                let mut sub = String::new();
                if let Some((h, m)) = as_of {
                    let _ = write!(sub, "{}{}", s.as_of, format::clock(*h, *m));
                }
                (fixed16("--"), sub, theme::WARN)
            }
        };
        let hash = Hasher::new().str(&big).str(&sub).color(sub_color);
        if self.changed(d, Region::WxTemp, hash, rect(4, 32, 152, 82), theme::BG)? {
            let valid = view.weather.is_ok();
            let w = NUMBERS.width(&big) as i32;
            text(
                d,
                &NUMBERS,
                &big,
                70,
                44,
                Align::Center,
                if valid { theme::TEMP } else { theme::TEXT_DIM },
                theme::BG,
            )?;
            text(d, &SMALL, "°C", 70 + w / 2 + 3, 46, Align::Left, theme::TEXT_DIM, theme::BG)?;
            text(d, &SMALL, &fit(&SMALL, &sub, 146), 78, 98, Align::Center, sub_color, theme::BG)?;
        }

        // Place and condition
        let desc: String<64> = match &view.weather {
            Ok(w) => format::capitalize_first(&w.description),
            Err((reason, _)) => fixed64(reason_text(s, *reason)),
        };
        let hash = Hasher::new().str(&view.city).str(&desc).num(i32::from(view.weather.is_ok()));
        if self.changed(d, Region::WxDesc, hash, rect(158, 32, 158, 82), theme::BG)? {
            text(d, &SMALL, &fit(&SMALL, &view.city, 152), 162, 40, Align::Left, theme::TEXT_DIM, theme::BG)?;
            if view.weather.is_ok() {
                let (l1, l2): (String<64>, String<64>) =
                    format::wrap_two_lines(&desc, 152, |t| TITLE.width(t));
                text(d, &TITLE, &l1, 162, 62, Align::Left, theme::TEXT, theme::BG)?;
                text(d, &TITLE, &l2, 162, 87, Align::Left, theme::TEXT, theme::BG)?;
            } else {
                text(d, &TITLE, s.no_data, 162, 62, Align::Left, theme::TEXT, theme::BG)?;
                text(d, &SMALL, &fit(&SMALL, &desc, 152), 162, 88, Align::Left, theme::WARN, theme::BG)?;
            }
        }

        // Wind | humidity | sun
        let ok = view.weather.as_ref().ok();
        let mut wind: String<32> = String::new();
        let _ = write!(wind, "{}{}", s.wind, format::wind(ok.map_or(0.0, |w| w.wind), ok.is_some()));
        let hum = format::percent(ok.map_or(0.0, |w| f32::from(w.humidity)), ok.is_some());
        let sun: String<16> = match ok.and_then(|w| w.sun) {
            Some(e) => {
                let mut t = String::new();
                let _ = write!(
                    t,
                    "{}{}",
                    if e.rise { s.sunrise } else { s.sunset },
                    format::clock(e.hour, e.minute)
                );
                t
            }
            None => fixed16("--:--"),
        };
        let hash = Hasher::new().str(&wind).str(&hum).str(&sun);
        if self.changed(d, Region::WxDetails, hash, rect(8, 118, 304, 24), theme::PANEL)? {
            // Columns sized to their content: wind 4..112, humidity 112..196, sun 196..316
            text(d, &SMALL, &fit(&SMALL, &wind, 104), 58, 124, Align::Center, theme::TEXT, theme::PANEL)?;
            let hw = SMALL.width(&hum) as i32 + 14;
            drop_icon(d, 154 - hw / 2 + 4, 123, theme::HUMIDITY)?;
            text(d, &SMALL, &hum, 154 - hw / 2 + 14, 124, Align::Left, theme::HUMIDITY, theme::PANEL)?;
            let sw = SMALL.width(&sun) as i32 + 16;
            sun_icon(d, 256 - sw / 2 + 6, 130, theme::TEMP)?;
            text(d, &SMALL, &sun, 256 - sw / 2 + 16, 124, Align::Left, theme::TEMP, theme::PANEL)?;
            for x in [112, 196] {
                Line::new(Point::new(x, 121), Point::new(x, 139))
                    .into_styled(PrimitiveStyle::with_stroke(theme::PANEL_LIGHT, 1))
                    .draw(d)?;
            }
        }

        // Forecast: time, temperature, condition, rain
        let mut hash = Hasher::new();
        let slots = ok.map_or(&[][..], |w| &w.forecast[..]);
        for f in slots {
            hash = hash
                .num(i32::from(f.hour))
                .num(format::round_to_int(f.temp))
                .bytes(&f.icon)
                .num(format::round_to_int(f.pop * 100.0));
        }
        hash = hash.num(i32::from(ok.is_some()));
        if self.changed(d, Region::WxForecast, hash, rect(6, 150, 308, 74), theme::PANEL)? {
            if slots.is_empty() {
                let msg = if ok.is_some() { s.forecast_loading } else { s.no_forecast };
                text(d, &SMALL, msg, W / 2, 182, Align::Center, theme::TEXT_DIM, theme::PANEL)?;
            } else {
                for (i, f) in slots.iter().enumerate() {
                    let cx = 4 + 78 * i as i32 + 39;
                    let code = core::str::from_utf8(&f.icon).unwrap_or("");
                    text(
                        d,
                        &SMALL,
                        &format::hour(f.hour, lang),
                        cx,
                        154,
                        Align::Center,
                        theme::TEXT_DIM,
                        theme::PANEL,
                    )?;
                    text(
                        d,
                        &TITLE,
                        &format::temperature(f.temp, true, 0, lang),
                        cx,
                        172,
                        Align::Center,
                        theme::TEXT,
                        theme::PANEL,
                    )?;
                    text(
                        d,
                        &SMALL,
                        forecast_label(code, lang),
                        cx,
                        193,
                        Align::Center,
                        forecast_color(code),
                        theme::PANEL,
                    )?;
                    if f.pop >= 0.1 {
                        let p = format::percent(f.pop * 100.0, true);
                        let pw = SMALL.width(&p) as i32 + 14;
                        umbrella_icon(d, cx - pw / 2 + 6, 207, theme::HUMIDITY, theme::PANEL)?;
                        text(
                            d,
                            &SMALL,
                            &p,
                            cx - pw / 2 + 14,
                            210,
                            Align::Left,
                            theme::HUMIDITY,
                            theme::PANEL,
                        )?;
                    } else {
                        text(d, &SMALL, s.dry, cx, 210, Align::Center, theme::TEXT_DIM, theme::PANEL)?;
                    }
                    if i > 0 {
                        Line::new(Point::new(4 + 78 * i as i32, 153), Point::new(4 + 78 * i as i32, 220))
                            .into_styled(PrimitiveStyle::with_stroke(theme::PANEL_LIGHT, 1))
                            .draw(d)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum OverviewColumn {
    Outside,
    Inside,
}

// ── Layout ────────────────────────────────────────────────────────────

const PANEL_W: i32 = 154;
const SCALE_X: i32 = 54;
const SCALE_W: i32 = 195;
const GRID_Y: i32 = 88;
const CELL_W: i32 = 156;
const CELL_H: i32 = 68;
const DEV_QR_MAX: u32 = 116;
const DEV_TEXT_X: i32 = 138;
const DEV_TEXT_W: u32 = 172;
const SETUP_QR_MAX: u32 = 124;
const SETUP_BADGE_X: i32 = 150;
const SETUP_TEXT_X: i32 = 168;
const SETUP_TEXT_W: u32 = 144;

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(w as u32, h as u32))
}

fn panel<D: DrawTarget<Color = Rgb565>>(d: &mut D, x: i32, y: i32, w: i32, h: i32) -> Result<(), D::Error> {
    RoundedRectangle::new(rect(x, y, w, h), CornerRadii::new(Size::new(6, 6)))
        .into_styled(PrimitiveStyle::with_fill(theme::PANEL))
        .draw(d)
}

fn overview_chrome<D: DrawTarget<Color = Rgb565>>(d: &mut D, lang: Lang) -> Result<(), D::Error> {
    let s = strings(lang);
    panel(d, 4, 34, PANEL_W, 92)?;
    panel(d, 162, 34, PANEL_W, 92)?;
    panel(d, 4, 128, 312, 86)?;
    text(d, &SMALL, s.outside, 12, 42, Align::Left, theme::HEADER, theme::PANEL)?;
    text(d, &SMALL, s.inside, 170, 42, Align::Left, theme::HEADER, theme::PANEL)?;
    scale_labels(d, 168, s, theme::PANEL)
}

fn air_chrome<D: DrawTarget<Color = Rgb565>>(d: &mut D, lang: Lang) -> Result<(), D::Error> {
    scale_labels(d, 72, strings(lang), theme::BG)?;
    panel(d, 4, GRID_Y, 312, 2 * CELL_H)?;
    Line::new(Point::new(W / 2, GRID_Y + 6), Point::new(W / 2, GRID_Y + 2 * CELL_H - 6))
        .into_styled(PrimitiveStyle::with_stroke(theme::PANEL_LIGHT, 1))
        .draw(d)?;
    Line::new(Point::new(12, GRID_Y + CELL_H), Point::new(W - 12, GRID_Y + CELL_H))
        .into_styled(PrimitiveStyle::with_stroke(theme::PANEL_LIGHT, 1))
        .draw(d)
}

fn weather_chrome<D: DrawTarget<Color = Rgb565>>(d: &mut D) -> Result<(), D::Error> {
    panel(d, 4, 116, 312, 28)?;
    panel(d, 4, 148, 312, 78)
}

fn device_chrome<D: DrawTarget<Color = Rgb565>>(d: &mut D) -> Result<(), D::Error> {
    panel(d, 4, 34, 312, 126)?;
    panel(d, 4, 164, 312, 62)
}

/// Numbered badge left of a step whose first line has its cap top at `cap_y`.
fn step_badge<D: DrawTarget<Color = Rgb565>>(d: &mut D, n: u8, cap_y: i32) -> Result<(), D::Error> {
    let center = Point::new(SETUP_BADGE_X, cap_y + 5);
    Circle::with_center(center, 20).into_styled(PrimitiveStyle::with_fill(theme::HEADER)).draw(d)?;
    let mut digit: String<4> = String::new();
    let _ = write!(digit, "{n}");
    text(d, &SMALL, &digit, center.x, cap_y, Align::Center, theme::BG, theme::HEADER)
}

fn scale_labels<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    y: i32,
    s: &Strings,
    bg: Rgb565,
) -> Result<(), D::Error> {
    text(d, &SMALL, s.scale_good, 12, y, Align::Left, theme::TEXT_DIM, bg)?;
    text(d, &SMALL, s.scale_bad, 308, y, Align::Right, theme::TEXT_DIM, bg)?;
    Ok(())
}

/// Five coloured steps from good to bad; the current one taller with an
/// arrow above. Grey without a rating.
fn scale<D: DrawTarget<Color = Rgb565>>(d: &mut D, y: i32, level: Option<AirLevel>) -> Result<(), D::Error> {
    let step = SCALE_W / 5;
    for (i, l) in AirLevel::ALL.iter().enumerate() {
        let active = level == Some(*l);
        let color = if level.is_some() { level_color(*l) } else { theme::PANEL_LIGHT };
        let (top, h) = if active { (y - 2, 12) } else { (y, 8) };
        d.fill_solid(&rect(SCALE_X + i as i32 * step + 1, top, step - 2, h), color)?;
    }
    if let Some(l) = level {
        let mx = SCALE_X + l.position() as i32 * step + step / 2;
        Triangle::new(Point::new(mx - 5, y - 9), Point::new(mx + 5, y - 9), Point::new(mx, y - 4))
            .into_styled(PrimitiveStyle::with_fill(theme::TEXT))
            .draw(d)?;
    }
    Ok(())
}

// ── Icons ─────────────────────────────────────────────────────────────

fn drop_icon<D: DrawTarget<Color = Rgb565>>(d: &mut D, x: i32, y: i32, c: Rgb565) -> Result<(), D::Error> {
    Circle::with_center(Point::new(x, y + 8), 9).into_styled(PrimitiveStyle::with_fill(c)).draw(d)?;
    Triangle::new(Point::new(x - 4, y + 6), Point::new(x + 4, y + 6), Point::new(x, y))
        .into_styled(PrimitiveStyle::with_fill(c))
        .draw(d)
}

fn sun_icon<D: DrawTarget<Color = Rgb565>>(d: &mut D, x: i32, y: i32, c: Rgb565) -> Result<(), D::Error> {
    Circle::with_center(Point::new(x, y), 7).into_styled(PrimitiveStyle::with_fill(c)).draw(d)?;
    const RAYS: [(i32, i32, i32, i32); 8] = [
        (5, 0, 7, 0),
        (-5, 0, -7, 0),
        (0, 5, 0, 7),
        (0, -5, 0, -7),
        (4, 4, 5, 5),
        (-4, 4, -5, 5),
        (4, -4, 5, -5),
        (-4, -4, -5, -5),
    ];
    for (x0, y0, x1, y1) in RAYS {
        Line::new(Point::new(x + x0, y + y0), Point::new(x + x1, y + y1))
            .into_styled(PrimitiveStyle::with_stroke(c, 1))
            .draw(d)?;
    }
    Ok(())
}

fn umbrella_icon<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    x: i32,
    y: i32,
    c: Rgb565,
    bg: Rgb565,
) -> Result<(), D::Error> {
    Circle::with_center(Point::new(x, y + 6), 13).into_styled(PrimitiveStyle::with_fill(c)).draw(d)?;
    d.fill_solid(&rect(x - 7, y + 7, 15, 7), bg)?;
    Line::new(Point::new(x, y + 6), Point::new(x, y + 12))
        .into_styled(PrimitiveStyle::with_stroke(c, 1))
        .draw(d)?;
    Line::new(Point::new(x - 2, y + 12), Point::new(x, y + 12))
        .into_styled(PrimitiveStyle::with_stroke(c, 1))
        .draw(d)
}

// ── Text helpers ──────────────────────────────────────────────────────

/// Draws `s` with the top of its capitals at `cap_y`.
#[allow(clippy::too_many_arguments, reason = "positional helper used on every line of the layout")]
fn text<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    font: &Font,
    s: &str,
    x: i32,
    cap_y: i32,
    align: Align,
    color: Rgb565,
    background: Rgb565,
) -> Result<(), D::Error> {
    let cap_top = font.glyph('8').map_or(0, |g| g.top);
    let style = TextStyle { font, color, background, align };
    draw_text(d, s, x, cap_y - cap_top, &style).map(|_| ())
}

/// The address as people type it: no scheme, no final slash.
fn display_url(url: &str) -> &str {
    let url = url.strip_prefix("http://").unwrap_or(url);
    url.strip_suffix('/').unwrap_or(url)
}

/// Signal word and colour for an RSSI in dBm.
fn signal_quality(s: &Strings, rssi: i8) -> (&'static str, Rgb565) {
    if rssi >= -60 {
        (s.signal_words[0], theme::GOOD)
    } else if rssi >= -70 {
        (s.signal_words[1], theme::MODERATE)
    } else {
        (s.signal_words[2], theme::WARN)
    }
}

fn fit(font: &Font, s: &str, max_width: u32) -> String<64> {
    format::truncate_to_width(s, max_width, |t| font.width(t))
}

fn fixed(s: &str) -> format::Text {
    let mut t = format::Text::new();
    let _ = t.push_str(s);
    t
}

fn fixed16(s: &str) -> String<16> {
    let mut t = String::new();
    let _ = t.push_str(s);
    t
}

fn fixed64(s: &str) -> String<64> {
    let mut t = String::new();
    let _ = t.push_str(s);
    t
}

fn number_unit<const N: usize>(n: u16, unit: &str) -> String<N> {
    let mut t = String::new();
    let _ = write!(t, "{n} {unit}");
    t
}

fn reason_text(s: &Strings, reason: WeatherReason) -> &'static str {
    match reason {
        WeatherReason::NoWifi => s.reason_no_wifi,
        WeatherReason::BadKey => s.reason_bad_key,
        WeatherReason::NoKey => s.reason_no_key,
        WeatherReason::Stale => s.reason_stale,
        WeatherReason::Failed => s.reason_failed,
        WeatherReason::Loading => s.reason_loading,
    }
}

// ── Ratings to colours ────────────────────────────────────────────────

fn level_color(l: AirLevel) -> Rgb565 {
    [theme::GOOD, theme::OK, theme::MODERATE, theme::WARN, theme::BAD][l.position()]
}

fn humidity_color(l: HumidityLevel) -> Rgb565 {
    match l {
        HumidityLevel::Ideal => theme::GOOD,
        HumidityLevel::SlightlyDry | HumidityLevel::SlightlyHumid => theme::MODERATE,
        HumidityLevel::TooDry | HumidityLevel::TooHumid => theme::WARN,
    }
}

fn temp_color(l: TempLevel) -> Rgb565 {
    match l {
        TempLevel::Comfortable => theme::GOOD,
        TempLevel::Cool | TempLevel::Warm => theme::MODERATE,
        TempLevel::Cold | TempLevel::Hot => theme::WARN,
    }
}

fn forecast_color(code: &str) -> Rgb565 {
    match code {
        "01" | "02" => theme::TEMP,
        "09" | "10" => theme::HUMIDITY,
        "11" => theme::WARN,
        _ => theme::TEXT,
    }
}

/// What the air area shows: a rating, or the sensor state.
struct AirView {
    level: Option<AirLevel>,
    name: &'static str,
    advice: &'static str,
    detail: String<64>,
    color: Rgb565,
}

fn air_view(a: &Air, lang: Lang) -> AirView {
    let s = strings(lang);
    if a.state.usable() {
        let level = rate_air(a.eco2, a.tvoc);
        return AirView {
            level: Some(level),
            name: level.name(lang),
            advice: level.advice(lang),
            detail: String::new(),
            color: level_color(level),
        };
    }
    let (detail, color) = match a.state {
        SensorState::WarmUp => {
            (format::with_number(s.detail_warming_up, a.warmup_minutes_left.max(1)), theme::TEXT_DIM)
        }
        SensorState::StartUp => (fixed64(s.detail_learning), theme::TEXT_DIM),
        SensorState::Invalid => (fixed64(s.detail_invalid), theme::WARN),
        SensorState::Missing | SensorState::Ok => (fixed64(s.detail_missing), theme::WARN),
    };
    AirView {
        level: None,
        name: a.state.name(lang).unwrap_or(s.sensor_missing),
        advice: a.state.advice(lang).unwrap_or(s.advice_no_rating),
        detail,
        color,
    }
}
