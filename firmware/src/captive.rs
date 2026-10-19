//! The setup hotspot's network services: a DHCP server hands out addresses,
//! and a DNS server answers every name with the device itself, so phones
//! open the settings page on their own (captive portal).

use crate::wifi::HOTSPOT_IP;
use core::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use cyd_core::dns;
use edge_dhcp::{
    io::{self, DEFAULT_SERVER_PORT},
    server::{Server, ServerOptions},
};
use edge_nal::UdpBind;
use edge_nal_embassy::{Udp, UdpBuffers};
use embassy_net::{
    Stack,
    udp::{PacketMetadata, UdpSocket},
};
use embassy_time::{Duration, Timer};
use log::warn;

fn ip() -> Ipv4Addr {
    let [a, b, c, d] = HOTSPOT_IP;
    Ipv4Addr::new(a, b, c, d)
}

/// Hands out addresses in 192.168.4.0/24 with the device as gateway and DNS.
#[embassy_executor::task]
pub async fn dhcp(stack: Stack<'static>) {
    let mut buf = [0u8; 1500];
    let mut gateway = [ip()];
    let mut dns_servers = [ip()];
    let buffers = UdpBuffers::<2, 1024, 1024, 4>::new();
    let udp = Udp::new(stack, &buffers);
    let mut socket = match udp
        .bind(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::UNSPECIFIED,
            DEFAULT_SERVER_PORT,
        )))
        .await
    {
        Ok(s) => s,
        Err(e) => {
            warn!("DHCP server: {e:?}");
            return;
        }
    };
    loop {
        let mut options = ServerOptions::new(ip(), Some(&mut gateway));
        options.dns = &mut dns_servers;
        if let Err(e) = io::server::run(
            &mut Server::<_, 16>::new_with_et(ip()),
            &options,
            &mut socket,
            &mut buf,
        )
        .await
        {
            warn!("DHCP server: {e:?}");
        }
        Timer::after(Duration::from_millis(500)).await;
    }
}

/// Answers every DNS query with the device's own address.
#[embassy_executor::task]
pub async fn dns(stack: Stack<'static>) {
    let mut rx_meta = [PacketMetadata::EMPTY; 4];
    let mut tx_meta = [PacketMetadata::EMPTY; 4];
    let mut rx = [0u8; 1024];
    let mut tx = [0u8; 1024];
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
    if let Err(e) = socket.bind(53) {
        warn!("DNS server: {e:?}");
        return;
    }
    let mut query = [0u8; 512];
    let mut answer = [0u8; 512];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut query).await else {
            continue;
        };
        if let Some(len) = dns::captive_answer(&query[..n], HOTSPOT_IP, &mut answer) {
            let _ = socket.send_to(&answer[..len], from.endpoint).await;
        }
    }
}
