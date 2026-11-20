//! Free memory, and allocations that give an error, not an abort.
//!
//! The Cube-Max has no PSRAM. With Wi-Fi and the HTTP server, 149 KiB
//! of internal RAM are free, and the largest free block is 108 KiB. A
//! Rust allocation that fails stops the firmware. Thus the large
//! buffers come from `buffer`, and a decoder with allocations that can
//! abort runs only after `ensure_free`.

use anyhow::{Result, ensure};
use esp_idf_svc::sys;

/// Free heap of one type of memory, in bytes.
#[derive(Clone, Copy, Debug, Default)]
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

    pub fn text(&self) -> String {
        format!(
            "total {} KiB, free {} KiB, largest block {} KiB, minimum free {} KiB",
            kib(self.total),
            kib(self.free),
            kib(self.largest_block),
            kib(self.minimum_free)
        )
    }
}

/// A size in KiB, with one decimal.
pub fn kib(bytes: usize) -> String {
    format!("{:.1}", bytes as f32 / 1024.0)
}

/// Internal RAM that a task keeps free for Wi-Fi and lwIP.
pub const INTERNAL_RESERVE: usize = 48 * 1024;

/// With a PSRAM, malloc puts a block of more than this size in the
/// PSRAM (CONFIG_SPIRAM_MALLOC_ALWAYSINTERNAL).
const ALWAYS_INTERNAL_SIZE: usize = 16 * 1024;

/// Gives an error if the free RAM is less than `size` bytes plus
/// `reserve`, or if no free block has `largest_block` bytes. Some
/// allocations of a decoder or of TLS stop the firmware if they fail:
/// this check comes first.
pub fn ensure_free_with(size: usize, largest_block: usize, reserve: usize) -> Result<()> {
    let internal = Heap::internal();
    let psram = Heap::psram();
    let free = internal.free + psram.free;
    ensure!(
        free >= size + reserve && internal.free >= reserve,
        "the task needs {size} bytes of RAM and keeps {reserve} bytes of internal RAM free, \
         but only {free} bytes are free ({} bytes of internal RAM)",
        internal.free
    );
    let largest = internal.largest_block.max(psram.largest_block);
    ensure!(
        largest >= largest_block,
        "the task needs a free block of {largest_block} bytes, but the largest free block \
         has {largest} bytes"
    );
    Ok(())
}

/// `ensure_free_with` with the reserve for Wi-Fi and lwIP.
pub fn ensure_free(size: usize, largest_block: usize) -> Result<()> {
    ensure_free_with(size, largest_block, INTERNAL_RESERVE)
}

/// True if a block of `size` bytes can stay in RAM, and leaves
/// `reserve` bytes of internal RAM for Wi-Fi and the decoder.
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
