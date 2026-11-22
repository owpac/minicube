//! Crash counter and safe mode.
//!
//! After the validation of the application, the bootloader does not go
//! back to the previous application, and the device has no serial
//! access. Thus a firmware that stops again and again must start in a
//! safe mode: only Wi-Fi and the OTA endpoint.
//!
//! The firmware keeps a `Record` in the RTC memory that survives a
//! panic and a software restart, but not a power loss. This module
//! gives the rule. The firmware gives the reset reason and the record.

/// Number of abnormal restarts in a row that start the safe mode.
pub const CRASH_LIMIT: u8 = 3;
/// A new version with the automatic validation goes back to the
/// previous version if it is not valid after this time. The automatic
/// validation needs 2 minutes: the limit leaves time for some errors of
/// the server.
pub const VALIDATION_LIMIT_SECONDS: u64 = 15 * 60;

/// True if the running application must give up and start the previous
/// application: it is "pending verify", it validates itself (not the
/// first manual installation), and it is not valid after
/// `VALIDATION_LIMIT_SECONDS`.
pub fn must_roll_back(
    is_pending_verify: bool,
    is_automatic: bool,
    is_valid: bool,
    uptime_seconds: u64,
) -> bool {
    is_pending_verify && is_automatic && !is_valid && uptime_seconds >= VALIDATION_LIMIT_SECONDS
}

/// Reset reason, from `esp_reset_reason`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reset {
    /// Power on, or a reason that clears the RTC memory.
    PowerOn,
    /// `esp_restart`.
    Software,
    Panic,
    Watchdog,
    Brownout,
    Other,
}

/// Record in the RTC memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Record {
    /// Number of abnormal restarts in a row.
    pub crashes: u8,
    /// True if the firmware asked for the restart: `/reboot`, `/ota`,
    /// or the restart for a fragmented heap.
    pub is_requested: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Safe,
}

/// Gives the mode of this start and the new record.
///
/// `previous` is `None` if the RTC memory has no correct record, for
/// example after a power on.
pub fn start(previous: Option<Record>, reset: Reset) -> (Mode, Record) {
    let crashes = match (previous, reset) {
        (None, _) | (_, Reset::PowerOn) => 0,
        (Some(record), _) if record.is_requested => 0,
        (Some(record), _) => record.crashes.saturating_add(1),
    };
    let mode = if crashes >= CRASH_LIMIT {
        Mode::Safe
    } else {
        Mode::Normal
    };
    let record = Record {
        crashes,
        is_requested: false,
    };
    (mode, record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_on_starts_normal_with_zero_crashes() {
        let previous = Record {
            crashes: 5,
            is_requested: false,
        };
        assert_eq!(
            start(Some(previous), Reset::PowerOn),
            (Mode::Normal, Record::default())
        );
        assert_eq!(start(None, Reset::Panic), (Mode::Normal, Record::default()));
    }

    #[test]
    fn three_abnormal_restarts_start_the_safe_mode() {
        let (_, mut record) = start(None, Reset::PowerOn);
        let mut modes = Vec::new();
        for reset in [Reset::Panic, Reset::Watchdog, Reset::Software] {
            let (mode, next) = start(Some(record), reset);
            modes.push(mode);
            record = next;
        }
        assert_eq!(modes, [Mode::Normal, Mode::Normal, Mode::Safe]);
        assert_eq!(record.crashes, 3);
    }

    #[test]
    fn a_software_restart_without_request_counts() {
        let previous = Record {
            crashes: 2,
            is_requested: false,
        };
        assert_eq!(start(Some(previous), Reset::Software).0, Mode::Safe);
    }

    #[test]
    fn a_requested_restart_clears_the_counter() {
        let previous = Record {
            crashes: 7,
            is_requested: true,
        };
        assert_eq!(
            start(Some(previous), Reset::Software),
            (Mode::Normal, Record::default())
        );
    }

    #[test]
    fn a_new_version_without_validation_goes_back_after_15_minutes() {
        assert!(!must_roll_back(true, true, false, 14 * 60));
        assert!(must_roll_back(true, true, false, 15 * 60));
        assert!(!must_roll_back(true, true, true, 60 * 60));
        assert!(!must_roll_back(true, false, false, 60 * 60));
        assert!(!must_roll_back(false, true, false, 60 * 60));
    }

    #[test]
    fn the_counter_does_not_overflow() {
        let previous = Record {
            crashes: u8::MAX,
            is_requested: false,
        };
        assert_eq!(start(Some(previous), Reset::Panic).1.crashes, u8::MAX);
    }
}
