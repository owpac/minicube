//! Trace of the start in the NVS: the last step of the start, and the
//! text of the last fault (panic or fatal error).
//!
//! Before the validation, a fault restarts the device, and the
//! bootloader starts the previous firmware. The device has no serial
//! access. The NVS namespace `minicube` stays after this return, thus
//! the next start of minicube shows the trace of the previous start in
//! `GET /`. An abort, a stack overflow or a watchdog reset skips the
//! panic hook: then only the step tells where the start stopped.

use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock};

use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use log::error;

const NAMESPACE: &str = "minicube";
const STAGE_KEY: &str = "boot_stage";
const FAULT_KEY: &str = "last_fault";
/// Largest text of a fault in the NVS.
const MAX_FAULT_BYTES: usize = 240;

/// Steps of the start of the normal mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage {
    Settings = 1,
    Backlight = 2,
    Display = 3,
    Network = 4,
    Clock = 5,
    HttpServer = 6,
    Touch = 7,
    Client = 8,
    Loop = 9,
    /// The main loop ran during 1 minute.
    Running = 10,
}

impl Stage {
    pub fn name(value: u8) -> &'static str {
        match value {
            1 => "settings",
            2 => "backlight",
            3 => "display",
            4 => "network",
            5 => "clock",
            6 => "HTTP server",
            7 => "touch pad",
            8 => "client",
            9 => "main loop",
            10 => "running",
            _ => "unknown",
        }
    }
}

/// Trace of the previous start, read before this start writes.
#[derive(Clone, Debug, Default)]
pub struct Previous {
    pub stage: Option<u8>,
    pub fault: Option<String>,
}

impl Previous {
    pub fn text(&self) -> String {
        let mut text = match self.stage {
            Some(stage) => format!("last step {stage} ({})", Stage::name(stage)),
            None => "no trace".to_owned(),
        };
        if let Some(fault) = &self.fault {
            let _ = write!(text, ", fault: {fault}");
        }
        text
    }
}

static NVS: OnceLock<Mutex<EspNvs<NvsDefault>>> = OnceLock::new();

/// Opens the trace, reads the trace of the previous start, clears the
/// fault, and installs the panic hook. `partition` is the default NVS
/// partition of the store.
pub fn start(partition: EspDefaultNvsPartition) -> Previous {
    let nvs = match EspNvs::new(partition, NAMESPACE, true) {
        Ok(nvs) => nvs,
        Err(cause) => {
            error!("Trace: {cause}");
            return Previous::default();
        }
    };
    let mut buffer = [0u8; MAX_FAULT_BYTES + 16];
    let previous = Previous {
        stage: nvs.get_u8(STAGE_KEY).ok().flatten(),
        fault: nvs
            .get_str(FAULT_KEY, &mut buffer)
            .ok()
            .flatten()
            .map(str::to_owned),
    };
    if previous.fault.is_some() {
        let _ = nvs.remove(FAULT_KEY);
    }
    let _ = NVS.set(Mutex::new(nvs));
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        fault(&format!("panic: {info}"));
        default_hook(info);
    }));
    previous
}

/// Writes the step that the start begins.
pub fn stage(stage: Stage) {
    let Some(nvs) = NVS.get() else {
        return;
    };
    if let Ok(nvs) = nvs.try_lock()
        && nvs.get_u8(STAGE_KEY).ok().flatten() != Some(stage as u8)
    {
        let _ = nvs.set_u8(STAGE_KEY, stage as u8);
    }
}

/// Writes the text of a fault. The function does not wait for the
/// lock: a panic can occur during a write of the trace.
pub fn fault(text: &str) {
    let Some(nvs) = NVS.get() else {
        return;
    };
    let mut end = text.len().min(MAX_FAULT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    if let Ok(nvs) = nvs.try_lock() {
        let _ = nvs.set_str(FAULT_KEY, &text[..end]);
    }
}
