//! Settings of the device, and their changes from a form.

use std::fmt;

use crate::form;
use crate::night::{self, Schedule};

/// The image of the firmware is general: it has no server. The user
/// gives the server in the form of the setup access point.
pub const DEFAULT_SERVER_URL: &str = "";
/// POSIX time zone of Europe/Paris.
pub const DEFAULT_TIME_ZONE: &str = "CET-1CEST,M3.5.0,M10.5.0/3";
pub const DEFAULT_NTP_SERVER: &str = "pool.ntp.org";

/// IEEE 802.11 limits. ESP-IDF keeps the values in arrays of this size.
const MAX_SSID_BYTES: usize = 32;
const MIN_PASSWORD_BYTES: usize = 8;
const MAX_PASSWORD_BYTES: usize = 64;
const MAX_URL_BYTES: usize = 128;
const MAX_NAME_BYTES: usize = 63;

/// Names of the form fields. `confirm` is the field of the endpoints.
pub const FIELDS: [&str; 9] = [
    "wifi_ssid",
    "wifi_password",
    "server_url",
    "time_zone",
    "ntp_server",
    "day_level",
    "night_level",
    "night_start",
    "night_end",
];

#[derive(Clone, PartialEq, Eq)]
pub struct Settings {
    pub wifi_ssid: String,
    pub wifi_password: String,
    pub server_url: String,
    pub time_zone: String,
    pub ntp_server: String,
    pub schedule: Schedule,
}

/// The text form does not show the Wi-Fi password.
impl fmt::Debug for Settings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Settings")
            .field("wifi_ssid", &self.wifi_ssid)
            .field("server_url", &self.server_url)
            .field("time_zone", &self.time_zone)
            .field("ntp_server", &self.ntp_server)
            .field("schedule", &self.schedule)
            .finish_non_exhaustive()
    }
}

impl Settings {
    /// Settings with a Wi-Fi network and the defaults.
    pub fn with_network(wifi_ssid: &str, wifi_password: &str) -> Self {
        Self {
            wifi_ssid: wifi_ssid.to_owned(),
            wifi_password: wifi_password.to_owned(),
            server_url: DEFAULT_SERVER_URL.to_owned(),
            time_zone: DEFAULT_TIME_ZONE.to_owned(),
            ntp_server: DEFAULT_NTP_SERVER.to_owned(),
            schedule: Schedule::default(),
        }
    }
}

impl Settings {
    /// True if the device has no Wi-Fi network or no server: the user
    /// must give them in the form of the setup access point.
    pub fn needs_setup(&self) -> bool {
        self.wifi_ssid.is_empty() || self.server_url.is_empty()
    }
}

/// Parts of the settings that a change modified.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub wifi: bool,
    pub server: bool,
    pub clock: bool,
    pub schedule: bool,
}

impl Changes {
    pub fn any(&self) -> bool {
        self.wifi || self.server || self.clock || self.schedule
    }
}

/// Gives the settings with the changes of a form. The function checks
/// all the fields before it changes a value. The field `confirm` and
/// the fields of `ignored` are allowed. Another unknown field is an
/// error.
pub fn apply(
    settings: &Settings,
    pairs: &[(String, String)],
    ignored: &[&str],
) -> Result<(Settings, Changes), String> {
    let mut next = settings.clone();
    for (name, value) in pairs {
        match name.as_str() {
            "wifi_ssid" => {
                ensure_size(name, value, 1, MAX_SSID_BYTES)?;
                next.wifi_ssid.clone_from(value);
            }
            "wifi_password" => {
                if !value.is_empty() {
                    ensure_size(name, value, MIN_PASSWORD_BYTES, MAX_PASSWORD_BYTES)?;
                }
                next.wifi_password.clone_from(value);
            }
            "server_url" => {
                let url = value.trim_end_matches('/');
                let is_http = url.starts_with("https://") || url.starts_with("http://");
                if !is_http || url.contains(char::is_whitespace) || url.len() > MAX_URL_BYTES {
                    return Err(format!(
                        "server_url must be an http:// or https:// URL of {MAX_URL_BYTES} \
                         bytes or less, without spaces"
                    ));
                }
                next.server_url = url.to_owned();
            }
            "time_zone" => {
                ensure_size(name, value, 1, MAX_NAME_BYTES)?;
                ensure_printable(name, value)?;
                next.time_zone.clone_from(value);
            }
            "ntp_server" => {
                ensure_size(name, value, 1, MAX_NAME_BYTES)?;
                let is_host = value
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || ".-".contains(character));
                if !is_host {
                    return Err("ntp_server must be a host name or an IPv4 address".to_owned());
                }
                next.ntp_server.clone_from(value);
            }
            "day_level" => next.schedule.day_level = level(name, value)?,
            "night_level" => next.schedule.night_level = level(name, value)?,
            "night_start" => next.schedule.night_start = time(name, value)?,
            "night_end" => next.schedule.night_end = time(name, value)?,
            "confirm" => {}
            other if ignored.contains(&other) => {}
            other => return Err(format!("unknown field {other:?}")),
        }
    }
    let changes = changes(settings, &next);
    Ok((next, changes))
}

/// Parts of the settings that differ between `old` and `new`.
pub fn changes(old: &Settings, new: &Settings) -> Changes {
    Changes {
        wifi: new.wifi_ssid != old.wifi_ssid || new.wifi_password != old.wifi_password,
        server: new.server_url != old.server_url,
        clock: new.time_zone != old.time_zone || new.ntp_server != old.ntp_server,
        schedule: new.schedule != old.schedule,
    }
}

/// `apply` for the text of a form.
pub fn apply_form(
    settings: &Settings,
    text: &str,
    ignored: &[&str],
) -> Result<(Settings, Changes), String> {
    let pairs = form::parse(text).ok_or("the form is not correct URL-encoded UTF-8 text")?;
    apply(settings, &pairs, ignored)
}

fn ensure_size(name: &str, value: &str, minimum: usize, maximum: usize) -> Result<(), String> {
    if (minimum..=maximum).contains(&value.len()) {
        Ok(())
    } else {
        Err(format!(
            "{name} must have {minimum} to {maximum} bytes, not {}",
            value.len()
        ))
    }
}

fn ensure_printable(name: &str, value: &str) -> Result<(), String> {
    if value.chars().all(|character| character.is_ascii_graphic()) {
        Ok(())
    } else {
        Err(format!(
            "{name} must contain only printable ASCII characters"
        ))
    }
}

fn level(name: &str, value: &str) -> Result<u8, String> {
    value
        .parse()
        .map_err(|_| format!("{name} must be a number from 0 to 255"))
}

fn time(name: &str, value: &str) -> Result<u16, String> {
    night::parse_time(value).ok_or_else(|| format!("{name} must be a time HH:MM"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings::with_network("home", "secret-password")
    }

    #[test]
    fn applies_the_changes_of_a_form() {
        let text = "confirm=yes&server_url=https%3A%2F%2Fexample.test%2F&night_start=23%3A30\
                    &night_level=0&time_zone=UTC0";
        let (next, changes) = apply_form(&settings(), text, &[]).unwrap();
        assert_eq!(next.server_url, "https://example.test");
        assert_eq!(next.schedule.night_start, 23 * 60 + 30);
        assert_eq!(next.schedule.night_level, 0);
        assert_eq!(next.time_zone, "UTC0");
        assert_eq!(
            changes,
            Changes {
                wifi: false,
                server: true,
                clock: true,
                schedule: true,
            }
        );
    }

    #[test]
    fn refuses_all_the_changes_if_one_field_is_not_correct() {
        let text = "server_url=https://example.test&day_level=300";
        assert!(apply_form(&settings(), text, &[]).is_err());
        assert!(apply_form(&settings(), "server_url=ftp://example.test", &[]).is_err());
        assert!(apply_form(&settings(), "wifi_password=short", &[]).is_err());
        assert!(apply_form(&settings(), "wifi_ssid=", &[]).is_err());
        assert!(apply_form(&settings(), "ntp_server=a b", &[]).is_err());
        assert!(apply_form(&settings(), "night_end=7:00", &[]).is_err());
        assert!(apply_form(&settings(), "unknown=1", &[]).is_err());
    }

    #[test]
    fn allows_an_open_network_and_ignored_fields() {
        let (next, changes) = apply_form(
            &settings(),
            "wifi_ssid=guest&wifi_password=&step=1",
            &["step"],
        )
        .unwrap();
        assert_eq!(next.wifi_ssid, "guest");
        assert!(next.wifi_password.is_empty());
        assert!(changes.wifi);
    }

    #[test]
    fn the_text_form_does_not_show_the_password() {
        let text = format!("{:?}", settings());
        assert!(!text.contains("secret-password"));
        assert!(text.contains("home"));
    }

    #[test]
    fn the_default_settings_need_the_setup() {
        assert!(Settings::with_network("", "").needs_setup());
        assert!(settings().needs_setup());
        let (next, _) = apply_form(&settings(), "server_url=https://example.test", &[]).unwrap();
        assert!(!next.needs_setup());
        assert!(apply_form(&settings(), "server_url=", &[]).is_err());
    }

    #[test]
    fn no_change_gives_no_changes() {
        let (next, changes) = apply_form(&settings(), "confirm=yes", &[]).unwrap();
        assert_eq!(next, settings());
        assert!(!changes.any());
    }
}
