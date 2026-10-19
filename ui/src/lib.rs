//! Screens of the CYD air dashboard.
//!
//! Everything renders to any [`embedded_graphics::draw_target::DrawTarget`]
//! with RGB565 colours, so the same code draws on the ILI9341 and, in tests,
//! into an image on the host.
#![no_std]
#![deny(missing_docs)]
#![forbid(unsafe_code)]

pub mod font;
pub mod input;
pub mod qr;
pub mod screens;
pub mod theme;
pub mod view;
