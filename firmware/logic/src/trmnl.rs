//! Messages of the TRMNL BYOS protocol, with the extensions of marbre.
//!
//! Sources: the API client of `trmnl-firmware` 1.8.20, the controllers
//! of larapaper 0.48.0 (`docs/larapaper.md`), and `docs/protocol.md` of
//! marbre for the extensions: the header `Capabilities`, the GIF files
//! and the fields `image_type`, `image_size` and `image_sha256`.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Name of the device model in larapaper. Auto-Join selects the model
/// with this name from the header `model-id`.
pub const MODEL: &str = "minicube";
pub const WIDTH: u16 = 240;
pub const HEIGHT: u16 = 240;
/// Limits of the time to the next `/api/display` request, in seconds.
/// In a sleep mode, larapaper can send up to 86 400 s. The device asks
/// again after one hour at most.
pub const MIN_REFRESH_SECONDS: u64 = 15;
pub const MAX_REFRESH_SECONDS: u64 = 3600;
pub const DEFAULT_REFRESH_SECONDS: u64 = 900;
/// Default time limit of each network operation of the image
/// download, in seconds.
pub const DEFAULT_IMAGE_TIMEOUT_SECONDS: u64 = 20;
/// The task watchdog of the device has a limit of 60 s, and one request
/// has up to 2 operations without a reset of the watchdog.
pub const MAX_IMAGE_TIMEOUT_SECONDS: u64 = 20;
/// Content type of a GIF file in `image_type`.
pub const GIF_TYPE: &str = "image/gif";
/// Size of a SHA-256 in bytes.
pub const SHA256_BYTES: usize = 32;

/// Headers of the extensions of marbre.
pub mod header {
    /// The features of the firmware, for example `gif, ota`.
    pub const CAPABILITIES: &str = "Capabilities";
    /// The largest PNG file that the firmware accepts, in bytes.
    pub const MAX_IMAGE_BYTES: &str = "Max-Image-Bytes";
    /// The largest GIF file that the firmware accepts, in bytes.
    pub const MAX_ANIMATION_BYTES: &str = "Max-Animation-Bytes";
    /// The largest firmware image that the firmware can install, in
    /// bytes.
    pub const MAX_FIRMWARE_BYTES: &str = "Max-Firmware-Bytes";
    /// The measured speed of the last loop of a GIF file.
    pub const ANIMATION_STATS: &str = "Animation-Stats";
}

/// Value of the header `Capabilities`. `None` if the firmware has no
/// extension: then it does not send the header.
pub fn capabilities(has_gif: bool, has_ota: bool) -> Option<String> {
    let mut names = Vec::new();
    if has_gif {
        names.push("gif");
    }
    if has_ota {
        names.push("ota");
    }
    (!names.is_empty()).then(|| names.join(", "))
}

/// Response of `GET /api/setup`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SetupResponse {
    #[serde(default, deserialize_with = "number_or_text")]
    pub status: Option<u64>,
    pub api_key: Option<String>,
    pub friendly_id: Option<String>,
    pub message: Option<String>,
}

impl SetupResponse {
    /// The API key and the friendly ID, if the response gives the 2.
    pub fn credentials(&self) -> Option<(&str, &str)> {
        let api_key = self.api_key.as_deref().filter(|key| !key.is_empty())?;
        let friendly_id = self.friendly_id.as_deref().unwrap_or("");
        Some((api_key, friendly_id))
    }
}

/// Response of `GET /api/display`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct DisplayResponse {
    #[serde(default, deserialize_with = "number_or_text")]
    pub status: Option<u64>,
    pub image_url: Option<String>,
    pub filename: Option<String>,
    #[serde(default, deserialize_with = "number_or_text")]
    pub refresh_rate: Option<u64>,
    #[serde(default)]
    pub reset_firmware: bool,
    #[serde(default)]
    pub update_firmware: bool,
    pub firmware_url: Option<String>,
    pub special_function: Option<String>,
    #[serde(default, deserialize_with = "number_or_text")]
    pub image_url_timeout: Option<u64>,
    /// Extension of marbre: the content type of the image.
    #[serde(default, deserialize_with = "text_or_none")]
    pub image_type: Option<String>,
    /// Extension of marbre: the size of the image in bytes.
    #[serde(default, deserialize_with = "number_or_text")]
    pub image_size: Option<u64>,
    /// Extension of marbre: the SHA-256 of the image, in hexadecimal.
    #[serde(default, deserialize_with = "text_or_none")]
    pub image_sha256: Option<String>,
    /// Extension of marbre: the version of the firmware update.
    #[serde(default, deserialize_with = "text_or_none")]
    pub firmware_version: Option<String>,
    /// Extension of marbre: the size of the firmware image in bytes.
    #[serde(default, deserialize_with = "number_or_text")]
    pub firmware_size: Option<u64>,
    /// Extension of marbre: the SHA-256 of the firmware image, in
    /// hexadecimal.
    #[serde(default, deserialize_with = "text_or_none")]
    pub firmware_sha256: Option<String>,
}

/// Largest version text: `esp_app_desc_t` has 32 bytes with the NUL
/// character.
pub const MAX_VERSION_BYTES: usize = 31;

/// A firmware update of the server (extension `ota` of marbre).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirmwareUpdate {
    pub url: String,
    pub version: String,
    pub size: Option<u64>,
    pub sha256: [u8; SHA256_BYTES],
}

/// Format of the image of a response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKind {
    /// A PNG file, decoded during the download.
    Png,
    /// A GIF file, kept in the cache. The SHA-256 is the key of the
    /// cache and the check of the download.
    Gif { sha256: [u8; SHA256_BYTES] },
}

impl DisplayResponse {
    /// Format of the image. A GIF file needs a correct `image_sha256`.
    /// Another `image_type`, or no `image_type`, gives a PNG file.
    pub fn image_kind(&self) -> Result<ImageKind, String> {
        let is_gif = self
            .image_type
            .as_deref()
            .is_some_and(|image_type| image_type.trim().eq_ignore_ascii_case(GIF_TYPE));
        if !is_gif {
            return Ok(ImageKind::Png);
        }
        self.image_sha256
            .as_deref()
            .and_then(parse_sha256)
            .map(|sha256| ImageKind::Gif { sha256 })
            .ok_or_else(|| "the GIF file has no correct image_sha256".to_owned())
    }

    /// Time to the next request, in seconds, in the limits.
    pub fn refresh_seconds(&self) -> u64 {
        self.refresh_rate
            .unwrap_or(DEFAULT_REFRESH_SECONDS)
            .clamp(MIN_REFRESH_SECONDS, MAX_REFRESH_SECONDS)
    }

    /// Time limit of the image download, in seconds.
    pub fn image_timeout_seconds(&self) -> u64 {
        self.image_url_timeout
            .filter(|&seconds| seconds > 0)
            .unwrap_or(DEFAULT_IMAGE_TIMEOUT_SECONDS)
            .min(MAX_IMAGE_TIMEOUT_SECONDS)
    }

    /// The image of the response: its URL and its name. `None` if the
    /// response has no image.
    pub fn image(&self) -> Option<(&str, &str)> {
        let url = self.image_url.as_deref().filter(|url| !url.is_empty())?;
        let name = self.filename.as_deref().filter(|name| !name.is_empty())?;
        Some((url, name))
    }

    /// The firmware update of the response. `Ok(None)` without
    /// `update_firmware`. An error if `update_firmware` is true but the
    /// URL, the version or the SHA-256 is missing or not correct.
    pub fn firmware_update(&self) -> Result<Option<FirmwareUpdate>, String> {
        if !self.update_firmware {
            return Ok(None);
        }
        let url = self
            .firmware_url
            .as_deref()
            .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
            .ok_or("update_firmware without a correct firmware_url")?;
        let version = self
            .firmware_version
            .as_deref()
            .map(str::trim)
            .filter(|version| (1..=MAX_VERSION_BYTES).contains(&version.len()))
            .ok_or("update_firmware without a correct firmware_version")?;
        let sha256 = self
            .firmware_sha256
            .as_deref()
            .and_then(parse_sha256)
            .ok_or("update_firmware without a correct firmware_sha256")?;
        Ok(Some(FirmwareUpdate {
            url: url.to_owned(),
            version: version.to_owned(),
            size: self.firmware_size,
            sha256,
        }))
    }

    /// The TRMNL firmware knows the status 202 (the device is not
    /// registered) and 500 (the device deletes its credentials).
    /// larapaper sends only 0.
    pub fn is_correct(&self) -> bool {
        self.status.unwrap_or(0) == 0
    }
}

pub fn parse_setup(body: &[u8]) -> Result<SetupResponse, String> {
    serde_json::from_slice(body).map_err(|error| format!("setup response: {error}"))
}

pub fn parse_display(body: &[u8]) -> Result<DisplayResponse, String> {
    serde_json::from_slice(body).map_err(|error| format!("display response: {error}"))
}

/// True if a body is a JSON object with a field `message`: the error
/// response of larapaper. A proxy in front of a stopped larapaper can
/// also answer 404, with another body: this is a server error, not an
/// unknown device.
pub fn is_server_message(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .as_object()
                .map(|object| object.contains_key("message"))
        })
        .unwrap_or(false)
}

/// A number, or a text that contains a number. Another value gives
/// `None`: the device then uses its default.
fn number_or_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    })
}

/// A text. Another value gives `None`: a bad value of an extension
/// field does not refuse the full response.
fn text_or_none<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::String(text) => Some(text),
        _ => None,
    })
}

/// A SHA-256 from 64 hexadecimal characters, in lowercase or in
/// uppercase.
pub fn parse_sha256(text: &str) -> Option<[u8; SHA256_BYTES]> {
    let text = text.trim().as_bytes();
    if text.len() != SHA256_BYTES * 2 {
        return None;
    }
    let mut bytes = [0u8; SHA256_BYTES];
    for (byte, [high, low]) in bytes.iter_mut().zip(text.as_chunks::<2>().0) {
        let high = char::from(*high).to_digit(16)?;
        let low = char::from(*low).to_digit(16)?;
        *byte = u8::try_from(high * 16 + low).ok()?;
    }
    Some(bytes)
}

/// Bytes in lowercase hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Text of the MAC address for the header `ID`: 6 bytes in uppercase
/// hexadecimal, separated by `:`.
pub fn mac_text(mac: [u8; 6]) -> String {
    mac.map(|byte| format!("{byte:02X}")).join(":")
}

/// One entry of `POST /api/log`.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct LogEntry {
    /// Unix time, or 0 if the device has no time.
    pub created_at: u64,
    pub id: u32,
    pub message: String,
    pub level: &'static str,
    pub source_path: &'static str,
    pub source_line: u32,
    pub wifi_signal: i32,
    pub wifi_status: &'static str,
    pub refresh_rate: u64,
    pub firmware_version: &'static str,
    pub wake_reason: &'static str,
    pub free_heap_size: u32,
    pub max_alloc_size: u32,
}

#[derive(Serialize)]
struct LogBody<'a> {
    logs: &'a [LogEntry],
}

/// Body of `POST /api/log`.
pub fn log_body(entries: &[LogEntry]) -> String {
    // The serialization of these types has no error case.
    serde_json::to_string(&LogBody { logs: entries }).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Response of larapaper 0.48.0 in the test of 2026-11-20, with
    /// another image name.
    const DISPLAY: &str = r#"{"status":0,
        "image_url":"https:\/\/larapaper.example\/storage\/images\/generated\/0f.png",
        "filename":"plugin-ca040f-1795170787","refresh_rate":60,
        "reset_firmware":false,"update_firmware":false,"firmware_url":null,
        "special_function":"sleep","maximum_compatibility":false,"image_url_timeout":30}"#;

    #[test]
    fn parses_a_display_response_of_larapaper() {
        let response = parse_display(DISPLAY.as_bytes()).unwrap();
        assert!(response.is_correct());
        assert_eq!(
            response.image(),
            Some((
                "https://larapaper.example/storage/images/generated/0f.png",
                "plugin-ca040f-1795170787"
            ))
        );
        assert_eq!(response.refresh_seconds(), 60);
        assert_eq!(response.image_timeout_seconds(), MAX_IMAGE_TIMEOUT_SECONDS);
        assert!(!response.update_firmware);
        assert_eq!(response.special_function.as_deref(), Some("sleep"));
    }

    #[test]
    fn a_response_without_image_has_no_image() {
        let response = parse_display(br#"{"status":0,"image_url":null,"filename":null}"#).unwrap();
        assert_eq!(response.image(), None);
        assert_eq!(response.refresh_seconds(), DEFAULT_REFRESH_SECONDS);
        assert_eq!(
            response.image_timeout_seconds(),
            DEFAULT_IMAGE_TIMEOUT_SECONDS
        );
    }

    #[test]
    fn limits_the_refresh_rate_and_accepts_text_numbers() {
        let response =
            parse_display(br#"{"status":"0","refresh_rate":"86400","image_url_timeout":0}"#)
                .unwrap();
        assert!(response.is_correct());
        assert_eq!(response.refresh_seconds(), MAX_REFRESH_SECONDS);
        assert_eq!(
            response.image_timeout_seconds(),
            DEFAULT_IMAGE_TIMEOUT_SECONDS
        );
        let response = parse_display(br#"{"status":202,"refresh_rate":1}"#).unwrap();
        assert!(!response.is_correct());
        assert_eq!(response.refresh_seconds(), MIN_REFRESH_SECONDS);
    }

    #[test]
    fn knows_the_404_body_of_larapaper() {
        assert!(is_server_message(
            br#"{"message":"MAC Address not registered (or not set), or invalid access token"}"#
        ));
        assert!(is_server_message(
            br#"{"status":404,"message":"MAC Address not registered"}"#
        ));
        assert!(!is_server_message(b"404 page not found"));
        assert!(!is_server_message(br#"["message"]"#));
    }

    /// Response of marbre for a GIF file (docs/protocol.md).
    const GIF_DISPLAY: &str = r#"{"status":0,"image_url":"https://marbre.example/media/t",
        "filename":"animation-3-0f1e2d3c4b5a","refresh_rate":300,
        "reset_firmware":false,"update_firmware":false,"firmware_url":null,
        "special_function":"none","image_url_timeout":20,"image_type":"image/gif",
        "image_size":524288,
        "image_sha256":"00FF0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e"}"#;

    #[test]
    fn parses_a_gif_response_of_marbre() {
        let response = parse_display(GIF_DISPLAY.as_bytes()).unwrap();
        let mut sha256 = [0u8; SHA256_BYTES];
        sha256[1] = 0xff;
        for (index, byte) in sha256.iter_mut().enumerate().skip(2) {
            *byte = (index - 1) as u8;
        }

        assert_eq!(response.image_kind(), Ok(ImageKind::Gif { sha256 }));
        assert_eq!(response.image_size, Some(524_288));
        assert_eq!(
            hex(&sha256),
            "00ff0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e"
        );
    }

    #[test]
    fn a_response_without_image_type_gives_a_png_file() {
        let response = parse_display(DISPLAY.as_bytes()).unwrap();

        assert_eq!(response.image_kind(), Ok(ImageKind::Png));
        assert_eq!(response.image_size, None);
    }

    #[test]
    fn a_bad_extension_field_does_not_refuse_the_response() {
        let response = parse_display(
            br#"{"status":0,"image_url":"https://a/b","filename":"f","image_type":7,
                "image_size":[1],"image_sha256":{"a":1}}"#,
        )
        .unwrap();

        assert_eq!(response.image_kind(), Ok(ImageKind::Png));
        assert_eq!(response.image_size, None);
        assert_eq!(response.image(), Some(("https://a/b", "f")));
    }

    #[test]
    fn a_gif_file_needs_a_correct_sha256() {
        let response =
            parse_display(br#"{"status":0,"image_type":"image/gif","image_sha256":"abc"}"#)
                .unwrap();

        assert!(response.image_kind().is_err());
        assert_eq!(parse_sha256(&"g".repeat(64)), None);
        assert_eq!(parse_sha256(&"a".repeat(63)), None);
    }

    #[test]
    fn parses_a_firmware_update_of_marbre() {
        let response = parse_display(
            br#"{"status":0,"update_firmware":true,
                "firmware_url":"https://marbre.example/firmware/t",
                "firmware_version":"0.4.1","firmware_size":1490032,
                "firmware_sha256":"00ff0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e"}"#,
        )
        .unwrap();

        let update = response.firmware_update().unwrap().unwrap();

        assert_eq!(update.url, "https://marbre.example/firmware/t");
        assert_eq!(update.version, "0.4.1");
        assert_eq!(update.size, Some(1_490_032));
        assert_eq!(update.sha256[1], 0xff);
    }

    #[test]
    fn a_firmware_update_needs_all_its_fields() {
        let without_update = parse_display(DISPLAY.as_bytes()).unwrap();
        let without_sha256 = parse_display(
            br#"{"update_firmware":true,"firmware_url":"https://a/f","firmware_version":"1"}"#,
        )
        .unwrap();
        let without_version = parse_display(
            br#"{"update_firmware":true,"firmware_url":"https://a/f","firmware_version":7,
                "firmware_sha256":"00ff0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e"}"#,
        )
        .unwrap();

        assert_eq!(without_update.firmware_update(), Ok(None));
        assert!(without_sha256.firmware_update().is_err());
        assert!(without_version.firmware_update().is_err());
    }

    #[test]
    fn the_capabilities_list_the_extensions() {
        assert_eq!(capabilities(true, true).as_deref(), Some("gif, ota"));
        assert_eq!(capabilities(true, false).as_deref(), Some("gif"));
        assert_eq!(capabilities(false, true).as_deref(), Some("ota"));
        assert_eq!(capabilities(false, false), None);
    }

    #[test]
    fn refuses_a_body_that_is_not_json() {
        assert!(parse_display(b"<html>").is_err());
        assert!(parse_setup(b"").is_err());
    }

    #[test]
    fn parses_a_setup_response() {
        let response = parse_setup(
            br#"{"status":200,"api_key":"k","friendly_id":"ABC123","image_url":null,
                "message":"Welcome to TRMNL BYOS"}"#,
        )
        .unwrap();
        assert_eq!(response.credentials(), Some(("k", "ABC123")));
        let response =
            parse_setup(br#"{"status":404,"message":"MAC Address not registered"}"#).unwrap();
        assert_eq!(response.credentials(), None);
    }

    #[test]
    fn formats_the_mac_address_and_the_log_body() {
        assert_eq!(
            mac_text([0x02, 0x4d, 0x43, 0, 0, 0x01]),
            "02:4D:43:00:00:01"
        );
        let entry = LogEntry {
            created_at: 1,
            id: 2,
            message: "boot".to_owned(),
            level: "info",
            source_path: "src/main.rs",
            source_line: 3,
            wifi_signal: -60,
            wifi_status: "connected",
            refresh_rate: 60,
            firmware_version: "0.2.0",
            wake_reason: "powercycle",
            free_heap_size: 100,
            max_alloc_size: 50,
        };
        let body = log_body(&[entry]);
        assert!(body.starts_with(r#"{"logs":[{"created_at":1,"id":2,"message":"boot""#));
    }
}
