//! Rules of the cache of the GIF files in LittleFS: names, size limit
//! and order of removal.

use crate::trmnl::{SHA256_BYTES, hex};

/// Free space that the cache keeps in LittleFS, in bytes. LittleFS
/// writes a new copy of the changed blocks before it frees the old
/// copy: a full file system cannot write.
pub const FREE_RESERVE_BYTES: u64 = 256 * 1024;
/// Space of LittleFS that is not file data: the superblock, the
/// metadata pairs of the folders, and the pointers of the file blocks
/// (approximately 8 bytes in each block of 4 KiB).
pub const METADATA_RESERVE_BYTES: u64 = 128 * 1024;
/// Bytes of the SHA-256 in the name of a file: 128 bits are sufficient
/// for a cache key, and the name stays short.
const KEY_BYTES: usize = SHA256_BYTES / 2;
/// Extension of the files of the cache.
pub const EXTENSION: &str = "gif";

/// Largest GIF file of the cache: half of the space without the 2
/// reserves. Thus the cache can keep the file on the display and a new
/// file at the same time.
pub fn max_animation_bytes(filesystem_bytes: u64) -> u64 {
    filesystem_bytes.saturating_sub(FREE_RESERVE_BYTES + METADATA_RESERVE_BYTES) / 2
}

/// Key of a file in the cache: the first 32 hexadecimal characters of
/// its SHA-256. The name of a file of the server changes only when its
/// content changes, thus the SHA-256 also identifies the name.
pub fn key(sha256: &[u8; SHA256_BYTES]) -> String {
    hex(&sha256[..KEY_BYTES])
}

/// The key of a file name of the cache, or `None` for another file.
pub fn key_of_file_name(name: &str) -> Option<&str> {
    let key = name.strip_suffix(EXTENSION)?.strip_suffix('.')?;
    let is_key = key.len() == KEY_BYTES * 2
        && key
            .chars()
            .all(|character| character.is_ascii_digit() || ('a'..='f').contains(&character));
    is_key.then_some(key)
}

/// Order of use of the files of the cache, the oldest first. The order
/// stays in RAM: after a start, the order of the directory listing is
/// the first order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UseOrder {
    keys: Vec<String>,
}

impl UseOrder {
    /// Marks a file as the most recently used file.
    pub fn touch(&mut self, key: &str) {
        self.remove(key);
        self.keys.push(key.to_owned());
    }

    pub fn remove(&mut self, key: &str) {
        self.keys.retain(|known| known != key);
    }

    pub fn contains(&self, key: &str) -> bool {
        self.keys.iter().any(|known| known == key)
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The least recently used file, other than `keep`.
    pub fn oldest_except(&self, keep: Option<&str>) -> Option<&str> {
        self.keys
            .iter()
            .map(String::as_str)
            .find(|key| Some(*key) != keep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_file_is_half_of_the_space_without_the_reserve() {
        assert_eq!(max_animation_bytes(3_866_624), 1_736_704);
        assert_eq!(max_animation_bytes(1000), 0);
    }

    #[test]
    fn the_key_is_the_start_of_the_sha256() {
        let mut sha256 = [0u8; SHA256_BYTES];
        sha256[0] = 0xab;
        sha256[15] = 0x01;
        sha256[16] = 0xff;

        let key = key(&sha256);

        assert_eq!(key, "ab000000000000000000000000000001");
        assert_eq!(key_of_file_name(&format!("{key}.gif")), Some(key.as_str()));
    }

    #[test]
    fn other_files_have_no_key() {
        assert_eq!(key_of_file_name("tmp.gif"), None);
        assert_eq!(key_of_file_name(".minicube"), None);
        assert_eq!(
            key_of_file_name("AB000000000000000000000000000001.gif"),
            None
        );
        assert_eq!(key_of_file_name("ab000000000000000000000000000001"), None);
    }

    #[test]
    fn the_oldest_file_goes_first_but_not_the_file_on_the_display() {
        let mut order = UseOrder::default();
        order.touch("a");
        order.touch("b");
        order.touch("c");
        order.touch("a");

        assert_eq!(order.oldest_except(None), Some("b"));
        assert_eq!(order.oldest_except(Some("b")), Some("c"));
        order.remove("b");
        order.remove("c");
        assert_eq!(order.oldest_except(Some("a")), None);
        assert_eq!(order.len(), 1);
        assert!(order.contains("a"));
    }
}
