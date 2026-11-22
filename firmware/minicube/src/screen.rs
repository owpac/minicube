//! Display: ST7789, 240 x 240 pixels, on the SPI bus.
//!
//! Settings from the test on the device (2026-11-20): horizontal
//! mirror, RGB order, no color inversion, SPI mode 3 at 40 MHz.

use std::fmt::Debug;

use anyhow::{Result, anyhow, ensure};
use embedded_graphics::mono_font::ascii::FONT_10X20;
use embedded_graphics::mono_font::{MonoTextStyle, MonoTextStyleBuilder};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics::text::{Alignment, Baseline, Text, TextStyleBuilder};
use esp_idf_svc::hal::delay::Delay;
use esp_idf_svc::hal::gpio::{AnyIOPin, Output, OutputPin, PinDriver};
use esp_idf_svc::hal::spi::config::{Config, DriverConfig, MODE_3};
use esp_idf_svc::hal::spi::{Dma, SpiAnyPins, SpiDeviceDriver, SpiDriver};
use esp_idf_svc::hal::units::Hertz;
use mipidsi::interface::SpiInterface;
use mipidsi::models::ST7789;
use mipidsi::options::{ColorInversion, ColorOrder, Orientation};
use mipidsi::{Builder, Display};
use profont::PROFONT_24_POINT;

pub const WIDTH: u16 = 240;
pub const HEIGHT: u16 = 240;
/// The image decoder sends the pixels in strips of this height.
pub const STRIP_ROWS: u16 = 16;
pub const STRIP_PIXELS: usize = WIDTH as usize * STRIP_ROWS as usize;
/// The official firmware asks for 60 MHz, which the ESP32 cannot give
/// exactly. 40 MHz is the value of the community configurations.
const SPI_FREQUENCY: Hertz = Hertz(40_000_000);
/// Size of one SPI transfer, and of the pixel buffer of mipidsi.
const BUFFER_SIZE: usize = 4096;

/// Number of characters of the text font in the display width.
pub const LINE_WIDTH: usize = 24;
pub const LINE_COUNT: usize = 9;
const LINE_HEIGHT: i32 = 22;
const TITLE_TOP: i32 = 4;
const LINES_TOP: i32 = 38;

const TITLE_COLOR: Rgb565 = Rgb565::YELLOW;
const TEXT_COLOR: Rgb565 = Rgb565::WHITE;
const DIGIT_COLOR: Rgb565 = Rgb565::new(31, 50, 12);
const DIM_COLOR: Rgb565 = Rgb565::new(16, 32, 16);

// Seven-segment digits of the clock.
const DIGIT_WIDTH: i32 = 44;
const DIGIT_HEIGHT: i32 = 84;
const SEGMENT: i32 = 10;
const DIGIT_GAP: i32 = 8;
const COLON_WIDTH: i32 = 10;
const COLON_GAP: i32 = 6;
const CLOCK_TOP: i32 = 40;
const DATE_TOP: i32 = 150;
const STATUS_TOP: i32 = 200;
/// Segments a to g of each digit, as bits 0 to 6.
const DIGIT_SEGMENTS: [u8; 10] = [
    0b011_1111, // 0: a b c d e f
    0b000_0110, // 1: b c
    0b101_1011, // 2: a b d e g
    0b100_1111, // 3: a b c d g
    0b110_0110, // 4: b c f g
    0b110_1101, // 5: a c d f g
    0b111_1101, // 6: a c d e f g
    0b000_0111, // 7: a b c
    0b111_1111, // 8: all
    0b110_1111, // 9: a b c d f g
];
/// Only the segment g: the clock has no time yet.
const NO_DIGIT_SEGMENTS: u8 = 0b100_0000;

type Spi = SpiDeviceDriver<'static, SpiDriver<'static>>;
type Pin = PinDriver<'static, Output>;
type Panel = Display<SpiInterface<'static, Spi, Pin>, ST7789, Pin>;

/// Content of the clock screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClockView {
    /// Hours and minutes, or `None` without the NTP time.
    pub digits: Option<[u8; 4]>,
    pub date: String,
    pub status: String,
}

/// What the clock screen shows now, to draw only the changes.
#[derive(Default)]
struct DrawnClock {
    segments: [Option<u8>; 4],
    date: Option<String>,
    status: Option<String>,
}

pub struct Screen {
    panel: Panel,
    clock: DrawnClock,
}

impl Screen {
    /// Starts the display and clears it.
    ///
    /// GPIO 18 and 23 are the IOMUX pins of SPI3 (VSPI). With this
    /// bus, the signals do not go through the GPIO matrix.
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
        Ok(Self {
            panel,
            clock: DrawnClock::default(),
        })
    }

    pub fn clear(&mut self) -> Result<()> {
        self.clock = DrawnClock::default();
        self.panel.clear(Rgb565::BLACK).map_err(display_error)
    }

    /// Sends the pixels of full rows, from the row `top`. The height is
    /// `pixels.len() / width`.
    pub fn draw_rows(&mut self, top: u16, width: u16, pixels: &[Rgb565]) -> Result<()> {
        self.draw_rect(0, top, width, pixels)
    }

    /// Sends the pixels of a rectangle at the column `left` and the row
    /// `top`. The height is `pixels.len() / width`.
    pub fn draw_rect(&mut self, left: u16, top: u16, width: u16, pixels: &[Rgb565]) -> Result<()> {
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
            "the rectangle {width} x {height} at the column {left} and the row {top} is not in \
             the display"
        );
        self.clock = DrawnClock::default();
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

    /// Clears the screen, then shows a title and lines of text. A line
    /// longer than `LINE_WIDTH` characters is cut.
    pub fn show_lines(&mut self, title: &str, lines: &[String]) -> Result<()> {
        self.clear()?;
        let title_style = MonoTextStyle::new(&PROFONT_24_POINT, TITLE_COLOR);
        Text::with_baseline(title, Point::new(4, TITLE_TOP), title_style, Baseline::Top)
            .draw(&mut self.panel)
            .map_err(display_error)?;
        let style = MonoTextStyle::new(&FONT_10X20, TEXT_COLOR);
        let mut position = Point::new(0, LINES_TOP);
        for line in lines.iter().take(LINE_COUNT) {
            let text: String = line.chars().take(LINE_WIDTH).collect();
            Text::with_baseline(&text, position, style, Baseline::Top)
                .draw(&mut self.panel)
                .map_err(display_error)?;
            position.y += LINE_HEIGHT;
        }
        Ok(())
    }

    /// Shows the clock screen. Draws only the parts that changed, unless
    /// `full` is true.
    pub fn show_clock(&mut self, view: &ClockView, full: bool) -> Result<()> {
        if full {
            self.clear()?;
            self.draw_colon()?;
        }
        let segments: [u8; 4] = match view.digits {
            Some(digits) => digits.map(|digit| DIGIT_SEGMENTS[usize::from(digit % 10)]),
            None => [NO_DIGIT_SEGMENTS; 4],
        };
        for (index, segments) in segments.into_iter().enumerate() {
            if self.clock.segments[index] != Some(segments) {
                self.draw_digit(digit_left(index), segments)?;
                self.clock.segments[index] = Some(segments);
            }
        }
        if self.clock.date.as_deref() != Some(view.date.as_str()) {
            self.draw_centered(&view.date, DATE_TOP, 30, &PROFONT_24_POINT, TEXT_COLOR)?;
            self.clock.date = Some(view.date.clone());
        }
        if self.clock.status.as_deref() != Some(view.status.as_str()) {
            self.draw_centered(&view.status, STATUS_TOP, 22, &FONT_10X20, DIM_COLOR)?;
            self.clock.status = Some(view.status.clone());
        }
        Ok(())
    }

    /// Erases a band of the full width, then writes a text in its
    /// center.
    fn draw_centered(
        &mut self,
        text: &str,
        top: i32,
        height: u32,
        font: &embedded_graphics::mono_font::MonoFont,
        color: Rgb565,
    ) -> Result<()> {
        fill(
            &mut self.panel,
            Rectangle::new(Point::new(0, top), Size::new(240, height)),
            Rgb565::BLACK,
        )?;
        let style = MonoTextStyleBuilder::new()
            .font(font)
            .text_color(color)
            .build();
        let text_style = TextStyleBuilder::new()
            .alignment(Alignment::Center)
            .baseline(Baseline::Top)
            .build();
        let text: String = text.chars().take(LINE_WIDTH).collect();
        Text::with_text_style(&text, Point::new(120, top), style, text_style)
            .draw(&mut self.panel)
            .map_err(display_error)?;
        Ok(())
    }

    fn draw_colon(&mut self) -> Result<()> {
        let left = digit_left(1) + DIGIT_WIDTH + COLON_GAP;
        for top in [CLOCK_TOP + 24, CLOCK_TOP + DIGIT_HEIGHT - 34] {
            let dot = Rectangle::new(
                Point::new(left, top),
                Size::new(COLON_WIDTH as u32, COLON_WIDTH as u32),
            );
            fill(&mut self.panel, dot, DIGIT_COLOR)?;
        }
        Ok(())
    }

    fn draw_digit(&mut self, left: i32, segments: u8) -> Result<()> {
        let half = DIGIT_HEIGHT / 2;
        let bar = (DIGIT_WIDTH - 2 * SEGMENT) as u32;
        let side = (half - SEGMENT - SEGMENT / 2) as u32;
        let thickness = SEGMENT as u32;
        let shapes = [
            // a, b, c, d, e, f, g
            Rectangle::new(
                Point::new(left + SEGMENT, CLOCK_TOP),
                Size::new(bar, thickness),
            ),
            Rectangle::new(
                Point::new(left + DIGIT_WIDTH - SEGMENT, CLOCK_TOP + SEGMENT),
                Size::new(thickness, side),
            ),
            Rectangle::new(
                Point::new(left + DIGIT_WIDTH - SEGMENT, CLOCK_TOP + half + SEGMENT / 2),
                Size::new(thickness, side),
            ),
            Rectangle::new(
                Point::new(left + SEGMENT, CLOCK_TOP + DIGIT_HEIGHT - SEGMENT),
                Size::new(bar, thickness),
            ),
            Rectangle::new(
                Point::new(left, CLOCK_TOP + half + SEGMENT / 2),
                Size::new(thickness, side),
            ),
            Rectangle::new(
                Point::new(left, CLOCK_TOP + SEGMENT),
                Size::new(thickness, side),
            ),
            Rectangle::new(
                Point::new(left + SEGMENT, CLOCK_TOP + half - SEGMENT / 2),
                Size::new(bar, thickness),
            ),
        ];
        for (bit, shape) in shapes.into_iter().enumerate() {
            let color = if segments & (1 << bit) != 0 {
                DIGIT_COLOR
            } else {
                Rgb565::BLACK
            };
            fill(&mut self.panel, shape, color)?;
        }
        Ok(())
    }
}

/// Left side of the digit `index` (0 to 3) of `HH:MM`.
fn digit_left(index: usize) -> i32 {
    let total = 4 * DIGIT_WIDTH + 2 * DIGIT_GAP + 2 * COLON_GAP + COLON_WIDTH;
    let start = (i32::from(WIDTH) - total) / 2;
    let index = index as i32;
    let colon = if index >= 2 {
        2 * COLON_GAP + COLON_WIDTH - DIGIT_GAP
    } else {
        0
    };
    start + index * (DIGIT_WIDTH + DIGIT_GAP) + colon
}

fn fill(panel: &mut Panel, shape: Rectangle, color: Rgb565) -> Result<()> {
    shape
        .into_styled(PrimitiveStyle::with_fill(color))
        .draw(panel)
        .map_err(display_error)
}

/// The errors of mipidsi have only a debug text.
fn display_error(error: impl Debug) -> anyhow::Error {
    anyhow!("{error:?}")
}
