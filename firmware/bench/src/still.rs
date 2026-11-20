//! Still images: decode and display of a JPEG image and a PNG image.
//!
//! With the source `memory`, the test downloads the file into RAM
//! first. Then it measures the decoder alone, and the decoder with the
//! display. With the source `stream` (PNG only), the test decodes the
//! file during the download.

use std::fmt::Write as _;
use std::io::{Cursor, Read};
use std::time::Instant;

use anyhow::{Result, ensure};
use embedded_graphics_core::pixelcolor::{Rgb565, RgbColor};
use minicube_device::png::{self, Decoder, Header};

use crate::animation::Source;
use crate::download::{self, Stream};
use crate::memory::{self, Probe};
use crate::panel::{HEIGHT, STRIP_PIXELS, STRIP_ROWS, Screen, WIDTH, rgb565};
use crate::stats::{milliseconds, summary};
use crate::tjpgd::{self, ImageInfo, POOL_WORDS};
use crate::worker::{Bench, let_idle_tasks_run};

/// Size limit of a still image file.
const MAX_IMAGE_SIZE: usize = 512 * 1024;
/// RAM of the JPEG decoder and of its strip of pixels.
pub const JPEG_MEMORY: usize = 12 * 1024;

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

/// Decodes a PNG image, row after row. With a screen, sends the pixels
/// to the display in strips of 16 rows.
pub fn show_png(
    decoder: &mut Decoder,
    reader: impl Read,
    strip: &mut [Rgb565],
    mut screen: Option<&mut Screen>,
    probe: &mut Probe,
) -> Result<Header> {
    let mut strip_rows: u16 = 0;
    let check_size = |header: &Header| {
        let (width, height) = (header.width, header.height);
        ensure!(
            width <= WIDTH && height <= HEIGHT,
            "the image is {width} x {height} pixels: the limit is {WIDTH} x {HEIGHT}"
        );
        Ok(())
    };
    decoder.decode(reader, check_size, |image, row_index, row| {
        let Some(screen) = screen.as_deref_mut() else {
            return Ok(());
        };
        let (width, height) = (image.header.width, image.header.height);
        let stride = usize::from(width);
        let start = usize::from(strip_rows) * stride;
        image.to_rgb565(row, &mut strip[start..start + stride]);
        strip_rows += 1;
        if strip_rows == STRIP_ROWS || row_index + 1 == height {
            let top = row_index + 1 - strip_rows;
            screen.draw(0, top, width, &strip[..usize::from(strip_rows) * stride])?;
            strip_rows = 0;
            probe.sample();
        }
        Ok(())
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
    let download = download::to_memory(url, MAX_IMAGE_SIZE, JPEG_MEMORY, &mut probe)?;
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
pub fn png(bench: &mut Bench, url: &str, source: Source, count: usize) -> Result<String> {
    let mut probe = Probe::start();
    let mut strip = memory::buffer(STRIP_PIXELS, Rgb565::BLACK)?;
    let mut text = String::from("Test: PNG (stream decoder, miniz_oxide 0.8, window 32 KiB)\n");
    let _ = writeln!(text, "URL: {url}");
    match source {
        Source::Memory => {
            let download =
                download::to_memory(url, MAX_IMAGE_SIZE, png::memory(WIDTH), &mut probe)?;
            memory::ensure_free(png::memory(WIDTH), png::LARGEST_BLOCK)?;
            let mut decoder = Decoder::new(WIDTH)?;
            probe.sample();
            // A first decode checks the file before the measures.
            let header = show_png(
                &mut decoder,
                Cursor::new(&download.data),
                &mut strip,
                None,
                &mut probe,
            )?;
            let decode_times = timed(count, &mut probe, |probe| {
                show_png(
                    &mut decoder,
                    Cursor::new(&download.data),
                    &mut strip,
                    None,
                    probe,
                )
                .map(drop)
            })?;
            let screen = bench.screen()?;
            screen.clear()?;
            let show_times = timed(count, &mut probe, |probe| {
                show_png(
                    &mut decoder,
                    Cursor::new(&download.data),
                    &mut strip,
                    Some(&mut *screen),
                    probe,
                )
                .map(drop)
            })?;
            text.push_str("Source: memory\n");
            text.push_str(&download.line());
            text.push_str(&header_line(&header));
            let _ = writeln!(text, "Decode only: {}", summary(&decode_times, "ms"));
            let _ = writeln!(text, "Decode and display: {}", summary(&show_times, "ms"));
        }
        Source::Stream => {
            memory::ensure_free(png::memory(WIDTH), png::LARGEST_BLOCK)?;
            let mut decoder = Decoder::new(WIDTH)?;
            probe.sample();
            let screen = bench.screen()?;
            screen.clear()?;
            let mut totals = Vec::with_capacity(count);
            let mut waits = Vec::with_capacity(count);
            let mut work = Vec::with_capacity(count);
            let mut bytes = 0;
            let mut header = None;
            for _ in 0..count {
                let start = Instant::now();
                let mut stream = Stream::new(download::get(url)?);
                header = Some(show_png(
                    &mut decoder,
                    &mut stream,
                    &mut strip,
                    Some(&mut *screen),
                    &mut probe,
                )?);
                let total = start.elapsed();
                totals.push(milliseconds(total));
                waits.push(milliseconds(stream.wait));
                work.push(milliseconds(total.saturating_sub(stream.wait)));
                bytes = stream.bytes;
                probe.sample();
                let_idle_tasks_run();
            }
            text.push_str("Source: stream (decode during the download)\n");
            let _ = writeln!(text, "File: {bytes} bytes read");
            if let Some(header) = &header {
                text.push_str(&header_line(header));
            }
            let _ = writeln!(
                text,
                "Total (request, download, decode, display): {}",
                summary(&totals, "ms")
            );
            let _ = writeln!(text, "Wait for the network: {}", summary(&waits, "ms"));
            let _ = writeln!(
                text,
                "Decode and display (total less wait): {}",
                summary(&work, "ms")
            );
        }
    }
    text.push_str(&probe.report());
    Ok(text)
}

fn header_line(header: &Header) -> String {
    format!(
        "Image: {} x {} pixels, {}\n",
        header.width,
        header.height,
        header.text()
    )
}
