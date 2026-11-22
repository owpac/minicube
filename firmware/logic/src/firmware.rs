//! Checks of a firmware image before the write to the flash.
//!
//! An ESP32 application image starts with the image header (24 bytes)
//! and the header of the first segment (8 bytes). The first segment
//! starts with `esp_app_desc_t`: a magic word, then the version at the
//! offset 48 of the file (32 bytes with the NUL character).

/// Bytes of the image that the checks read before the first write.
pub const HEADER_BYTES: usize = 80;
const IMAGE_MAGIC: u8 = 0xE9;
/// Chip identifier of the ESP32 in the image header.
const ESP32_CHIP_ID: u16 = 0;
const CHIP_ID_OFFSET: usize = 12;
const DESCRIPTION_MAGIC: u32 = 0xABCD_5432;
const DESCRIPTION_MAGIC_OFFSET: usize = 32;
const VERSION_OFFSET: usize = 48;
const VERSION_BYTES: usize = 32;

/// The version of the application description of an image, from its
/// first `HEADER_BYTES` bytes. Gives an error if the bytes are not the
/// start of an ESP32 application image.
pub fn image_version(header: &[u8]) -> Result<&str, String> {
    let header = header
        .get(..HEADER_BYTES)
        .ok_or_else(|| format!("the image has less than {HEADER_BYTES} bytes"))?;
    let chip_id = u16::from_le_bytes([header[CHIP_ID_OFFSET], header[CHIP_ID_OFFSET + 1]]);
    if header[0] != IMAGE_MAGIC || chip_id != ESP32_CHIP_ID {
        return Err("the image is not an ESP32 application image".to_owned());
    }
    let magic_bytes = &header[DESCRIPTION_MAGIC_OFFSET..DESCRIPTION_MAGIC_OFFSET + 4];
    let magic = u32::from_le_bytes([
        magic_bytes[0],
        magic_bytes[1],
        magic_bytes[2],
        magic_bytes[3],
    ]);
    if magic != DESCRIPTION_MAGIC {
        return Err("the image has no application description".to_owned());
    }
    let field = &header[VERSION_OFFSET..VERSION_OFFSET + VERSION_BYTES];
    let end = field
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(field.len());
    std::str::from_utf8(&field[..end])
        .map_err(|_| "the version of the image is not UTF-8 text".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(version: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; HEADER_BYTES];
        bytes[0] = IMAGE_MAGIC;
        bytes[DESCRIPTION_MAGIC_OFFSET..DESCRIPTION_MAGIC_OFFSET + 4]
            .copy_from_slice(&DESCRIPTION_MAGIC.to_le_bytes());
        bytes[VERSION_OFFSET..VERSION_OFFSET + version.len()].copy_from_slice(version);
        bytes
    }

    #[test]
    fn reads_the_version_of_an_image() {
        assert_eq!(image_version(&header(b"0.4.1")), Ok("0.4.1"));
    }

    #[test]
    fn refuses_a_file_that_is_not_an_esp32_image() {
        let mut other_chip = header(b"0.4.1");
        other_chip[CHIP_ID_OFFSET] = 9;
        let mut no_description = header(b"0.4.1");
        no_description[DESCRIPTION_MAGIC_OFFSET] = 0;

        assert!(image_version(b"GIF89a").is_err());
        assert!(image_version(&other_chip).is_err());
        assert!(image_version(&no_description).is_err());
        assert!(image_version(&header(&[0xff, 0xfe])).is_err());
    }
}
