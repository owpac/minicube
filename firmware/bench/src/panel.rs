//! Display: ST7789, 240 x 240 pixels, on the SPI bus.
//!
//! The settings are a copy of `firmware/minicube/src/screen.rs`. The
//! test on the device of 2026-11-20 confirmed them. The bench does not
//! change the code of the minicube firmware.

use std::fmt::Debug;
use std::fmt::Write as _;
use std::time::Instant;

use anyhow::{Result, anyhow, ensure};
use embedded_graphics_core::draw_target::DrawTarget;
use embedded_graphics_core::pixelcolor::{Rgb565, RgbColor};
use esp_idf_svc::hal::delay::Delay;
use esp_idf_svc::hal::gpio::{AnyIOPin, Output, OutputPin, PinDriver};
use esp_idf_svc::hal::spi::config::{Config, DriverConfig, MODE_3};
use esp_idf_svc::hal::spi::{Dma, SpiAnyPins, SpiDeviceDriver, SpiDriver};
use esp_idf_svc::hal::units::Hertz;
use mipidsi::interface::SpiInterface;
use mipidsi::models::ST7789;
use mipidsi::options::{ColorInversion, ColorOrder, Orientation};
use mipidsi::{Builder, Display};

use crate::memory::Probe;
use crate::stats::{milliseconds, summary};
use crate::worker::let_idle_tasks_run;

pub const WIDTH: u16 = 240;
pub const HEIGHT: u16 = 240;
/// The decoders send the pixels to the display in strips of this
/// height. A JPEG MCU has 8 or 16 rows.
pub const STRIP_ROWS: u16 = 16;
pub const STRIP_PIXELS: usize = WIDTH as usize * STRIP_ROWS as usize;

const SPI_FREQUENCY: Hertz = Hertz(40_000_000);
/// Size of one SPI transfer, and of the pixel buffer of mipidsi.
const BUFFER_SIZE: usize = 4096;
const BITS_PER_PIXEL: u32 = 16;
/// Colors of the frames of the display test.
const COLORS: [Rgb565; 4] = [Rgb565::RED, Rgb565::GREEN, Rgb565::BLUE, Rgb565::WHITE];

type Spi = SpiDeviceDriver<'static, SpiDriver<'static>>;
type Pin = PinDriver<'static, Output>;
type Panel = Display<SpiInterface<'static, Spi, Pin>, ST7789, Pin>;

pub struct Screen {
    panel: Panel,
}

impl Screen {
    /// Starts the display, with the settings of the minicube firmware:
    /// RGB order, no color inversion, horizontal mirror.
    pub fn new(
        spi: impl SpiAnyPins + 'static,
        clock: impl OutputPin + 'static,
        data: impl OutputPin + 'static,
        chip_select: impl OutputPin + 'static,
        data_command: impl OutputPin + 'static,
        reset: impl OutputPin + 'static,
    ) -> Result<Self> {
        let bus = SpiDriver::new(
            spi,
            clock,
            data,
            None::<AnyIOPin>,
            &DriverConfig::new().dma(Dma::Auto(BUFFER_SIZE)),
        )?;
        let configuration = Config::new().baudrate(SPI_FREQUENCY).data_mode(MODE_3);
        let device = SpiDeviceDriver::new(bus, Some(chip_select), &configuration)?;
        // mipidsi borrows the buffer for the life of the display, and
        // the display stays until the device restarts.
        let buffer = Box::leak(Box::new([0u8; BUFFER_SIZE]));
        let interface = SpiInterface::new(device, PinDriver::output(data_command)?, buffer);
        let mut panel = Builder::new(ST7789, interface)
            .reset_pin(PinDriver::output(reset)?)
            .display_size(WIDTH, HEIGHT)
            .color_order(ColorOrder::Rgb)
            .invert_colors(ColorInversion::Normal)
            .orientation(Orientation::new().flip_horizontal())
            .init(&mut Delay::new_default())
            .map_err(display_error)?;
        panel.clear(Rgb565::BLACK).map_err(display_error)?;
        Ok(Self { panel })
    }

    /// Sends the pixels of a rectangle, row after row. The height of
    /// the rectangle is `pixels.len() / width`.
    pub fn draw(&mut self, left: u16, top: u16, width: u16, pixels: &[Rgb565]) -> Result<()> {
        ensure!(width > 0, "the width is 0");
        let width_pixels = usize::from(width);
        ensure!(
            pixels.len().is_multiple_of(width_pixels),
            "{} pixels do not make full rows of {width} pixels",
            pixels.len()
        );
        let height = u16::try_from(pixels.len() / width_pixels)?;
        if height == 0 {
            return Ok(());
        }
        ensure!(
            u32::from(left) + u32::from(width) <= u32::from(WIDTH)
                && u32::from(top) + u32::from(height) <= u32::from(HEIGHT),
            "the rectangle {width} x {height} at ({left}, {top}) is not in the display"
        );
        self.panel
            .set_pixels(
                left,
                top,
                left + width - 1,
                top + height - 1,
                pixels.iter().copied(),
            )
            .map_err(display_error)
    }

    pub fn clear(&mut self) -> Result<()> {
        self.panel.clear(Rgb565::BLACK).map_err(display_error)
    }
}

/// RGB565 color of an RGB888 color.
pub fn rgb565(red: u8, green: u8, blue: u8) -> Rgb565 {
    Rgb565::new(red >> 3, green >> 2, blue >> 3)
}

/// Time to send full frames from a buffer in RAM, without a decoder.
///
/// A frame is 15 strips of 240 x 16 pixels, the same path as the
/// decoders. Each frame has a different color.
pub fn measure(screen: &mut Screen, count: usize) -> Result<String> {
    let mut probe = Probe::start();
    let mut strip = Vec::new();
    strip.try_reserve_exact(STRIP_PIXELS)?;
    strip.resize(STRIP_PIXELS, Rgb565::BLACK);
    probe.sample();

    let mut times = Vec::with_capacity(count);
    for frame in 0..count {
        strip.fill(COLORS[frame % COLORS.len()]);
        let start = Instant::now();
        for strip_index in 0..HEIGHT / STRIP_ROWS {
            screen.draw(0, strip_index * STRIP_ROWS, WIDTH, &strip)?;
        }
        times.push(milliseconds(start.elapsed()));
        probe.sample();
        let_idle_tasks_run();
    }

    let pixel_bits = u32::from(WIDTH) * u32::from(HEIGHT) * BITS_PER_PIXEL;
    let floor = pixel_bits as f32 / SPI_FREQUENCY.0 as f32 * 1000.0;
    let mut text = String::from("Test: display only\n");
    let _ = writeln!(
        text,
        "Path: mipidsi set_pixels, strips of {WIDTH} x {STRIP_ROWS} pixels, \
         SPI {} MHz, transfers of {BUFFER_SIZE} bytes",
        SPI_FREQUENCY.0 / 1_000_000
    );
    let _ = writeln!(text, "Time for each frame: {}", summary(&times, "ms"));
    let _ = writeln!(text, "SPI floor for one frame: {floor:.1} ms");
    text.push_str(&probe.report());
    Ok(text)
}

/// The errors of mipidsi have only a debug text.
fn display_error(error: impl Debug) -> anyhow::Error {
    anyhow!("{error:?}")
}
