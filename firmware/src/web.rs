//! The settings pages: `GET` shows a page, `POST` to the same path saves
//! it and redirects back. Changes take effect without a restart. Any other
//! path redirects to the overview, which makes phones open it on their own
//! in the setup hotspot (captive portal). The pages speak the browser's
//! language.

use crate::{settings, wifi};
use core::fmt::Write as _;
use cyd_core::{
    form,
    http::{self, HttpError},
    settings::{Field, FieldError, Problem},
    web::{self, Notice, Page, PageInfo},
};
use embassy_net::{Stack, tcp::TcpSocket};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex as AsyncMutex};
use embassy_time::{Duration, Timer, with_timeout};
use embedded_io_async::Write;
use heapless::String;
use log::{info, warn};

/// Largest request accepted (the form posts well under 2 KiB).
const REQUEST_MAX: usize = 3072;
/// Listening sockets per network: browsers open two connections at once,
/// and a socket is busy for a moment while its connection closes.
pub const LISTENERS: usize = 2;
/// Largest page.
const PAGE_MAX: usize = 12 * 1024;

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
            handle(&mut socket, side, &mut request),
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
}

/// Answers one request.
async fn handle(
    socket: &mut TcpSocket<'_>,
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

    let mut head: String<256> = String::new();
    let mut page = PAGE.lock().await;
    let page = &mut *page;
    page.clear();
    let address = address(side);
    let lang = web::page_lang(req.accept_language);
    let signal = wifi::SIGNAL.get();
    let path = req.path.split('?').next().unwrap_or("/");
    let saved = req.path.contains("?saved");
    let mut info = PageInfo {
        version: env!("CARGO_PKG_VERSION"),
        address: &address,
        network: signal.as_ref().map(|(ssid, _)| ssid.as_str()),
        signal: signal.as_ref().map(|(_, rssi)| *rssi),
        notice: saved.then_some(Notice::Saved),
    };
    match (req.method, Page::from_path(path)) {
        ("GET", Some(p)) => {
            let current = settings::get();
            let _ = web::write_page(page, p, lang, &current, &info);
        }
        ("POST", Some(p)) => {
            let current = settings::get();
            match form::apply(p, &current, req.body) {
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
                        let _ = web::write_page(page, p, lang, &current, &info);
                    }
                },
                Err(error) => {
                    info!("Settings: rejected ({error:?})");
                    info.notice = Some(Notice::Error(error));
                    let _ = web::write_page(page, p, lang, &current, &info);
                }
            }
        }
        _ => {
            // Unknown paths (and the probes phones send in the hotspot) land
            // on the overview.
            let _ = http::write_redirect(&mut head, &address);
        }
    }
    if head.is_empty() {
        let _ = http::write_response_header(&mut head, 200, "text/html; charset=utf-8", page.len());
    }
    socket
        .write_all(head.as_bytes())
        .await
        .map_err(|_| ServeError::Connection)?;
    socket
        .write_all(page.as_bytes())
        .await
        .map_err(|_| ServeError::Connection)?;
    socket.flush().await.map_err(|_| ServeError::Connection)?;
    Ok(())
}

/// The page's own address, e.g. `http://192.168.4.1/`.
fn address(side: Side) -> String<32> {
    let ip = match side {
        Side::Hotspot => Some(wifi::HOTSPOT_IP),
        Side::Home => wifi::ADDRESS.get(),
    };
    let mut s = String::new();
    if let Some([a, b, c, d]) = ip {
        let _ = write!(s, "http://{a}.{b}.{c}.{d}/");
    }
    s
}
