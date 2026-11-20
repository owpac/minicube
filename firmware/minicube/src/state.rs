//! State that the main loop, the touch thread and the HTTP server share.
//!
//! The state has only plain data. The main loop owns the drivers: it
//! applies the settings that an HTTP endpoint writes here.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use minicube_device::network::Link;

use crate::{backlight, screen, touch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacklightSettings {
    /// Brightness that the user wants: 0 is off, 255 is the maximum.
    pub level: u8,
    /// True if the backlight is on when the GPIO is low.
    pub is_inverted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplaySettings {
    /// True if the controller mirrors the image horizontally.
    pub is_mirrored: bool,
    /// True if the controller inverts the colors.
    pub is_inverted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TouchReading {
    pub raw: u16,
    /// Moving average of the raw values.
    pub filtered: u16,
    /// Average of the raw values at the start, with no touch.
    pub baseline: u16,
    pub is_touched: bool,
    /// Number of touches after the start.
    pub count: u32,
}

#[derive(Clone)]
pub struct State {
    pub backlight: BacklightSettings,
    pub backlight_error: Option<String>,
    pub display: DisplaySettings,
    pub display_error: Option<String>,
    /// `None` before the first read of the touch pad.
    pub touch: Option<TouchReading>,
    pub touch_error: Option<String>,
    pub link: Link,
}

pub type SharedState = Arc<Mutex<State>>;

impl Default for State {
    fn default() -> Self {
        Self {
            backlight: backlight::DEFAULT_SETTINGS,
            backlight_error: None,
            display: screen::DEFAULT_SETTINGS,
            display_error: None,
            touch: None,
            touch_error: None,
            link: Link::Down,
        }
    }
}

/// Locks the state. A panic in another thread does not prevent the lock.
pub fn lock(state: &SharedState) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

impl State {
    /// Text that the firmware adds to the report of `GET /`.
    pub fn report(&self) -> String {
        let polarity = if self.backlight.is_inverted {
            "inverted polarity (on = low)"
        } else {
            "normal polarity (on = high)"
        };
        let touch = match self.touch {
            Some(reading) => format!(
                "raw {}, filtered {}, baseline {}, threshold {} %, touched {}, count {}",
                reading.raw,
                reading.filtered,
                reading.baseline,
                touch::THRESHOLD_PERCENT,
                if reading.is_touched { "yes" } else { "no" },
                reading.count,
            ),
            None => "no value".to_owned(),
        };
        let lines = [
            format!(
                "Display: ST7789 240 x 240, mirror {}, color inversion {}{}",
                on_off(self.display.is_mirrored),
                on_off(self.display.is_inverted),
                error_suffix(&self.display_error),
            ),
            format!(
                "Backlight: level {}, {polarity}{}",
                self.backlight.level,
                error_suffix(&self.backlight_error),
            ),
            format!("Touch pad: {touch}{}", error_suffix(&self.touch_error)),
            format!("Wi-Fi: {:?}", self.link),
        ];
        lines.join("\n") + "\n"
    }
}

fn error_suffix(error: &Option<String>) -> String {
    match error {
        Some(error) => format!(", error: {error}"),
        None => String::new(),
    }
}
