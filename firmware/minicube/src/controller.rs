//! Main loop of the normal mode: drivers, client, screens, validation.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::sys;
use log::{error, info, warn};
use minicube_device::http;
use minicube_device::memory::Heap;
use minicube_device::network::{Credentials, Link, Network};
use minicube_device::ota::{self, State};
use minicube_device::system;
use minicube_logic::animation::{AnimationError, LoopSpeed, stats_header};
use minicube_logic::boot as boot_rules;
use minicube_logic::button::Event;
use minicube_logic::cycle::{MIN_REQUEST_GAP_SECONDS, SETUP_RETRY_SECONDS};
use minicube_logic::firmware;
use minicube_logic::night::Schedule;
use minicube_logic::settings::{self, Settings};
use minicube_logic::trmnl::{self, DeviceStatus, FirmwareUpdate, ImageKind, header};

use crate::animation::{self, Player};
use crate::backlight::Backlight;
use crate::cache::Cache;
use crate::client::{self, Client, Context, DisplayOutcome, ImageError, ImageRef};
use crate::clock::{self, Clock};
use crate::screen::{ClockView, Screen};
use crate::state::{self, ClientCommand, Command, HeapMinimum, ScreenKind, Shared, Status};
use crate::trace::{self, Stage};
use crate::{APP, boot, endpoints, touch};

/// Interval of the main loop.
const TICK: Duration = Duration::from_millis(100);
/// Interval of the update of the status for `GET /`.
const PUBLISH_INTERVAL: Duration = Duration::from_secs(1);
/// Time for the HTTP server to send its last response.
const RESTART_DELAY: Duration = Duration::from_secs(1);
/// Time to the next attempt of the client without Wi-Fi.
const NO_WIFI_RETRY: Duration = Duration::from_secs(30);
/// A change of the settings waits for this time: the HTTP response of
/// `/config` must leave the device before a change of the Wi-Fi
/// network.
const SETTINGS_DELAY: Duration = Duration::from_secs(2);
/// The trace records the step "running" after this time.
const RUNNING_TIME: Duration = Duration::from_secs(60);
/// The crash counter goes back to 0 after this time of normal work.
const STABLE_TIME: Duration = Duration::from_secs(10 * 60);
/// Smallest time before the automatic validation.
const VALIDATION_DELAY: Duration = Duration::from_secs(2 * 60);
/// The setup access point opens alone after this time without a
/// station connection, and closes after its open time.
const NO_STATION_TIME: Duration = Duration::from_secs(10 * 60);
const SETUP_OPEN_TIME: Duration = Duration::from_secs(15 * 60);
pub const SETUP_SSID: &str = "minicube-setup";
/// A long press shows the status screen during this time.
const STATUS_TIME: Duration = Duration::from_secs(60);
/// After the validation, a restart occurs if the largest free block
/// stays too small for a TLS connection during this number of cycles.
const LOW_MEMORY_CYCLES: u32 = 3;
const LOW_MEMORY_BLOCK: usize = 18 * 1024;
/// The decoder buffers are allocated for each image by default: the
/// first installation measures the 2 choices.
const KEEP_DECODER: bool = false;
/// Internal RAM that the GIF player keeps free for Wi-Fi, lwIP and the
/// HTTP server.
const PLAYER_RESERVE: usize = 16 * 1024;
/// Time to the next attempt of the player after an error that does not
/// come from the file, for example not sufficient RAM.
const PLAYER_RETRY: Duration = Duration::from_secs(30);
/// Time to the next attempt of a firmware update after an error. marbre
/// also sends an update at most one time in 10 minutes.
const UPDATE_RETRY: Duration = Duration::from_secs(10 * 60);
/// A FreeRTOS tick: a shorter wait can return without a block.
const MIN_BLOCK: Duration = Duration::from_millis(10);
/// If the main loop does not block during this time (a GIF player that
/// is always late), it blocks for one tick: the idle task must run for
/// the task watchdog.
const MAX_TIME_WITHOUT_BLOCK: Duration = Duration::from_millis(500);

struct SetupAccessPoint {
    password: String,
    opened: Instant,
}

struct Validation {
    at_start: State,
    is_valid: bool,
    is_automatic: bool,
}

impl Validation {
    fn text(&self) -> String {
        if self.is_valid {
            return "valid".to_owned();
        }
        match self.at_start {
            State::PendingVerify if self.is_automatic => {
                "pending verify: automatic validation after 2 min, with Wi-Fi and a correct \
                 TRMNL cycle"
                    .to_owned()
            }
            State::PendingVerify => "pending verify: send POST /validate?confirm=yes after the \
                                     test. A restart before the validation starts the previous \
                                     firmware."
                .to_owned(),
            other => other.text().to_owned(),
        }
    }
}

struct Controller {
    store: crate::store::Store,
    settings: Settings,
    network: Network,
    screen: Option<Screen>,
    backlight: Option<Backlight>,
    clock: Clock,
    client: Client,
    shared: Shared,
    started: Instant,
    selected: ScreenKind,
    visible: Option<ScreenKind>,
    status_until: Option<Instant>,
    /// Text of the server screen when it has no image.
    server_message: Vec<String>,
    client_running: bool,
    next_display: Instant,
    next_image: Instant,
    last_request: Option<Instant>,
    update_source: &'static str,
    last_request_text: Option<String>,
    last_error: Option<String>,
    setup_access_point: Option<SetupAccessPoint>,
    no_station_since: Option<Instant>,
    validation: Validation,
    crashes_cleared: bool,
    is_running_traced: bool,
    low_memory_cycles: u32,
    /// Minute of the last update of the clock and of the backlight.
    /// `None` forces an update.
    last_minute: Option<Option<u16>>,
    last_publish: Instant,
    display_error: Option<String>,
    backlight_error: Option<String>,
    settings_result: Option<String>,
    /// Settings of `/config` that wait for `SETTINGS_DELAY`.
    pending_settings: Option<(Settings, Instant)>,
    /// Cache of the GIF files. It mounts after the validation.
    cache: Option<Cache>,
    /// Error of the mount of the cache.
    cache_error: Option<String>,
    player: Option<Player>,
    /// No new attempt of the player before this time.
    next_player_attempt: Instant,
    /// Name and speed of the last complete loop of a GIF file, for the
    /// header `Animation-Stats`.
    last_animation: Option<(String, LoopSpeed)>,
    /// Name of the last GIF file with a speed in `/api/log`.
    logged_animation: Option<String>,
    /// Size of the other application partition, for the header
    /// `Max-Firmware-Bytes`.
    max_firmware_bytes: Option<u32>,
    /// Smallest free RAM after a frame of a GIF file.
    heap_animation: Option<HeapMinimum>,
    /// Version and time of the last firmware update that did not
    /// complete.
    failed_update: Option<(String, Instant)>,
    /// Result of the last firmware update, for the report.
    update_result: Option<String>,
    /// Version of the last application that went back to the previous
    /// application, if its partition still has the complete image: the
    /// device does not install it again.
    rejected_version: Option<String>,
    /// Version of the other application partition, for the header
    /// `Device-Status`. `None` if the bootloader cannot start this
    /// partition.
    other_version: Option<String>,
    /// True after an attempt of the rollback at the validation limit.
    rollback_attempted: bool,
}

pub fn run() -> Result<()> {
    let peripherals = Peripherals::take()?;
    let pins = peripherals.pins;
    let (sender, receiver) = mpsc::channel();
    let shared: Shared = Arc::new(Mutex::new(Status::default()));
    // The watchdog also covers the start: a blocked driver causes a
    // panic, and the panic counts as a crash.
    // SAFETY: a null handle is the task that calls the function.
    unsafe { sys::esp_task_wdt_add(std::ptr::null_mut()) };

    let mut store = crate::store::Store::open();
    let previous = store.partition().map(trace::start).unwrap_or_default();
    info!("Previous start: {}", previous.text());
    state::lock(&shared).previous_start = previous.text();
    trace::stage(Stage::Settings);
    // The image of minicube has no Wi-Fi network: the NVS keeps it.
    let settings = store.load_settings(None);
    let (api_key, friendly_id) = store.credentials();
    let at_start = ota::running_state().unwrap_or(State::Unknown);
    let is_automatic = store.auto_valid();
    let client_running = at_start != State::PendingVerify || is_automatic;
    info!(
        "OTA state {}, automatic validation {is_automatic}",
        at_start.text()
    );

    clock::set_time_zone(&settings.time_zone);
    trace::stage(Stage::Backlight);
    let mut backlight_error = None;
    let backlight = match Backlight::new(
        peripherals.ledc.timer0,
        peripherals.ledc.channel0,
        pins.gpio25,
        settings.schedule.day_level,
    ) {
        Ok(backlight) => Some(backlight),
        Err(cause) => {
            error!("Backlight: {cause:#}");
            backlight_error = Some(format!("{cause:#}"));
            None
        }
    };
    trace::stage(Stage::Display);
    let mut display_error = None;
    let mut screen = match Screen::new(
        peripherals.spi3,
        pins.gpio18,
        pins.gpio23,
        pins.gpio15,
        pins.gpio2,
        pins.gpio4,
    ) {
        Ok(screen) => Some(screen),
        Err(cause) => {
            error!("Display: {cause:#}");
            display_error = Some(format!("{cause:#}"));
            None
        }
    };
    if let Some(screen) = &mut screen {
        let lines = [
            format!("Version {}", APP.version),
            format!("Wi-Fi {}", settings.wifi_ssid),
            "Connection...".to_owned(),
        ];
        if let Err(cause) = screen.show_lines("minicube", &lines) {
            display_error = Some(format!("{cause:#}"));
        }
    }

    let credentials = (!settings.wifi_ssid.is_empty()).then(|| Credentials {
        ssid: settings.wifi_ssid.clone(),
        password: settings.wifi_password.clone(),
    });
    // The station continues to try: the setup access point opens after
    // some minutes without a connection. The first attempt takes 30 s
    // at most, less than the limit of the watchdog.
    client::feed_watchdog();
    trace::stage(Stage::Network);
    let network = Network::start_with(
        peripherals.modem,
        EspSystemEventLoop::take()?,
        credentials,
        false,
    )?;
    client::feed_watchdog();
    trace::stage(Stage::Clock);
    let clock = Clock::start(&settings.ntp_server, &settings.time_zone);
    trace::stage(Stage::HttpServer);
    let mut server = http::server()?;
    endpoints::register(&mut server, &shared, &sender)?;
    trace::stage(Stage::Touch);
    touch::start(pins.gpio32, shared.clone(), sender.clone());
    trace::stage(Stage::Client);

    let client = Client::new(mac_text(), api_key, friendly_id, KEEP_DECODER)?;
    state::lock(&shared).settings = Some(settings.clone());

    let now = Instant::now();
    let mut controller = Controller {
        store,
        settings,
        network,
        screen,
        backlight,
        clock,
        client,
        shared,
        started: now,
        selected: ScreenKind::Server,
        visible: None,
        status_until: None,
        server_message: vec!["Waiting for the".to_owned(), "server image".to_owned()],
        client_running,
        next_display: now,
        next_image: now,
        last_request: None,
        update_source: "powercycle",
        last_request_text: None,
        last_error: None,
        setup_access_point: None,
        no_station_since: None,
        validation: Validation {
            at_start,
            // Only "pending verify" goes back to the previous firmware
            // after a restart. "undefined" comes from an installation
            // without the rollback option, for example the rescue
            // firmware.
            is_valid: at_start != State::PendingVerify,
            is_automatic,
        },
        crashes_cleared: false,
        is_running_traced: false,
        low_memory_cycles: 0,
        last_minute: None,
        last_publish: now,
        display_error,
        backlight_error,
        settings_result: None,
        pending_settings: None,
        cache: None,
        cache_error: None,
        player: None,
        next_player_attempt: now,
        last_animation: None,
        logged_animation: None,
        max_firmware_bytes: system::other_app_partition().map(|partition| partition.size),
        heap_animation: None,
        failed_update: None,
        update_result: None,
        rejected_version: system::last_invalid_partition().and_then(complete_app_version),
        other_version: other_app_version(),
        rollback_attempted: false,
    };
    if controller.validation.is_valid {
        controller.mount_cache();
    }
    if controller.settings.needs_setup() {
        info!("No Wi-Fi network or no server: the setup access point opens");
        controller.open_setup_access_point();
        controller.server_message = vec![
            "No server.".to_owned(),
            "Touch the pad for 5 s".to_owned(),
            "and open the setup".to_owned(),
            "page of the device.".to_owned(),
        ];
    }
    if !client_running {
        controller.server_message = vec![
            "Client paused:".to_owned(),
            "first test before".to_owned(),
            "the validation.".to_owned(),
            "See GET / of the".to_owned(),
            "device.".to_owned(),
        ];
    }
    trace::stage(Stage::Loop);
    controller.run_loop(&receiver);
    // The server and the Wi-Fi driver stop when this function returns.
    // Thus the delay is here.
    info!("Restart");
    thread::sleep(RESTART_DELAY);
    Ok(())
}

/// MAC address of the Wi-Fi station, for the header `ID`.
fn mac_text() -> String {
    let mut mac = [0u8; 6];
    // SAFETY: the buffer has the 6 bytes that the function writes.
    unsafe { sys::esp_read_mac(mac.as_mut_ptr(), sys::esp_mac_type_t_ESP_MAC_WIFI_STA) };
    trmnl::mac_text(mac)
}

/// Version of the application of a partition, if the partition has a
/// complete image. After an update that did not complete, the first
/// bytes of the partition give the version of an incomplete image.
fn complete_app_version(partition: system::Partition) -> Option<String> {
    if system::has_complete_app(partition) {
        system::app_version(partition)
    } else {
        None
    }
}

/// Version of the other application partition. `None` if the
/// bootloader cannot start this partition: no complete image, or an
/// application that went back to the previous application.
fn other_app_version() -> Option<String> {
    let other = system::other_app_partition()?;
    let is_rejected =
        system::last_invalid_partition().is_some_and(|invalid| invalid.address == other.address);
    if is_rejected {
        return None;
    }
    complete_app_version(other)
}

/// Values for the headers of the requests.
fn context<'a>(
    settings: &'a Settings,
    network: &Network,
    refresh_seconds: u64,
    update_source: &'static str,
    extensions: &'a [(&'static str, String)],
    device_status: Option<&'a str>,
    backlight: Option<&'a str>,
) -> Context<'a> {
    Context {
        server_url: &settings.server_url,
        rssi: network.rssi(),
        refresh_seconds,
        update_source,
        reset_reason: boot::reset_text(),
        version: APP.version,
        extensions,
        device_status,
        backlight,
    }
}

/// Text of the server screen for an image that the device cannot show.
fn refused_lines(image: &ImageRef) -> Vec<String> {
    match image.kind {
        ImageKind::Png => vec![
            "The server image is".to_owned(),
            "not a PNG of".to_owned(),
            "240 x 240 pixels.".to_owned(),
        ],
        ImageKind::Gif { .. } => vec![
            "The device cannot".to_owned(),
            "play the GIF file".to_owned(),
            "of the server.".to_owned(),
        ],
    }
}

/// 8 random characters, without the characters that look alike.
fn random_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut bytes = [0u8; 8];
    // SAFETY: the buffer is valid for its length.
    unsafe { sys::esp_fill_random(bytes.as_mut_ptr().cast(), bytes.len()) };
    bytes
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]))
        .collect()
}

impl Controller {
    fn run_loop(&mut self, receiver: &Receiver<Command>) {
        let mut last_block = Instant::now();
        while !system::is_restart_requested() {
            client::feed_watchdog();
            // The next frame of a GIF file can come before the end of
            // the tick.
            let mut wait = self
                .player
                .as_ref()
                .map_or(TICK, |player| player.wait().min(TICK));
            if wait < MIN_BLOCK && last_block.elapsed() >= MAX_TIME_WITHOUT_BLOCK {
                wait = MIN_BLOCK;
            }
            if wait >= MIN_BLOCK {
                last_block = Instant::now();
            }
            match receiver.recv_timeout(wait) {
                Ok(command) => self.handle(command),
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {}
            }
            while let Ok(command) = receiver.try_recv() {
                self.handle(command);
            }
            if self
                .pending_settings
                .as_ref()
                .is_some_and(|(_, time)| Instant::now() >= *time)
                && let Some((settings, _)) = self.pending_settings.take()
            {
                self.apply_settings(settings);
            }
            self.network.keep_connected();
            self.tick_network();
            self.tick_screen();
            self.tick_minute();
            self.tick_client();
            self.tick_animation();
            self.tick_validation();
            self.tick_maintenance();
            if self.last_publish.elapsed() >= PUBLISH_INTERVAL {
                self.publish();
            }
        }
        // SAFETY: a null handle is the task that calls the function.
        unsafe { sys::esp_task_wdt_delete(std::ptr::null_mut()) };
    }

    fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Button(event) => self.button(event),
            Command::Screen(kind) => {
                self.status_until =
                    (kind == ScreenKind::Status).then(|| Instant::now() + STATUS_TIME);
                if kind != ScreenKind::Status {
                    self.selected = kind;
                }
            }
            Command::Refresh => self.request_refresh(),
            Command::Client(command) => self.client_command(command),
            Command::Settings(settings) => {
                // A second change replaces the first one: it contains the
                // first one.
                self.pending_settings = Some((*settings, Instant::now() + SETTINGS_DELAY));
            }
            Command::SetupAccessPoint(open) => {
                if open {
                    self.open_setup_access_point();
                } else {
                    self.close_setup_access_point();
                }
            }
            Command::Validated => {
                self.store.set_auto_valid();
                self.validation.is_valid = true;
                self.validation.is_automatic = true;
                if !self.client_running {
                    self.client_running = true;
                    self.next_display = Instant::now();
                }
                info!("The application is valid");
                self.mount_cache();
            }
            Command::ClearCache => {
                self.clear_cache();
                self.client.clear_refused();
            }
        }
    }

    fn button(&mut self, event: Event) {
        match event {
            Event::Click => {
                if self.status_until.take().is_none() {
                    self.selected = match self.selected {
                        ScreenKind::Server => ScreenKind::Clock,
                        _ => ScreenKind::Server,
                    };
                }
            }
            Event::DoubleClick => {
                self.status_until = None;
                self.selected = ScreenKind::Server;
                self.update_source = "button";
                self.request_refresh();
            }
            Event::LongPress => {
                if self.setup_access_point.is_some() {
                    self.close_setup_access_point();
                    self.status_until = None;
                } else {
                    self.open_setup_access_point();
                    self.status_until = Some(Instant::now() + STATUS_TIME);
                }
            }
        }
    }

    /// Asks for a new `/api/display` request, after the smallest gap
    /// between 2 requests.
    fn request_refresh(&mut self) {
        let gap = Duration::from_secs(MIN_REQUEST_GAP_SECONDS);
        let earliest = self
            .last_request
            .map_or_else(Instant::now, |time| time + gap);
        self.next_display = earliest.max(Instant::now());
    }

    fn client_command(&mut self, command: ClientCommand) {
        match command {
            ClientCommand::Display => self.do_display(false),
            ClientCommand::Image => {
                self.selected = ScreenKind::Server;
                self.status_until = None;
                self.tick_screen();
                if let Some(image) = self.client.pending.clone().or(self.client.current.clone()) {
                    self.do_image(&image);
                } else {
                    self.last_error = Some("no image: send step=display first".to_owned());
                }
            }
            ClientCommand::Run => {
                self.client_running = true;
                self.next_display = Instant::now();
            }
            ClientCommand::Pause => self.client_running = false,
            ClientCommand::KeepDecoder(keep) => {
                if let Err(cause) = self.client.set_keep_decoder(keep) {
                    self.last_error = Some(format!("keep_decoder: {cause:#}"));
                }
            }
        }
    }

    /// Logs an error for `/api/log`.
    fn log_error(&mut self, text: String) {
        self.log("error", text);
    }

    /// Adds an entry for `/api/log`. The message ends with the uptime
    /// (the value of `Device-Status`) and the number of Wi-Fi
    /// disconnections since the start.
    fn log(&mut self, level: &'static str, text: String) {
        let text = trmnl::log_message(
            &text,
            self.uptime().as_secs(),
            self.network.disconnections(),
        );
        let context = context(
            &self.settings,
            &self.network,
            self.client.refresh_seconds,
            self.update_source,
            &[],
            None,
            None,
        );
        self.client
            .log(level, text, &context, clock::unix_time().unwrap_or(0));
    }

    /// The capabilities of the firmware for the header `Capabilities`.
    /// ESP-IDF refuses an OTA update while the application is "pending
    /// verify": the firmware announces `ota` only when it is valid. The
    /// firmware always applies the backlight setting of the server
    /// (`backlight`): it keeps the setting in the NVS, also if the
    /// backlight driver has an error.
    fn capabilities(&self) -> Option<String> {
        let has_gif = self.cache.as_ref().is_some_and(Cache::is_usable);
        trmnl::capabilities(has_gif, self.validation.is_valid, true)
    }

    /// Headers of the extensions of marbre for `/api/setup` and
    /// `/api/display`.
    fn extensions(&self) -> Vec<(&'static str, String)> {
        let mut headers = Vec::new();
        if let Some(capabilities) = self.capabilities() {
            headers.push((header::CAPABILITIES, capabilities));
        }
        headers.push((header::MODEL_NAME, trmnl::MODEL_NAME.to_owned()));
        headers.push((header::COLOR_MODE, trmnl::COLOR_MODE.to_owned()));
        headers.push((header::MAX_IMAGE_BYTES, client::MAX_IMAGE_BYTES.to_string()));
        if let Some(cache) = self.cache.as_ref().filter(|cache| cache.is_usable()) {
            headers.push((
                header::MAX_ANIMATION_BYTES,
                cache.max_file_bytes.to_string(),
            ));
        }
        if let Some(bytes) = self.max_firmware_bytes {
            headers.push((header::MAX_FIRMWARE_BYTES, bytes.to_string()));
        }
        if let Some((name, speed)) = &self.last_animation {
            headers.push((header::ANIMATION_STATS, stats_header(name, speed)));
        }
        headers
    }

    /// Value of the header `Device-Status`. The firmware measures the
    /// RAM before the TLS connection, as for the entries of `/api/log`.
    fn device_status(&self) -> String {
        let heap = Heap::internal();
        let partition = system::running_partition().map(system::label);
        DeviceStatus {
            uptime_seconds: self.uptime().as_secs(),
            heap_bytes: heap.free,
            max_alloc_bytes: heap.largest_block,
            partition: partition.as_deref(),
            other_version: self.other_version.as_deref(),
            rejected_version: self.rejected_version.as_deref(),
        }
        .header_value()
    }

    /// Mounts the cache of the GIF files. The application must be
    /// valid: the format of the partition removes the data of the
    /// previous firmware.
    fn mount_cache(&mut self) {
        if self.cache.is_some() {
            return;
        }
        match Cache::mount() {
            Ok(cache) => {
                self.cache = Some(cache);
                self.cache_error = None;
                // A GIF file that the device refused without a cache.
                self.client.clear_refused();
            }
            Err(cause) => {
                error!("Cache: {cause:#}");
                self.cache_error = Some(format!("{cause:#}"));
            }
        }
    }

    /// Sends `/api/display`. With `with_image`, also shows a new image
    /// if the server screen is visible.
    fn do_display(&mut self, with_image: bool) {
        // The TLS connection needs the RAM of the player.
        self.stop_player();
        let now = Instant::now();
        self.last_request = Some(now);
        if self.settings.server_url.is_empty() {
            self.next_display = now + Duration::from_secs(SETUP_RETRY_SECONDS);
            self.last_error = Some("no server: open the setup access point".to_owned());
            return;
        }
        if !matches!(self.network.link(), Link::Station(_)) {
            // The error counts for the clock screen, but the next attempt
            // comes after the reconnection (see `tick_network`).
            self.client.health.failure();
            self.next_display = now + NO_WIFI_RETRY;
            self.last_error = Some("no Wi-Fi connection".to_owned());
            return;
        }
        if Heap::internal().largest_block < LOW_MEMORY_BLOCK {
            self.low_memory_cycles += 1;
        } else {
            self.low_memory_cycles = 0;
        }
        let extensions = self.extensions();
        let device_status = self.device_status();
        // The applied settings, not the settings of a `/config` change
        // that waits.
        let backlight = trmnl::backlight_value(&self.settings.schedule);
        let context = context(
            &self.settings,
            &self.network,
            self.client.refresh_seconds,
            self.update_source,
            &extensions,
            Some(device_status.as_str()),
            Some(backlight.as_str()),
        );
        let result = self.client.display(&context);
        self.update_source = "timer";
        match result {
            Ok((outcome, credentials)) => {
                if let Some((api_key, friendly_id)) = credentials {
                    self.store.set_credentials(&api_key, &friendly_id);
                }
                self.client.health.success();
                self.last_error = None;
                self.next_display = now + Duration::from_secs(self.client.refresh_seconds);
                self.last_request_text = Some(format!("{outcome:?}"));
                // Before the firmware update: the update can restart the
                // device.
                if let Some(schedule) = self.client.backlight.take() {
                    self.apply_server_backlight(schedule);
                }
                if let Some(update) = self.client.update.take()
                    && self.should_update(&update)
                {
                    // The update restarts the device if it is correct.
                    self.do_firmware_update(&update);
                    if system::is_restart_requested() {
                        return;
                    }
                }
                match outcome {
                    DisplayOutcome::NewImage(image) => {
                        if with_image && self.visible == Some(ScreenKind::Server) {
                            self.do_image(&image);
                        }
                    }
                    DisplayOutcome::SameImage | DisplayOutcome::NoImage => {}
                    DisplayOutcome::RefusedImage(text) => {
                        warn!("Image refused: {text}");
                        self.log_error(format!("image refused: {text}"));
                        self.show_refused_message();
                    }
                    DisplayOutcome::NotRegistered => {
                        self.next_display = now + Duration::from_secs(SETUP_RETRY_SECONDS);
                        self.server_message = vec![
                            "The server does not".to_owned(),
                            "know this device.".to_owned(),
                            "Pair the device on".to_owned(),
                            "the server:".to_owned(),
                            mac_text(),
                        ];
                        if self.client.current.is_none() {
                            self.visible = None;
                        }
                    }
                }
            }
            Err(cause) => {
                let delay = self.client.health.failure();
                self.next_display = now + Duration::from_secs(delay);
                let text = format!("{cause:#}");
                warn!("Display: {text}");
                self.log_error(text.clone());
                self.last_error = Some(text);
                self.last_request_text = Some("error".to_owned());
            }
        }
        self.client.close();
    }

    fn do_image(&mut self, image: &ImageRef) {
        self.stop_player();
        let now = Instant::now();
        let result = match image.kind {
            ImageKind::Png => {
                let Some(screen) = self.screen.as_mut() else {
                    return;
                };
                self.client.show_image(screen, image)
            }
            ImageKind::Gif { .. } => self.fetch_animation(image),
        };
        let Err(error) = result else {
            self.client.health.success();
            self.last_error = None;
            // For a GIF file, `tick_animation` starts the player.
            return;
        };
        let text = error.to_string();
        self.server_message = match error {
            ImageError::Format(_) => refused_lines(image),
            ImageError::Network(_) => {
                let delay = self.client.health.failure();
                self.next_image = now + Duration::from_secs(delay);
                vec![
                    "The image download".to_owned(),
                    "did not complete.".to_owned(),
                    format!("New attempt in {delay} s."),
                ]
            }
        };
        // The display can show a part of the image: the message
        // replaces it.
        if self.client.current.is_none() && self.visible == Some(ScreenKind::Server) {
            self.draw_server_message();
        }
        self.log_error(text.clone());
        self.last_error = Some(text);
    }

    /// True if the firmware installs `update` now.
    fn should_update(&mut self, update: &FirmwareUpdate) -> bool {
        if update.version == APP.version {
            return false;
        }
        if self.rejected_version.as_deref() == Some(update.version.as_str()) {
            self.update_result = Some(format!(
                "{}: this version went back to the previous version, the device does not \
                 install it again",
                update.version
            ));
            return false;
        }
        if !self.validation.is_valid {
            self.update_result = Some(format!(
                "{}: not before the validation of this version",
                update.version
            ));
            return false;
        }
        let is_waiting = self.failed_update.as_ref().is_some_and(|(version, time)| {
            *version == update.version && time.elapsed() < UPDATE_RETRY
        });
        !is_waiting
    }

    /// Downloads the firmware of `update`, writes it to the other
    /// application partition, and restarts the device.
    fn do_firmware_update(&mut self, update: &FirmwareUpdate) {
        self.stop_player();
        info!("Firmware update to {}", update.version);
        let lines = [
            "Firmware update".to_owned(),
            format!("{} to {}", APP.version, update.version),
            "Do not cut the power.".to_owned(),
        ];
        if let Some(screen) = &mut self.screen
            && let Err(cause) = screen.show_lines("minicube", &lines)
        {
            self.display_error = Some(format!("{cause:#}"));
        }
        // The display shows the text, not the image.
        self.visible = None;
        let version = update.version.clone();
        let check_header = move |header: &[u8]| -> Result<()> {
            let image_version = firmware::image_version(header).map_err(anyhow::Error::msg)?;
            anyhow::ensure!(
                image_version == version,
                "the image has the version {image_version}, the server gives {version}"
            );
            Ok(())
        };
        let checks = ota::Checks {
            header_bytes: firmware::HEADER_BYTES,
            check_header: &check_header,
            sha256: update.sha256,
        };
        let start = Instant::now();
        match self.client.install_firmware(update, &checks) {
            Ok((label, origin)) => {
                let text = format!(
                    "{}: written to {label} in {} s (size from {origin}), restart",
                    update.version,
                    start.elapsed().as_secs()
                );
                info!("Firmware update {text}");
                self.update_result = Some(text);
                if let Some(screen) = &mut self.screen {
                    let lines = ["Firmware update".to_owned(), "Restart...".to_owned()];
                    let _ = screen.show_lines("minicube", &lines);
                }
                system::request_restart();
            }
            Err(cause) => {
                let text = format!("{}: {cause:#}", update.version);
                warn!("Firmware update {text}");
                self.failed_update = Some((update.version.clone(), Instant::now()));
                // The other partition can contain a part of the new
                // image: its version changes, or it has no version.
                self.other_version = other_app_version();
                self.log_error(format!("firmware update {text}"));
                self.update_result = Some(text);
            }
        }
    }

    /// Downloads a GIF file into the cache. The cache keeps the file on
    /// the display.
    fn fetch_animation(&mut self, image: &ImageRef) -> Result<(), ImageError> {
        let Some(cache) = self.cache.as_mut().filter(|cache| cache.is_usable()) else {
            self.client.mark_refused(image);
            return Err(ImageError::Format(anyhow::anyhow!(
                "the device has no cache for a GIF file"
            )));
        };
        let keep = self.client.current.as_ref().and_then(ImageRef::cache_key);
        self.client.fetch_animation(cache, image, keep.as_deref())
    }

    /// Starts the player of a GIF file of the cache. The first frame
    /// comes at the next tick.
    fn start_player(&mut self, image: &ImageRef) {
        let now = Instant::now();
        if now < self.next_player_attempt || self.visible != Some(ScreenKind::Server) {
            return;
        }
        let (Some(cache), Some(key)) = (self.cache.as_mut(), image.cache_key()) else {
            return;
        };
        if !cache.contains(&key) {
            // The cache removed the file: download it again.
            self.client.mark_pending(image);
            self.next_image = now;
            return;
        }
        if let Err(cause) = animation::ensure_memory(PLAYER_RESERVE) {
            self.next_player_attempt = now + PLAYER_RETRY;
            let text = format!("GIF player: {cause:#}");
            warn!("{text}");
            self.log_error(text.clone());
            self.last_error = Some(text);
            return;
        }
        match Player::start(cache, &key) {
            Ok(player) => self.player = Some(player),
            Err(error) => self.player_error(image, error),
        }
    }

    fn stop_player(&mut self) {
        if let Some(player) = self.player.take() {
            info!(
                "GIF {}: stop after {} frames and {} loops",
                player.key, player.frames_shown, player.loops
            );
        }
    }

    /// An error of the player. A format error refuses the image, and
    /// removes its file from the cache. Another error stops the player
    /// for some time.
    fn player_error(&mut self, image: &ImageRef, error: AnimationError) {
        self.player = None;
        let text = error.to_string();
        warn!("GIF {}: {text}", image.name);
        match error {
            AnimationError::Format(_) => {
                if let (Some(cache), Some(key)) = (self.cache.as_mut(), image.cache_key()) {
                    cache.remove(&key);
                }
                self.client.mark_refused(image);
                self.show_refused_message();
            }
            AnimationError::Read(_) => {
                self.next_player_attempt = Instant::now() + PLAYER_RETRY;
            }
        }
        self.log_error(format!("GIF {}: {text}", image.name));
        self.last_error = Some(text);
    }

    fn show_refused_message(&mut self) {
        self.server_message = vec![
            "The device cannot".to_owned(),
            "show the image of".to_owned(),
            "the server. See".to_owned(),
            "GET / of the device.".to_owned(),
        ];
        if self.client.current.is_none() && self.visible == Some(ScreenKind::Server) {
            self.draw_server_message();
        }
    }

    /// Draws the next frame of the GIF file on the display. Starts the
    /// player for a new GIF file, and again after a request.
    fn tick_animation(&mut self) {
        if self.visible != Some(ScreenKind::Server) {
            self.stop_player();
            return;
        }
        let Some(image) = self.animation_image() else {
            self.stop_player();
            return;
        };
        let key = image.cache_key();
        if self.player.as_ref().map(|player| &player.key) != key.as_ref() {
            // The player stops for each request: the file starts again
            // at its first frame.
            self.stop_player();
            self.start_player(&image);
        }
        let (Some(player), Some(cache), Some(screen)) = (
            self.player.as_mut(),
            self.cache.as_mut(),
            self.screen.as_mut(),
        ) else {
            return;
        };
        if Instant::now() < player.next_frame {
            return;
        }
        let loops = player.loops;
        match player.draw_next(cache, screen, &mut self.client.strip) {
            Ok(()) => {
                let is_first_frame = player.frames_shown == 1;
                let last_loop = (player.loops != loops)
                    .then_some(player.last_loop)
                    .flatten();
                if is_first_frame && self.client.current.as_ref() != Some(&image) {
                    self.client.mark_shown(&image);
                }
                if let Some(speed) = last_loop {
                    self.record_loop(&image, speed);
                }
                let heap = Heap::internal();
                let minimum = self.heap_animation.get_or_insert(HeapMinimum {
                    free: heap.free,
                    largest_block: heap.largest_block,
                });
                minimum.free = minimum.free.min(heap.free);
                minimum.largest_block = minimum.largest_block.min(heap.largest_block);
            }
            Err(error) => self.player_error(&image, error),
        }
    }

    /// The GIF file for the server screen: the pending GIF file when the
    /// cache has it, else the current GIF file. A pending GIF file
    /// without a complete download does not stop the current GIF file.
    fn animation_image(&self) -> Option<ImageRef> {
        if let Some(pending) = &self.client.pending {
            match pending.kind {
                ImageKind::Gif { .. } if self.is_cached(pending) => return Some(pending.clone()),
                ImageKind::Gif { .. } => {}
                // A PNG image replaces the GIF file.
                ImageKind::Png => return None,
            }
        }
        self.client
            .current
            .as_ref()
            .filter(|current| matches!(current.kind, ImageKind::Gif { .. }))
            .cloned()
    }

    /// True if `image` is a GIF file of the cache.
    fn is_cached(&self, image: &ImageRef) -> bool {
        image
            .cache_key()
            .zip(self.cache.as_ref())
            .is_some_and(|(key, cache)| cache.contains(&key))
    }

    /// Records the speed of a complete loop: for the header
    /// `Animation-Stats`, and one time for each file in `/api/log`.
    fn record_loop(&mut self, image: &ImageRef, speed: LoopSpeed) {
        info!("GIF {}: {}", image.name, speed.text());
        self.last_animation = Some((image.name.clone(), speed));
        if self.logged_animation.as_deref() != Some(image.name.as_str()) {
            self.logged_animation = Some(image.name.clone());
            self.log("info", format!("GIF {}: {}", image.name, speed.text()));
        }
    }

    fn clear_cache(&mut self) {
        self.stop_player();
        let Some(cache) = self.cache.as_mut() else {
            self.settings_result = Some("cache: not mounted".to_owned());
            return;
        };
        let count = cache.clear();
        if let Some(image) = self.client.current.clone()
            && matches!(image.kind, ImageKind::Gif { .. })
        {
            self.client.mark_pending(&image);
            self.next_image = Instant::now();
        }
        info!("Cache: {count} files removed");
    }

    fn draw_server_message(&mut self) {
        let lines = self.server_message.clone();
        if let Some(screen) = &mut self.screen
            && let Err(cause) = screen.show_lines("minicube", &lines)
        {
            error!("Display: {cause:#}");
            self.display_error = Some(format!("{cause:#}"));
        }
    }

    fn tick_client(&mut self) {
        if !self.client_running {
            return;
        }
        let now = Instant::now();
        if now >= self.next_display {
            self.do_display(true);
        } else if self.visible == Some(ScreenKind::Server)
            && now >= self.next_image
            && let Some(image) = self.client.pending.clone()
            // The player starts a GIF file of the cache (`tick_animation`).
            && !self.is_cached(&image)
        {
            self.do_image(&image);
        }
    }

    /// The screen that must be visible now.
    fn wanted_screen(&self) -> ScreenKind {
        if self.setup_access_point.is_some()
            || self
                .status_until
                .is_some_and(|until| Instant::now() < until)
        {
            return ScreenKind::Status;
        }
        match self.selected {
            ScreenKind::Server if self.client.health.is_offline() => ScreenKind::Clock,
            other => other,
        }
    }

    fn tick_screen(&mut self) {
        if self
            .status_until
            .is_some_and(|until| Instant::now() >= until)
        {
            self.status_until = None;
        }
        let wanted = self.wanted_screen();
        if self.visible == Some(wanted) {
            return;
        }
        self.visible = Some(wanted);
        let result = match wanted {
            ScreenKind::Clock => {
                let view = self.clock_view();
                self.screen
                    .as_mut()
                    .map_or(Ok(()), |screen| screen.show_clock(&view, true))
            }
            ScreenKind::Status => {
                let lines = self.status_lines();
                self.screen
                    .as_mut()
                    .map_or(Ok(()), |screen| screen.show_lines("minicube", &lines))
            }
            ScreenKind::Server => {
                let image = self.client.pending.clone().or(self.client.current.clone());
                let is_cached_animation = self.animation_image().is_some();
                match image {
                    // The player shows the GIF file from the cache.
                    // The text stays if the player cannot start.
                    Some(_) if is_cached_animation => {
                        let lines = ["Loading the".to_owned(), "server image".to_owned()];
                        self.screen
                            .as_mut()
                            .map_or(Ok(()), |screen| screen.show_lines("minicube", &lines))
                    }
                    // The display does not keep the image of another
                    // screen: the client downloads it again.
                    Some(image) if self.client_running => {
                        self.client.current = None;
                        self.client.pending = Some(image.clone());
                        self.next_image = Instant::now();
                        // The previous screen must not stay during the
                        // download.
                        let lines = ["Loading the".to_owned(), "server image".to_owned()];
                        self.screen
                            .as_mut()
                            .map_or(Ok(()), |screen| screen.show_lines("minicube", &lines))
                    }
                    _ => {
                        let lines = self.server_message.clone();
                        self.screen
                            .as_mut()
                            .map_or(Ok(()), |screen| screen.show_lines("minicube", &lines))
                    }
                }
            }
        };
        if let Err(cause) = result {
            error!("Display: {cause:#}");
            self.display_error = Some(format!("{cause:#}"));
        }
    }

    fn clock_view(&self) -> ClockView {
        let time = clock::local_time();
        let status = if !matches!(self.network.link(), Link::Station(_)) {
            "No Wi-Fi"
        } else if self.client.health.is_offline() {
            "Server offline"
        } else {
            ""
        };
        ClockView {
            digits: time.map(|time| time.digits()),
            date: time.map(|time| time.date_text()).unwrap_or_default(),
            status: status.to_owned(),
        }
    }

    fn status_lines(&self) -> Vec<String> {
        let mut lines = vec![format!("Version {}", APP.version)];
        match self.network.link() {
            Link::Station(address) => {
                lines.push(format!("Wi-Fi {}", self.settings.wifi_ssid));
                lines.push(format!("IP {address}"));
            }
            _ => lines.push("No Wi-Fi connection".to_owned()),
        }
        let host = self
            .settings
            .server_url
            .split("://")
            .nth(1)
            .unwrap_or(&self.settings.server_url);
        lines.push(host.to_owned());
        lines.push(match (&self.client.friendly_id, self.client.registered) {
            (_, Some(false)) => "Not registered".to_owned(),
            (Some(id), _) => format!("Device {id}"),
            (None, _) => "Device not set up".to_owned(),
        });
        lines.push(if self.validation.is_valid {
            "Firmware valid".to_owned()
        } else {
            "Firmware not valid".to_owned()
        });
        if let Some(access_point) = &self.setup_access_point {
            lines.push(format!("Setup {SETUP_SSID}"));
            lines.push(format!("Password {}", access_point.password));
            let address = self
                .network
                .setup_access_point()
                .map_or_else(|| "192.168.71.1".to_owned(), |address| address.to_string());
            lines.push(format!("http://{address}/setup"));
        }
        lines
    }

    fn tick_minute(&mut self) {
        let minute = clock::local_time().map(|time| time.minutes());
        if self.last_minute == Some(minute) {
            return;
        }
        self.last_minute = Some(minute);
        self.set_backlight_level(minute);
        if self.visible == Some(ScreenKind::Clock) {
            let view = self.clock_view();
            if let Some(screen) = &mut self.screen
                && let Err(cause) = screen.show_clock(&view, false)
            {
                self.display_error = Some(format!("{cause:#}"));
            }
        }
    }

    /// Sets the backlight level of the schedule for a time (minutes
    /// after midnight, `None` without the NTP time).
    fn set_backlight_level(&mut self, minute: Option<u16>) {
        let level = self.settings.schedule.level(minute);
        if let Some(backlight) = &mut self.backlight
            && let Err(cause) = backlight.set_level(level)
        {
            self.backlight_error = Some(format!("{cause:#}"));
        }
    }

    /// Applies the backlight setting of the server (extension
    /// `backlight`). The server sends it in each response: if it does
    /// not change, the method does not write the NVS. Else the store
    /// writes the changed keys, and the backlight gets the new level at
    /// once.
    ///
    /// The setting of the server wins. It also replaces the schedule of
    /// the shared settings and of a `/config` change that waits: their
    /// schedule can be a copy from before this response. The other
    /// settings of this change stay. A `/config` request during the
    /// request of the client comes after this method: its schedule
    /// applies until the next response.
    fn apply_server_backlight(&mut self, schedule: Schedule) {
        if let Some(settings) = state::lock(&self.shared).settings.as_mut() {
            settings.schedule = schedule;
        }
        if let Some((settings, _)) = self.pending_settings.as_mut() {
            settings.schedule = schedule;
        }
        if schedule == self.settings.schedule {
            return;
        }
        let text = trmnl::backlight_value(&schedule);
        info!("Backlight schedule of the server: {text}");
        self.settings.schedule = schedule;
        self.store.save_schedule(&schedule);
        self.settings_result = Some(format!("backlight schedule of the server: {text}"));
        let minute = clock::local_time().map(|time| time.minutes());
        self.set_backlight_level(minute);
    }

    fn tick_network(&mut self) {
        let now = Instant::now();
        if matches!(self.network.link(), Link::Station(_)) {
            // After a reconnection, the client asks the server at once.
            if self.no_station_since.take().is_some() && self.client.health.failures() > 0 {
                self.next_display = now;
                self.next_image = now;
            }
        } else if self.no_station_since.is_none() {
            self.no_station_since = Some(now);
        }
        if let Some(access_point) = &self.setup_access_point {
            if access_point.opened.elapsed() >= SETUP_OPEN_TIME && !self.settings.needs_setup() {
                self.close_setup_access_point();
            }
        } else if self
            .no_station_since
            .is_some_and(|since| since.elapsed() >= NO_STATION_TIME)
        {
            info!("No station connection: the setup access point opens");
            self.open_setup_access_point();
        }
    }

    fn open_setup_access_point(&mut self) {
        let password = random_password();
        match self.network.open_setup_access_point(SETUP_SSID, &password) {
            Ok(()) => {
                self.setup_access_point = Some(SetupAccessPoint {
                    password,
                    opened: Instant::now(),
                });
                // The status screen shows the password.
                self.visible = None;
            }
            Err(cause) => {
                error!("Setup access point: {cause:#}");
                self.last_error = Some(format!("setup access point: {cause:#}"));
            }
        }
    }

    fn close_setup_access_point(&mut self) {
        if self.setup_access_point.take().is_none() {
            return;
        }
        if let Err(cause) = self.network.close_setup_access_point() {
            error!("Setup access point: {cause:#}");
        }
        // The station tries again during 10 min before the next
        // automatic opening.
        if self.no_station_since.is_some() {
            self.no_station_since = Some(Instant::now());
        }
        self.visible = None;
    }

    fn apply_settings(&mut self, mut next: Settings) {
        // The changes come from the applied settings: the settings of
        // the endpoint can contain a change that did not apply yet.
        let changes = settings::changes(&self.settings, &next);
        // The backlight setting of the server can replace the only
        // change of the endpoint. Then the last result stays.
        if !changes.any() {
            return;
        }
        let mut results = Vec::new();
        if changes.wifi {
            let credentials = Credentials {
                ssid: next.wifi_ssid.clone(),
                password: next.wifi_password.clone(),
            };
            client::feed_watchdog();
            match self.network.change_station(&credentials) {
                Ok(address) => {
                    results.push(format!("Wi-Fi {}: connected, {address}", next.wifi_ssid));
                    self.close_setup_access_point();
                }
                Err(cause) => {
                    results.push(format!(
                        "Wi-Fi {}: {cause:#}. The previous network stays.",
                        next.wifi_ssid
                    ));
                    next.wifi_ssid.clone_from(&self.settings.wifi_ssid);
                    next.wifi_password.clone_from(&self.settings.wifi_password);
                }
            }
        }
        if changes.server {
            self.client.forget_credentials();
            self.store.clear_credentials();
            self.next_display = Instant::now();
            results.push(format!("server {}", next.server_url));
        }
        if changes.clock {
            self.clock.restart(&next.ntp_server, &next.time_zone);
            self.last_minute = None;
            results.push("clock".to_owned());
        }
        if changes.schedule {
            self.last_minute = None;
            results.push("backlight schedule".to_owned());
        }
        self.store.save_settings(&next);
        self.settings = next;
        self.settings_result = Some(results.join("; "));
        state::lock(&self.shared).settings = Some(self.settings.clone());
        self.visible = None;
    }

    fn tick_validation(&mut self) {
        let must_roll_back = boot_rules::must_roll_back(
            self.validation.at_start == State::PendingVerify,
            self.validation.is_automatic,
            self.validation.is_valid,
            self.uptime().as_secs(),
        );
        if must_roll_back && !self.rollback_attempted {
            // One attempt only: each attempt writes the NVS.
            self.rollback_attempted = true;
            let text = "no validation after 15 min: the previous firmware starts";
            error!("{text}");
            trace::fault(text);
            // This restart is not a crash.
            boot::mark_requested();
            if let Err(cause) = ota::roll_back() {
                boot::clear_requested();
                error!("Rollback: {cause:#}");
                self.last_error = Some(format!("rollback: {cause:#}"));
            }
        }
        let validation = &mut self.validation;
        if validation.is_valid
            || validation.at_start != State::PendingVerify
            || !validation.is_automatic
            || self.started.elapsed() < VALIDATION_DELAY
            || !matches!(self.network.link(), Link::Station(_))
            || self.client.successes == 0
            || self.client.shown_images == 0
            || self.client.health.failures() > 0
        {
            return;
        }
        match ota::mark_valid() {
            Ok(()) => {
                validation.is_valid = true;
                info!("Automatic validation: the application is valid");
                self.mount_cache();
            }
            Err(cause) => {
                error!("Automatic validation: {cause:#}");
                self.last_error = Some(format!("automatic validation: {cause:#}"));
            }
        }
    }

    fn tick_maintenance(&mut self) {
        if !self.is_running_traced && self.uptime() >= RUNNING_TIME {
            trace::stage(Stage::Running);
            self.is_running_traced = true;
        }
        if !self.crashes_cleared && self.uptime() >= STABLE_TIME {
            boot::clear_crashes();
            self.crashes_cleared = true;
        }
        if self.validation.is_valid && self.low_memory_cycles >= LOW_MEMORY_CYCLES {
            warn!("The largest free block stays small: restart");
            self.log_error("the largest free block stays small: restart".to_owned());
            system::request_restart();
        }
    }

    fn publish(&mut self) {
        self.last_publish = Instant::now();
        state::record_stack(&self.shared, "main");
        let link = self.network.link();
        let time = clock::local_time().map(|time| time.text());
        let setup_access_point = self.setup_access_point.as_ref().map(|access_point| {
            let address = self
                .network
                .setup_access_point()
                .map_or_else(|| "-".to_owned(), |address| address.to_string());
            format!(
                "{SETUP_SSID}, password {}, http://{address}/setup",
                access_point.password
            )
        });
        let mut status = state::lock(&self.shared);
        status.link = Some(link);
        status.setup_access_point = setup_access_point;
        status.validation = self.validation.text();
        status.crashes = boot::crashes();
        status.reset = boot::reset_text();
        status.screen = self.visible;
        status.selected_screen = Some(self.selected);
        status.backlight = self.backlight.as_ref().map(Backlight::level);
        status.display_error.clone_from(&self.display_error);
        status.backlight_error.clone_from(&self.backlight_error);
        status.store_error.clone_from(&self.store.error);
        status.time = time;
        status.client_running = self.client_running;
        status.keep_decoder = self.client.keep_decoder();
        status.friendly_id.clone_from(&self.client.friendly_id);
        status.registered = self.client.registered;
        status.last_request.clone_from(&self.last_request_text);
        status.last_error.clone_from(&self.last_error);
        status.refresh_seconds = self.client.refresh_seconds;
        status.failures = self.client.health.failures();
        status.image = self.client.current.as_ref().map(|image| image.name.clone());
        status.pending_image = self.client.pending.as_ref().map(|image| image.name.clone());
        status.ignored.clone_from(&self.client.ignored);
        status.cycles = self.client.cycles;
        status.heap_handshake = self.client.heap.request;
        status.heap_image = self.client.heap.image;
        status.heap_cycle_minimum = self.client.heap.all;
        status.uptime_seconds = self.uptime().as_secs();
        status.settings_result.clone_from(&self.settings_result);
        status.capabilities = self.capabilities();
        status.update_result.clone_from(&self.update_result);
        status.last_download.clone_from(&self.client.last_download);
        status.heap_animation = self.heap_animation;
        status.cache = match (&self.cache, &self.cache_error) {
            (Some(cache), _) => Some(cache.report()),
            (None, Some(error)) => Some(format!("not mounted: {error}")),
            (None, None) if self.validation.is_valid => Some("not mounted".to_owned()),
            (None, None) => Some("not mounted before the validation".to_owned()),
        };
        status.animation = self.player.as_ref().map(|player| {
            format!(
                "{}: {} frames, {} loops, {} frames with the disposal previous",
                player.key, player.frames_shown, player.loops, player.approximated_disposals
            )
        });
        status.last_animation = self
            .last_animation
            .as_ref()
            .map(|(name, speed)| format!("{name}: {}", speed.text()));
        if !self.store.is_open() && status.store_error.is_none() {
            status.store_error = Some("the NVS is not open".to_owned());
        }
    }
}
