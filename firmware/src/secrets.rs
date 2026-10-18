//! Values from `secrets.toml`, compiled in by `build.rs`. Never log them.

/// A WiFi network to join.
#[derive(Clone, Copy, Debug)]
pub struct Network {
    /// Network name.
    pub ssid: &'static str,
    /// WPA2 passphrase (empty for an open network).
    pub password: &'static str,
}

/// InfluxDB 2.x server for the history.
#[derive(Clone, Copy)]
pub struct Influx {
    /// Host name or IPv4 address.
    pub host: &'static str,
    /// TCP port.
    pub port: u16,
    /// Organisation.
    pub org: &'static str,
    /// Bucket.
    pub bucket: &'static str,
    /// API token.
    pub token: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/secrets.rs"));
