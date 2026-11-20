//! Firmware for the GeekMagic Cube-Max.
//!
//! This first version shows text on the display: the Wi-Fi state, the
//! values of the touch pad and the settings of the backlight. Its HTTP
//! server has the endpoints of the rescue firmware, and 2 endpoints to
//! change the backlight and the display settings.
//!
//! The firmware obeys the safety rules of the crate `minicube-device`:
//! no NVS, and no mark of the application as valid.

// ldproxy 0.3.2 writes one status line for each link.
#![allow(linker_messages)]

mod backlight;
mod endpoints;
mod screen;
mod state;
mod touch;

use std::sync::{Arc, Mutex};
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

use crate::backlight::Backlight;
use crate::screen::Screen;
use crate::state::{SharedState, State};

const APP: App = App {
    name: env!("CARGO_PKG_NAME"),
    version: env!("CARGO_PKG_VERSION"),
};
/// Time between 2 updates of the screen (4 Hz).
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
///
/// Only the network and the HTTP server are necessary. An error of the
/// backlight, the display or the touch pad goes to the log and to the
/// report of `GET /`, and the device stays reachable.
fn run() -> Result<()> {
    let peripherals = Peripherals::take()?;
    let pins = peripherals.pins;
    let state: SharedState = Arc::new(Mutex::new(State::default()));
    let mut applied = state::lock(&state).clone();

    let mut backlight = started(
        "Backlight",
        Backlight::new(
            peripherals.ledc.timer0,
            peripherals.ledc.channel0,
            pins.gpio25,
            applied.backlight,
        ),
        |error| state::lock(&state).backlight_error = error,
    );
    let mut screen = started(
        "Display",
        Screen::new(
            peripherals.spi3,
            pins.gpio18,
            pins.gpio23,
            pins.gpio15,
            pins.gpio2,
            pins.gpio4,
            applied.display,
        ),
        |error| state::lock(&state).display_error = error,
    );
    if let Some(screen) = &mut screen {
        // The connection to the Wi-Fi network can use 30 s.
        let result = screen.show(&screen::lines(APP, &applied));
        state::lock(&state).display_error = error_text("Display", result);
    }

    let mut network = Network::start(peripherals.modem, EspSystemEventLoop::take()?)?;
    let report_state = state.clone();
    let mut server = http::start(APP, move || state::lock(&report_state).report())?;
    endpoints::register(&mut server, &state)?;
    // The touch pad starts after the server: its driver can wait
    // without a time limit.
    touch::start(pins.gpio32, state.clone());

    while !system::is_restart_requested() {
        thread::sleep(POLL_INTERVAL);
        network.keep_connected();
        // Copy the state: the lock must not stay during a driver call.
        let link = network.link();
        let wanted = {
            let mut state = state::lock(&state);
            state.link = link;
            state.clone()
        };
        if let Some(backlight) = &mut backlight
            && wanted.backlight != applied.backlight
        {
            let result = backlight.apply(wanted.backlight);
            state::lock(&state).backlight_error = error_text("Backlight", result);
        }
        if let Some(screen) = &mut screen {
            let mut result = Ok(());
            if wanted.display != applied.display {
                result = screen.apply(wanted.display);
            }
            let result = result.and_then(|()| screen.show(&screen::lines(APP, &wanted)));
            let error = result.err().map(|error| format!("{error:#}"));
            if error != wanted.display_error {
                if let Some(error) = &error {
                    error!("Display: {error}");
                }
                state::lock(&state).display_error = error;
            }
        }
        applied = wanted;
    }
    // The server and the Wi-Fi driver stop when this function returns.
    // Thus the delay is here.
    info!("Restart");
    thread::sleep(RESTART_DELAY);
    Ok(())
}

/// Gives the driver of a part, or `None` if the part did not start.
/// `record` gets the error text for the report of `GET /`.
fn started<T>(name: &str, result: Result<T>, record: impl FnOnce(Option<String>)) -> Option<T> {
    match result {
        Ok(driver) => Some(driver),
        Err(error) => {
            record(error_text(name, Err(error)));
            None
        }
    }
}

/// Writes an error to the log, and gives its text for the report.
fn error_text(name: &str, result: Result<()>) -> Option<String> {
    let error = result.err()?;
    error!("{name}: {error:#}");
    Some(format!("{error:#}"))
}
