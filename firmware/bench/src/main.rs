//! Test firmware that measures the limits of the GeekMagic Cube-Max.
//!
//! The firmware measures the PSRAM, the download speed over Wi-Fi, and
//! the time to decode and show JPEG, PNG, GIF and MJPEG images. Each
//! test is an HTTP endpoint that gives its results as text. The test
//! files come from an HTTP server on the local network. The file
//! `docs/performance.md` gives the method and the results.
//!
//! The firmware obeys the safety rules of the crate `minicube-device`:
//! no NVS, and no mark of the application as valid. A restart starts
//! the official firmware again.

// ldproxy 0.3.2 writes one status line for each link.
#![allow(linker_messages)]

mod animation;
mod download;
mod endpoints;
mod memory;
mod panel;
mod png_stream;
mod stats;
mod still;
mod tjpgd;
mod worker;

use std::thread;
use std::time::Duration;

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::gpio::PinDriver;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::log::EspLogger;
use log::{error, info};
use minicube_device::network::Network;
use minicube_device::system::App;
use minicube_device::{http, system};

use crate::panel::Screen;
use crate::worker::{Bench, Worker};

const APP: App = App {
    name: env!("CARGO_PKG_NAME"),
    version: env!("CARGO_PKG_VERSION"),
};
const POLL_INTERVAL: Duration = Duration::from_millis(250);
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
    let pins = peripherals.pins;

    let screen = Screen::new(
        peripherals.spi3,
        pins.gpio18,
        pins.gpio23,
        pins.gpio15,
        pins.gpio2,
        pins.gpio4,
    )
    .map_err(|error| {
        error!("Display: {error:#}");
        format!("{error:#}")
    });
    // The backlight is on when GPIO 25 is low (test on the device of
    // 2026-11-20). A low level gives the maximum light, without PWM.
    let mut backlight = PinDriver::output(pins.gpio25)?;
    backlight.set_low()?;

    let mut network = Network::start(peripherals.modem, EspSystemEventLoop::take()?)?;
    let worker = Worker::start(Bench { screen })?;
    let mut server = http::start(APP, memory::details)?;
    endpoints::register(&mut server, &worker)?;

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
