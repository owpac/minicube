//! Rescue firmware for the GeekMagic Cube-Max.
//!
//! The firmware joins the Wi-Fi network, then gives an HTTP server to
//! read the flash and to select the application of the next start.
//!
//! Safety rules of this firmware:
//!
//! - It does not initialize, erase or write the NVS partition.
//! - It writes the flash only in the endpoints `/boot-official` (OTA
//!   data) and `/ota` (OTA data and the other application partition).
//! - It does not mark itself as valid. Thus it stays in the OTA state
//!   "pending verify": a bootloader with the rollback option starts the
//!   previous application after a restart.

// ldproxy 0.3.2 writes one status line for each link.
#![allow(linker_messages)]

use std::thread;
use std::time::Duration;

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::log::EspLogger;
use log::{error, info};
use minicube_device::network::Network;
use minicube_device::system::App;
use minicube_device::{http, system};

const APP: App = App {
    name: env!("CARGO_PKG_NAME"),
    version: env!("CARGO_PKG_VERSION"),
};
const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Time for the HTTP server to send its last response.
const RESTART_DELAY: Duration = Duration::from_secs(1);

fn main() {
    esp_idf_svc::sys::link_patches();
    // The ESP-IDF console is UART0.
    EspLogger::initialize_default();
    info!("{} {} starts", APP.name, APP.version);

    // A fatal error also restarts the device: the bootloader can then
    // start the previous application.
    if let Err(error) = run() {
        error!("Fatal error: {error:#}");
    }
    system::restart();
}

/// Runs the firmware until an HTTP endpoint asks for a restart.
fn run() -> Result<()> {
    let peripherals = Peripherals::take()?;
    let event_loop = EspSystemEventLoop::take()?;
    let mut network = Network::start(peripherals.modem, event_loop)?;
    let _server = http::start(APP, String::new)?;

    while !system::is_restart_requested() {
        thread::sleep(POLL_INTERVAL);
        network.keep_connected();
    }
    // The server and the Wi-Fi driver stop when this function returns.
    // Thus the delay is here.
    info!("Restart");
    thread::sleep(RESTART_DELAY);
    Ok(())
}
