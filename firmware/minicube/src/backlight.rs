//! Backlight of the display: PWM on GPIO 25.

use anyhow::Result;
use esp_idf_svc::hal::gpio::OutputPin;
use esp_idf_svc::hal::ledc::config::TimerConfig;
use esp_idf_svc::hal::ledc::{
    LedcChannel, LedcDriver, LedcTimer, LedcTimerDriver, LowSpeed, Resolution,
};
use esp_idf_svc::hal::units::Hertz;

use crate::state::BacklightSettings;

/// The test on the device (2026-11-20) confirmed the inverted polarity:
/// the backlight is on when the GPIO is low. The level 255 gives the
/// maximum light. Use `POST /backlight` to do a test of other values.
pub const DEFAULT_SETTINGS: BacklightSettings = BacklightSettings {
    level: 255,
    is_inverted: true,
};

/// PWM settings of the official firmware.
const FREQUENCY: Hertz = Hertz(5000);
const RESOLUTION: Resolution = Resolution::Bits8;

pub struct Backlight {
    channel: LedcDriver<'static>,
    /// The timer stops when its driver drops.
    _timer: LedcTimerDriver<'static, LowSpeed>,
}

impl Backlight {
    pub fn new(
        timer: impl LedcTimer<SpeedMode = LowSpeed> + 'static,
        channel: impl LedcChannel<SpeedMode = LowSpeed> + 'static,
        pin: impl OutputPin + 'static,
        settings: BacklightSettings,
    ) -> Result<Self> {
        let configuration = TimerConfig::new()
            .frequency(FREQUENCY)
            .resolution(RESOLUTION);
        let timer = LedcTimerDriver::new(timer, &configuration)?;
        let channel = LedcDriver::new(channel, &timer, pin)?;
        let mut backlight = Self {
            channel,
            _timer: timer,
        };
        backlight.apply(settings)?;
        Ok(backlight)
    }

    pub fn apply(&mut self, settings: BacklightSettings) -> Result<()> {
        let duty = duty(settings, self.channel.get_max_duty());
        self.channel.set_duty(duty)?;
        Ok(())
    }
}

/// PWM duty (time with the GPIO high) for a brightness level.
fn duty(settings: BacklightSettings, max_duty: u32) -> u32 {
    let on_duty = u32::from(settings.level) * max_duty / u32::from(u8::MAX);
    if settings.is_inverted {
        max_duty - on_duty
    } else {
        on_duty
    }
}
