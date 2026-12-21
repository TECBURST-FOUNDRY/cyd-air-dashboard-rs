//! Plain-HTTP requests and SNTP over the embassy-net stack.

use cyd_core::{
    http::{self, HttpError},
    sntp,
};
use embassy_net::{
    IpAddress, IpEndpoint, Stack,
    dns::DnsQueryType,
    tcp::TcpSocket,
    udp::{PacketMetadata, UdpSocket},
};
use embassy_time::{Duration, with_timeout};
use embedded_io_async::Write;
use heapless::String;

/// Whole exchange, from DNS lookup to the closed connection.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Why a request failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetError {
    /// The host name did not resolve.
    Dns,
    /// No connection, or it broke.
    Connect,
    /// No answer in time.
    Timeout,
    /// The request did not fit its buffer.
    RequestTooLong,
    /// The response was larger than the buffer.
    ResponseTooLong,
    /// The answer was not usable HTTP or SNTP.
    Protocol,
}

impl From<HttpError> for NetError {
    fn from(_: HttpError) -> Self {
        Self::Protocol
    }
}

async fn resolve(stack: Stack<'static>, host: &str) -> Result<IpAddress, NetError> {
    let found = stack
        .dns_query(host, DnsQueryType::A)
        .await
        .map_err(|_| NetError::Dns)?;
    found.first().copied().ok_or(NetError::Dns)
}

/// Sends `request` (header and body) to `host:port` and reads the reply into
/// `buf`; returns the number of bytes read.
async fn exchange(
    stack: Stack<'static>,
    host: &str,
    port: u16,
    request: &[&[u8]],
    buf: &mut [u8],
) -> Result<usize, NetError> {
    let addr = resolve(stack, host).await?;
    let mut rx = [0u8; 2048];
    let mut tx = [0u8; 1024];
    let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
    socket.set_timeout(Some(TIMEOUT));
    socket
        .connect(IpEndpoint::new(addr, port))
        .await
        .map_err(|_| NetError::Connect)?;
    for part in request {
        socket
            .write_all(part)
            .await
            .map_err(|_| NetError::Connect)?;
    }
    socket.flush().await.map_err(|_| NetError::Connect)?;
    let mut len = 0;
    loop {
        if len == buf.len() {
            socket.abort();
            return Err(NetError::ResponseTooLong);
        }
        match socket.read(&mut buf[len..]).await {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(_) => return Err(NetError::Connect),
        }
    }
    socket.close();
    Ok(len)
}

/// `GET http://host:port{path}`; returns status and body (a slice of `buf`).
pub async fn get<'b>(
    stack: Stack<'static>,
    host: &str,
    port: u16,
    path: &str,
    buf: &'b mut [u8],
) -> Result<(u16, &'b [u8]), NetError> {
    let mut head: String<512> = String::new();
    http::write_get(&mut head, host, path).map_err(|_| NetError::RequestTooLong)?;
    let len = with_timeout(
        TIMEOUT,
        exchange(stack, host, port, &[head.as_bytes()], buf),
    )
    .await
    .map_err(|_| NetError::Timeout)??;
    let r = http::parse_response(&buf[..len])?;
    Ok((r.status, r.body))
}

/// `POST` of `body`; returns the status code.
pub async fn post(
    stack: Stack<'static>,
    host: &str,
    port: u16,
    path: &str,
    authorization: &str,
    body: &[u8],
) -> Result<u16, NetError> {
    let mut head: String<704> = String::new();
    http::write_post_header(
        &mut head,
        host,
        path,
        authorization,
        "text/plain; charset=utf-8",
        body.len(),
    )
    .map_err(|_| NetError::RequestTooLong)?;
    let mut buf = [0u8; 1024];
    let len = with_timeout(
        TIMEOUT,
        exchange(stack, host, port, &[head.as_bytes(), body], &mut buf),
    )
    .await
    .map_err(|_| NetError::Timeout)??;
    Ok(http::parse_response(&buf[..len])?.status)
}

/// Asks `server` for the time; returns Unix seconds.
pub async fn sntp_time(stack: Stack<'static>, server: &str) -> Result<i64, NetError> {
    let addr = resolve(stack, server).await?;
    let mut rx_meta = [PacketMetadata::EMPTY; 2];
    let mut tx_meta = [PacketMetadata::EMPTY; 2];
    let mut rx = [0u8; 128];
    let mut tx = [0u8; 128];
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
    socket.bind(0).map_err(|_| NetError::Connect)?;
    let server = IpEndpoint::new(addr, sntp::PORT);
    socket
        .send_to(&sntp::request(), server)
        .await
        .map_err(|_| NetError::Connect)?;
    let mut reply = [0u8; 128];
    // Datagrams from anyone but the server are not an answer.
    let n = with_timeout(Duration::from_secs(5), async {
        loop {
            match socket.recv_from(&mut reply).await {
                Ok((n, from)) if from.endpoint == server => break Ok(n),
                Ok(_) => {}
                Err(_) => break Err(NetError::Protocol),
            }
        }
    })
    .await
    .map_err(|_| NetError::Timeout)??;
    sntp::parse_reply(&reply[..n]).map_err(|_| NetError::Protocol)
}
