//! Touch pad on GPIO 32 (touch channel T9 of the ESP32).
//!
//! The code uses the legacy touch driver of ESP-IDF. A read of this
//! driver waits for the measurement without a time limit. Thus the
//! reads are in a thread: if a read does not return, the main loop and
//! the HTTP server continue. The thread sends the events of the decoder
//! of `minicube_logic::button` to the main loop.

use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use esp_idf_svc::hal::gpio::Gpio32;
use esp_idf_svc::sys::{self, EspError, esp};
use log::{error, info};
use minicube_logic::button::Decoder;

use crate::state::{self, Command, Shared};

const PAD: sys::touch_pad_t = sys::touch_pad_t_TOUCH_PAD_NUM9;
/// Number of reads for the baseline. Nobody must touch the pad then.
const BASELINE_READS: u32 = 16;
const READ_INTERVAL: Duration = Duration::from_millis(50);
const STACK_SIZE: usize = 6 * 1024;

/// Starts the thread that reads the touch pad.
pub fn start(_pad: Gpio32<'static>, shared: Shared, commands: Sender<Command>) {
    let thread_shared = shared.clone();
    let monitor = move || {
        if let Err(cause) = monitor(&thread_shared, &commands) {
            error!("Touch pad: {cause}");
            state::lock(&thread_shared).touch_error = Some(cause.to_string());
        }
    };
    let builder = thread::Builder::new()
        .name("touch".to_owned())
        .stack_size(STACK_SIZE);
    if let Err(cause) = builder.spawn(monitor) {
        error!("Touch pad: {cause}");
        state::lock(&shared).touch_error = Some(cause.to_string());
    }
}

/// Reads the touch pad until an error occurs.
fn monitor(shared: &Shared, commands: &Sender<Command>) -> Result<(), EspError> {
    // SAFETY: the functions have no precondition. The threshold 0
    // disables the touch interrupt.
    unsafe {
        esp!(sys::touch_pad_init())?;
        esp!(sys::touch_pad_set_voltage(
            sys::touch_high_volt_t_TOUCH_HVOLT_2V7,
            sys::touch_low_volt_t_TOUCH_LVOLT_0V5,
            sys::touch_volt_atten_t_TOUCH_HVOLT_ATTEN_1V,
        ))?;
        esp!(sys::touch_pad_config(PAD, 0))?;
    }

    let mut sum = 0;
    for _ in 0..BASELINE_READS {
        sum += u32::from(read()?);
        thread::sleep(READ_INTERVAL);
    }
    let baseline = (sum / BASELINE_READS) as u16;
    info!("Touch pad: baseline {baseline}");

    let start = Instant::now();
    let mut decoder = Decoder::new(baseline);
    loop {
        let raw = read()?;
        let now = start.elapsed().as_millis() as u64;
        if let Some(event) = decoder.update(now, raw) {
            info!("Touch pad: {event:?}");
            // The main loop stops only at a restart.
            let _ = commands.send(Command::Button(event));
        }
        state::lock(shared).touch = Some(decoder.reading());
        thread::sleep(READ_INTERVAL);
    }
}

fn read() -> Result<u16, EspError> {
    let mut value = 0;
    // SAFETY: the pointer is valid, and the pad is configured.
    esp!(unsafe { sys::touch_pad_read(PAD, &mut value) })?;
    Ok(value)
}
