//! Time: SNTP and the local time zone.

use std::ffi::CString;
use std::time::{SystemTime, UNIX_EPOCH};

use esp_idf_svc::sntp::{EspSntp, SntpConf};
use esp_idf_svc::sys;
use log::{error, info};

/// A Unix time before this value (2024-01-01) is not an NTP time.
const MIN_UNIX_TIME: u64 = 1_704_067_200;
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Local time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u8,
    pub day: u8,
    /// 0 is Sunday.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl LocalTime {
    pub fn minutes(&self) -> u16 {
        u16::from(self.hour) * 60 + u16::from(self.minute)
    }

    pub fn digits(&self) -> [u8; 4] {
        [
            self.hour / 10,
            self.hour % 10,
            self.minute / 10,
            self.minute % 10,
        ]
    }

    /// For example `Fri 20 Nov`.
    pub fn date_text(&self) -> String {
        format!(
            "{} {} {}",
            WEEKDAYS[usize::from(self.weekday % 7)],
            self.day,
            MONTHS[usize::from((self.month + 11) % 12)]
        )
    }

    /// For example `2026-11-20 14:38:05`.
    pub fn text(&self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

pub struct Clock {
    _sntp: Option<EspSntp<'static>>,
}

impl Clock {
    /// Starts SNTP with the server first (then the default servers),
    /// and sets the time zone (POSIX format). SNTP uses lwIP: start
    /// the network first.
    pub fn start(ntp_server: &str, time_zone: &str) -> Self {
        set_time_zone(time_zone);
        let mut configuration = SntpConf::default();
        configuration.servers[0] = ntp_server;
        let sntp = match EspSntp::new(&configuration) {
            Ok(sntp) => Some(sntp),
            Err(cause) => {
                error!("SNTP: {cause}");
                None
            }
        };
        info!("SNTP: server {ntp_server}, time zone {time_zone}");
        Self { _sntp: sntp }
    }

    /// Starts SNTP again with other settings.
    pub fn restart(&mut self, ntp_server: &str, time_zone: &str) {
        // Only one SNTP service can exist: the old one stops first.
        self._sntp = None;
        *self = Self::start(ntp_server, time_zone);
    }
}

/// Sets the time zone (POSIX format) of the local time.
pub fn set_time_zone(time_zone: &str) {
    let (Ok(name), Ok(value)) = (CString::new("TZ"), CString::new(time_zone)) else {
        return;
    };
    // SAFETY: the 2 strings end with NUL. Only the main task changes
    // or reads the environment of the time zone.
    unsafe {
        sys::setenv(name.as_ptr(), value.as_ptr(), 1);
        sys::tzset();
    }
}

/// Unix time, or `None` if the device has no NTP time yet.
pub fn unix_time() -> Option<u64> {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    (seconds >= MIN_UNIX_TIME).then_some(seconds)
}

/// Local time, or `None` if the device has no NTP time yet.
pub fn local_time() -> Option<LocalTime> {
    let seconds = sys::time_t::try_from(unix_time()?).ok()?;
    let mut fields = sys::tm::default();
    // SAFETY: the 2 pointers are valid.
    let result = unsafe { sys::localtime_r(&seconds, &mut fields) };
    if result.is_null() {
        return None;
    }
    Some(LocalTime {
        year: fields.tm_year + 1900,
        month: u8::try_from(fields.tm_mon + 1).ok()?,
        day: u8::try_from(fields.tm_mday).ok()?,
        weekday: u8::try_from(fields.tm_wday).ok()?,
        hour: u8::try_from(fields.tm_hour).ok()?,
        minute: u8::try_from(fields.tm_min).ok()?,
        second: u8::try_from(fields.tm_sec).ok()?,
    })
}
