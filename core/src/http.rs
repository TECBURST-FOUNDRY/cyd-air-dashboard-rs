//! Minimal HTTP/1.0 over a plain TCP stream.
//!
//! The dashboard only talks to a handful of plain-HTTP JSON endpoints. It
//! sends HTTP/1.0 requests, so servers answer without chunked encoding and
//! close the connection when done: the whole response is read into one
//! buffer and split here.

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

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heapless::String;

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
}
