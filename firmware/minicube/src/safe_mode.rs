//! Safe mode: only the parts that the rescue firmware tested on the
//! device on 2026-11-20.
//!
//! The firmware starts in this mode after 3 abnormal restarts in a
//! row. The mode reads the Wi-Fi network of the NVS, read only. If the
//! station does not connect in 30 s, it opens the access point
//! `minicube-rescue`. It has an HTTP server with `/`, `/ota`, `/reboot`
//! and `/boot-official`. It does not write the NVS, and does not use
//! the display, the touch pad or the TRMNL client. Only `/reboot` and
//! `/ota` stop this mode.

use std::thread;
use std::time::Duration;

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::http::Method;
use log::{info, warn};
use minicube_device::http::{self, confirmed, send_text};
use minicube_device::network::Network;
use minicube_device::system;

use crate::{APP, boot, store};

const POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Time for the HTTP server to send its last response.
const RESTART_DELAY: Duration = Duration::from_secs(1);

pub fn run() -> Result<()> {
    warn!("Safe mode: {} abnormal restarts in a row", boot::crashes());
    let peripherals = Peripherals::take()?;
    let credentials = store::read_wifi();
    info!(
        "Safe mode: Wi-Fi network of the NVS: {}",
        credentials
            .as_ref()
            .map_or("none", |credentials| credentials.ssid.as_str())
    );
    let mut network = Network::start_with(
        peripherals.modem,
        EspSystemEventLoop::take()?,
        credentials,
        true,
    )?;
    let mut server = http::server()?;
    server.fn_handler("/", Method::Get, |request| {
        let text = format!(
            "{}Mode: safe mode, after {} abnormal restarts in a row (last reset: {}).\n\
             Use POST /ota?confirm=yes to install a firmware, or POST /reboot?confirm=yes \
             to start the normal mode again.\n",
            system::report(APP),
            boot::crashes(),
            boot::reset_text(),
        );
        send_text(request, 200, &text)
    })?;
    server.fn_handler("/ota", Method::Post, |request| {
        confirmed(request, http::install)
    })?;
    server.fn_handler("/reboot", Method::Post, |request| {
        confirmed(request, http::reboot)
    })?;
    server.fn_handler("/boot-official", Method::Post, |request| {
        confirmed(request, http::boot_official)
    })?;

    while !system::is_restart_requested() {
        thread::sleep(POLL_INTERVAL);
        network.keep_connected();
    }
    info!("Restart");
    thread::sleep(RESTART_DELAY);
    Ok(())
}
