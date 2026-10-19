//! Firmware of the CYD air dashboard: hardware tasks around the `core`
//! logic and the `ui` screens.
//!
//! Each piece of hardware is owned by one Embassy task; they share plain
//! values through [`state`].
#![no_std]

pub mod buzzer;
pub mod captive;
pub mod clock;
pub mod config;
pub mod defaults;
pub mod display;
pub mod net;
pub mod online;
pub mod phy_cal;
pub mod sensors;
pub mod settings;
pub mod state;
pub mod web;
pub mod wifi;
