//! TRMNL client for marbre (or larapaper): `/api/setup`,
//! `/api/display`, the image and `/api/log`.
//!
//! The client uses one TLS connection at a time. The image has the same
//! host as the API, thus the client tries to use the connection of
//! `/api/display` again for the image. The PNG decoder reads a PNG
//! image during the download, and sends strips of 16 rows to the
//! display: the file never stays in RAM. A GIF file goes to the cache
//! in LittleFS (`cache.rs`), and the player shows it from the flash
//! (`animation.rs`).

use std::collections::VecDeque;
use std::ffi::CStr;
use std::io::{self, Cursor, Read};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use embedded_graphics::pixelcolor::{Rgb565, RgbColor};
use esp_idf_svc::handle::RawHandle;
use esp_idf_svc::http::Method;
use esp_idf_svc::http::client::{Configuration, EspHttpConnection};
use esp_idf_svc::sys;
use log::{info, warn};
use minicube_device::memory::{self, Heap};
use minicube_device::ota::{self, Checks};
use minicube_device::png::{self, Decoder};
use minicube_logic::cache as cache_rules;
use minicube_logic::cycle::{Health, needs_download};
use minicube_logic::night::Schedule;
use minicube_logic::transport::{self, TransportError};
use minicube_logic::trmnl::{self, DisplayResponse, FirmwareUpdate, ImageKind, LogEntry};

use crate::cache::Cache;
use crate::screen::{HEIGHT, STRIP_PIXELS, STRIP_ROWS, Screen, WIDTH};
use crate::state::HeapMinimum;

/// Time limit of each network operation of the API requests.
const API_TIMEOUT: Duration = Duration::from_secs(15);
/// Buffers of esp_http_client for the response headers and the
/// request.
const RECEIVE_BUFFER_SIZE: usize = 2048;
const SEND_BUFFER_SIZE: usize = 1024;
/// Largest JSON response of the API.
const MAX_JSON_BYTES: usize = 4096;
/// Largest PNG file. A photo of 240 x 240 pixels in PNG has
/// approximately 90 KB. The header `Max-Image-Bytes` gives this value
/// to the server.
pub const MAX_IMAGE_BYTES: usize = 256 * 1024;
/// Size of each read of a GIF file during the download.
const DOWNLOAD_CHUNK_BYTES: usize = 4096;
/// RAM that a TLS connection needs: mbedTLS has an input buffer of
/// 16 KiB, and the handshake needs more. The client checks this RAM
/// before each connection, because a failed allocation can stop the
/// firmware. The installation 1 measures the real values.
const TLS_MEMORY: usize = 40 * 1024;
const TLS_LARGEST_BLOCK: usize = 18 * 1024;
/// Internal RAM that the client keeps free for Wi-Fi and lwIP.
const RESERVE: usize = 16 * 1024;
/// Largest number of log entries that wait for `/api/log`.
const MAX_LOGS: usize = 8;

/// An image of the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageRef {
    pub url: String,
    pub name: String,
    pub kind: ImageKind,
    /// `image_size` of the response.
    pub size: Option<u64>,
}

impl ImageRef {
    /// The key of a GIF file in the cache.
    pub fn cache_key(&self) -> Option<String> {
        match &self.kind {
            ImageKind::Gif { sha256 } => Some(cache_rules::key(sha256)),
            ImageKind::Png => None,
        }
    }
}

/// Result of a `/api/display` request.
#[derive(Debug)]
pub enum DisplayOutcome {
    /// The response gives an image that the screen does not show.
    NewImage(ImageRef),
    SameImage,
    /// The response has no image, or an image that the client refused
    /// before.
    NoImage,
    /// The server does not know the device: it needs a pairing.
    NotRegistered,
    /// The response gives an image that the device cannot show. The
    /// client does not download this name again.
    RefusedImage(String),
}

/// An error of the image: network, or format. The client does not
/// download an image with a format error again.
#[derive(Debug)]
pub enum ImageError {
    Network(anyhow::Error),
    Format(anyhow::Error),
}

impl std::fmt::Display for ImageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Network(error) => write!(formatter, "image download: {error:#}"),
            Self::Format(error) => write!(formatter, "image format: {error:#}"),
        }
    }
}

/// Values for the headers of the requests.
pub struct Context<'a> {
    pub server_url: &'a str,
    pub rssi: Option<i32>,
    pub refresh_seconds: u64,
    /// `powercycle`, `timer` or `button`.
    pub update_source: &'static str,
    pub reset_reason: &'static str,
    pub version: &'static str,
    /// Headers of the extensions of marbre for `/api/setup` and
    /// `/api/display`: capabilities, model, limits and speed of the GIF
    /// files.
    pub extensions: &'a [(&'static str, String)],
    /// Value of the header `Device-Status`. Only `/api/display` sends
    /// it.
    pub device_status: Option<&'a str>,
    /// Value of the header `Backlight`. Only `/api/display` sends it.
    pub backlight: Option<&'a str>,
}

/// Heap minimums of the last steps, for the report.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeapReport {
    pub request: Option<HeapMinimum>,
    pub image: Option<HeapMinimum>,
    pub all: Option<HeapMinimum>,
}

pub struct Client {
    mac: String,
    pub api_key: Option<String>,
    pub friendly_id: Option<String>,
    pub registered: Option<bool>,
    /// True after a 404 of `/api/display`: the next cycle sends
    /// `/api/setup` first. While Auto-Join is open, larapaper gives a
    /// key again for a known device.
    needs_setup: bool,
    pub health: Health,
    /// Image on the display.
    pub current: Option<ImageRef>,
    /// Image of the last response that the display does not show.
    pub pending: Option<ImageRef>,
    /// Name of the last image with a format error.
    refused: Option<String>,
    pub ignored: Vec<String>,
    /// Firmware update of the last response (extension `ota`).
    pub update: Option<FirmwareUpdate>,
    /// Backlight setting of the last response (extension `backlight`).
    pub backlight: Option<Schedule>,
    /// Size and time of the last GIF download, for the report.
    pub last_download: Option<String>,
    image_timeout: Duration,
    pub refresh_seconds: u64,
    keep_decoder: bool,
    decoder: Option<Decoder>,
    /// Pixels of one strip of the display. The GIF player also uses it.
    pub strip: Vec<Rgb565>,
    connection: Option<EspHttpConnection>,
    logs: VecDeque<LogEntry>,
    next_log_id: u32,
    pub cycles: u32,
    /// Number of correct `/api/display` responses.
    pub successes: u32,
    /// Number of images that the display showed completely.
    pub shown_images: u32,
    /// Server of the last request. The client uses the connection again
    /// only for an image on this server: the connection keeps the
    /// headers of the API (the API key).
    server_url: String,
    pub heap: HeapReport,
}

impl Client {
    pub fn new(
        mac: String,
        api_key: Option<String>,
        friendly_id: Option<String>,
        keep_decoder: bool,
    ) -> Result<Self> {
        let mut client = Self {
            mac,
            api_key,
            friendly_id,
            registered: None,
            needs_setup: false,
            health: Health::default(),
            current: None,
            pending: None,
            refused: None,
            ignored: Vec::new(),
            update: None,
            backlight: None,
            last_download: None,
            image_timeout: Duration::from_secs(trmnl::DEFAULT_IMAGE_TIMEOUT_SECONDS),
            refresh_seconds: trmnl::DEFAULT_REFRESH_SECONDS,
            keep_decoder: false,
            decoder: None,
            strip: memory::buffer(STRIP_PIXELS, Rgb565::BLACK)?,
            connection: None,
            logs: VecDeque::new(),
            next_log_id: 1,
            cycles: 0,
            successes: 0,
            shown_images: 0,
            server_url: String::new(),
            heap: HeapReport::default(),
        };
        client.set_keep_decoder(keep_decoder)?;
        Ok(client)
    }

    pub fn keep_decoder(&self) -> bool {
        self.keep_decoder
    }

    /// Keeps the buffers of the PNG decoder between 2 images, or
    /// allocates them for each image, after the TLS handshake.
    pub fn set_keep_decoder(&mut self, keep: bool) -> Result<()> {
        self.keep_decoder = keep;
        if !keep {
            self.decoder = None;
        } else if self.decoder.is_none() {
            memory::ensure_free_with(png::memory(WIDTH), png::LARGEST_BLOCK, RESERVE)?;
            self.decoder = Some(Decoder::new(WIDTH)?);
        }
        Ok(())
    }

    /// Forgets the API key: the next request is `/api/setup`. For a new
    /// server.
    pub fn forget_credentials(&mut self) {
        self.api_key = None;
        self.friendly_id = None;
        self.registered = None;
        self.needs_setup = false;
        self.current = None;
        self.pending = None;
    }

    /// Closes the TLS connection. Its memory becomes free.
    pub fn close(&mut self) {
        self.connection = None;
    }

    /// Adds an entry for `/api/log`.
    pub fn log(&mut self, level: &'static str, message: String, context: &Context, time: u64) {
        let heap = Heap::internal();
        if self.logs.len() >= MAX_LOGS {
            self.logs.pop_front();
        }
        self.logs.push_back(LogEntry {
            created_at: time,
            id: self.next_log_id,
            message,
            level,
            source_path: "minicube/src/client.rs",
            source_line: 0,
            wifi_signal: context.rssi.unwrap_or(0),
            wifi_status: if context.rssi.is_some() {
                "connected"
            } else {
                "disconnected"
            },
            refresh_rate: context.refresh_seconds,
            firmware_version: context.version,
            wake_reason: context.reset_reason,
            free_heap_size: u32::try_from(heap.free).unwrap_or(u32::MAX),
            max_alloc_size: u32::try_from(heap.largest_block).unwrap_or(u32::MAX),
        });
        self.next_log_id = self.next_log_id.wrapping_add(1);
    }

    /// Sends `/api/setup` if the client has no API key, then
    /// `/api/display`.
    ///
    /// Returns the API key and the friendly ID if `/api/setup` gave new
    /// values: the caller keeps them in the NVS.
    pub fn display(
        &mut self,
        context: &Context,
    ) -> Result<(DisplayOutcome, Option<(String, String)>)> {
        self.cycles = self.cycles.wrapping_add(1);
        self.server_url = context.server_url.to_owned();
        let monitor = HeapMonitor::start();
        let result = self.display_steps(context);
        let minimum = monitor.stop();
        self.heap.request = Some(minimum);
        self.record_all(minimum);
        if result.is_err() {
            self.close();
        }
        result
    }

    fn display_steps(
        &mut self,
        context: &Context,
    ) -> Result<(DisplayOutcome, Option<(String, String)>)> {
        let mut new_credentials = None;
        if self.api_key.is_none() || self.needs_setup {
            match self.setup(context)? {
                Some(credentials) => {
                    new_credentials = Some(credentials);
                    self.needs_setup = false;
                }
                None if self.api_key.is_none() => {
                    self.registered = Some(false);
                    return Ok((DisplayOutcome::NotRegistered, None));
                }
                // The old key stays: /api/display tells if it is correct.
                None => {}
            }
        }
        let api_key = self.api_key.clone().unwrap_or_default();
        let mac = self.mac.clone();
        let url = format!("{}/api/display", context.server_url);
        let rssi = context.rssi.unwrap_or(0).to_string();
        let refresh = context.refresh_seconds.to_string();
        let width = trmnl::WIDTH.to_string();
        let height = trmnl::HEIGHT.to_string();
        let mut headers = vec![
            ("ID", mac.as_str()),
            ("Access-Token", api_key.as_str()),
            ("Content-Type", "application/json"),
            ("FW-Version", context.version),
            ("Model", trmnl::MODEL),
            ("Width", width.as_str()),
            ("Height", height.as_str()),
            ("RSSI", rssi.as_str()),
            ("Refresh-Rate", refresh.as_str()),
            ("Update-Source", context.update_source),
            ("Reset-Reason", context.reset_reason),
        ];
        headers.extend(
            context
                .extensions
                .iter()
                .map(|(name, value)| (*name, value.as_str())),
        );
        if let Some(status) = context.device_status {
            headers.push((trmnl::header::DEVICE_STATUS, status));
        }
        if let Some(backlight) = context.backlight {
            headers.push((trmnl::header::BACKLIGHT, backlight));
        }
        let connection = self.connect()?;
        let (status, body) = request(connection, Method::Get, &url, &headers, None)?;
        if status == 404 && trmnl::is_server_message(&body) {
            // The server does not know the API key. The key stays, and
            // the next cycle sends /api/setup first.
            self.registered = Some(false);
            self.needs_setup = true;
            return Ok((DisplayOutcome::NotRegistered, new_credentials));
        }
        ensure!(status == 200, "GET /api/display: status {status}");
        let response = trmnl::parse_display(&body).map_err(|error| anyhow!(error))?;
        ensure!(
            response.is_correct(),
            "GET /api/display: response status {:?}",
            response.status
        );
        self.registered = Some(true);
        self.needs_setup = false;
        self.successes = self.successes.wrapping_add(1);
        self.note_ignored(&response);
        self.refresh_seconds = response.refresh_seconds();
        self.image_timeout = Duration::from_secs(response.image_timeout_seconds());
        self.send_logs(context);
        let outcome = match response.image() {
            None => DisplayOutcome::NoImage,
            Some((_, name)) if self.refused.as_deref() == Some(name) => DisplayOutcome::NoImage,
            Some((url, name)) => match response.image_kind() {
                Err(text) => {
                    self.refused = Some(name.to_owned());
                    self.pending = None;
                    DisplayOutcome::RefusedImage(text)
                }
                Ok(kind) => {
                    let shown = self.current.as_ref().map(|image| image.name.as_str());
                    let image = ImageRef {
                        url: url.to_owned(),
                        name: name.to_owned(),
                        kind,
                        size: response.image_size,
                    };
                    if needs_download(shown, name) {
                        self.pending = Some(image.clone());
                        DisplayOutcome::NewImage(image)
                    } else {
                        // Keep the new URL: the old token can expire.
                        if let Some(current) = self.current.as_mut() {
                            current.url = image.url;
                        }
                        self.pending = None;
                        DisplayOutcome::SameImage
                    }
                }
            },
        };
        Ok((outcome, new_credentials))
    }

    /// `GET /api/setup`. Returns `None` if the server does not know the
    /// device (HTTP 404).
    fn setup(&mut self, context: &Context) -> Result<Option<(String, String)>> {
        let url = format!("{}/api/setup", context.server_url);
        let mac = self.mac.clone();
        let rssi = context.rssi.unwrap_or(0).to_string();
        let width = trmnl::WIDTH.to_string();
        let height = trmnl::HEIGHT.to_string();
        let mut headers = vec![
            ("ID", mac.as_str()),
            ("model-id", trmnl::MODEL),
            ("Content-Type", "application/json"),
            ("FW-Version", context.version),
            ("Model", trmnl::MODEL),
            ("Width", width.as_str()),
            ("Height", height.as_str()),
            ("RSSI", rssi.as_str()),
        ];
        headers.extend(
            context
                .extensions
                .iter()
                .map(|(name, value)| (*name, value.as_str())),
        );
        let connection = self.connect()?;
        let (status, body) = request(connection, Method::Get, &url, &headers, None)?;
        if status == 404 && trmnl::is_server_message(&body) {
            return Ok(None);
        }
        ensure!(status == 200, "GET /api/setup: status {status}");
        let response = trmnl::parse_setup(&body).map_err(|error| anyhow!(error))?;
        let (api_key, friendly_id) = response
            .credentials()
            .context("GET /api/setup: the response has no API key")?;
        info!("Setup: friendly ID {friendly_id}");
        self.api_key = Some(api_key.to_owned());
        self.friendly_id = Some(friendly_id.to_owned());
        Ok(Some((api_key.to_owned(), friendly_id.to_owned())))
    }

    /// Downloads an image and sends it to the display. On success, the
    /// image becomes the current image.
    pub fn show_image(&mut self, screen: &mut Screen, image: &ImageRef) -> Result<(), ImageError> {
        let monitor = HeapMonitor::start();
        let mut largest_block = Heap::internal().largest_block;
        let result = self.show_image_steps(screen, image, &mut largest_block);
        let mut minimum = monitor.stop();
        minimum.largest_block = minimum.largest_block.min(largest_block);
        self.heap.image = Some(minimum);
        self.record_all(minimum);
        self.close();
        if !self.keep_decoder {
            self.decoder = None;
        }
        match &result {
            Ok(()) => self.mark_shown(image),
            Err(ImageError::Format(_)) => self.mark_refused(image),
            // The display can show a part of the image.
            Err(ImageError::Network(_)) => self.mark_pending(image),
        }
        result
    }

    fn show_image_steps(
        &mut self,
        screen: &mut Screen,
        image: &ImageRef,
        largest_block: &mut usize,
    ) -> Result<(), ImageError> {
        let length = self.open_with_retry(&image.url)?;
        if let Some(length) = length
            && length > MAX_IMAGE_BYTES
        {
            return Err(ImageError::Format(anyhow!(
                "the image has {length} bytes, the limit is {MAX_IMAGE_BYTES}"
            )));
        }
        *largest_block = (*largest_block).min(Heap::internal().largest_block);
        if self.decoder.is_none() {
            memory::ensure_free_with(png::memory(WIDTH), png::LARGEST_BLOCK, RESERVE)
                .map_err(ImageError::Network)?;
            self.decoder = Some(Decoder::new(WIDTH).map_err(ImageError::Network)?);
        }
        let (Some(connection), Some(decoder)) = (self.connection.as_mut(), self.decoder.as_mut())
        else {
            return Err(ImageError::Network(anyhow!("no connection")));
        };
        let mut stream = Stream {
            connection,
            bytes: 0,
            is_cut: false,
        };
        let mut signature = [0u8; 8];
        stream
            .read_exact(&mut signature)
            .map_err(|error| ImageError::Network(error.into()))?;
        if signature != png::SIGNATURE {
            return Err(ImageError::Format(anyhow!("the file is not a PNG file")));
        }
        let mut size_error = None;
        let mut draw_error = None;
        let mut has_drawn = false;
        let strip = &mut self.strip;
        let mut strip_rows: u16 = 0;
        let result = decoder.decode(
            Cursor::new(signature).chain(&mut stream),
            |header| {
                if header.width != WIDTH || header.height != HEIGHT {
                    let error = format!(
                        "the image has {} x {} pixels, the display has {WIDTH} x {HEIGHT}",
                        header.width, header.height
                    );
                    size_error = Some(error.clone());
                    bail!(error);
                }
                Ok(())
            },
            |png_image, row_index, row| {
                let stride = usize::from(WIDTH);
                let start = usize::from(strip_rows) * stride;
                png_image.to_rgb565(row, &mut strip[start..start + stride]);
                strip_rows += 1;
                if strip_rows == STRIP_ROWS || row_index + 1 == HEIGHT {
                    let top = row_index + 1 - strip_rows;
                    let pixels = &strip[..usize::from(strip_rows) * stride];
                    has_drawn = true;
                    if let Err(error) = screen.draw_rows(top, WIDTH, pixels) {
                        let text = format!("display: {error:#}");
                        draw_error = Some(text.clone());
                        bail!(text);
                    }
                    strip_rows = 0;
                    *largest_block = (*largest_block).min(Heap::internal().largest_block);
                }
                Ok(())
            },
        );
        // After an error, the display can show a part of the new image.
        if result.is_err() && has_drawn {
            self.current = None;
        }
        if let Some(error) = size_error {
            return Err(ImageError::Format(anyhow!(error)));
        }
        if let Some(error) = draw_error {
            return Err(ImageError::Network(anyhow!(error)));
        }
        // A body that stops before its Content-Length is a network error.
        // Another error of the decoder comes from the file: an interlaced
        // PNG, a bad filter, a bad zlib stream, a file without its end.
        let is_complete = length.is_some_and(|length| stream.bytes >= length);
        let header = result.map_err(|error| {
            if stream.is_cut && !is_complete {
                ImageError::Network(error)
            } else {
                ImageError::Format(error)
            }
        })?;
        if let Some(length) = length
            && stream.bytes != length
        {
            return Err(ImageError::Network(anyhow!(
                "the body stopped after {} bytes of {length}",
                stream.bytes
            )));
        }
        info!(
            "Image {}: {} bytes, {}",
            image.name,
            stream.bytes,
            header.text()
        );
        Ok(())
    }

    /// Downloads a firmware image and writes it to the other application
    /// partition, with the checks of `checks`. If the image is correct,
    /// it becomes the boot partition: the caller restarts the device.
    /// Gives the label of the partition and the origin of the size.
    pub fn install_firmware(
        &mut self,
        update: &FirmwareUpdate,
        checks: &Checks,
    ) -> Result<(String, String)> {
        let monitor = HeapMonitor::start();
        let result = self.install_steps(update, checks);
        let minimum = monitor.stop();
        self.record_all(minimum);
        self.close();
        result
    }

    fn install_steps(
        &mut self,
        update: &FirmwareUpdate,
        checks: &Checks,
    ) -> Result<(String, String)> {
        let content_length = self
            .open_with_retry(&update.url)
            .map_err(|error| anyhow!("{error}"))?;
        let connection = self.connection.as_mut().context("no connection")?;
        // A chunked response has no Content-Length (seen with marbre
        // behind Thruster): then the size comes from `firmware_size`.
        // The SHA-256 checks the full image in the 2 cases.
        let (length, origin) = match (content_length, update.size) {
            (Some(length), Some(size)) => {
                ensure!(
                    size == length as u64,
                    "the firmware has {length} bytes, the server gives {size} bytes"
                );
                (length, "Content-Length".to_owned())
            }
            (Some(length), None) => (length, "Content-Length".to_owned()),
            (None, Some(size)) => {
                let transfer = connection
                    .header("Transfer-Encoding")
                    .unwrap_or("-")
                    .to_owned();
                let length = usize::try_from(size)?;
                (
                    length,
                    format!("firmware_size, no Content-Length (Transfer-Encoding: {transfer})"),
                )
            }
            (None, None) => {
                bail!("the firmware response has no Content-Length and no firmware_size")
            }
        };
        let label = ota::install_checked(length, checks, |buffer| {
            feed_watchdog();
            with_details(connection, |connection| connection.read(buffer))
        })?;
        Ok((label, origin))
    }

    /// Records that the display shows `image` (the first frame of a
    /// GIF file).
    pub fn mark_shown(&mut self, image: &ImageRef) {
        self.current = Some(image.clone());
        self.shown_images = self.shown_images.wrapping_add(1);
        if self.pending.as_ref() == Some(image) {
            self.pending = None;
        }
    }

    /// Records that the device cannot show `image`: the client does
    /// not download this name again.
    pub fn mark_refused(&mut self, image: &ImageRef) {
        self.refused = Some(image.name.clone());
        if self.current.as_ref() == Some(image) {
            self.current = None;
        }
        if self.pending.as_ref() == Some(image) {
            self.pending = None;
        }
    }

    /// Forgets the image that the device refused: the next response can
    /// give it again. For example, the cache mounted after a GIF file
    /// that the device refused without a cache.
    pub fn clear_refused(&mut self) {
        self.refused = None;
    }

    /// Records that `image` must come again from the server or from the
    /// cache: the display does not show it.
    pub fn mark_pending(&mut self, image: &ImageRef) {
        self.current = None;
        self.pending = Some(image.clone());
    }

    /// Downloads a GIF file into the cache, if the cache does not have
    /// it. The cache keeps the file `keep` (the file on the display).
    pub fn fetch_animation(
        &mut self,
        cache: &mut Cache,
        image: &ImageRef,
        keep: Option<&str>,
    ) -> Result<(), ImageError> {
        let (ImageKind::Gif { sha256 }, Some(key)) = (&image.kind, image.cache_key()) else {
            return Err(ImageError::Format(anyhow!("the image is not a GIF file")));
        };
        if cache.contains(&key) {
            return Ok(());
        }
        let monitor = HeapMonitor::start();
        let start = Instant::now();
        let mut largest_block = Heap::internal().largest_block;
        let result = self.fetch_steps(cache, image, &key, sha256, keep, &mut largest_block);
        if let Ok((bytes, has_length)) = &result {
            self.last_download = Some(format!(
                "{}: {bytes} bytes in {} ms{}",
                image.name,
                start.elapsed().as_millis(),
                if *has_length {
                    ""
                } else {
                    ", no Content-Length"
                }
            ));
        }
        let result = result.map(|_| ());
        let mut minimum = monitor.stop();
        minimum.largest_block = minimum.largest_block.min(largest_block);
        self.heap.image = Some(minimum);
        self.record_all(minimum);
        self.close();
        match &result {
            Ok(()) => {}
            Err(ImageError::Format(_)) => self.mark_refused(image),
            // The display keeps the current image: the download does not
            // draw.
            Err(ImageError::Network(_)) => self.pending = Some(image.clone()),
        }
        result
    }

    fn fetch_steps(
        &mut self,
        cache: &mut Cache,
        image: &ImageRef,
        key: &str,
        sha256: &[u8; trmnl::SHA256_BYTES],
        keep: Option<&str>,
        largest_block: &mut usize,
    ) -> Result<(u64, bool), ImageError> {
        let limit = cache.max_file_bytes;
        if let Some(size) = image.size
            && size > limit
        {
            return Err(ImageError::Format(anyhow!(
                "the GIF file has {size} bytes, the limit is {limit}"
            )));
        }
        let length = self.open_with_retry(&image.url)?;
        if let Some(length) = length
            && length as u64 > limit
        {
            return Err(ImageError::Format(anyhow!(
                "the GIF file has {length} bytes, the limit is {limit}"
            )));
        }
        *largest_block = (*largest_block).min(Heap::internal().largest_block);
        let expected_size = length
            .map(|length| length as u64)
            .or(image.size)
            .unwrap_or(limit);
        let mut buffer = memory::buffer(DOWNLOAD_CHUNK_BYTES, 0u8).map_err(ImageError::Network)?;
        let mut writer = cache
            .writer(expected_size, keep)
            .map_err(ImageError::Network)?;
        let Some(connection) = self.connection.as_mut() else {
            return Err(ImageError::Network(anyhow!("no connection")));
        };
        loop {
            feed_watchdog();
            let count = with_details(connection, |connection| connection.read(&mut buffer))
                .map_err(|error| ImageError::Network(error.context("GIF download")))?;
            if count == 0 {
                break;
            }
            if writer.bytes() + count as u64 > limit {
                return Err(ImageError::Format(anyhow!(
                    "the GIF file has more than {limit} bytes"
                )));
            }
            if let Err(error) = writer.write(&buffer[..count]) {
                let text = format!("cache write: {error}");
                cache.error = Some(text.clone());
                return Err(ImageError::Network(anyhow!(text)));
            }
        }
        let bytes = writer.bytes();
        if let Some(length) = length
            && bytes != length as u64
        {
            return Err(ImageError::Network(anyhow!(
                "the body stopped after {bytes} bytes of {length}"
            )));
        }
        match cache.finish(writer, key, sha256) {
            Ok(true) => {
                info!("GIF {}: {bytes} bytes in the cache ({key})", image.name);
                Ok((bytes, length.is_some()))
            }
            Ok(false) => Err(ImageError::Network(anyhow!(
                "the SHA-256 of the GIF file is not the SHA-256 of the response"
            ))),
            Err(cause) => Err(ImageError::Network(cause)),
        }
    }

    /// Sends the image request, on the connection of the API if the
    /// image is on the same server. Gives the `Content-Length`.
    fn open_with_retry(&mut self, url: &str) -> Result<Option<usize>, ImageError> {
        // The connection keeps the headers of the API: only a file of
        // the same server can use it.
        let origin = format!("{}/", self.server_url);
        if !url.starts_with(&origin) {
            self.close();
        }
        // The server can close the connection of /api/display: then one
        // more attempt with a new connection.
        let is_reused = self.connection.is_some();
        match self.open_url(url) {
            Ok(length) => Ok(length),
            Err(OpenError::Transport(error)) if is_reused => {
                warn!("Download: {error:#}, new connection");
                self.close();
                self.open_url(url).map_err(OpenError::into_image_error)
            }
            Err(error) => Err(error.into_image_error()),
        }
    }

    /// Sends the request of a file. Gives the `Content-Length`.
    fn open_url(&mut self, url: &str) -> Result<Option<usize>, OpenError> {
        let timeout = self.image_timeout;
        let connection = match self.connection.as_mut() {
            Some(connection) => {
                // The connection of the API has the time limit of the API.
                let milliseconds = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
                // SAFETY: the handle comes from the open connection.
                unsafe { sys::esp_http_client_set_timeout_ms(connection.handle(), milliseconds) };
                connection
            }
            None => {
                ensure_tls_memory().map_err(OpenError::Memory)?;
                let connection = new_connection(timeout).map_err(OpenError::Transport)?;
                self.connection.insert(connection)
            }
        };
        feed_watchdog();
        with_details(connection, |connection| {
            connection.initiate_request(Method::Get, url, &[])
        })
        .with_context(|| format!("GET {}", url))
        .map_err(OpenError::Transport)?;
        feed_watchdog();
        with_details(connection, EspHttpConnection::initiate_response)
            .with_context(|| format!("GET {}: no response", url))
            .map_err(OpenError::Transport)?;
        let status = connection.status();
        if status != 200 {
            return Err(OpenError::Status(format!("GET {}: status {status}", url)));
        }
        Ok(connection
            .header("Content-Length")
            .and_then(|value| value.parse().ok()))
    }

    /// Sends the log entries on the open connection. The entries stay if
    /// the request does not complete.
    fn send_logs(&mut self, context: &Context) {
        if self.logs.is_empty() {
            return;
        }
        let entries: Vec<LogEntry> = self.logs.iter().cloned().collect();
        let body = trmnl::log_body(&entries);
        let url = format!("{}/api/log", context.server_url);
        let api_key = self.api_key.clone().unwrap_or_default();
        let length = body.len().to_string();
        let headers = [
            ("ID", self.mac.as_str()),
            ("Access-Token", api_key.as_str()),
            ("Accept", "application/json"),
            ("Content-Type", "application/json"),
            ("Content-Length", length.as_str()),
        ];
        let Some(connection) = self.connection.as_mut() else {
            return;
        };
        match request(
            connection,
            Method::Post,
            &url,
            &headers,
            Some(body.as_bytes()),
        ) {
            Ok((status, _)) if status < 300 => self.logs.clear(),
            Ok((status, _)) => warn!("POST /api/log: status {status}"),
            Err(error) => warn!("POST /api/log: {error:#}"),
        }
    }

    fn connect(&mut self) -> Result<&mut EspHttpConnection> {
        if self.connection.is_none() {
            ensure_tls_memory()?;
            self.connection = Some(new_connection(API_TIMEOUT)?);
        }
        self.connection.as_mut().context("no connection")
    }

    fn note_ignored(&mut self, response: &DisplayResponse) {
        let mut ignored = Vec::new();
        match response.firmware_update() {
            Ok(update) => self.update = update,
            Err(text) => {
                self.update = None;
                ignored.push(text);
            }
        }
        // An object that is not correct changes no setting: the device
        // ignores all the object.
        match response.backlight() {
            Ok(backlight) => self.backlight = backlight,
            Err(text) => {
                self.backlight = None;
                ignored.push(text);
            }
        }
        if response.reset_firmware {
            ignored.push("reset_firmware".to_owned());
        }
        if !ignored.is_empty() {
            warn!("Ignored server fields: {}", ignored.join(", "));
            self.ignored = ignored;
        }
    }

    fn record_all(&mut self, minimum: HeapMinimum) {
        let all = self.heap.all.get_or_insert(minimum);
        all.free = all.free.min(minimum.free);
        all.largest_block = all.largest_block.min(minimum.largest_block);
    }
}

fn ensure_tls_memory() -> Result<()> {
    memory::ensure_free_with(TLS_MEMORY, TLS_LARGEST_BLOCK, RESERVE)
        .context("not sufficient RAM for a TLS connection")
}

/// Reads and clears the details of the last transport error of a
/// connection: the error of esp-tls, the error of mbedTLS, the flags of
/// the certificate check and the errno of the socket. Read them before
/// the connection closes.
fn take_transport_error(connection: &EspHttpConnection) -> TransportError {
    let handle = connection.handle();
    let mut mbedtls_error = 0;
    let mut certificate_flags = 0;
    // SAFETY: the handle comes from the open connection, and the 2
    // pointers are valid.
    let result = unsafe {
        sys::esp_http_client_get_and_clear_last_tls_error(
            handle,
            &mut mbedtls_error,
            &mut certificate_flags,
        )
    };
    // SAFETY: the handle comes from the open connection.
    let errno = unsafe { sys::esp_http_client_get_errno(handle) };
    // Before the first connection, the client has no transport: the
    // function gives ESP_ERR_INVALID_STATE, not an error of esp-tls.
    let tls_error = if result > 0 && result != sys::ESP_ERR_INVALID_STATE {
        result
    } else {
        0
    };
    TransportError {
        tls_error,
        tls_error_name: error_name(tls_error),
        mbedtls_error,
        certificate_flags: certificate_flags.cast_unsigned(),
        errno,
    }
}

/// Runs a call of the HTTP client. If the call gives an error, the
/// error also gives the time of the call and the details of the
/// transport.
fn with_details<T, E: std::fmt::Display>(
    connection: &mut EspHttpConnection,
    call: impl FnOnce(&mut EspHttpConnection) -> Result<T, E>,
) -> Result<T> {
    // The details of an earlier call do not go into the error of this
    // call.
    take_transport_error(connection);
    let start = Instant::now();
    call(connection).map_err(|error| {
        let details = take_transport_error(connection);
        anyhow!(transport::error_text(
            &error.to_string(),
            start.elapsed(),
            &details
        ))
    })
}

/// Name of an `esp_err_t`, for example `ESP_ERR_ESP_TLS_CONNECTION_TIMEOUT`.
/// Empty for 0.
fn error_name(code: sys::esp_err_t) -> &'static str {
    if code == 0 {
        return "";
    }
    // SAFETY: the function gives a static string that ends with NUL,
    // also for an unknown code.
    let name = unsafe { CStr::from_ptr(sys::esp_err_to_name(code)) };
    name.to_str().unwrap_or("?")
}

fn new_connection(timeout: Duration) -> Result<EspHttpConnection> {
    Ok(EspHttpConnection::new(&Configuration {
        buffer_size: Some(RECEIVE_BUFFER_SIZE),
        buffer_size_tx: Some(SEND_BUFFER_SIZE),
        timeout: Some(timeout),
        crt_bundle_attach: Some(sys::esp_crt_bundle_attach),
        ..Default::default()
    })?)
}

/// Sends a request, and reads a response body of up to
/// `MAX_JSON_BYTES`. Gives the status and the body.
fn request(
    connection: &mut EspHttpConnection,
    method: Method,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<(u16, Vec<u8>)> {
    feed_watchdog();
    with_details(connection, |connection| {
        connection.initiate_request(method, url, headers)
    })
    .with_context(|| format!("{method:?} {url}"))?;
    if let Some(body) = body {
        let mut written = 0;
        while written < body.len() {
            written += with_details(connection, |connection| connection.write(&body[written..]))
                .with_context(|| format!("{method:?} {url}: request body"))?;
        }
    }
    feed_watchdog();
    with_details(connection, EspHttpConnection::initiate_response)
        .with_context(|| format!("{method:?} {url}: no response"))?;
    let status = connection.status();
    let mut data = Vec::new();
    let mut buffer = [0u8; 512];
    loop {
        feed_watchdog();
        let count = with_details(connection, |connection| connection.read(&mut buffer))
            .with_context(|| format!("{method:?} {url}: response body"))?;
        if count == 0 {
            break;
        }
        ensure!(
            data.len() + count <= MAX_JSON_BYTES,
            "{method:?} {url}: the response has more than {MAX_JSON_BYTES} bytes"
        );
        data.try_reserve(count)?;
        data.extend_from_slice(&buffer[..count]);
    }
    Ok((status, data))
}

/// Body of the image response, for the decoder.
struct Stream<'a> {
    connection: &'a mut EspHttpConnection,
    bytes: usize,
    /// True after a read error, or after the end of the body: the
    /// decoder reads only the bytes that it needs.
    is_cut: bool,
}

impl Read for Stream<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        feed_watchdog();
        match with_details(self.connection, |connection| connection.read(buffer)) {
            Ok(count) => {
                self.is_cut |= count == 0 && !buffer.is_empty();
                self.bytes += count;
                Ok(count)
            }
            Err(error) => {
                self.is_cut = true;
                Err(io::Error::other(error))
            }
        }
    }
}

/// An error of the image request.
enum OpenError {
    Memory(anyhow::Error),
    Transport(anyhow::Error),
    Status(String),
}

impl OpenError {
    fn into_image_error(self) -> ImageError {
        match self {
            Self::Memory(error) | Self::Transport(error) => ImageError::Network(error),
            Self::Status(text) => ImageError::Network(anyhow!(text)),
        }
    }
}

/// Resets the task watchdog of the main loop. A long download stays
/// in the time limit.
pub fn feed_watchdog() {
    // SAFETY: the function has no precondition. It gives an error if
    // the task does not use the watchdog: this error is not important.
    unsafe { sys::esp_task_wdt_reset() };
}

/// Smallest free internal RAM during a step, also inside ESP-IDF
/// (mbedTLS).
struct HeapMonitor;

impl HeapMonitor {
    fn start() -> Self {
        // SAFETY: the function has no precondition.
        unsafe { sys::heap_caps_monitor_local_minimum_free_size_start() };
        Self
    }

    fn stop(self) -> HeapMinimum {
        let capabilities = sys::MALLOC_CAP_INTERNAL | sys::MALLOC_CAP_8BIT;
        // SAFETY: the functions have no precondition.
        let free = unsafe { sys::heap_caps_get_minimum_free_size(capabilities) };
        unsafe { sys::heap_caps_monitor_local_minimum_free_size_stop() };
        HeapMinimum {
            free,
            largest_block: Heap::internal().largest_block,
        }
    }
}
