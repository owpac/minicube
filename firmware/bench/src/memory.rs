//! Free memory, PSRAM, chip package, CPU frequency and Wi-Fi state.

use std::fmt::Write as _;

use anyhow::{Result, ensure};
use esp_idf_svc::sys;

/// Free heap of one type of memory, in bytes.
#[derive(Clone, Copy, Default)]
pub struct Heap {
    pub total: usize,
    pub free: usize,
    pub largest_block: usize,
    /// Smallest free size after the start of the device.
    pub minimum_free: usize,
}

impl Heap {
    fn of(capabilities: u32) -> Self {
        // SAFETY: the functions only read the state of the heap.
        unsafe {
            Self {
                total: sys::heap_caps_get_total_size(capabilities),
                free: sys::heap_caps_get_free_size(capabilities),
                largest_block: sys::heap_caps_get_largest_free_block(capabilities),
                minimum_free: sys::heap_caps_get_minimum_free_size(capabilities),
            }
        }
    }

    pub fn internal() -> Self {
        Self::of(sys::MALLOC_CAP_INTERNAL | sys::MALLOC_CAP_8BIT)
    }

    /// All zero if the device has no PSRAM.
    pub fn psram() -> Self {
        Self::of(sys::MALLOC_CAP_SPIRAM)
    }

    fn text(&self) -> String {
        format!(
            "total {} KiB, free {} KiB, largest block {} KiB, minimum free {} KiB",
            kib(self.total),
            kib(self.free),
            kib(self.largest_block),
            kib(self.minimum_free)
        )
    }
}

fn kib(bytes: usize) -> String {
    format!("{:.1}", bytes as f32 / 1024.0)
}

/// Free memory before a test, and the smallest free memory during the
/// test. The test calls `sample` at each step: after an allocation,
/// after each frame or each strip of pixels.
pub struct Probe {
    internal_before: Heap,
    psram_before: Heap,
    internal_minimum: usize,
    psram_minimum: usize,
}

impl Probe {
    pub fn start() -> Self {
        let internal_before = Heap::internal();
        let psram_before = Heap::psram();
        Self {
            internal_before,
            psram_before,
            internal_minimum: internal_before.free,
            psram_minimum: psram_before.free,
        }
    }

    pub fn sample(&mut self) {
        self.internal_minimum = self.internal_minimum.min(Heap::internal().free);
        self.psram_minimum = self.psram_minimum.min(Heap::psram().free);
    }

    pub fn report(&self) -> String {
        let internal_after = Heap::internal();
        let psram_after = Heap::psram();
        let mut text = format!(
            "Internal RAM free: before {} KiB, minimum during the test {} KiB, after {} KiB \
             (largest block before {} KiB)\n",
            kib(self.internal_before.free),
            kib(self.internal_minimum),
            kib(internal_after.free),
            kib(self.internal_before.largest_block),
        );
        if self.psram_before.total > 0 {
            let _ = writeln!(
                text,
                "PSRAM free: before {} KiB, minimum during the test {} KiB, after {} KiB \
                 (largest block before {} KiB)",
                kib(self.psram_before.free),
                kib(self.psram_minimum),
                kib(psram_after.free),
                kib(self.psram_before.largest_block),
            );
        } else {
            text.push_str("PSRAM free: no PSRAM\n");
        }
        text
    }
}

/// Internal RAM that a test keeps free for Wi-Fi and lwIP.
pub const INTERNAL_RESERVE: usize = 48 * 1024;

/// With a PSRAM, malloc puts a block of more than this size in the
/// PSRAM (CONFIG_SPIRAM_MALLOC_ALWAYSINTERNAL).
const ALWAYS_INTERNAL_SIZE: usize = 16 * 1024;

/// Gives an error if the free RAM is less than `size` bytes plus the
/// reserve for Wi-Fi and lwIP, or if no free block has
/// `largest_block` bytes. Some allocations of a decoder stop the
/// firmware if they fail: this check comes first.
pub fn ensure_free(size: usize, largest_block: usize) -> Result<()> {
    let internal = Heap::internal();
    let psram = Heap::psram();
    let free = internal.free + psram.free;
    ensure!(
        free >= size + INTERNAL_RESERVE && internal.free >= INTERNAL_RESERVE,
        "the test needs {size} bytes of RAM and keeps {INTERNAL_RESERVE} bytes of internal \
         RAM free, but only {free} bytes are free ({} bytes of internal RAM)",
        internal.free
    );
    let largest = internal.largest_block.max(psram.largest_block);
    ensure!(
        largest >= largest_block,
        "the test needs a free block of {largest_block} bytes, but the largest free block \
         has {largest} bytes"
    );
    Ok(())
}

/// True if a block of `size` bytes can stay in RAM for a test, and
/// leaves `reserve` bytes of internal RAM for Wi-Fi and the decoder.
pub fn can_hold(size: usize, reserve: usize) -> bool {
    let internal = Heap::internal();
    let is_in_psram = size > ALWAYS_INTERNAL_SIZE && Heap::psram().largest_block >= size;
    if is_in_psram {
        return internal.free >= reserve;
    }
    internal.largest_block >= size && internal.free.saturating_sub(size) >= reserve
}

/// A buffer of `length` values. Gives an error, not an abort, if the
/// RAM is not sufficient.
pub fn buffer<T: Clone>(length: usize, value: T) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values.try_reserve_exact(length)?;
    values.resize(length, value);
    Ok(values)
}

/// `esp_chip_info_t` of `esp_chip_info.h`.
#[repr(C)]
#[derive(Default)]
struct ChipInfo {
    model: u32,
    features: u32,
    revision: u16,
    cores: u8,
}

/// `CHIP_FEATURE_EMB_PSRAM` of `esp_chip_info.h`.
const CHIP_FEATURE_EMBEDDED_PSRAM: u32 = 1 << 7;

// The bindings of esp-idf-sys do not have these functions of
// `esp_chip_info.h`, `esp_private/esp_clk.h` and `esp_psram.h`.
unsafe extern "C" {
    fn esp_chip_info(info: *mut ChipInfo);
    fn esp_clk_cpu_freq() -> i32;
}

#[cfg(esp_idf_spiram)]
unsafe extern "C" {
    fn esp_psram_is_initialized() -> bool;
    fn esp_psram_get_size() -> usize;
}

/// Names of the ESP32 packages, from `soc/efuse_defs.h`.
fn package_name(package: u32) -> &'static str {
    match package {
        0 => "ESP32-D0WDQ6 (no PSRAM in the package)",
        1 => "ESP32-D0WD / D0WDQ5 (no PSRAM in the package)",
        2 => "ESP32-D2WD (no PSRAM in the package)",
        4 => "ESP32-U4WDH",
        5 => "ESP32-PICO-D4",
        6 => "ESP32-PICO-V3-02 (2 MiB PSRAM in the package)",
        7 => "ESP32-D0WDR2-V3 (2 MiB PSRAM in the package)",
        _ => "unknown package",
    }
}

#[cfg(esp_idf_spiram)]
fn psram_lines() -> String {
    // SAFETY: the 2 functions only read the state of the driver.
    let (is_found, size) = unsafe { (esp_psram_is_initialized(), esp_psram_get_size()) };
    format!(
        "PSRAM support in this build: yes (CONFIG_SPIRAM, CONFIG_SPIRAM_IGNORE_NOTFOUND)\n\
         PSRAM found: {is_found}\n\
         PSRAM size: {size} bytes\n"
    )
}

/// A build without CONFIG_SPIRAM cannot find a PSRAM: the result
/// "no PSRAM" is then not a measure.
#[cfg(not(esp_idf_spiram))]
fn psram_lines() -> String {
    "PSRAM support in this build: no (CONFIG_SPIRAM is not set)\n".to_owned()
}

/// Power save mode of the Wi-Fi station.
pub fn power_save_name() -> String {
    let mut mode = sys::wifi_ps_type_t_WIFI_PS_NONE;
    // SAFETY: the pointer is valid.
    if unsafe { sys::esp_wifi_get_ps(&mut mode) } != sys::ESP_OK {
        return "unknown".to_owned();
    }
    match mode {
        sys::wifi_ps_type_t_WIFI_PS_NONE => "none",
        sys::wifi_ps_type_t_WIFI_PS_MIN_MODEM => "min",
        sys::wifi_ps_type_t_WIFI_PS_MAX_MODEM => "max",
        _ => "unknown",
    }
    .to_owned()
}

/// Signal strength and channel of the access point of the station.
pub fn wifi_line() -> String {
    let mut record = sys::wifi_ap_record_t::default();
    // SAFETY: the pointer is valid.
    let result = unsafe { sys::esp_wifi_sta_get_ap_info(&mut record) };
    if result != sys::ESP_OK {
        return format!(
            "Wi-Fi: no access point (error {result}), power save {}\n",
            power_save_name()
        );
    }
    format!(
        "Wi-Fi: RSSI {} dBm, channel {}, power save {}\n",
        record.rssi,
        record.primary,
        power_save_name()
    )
}

/// Text that `GET /` adds to the report of the device.
pub fn details() -> String {
    let mut chip = ChipInfo::default();
    // SAFETY: the pointer is valid, and `ChipInfo` has the layout of
    // `esp_chip_info_t`. The other functions only read a state.
    let (cpu_frequency, package) = unsafe {
        esp_chip_info(&mut chip);
        (esp_clk_cpu_freq(), sys::esp_efuse_get_pkg_ver())
    };
    let embedded_psram = chip.features & CHIP_FEATURE_EMBEDDED_PSRAM != 0;
    let mut text = String::from("Bench:\n");
    let _ = writeln!(text, "CPU frequency: {} MHz", cpu_frequency / 1_000_000);
    let _ = writeln!(text, "Chip package: {package} ({})", package_name(package));
    let _ = writeln!(text, "Chip feature embedded PSRAM: {embedded_psram}");
    text.push_str(&psram_lines());
    let _ = writeln!(text, "Internal RAM: {}", Heap::internal().text());
    let _ = writeln!(text, "PSRAM: {}", Heap::psram().text());
    text.push_str(&wifi_line());
    text
}
