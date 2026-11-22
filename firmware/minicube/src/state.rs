//! State that the main loop, the touch thread and the HTTP server
//! share, and the commands to the main loop.
//!
//! The main loop owns the drivers and the client. The other threads
//! send commands, and read the status for the report of `GET /`.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use minicube_device::memory::kib;
use minicube_device::network::Link;
use minicube_logic::button::{Event, Reading};
use minicube_logic::night::format_time;
use minicube_logic::settings::Settings;

/// Screens of the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenKind {
    /// The image of the server.
    Server,
    Clock,
    /// Version, network and setup access point.
    Status,
}

impl ScreenKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Clock => "clock",
            Self::Status => "status",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "server" => Some(Self::Server),
            "clock" => Some(Self::Clock),
            "status" => Some(Self::Status),
            _ => None,
        }
    }
}

/// Commands of the client for the first tests on the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientCommand {
    /// Only one `/api/display` request (and `/api/setup` if necessary).
    Display,
    /// The download and the display of the image of the last response.
    Image,
    /// The automatic cycle.
    Run,
    Pause,
    /// Keep the buffers of the PNG decoder between 2 images, or not.
    KeepDecoder(bool),
}

pub enum Command {
    Button(Event),
    Screen(ScreenKind),
    /// A new `/api/display` request now.
    Refresh,
    Client(ClientCommand),
    /// New settings. The main loop finds the changes.
    Settings(Box<Settings>),
    SetupAccessPoint(bool),
    /// `POST /validate` marked the application as valid.
    Validated,
    /// Remove all the GIF files of the cache.
    ClearCache,
}

/// Smallest free memory during a step, in bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeapMinimum {
    pub free: usize,
    pub largest_block: usize,
}

#[derive(Clone, Default)]
pub struct Status {
    pub settings: Option<Settings>,
    pub link: Option<Link>,
    pub setup_access_point: Option<String>,
    pub validation: String,
    pub crashes: u8,
    pub reset: &'static str,
    pub screen: Option<ScreenKind>,
    pub selected_screen: Option<ScreenKind>,
    pub backlight: Option<u8>,
    pub display_error: Option<String>,
    pub backlight_error: Option<String>,
    pub touch: Option<Reading>,
    pub touch_error: Option<String>,
    pub store_error: Option<String>,
    pub time: Option<String>,
    pub client_running: bool,
    pub keep_decoder: bool,
    pub friendly_id: Option<String>,
    pub registered: Option<bool>,
    pub last_request: Option<String>,
    pub last_error: Option<String>,
    pub refresh_seconds: u64,
    pub failures: u32,
    pub image: Option<String>,
    pub pending_image: Option<String>,
    pub ignored: Vec<String>,
    pub cycles: u32,
    pub heap_handshake: Option<HeapMinimum>,
    pub heap_image: Option<HeapMinimum>,
    pub heap_cycle_minimum: Option<HeapMinimum>,
    pub stacks: Vec<(&'static str, u32)>,
    pub uptime_seconds: u64,
    pub settings_result: Option<String>,
    /// Trace of the previous start.
    pub previous_start: String,
    /// Value of the header `Capabilities`.
    pub capabilities: Option<String>,
    /// State of the cache of the GIF files.
    pub cache: Option<String>,
    /// The GIF file that the player shows.
    pub animation: Option<String>,
    /// Speed of the last complete loop of a GIF file.
    pub last_animation: Option<String>,
    /// Smallest free RAM after a frame of a GIF file.
    pub heap_animation: Option<HeapMinimum>,
    /// Result of the last firmware update from the server.
    pub update_result: Option<String>,
    /// Size and time of the last GIF download.
    pub last_download: Option<String>,
}

pub type Shared = Arc<Mutex<Status>>;

/// Locks the state. A panic in another thread does not prevent the lock.
pub fn lock(shared: &Shared) -> MutexGuard<'_, Status> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Records the smallest free stack of the task that calls the
/// function.
pub fn record_stack(shared: &Shared, name: &'static str) {
    // SAFETY: a null handle is the task that calls the function. In
    // ESP-IDF, the value is in bytes.
    let bytes = unsafe { esp_idf_svc::sys::uxTaskGetStackHighWaterMark(std::ptr::null_mut()) };
    let mut status = lock(shared);
    match status.stacks.iter_mut().find(|(stack, _)| *stack == name) {
        Some((_, value)) => *value = (*value).min(bytes),
        None => status.stacks.push((name, bytes)),
    }
}

fn heap_text(heap: Option<HeapMinimum>) -> String {
    heap.map_or_else(
        || "not measured".to_owned(),
        |heap| {
            format!(
                "free {} KiB, largest block {} KiB",
                kib(heap.free),
                kib(heap.largest_block)
            )
        },
    )
}

fn optional(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("-")
}

impl Status {
    /// Text that the firmware adds to the report of `GET /`. The text
    /// does not contain the Wi-Fi password or the API key.
    pub fn report(&self) -> String {
        let mut text = String::new();
        let _ = writeln!(text, "Validation: {}", self.validation);
        let _ = writeln!(
            text,
            "Crash counter: {} (last reset: {})",
            self.crashes, self.reset
        );
        let _ = writeln!(text, "Uptime: {} s", self.uptime_seconds);
        let _ = writeln!(text, "Previous start: {}", self.previous_start);
        if let Some(settings) = &self.settings {
            let schedule = settings.schedule;
            let _ = writeln!(text, "Wi-Fi network: {}", settings.wifi_ssid);
            let _ = writeln!(text, "Server: {}", settings.server_url);
            let _ = writeln!(
                text,
                "Clock: time zone {}, NTP server {}",
                settings.time_zone, settings.ntp_server
            );
            let _ = writeln!(
                text,
                "Backlight schedule: day {}, night {} from {} to {}",
                schedule.day_level,
                schedule.night_level,
                format_time(schedule.night_start),
                format_time(schedule.night_end)
            );
        }
        let _ = writeln!(text, "Wi-Fi: {:?}", self.link);
        let _ = writeln!(
            text,
            "Setup access point: {}",
            optional(&self.setup_access_point)
        );
        let _ = writeln!(text, "Time: {}", optional(&self.time));
        let _ = writeln!(
            text,
            "Screen: {} (selected: {})",
            self.screen.map_or("-", ScreenKind::name),
            self.selected_screen.map_or("-", ScreenKind::name)
        );
        let _ = writeln!(
            text,
            "Backlight: {}",
            self.backlight
                .map_or_else(|| "-".to_owned(), |level| level.to_string())
        );
        let touch = self.touch.map_or_else(
            || "no value".to_owned(),
            |reading| {
                format!(
                    "raw {}, filtered {}, baseline {}, minimum raw {}, touched {}",
                    reading.raw,
                    reading.filtered,
                    reading.baseline,
                    reading.minimum_raw,
                    reading.is_touched
                )
            },
        );
        let _ = writeln!(text, "Touch pad: {touch}");
        let _ = writeln!(
            text,
            "Client: {}, keep decoder buffers: {}",
            if self.client_running {
                "running"
            } else {
                "paused (POST /client?confirm=yes&run=1)"
            },
            self.keep_decoder
        );
        let _ = writeln!(
            text,
            "Device: friendly ID {}, registered {}",
            optional(&self.friendly_id),
            self.registered
                .map_or_else(|| "unknown".to_owned(), |value| value.to_string())
        );
        let _ = writeln!(text, "Cycles: {}", self.cycles);
        let _ = writeln!(text, "Last request: {}", optional(&self.last_request));
        let _ = writeln!(text, "Last error: {}", optional(&self.last_error));
        let _ = writeln!(
            text,
            "Refresh: {} s, errors in a row: {}",
            self.refresh_seconds, self.failures
        );
        let _ = writeln!(text, "Image: {}", optional(&self.image));
        let _ = writeln!(text, "Pending image: {}", optional(&self.pending_image));
        let _ = writeln!(text, "Capabilities: {}", optional(&self.capabilities));
        let _ = writeln!(
            text,
            "Last firmware update: {}",
            optional(&self.update_result)
        );
        let _ = writeln!(text, "GIF cache: {}", optional(&self.cache));
        let _ = writeln!(text, "Last GIF download: {}", optional(&self.last_download));
        let _ = writeln!(text, "GIF player: {}", optional(&self.animation));
        let _ = writeln!(text, "Last GIF loop: {}", optional(&self.last_animation));
        if !self.ignored.is_empty() {
            let _ = writeln!(text, "Ignored server fields: {}", self.ignored.join(", "));
        }
        let _ = writeln!(
            text,
            "Heap minimum, request and TLS: {}",
            heap_text(self.heap_handshake)
        );
        let _ = writeln!(
            text,
            "Heap minimum, image download and decode (PNG) or GIF download: {}",
            heap_text(self.heap_image)
        );
        let _ = writeln!(
            text,
            "Heap minimum of all the cycles: {}",
            heap_text(self.heap_cycle_minimum)
        );
        let _ = writeln!(
            text,
            "Heap minimum after a GIF frame: {}",
            heap_text(self.heap_animation)
        );
        let stacks: Vec<String> = self
            .stacks
            .iter()
            .map(|(name, bytes)| format!("{name} {bytes} bytes"))
            .collect();
        let _ = writeln!(text, "Smallest free stack: {}", stacks.join(", "));
        for (name, error) in [
            ("Display", &self.display_error),
            ("Backlight", &self.backlight_error),
            ("Touch pad", &self.touch_error),
            ("NVS", &self.store_error),
        ] {
            if let Some(error) = error {
                let _ = writeln!(text, "{name} error: {error}");
            }
        }
        if let Some(result) = &self.settings_result {
            let _ = writeln!(text, "Last settings change: {result}");
        }
        text
    }
}
