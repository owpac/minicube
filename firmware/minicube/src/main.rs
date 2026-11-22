//! Firmware for the GeekMagic Cube-Max: a TRMNL client for marbre (or
//! larapaper), with internal screens.
//!
//! The device gets 240 x 240 PNG images and GIF files from the server
//! with the TRMNL BYOS protocol and the extensions of marbre, and shows
//! a clock. `docs/minicube-firmware.md` gives the behavior, the
//! settings and the endpoints.
//!
//! Safety of the start:
//!
//! - Before the validation, the application stays "pending verify":
//!   a restart starts the previous firmware.
//! - After 3 abnormal restarts in a row, the firmware starts in a safe
//!   mode with only Wi-Fi and the OTA endpoint (`safe_mode.rs`).

// ldproxy 0.3.2 writes one status line for each link.
#![allow(linker_messages)]

mod animation;
mod backlight;
mod boot;
mod cache;
mod client;
mod clock;
mod controller;
mod endpoints;
mod safe_mode;
mod screen;
mod state;
mod store;
mod touch;
mod trace;

use esp_idf_svc::log::EspLogger;
use log::{error, info};
use minicube_device::system::{self, App};
use minicube_logic::boot::Mode;

const APP: App = App {
    name: env!("CARGO_PKG_NAME"),
    version: env!("CARGO_PKG_VERSION"),
};

fn main() {
    esp_idf_svc::sys::link_patches();
    // The ESP-IDF console is UART0.
    EspLogger::initialize_default();
    let (mode, record) = boot::start();
    info!(
        "{} {} starts: {mode:?} mode, reset {}, {} abnormal restarts in a row",
        APP.name,
        APP.version,
        boot::reset_text(),
        record.crashes
    );

    let result = match mode {
        Mode::Safe => safe_mode::run(),
        Mode::Normal => controller::run(),
    };
    if let Err(error) = result {
        error!("Fatal error: {error:#}");
        trace::fault(&format!("fatal error: {error:#}"));
    }
    // A restart that an endpoint asks for does not count as a crash. A
    // fatal error counts.
    if system::is_restart_requested() {
        boot::mark_requested();
    }
    system::restart();
}
