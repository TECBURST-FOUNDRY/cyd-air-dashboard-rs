//! Hardware drivers for the ESP32 "Cheap Yellow Display" (ESP32-2432S028R).
//!
//! Every driver is written against the [`embedded_hal`] 1.0 traits only, so it
//! runs on any MCU and is unit-tested on the host with `embedded-hal-mock`.
//!
//! - [`ili9341`]: display controller, including reading the frame buffer back
//!   (used for screenshots over the serial port)
//! - [`xpt2046`]: resistive touch controller
//! - [`ens160`]: metal-oxide gas sensor (TVOC, estimated CO₂)
//! - [`aht21`]: temperature/humidity sensor with bounded waits
#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod aht21;
pub mod ens160;
pub mod ili9341;
pub mod xpt2046;
