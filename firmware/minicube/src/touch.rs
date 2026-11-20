//! Touch pad on GPIO 32 (touch channel T9 of the ESP32).
//!
//! The code uses the legacy touch driver of ESP-IDF. A read of this
//! driver waits for the measurement without a time limit. Thus the
//! reads are in a thread: if a read does not return, the main loop and
//! the HTTP server continue.

use std::thread;
use std::time::Duration;

use esp_idf_svc::hal::gpio::Gpio32;
use esp_idf_svc::sys::{self, EspError, esp};
use log::{error, info};

use crate::state::{self, SharedState, TouchReading};

const PAD: sys::touch_pad_t = sys::touch_pad_t_TOUCH_PAD_NUM9;
/// Number of reads for the baseline. Nobody must touch the pad then.
const BASELINE_READS: u32 = 16;
/// The raw value decreases when a finger touches the pad. A touch is a
/// filtered value that is less than this part of the baseline.
pub const THRESHOLD_PERCENT: u32 = 80;
/// The filtered value is the average of this number of last reads
/// (exponential moving average).
const FILTER_READS: u32 = 4;
const READ_INTERVAL: Duration = Duration::from_millis(50);
const STACK_SIZE: usize = 6 * 1024;

/// Starts the thread that reads the touch pad and writes the values to
/// the state.
pub fn start(_pad: Gpio32<'static>, state: SharedState) {
    let thread_state = state.clone();
    let monitor = move || {
        if let Err(error) = monitor(&thread_state) {
            error!("Touch pad: {error}");
            state::lock(&thread_state).touch_error = Some(error.to_string());
        }
    };
    let builder = thread::Builder::new().stack_size(STACK_SIZE);
    if let Err(error) = builder.spawn(monitor) {
        error!("Touch pad: {error}");
        state::lock(&state).touch_error = Some(error.to_string());
    }
}

/// Reads the touch pad until an error occurs.
fn monitor(state: &SharedState) -> Result<(), EspError> {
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
    let baseline = sum / BASELINE_READS;
    info!("Touch pad: baseline {baseline}");

    let threshold = baseline * THRESHOLD_PERCENT / 100;
    let mut filtered = baseline;
    let mut is_touched = false;
    let mut count = 0;
    loop {
        let raw = read()?;
        filtered = (filtered * (FILTER_READS - 1) + u32::from(raw)) / FILTER_READS;
        let was_touched = is_touched;
        is_touched = filtered < threshold;
        if is_touched && !was_touched {
            count += 1;
        }
        // The 2 averages of `u16` values are in the range of `u16`.
        state::lock(state).touch = Some(TouchReading {
            raw,
            filtered: filtered as u16,
            baseline: baseline as u16,
            is_touched,
            count,
        });
        thread::sleep(READ_INTERVAL);
    }
}

fn read() -> Result<u16, EspError> {
    let mut value = 0;
    // SAFETY: the pointer is valid, and the pad is configured.
    esp!(unsafe { sys::touch_pad_read(PAD, &mut value) })?;
    Ok(value)
}
