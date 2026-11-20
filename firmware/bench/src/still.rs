//! Still images: decode and display of a JPEG image and a PNG image.
//!
//! The test downloads the file into RAM first. Then it measures the
//! decoder alone, and the decoder with the display.

use std::fmt::Write as _;
use std::io::Cursor;
use std::time::Instant;

use anyhow::{Result, bail, ensure};
use embedded_graphics_core::pixelcolor::{Rgb565, RgbColor};

use crate::download;
use crate::memory::{self, Probe};
use crate::panel::{HEIGHT, STRIP_PIXELS, STRIP_ROWS, Screen, WIDTH, rgb565};
use crate::stats::{milliseconds, summary};
use crate::tjpgd::{self, ImageInfo, POOL_WORDS};
use crate::worker::{Bench, let_idle_tasks_run};

/// Size limit of a still image file.
const MAX_IMAGE_SIZE: usize = 512 * 1024;

/// Decodes a JPEG image from RAM. With a screen, sends the pixels to
/// the display in strips of one MCU row. Without a screen, the decoder
/// output stays in its RGB888 blocks.
pub fn show_jpeg(
    data: &[u8],
    pool: &mut [u32],
    strip: &mut [Rgb565],
    mut screen: Option<&mut Screen>,
) -> Result<ImageInfo> {
    let mut row_top = 0;
    tjpgd::decode(data, pool, |info, block| {
        let Some(screen) = screen.as_deref_mut() else {
            return Ok(());
        };
        ensure!(
            info.width <= WIDTH && info.height <= HEIGHT && info.mcu_height <= STRIP_ROWS,
            "the image is {} x {} pixels with an MCU of {} rows: the limits are \
             {WIDTH} x {HEIGHT} pixels and {STRIP_ROWS} rows",
            info.width,
            info.height,
            info.mcu_height
        );
        if block.left == 0 {
            row_top = block.top;
        }
        let stride = usize::from(info.width);
        let rows = block.rgb.chunks_exact(usize::from(block.width) * 3);
        for (row_index, row) in rows.enumerate() {
            let start =
                (usize::from(block.top - row_top) + row_index) * stride + usize::from(block.left);
            let pixels = strip
                .get_mut(start..start + usize::from(block.width))
                .ok_or_else(|| anyhow::anyhow!("a block is out of the strip"))?;
            for (pixel, [red, green, blue]) in pixels.iter_mut().zip(row.as_chunks::<3>().0) {
                *pixel = rgb565(*red, *green, *blue);
            }
        }
        // The last block of an MCU row completes the strip.
        if block.left + block.width == info.width {
            let rows = usize::from(block.top + block.height - row_top);
            screen.draw(0, row_top, info.width, &strip[..rows * stride])?;
        }
        Ok(())
    })
}

/// Size and format of a PNG image.
pub struct PngInfo {
    pub width: u16,
    pub height: u16,
    pub format: String,
}

/// Decodes a PNG image from RAM, row after row. With a screen, sends
/// the pixels to the display in strips of 16 rows. The alpha channel
/// stays out: the test images have no transparency.
pub fn show_png(
    data: &[u8],
    strip: &mut [Rgb565],
    mut screen: Option<&mut Screen>,
    probe: &mut Probe,
) -> Result<PngInfo> {
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let header = reader.info();
    let format = format!(
        "{:?}, {} bits, interlaced {}",
        header.color_type, header.bit_depth as u8, header.interlaced
    );
    let (width, height, is_interlaced) = (header.width, header.height, header.interlaced);
    ensure!(
        width <= u32::from(WIDTH) && height <= u32::from(HEIGHT),
        "the image is {width} x {height} pixels: the limit is {WIDTH} x {HEIGHT}"
    );
    ensure!(
        !is_interlaced,
        "this test does not support interlaced PNG images"
    );
    let width = u16::try_from(width)?;
    let height = u16::try_from(height)?;
    let channels = match reader.output_color_type().0 {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => bail!("the decoder did not expand the palette"),
    };
    probe.sample();

    let stride = usize::from(width);
    let mut row_index: u16 = 0;
    let mut strip_rows: u16 = 0;
    while let Some(row) = reader.next_row()? {
        if let Some(screen) = screen.as_deref_mut() {
            let start = usize::from(strip_rows) * stride;
            let pixels = &mut strip[start..start + stride];
            for (pixel, value) in pixels.iter_mut().zip(row.data().chunks_exact(channels)) {
                *pixel = if channels < 3 {
                    rgb565(value[0], value[0], value[0])
                } else {
                    rgb565(value[0], value[1], value[2])
                };
            }
            strip_rows += 1;
            if strip_rows == STRIP_ROWS || row_index + 1 == height {
                let top = row_index + 1 - strip_rows;
                screen.draw(0, top, width, &strip[..usize::from(strip_rows) * stride])?;
                strip_rows = 0;
                probe.sample();
            }
        }
        row_index += 1;
    }
    ensure!(
        row_index == height,
        "the image stopped after {row_index} rows"
    );
    Ok(PngInfo {
        width,
        height,
        format,
    })
}

/// Runs `action` `count` times, and gives the time of each run in ms.
fn timed(
    count: usize,
    probe: &mut Probe,
    mut action: impl FnMut(&mut Probe) -> Result<()>,
) -> Result<Vec<f32>> {
    let mut times = Vec::with_capacity(count);
    for _ in 0..count {
        let start = Instant::now();
        action(probe)?;
        times.push(milliseconds(start.elapsed()));
        probe.sample();
        let_idle_tasks_run();
    }
    Ok(times)
}

/// `GET /bench/jpeg`: decode and display of a JPEG image.
pub fn jpeg(bench: &mut Bench, url: &str, count: usize) -> Result<String> {
    let mut probe = Probe::start();
    let download = download::to_memory(url, MAX_IMAGE_SIZE, &mut probe)?;
    let mut pool = memory::buffer(POOL_WORDS, 0u32)?;
    let mut strip = memory::buffer(STRIP_PIXELS, Rgb565::BLACK)?;
    probe.sample();
    // A first decode checks the file before the measures.
    let info = show_jpeg(&download.data, &mut pool, &mut strip, None)?;

    let decode_times = timed(count, &mut probe, |_| {
        show_jpeg(&download.data, &mut pool, &mut strip, None).map(drop)
    })?;
    let screen = bench.screen()?;
    screen.clear()?;
    let show_times = timed(count, &mut probe, |_| {
        show_jpeg(&download.data, &mut pool, &mut strip, Some(&mut *screen)).map(drop)
    })?;

    let mut text = String::from("Test: JPEG (ROM decoder TJpgDec R0.01)\n");
    let _ = writeln!(text, "URL: {url}");
    text.push_str(&download.line());
    let _ = writeln!(
        text,
        "Image: {} x {} pixels, MCU {} x {}",
        info.width, info.height, info.mcu_width, info.mcu_height
    );
    let _ = writeln!(text, "Decode only: {}", summary(&decode_times, "ms"));
    let _ = writeln!(text, "Decode and display: {}", summary(&show_times, "ms"));
    text.push_str(&probe.report());
    Ok(text)
}

/// `GET /bench/png`: decode and display of a PNG image.
pub fn png(bench: &mut Bench, url: &str, count: usize) -> Result<String> {
    let mut probe = Probe::start();
    let download = download::to_memory(url, MAX_IMAGE_SIZE, &mut probe)?;
    let mut strip = memory::buffer(STRIP_PIXELS, Rgb565::BLACK)?;
    probe.sample();
    // A first decode checks the file before the measures.
    let info = show_png(&download.data, &mut strip, None, &mut probe)?;

    let decode_times = timed(count, &mut probe, |probe| {
        show_png(&download.data, &mut strip, None, probe).map(drop)
    })?;
    let screen = bench.screen()?;
    screen.clear()?;
    let show_times = timed(count, &mut probe, |probe| {
        show_png(&download.data, &mut strip, Some(&mut *screen), probe).map(drop)
    })?;

    let mut text = String::from("Test: PNG (crate png 0.17)\n");
    let _ = writeln!(text, "URL: {url}");
    text.push_str(&download.line());
    let _ = writeln!(
        text,
        "Image: {} x {} pixels, {}",
        info.width, info.height, info.format
    );
    let _ = writeln!(text, "Decode only: {}", summary(&decode_times, "ms"));
    let _ = writeln!(text, "Decode and display: {}", summary(&show_times, "ms"));
    text.push_str(&probe.report());
    Ok(text)
}
