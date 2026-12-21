//! Minimal HTTP/1.0 over a plain TCP stream.
//!
//! The dashboard only talks to a handful of plain-HTTP JSON endpoints. It
//! sends HTTP/1.0 requests, so servers answer without chunked encoding and
//! close the connection when done: the whole response is read into one
//! buffer and split here.
//!
//! The same module also serves the settings page: [`parse_request`] splits a
//! request, [`write_response_header`] and [`write_redirect`] build the answer.
//! The login cookie travels in [`Request::session`] and [`SessionCookie`].

use core::fmt::{self, Write};

/// Why a response could not be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpError {
    /// No complete header, or the body is shorter than `Content-Length`
    /// (the buffer was too small or the connection broke).
    Incomplete,
    /// No valid status line.
    Malformed,
    /// The server sent chunked encoding although it was asked for HTTP/1.0.
    Chunked,
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Incomplete => "incomplete response",
            Self::Malformed => "malformed status line",
            Self::Chunked => "unexpected chunked encoding",
        })
    }
}

impl core::error::Error for HttpError {}

/// A parsed response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Response<'a> {
    /// Status code, e.g. 200.
    pub status: u16,
    /// The body (exactly `Content-Length` bytes when the header is present).
    pub body: &'a [u8],
}

impl Response<'_> {
    /// `true` for 2xx status codes.
    #[must_use]
    pub const fn is_success(&self) -> bool {
        self.status >= 200 && self.status < 300
    }
}

/// Writes a `GET` request for `path` (including the query) on `host`.
///
/// # Errors
///
/// Whatever `out` reports, e.g. a full buffer.
pub fn write_get(out: &mut impl Write, host: &str, path: &str) -> fmt::Result {
    write!(out, "GET {path} HTTP/1.0\r\nHost: {host}\r\n{COMMON_HEADERS}\r\n")
}

/// Writes the header of a `POST` with a `body_len`-byte body; the body
/// follows directly after it. `authorization` is the full header value.
///
/// # Errors
///
/// Whatever `out` reports, e.g. a full buffer.
pub fn write_post_header(
    out: &mut impl Write,
    host: &str,
    path: &str,
    authorization: &str,
    content_type: &str,
    body_len: usize,
) -> fmt::Result {
    write!(
        out,
        "POST {path} HTTP/1.0\r\nHost: {host}\r\nAuthorization: {authorization}\r\n\
         Content-Type: {content_type}\r\nContent-Length: {body_len}\r\n{COMMON_HEADERS}\r\n"
    )
}

/// Writes `s` as a query parameter value: everything except letters, digits
/// and `-._~` becomes `%XX` (per byte), so a value can never add a parameter
/// of its own or end the request line.
///
/// # Errors
///
/// Whatever `out` reports, e.g. a full buffer.
pub fn write_query_value(out: &mut impl Write, s: &str) -> fmt::Result {
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.write_char(char::from(b))?;
        } else {
            write!(out, "%{b:02X}")?;
        }
    }
    Ok(())
}

const COMMON_HEADERS: &str = "User-Agent: cyd-air-dashboard\r\nConnection: close\r\n";

/// Splits a complete response read until the server closed the connection.
///
/// # Errors
///
/// See [`HttpError`].
pub fn parse_response(raw: &[u8]) -> Result<Response<'_>, HttpError> {
    let end = find(raw, b"\r\n\r\n").ok_or(HttpError::Incomplete)?;
    let head = core::str::from_utf8(&raw[..end]).map_err(|_| HttpError::Malformed)?;
    let body = &raw[end + 4..];

    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or(HttpError::Malformed)?;
    let mut parts = status_line.split(' ');
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") {
        return Err(HttpError::Malformed);
    }
    let status = parts
        .next()
        .filter(|s| s.len() == 3)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or(HttpError::Malformed)?;

    let mut length = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.parse::<usize>().map_err(|_| HttpError::Malformed)?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") && value.eq_ignore_ascii_case("chunked") {
            return Err(HttpError::Chunked);
        }
    }
    let body = match length {
        Some(n) if n > body.len() => return Err(HttpError::Incomplete),
        Some(n) => &body[..n],
        None => body,
    };
    Ok(Response { status, body })
}

/// A parsed request, as received by the settings web server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    /// Method, e.g. `GET`.
    pub method: &'a str,
    /// Request target exactly as sent, including any query.
    pub path: &'a str,
    /// The body (exactly `Content-Length` bytes; empty without the header).
    pub body: &'a [u8],
    /// Value of the `Accept-Language` header, trimmed; `None` if absent.
    pub accept_language: Option<&'a str>,
    /// Value of the [`SESSION_COOKIE`] in the `Cookie` header, if there is one.
    pub session: Option<&'a str>,
    /// Value of the `Origin` header, trimmed; `None` if absent. Browsers send
    /// it with every cross-site `POST` (and most same-site ones).
    pub origin: Option<&'a str>,
    /// Value of the `Host` header, trimmed; `None` if absent. The device
    /// answers only to its own address ([`host_allowed`]).
    pub host: Option<&'a str>,
}

/// Name of the cookie that carries the login session.
pub const SESSION_COOKIE: &str = "cyd_session";

/// The value of cookie `name` in a `Cookie` header (`a=1; b=2`); the first
/// of that name wins.
fn cookie_value<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header.split(';').find_map(|pair| {
        let (n, v) = pair.split_once('=')?;
        (n.trim() == name).then(|| v.trim())
    })
}

/// `true` if a request with this `Origin` header may change anything: no
/// header (not a browser, or an old one), or exactly the device's own
/// `address` (e.g. `http://192.168.1.20/`, trailing slash optional). `null`
/// and every other site are refused.
#[must_use]
pub fn origin_allowed(origin: Option<&str>, address: &str) -> bool {
    origin.is_none_or(|o| !address.is_empty() && o.eq_ignore_ascii_case(address.trim_end_matches('/')))
}

/// `true` if a request with this `Host` header is meant for the device: no
/// header (HTTP/1.0 clients), or exactly the device's own IP, with or without
/// an explicit `:80`, in any case. `address` is the page address
/// (`http://192.168.1.20/`). Everything else is a request for another name
/// that only reached the device because the setup hotspot answers every DNS
/// query with its own address, or a DNS-rebinding page; it gets a redirect to
/// `address`, so the login page is never shown under a foreign origin. With
/// no `address` (no IP yet) everything is allowed.
#[must_use]
pub fn host_allowed(host: Option<&str>, address: &str) -> bool {
    let own = address.strip_prefix("http://").unwrap_or(address).trim_end_matches('/');
    if own.is_empty() {
        return true;
    }
    host.is_none_or(|h| {
        let h = h.strip_suffix(":80").unwrap_or(h);
        h.eq_ignore_ascii_case(own)
    })
}

/// Splits a request whose header and body have been read completely.
///
/// # Errors
///
/// [`HttpError::Incomplete`] while the header is not finished or the body is
/// shorter than `Content-Length` (read more and call again),
/// [`HttpError::Malformed`] for an invalid request line and
/// [`HttpError::Chunked`] for a chunked body, which is not supported.
pub fn parse_request(raw: &[u8]) -> Result<Request<'_>, HttpError> {
    let end = find(raw, b"\r\n\r\n").ok_or(HttpError::Incomplete)?;
    let head = core::str::from_utf8(&raw[..end]).map_err(|_| HttpError::Malformed)?;
    let body = &raw[end + 4..];

    let mut lines = head.split("\r\n");
    let mut parts = lines.next().ok_or(HttpError::Malformed)?.split(' ');
    let method = parts.next().filter(|m| !m.is_empty() && m.bytes().all(|b| b.is_ascii_uppercase()));
    let path = parts.next().filter(|p| p.starts_with('/'));
    let version = parts.next().filter(|v| v.starts_with("HTTP/1."));
    let (Some(method), Some(path), Some(_), None) = (method, path, version, parts.next()) else {
        return Err(HttpError::Malformed);
    };

    let mut length = 0;
    let mut accept_language = None;
    let (mut session, mut origin, mut host) = (None, None, None);
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse::<usize>().map_err(|_| HttpError::Malformed)?;
        } else if name.eq_ignore_ascii_case("accept-language") {
            accept_language = Some(value);
        } else if name.eq_ignore_ascii_case("cookie") {
            session = session.or_else(|| cookie_value(value, SESSION_COOKIE));
        } else if name.eq_ignore_ascii_case("origin") {
            origin = Some(value);
        } else if name.eq_ignore_ascii_case("host") {
            host = Some(value);
        } else if name.eq_ignore_ascii_case("transfer-encoding") && value.eq_ignore_ascii_case("chunked") {
            return Err(HttpError::Chunked);
        }
    }
    let body = body.get(..length).ok_or(HttpError::Incomplete)?;
    Ok(Request { method, path, body, accept_language, session, origin, host })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        302 => "Found",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

/// What to do with the session cookie in a response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionCookie<'a> {
    /// Start a session: the token as 32 hex digits.
    Set(&'a str),
    /// End it: the browser drops the cookie.
    Clear,
}

impl SessionCookie<'_> {
    /// The `Set-Cookie` header line with its line break. `HttpOnly` keeps
    /// scripts away, `SameSite=Strict` keeps other sites from sending it; no
    /// `Secure`, the page is plain HTTP.
    fn write(self, out: &mut impl Write) -> fmt::Result {
        match self {
            // Only hex goes into a header line.
            Self::Set(token) if !token.is_empty() && token.bytes().all(|b| b.is_ascii_hexdigit()) => {
                write!(out, "Set-Cookie: {SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict\r\n")
            }
            Self::Set(_) => Err(fmt::Error),
            Self::Clear => {
                write!(out, "Set-Cookie: {SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0\r\n")
            }
        }
    }
}

/// Writes the header of a response with a `length`-byte body; the body
/// follows directly after it. HTTP/1.0, the connection is closed afterwards
/// and nothing may be cached.
///
/// # Errors
///
/// Whatever `out` reports, e.g. a full buffer.
pub fn write_response_header(
    out: &mut impl Write,
    status: u16,
    content_type: &str,
    length: usize,
) -> fmt::Result {
    write_response_header_with_cookie(out, status, content_type, length, None)
}

/// Like [`write_response_header`], with a `Set-Cookie` header.
///
/// # Errors
///
/// Whatever `out` reports, e.g. a full buffer; also a [`SessionCookie::Set`]
/// token that is not hex.
pub fn write_response_header_with_cookie(
    out: &mut impl Write,
    status: u16,
    content_type: &str,
    length: usize,
    cookie: Option<SessionCookie<'_>>,
) -> fmt::Result {
    write!(out, "HTTP/1.0 {status} {}\r\nContent-Type: {content_type}\r\n", reason(status))?;
    if let Some(cookie) = cookie {
        cookie.write(out)?;
    }
    write!(out, "Content-Length: {length}\r\n{SERVER_HEADERS}\r\n")
}

/// Writes a complete `302` redirect to `location` (no body).
///
/// # Errors
///
/// Whatever `out` reports, e.g. a full buffer.
pub fn write_redirect(out: &mut impl Write, location: &str) -> fmt::Result {
    write_redirect_with_cookie(out, location, None)
}

/// Like [`write_redirect`], with a `Set-Cookie` header.
///
/// # Errors
///
/// Whatever `out` reports, e.g. a full buffer; also a [`SessionCookie::Set`]
/// token that is not hex.
pub fn write_redirect_with_cookie(
    out: &mut impl Write,
    location: &str,
    cookie: Option<SessionCookie<'_>>,
) -> fmt::Result {
    write!(out, "HTTP/1.0 302 Found\r\nLocation: {location}\r\n")?;
    if let Some(cookie) = cookie {
        cookie.write(out)?;
    }
    write!(out, "Content-Length: 0\r\n{SERVER_HEADERS}\r\n")
}

/// Room for the longest answer header (a redirect that sets the cookie).
pub const HEAD_MAX: usize = 640;

/// On every answer. The pages have no script, so none may run, and no other
/// site may show them in a frame. The referrer policy must not be
/// `no-referrer`: browsers then send `Origin: null` with a form, which
/// [`origin_allowed`] refuses.
const SERVER_HEADERS: &str = "Connection: close\r\nCache-Control: no-store\r\n\
    X-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: same-origin\r\n\
    Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; img-src data:; \
    form-action 'self'; frame-ancestors 'none'; base-uri 'none'\r\n";

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heapless::String;

    const NONE: Request<'static> = Request {
        method: "",
        path: "",
        body: b"",
        accept_language: None,
        session: None,
        origin: None,
        host: None,
    };

    #[test]
    fn get_request_asks_for_http_1_0_and_closes() {
        let mut s: String<256> = String::new();
        write_get(&mut s, "api.example.org", "/data?q=1").unwrap();
        assert_eq!(
            s.as_str(),
            "GET /data?q=1 HTTP/1.0\r\nHost: api.example.org\r\nUser-Agent: cyd-air-dashboard\r\n\
             Connection: close\r\n\r\n"
        );
    }

    #[test]
    fn query_values_are_percent_encoded() {
        let enc = |v: &str| {
            let mut s: String<256> = String::new();
            write_query_value(&mut s, v).unwrap();
            s
        };
        assert_eq!(enc("air-quality_1.0~x").as_str(), "air-quality_1.0~x");
        assert_eq!(enc("my org").as_str(), "my%20org");
        assert_eq!(enc("a&bucket=evil").as_str(), "a%26bucket%3Devil");
        assert_eq!(enc("x HTTP/1.1\r\nHost: y").as_str(), "x%20HTTP%2F1.1%0D%0AHost%3A%20y");
        assert_eq!(enc("Caf\u{e9}+%").as_str(), "Caf%C3%A9%2B%25");
        assert_eq!(enc("").as_str(), "");
        // A full buffer is an error, not a panic.
        let mut tiny: String<4> = String::new();
        assert!(write_query_value(&mut tiny, "a b c").is_err());
    }

    #[test]
    fn post_header_carries_length_and_authorization() {
        let mut s: String<256> = String::new();
        write_post_header(&mut s, "10.0.0.2:8086", "/api/v2/write", "Token abc", "text/plain", 42).unwrap();
        assert!(s.starts_with("POST /api/v2/write HTTP/1.0\r\n"));
        assert!(s.contains("\r\nAuthorization: Token abc\r\n"));
        assert!(s.contains("\r\nContent-Length: 42\r\n"));
        assert!(s.ends_with("\r\n\r\n"));
    }

    #[test]
    fn response_with_length_is_cut_to_it() {
        let r = parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}junk").unwrap();
        assert_eq!(r, Response { status: 200, body: b"{}" });
        assert!(r.is_success());
    }

    #[test]
    fn response_without_length_runs_to_the_end() {
        let r = parse_response(b"HTTP/1.0 401 Unauthorized\r\nServer: x\r\n\r\n{\"cod\":401}").unwrap();
        assert_eq!(r.status, 401);
        assert_eq!(r.body, b"{\"cod\":401}");
        assert!(!r.is_success());
    }

    #[test]
    fn header_names_are_case_insensitive() {
        let r = parse_response(b"HTTP/1.1 204 No Content\r\ncontent-length: 0\r\n\r\n").unwrap();
        assert_eq!(r, Response { status: 204, body: b"" });
    }

    #[test]
    fn truncated_responses_are_incomplete() {
        assert_eq!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Le"), Err(HttpError::Incomplete));
        assert_eq!(
            parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n{}"),
            Err(HttpError::Incomplete)
        );
    }

    #[test]
    fn garbage_and_chunked_are_rejected() {
        assert_eq!(parse_response(b"SSH-2.0-OpenSSH\r\n\r\n"), Err(HttpError::Malformed));
        assert_eq!(parse_response(b"HTTP/1.1 2000 OK\r\n\r\n"), Err(HttpError::Malformed));
        assert_eq!(
            parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n"),
            Err(HttpError::Chunked)
        );
    }

    #[test]
    fn request_is_split_and_body_cut_to_length() {
        let raw = b"POST /save?x=1 HTTP/1.1\r\nHost: a\r\ncontent-length: 5\r\n\r\na=b&cEXTRA";
        assert_eq!(
            parse_request(raw),
            Ok(Request { method: "POST", path: "/save?x=1", body: b"a=b&c", host: Some("a"), ..NONE })
        );
        let get = parse_request(b"GET / HTTP/1.0\r\n\r\n").unwrap();
        assert_eq!(get, Request { method: "GET", path: "/", body: b"", ..NONE });
    }

    #[test]
    fn accept_language_is_read_case_insensitively() {
        let raw = b"GET /wifi HTTP/1.1\r\nHost: x\r\naccept-LANGUAGE:  de-DE,de;q=0.9,en;q=0.8 \r\n\r\n";
        assert_eq!(parse_request(raw).unwrap().accept_language, Some("de-DE,de;q=0.9,en;q=0.8"));
        let raw = b"GET / HTTP/1.1\r\nAccept-Language: fr\r\nUser-Agent: x\r\n\r\n";
        assert_eq!(parse_request(raw).unwrap().accept_language, Some("fr"));
        // Present but empty is not the same as absent.
        let raw = b"GET / HTTP/1.1\r\nAccept-Language:\r\n\r\n";
        assert_eq!(parse_request(raw).unwrap().accept_language, Some(""));
        // Other headers that merely contain the name do not count; the body is untouched.
        let raw = b"POST / HTTP/1.1\r\nX-Accept-Language: de\r\nContent-Length: 4\r\n\r\nabcd";
        let r = parse_request(raw).unwrap();
        assert_eq!((r.accept_language, r.body), (None, &b"abcd"[..]));
        // The last header wins if it is sent twice.
        let raw = b"GET / HTTP/1.1\r\nAccept-Language: de\r\nAccept-Language: en\r\n\r\n";
        assert_eq!(parse_request(raw).unwrap().accept_language, Some("en"));
    }

    #[test]
    fn request_waits_for_header_and_body() {
        assert_eq!(parse_request(b"GET / HTT"), Err(HttpError::Incomplete));
        assert_eq!(
            parse_request(b"POST / HTTP/1.1\r\nContent-Length: 10\r\n\r\nabc"),
            Err(HttpError::Incomplete)
        );
        assert_eq!(parse_request(b""), Err(HttpError::Incomplete));
    }

    #[test]
    fn bad_requests_are_rejected() {
        for raw in [
            &b"\r\n\r\n"[..],
            b"GET\r\n\r\n",
            b"GET / \r\n\r\n",
            b"GET / HTTP/1.1 extra\r\n\r\n",
            b"get / HTTP/1.1\r\n\r\n",
            b"GET index HTTP/1.1\r\n\r\n",
            b"GET / SPDY/3\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: x\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            b"\xff\xfe / HTTP/1.1\r\n\r\n",
        ] {
            assert_eq!(parse_request(raw), Err(HttpError::Malformed), "{raw:?}");
        }
        assert_eq!(
            parse_request(b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"),
            Err(HttpError::Chunked)
        );
    }

    #[test]
    fn response_header_closes_and_forbids_caching() {
        let mut s: String<HEAD_MAX> = String::new();
        write_response_header(&mut s, 200, "text/html; charset=utf-8", 1234).unwrap();
        assert_eq!(s.as_str(), std::format!("HTTP/1.0 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: 1234\r\n{SERVER_HEADERS}\r\n").as_str());
        let mut s: String<HEAD_MAX> = String::new();
        write_response_header(&mut s, 400, "text/plain", 0).unwrap();
        assert!(s.starts_with("HTTP/1.0 400 Bad Request\r\n"));
        // What the server writes, the response parser must understand.
        let mut s: String<HEAD_MAX> = String::new();
        write_response_header(&mut s, 200, "text/plain", 2).unwrap();
        s.push_str("ok").unwrap();
        assert_eq!(parse_response(s.as_bytes()), Ok(Response { status: 200, body: b"ok" }));
    }

    #[test]
    fn redirect_points_to_the_location() {
        let mut s: String<HEAD_MAX> = String::new();
        write_redirect(&mut s, "/").unwrap();
        assert_eq!(
            s.as_str(),
            std::format!("HTTP/1.0 302 Found\r\nLocation: /\r\nContent-Length: 0\r\n{SERVER_HEADERS}\r\n")
                .as_str()
        );
        assert_eq!(parse_response(s.as_bytes()).unwrap().status, 302);
        let mut tiny: String<10> = String::new();
        assert!(write_redirect(&mut tiny, "/").is_err());
    }

    // --- login headers ------------------------------------------------------------------------

    #[test]
    fn the_session_cookie_is_found_among_others() {
        let get = |cookie: &str| {
            let raw = std::format!("GET / HTTP/1.1\r\nCookie: {cookie}\r\n\r\n");
            parse_request(raw.as_bytes()).unwrap().session.map(std::string::ToString::to_string)
        };
        assert_eq!(get("cyd_session=abc123").as_deref(), Some("abc123"));
        assert_eq!(get("a=1; cyd_session=abc123; b=2").as_deref(), Some("abc123"));
        assert_eq!(get("a=1;cyd_session=abc123").as_deref(), Some("abc123"));
        assert_eq!(get("cyd_session = abc123 ").as_deref(), Some("abc123"));
        assert_eq!(get("cyd_session=").as_deref(), Some(""));
        // Other names, and names that only contain ours, do not count.
        assert_eq!(get("session=abc123"), None);
        assert_eq!(get("my_cyd_session=abc123; cyd_session_x=1"), None);
        assert_eq!(get("cyd_session"), None);
        assert_eq!(get(""), None);
        // The first of that name in a header wins; a later Cookie header does not erase it.
        assert_eq!(get("cyd_session=one; cyd_session=two").as_deref(), Some("one"));
        let raw = b"GET / HTTP/1.1\r\nCOOKIE: cyd_session=one\r\nCookie: a=b\r\n\r\n";
        assert_eq!(parse_request(raw).unwrap().session, Some("one"));
        // Nor does a later header that carries its own value overwrite it.
        let raw = b"GET / HTTP/1.1\r\nCookie: cyd_session=one\r\nCookie: cyd_session=two\r\n\r\n";
        assert_eq!(parse_request(raw).unwrap().session, Some("one"));
        let raw = b"GET / HTTP/1.1\r\nCookie: a=b\r\nCookie: cyd_session=two\r\n\r\n";
        assert_eq!(parse_request(raw).unwrap().session, Some("two"));
        assert_eq!(parse_request(b"GET / HTTP/1.1\r\n\r\n").unwrap().session, None);
    }

    #[test]
    fn origin_and_host_are_read_case_insensitively() {
        let raw = b"POST /wifi HTTP/1.1\r\nhost: 192.168.1.20\r\nORIGIN: http://192.168.1.20 \r\nContent-Length: 0\r\n\r\n";
        let r = parse_request(raw).unwrap();
        assert_eq!((r.origin, r.host), (Some("http://192.168.1.20"), Some("192.168.1.20")));
        let r = parse_request(b"GET / HTTP/1.1\r\nX-Origin: a\r\nHost-Name: b\r\n\r\n").unwrap();
        assert_eq!((r.origin, r.host), (None, None));
    }

    #[test]
    fn only_the_devices_own_address_is_a_valid_host() {
        let own = "http://192.168.4.1/";
        assert!(host_allowed(None, own), "no Host header (HTTP/1.0)");
        for ok in ["192.168.4.1", "192.168.4.1:80", " 192.168.4.1 "] {
            assert!(host_allowed(Some(ok.trim()), own), "{ok}");
        }
        assert!(host_allowed(Some("192.168.4.1"), "http://192.168.4.1"));
        for bad in [
            "neverssl.com",
            "neverssl.com:80",
            "192.168.4.2",
            "192.168.4.1:8080",
            "192.168.4.1:",
            "192.168.4.1.evil.example",
            "x.192.168.4.1",
            "192.168.4.1:80:80",
            "",
            "[::1]",
        ] {
            assert!(!host_allowed(Some(bad), own), "{bad}");
        }
        // No address yet: nothing to redirect to, so everything is served.
        assert!(host_allowed(Some("neverssl.com"), ""));
        assert!(host_allowed(None, ""));
    }

    #[test]
    fn only_the_devices_own_origin_may_post() {
        let own = "http://192.168.1.20/";
        assert!(origin_allowed(None, own), "no Origin header");
        assert!(origin_allowed(Some("http://192.168.1.20"), own));
        assert!(origin_allowed(Some("HTTP://192.168.1.20"), own));
        assert!(origin_allowed(Some("http://192.168.1.20"), "http://192.168.1.20"));
        for other in [
            "null",
            "",
            "http://evil.example",
            "http://192.168.1.21",
            "https://192.168.1.20",
            "http://192.168.1.20:8080",
            "http://192.168.1.20.evil.example",
            "http://192.168.1.2",
        ] {
            assert!(!origin_allowed(Some(other), own), "{other}");
        }
        // Without an address of its own nothing with an Origin passes.
        assert!(!origin_allowed(Some("http://192.168.1.20"), ""));
        assert!(!origin_allowed(Some(""), ""));
        assert!(origin_allowed(None, ""));
    }

    #[test]
    fn responses_set_and_clear_the_session_cookie() {
        let token = "0123456789abcdef0123456789ABCDEF";
        let mut s: String<HEAD_MAX> = String::new();
        write_response_header_with_cookie(&mut s, 200, "text/html", 5, Some(SessionCookie::Set(token)))
            .unwrap();
        assert_eq!(
            s.as_str(),
            std::format!(
                "HTTP/1.0 200 OK\r\nContent-Type: text/html\r\n\
             Set-Cookie: cyd_session=0123456789abcdef0123456789ABCDEF; Path=/; HttpOnly; SameSite=Strict\r\n\
             Content-Length: 5\r\n{SERVER_HEADERS}\r\n"
            )
            .as_str()
        );
        s.push_str("hello").unwrap();
        assert_eq!(parse_response(s.as_bytes()), Ok(Response { status: 200, body: b"hello" }));

        let mut s: String<HEAD_MAX> = String::new();
        write_redirect_with_cookie(&mut s, "/", Some(SessionCookie::Set(token))).unwrap();
        assert_eq!(
            s.as_str(),
            std::format!(
                "HTTP/1.0 302 Found\r\nLocation: /\r\n\
             Set-Cookie: cyd_session=0123456789abcdef0123456789ABCDEF; Path=/; HttpOnly; SameSite=Strict\r\n\
             Content-Length: 0\r\n{SERVER_HEADERS}\r\n"
            )
            .as_str()
        );
        assert_eq!(parse_response(s.as_bytes()).unwrap().status, 302);

        let mut s: String<HEAD_MAX> = String::new();
        write_redirect_with_cookie(&mut s, "/login", Some(SessionCookie::Clear)).unwrap();
        assert!(s.contains("\r\nSet-Cookie: cyd_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0\r\n"));
        assert!(s.contains("Location: /login\r\n"));
        assert!(!s.contains("Secure"));
    }

    #[test]
    fn the_longest_header_fits_and_carries_the_protection() {
        let token = "0123456789abcdef0123456789ABCDEF";
        let mut s: String<HEAD_MAX> = String::new();
        // Longer than any address or path of the device.
        let location = "http://255.255.255.255/history?saved-and-more-of-it";
        write_redirect_with_cookie(&mut s, location, Some(SessionCookie::Set(token))).unwrap();
        for header in [
            "\r\nConnection: close\r\n",
            "\r\nCache-Control: no-store\r\n",
            "\r\nX-Frame-Options: DENY\r\n",
            "\r\nX-Content-Type-Options: nosniff\r\n",
            "\r\nReferrer-Policy: same-origin\r\n",
            "\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; img-src data:; \
             form-action 'self'; frame-ancestors 'none'; base-uri 'none'\r\n",
        ] {
            assert!(s.contains(header), "{header:?}");
        }
        assert!(s.ends_with("\r\n\r\n"));
    }

    #[test]
    fn nothing_but_hex_goes_into_a_cookie_header() {
        for bad in ["", "abc\r\nSet-Cookie: x=y", "a b", "abc;", "g", "ab\u{e4}"] {
            let mut s: String<HEAD_MAX> = String::new();
            assert!(
                write_redirect_with_cookie(&mut s, "/", Some(SessionCookie::Set(bad))).is_err(),
                "{bad:?}"
            );
            let mut s: String<HEAD_MAX> = String::new();
            let r = write_response_header_with_cookie(
                &mut s,
                200,
                "text/plain",
                0,
                Some(SessionCookie::Set(bad)),
            );
            assert!(r.is_err(), "{bad:?}");
        }
    }

    #[test]
    fn forbidden_has_its_own_reason() {
        let mut s: String<HEAD_MAX> = String::new();
        write_response_header(&mut s, 403, "text/plain", 0).unwrap();
        assert!(s.starts_with("HTTP/1.0 403 Forbidden\r\n"));
    }
}
