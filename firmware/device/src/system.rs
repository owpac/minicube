//! Facts about the chip, the flash and the partitions.

use std::ffi::CStr;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use esp_idf_svc::sys::{self, EspError, esp};

/// Name and version of the application that uses this crate.
#[derive(Clone, Copy)]
pub struct App {
    pub name: &'static str,
    pub version: &'static str,
}

/// A record of the partition table. ESP-IDF keeps each record in
/// memory until the device restarts.
pub type Partition = &'static sys::esp_partition_t;

/// `esp_chip_info_t` of `esp_chip_info.h`.
#[repr(C)]
#[derive(Default)]
struct ChipInfo {
    model: u32,
    features: u32,
    /// Major revision * 100 + minor revision.
    revision: u16,
    cores: u8,
}

/// `CHIP_ESP32` of `esp_chip_model_t`.
const CHIP_MODEL_ESP32: u32 = 1;

// The bindings of esp-idf-sys do not have these 2 functions of
// `esp_chip_info.h` and `esp_flash_encrypt.h`.
unsafe extern "C" {
    fn esp_chip_info(info: *mut ChipInfo);
    fn esp_flash_encryption_enabled() -> bool;
}

static RESTART_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Asks the main loop to restart the device.
pub fn request_restart() {
    RESTART_REQUESTED.store(true, Ordering::Relaxed);
}

pub fn is_restart_requested() -> bool {
    RESTART_REQUESTED.load(Ordering::Relaxed)
}

pub fn restart() -> ! {
    // SAFETY: `esp_restart` has no precondition.
    unsafe { sys::esp_restart() }
}

/// Size of the flash that ESP-IDF uses, in bytes.
pub fn flash_size() -> Result<u32, EspError> {
    let mut size = 0;
    // SAFETY: a null chip is the default flash chip.
    esp!(unsafe { sys::esp_flash_get_size(ptr::null_mut(), &mut size) })?;
    Ok(size)
}

/// Size that the flash chip gives in its identifier, in bytes.
fn physical_flash_size() -> Result<u32, EspError> {
    let mut size = 0;
    // SAFETY: a null chip is the default flash chip.
    esp!(unsafe { sys::esp_flash_get_physical_size(ptr::null_mut(), &mut size) })?;
    Ok(size)
}

fn flash_identifier() -> Result<u32, EspError> {
    let mut identifier = 0;
    // SAFETY: a null chip is the default flash chip.
    esp!(unsafe { sys::esp_flash_read_id(ptr::null_mut(), &mut identifier) })?;
    Ok(identifier)
}

/// Reads flash bytes, without decryption.
pub fn read_flash(offset: u32, buffer: &mut [u8]) -> Result<(), EspError> {
    // SAFETY: the buffer is valid for `buffer.len()` bytes. A null chip
    // is the default flash chip.
    esp!(unsafe {
        sys::esp_flash_read(
            ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            offset,
            buffer.len() as u32,
        )
    })
}

fn partition_from(pointer: *const sys::esp_partition_t) -> Option<Partition> {
    // SAFETY: a partition pointer of ESP-IDF is null, or it stays valid
    // until the device restarts.
    unsafe { pointer.as_ref() }
}

pub fn running_partition() -> Option<Partition> {
    // SAFETY: the function has no precondition.
    partition_from(unsafe { sys::esp_ota_get_running_partition() })
}

fn boot_partition() -> Option<Partition> {
    // SAFETY: the function has no precondition.
    partition_from(unsafe { sys::esp_ota_get_boot_partition() })
}

/// The OTA partition after the running partition. With 2 OTA
/// partitions, it is the application partition that does not run.
pub fn other_app_partition() -> Option<Partition> {
    // SAFETY: a null start partition is the running partition.
    partition_from(unsafe { sys::esp_ota_get_next_update_partition(ptr::null()) })
}

fn partitions() -> Vec<Partition> {
    let mut partitions = Vec::new();
    // SAFETY: a null label finds all the labels.
    let mut iterator = unsafe {
        sys::esp_partition_find(
            sys::esp_partition_type_t_ESP_PARTITION_TYPE_ANY,
            sys::esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_ANY,
            ptr::null(),
        )
    };
    while !iterator.is_null() {
        // SAFETY: the iterator is not null. `esp_partition_next`
        // releases the iterator when it returns null.
        unsafe {
            partitions.extend(partition_from(sys::esp_partition_get(iterator)));
            iterator = sys::esp_partition_next(iterator);
        }
    }
    partitions
}

pub fn label(partition: Partition) -> String {
    text(&partition.label)
}

pub fn app_description(partition: Partition) -> Result<sys::esp_app_desc_t, EspError> {
    let mut description = sys::esp_app_desc_t::default();
    // SAFETY: the 2 pointers are valid.
    esp!(unsafe { sys::esp_ota_get_partition_description(partition, &mut description) })?;
    Ok(description)
}

/// The version of the application of a partition, or `None` if the
/// partition has no correct application.
pub fn app_version(partition: Partition) -> Option<String> {
    app_description(partition)
        .ok()
        .map(|description| text(&description.version))
}

/// True if a partition has a complete application image: the checksum
/// and the SHA-256 of the image are correct. The first bytes of an
/// update that did not complete can give a version, but the image is
/// not complete. The function reads the full image from the flash.
pub fn has_complete_app(partition: Partition) -> bool {
    let position = sys::esp_partition_pos_t {
        offset: partition.address,
        size: partition.size,
    };
    let mut metadata = sys::esp_image_metadata_t::default();
    // SAFETY: the 2 pointers are valid during the call. The function
    // only reads the flash.
    esp!(unsafe {
        sys::esp_image_verify(
            sys::esp_image_load_mode_t_ESP_IMAGE_VERIFY_SILENT,
            &position,
            &mut metadata,
        )
    })
    .is_ok()
}

/// The last application partition that the bootloader marked as
/// invalid: an application that went back to the previous application.
pub fn last_invalid_partition() -> Option<Partition> {
    // SAFETY: the function has no precondition.
    partition_from(unsafe { sys::esp_ota_get_last_invalid_partition() })
}

pub fn set_boot_partition(partition: Partition) -> Result<(), EspError> {
    // SAFETY: the partition pointer is valid. The function checks the
    // image, then writes the OTA data partition only.
    esp!(unsafe { sys::esp_ota_set_boot_partition(partition) })
}

/// Text of a C character array, to the first NUL character.
///
/// A C character is a `u8` for the Xtensa target.
fn text(characters: &[u8]) -> String {
    let length = characters
        .iter()
        .position(|&character| character == 0)
        .unwrap_or(characters.len());
    String::from_utf8_lossy(&characters[..length]).into_owned()
}

fn or_error<T: ToString>(result: Result<T, EspError>) -> String {
    match result {
        Ok(value) => value.to_string(),
        Err(error) => format!("error: {error}"),
    }
}

fn partition_name(partition: Option<Partition>) -> String {
    partition.map_or_else(|| "not found".to_owned(), label)
}

fn ota_state(partition: Partition) -> Result<&'static str, EspError> {
    let mut state = 0;
    // SAFETY: the 2 pointers are valid.
    esp!(unsafe { sys::esp_ota_get_state_partition(partition, &mut state) })?;
    Ok(match state {
        sys::esp_ota_img_states_t_ESP_OTA_IMG_NEW => "new",
        sys::esp_ota_img_states_t_ESP_OTA_IMG_PENDING_VERIFY => "pending verify",
        sys::esp_ota_img_states_t_ESP_OTA_IMG_VALID => "valid",
        sys::esp_ota_img_states_t_ESP_OTA_IMG_INVALID => "invalid",
        sys::esp_ota_img_states_t_ESP_OTA_IMG_ABORTED => "aborted",
        sys::esp_ota_img_states_t_ESP_OTA_IMG_UNDEFINED => "undefined",
        _ => "unknown",
    })
}

fn mac_address() -> Result<String, EspError> {
    let mut mac = [0u8; 6];
    // SAFETY: the buffer has the 6 bytes that the function writes.
    esp!(unsafe { sys::esp_efuse_mac_get_default(mac.as_mut_ptr()) })?;
    Ok(mac.map(|byte| format!("{byte:02x}")).join(":"))
}

fn chip() -> String {
    let mut info = ChipInfo::default();
    // SAFETY: the pointer is valid, and `ChipInfo` has the layout of
    // `esp_chip_info_t`.
    unsafe { esp_chip_info(&mut info) };
    let model = match info.model {
        CHIP_MODEL_ESP32 => "ESP32".to_owned(),
        other => format!("model {other}"),
    };
    let (major, minor) = (info.revision / 100, info.revision % 100);
    format!("{model} revision v{major}.{minor}, {} cores", info.cores)
}

/// State of the secure boot eFuses of the ESP32: `ABS_DONE_0` for the
/// version 1, `ABS_DONE_1` for the version 2.
///
/// `esp_secure_boot_enabled` is an inline C function. For an
/// application without the secure boot option, it always gives false.
/// Thus this function reads the eFuses.
fn secure_boot() -> String {
    // SAFETY: the 2 statics are the eFuse field tables of ESP-IDF.
    let (version_1, version_2) = unsafe {
        (
            sys::esp_efuse_read_field_bit((&raw mut sys::ESP_EFUSE_ABS_DONE_0).cast()),
            sys::esp_efuse_read_field_bit((&raw mut sys::ESP_EFUSE_ABS_DONE_1).cast()),
        )
    };
    format!(
        "{} (V1 eFuse: {version_1}, V2 eFuse: {version_2})",
        version_1 || version_2
    )
}

fn partition_lines(partition: Partition) -> Vec<String> {
    let mut lines = vec![format!(
        "  {:<16} type {:#04x}  subtype {:#04x}  offset {:#08x}  size {:#08x}",
        label(partition),
        partition.type_,
        partition.subtype,
        partition.address,
        partition.size,
    )];
    if partition.type_ == sys::esp_partition_type_t_ESP_PARTITION_TYPE_APP {
        let description = app_description(partition).map(|description| {
            format!(
                "{} {}, ESP-IDF {}, {} {}",
                text(&description.project_name),
                text(&description.version),
                text(&description.idf_ver),
                text(&description.date),
                text(&description.time),
            )
        });
        lines.push(format!("    application: {}", or_error(description)));
        lines.push(format!("    OTA state: {}", or_error(ota_state(partition))));
    }
    lines
}

/// Plain text report for `GET /`.
pub fn report(app: App) -> String {
    // SAFETY: the functions have no precondition. ESP-IDF gives a
    // static C string for its version.
    let (idf_version, flash_encryption, free_heap) = unsafe {
        (
            CStr::from_ptr(sys::esp_get_idf_version()).to_string_lossy(),
            esp_flash_encryption_enabled(),
            sys::esp_get_free_heap_size(),
        )
    };
    let running = running_partition();
    let mut lines = vec![
        format!("{} {}", app.name, app.version),
        format!("ESP-IDF: {idf_version}"),
        format!("Chip: {}", chip()),
        format!("MAC: {}", or_error(mac_address())),
        format!("Flash size: {} bytes", or_error(flash_size())),
        format!(
            "Flash size from the chip identifier: {} bytes",
            or_error(physical_flash_size())
        ),
        format!(
            "Flash identifier: {}",
            or_error(flash_identifier().map(|identifier| format!("{identifier:#08x}")))
        ),
        format!("Running partition: {}", partition_name(running)),
        format!("Boot partition: {}", partition_name(boot_partition())),
        format!(
            "OTA state of the running partition: {}",
            running.map_or_else(|| "not found".to_owned(), |it| or_error(ota_state(it)))
        ),
        format!("Flash encryption: {flash_encryption}"),
        format!("Secure boot: {}", secure_boot()),
        format!("Free heap: {free_heap} bytes"),
        "Partitions:".to_owned(),
    ];
    lines.extend(partitions().into_iter().flat_map(partition_lines));
    lines.join("\n") + "\n"
}
