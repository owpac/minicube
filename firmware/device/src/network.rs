//! Wi-Fi: station first, then an access point if the station fails.

use std::fmt;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use esp_idf_svc::eventloop::{EspSubscription, EspSystemEventLoop, System};
use esp_idf_svc::hal::modem::WifiModemPeripheral;
use esp_idf_svc::sys::{self, esp};
use esp_idf_svc::wifi::{
    AccessPointConfiguration, AuthMethod, BlockingWifi, ClientConfiguration, Configuration,
    EspWifi, WifiEvent,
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

/// Name and password of a Wi-Fi network. The text form does not show
/// the password.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub ssid: String,
    pub password: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Credentials")
            .field("ssid", &self.ssid)
            .finish_non_exhaustive()
    }
}

impl Credentials {
    /// The Wi-Fi network of the build, if the build has one.
    pub fn of_build() -> Option<Self> {
        Some(Self {
            ssid: STATION_SSID?.to_owned(),
            password: STATION_PASSWORD?.to_owned(),
        })
    }

    fn client_configuration(&self) -> Result<ClientConfiguration> {
        // The threshold WPA accepts WPA, WPA2 and WPA3 networks.
        let auth_method = if self.password.is_empty() {
            AuthMethod::None
        } else {
            AuthMethod::WPA
        };
        Ok(ClientConfiguration {
            ssid: self
                .ssid
                .as_str()
                .try_into()
                .map_err(|_| anyhow!("the SSID is too long"))?,
            password: self
                .password
                .as_str()
                .try_into()
                .map_err(|_| anyhow!("the password is too long"))?,
            auth_method,
            ..Default::default()
        })
    }
}

/// State of the Wi-Fi connection, with the address of the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Station(Ipv4Addr),
    AccessPoint(Ipv4Addr),
    Down,
}

pub struct Network {
    wifi: Wifi,
    station: Option<ClientConfiguration>,
    /// Access point of the rescue firmware: the station did not start.
    is_rescue_access_point: bool,
    /// Access point that the firmware opened beside the station.
    setup_access_point: Option<AccessPointConfiguration>,
    last_attempt: Instant,
    /// Number of lost connections of the station since the start.
    disconnections: Arc<AtomicU32>,
    /// Keeps the subscription that counts the disconnections.
    _disconnection_events: EspSubscription<'static, System>,
}

impl Network {
    /// Joins the Wi-Fi network of the build. If the station does not
    /// connect in 30 s, starts the access point `minicube-rescue`.
    pub fn start(
        modem: impl WifiModemPeripheral + 'static,
        event_loop: EspSystemEventLoop,
    ) -> Result<Self> {
        Self::start_with(modem, event_loop, Credentials::of_build(), true)
    }

    /// Joins a Wi-Fi network. If the station does not connect in 30 s,
    /// starts the access point `minicube-rescue` if
    /// `rescue_access_point` is true. If not, the station continues to
    /// try: call `keep_connected` at a regular interval.
    pub fn start_with(
        modem: impl WifiModemPeripheral + 'static,
        event_loop: EspSystemEventLoop,
        credentials: Option<Credentials>,
        rescue_access_point: bool,
    ) -> Result<Self> {
        // `None` for the NVS partition, then RAM storage: the Wi-Fi
        // driver does not read or write the flash.
        let driver = EspWifi::new(modem, event_loop.clone(), None)?;
        // SAFETY: the Wi-Fi driver is initialized.
        esp!(unsafe { sys::esp_wifi_set_storage(sys::wifi_storage_t_WIFI_STORAGE_RAM) })?;
        let disconnections = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&disconnections);
        let mut is_connected = false;
        let disconnection_events =
            event_loop.subscribe::<WifiEvent, _>(move |event| match event {
                WifiEvent::StaConnected(_) => is_connected = true,
                WifiEvent::StaDisconnected(info) => {
                    // A failed connection attempt has no connection to
                    // lose. ASSOC_LEAVE is a stop that the firmware asks.
                    let is_local_stop = sys::wifi_err_reason_t::from(info.reason())
                        == sys::wifi_err_reason_t_WIFI_REASON_ASSOC_LEAVE;
                    if is_connected && !is_local_stop {
                        counter.fetch_add(1, Ordering::Relaxed);
                    }
                    is_connected = false;
                }
                _ => {}
            })?;
        let wifi = BlockingWifi::wrap(driver, event_loop)?;
        let mut network = Self {
            wifi,
            station: None,
            is_rescue_access_point: false,
            setup_access_point: None,
            last_attempt: Instant::now(),
            disconnections,
            _disconnection_events: disconnection_events,
        };

        let result = match &credentials {
            Some(credentials) => network.join_station(credentials),
            None => Err(anyhow!("no Wi-Fi network")),
        };
        if let Err(error) = result {
            warn!("Station: {error:#}");
            if rescue_access_point {
                network.start_rescue_access_point()?;
            }
        }
        network.last_attempt = Instant::now();
        Ok(network)
    }

    pub fn link(&self) -> Link {
        let wifi = self.wifi.wifi();
        if self.is_rescue_access_point {
            return match (self.wifi.is_started(), wifi.ap_netif().get_ip_info()) {
                (Ok(true), Ok(info)) => Link::AccessPoint(info.ip),
                _ => Link::Down,
            };
        }
        match (self.wifi.is_up(), wifi.sta_netif().get_ip_info()) {
            (Ok(true), Ok(info)) => Link::Station(info.ip),
            _ => Link::Down,
        }
    }

    /// Address of the access point that the firmware opened beside the
    /// station, if it is open.
    pub fn setup_access_point(&self) -> Option<Ipv4Addr> {
        self.setup_access_point.as_ref()?;
        self.wifi
            .wifi()
            .ap_netif()
            .get_ip_info()
            .ok()
            .map(|info| info.ip)
    }

    /// Number of lost connections of the station since the start: a
    /// disconnection after a connection. The count does not include the
    /// failed connection attempts and the stops that the firmware asks.
    pub fn disconnections(&self) -> u32 {
        self.disconnections.load(Ordering::Relaxed)
    }

    /// Signal strength of the access point of the station, in dBm.
    pub fn rssi(&self) -> Option<i32> {
        let mut record = sys::wifi_ap_record_t::default();
        // SAFETY: the pointer is valid.
        let result = unsafe { sys::esp_wifi_sta_get_ap_info(&mut record) };
        (result == sys::ESP_OK).then_some(i32::from(record.rssi))
    }

    /// Asks the station to connect again after a lost connection.
    ///
    /// While an access point is open beside the station, the station
    /// does not try: a scan of the station changes the channel, and
    /// the clients of the access point lose the connection.
    pub fn keep_connected(&mut self) {
        if self.station.is_none()
            || self.is_rescue_access_point
            || self.setup_access_point.is_some()
            || self.last_attempt.elapsed() < RECONNECT_INTERVAL
        {
            return;
        }
        if matches!(self.wifi.is_connected(), Ok(false)) {
            self.last_attempt = Instant::now();
            warn!("Station: no connection");
            if let Err(error) = self.wifi.wifi_mut().connect() {
                warn!("Station: {error}");
            }
        }
    }

    /// Opens an access point beside the station, for the setup of the
    /// device. The station stays connected if it has a connection.
    pub fn open_setup_access_point(&mut self, ssid: &str, password: &str) -> Result<()> {
        let access_point = AccessPointConfiguration {
            ssid: ssid
                .try_into()
                .map_err(|_| anyhow!("the SSID is too long"))?,
            password: password
                .try_into()
                .map_err(|_| anyhow!("the password is too long"))?,
            auth_method: AuthMethod::WPA2Personal,
            ..Default::default()
        };
        let station = self.station.clone().unwrap_or_default();
        self.apply(&Configuration::Mixed(station, access_point.clone()), false)?;
        self.setup_access_point = Some(access_point);
        // A restart of the driver stops the station: one attempt, and
        // no more while the access point is open.
        if self.station.is_some() && matches!(self.wifi.is_connected(), Ok(false)) {
            let _ = self.wifi.wifi_mut().connect();
        }
        info!("Setup access point {ssid} is open");
        Ok(())
    }

    /// Closes the access point of the setup. The station continues.
    pub fn close_setup_access_point(&mut self) -> Result<()> {
        if self.setup_access_point.take().is_none() {
            return Ok(());
        }
        let station = self.station.clone().unwrap_or_default();
        self.apply(&Configuration::Client(station), false)?;
        // The next call of `keep_connected` tries at once.
        if let Some(time) = Instant::now().checked_sub(RECONNECT_INTERVAL) {
            self.last_attempt = time;
        }
        info!("Setup access point is closed");
        Ok(())
    }

    /// Joins another network without a restart. If the station does
    /// not connect in 30 s, the station goes back to the previous
    /// network, and the function gives an error.
    pub fn change_station(&mut self, credentials: &Credentials) -> Result<Ipv4Addr> {
        let previous = self.station.clone();
        match self.join_station(credentials) {
            Ok(()) => Ok(self.wifi.wifi().sta_netif().get_ip_info()?.ip),
            Err(error) => {
                warn!("Station: {error:#}");
                // Without a previous network, the station stops: the
                // settings of the caller keep no network.
                self.station.clone_from(&previous);
                if let Some(previous) = previous {
                    let configuration = self.configuration(previous);
                    self.apply(&configuration, true)?;
                    let _ = self.wifi.wifi_mut().connect();
                }
                self.last_attempt = Instant::now();
                Err(error)
            }
        }
    }

    /// The configuration of the driver for a station, with the setup
    /// access point if it is open.
    fn configuration(&self, station: ClientConfiguration) -> Configuration {
        match &self.setup_access_point {
            Some(access_point) => Configuration::Mixed(station, access_point.clone()),
            None => Configuration::Client(station),
        }
    }

    /// Applies a configuration to the driver.
    ///
    /// ESP-IDF refuses a station configuration while the station tries
    /// to connect (`ESP_ERR_WIFI_STATE`). Thus, if the direct change
    /// gives an error, or if `restart` is true, the function stops the
    /// driver, applies the configuration, then starts the driver again.
    /// A restart of the driver stops the station connection.
    fn apply(&mut self, configuration: &Configuration, restart: bool) -> Result<()> {
        if !restart {
            match self.wifi.set_configuration(configuration) {
                Ok(()) => {
                    if !self.wifi.is_started()? {
                        self.wifi.start()?;
                    }
                    return Ok(());
                }
                Err(error) => warn!("Wi-Fi: {error}, the driver restarts"),
            }
        }
        if self.wifi.is_started()? {
            self.wifi.stop()?;
        }
        self.wifi.set_configuration(configuration)?;
        self.wifi.start()?;
        Ok(())
    }

    fn join_station(&mut self, credentials: &Credentials) -> Result<()> {
        let station = credentials.client_configuration()?;
        let configuration = self.configuration(station.clone());
        self.apply(&configuration, true)?;
        self.station = Some(station);

        let deadline = Instant::now() + STATION_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                bail!("no connection in {} s", STATION_TIMEOUT.as_secs());
            }
            // An error here is not fatal: the driver can be in a
            // connection attempt already.
            if let Err(error) = self.wifi.wifi_mut().connect() {
                warn!("Station: {error}");
            }
            let wifi = &self.wifi;
            let is_down = || wifi.is_up().map(|is_up| !is_up);
            if self
                .wifi
                .ip_wait_while(is_down, Some(remaining.min(ATTEMPT_TIMEOUT)))
                .is_ok()
            {
                let address = self.wifi.wifi().sta_netif().get_ip_info()?.ip;
                info!("Station: connected, http://{address}/");
                return Ok(());
            }
        }
    }

    fn start_rescue_access_point(&mut self) -> Result<()> {
        if self.wifi.is_started()? {
            self.wifi.stop()?;
        }
        self.wifi
            .set_configuration(&Configuration::AccessPoint(AccessPointConfiguration {
                ssid: ACCESS_POINT_SSID
                    .try_into()
                    .map_err(|_| anyhow!("the SSID is too long"))?,
                password: ACCESS_POINT_PASSWORD
                    .try_into()
                    .map_err(|_| anyhow!("the password is too long"))?,
                auth_method: AuthMethod::WPA2Personal,
                ..Default::default()
            }))?;
        self.wifi.start()?;
        self.wifi.wait_netif_up()?;
        self.is_rescue_access_point = true;
        let address = self.wifi.wifi().ap_netif().get_ip_info()?.ip;
        info!("Access point {ACCESS_POINT_SSID}: http://{address}/");
        Ok(())
    }
}
