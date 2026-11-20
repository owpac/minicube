//! Display: ST7789, 240 x 240 pixels, on the SPI bus.

use std::fmt::Debug;

use anyhow::{Result, anyhow};
use embedded_graphics::mono_font::ascii::FONT_10X20;
use embedded_graphics::mono_font::{MonoTextStyle, MonoTextStyleBuilder};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics::text::{Baseline, Text};
use esp_idf_svc::hal::delay::Delay;
use esp_idf_svc::hal::gpio::{AnyIOPin, Output, OutputPin, PinDriver};
use esp_idf_svc::hal::spi::config::{Config, DriverConfig, MODE_3};
use esp_idf_svc::hal::spi::{Dma, SpiAnyPins, SpiDeviceDriver, SpiDriver};
use esp_idf_svc::hal::units::Hertz;
use minicube_device::network::{ACCESS_POINT_SSID, Link};
use minicube_device::system::App;
use mipidsi::dcs::{InterfaceExt, SetInvertMode};
use mipidsi::interface::SpiInterface;
use mipidsi::models::ST7789;
use mipidsi::options::{ColorInversion, ColorOrder, Orientation};
use mipidsi::{Builder, Display};
use profont::PROFONT_24_POINT;

use crate::state::{DisplaySettings, State, on_off};

/// Settings from the test on the device (2026-11-20). The text is
/// correct with the horizontal mirror. With the BGR order and the color
/// inversion, the colors were negative, and red and blue were swapped.
/// Thus the mipidsi driver needs the RGB order without the inversion.
/// Use `POST /display` to do a test without a new image.
pub const DEFAULT_SETTINGS: DisplaySettings = DisplaySettings {
    is_mirrored: true,
    is_inverted: false,
};
const COLOR_ORDER: ColorOrder = ColorOrder::Rgb;

const WIDTH: u16 = 240;
const HEIGHT: u16 = 240;
/// The official firmware asks for 60 MHz, which the ESP32 cannot give
/// exactly. 40 MHz is the value of the community configurations.
const SPI_FREQUENCY: Hertz = Hertz(40_000_000);
/// Size of one SPI transfer, and of the pixel buffer of mipidsi.
const BUFFER_SIZE: usize = 4096;

pub const LINE_COUNT: usize = 7;
/// Number of characters of the text font in the display width.
const LINE_WIDTH: usize = 24;
const LINE_HEIGHT: i32 = 22;
const TITLE_POSITION: Point = Point::new(4, 2);
const LINES_TOP: i32 = 40;
/// The 3 rectangles show if the color order and the inversion are
/// correct.
const SWATCHES: [(&str, Rgb565); 3] = [
    ("R", Rgb565::RED),
    ("G", Rgb565::GREEN),
    ("B", Rgb565::BLUE),
];
const SWATCH_TOP: i32 = 202;
const SWATCH_SIZE: Size = Size::new(72, 32);
const SWATCH_STEP: i32 = 80;

type Spi = SpiDeviceDriver<'static, SpiDriver<'static>>;
type Pin = PinDriver<'static, Output>;
type Panel = Display<SpiInterface<'static, Spi, Pin>, ST7789, Pin>;

pub struct Screen {
    panel: Panel,
    /// Text of each line on the display.
    drawn: [String; LINE_COUNT],
}

impl Screen {
    /// Starts the display and shows the title.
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
        settings: DisplaySettings,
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
        let panel = Builder::new(ST7789, interface)
            .reset_pin(PinDriver::output(reset)?)
            .display_size(WIDTH, HEIGHT)
            .color_order(COLOR_ORDER)
            .invert_colors(inversion(settings))
            .orientation(orientation(settings))
            .init(&mut Delay::new_default())
            .map_err(display_error)?;
        let mut screen = Self {
            panel,
            drawn: Default::default(),
        };
        screen.draw_background()?;
        Ok(screen)
    }

    /// Changes the mirror and the color inversion, then draws all the
    /// screen again.
    pub fn apply(&mut self, settings: DisplaySettings) -> Result<()> {
        self.panel
            .set_orientation(orientation(settings))
            .map_err(display_error)?;
        // SAFETY: mipidsi keeps no state for the color inversion.
        unsafe { self.panel.dcs() }
            .write_command(SetInvertMode::new(inversion(settings)))
            .map_err(display_error)?;
        self.draw_background()
    }

    /// Draws the lines that changed after the last call.
    pub fn show(&mut self, lines: &[String; LINE_COUNT]) -> Result<()> {
        let style = MonoTextStyleBuilder::new()
            .font(&FONT_10X20)
            .text_color(Rgb565::WHITE)
            .background_color(Rgb565::BLACK)
            .build();
        let mut position = Point::new(0, LINES_TOP);
        for (drawn, line) in self.drawn.iter_mut().zip(lines) {
            if drawn != line {
                // The spaces erase the end of a longer old line.
                let text = format!("{line:<LINE_WIDTH$.LINE_WIDTH$}");
                Text::with_baseline(&text, position, style, Baseline::Top)
                    .draw(&mut self.panel)
                    .map_err(display_error)?;
                drawn.clone_from(line);
            }
            position.y += LINE_HEIGHT;
        }
        Ok(())
    }

    /// Erases the screen, then draws the title and the color rectangles.
    fn draw_background(&mut self) -> Result<()> {
        self.drawn = Default::default();
        self.panel.clear(Rgb565::BLACK).map_err(display_error)?;
        let title_style = MonoTextStyle::new(&PROFONT_24_POINT, Rgb565::YELLOW);
        Text::with_baseline("minicube", TITLE_POSITION, title_style, Baseline::Top)
            .draw(&mut self.panel)
            .map_err(display_error)?;

        let label_style = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);
        let mut corner = Point::new(4, SWATCH_TOP);
        for (label, color) in SWATCHES {
            Rectangle::new(corner, SWATCH_SIZE)
                .into_styled(PrimitiveStyle::with_fill(color))
                .draw(&mut self.panel)
                .map_err(display_error)?;
            Text::with_baseline(
                label,
                corner + Point::new(31, 6),
                label_style,
                Baseline::Top,
            )
            .draw(&mut self.panel)
            .map_err(display_error)?;
            corner.x += SWATCH_STEP;
        }
        Ok(())
    }
}

/// Text of the lines for a state.
pub fn lines(app: App, state: &State) -> [String; LINE_COUNT] {
    let (network, address) = match state.link {
        Link::Station(address) => ("Wi-Fi station".to_owned(), address.to_string()),
        Link::AccessPoint(address) => (format!("AP {ACCESS_POINT_SSID}"), address.to_string()),
        Link::Down => ("Wi-Fi not connected".to_owned(), "-".to_owned()),
    };
    let (touch, touched) = match (state.touch, &state.touch_error) {
        (_, Some(_)) => ("Touch error".to_owned(), "See GET /".to_owned()),
        (Some(reading), None) => (
            format!("Touch {} base {}", reading.raw, reading.baseline),
            format!(
                "Touched {} count {}",
                if reading.is_touched { "yes" } else { "no" },
                reading.count
            ),
        ),
        (None, None) => ("Touch no value".to_owned(), String::new()),
    };
    let polarity = if state.backlight.is_inverted {
        "inverted"
    } else {
        "normal"
    };
    [
        format!("Version {}", app.version),
        network,
        format!("IP {address}"),
        touch,
        touched,
        format!("Light {} {polarity}", state.backlight.level),
        format!(
            "Mirror {} invert {}",
            on_off(state.display.is_mirrored),
            on_off(state.display.is_inverted)
        ),
    ]
}

fn orientation(settings: DisplaySettings) -> Orientation {
    if settings.is_mirrored {
        Orientation::new().flip_horizontal()
    } else {
        Orientation::new()
    }
}

fn inversion(settings: DisplaySettings) -> ColorInversion {
    if settings.is_inverted {
        ColorInversion::Inverted
    } else {
        ColorInversion::Normal
    }
}

/// The errors of mipidsi have only a debug text.
fn display_error(error: impl Debug) -> anyhow::Error {
    anyhow!("{error:?}")
}
