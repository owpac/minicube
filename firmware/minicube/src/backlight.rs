//! Backlight of the display: PWM on GPIO 25.
//!
//! The test on the device (2026-11-20) confirmed the inverted polarity:
//! the backlight is on when the GPIO is low. The level 255 gives the
//! maximum light.

use anyhow::Result;
use esp_idf_svc::hal::gpio::OutputPin;
use esp_idf_svc::hal::ledc::config::TimerConfig;
use esp_idf_svc::hal::ledc::{
    LedcChannel, LedcDriver, LedcTimer, LedcTimerDriver, LowSpeed, Resolution,
};
use esp_idf_svc::hal::units::Hertz;

/// PWM settings of the backlight (docs/hardware.md).
const FREQUENCY: Hertz = Hertz(5000);
const RESOLUTION: Resolution = Resolution::Bits8;

pub struct Backlight {
    channel: LedcDriver<'static>,
    /// The timer stops when its driver drops.
    _timer: LedcTimerDriver<'static, LowSpeed>,
    level: u8,
}

impl Backlight {
    pub fn new(
        timer: impl LedcTimer<SpeedMode = LowSpeed> + 'static,
        channel: impl LedcChannel<SpeedMode = LowSpeed> + 'static,
        pin: impl OutputPin + 'static,
        level: u8,
    ) -> Result<Self> {
        let configuration = TimerConfig::new()
            .frequency(FREQUENCY)
            .resolution(RESOLUTION);
        let timer = LedcTimerDriver::new(timer, &configuration)?;
        let channel = LedcDriver::new(channel, &timer, pin)?;
        let mut backlight = Self {
            channel,
            _timer: timer,
            level,
        };
        backlight.write(level)?;
        Ok(backlight)
    }

    pub fn level(&self) -> u8 {
        self.level
    }

    /// Sets the brightness: 0 is off, 255 is the maximum.
    pub fn set_level(&mut self, level: u8) -> Result<()> {
        if level != self.level {
            self.write(level)?;
            self.level = level;
        }
        Ok(())
    }

    fn write(&mut self, level: u8) -> Result<()> {
        let max_duty = self.channel.get_max_duty();
        let on_duty = u32::from(level) * max_duty / u32::from(u8::MAX);
        // Inverted polarity: the duty is the time with the GPIO high.
        self.channel.set_duty(max_duty - on_duty)?;
        Ok(())
    }
}
