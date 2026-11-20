//! Write of an application image to the other application partition.

use anyhow::{Context, Result, ensure};
use esp_idf_svc::sys::{self, EspError, esp};

use crate::system::{self, Partition};

const CHUNK_SIZE: usize = 4096;
/// Size of `esp_image_header_t`.
const IMAGE_HEADER_SIZE: usize = 24;
const IMAGE_MAGIC: u8 = 0xE9;
/// Chip identifier of the ESP32 in the image header.
const ESP32_CHIP_ID: u16 = 0;

/// An OTA update in progress. If the value drops before `finish`, the
/// update stops and the boot partition does not change.
struct OtaUpdate {
    handle: sys::esp_ota_handle_t,
    partition: Partition,
    is_complete: bool,
}

impl OtaUpdate {
    fn begin(partition: Partition) -> Result<Self, EspError> {
        let mut handle = 0;
        // SAFETY: the 2 pointers are valid. With sequential writes,
        // ESP-IDF erases each flash sector immediately before it
        // writes the sector.
        esp!(unsafe {
            sys::esp_ota_begin(
                partition,
                sys::OTA_WITH_SEQUENTIAL_WRITES as usize,
                &mut handle,
            )
        })?;
        Ok(Self {
            handle,
            partition,
            is_complete: false,
        })
    }

    fn write(&mut self, data: &[u8]) -> Result<(), EspError> {
        // SAFETY: the buffer is valid for `data.len()` bytes.
        esp!(unsafe { sys::esp_ota_write(self.handle, data.as_ptr().cast(), data.len()) })
    }

    /// Checks the written image, then makes it the boot partition.
    fn finish(mut self) -> Result<(), EspError> {
        // `esp_ota_end` releases the handle, also when it gives an error.
        self.is_complete = true;
        // SAFETY: the handle comes from `esp_ota_begin`.
        esp!(unsafe { sys::esp_ota_end(self.handle) })?;
        system::set_boot_partition(self.partition)
    }
}

impl Drop for OtaUpdate {
    fn drop(&mut self) {
        if !self.is_complete {
            // SAFETY: the handle comes from `esp_ota_begin`.
            unsafe { sys::esp_ota_abort(self.handle) };
        }
    }
}

/// OTA state of the running application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    New,
    PendingVerify,
    Valid,
    Invalid,
    Aborted,
    Undefined,
    Unknown,
}

impl State {
    pub fn text(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::PendingVerify => "pending verify",
            Self::Valid => "valid",
            Self::Invalid => "invalid",
            Self::Aborted => "aborted",
            Self::Undefined => "undefined",
            Self::Unknown => "unknown",
        }
    }
}

/// OTA state of the running application.
pub fn running_state() -> Result<State> {
    let partition = system::running_partition().context("no running partition")?;
    let mut state = 0;
    // SAFETY: the 2 pointers are valid.
    esp!(unsafe { sys::esp_ota_get_state_partition(partition, &mut state) })?;
    Ok(match state {
        sys::esp_ota_img_states_t_ESP_OTA_IMG_NEW => State::New,
        sys::esp_ota_img_states_t_ESP_OTA_IMG_PENDING_VERIFY => State::PendingVerify,
        sys::esp_ota_img_states_t_ESP_OTA_IMG_VALID => State::Valid,
        sys::esp_ota_img_states_t_ESP_OTA_IMG_INVALID => State::Invalid,
        sys::esp_ota_img_states_t_ESP_OTA_IMG_ABORTED => State::Aborted,
        sys::esp_ota_img_states_t_ESP_OTA_IMG_UNDEFINED => State::Undefined,
        _ => State::Unknown,
    })
}

/// Marks the running application as valid. After this call, the
/// bootloader does not go back to the previous application.
pub fn mark_valid() -> Result<()> {
    // SAFETY: the function has no precondition. It writes the OTA data
    // partition only.
    esp!(unsafe { sys::esp_ota_mark_app_valid_cancel_rollback() })?;
    Ok(())
}

/// Makes the other application partition the boot partition.
///
/// Returns the label of the partition.
pub fn select_other_app() -> Result<String> {
    let partition = system::other_app_partition().context("no other application partition")?;
    let label = system::label(partition);
    system::app_description(partition)
        .with_context(|| format!("the partition {label} has no correct application"))?;
    system::set_boot_partition(partition)
        .with_context(|| format!("cannot select the partition {label}"))?;
    Ok(label)
}

/// Writes an application image of `length` bytes to the other
/// application partition, then makes it the boot partition.
///
/// `read` gives the next bytes of the image. Returns the label of the
/// partition.
pub fn install(length: usize, mut read: impl FnMut(&mut [u8]) -> Result<usize>) -> Result<String> {
    let partition = system::other_app_partition().context("no other application partition")?;
    let label = system::label(partition);
    ensure!(
        (IMAGE_HEADER_SIZE..=partition.size as usize).contains(&length),
        "the image has {length} bytes, the partition {label} has {} bytes",
        partition.size,
    );

    // Examine the image header before the first flash write.
    let mut buffer = vec![0u8; CHUNK_SIZE];
    let mut received = 0;
    while received < IMAGE_HEADER_SIZE {
        let count = read(&mut buffer[received..])?;
        ensure!(count > 0, "the body stopped in the image header");
        received += count;
    }
    let chip_id = u16::from_le_bytes([buffer[12], buffer[13]]);
    ensure!(
        buffer[0] == IMAGE_MAGIC && chip_id == ESP32_CHIP_ID,
        "the body is not an ESP32 application image",
    );

    let mut update = OtaUpdate::begin(partition)?;
    update.write(&buffer[..received])?;
    while received < length {
        let count = read(&mut buffer)?;
        ensure!(count > 0, "the body stopped after {received} bytes");
        update.write(&buffer[..count])?;
        received += count;
    }
    update
        .finish()
        .with_context(|| format!("the image in the partition {label} is not correct"))?;
    Ok(label)
}
