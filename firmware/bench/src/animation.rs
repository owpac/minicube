//! Animations: frames for each second of a GIF file and of an MJPEG
//! file (JPEG images one after the other, as `ffmpeg -f mjpeg` writes
//! them).
//!
//! Each test has 2 sources:
//!
//! - `memory`: the test downloads the file into RAM, then measures the
//!   decoder alone and the decoder with the display.
//! - `stream`: the test decodes the file while it downloads it, and
//!   shows each frame. It measures the full path: network, decoder and
//!   display.

use std::fmt::Write as _;
use std::io::{Cursor, Read};
use std::ops::Range;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use embedded_graphics_core::pixelcolor::{Rgb565, RgbColor};

use crate::download::{self, Download, Stream};
use crate::memory::{self, Probe};
use crate::panel::{HEIGHT, STRIP_PIXELS, STRIP_ROWS, Screen, WIDTH, rgb565};
use crate::stats::{milliseconds, rate, summary};
use crate::still::{JPEG_MEMORY, show_jpeg};
use crate::tjpgd::POOL_WORDS;
use crate::worker::{Bench, let_idle_tasks_run};

/// Size limit of an animation file in RAM.
const MAX_ANIMATION_SIZE: usize = 4 * 1024 * 1024;
/// Size limit of one MJPEG frame in the stream test.
const MAX_FRAME_SIZE: usize = 64 * 1024;
/// Limit of the number of frames in one test.
const MAX_FRAMES: usize = 2000;
/// RAM of the GIF decoder: LZW tables (24 KiB), input buffer (8 KiB),
/// strips of indexes and pixels (11.5 KiB), and a margin.
const GIF_MEMORY: usize = 56 * 1024;
/// Largest block of the GIF decoder: the LZW table of 4096 links.
const GIF_LARGEST_BLOCK: usize = 16 * 1024;
const JPEG_START: [u8; 2] = [0xFF, 0xD8];
const JPEG_END: [u8; 2] = [0xFF, 0xD9];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Memory,
    Stream,
}

/// Result of one pass on the frames of an animation.
#[derive(Default)]
struct Pass {
    frames: usize,
    /// Time of each frame, without the pauses between frames.
    frame_times: Vec<f32>,
    busy: Duration,
}

impl Pass {
    fn add(&mut self, time: Duration) -> Result<()> {
        ensure!(self.frames < MAX_FRAMES, "more than {MAX_FRAMES} frames");
        self.frames += 1;
        self.busy += time;
        self.frame_times.push(milliseconds(time));
        Ok(())
    }

    /// Frames for each second, from the sum of the frame times.
    fn line(&self, name: &str) -> String {
        format!(
            "{name}: {} frames, {:.1} frames/s; time for each frame: {}\n",
            self.frames,
            rate(self.frames, self.busy),
            summary(&self.frame_times, "ms")
        )
    }
}

/// Buffers of the GIF decoder output.
struct GifBuffers {
    indexes: Vec<u8>,
    pixels: Vec<Rgb565>,
}

impl GifBuffers {
    fn new() -> Result<Self> {
        Ok(Self {
            indexes: memory::buffer(STRIP_PIXELS, 0u8)?,
            pixels: memory::buffer(STRIP_PIXELS, Rgb565::BLACK)?,
        })
    }
}

/// Facts of a GIF file, from one pass.
#[derive(Default)]
struct GifInfo {
    width: u16,
    height: u16,
    /// Sum of the frame delays of the file, in units of 10 ms.
    delay: u32,
    partial_frames: usize,
}

/// Decodes all the frames of a GIF file. With a screen, shows each
/// frame at its position, without transparency and without disposal:
/// the test files have full frames.
fn play_gif(
    reader: impl Read,
    buffers: &mut GifBuffers,
    mut screen: Option<&mut Screen>,
    probe: &mut Probe,
    pass: &mut Pass,
    should_pause: bool,
) -> Result<GifInfo> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::Indexed);
    let mut decoder = options.read_info(reader)?;
    let mut info = GifInfo {
        width: decoder.width(),
        height: decoder.height(),
        ..GifInfo::default()
    };
    ensure!(
        info.width <= WIDTH && info.height <= HEIGHT,
        "the image is {} x {} pixels: the limit is {WIDTH} x {HEIGHT}",
        info.width,
        info.height
    );
    let global_palette = decoder.global_palette().map(<[u8]>::to_vec);
    probe.sample();

    loop {
        let start = Instant::now();
        let Some(frame) = decoder.next_frame_info()? else {
            break;
        };
        let (left, top, width, height) = (frame.left, frame.top, frame.width, frame.height);
        ensure!(
            !frame.interlaced,
            "this test does not support interlaced GIF frames"
        );
        ensure!(
            u32::from(left) + u32::from(width) <= u32::from(WIDTH)
                && u32::from(top) + u32::from(height) <= u32::from(HEIGHT),
            "a frame is out of the display"
        );
        info.delay += u32::from(frame.delay);
        if width != info.width || height != info.height {
            info.partial_frames += 1;
        }
        let palette = frame
            .palette
            .as_deref()
            .or(global_palette.as_deref())
            .context("a frame has no palette")?;
        let mut colors = [Rgb565::BLACK; 256];
        for (color, [red, green, blue]) in colors.iter_mut().zip(palette.as_chunks::<3>().0) {
            *color = rgb565(*red, *green, *blue);
        }

        let mut row = 0;
        while row < height {
            let rows = STRIP_ROWS.min(height - row);
            let count = usize::from(width) * usize::from(rows);
            let indexes = &mut buffers.indexes[..count];
            if !decoder.fill_buffer(indexes)? {
                bail!("a frame stopped before its last row");
            }
            if let Some(screen) = screen.as_deref_mut() {
                let pixels = &mut buffers.pixels[..count];
                for (pixel, index) in pixels.iter_mut().zip(indexes.iter()) {
                    *pixel = colors[usize::from(*index)];
                }
                screen.draw(left, top + row, width, pixels)?;
            }
            row += rows;
        }
        pass.add(start.elapsed())?;
        probe.sample();
        if should_pause {
            let_idle_tasks_run();
        }
    }
    ensure!(pass.frames > 0, "the file has no frame");
    Ok(info)
}

fn gif_info_line(info: &GifInfo, frames: usize) -> String {
    let delay_seconds = info.delay as f32 / 100.0;
    format!(
        "Image: {} x {} pixels, {frames} frames ({} partial), delays of the file {delay_seconds:.2} s \
         ({:.1} frames/s)\n",
        info.width,
        info.height,
        info.partial_frames,
        if delay_seconds > 0.0 {
            frames as f32 / delay_seconds
        } else {
            0.0
        }
    )
}

/// `GET /bench/gif`: frames for each second of a GIF file.
pub fn gif(bench: &mut Bench, url: &str, source: Source, loops: usize) -> Result<String> {
    let mut probe = Probe::start();
    let mut buffers = GifBuffers::new()?;
    let mut text = String::from("Test: GIF (crate gif 0.13, indexed output)\n");
    let _ = writeln!(text, "URL: {url}");
    match source {
        Source::Memory => {
            let download = download::to_memory(url, MAX_ANIMATION_SIZE, GIF_MEMORY, &mut probe)?;
            memory::ensure_free(GIF_MEMORY, GIF_LARGEST_BLOCK)?;
            text.push_str("Source: memory\n");
            text.push_str(&download.line());
            let mut decode = Pass::default();
            let mut info = GifInfo::default();
            for _ in 0..loops {
                info = play_gif(
                    Cursor::new(&download.data),
                    &mut buffers,
                    None,
                    &mut probe,
                    &mut decode,
                    true,
                )?;
            }
            let screen = bench.screen()?;
            screen.clear()?;
            let mut show = Pass::default();
            for _ in 0..loops {
                play_gif(
                    Cursor::new(&download.data),
                    &mut buffers,
                    Some(&mut *screen),
                    &mut probe,
                    &mut show,
                    true,
                )?;
            }
            text.push_str(&gif_info_line(&info, decode.frames / loops));
            text.push_str(&decode.line("Decode only"));
            text.push_str(&show.line("Decode and display"));
        }
        Source::Stream => {
            memory::ensure_free(GIF_MEMORY, GIF_LARGEST_BLOCK)?;
            let screen = bench.screen()?;
            screen.clear()?;
            let start = Instant::now();
            let mut stream = Stream::new(download::get(url)?);
            let mut show = Pass::default();
            let info = play_gif(
                &mut stream,
                &mut buffers,
                Some(screen),
                &mut probe,
                &mut show,
                false,
            )?;
            let total = start.elapsed();
            text.push_str("Source: stream (decode during the download)\n");
            text.push_str(&gif_info_line(&info, show.frames));
            // The decoder reads the network during the frames.
            text.push_str(&stream_lines(
                &stream,
                &show,
                total,
                "Frames (decode, display, network)",
            ));
        }
    }
    text.push_str(&probe.report());
    Ok(text)
}

/// `frames` tells what the time of each frame contains.
fn stream_lines(stream: &Stream, show: &Pass, total: Duration, frames: &str) -> String {
    format!(
        "Bytes: {}; total time {:.0} ms, {:.1} frames/s end to end\n\
         Wait for the network: {:.0} ms in total\n{}",
        stream.bytes,
        milliseconds(total),
        rate(show.frames, total),
        milliseconds(stream.wait),
        show.line(frames)
    )
}

/// Position of the next JPEG image in `data`, from its start marker to
/// the end of its end marker. The search for the start marker starts
/// at `from`. The search for the end marker starts at `end_from` or
/// after the start marker.
fn next_jpeg(data: &[u8], from: usize, end_from: usize) -> Option<Range<usize>> {
    let start = from
        + data
            .get(from..)?
            .windows(2)
            .position(|pair| pair == JPEG_START)?;
    let end_search = end_from.max(start + 2);
    let end = end_search
        + data
            .get(end_search..)?
            .windows(2)
            .position(|pair| pair == JPEG_END)?
        + 2;
    Some(start..end)
}

fn jpeg_ranges(download: &Download) -> Result<Vec<Range<usize>>> {
    let mut ranges = Vec::new();
    let mut position = 0;
    while let Some(range) = next_jpeg(&download.data, position, position) {
        position = range.end;
        ranges.try_reserve(1)?;
        ranges.push(range);
    }
    ensure!(!ranges.is_empty(), "the file has no JPEG image");
    ensure!(ranges.len() <= MAX_FRAMES, "more than {MAX_FRAMES} frames");
    Ok(ranges)
}

/// `GET /bench/mjpeg`: frames for each second of an MJPEG file.
pub fn mjpeg(bench: &mut Bench, url: &str, source: Source, loops: usize) -> Result<String> {
    let mut probe = Probe::start();
    let mut pool = memory::buffer(POOL_WORDS, 0u32)?;
    let mut strip = memory::buffer(STRIP_PIXELS, Rgb565::BLACK)?;
    let mut text = String::from("Test: MJPEG (ROM decoder TJpgDec R0.01)\n");
    let _ = writeln!(text, "URL: {url}");
    match source {
        Source::Memory => {
            let download = download::to_memory(url, MAX_ANIMATION_SIZE, JPEG_MEMORY, &mut probe)?;
            let ranges = jpeg_ranges(&download)?;
            probe.sample();
            // A first decode checks the file before the measures.
            let info = show_jpeg(
                &download.data[ranges[0].clone()],
                &mut pool,
                &mut strip,
                None,
            )?;
            let mut decode = Pass::default();
            let mut show = Pass::default();
            for screen in [None, Some(bench.screen()?)] {
                let has_screen = screen.is_some();
                let mut screen = screen;
                if let Some(screen) = screen.as_deref_mut() {
                    screen.clear()?;
                }
                let pass = if has_screen { &mut show } else { &mut decode };
                for _ in 0..loops {
                    for range in &ranges {
                        let start = Instant::now();
                        show_jpeg(
                            &download.data[range.clone()],
                            &mut pool,
                            &mut strip,
                            screen.as_deref_mut(),
                        )?;
                        pass.add(start.elapsed())?;
                        probe.sample();
                        let_idle_tasks_run();
                    }
                }
            }
            text.push_str("Source: memory\n");
            text.push_str(&download.line());
            let _ = writeln!(
                text,
                "Image: {} x {} pixels, MCU {} x {}, {} frames, {} bytes for each frame on average",
                info.width,
                info.height,
                info.mcu_width,
                info.mcu_height,
                ranges.len(),
                download.data.len() / ranges.len()
            );
            text.push_str(&decode.line("Decode only"));
            text.push_str(&show.line("Decode and display"));
        }
        Source::Stream => {
            let mut frame = memory::buffer(MAX_FRAME_SIZE, 0u8)?;
            // The frame buffer is in RAM now: keep the reserve for Wi-Fi.
            memory::ensure_free(0, 0)?;
            let screen = bench.screen()?;
            screen.clear()?;
            probe.sample();
            let start = Instant::now();
            let mut stream = Stream::new(download::get(url)?);
            let mut show = Pass::default();
            let mut filled = 0;
            let mut scan_from = 0;
            loop {
                let frame_start = Instant::now();
                if let Some(range) = next_jpeg(&frame[..filled], 0, scan_from) {
                    show_jpeg(
                        &frame[range.clone()],
                        &mut pool,
                        &mut strip,
                        Some(&mut *screen),
                    )?;
                    frame.copy_within(range.end..filled, 0);
                    filled -= range.end;
                    scan_from = 0;
                    show.add(frame_start.elapsed())?;
                    probe.sample();
                    continue;
                }
                ensure!(
                    filled < frame.len(),
                    "a frame has more than {MAX_FRAME_SIZE} bytes"
                );
                // A marker can start in the last byte of a read.
                scan_from = filled.saturating_sub(1);
                let count = stream.read(&mut frame[filled..])?;
                if count == 0 {
                    break;
                }
                filled += count;
            }
            let total = start.elapsed();
            ensure!(show.frames > 0, "the stream has no JPEG image");
            stream.ensure_complete()?;
            ensure!(
                filled == 0,
                "the stream ends with {filled} bytes that are not a complete JPEG image"
            );
            text.push_str("Source: stream (decode during the download)\n");
            // The test reads the network between the frames.
            text.push_str(&stream_lines(
                &stream,
                &show,
                total,
                "Frames (decode and display)",
            ));
        }
    }
    text.push_str(&probe.report());
    Ok(text)
}
