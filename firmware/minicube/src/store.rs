//! Settings and credentials in the NVS, namespace `minicube`.
//!
//! The NVS partition also holds other data
//! (namespaces `misc`, `nvs.net80211`, `phy`, `dhcp_state`). Thus the
//! store never erases the partition: if the partition does not open,
//! the firmware keeps its settings in RAM and the report gives the
//! error. The store writes a key only if its value changes.

use anyhow::Result;
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use log::{error, info};
use minicube_device::network::Credentials;
use minicube_logic::night::Schedule;
use minicube_logic::settings::Settings;

const NAMESPACE: &str = "minicube";
/// Largest text value: a URL of 128 bytes and the NUL character.
const TEXT_BUFFER_SIZE: usize = 160;

mod key {
    pub const WIFI_SSID: &str = "wifi_ssid";
    pub const WIFI_PASSWORD: &str = "wifi_pass";
    pub const SERVER_URL: &str = "server_url";
    pub const TIME_ZONE: &str = "tz";
    pub const NTP_SERVER: &str = "ntp_server";
    pub const DAY_LEVEL: &str = "day_level";
    pub const NIGHT_LEVEL: &str = "night_level";
    pub const NIGHT_START: &str = "night_start";
    pub const NIGHT_END: &str = "night_end";
    pub const API_KEY: &str = "api_key";
    pub const FRIENDLY_ID: &str = "friendly_id";
    pub const AUTO_VALID: &str = "auto_valid";
}

/// The Wi-Fi network of the NVS, for the safe mode. The function opens
/// the namespace read only: it never writes the NVS. `None` if the NVS
/// does not open or has no network.
pub fn read_wifi() -> Option<Credentials> {
    let partition = EspDefaultNvsPartition::take_with(false).ok()?;
    let nvs = EspNvs::<NvsDefault>::new(partition, NAMESPACE, false).ok()?;
    let mut buffer = [0u8; TEXT_BUFFER_SIZE];
    let ssid = nvs
        .get_str(key::WIFI_SSID, &mut buffer)
        .ok()
        .flatten()
        .filter(|ssid| !ssid.is_empty())?
        .to_owned();
    let password = nvs
        .get_str(key::WIFI_PASSWORD, &mut buffer)
        .ok()
        .flatten()
        .unwrap_or_default()
        .to_owned();
    Some(Credentials { ssid, password })
}

pub struct Store {
    partition: Option<EspDefaultNvsPartition>,
    nvs: Option<EspNvs<NvsDefault>>,
    /// Last error of the NVS, for the report.
    pub error: Option<String>,
}

impl Store {
    pub fn open() -> Self {
        // `take_with(false)`: if the partition is full, it stays as it
        // is. `take()` erases it.
        let result = EspDefaultNvsPartition::take_with(false).and_then(|partition| {
            EspNvs::new(partition.clone(), NAMESPACE, true).map(|nvs| (partition, nvs))
        });
        match result {
            Ok((partition, nvs)) => Self {
                partition: Some(partition),
                nvs: Some(nvs),
                error: None,
            },
            Err(cause) => {
                error!("NVS: {cause}");
                Self {
                    partition: None,
                    nvs: None,
                    error: Some(format!("the NVS does not open: {cause}")),
                }
            }
        }
    }

    /// The NVS partition, for a second handle (the trace).
    pub fn partition(&self) -> Option<EspDefaultNvsPartition> {
        self.partition.clone()
    }

    pub fn is_open(&self) -> bool {
        self.nvs.is_some()
    }

    /// Settings of the NVS. At the first start, the namespace has no
    /// Wi-Fi network: the store writes `build` (`None` for the general
    /// image) and the defaults.
    pub fn load_settings(&mut self, build: Option<&Credentials>) -> Settings {
        let (ssid, password) = build.map_or(("", ""), |credentials| {
            (credentials.ssid.as_str(), credentials.password.as_str())
        });
        let defaults = Settings::with_network(ssid, password);
        let Some(stored_ssid) = self.text(key::WIFI_SSID) else {
            info!("NVS: first start, the store writes the settings of the build");
            self.save_settings(&defaults);
            return defaults;
        };
        let schedule = Schedule {
            day_level: self
                .u8(key::DAY_LEVEL)
                .unwrap_or(defaults.schedule.day_level),
            night_level: self
                .u8(key::NIGHT_LEVEL)
                .unwrap_or(defaults.schedule.night_level),
            night_start: self
                .u16(key::NIGHT_START)
                .unwrap_or(defaults.schedule.night_start),
            night_end: self
                .u16(key::NIGHT_END)
                .unwrap_or(defaults.schedule.night_end),
        };
        Settings {
            wifi_ssid: stored_ssid,
            wifi_password: self.text(key::WIFI_PASSWORD).unwrap_or_default(),
            server_url: self.text(key::SERVER_URL).unwrap_or(defaults.server_url),
            time_zone: self.text(key::TIME_ZONE).unwrap_or(defaults.time_zone),
            ntp_server: self.text(key::NTP_SERVER).unwrap_or(defaults.ntp_server),
            schedule,
        }
    }

    pub fn save_settings(&mut self, settings: &Settings) {
        self.set_text(key::WIFI_SSID, &settings.wifi_ssid);
        self.set_text(key::WIFI_PASSWORD, &settings.wifi_password);
        self.set_text(key::SERVER_URL, &settings.server_url);
        self.set_text(key::TIME_ZONE, &settings.time_zone);
        self.set_text(key::NTP_SERVER, &settings.ntp_server);
        self.save_schedule(&settings.schedule);
    }

    /// Writes the backlight schedule. Each key changes only if its
    /// value changes.
    pub fn save_schedule(&mut self, schedule: &Schedule) {
        self.set_u8(key::DAY_LEVEL, schedule.day_level);
        self.set_u8(key::NIGHT_LEVEL, schedule.night_level);
        self.set_u16(key::NIGHT_START, schedule.night_start);
        self.set_u16(key::NIGHT_END, schedule.night_end);
    }

    /// API key and friendly ID of the server.
    pub fn credentials(&self) -> (Option<String>, Option<String>) {
        (self.text(key::API_KEY), self.text(key::FRIENDLY_ID))
    }

    pub fn set_credentials(&mut self, api_key: &str, friendly_id: &str) {
        self.set_text(key::API_KEY, api_key);
        self.set_text(key::FRIENDLY_ID, friendly_id);
    }

    pub fn clear_credentials(&mut self) {
        self.remove(key::API_KEY);
        self.remove(key::FRIENDLY_ID);
    }

    /// True after the first manual validation: the next versions
    /// validate themselves after their checks.
    pub fn auto_valid(&self) -> bool {
        self.u8(key::AUTO_VALID) == Some(1)
    }

    pub fn set_auto_valid(&mut self) {
        self.set_u8(key::AUTO_VALID, 1);
    }

    fn record<T>(&mut self, name: &str, result: Result<T, impl std::fmt::Display>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(cause) => {
                error!("NVS {name}: {cause}");
                self.error = Some(format!("NVS {name}: {cause}"));
                None
            }
        }
    }

    fn text(&self, name: &str) -> Option<String> {
        let nvs = self.nvs.as_ref()?;
        let mut buffer = [0u8; TEXT_BUFFER_SIZE];
        nvs.get_str(name, &mut buffer)
            .ok()
            .flatten()
            .map(str::to_owned)
    }

    fn u8(&self, name: &str) -> Option<u8> {
        self.nvs.as_ref()?.get_u8(name).ok().flatten()
    }

    fn u16(&self, name: &str) -> Option<u16> {
        self.nvs.as_ref()?.get_u16(name).ok().flatten()
    }

    fn set_text(&mut self, name: &str, value: &str) {
        if self.nvs.is_none() || self.text(name).as_deref() == Some(value) {
            return;
        }
        let result = self.nvs.as_ref().map(|nvs| nvs.set_str(name, value));
        if let Some(result) = result {
            self.record(name, result);
        }
    }

    fn set_u8(&mut self, name: &str, value: u8) {
        if self.nvs.is_none() || self.u8(name) == Some(value) {
            return;
        }
        let result = self.nvs.as_ref().map(|nvs| nvs.set_u8(name, value));
        if let Some(result) = result {
            self.record(name, result);
        }
    }

    fn set_u16(&mut self, name: &str, value: u16) {
        if self.nvs.is_none() || self.u16(name) == Some(value) {
            return;
        }
        let result = self.nvs.as_ref().map(|nvs| nvs.set_u16(name, value));
        if let Some(result) = result {
            self.record(name, result);
        }
    }

    fn remove(&mut self, name: &str) {
        let result = self.nvs.as_ref().map(|nvs| nvs.remove(name));
        if let Some(result) = result {
            self.record(name, result);
        }
    }
}
