//! Hardware-independent logic of the CYD air quality dashboard.
//!
//! This crate holds everything the firmware decides *without* touching a
//! peripheral, so it can be unit-tested on the development machine and still
//! builds for bare-metal targets:
//!
//! * [`air`] rates air quality, humidity and room temperature, decodes the
//!   ENS160 status register, compensates humidity for self-heating and runs
//!   the alarm state machine with hysteresis, cooldown and quiet hours.
//! * [`aht21`] decodes the 7-byte AHT21 frame including its CRC-8.
//! * [`text`] contains every user-visible string in English and German.
//! * [`format`] turns numbers, dates and text into display strings.
//! * [`time`] converts Unix time to civil time with a POSIX `TZ` rule and
//!   provides the reconnect [`Backoff`](time::Backoff).
//! * [`influx`] builds InfluxDB line protocol from the latest samples.
//! * [`weather`] and [`location`] parse the OpenWeatherMap and ip-api.com
//!   JSON responses; [`http`] and [`sntp`] build requests and check the
//!   replies they come in. [`http`] also parses the requests of the settings
//!   web server and writes its responses.
//! * [`nearby`] cleans up the scan result into the list of networks in range.
//! * [`hotspot`] decides when the fallback hotspot opens.
//! * [`settings`] holds everything the user can change, validates it and
//!   encodes it for the two alternating flash slots.
//! * [`form`] applies a submitted settings form to the settings; [`web`]
//!   renders the settings page that form comes from.
//! * [`auth`] is the login to the settings: a code on the display, the wrong
//!   tries and the lock, and the sessions.
//! * [`dns`] answers DNS queries with the device's own address while the
//!   setup hotspot is open (captive portal).
//!
//! The crate is `#![no_std]`, uses no allocator (fixed-capacity
//! [`heapless`] types only) and contains no `unsafe` code. Timestamps are
//! `u64` milliseconds (for example Embassy's `Instant::as_millis`), so none of
//! the interval logic has to deal with counter wrap-around.
//!
//! # Example
//!
//! ```
//! use cyd_core::air::{AirLevel, rate_air};
//! use cyd_core::format;
//! use cyd_core::text::Lang;
//!
//! let level = rate_air(1100, 40);
//! assert_eq!(level, AirLevel::Moderate);
//! assert_eq!(level.name(Lang::En), "GETTING STUFFY");
//! assert_eq!(level.advice(Lang::De), "Bald lüften");
//! assert_eq!(format::temperature(21.46, true, 1, Lang::De), "21,5 °C");
//! ```

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(test)]
extern crate std;

pub mod aht21;
pub mod air;
pub mod auth;
pub mod crc;
pub mod dns;
pub mod form;
pub mod format;
pub mod hotspot;
pub mod http;
pub mod influx;
pub mod location;
pub mod nearby;
pub mod settings;
pub mod sntp;
pub mod text;
pub mod time;
pub mod weather;
pub mod web;

mod json;
