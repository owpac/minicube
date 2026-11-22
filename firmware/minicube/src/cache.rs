//! Cache of the GIF files in LittleFS, on the partition `spiffs`.
//!
//! The official firmware kept its settings and its web pages in this
//! partition. The firmware formats the partition only when it is valid
//! (not "pending verify"), and only once: the marker file `/.minicube`
//! tells that the file system belongs to minicube.
//!
//! Each GIF file has the name `<key>.gif` in the folder `/gif`. The key
//! comes from the SHA-256 of the file (`minicube_logic::cache::key`).
//! A download writes a temporary file, checks the SHA-256, then renames
//! the file: a cut download leaves no wrong file in the cache.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use esp_idf_svc::fs::littlefs::Littlefs;
use esp_idf_svc::io::vfs::MountedLittlefs;
use log::{info, warn};
use minicube_device::memory::kib;
use minicube_logic::cache::{self, FREE_RESERVE_BYTES, UseOrder};
use minicube_logic::trmnl::SHA256_BYTES;
use sha2::{Digest, Sha256};

use crate::client;

/// Label of the LittleFS partition of the official firmware.
const PARTITION_LABEL: &str = "spiffs";
const MOUNT_PATH: &str = "/littlefs";
const MARKER_PATH: &str = "/littlefs/.minicube";
const MARKER_TEXT: &str = "minicube cache 1\n";
const FOLDER_PATH: &str = "/littlefs/gif";
const TEMPORARY_PATH: &str = "/littlefs/gif/download.tmp";

type Mounted = MountedLittlefs<Littlefs<()>>;

/// The mounted cache.
pub struct Cache {
    mounted: Mounted,
    order: UseOrder,
    total_bytes: u64,
    /// Used bytes after the last change. The report reads this value:
    /// `esp_littlefs_info` walks the file system.
    used_bytes: u64,
    /// Largest GIF file of the cache, in bytes.
    pub max_file_bytes: u64,
    /// Time of the format at the first start, for the report.
    format_time: Option<Duration>,
    /// Last error of LittleFS. After an error, the firmware does not
    /// announce the GIF files to the server any more.
    pub error: Option<String>,
}

fn file_path(key: &str) -> PathBuf {
    PathBuf::from(format!("{FOLDER_PATH}/{key}.{}", cache::EXTENSION))
}

fn new_littlefs() -> Result<Littlefs<()>> {
    // SAFETY: the label is the label of a data partition of the
    // partition table, and only this module uses the partition.
    Ok(unsafe { Littlefs::new_partition(PARTITION_LABEL) }?)
}

fn mount() -> Result<Mounted> {
    Ok(MountedLittlefs::mount(new_littlefs()?, MOUNT_PATH)?)
}

/// Formats the partition. The caller unmounts it first.
fn format() -> Result<Duration> {
    let start = Instant::now();
    // The format of 3.7 MB can take some seconds.
    client::feed_watchdog();
    new_littlefs()?
        .format()
        .context("the format of LittleFS does not complete")?;
    client::feed_watchdog();
    Ok(start.elapsed())
}

impl Cache {
    /// Mounts the cache. Formats the partition if it is not the file
    /// system of minicube. Call this function only when the application
    /// is valid.
    pub fn mount() -> Result<Self> {
        let mut format_time = None;
        let mounted = match mount() {
            Ok(mounted) if fs::metadata(MARKER_PATH).is_ok() => mounted,
            Ok(mounted) => {
                info!("Cache: the partition {PARTITION_LABEL} is not the cache, format");
                drop(mounted);
                format_time = Some(format()?);
                mount()?
            }
            Err(cause) => {
                warn!("Cache: the partition {PARTITION_LABEL} does not mount ({cause:#}), format");
                format_time = Some(format()?);
                mount()?
            }
        };
        if fs::metadata(MARKER_PATH).is_err() {
            fs::write(MARKER_PATH, MARKER_TEXT).context("the marker of the cache")?;
        }
        if fs::metadata(FOLDER_PATH).is_err() {
            fs::create_dir(FOLDER_PATH).context("the folder of the cache")?;
        }
        // A download that the device did not complete.
        let _ = fs::remove_file(TEMPORARY_PATH);
        let info = mounted.info()?;
        let total_bytes = info.total_bytes as u64;
        let mut cache = Self {
            mounted,
            order: UseOrder::default(),
            total_bytes,
            used_bytes: info.used_bytes as u64,
            max_file_bytes: cache::max_animation_bytes(total_bytes),
            format_time,
            error: None,
        };
        for entry in fs::read_dir(FOLDER_PATH)?.flatten() {
            let name = entry.file_name();
            if let Some(key) = name.to_str().and_then(cache::key_of_file_name) {
                cache.order.touch(key);
            }
        }
        info!(
            "Cache: {} files, {} KiB used of {} KiB",
            cache.order.len(),
            kib(info.used_bytes),
            kib(info.total_bytes)
        );
        Ok(cache)
    }

    pub fn is_usable(&self) -> bool {
        self.error.is_none()
    }

    fn record<T>(&mut self, result: Result<T>) -> Result<T> {
        if let Err(cause) = &result {
            self.error = Some(format!("{cause:#}"));
        }
        result
    }

    /// Free bytes of LittleFS. Also updates the used bytes of the
    /// report.
    fn free_bytes(&mut self) -> Result<u64> {
        let info = self.mounted.info()?;
        self.used_bytes = info.used_bytes as u64;
        Ok((info.total_bytes as u64).saturating_sub(info.used_bytes as u64))
    }

    pub fn contains(&self, key: &str) -> bool {
        fs::metadata(file_path(key)).is_ok()
    }

    /// Opens a file of the cache, and marks it as the most recently
    /// used file.
    pub fn open(&mut self, key: &str) -> io::Result<File> {
        let file = File::open(file_path(key))?;
        self.order.touch(key);
        Ok(file)
    }

    pub fn remove(&mut self, key: &str) {
        if let Err(cause) = fs::remove_file(file_path(key)) {
            warn!("Cache: remove {key}: {cause}");
        }
        self.order.remove(key);
        let _ = self.free_bytes();
    }

    /// Removes all the GIF files. Gives the number of files.
    pub fn clear(&mut self) -> usize {
        let mut count = 0;
        while let Some(key) = self.order.oldest_except(None).map(str::to_owned) {
            self.remove(&key);
            count += 1;
        }
        // The user can try the cache again after an error.
        self.error = None;
        count
    }

    /// Starts the write of a file of `size` bytes. Removes the least
    /// recently used files, but not `keep`, until the space is
    /// sufficient.
    pub fn writer(&mut self, size: u64, keep: Option<&str>) -> Result<Writer> {
        // Not sufficient space is not an error of LittleFS: the cache
        // stays usable for a smaller file.
        self.make_space(size, keep)?;
        let result = File::create(TEMPORARY_PATH).context("the temporary file of the cache");
        let file = self.record(result)?;
        Ok(Writer {
            file,
            hasher: Sha256::new(),
            bytes: 0,
        })
    }

    fn make_space(&mut self, size: u64, keep: Option<&str>) -> Result<()> {
        let _ = fs::remove_file(TEMPORARY_PATH);
        loop {
            let free = self.free_bytes()?;
            if free >= size + FREE_RESERVE_BYTES {
                return Ok(());
            }
            let Some(oldest) = self.order.oldest_except(keep).map(str::to_owned) else {
                bail!(
                    "the cache has {free} bytes free, the file needs {size} bytes and the \
                     reserve {FREE_RESERVE_BYTES} bytes"
                );
            };
            info!("Cache: remove {oldest} for a new file");
            self.remove(&oldest);
        }
    }

    /// Completes a write. If the SHA-256 is correct, the file becomes
    /// the file of `key`. Gives `false` if the SHA-256 is not correct:
    /// then the temporary file goes away.
    pub fn finish(
        &mut self,
        writer: Writer,
        key: &str,
        expected: &[u8; SHA256_BYTES],
    ) -> Result<bool> {
        let Writer {
            mut file, hasher, ..
        } = writer;
        let result = file
            .flush()
            .and_then(|()| file.sync_all())
            .context("the write of the cache file");
        drop(file);
        self.record(result)?;
        if hasher.finalize().as_slice() != expected.as_slice() {
            let _ = fs::remove_file(TEMPORARY_PATH);
            return Ok(false);
        }
        let result =
            fs::rename(TEMPORARY_PATH, file_path(key)).context("the rename of the cache file");
        self.record(result)?;
        self.order.touch(key);
        let _ = self.free_bytes();
        Ok(true)
    }

    /// Text for the report of `GET /`.
    pub fn report(&self) -> String {
        let mut text = String::new();
        let _ = write!(
            text,
            "{} GIF files, {} KiB used of {} KiB, largest file {} KiB",
            self.order.len(),
            kib(usize::try_from(self.used_bytes).unwrap_or(0)),
            kib(usize::try_from(self.total_bytes).unwrap_or(0)),
            kib(usize::try_from(self.max_file_bytes).unwrap_or(0))
        );
        if let Some(time) = self.format_time {
            let _ = write!(text, ", format at this start: {} ms", time.as_millis());
        }
        if let Some(error) = &self.error {
            let _ = write!(text, ", error: {error}");
        }
        text
    }
}

/// A file that the cache writes.
pub struct Writer {
    file: File,
    hasher: Sha256,
    bytes: u64,
}

impl Writer {
    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.file.write_all(data)?;
        self.hasher.update(data);
        self.bytes += data.len() as u64;
        Ok(())
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}
