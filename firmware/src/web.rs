//! The settings pages: `GET` shows a page, `POST` to the same path saves
//! it and redirects back. Changes take effect without a restart. Any other
//! path redirects to the overview, which makes phones open it on their own
//! in the setup hotspot (captive portal). The pages speak the browser's
//! language.
//!
//! A request for any other `Host` than the device's own IP is redirected to
//! it before anything else (`docs/design/settings-login.md`). Changing or
//! even seeing settings needs a session: a `POST` from another site is refused first, then the session cookie is
//! checked, and without one `GET` shows the login page and `POST` answers 403.

use crate::{
    settings,
    state::{AUTH, READINGS},
    wifi,
};
use core::fmt::Write as _;
use cyd_core::{
    auth::{CodeRequest, Login, Status},
    form::{self, LoginForm},
    http::{self, HttpError, SessionCookie},
    settings::{Field, FieldError, Problem},
    web::{self, LOGIN_PATH, LOGOUT_PATH, LoginView, Notice, Page, PageInfo, Room, ScanView},
};
use embassy_net::{Stack, tcp::TcpSocket};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex as AsyncMutex};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_io_async::Write;
use esp_hal::rng::Rng;
use heapless::String;
use log::{info, warn};

/// Largest request accepted (the form posts well under 2 KiB).
const REQUEST_MAX: usize = 3072;
/// Listening sockets per network: browsers open two connections at once,
/// and a socket is busy for a moment while its connection closes.
pub const LISTENERS: usize = 2;
/// Largest page.
const PAGE_MAX: usize = 12 * 1024;
/// A list of networks older than this is searched again when the WiFi page
/// is opened.
const SCAN_STALE: Duration = Duration::from_secs(30);
/// How long a request waits for a new scan, and how often it looks.
const SCAN_WAIT: Duration = Duration::from_secs(6);
const SCAN_POLL: Duration = Duration::from_millis(200);

/// How long a client may take to accept the answer, up to its last 2 KiB.
const WRITE_TIME: Duration = Duration::from_secs(5);

/// Which network a server listens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The home network (station).
    Home,
    /// The setup hotspot.
    Hotspot,
}

/// One rendered page at a time, shared by all listeners.
static PAGE: AsyncMutex<CriticalSectionRawMutex, String<PAGE_MAX>> = AsyncMutex::new(String::new());

/// Serves the settings page on port 80 of `stack`; run [`LISTENERS`] of
/// these per network.
#[embassy_executor::task(pool_size = 4)]
pub async fn serve(stack: Stack<'static>, side: Side) {
    let mut rx = [0u8; 1536];
    let mut tx = [0u8; 2048];
    let mut request = [0u8; REQUEST_MAX];
    loop {
        let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
        socket.set_timeout(Some(Duration::from_secs(10)));
        if socket.accept(80).await.is_err() {
            Timer::after(Duration::from_millis(100)).await;
            continue;
        }
        match with_timeout(
            Duration::from_secs(15),
            handle(&mut socket, stack, side, &mut request),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(e)) => warn!("Settings page: {e:?}"),
            Err(_) => warn!("Settings page: client too slow"),
        }
        socket.close();
        let _ = with_timeout(Duration::from_secs(2), socket.flush()).await;
    }
}

#[derive(Debug)]
enum ServeError {
    Connection,
    Request(#[allow(dead_code, reason = "shown in the log")] HttpError),
    TooLarge,
    TooSlow,
}

/// Answers one request.
async fn handle(
    socket: &mut TcpSocket<'_>,
    stack: Stack<'static>,
    side: Side,
    buf: &mut [u8; REQUEST_MAX],
) -> Result<(), ServeError> {
    let mut len = 0;
    let req = loop {
        if len == buf.len() {
            return Err(ServeError::TooLarge);
        }
        let n = socket
            .read(&mut buf[len..])
            .await
            .map_err(|_| ServeError::Connection)?;
        if n == 0 {
            return Err(ServeError::Connection);
        }
        len += n;
        match http::parse_request(&buf[..len]) {
            Ok(_) => break http::parse_request(&buf[..len]).map_err(ServeError::Request)?,
            Err(HttpError::Incomplete) => {}
            Err(e) => return Err(ServeError::Request(e)),
        }
    };

    let address = address(stack, side);
    let path = req.path.split('?').next().unwrap_or("/");
    let now = Instant::now().as_millis();
    // A scan takes seconds: ask for it and wait for it before the page
    // buffer is taken, so no other listener waits for it.
    let scan_asked = scan_wanted(&req, &address, path, now);
    if scan_asked {
        search_again().await;
    }

    let mut head: String<{ http::HEAD_MAX }> = String::new();
    let mut guard = PAGE.lock().await;
    let page = &mut *guard;
    page.clear();
    let lang = web::page_lang(req.accept_language);
    let signal = wifi::SIGNAL.get();
    let saved = req.path.contains("?saved");
    let scan = (path == Page::Wifi.path())
        .then(|| wifi::SCAN.get())
        .flatten();
    let mut info = PageInfo {
        version: env!("CARGO_PKG_VERSION"),
        address: &address,
        network: signal.as_ref().map(|(ssid, _)| ssid.as_str()),
        signal: signal.as_ref().map(|(_, rssi)| *rssi),
        notice: saved.then_some(Notice::Saved),
        scan: (path == Page::Wifi.path()).then_some(ScanView {
            list: scan.as_ref().map_or(&[], |s| s.list.as_slice()),
            age_secs: scan
                .as_ref()
                .and_then(|s| s.taken)
                .map(|taken| u32::try_from(taken.elapsed().as_secs()).unwrap_or(u32::MAX)),
            failed: scan.as_ref().is_some_and(|s| s.failed),
        }),
        room: (path == Page::Home.path()).then(room),
    };

    // Another name for the device (the hotspot answers every DNS query with
    // its own address) or a rebinding page: to the real address, so no page
    // is ever shown under a foreign origin.
    if !http::host_allowed(req.host, &address) {
        let _ = http::write_redirect(&mut head, &address);
    } else if req.method == "POST" && !http::origin_allowed(req.origin, &address) {
        warn!("Settings: POST from another origin refused");
        forbidden(&mut head, page);
    } else {
        let session = req
            .session
            .is_some_and(|cookie| AUTH.update(|a| a.touch_session(cookie, now)));
        let route = Page::from_path(path);
        match (req.method, path) {
            (_, LOGIN_PATH) if session => {
                let _ = http::write_redirect(&mut head, "/");
            }
            ("GET", LOGIN_PATH) => {
                let _ = web::write_login(page, lang, login_view(now), &info);
            }
            ("POST", LOGIN_PATH) => login(&mut head, page, req.body, lang, now, &info),
            ("POST", LOGOUT_PATH) => {
                if let Some(cookie) = req.session {
                    AUTH.update(|a| a.logout(cookie, now));
                }
                let _ = http::write_redirect_with_cookie(
                    &mut head,
                    LOGIN_PATH,
                    Some(SessionCookie::Clear),
                );
            }
            (method, _) if route.is_some() && !session => {
                // No session: GET asks to log in (status 200, so phones in the
                // hotspot show it as the captive portal), POST is refused.
                if method == "GET" {
                    let _ = web::write_login(page, lang, login_view(now), &info);
                } else {
                    forbidden(&mut head, page);
                }
            }
            ("GET", _) if route.is_some() => {
                let p = route.unwrap_or(Page::Home);
                let current = settings::get();
                settings_page(&mut head, page, p, lang, &current, &info);
            }
            ("POST", _) if route.is_some() => {
                let p = route.unwrap_or(Page::Home);
                let current = settings::get();
                match form::apply(p, &current, req.body) {
                    // "Search again": the scan ran above, nothing to save.
                    Ok(applied) if applied.scan => {
                        let _ = http::write_redirect(&mut head, p.path());
                    }
                    Ok(applied) => match settings::save(applied.settings, applied.wifi_changed) {
                        Ok(()) => {
                            // Back to the page as a GET, so reloading does not post again.
                            let mut location: String<48> = String::new();
                            let _ = write!(location, "{}?saved", p.path());
                            let _ = http::write_redirect(&mut head, &location);
                        }
                        Err(e) => {
                            warn!("Settings: not saved: {e:?}");
                            info.notice = Some(Notice::Error(FieldError {
                                field: Field::Request,
                                problem: Problem::Invalid,
                            }));
                            settings_page(&mut head, page, p, lang, &current, &info);
                        }
                    },
                    Err(error) => {
                        info!("Settings: rejected ({error:?})");
                        info.notice = Some(Notice::Error(error));
                        settings_page(&mut head, page, p, lang, &current, &info);
                    }
                }
            }
            _ => {
                // Unknown paths (and the probes phones send in the hotspot) land
                // on the overview, which asks to log in.
                let _ = http::write_redirect(&mut head, &address);
            }
        }
    }
    // The style sheet goes out from flash, between the halves of the page.
    let (first, style, rest) = match web::split_at_style(page) {
        Some((first, rest)) => (first, web::STYLE, rest),
        None => (page.as_str(), "", ""),
    };
    if head.is_empty() {
        let length = first.len() + style.len() + rest.len();
        let _ = http::write_response_header(&mut head, 200, "text/html; charset=utf-8", length);
    }
    // The buffer is shared: a client that does not read must not keep it.
    with_timeout(WRITE_TIME, async {
        for part in [head.as_str(), first, style, rest] {
            socket.write_all(part.as_bytes()).await?;
        }
        Ok(())
    })
    .await
    .map_err(|_| ServeError::TooSlow)?
    .map_err(|_: embassy_net::tcp::Error| ServeError::Connection)?;
    drop(guard);
    socket.flush().await.map_err(|_| ServeError::Connection)?;
    Ok(())
}

/// The latest readings for the overview.
fn room() -> Room {
    let now = READINGS.get();
    Room {
        climate: now.climate.map(|c| (c.temperature, c.humidity)),
        state: now.air.state,
        eco2: now.air.eco2,
        tvoc: now.air.tvoc,
    }
}

/// Whether this request needs a fresh scan: `GET /wifi` with a list older
/// than [`SCAN_STALE`] (or none), or `POST /wifi` asking to search again.
/// Only after the checks the page itself makes (own address, own origin for
/// a `POST`, a session), so a stranger cannot trigger scans.
fn scan_wanted(req: &http::Request<'_>, address: &str, path: &str, now: u64) -> bool {
    if path != Page::Wifi.path()
        || !http::host_allowed(req.host, address)
        || (req.method == "POST" && !http::origin_allowed(req.origin, address))
        || !req
            .session
            .is_some_and(|cookie| AUTH.update(|a| a.touch_session(cookie, now)))
    {
        return false;
    }
    match req.method {
        "GET" => wifi::SCAN
            .get()
            .is_none_or(|s| s.failed || s.taken.is_none_or(|t| t.elapsed() > SCAN_STALE)),
        "POST" => form::apply(Page::Wifi, &settings::get(), req.body).is_ok_and(|a| a.scan),
        _ => false,
    }
}

/// Asks the WiFi task for a scan and waits for a newer result, at most
/// [`SCAN_WAIT`]; the page then shows whatever list there is.
async fn search_again() {
    let before = wifi::SCAN.get().map_or(0, |s| s.generation);
    wifi::SCAN_REQUEST.signal(());
    let _ = with_timeout(SCAN_WAIT, async {
        while wifi::SCAN.get().map_or(0, |s| s.generation) == before {
            Timer::after(SCAN_POLL).await;
        }
    })
    .await;
}

/// Writes a settings page that fits the buffer: with fewer networks nearby if
/// need be (see [`web::write_page_fitting`]), never cut off. If even the page
/// without that list does not fit, a `500` says so.
fn settings_page(
    head: &mut String<{ http::HEAD_MAX }>,
    page: &mut String<PAGE_MAX>,
    p: Page,
    lang: cyd_core::text::Lang,
    s: &cyd_core::settings::Settings,
    info: &PageInfo<'_>,
) {
    if web::write_page_fitting(page, p, lang, s, info).is_err() {
        warn!("Settings: the {p:?} page does not fit the buffer");
        let _ = page.push_str("Page too large");
        let _ = http::write_response_header(head, 500, "text/plain; charset=utf-8", page.len());
    }
}

/// A plain `403`.
fn forbidden(head: &mut String<{ http::HEAD_MAX }>, page: &mut String<PAGE_MAX>) {
    let _ = page.push_str("Forbidden");
    let _ = http::write_response_header(head, 403, "text/plain; charset=utf-8", page.len());
}

/// What a browser without a session is told about the login.
fn login_view(now: u64) -> LoginView {
    match AUTH.get().status(now) {
        Status::Idle => LoginView::Start,
        Status::CodeShown => LoginView::CodeShown,
        Status::Locked { minutes_left } => LoginView::Locked { minutes_left },
    }
}

/// `POST /login`: a code is asked for or entered. The right one answers with
/// the session cookie; everything else shows the login page again.
fn login(
    head: &mut String<{ http::HEAD_MAX }>,
    page: &mut String<PAGE_MAX>,
    body: &[u8],
    lang: cyd_core::text::Lang,
    now: u64,
    info: &PageInfo<'_>,
) {
    // The hardware RNG is true random while the radio is on.
    let rng = Rng::new();
    let mut draw = || rng.random();
    let view = match form::parse_login(body) {
        Ok(LoginForm::RequestCode) => match AUTH.update(|a| a.request_code(now, &mut draw)) {
            CodeRequest::Shown => {
                info!("Login: code shown on the display");
                LoginView::CodeShown
            }
            CodeRequest::Locked { minutes_left } => LoginView::Locked { minutes_left },
        },
        Ok(LoginForm::Code(code)) => match AUTH.update(|a| a.login(&code, now, &mut draw)) {
            Login::Granted(token) => {
                info!("Login: session started");
                let hex = token.to_hex();
                let _ = http::write_redirect_with_cookie(head, "/", Some(SessionCookie::Set(&hex)));
                return;
            }
            Login::Wrong { attempts_left } => {
                warn!("Login: wrong code, {attempts_left} tries left");
                LoginView::Wrong { attempts_left }
            }
            Login::NoCode => LoginView::Expired,
            Login::Locked { minutes_left } => {
                warn!("Login: locked for {minutes_left} min");
                LoginView::Locked { minutes_left }
            }
        },
        Err(_) => login_view(now),
    };
    let _ = web::write_login(page, lang, view, info);
}

/// The page's own address, e.g. `http://192.168.4.1/`.
fn address(stack: Stack<'static>, side: Side) -> String<32> {
    let ip = match side {
        Side::Hotspot => Some(wifi::HOTSPOT_IP),
        // From the network itself, so it is never missing while a request is here.
        Side::Home => stack.config_v4().map(|c| c.address.address().octets()),
    };
    let mut s = String::new();
    if let Some([a, b, c, d]) = ip {
        let _ = write!(s, "http://{a}.{b}.{c}.{d}/");
    }
    s
}
