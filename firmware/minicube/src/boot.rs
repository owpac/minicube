//! Crash counter in the RTC memory, and the reset reason.
//!
//! The section `.rtc_noinit` keeps its value after a panic, a watchdog
//! reset and a software restart. A power on gives a random value. Thus
//! the record has a magic number and a check value. The record needs no
//! write to the flash. `minicube_logic::boot` gives the rule.

use std::ptr;

use esp_idf_svc::sys;
use minicube_logic::boot::{self, Mode, Record, Reset};

const MAGIC: u32 = 0x6D63_6231;

#[repr(C)]
#[derive(Clone, Copy)]
struct Stored {
    magic: u32,
    crashes: u32,
    is_requested: u32,
    check: u32,
}

impl Stored {
    fn check_value(magic: u32, crashes: u32, is_requested: u32) -> u32 {
        magic ^ crashes.rotate_left(8) ^ is_requested.rotate_left(16) ^ 0xA5A5_5A5A
    }

    fn of(record: Record) -> Self {
        let crashes = u32::from(record.crashes);
        let is_requested = u32::from(record.is_requested);
        Self {
            magic: MAGIC,
            crashes,
            is_requested,
            check: Self::check_value(MAGIC, crashes, is_requested),
        }
    }

    fn record(self) -> Option<Record> {
        let is_correct = self.magic == MAGIC
            && self.check == Self::check_value(self.magic, self.crashes, self.is_requested)
            && self.is_requested <= 1;
        is_correct.then(|| Record {
            crashes: u8::try_from(self.crashes).unwrap_or(u8::MAX),
            is_requested: self.is_requested == 1,
        })
    }
}

// The initial value is not used: the section has no load data.
#[unsafe(link_section = ".rtc_noinit")]
static mut STORED: Stored = Stored {
    magic: 0,
    crashes: 0,
    is_requested: 0,
    check: 0,
};

fn read() -> Option<Record> {
    // SAFETY: only the main task reads and writes this static, before
    // the other tasks start or before a restart.
    unsafe { ptr::read_volatile(&raw const STORED) }.record()
}

fn write(record: Record) {
    // SAFETY: see `read`.
    unsafe { ptr::write_volatile(&raw mut STORED, Stored::of(record)) };
}

fn reason() -> sys::esp_reset_reason_t {
    // SAFETY: the function has no precondition.
    unsafe { sys::esp_reset_reason() }
}

/// Reset reason of this start.
pub fn reset() -> Reset {
    match reason() {
        sys::esp_reset_reason_t_ESP_RST_POWERON => Reset::PowerOn,
        sys::esp_reset_reason_t_ESP_RST_SW => Reset::Software,
        sys::esp_reset_reason_t_ESP_RST_PANIC => Reset::Panic,
        sys::esp_reset_reason_t_ESP_RST_INT_WDT
        | sys::esp_reset_reason_t_ESP_RST_TASK_WDT
        | sys::esp_reset_reason_t_ESP_RST_WDT => Reset::Watchdog,
        sys::esp_reset_reason_t_ESP_RST_BROWNOUT => Reset::Brownout,
        _ => Reset::Other,
    }
}

/// Name of the reset reason, for the report and the header
/// `Reset-Reason` of the TRMNL protocol.
pub fn reset_text() -> &'static str {
    match reason() {
        sys::esp_reset_reason_t_ESP_RST_POWERON => "ESP_RST_POWERON",
        sys::esp_reset_reason_t_ESP_RST_EXT => "ESP_RST_EXT",
        sys::esp_reset_reason_t_ESP_RST_SW => "ESP_RST_SW",
        sys::esp_reset_reason_t_ESP_RST_PANIC => "ESP_RST_PANIC",
        sys::esp_reset_reason_t_ESP_RST_INT_WDT => "ESP_RST_INT_WDT",
        sys::esp_reset_reason_t_ESP_RST_TASK_WDT => "ESP_RST_TASK_WDT",
        sys::esp_reset_reason_t_ESP_RST_WDT => "ESP_RST_WDT",
        sys::esp_reset_reason_t_ESP_RST_DEEPSLEEP => "ESP_RST_DEEPSLEEP",
        sys::esp_reset_reason_t_ESP_RST_BROWNOUT => "ESP_RST_BROWNOUT",
        _ => "ESP_RST_UNKNOWN",
    }
}

/// Reads the record of the previous start, and writes the record of
/// this start. Gives the mode of this start.
pub fn start() -> (Mode, Record) {
    let (mode, record) = boot::start(read(), reset());
    write(record);
    (mode, record)
}

/// Marks the next restart as asked by the firmware: it does not count
/// as a crash.
pub fn mark_requested() {
    let mut record = read().unwrap_or_default();
    record.is_requested = true;
    write(record);
}

/// Cancels `mark_requested`: the restart did not occur.
pub fn clear_requested() {
    let mut record = read().unwrap_or_default();
    record.is_requested = false;
    write(record);
}

/// Sets the crash counter to 0, after some minutes of normal work.
pub fn clear_crashes() {
    write(Record::default());
}

/// Number of abnormal restarts in a row.
pub fn crashes() -> u8 {
    read().map_or(0, |record| record.crashes)
}
