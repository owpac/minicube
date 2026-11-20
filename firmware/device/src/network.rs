//! Wi-Fi: station first, then an access point if the station fails.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::WifiModemPeripheral;
use esp_idf_svc::sys::{self, esp};
use esp_idf_svc::wifi::{
    AccessPointConfiguration, AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi,
};
use log::{info, warn};

/// Wi-Fi network of the device. The build command gives the 2 values.
/// Do not write them to the log.
const STATION_SSID: Option<&str> = option_env!("MINICUBE_WIFI_SSID");
const STATION_PASSWORD: Option<&str> = option_env!("MINICUBE_WIFI_PASSWORD");

pub const ACCESS_POINT_SSID: &str = "minicube-rescue";
pub const ACCESS_POINT_PASSWORD: &str = "minicube-rescue";

const STATION_TIMEOUT: Duration = Duration::from_secs(30);
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);
const RECONNECT_INTERVAL: Duration = Duration::from_secs(10);

type Wifi = BlockingWifi<EspWifi<'static>>;

/// State of the Wi-Fi connection, with the address of the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Station(Ipv4Addr),
    AccessPoint(Ipv4Addr),
    Down,
}

pub struct Network {
    wifi: Wifi,
    is_station: bool,
    last_attempt: Instant,
}

impl Network {
    /// Joins the Wi-Fi network of the build. If the station does not
    /// connect in 30 s, starts the access point `minicube-rescue`.
    pub fn start(
        modem: impl WifiModemPeripheral + 'static,
        event_loop: EspSystemEventLoop,
    ) -> Result<Self> {
        // `None` for the NVS partition, then RAM storage: the Wi-Fi
        // driver does not read or write the flash.
        let driver = EspWifi::new(modem, event_loop.clone(), None)?;
        // SAFETY: the Wi-Fi driver is initialized.
        esp!(unsafe { sys::esp_wifi_set_storage(sys::wifi_storage_t_WIFI_STORAGE_RAM) })?;
        let mut wifi = BlockingWifi::wrap(driver, event_loop)?;

        let is_station = match join_station(&mut wifi) {
            Ok(()) => true,
            Err(error) => {
                warn!("Station: {error:#}");
                start_access_point(&mut wifi)?;
                false
            }
        };
        Ok(Self {
            wifi,
            is_station,
            last_attempt: Instant::now(),
        })
    }

    pub fn link(&self) -> Link {
        let wifi = self.wifi.wifi();
        let (netif, is_up) = if self.is_station {
            (wifi.sta_netif(), self.wifi.is_up())
        } else {
            (wifi.ap_netif(), self.wifi.is_started())
        };
        match (is_up, netif.get_ip_info()) {
            (Ok(true), Ok(info)) if self.is_station => Link::Station(info.ip),
            (Ok(true), Ok(info)) => Link::AccessPoint(info.ip),
            _ => Link::Down,
        }
    }

    /// Asks the station to connect again after a lost connection.
    pub fn keep_connected(&mut self) {
        if !self.is_station || self.last_attempt.elapsed() < RECONNECT_INTERVAL {
            return;
        }
        if matches!(self.wifi.is_connected(), Ok(false)) {
            self.last_attempt = Instant::now();
            warn!("Station: connection lost");
            if let Err(error) = self.wifi.wifi_mut().connect() {
                warn!("Station: {error}");
            }
        }
    }
}

fn join_station(wifi: &mut Wifi) -> Result<()> {
    let (Some(ssid), Some(password)) = (STATION_SSID, STATION_PASSWORD) else {
        bail!("the build has no Wi-Fi network");
    };
    // The threshold WPA accepts WPA, WPA2 and WPA3 networks.
    let auth_method = if password.is_empty() {
        AuthMethod::None
    } else {
        AuthMethod::WPA
    };
    wifi.set_configuration(&Configuration::Client(ClientConfiguration {
        ssid: ssid
            .try_into()
            .map_err(|_| anyhow!("the SSID is too long"))?,
        password: password
            .try_into()
            .map_err(|_| anyhow!("the password is too long"))?,
        auth_method,
        ..Default::default()
    }))?;
    wifi.start()?;

    let deadline = Instant::now() + STATION_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!("no connection in {} s", STATION_TIMEOUT.as_secs());
        }
        // An error here is not fatal: the driver can be in a
        // connection attempt already.
        if let Err(error) = wifi.wifi_mut().connect() {
            warn!("Station: {error}");
        }
        let is_down = || wifi.is_up().map(|is_up| !is_up);
        if wifi
            .ip_wait_while(is_down, Some(remaining.min(ATTEMPT_TIMEOUT)))
            .is_ok()
        {
            let address = wifi.wifi().sta_netif().get_ip_info()?.ip;
            info!("Station: connected, http://{address}/");
            return Ok(());
        }
    }
}

fn start_access_point(wifi: &mut Wifi) -> Result<()> {
    if wifi.is_started()? {
        wifi.stop()?;
    }
    wifi.set_configuration(&Configuration::AccessPoint(AccessPointConfiguration {
        ssid: ACCESS_POINT_SSID
            .try_into()
            .map_err(|_| anyhow!("the SSID is too long"))?,
        password: ACCESS_POINT_PASSWORD
            .try_into()
            .map_err(|_| anyhow!("the password is too long"))?,
        auth_method: AuthMethod::WPA2Personal,
        ..Default::default()
    }))?;
    wifi.start()?;
    wifi.wait_netif_up()?;
    let address = wifi.wifi().ap_netif().get_ip_info()?.ip;
    info!("Access point {ACCESS_POINT_SSID}: http://{address}/");
    Ok(())
}
