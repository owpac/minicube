//! PNG decoder with a small memory: a window of 32 KiB for inflate, and
//! 2 rows of the image.
//!
//! The crate png 0.17 keeps up to 160 KiB of inflated data in one
//! block. The device has no PSRAM, and its largest free block is
//! 108 KiB. On 2026-11-20, the bench firmware stopped during its first
//! PNG test: this allocation failure is the probable cause. This
//! decoder reads the file as a stream. Thus the file also does not need
//! to be in RAM.
//!
//! Limits: no interlace. The decoder does not examine the CRC of the
//! chunks. miniz_oxide examines the Adler-32 of the zlib stream.

use std::io::Read;

use anyhow::{Context, Result, bail, ensure};
use embedded_graphics_core::pixelcolor::{Rgb565, RgbColor};
use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::inflate_flags::{
    TINFL_FLAG_HAS_MORE_INPUT, TINFL_FLAG_PARSE_ZLIB_HEADER,
};
use miniz_oxide::inflate::core::{DecompressorOxide, decompress};

use crate::memory;
use crate::panel::rgb565;

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
/// The deflate window of PNG is 32 KiB. A wrapping output buffer of
/// this size is sufficient for inflate.
const WINDOW_SIZE: usize = 32 * 1024;
const INPUT_SIZE: usize = 4096;
const MAX_PALETTE_SIZE: usize = 256 * 3;
/// Approximate memory of one decode: window, inflate state, input
/// buffer and 2 rows.
pub const MEMORY: usize = WINDOW_SIZE + 12 * 1024 + INPUT_SIZE + 2 * 1024;
/// Largest block of one decode: the window.
pub const LARGEST_BLOCK: usize = WINDOW_SIZE;

/// Fields of the `IHDR` chunk.
#[derive(Clone, Copy)]
pub struct Header {
    pub width: u16,
    pub height: u16,
    pub bit_depth: u8,
    pub color_type: u8,
}

impl Header {
    fn channels(&self) -> usize {
        match self.color_type {
            2 => 3,
            4 => 2,
            6 => 4,
            // Grayscale (0) and palette (3).
            _ => 1,
        }
    }

    fn bits_per_pixel(&self) -> usize {
        self.channels() * usize::from(self.bit_depth)
    }

    /// Bytes of one row, without the filter type byte.
    fn row_size(&self) -> usize {
        (usize::from(self.width) * self.bits_per_pixel()).div_ceil(8)
    }

    pub fn text(&self) -> String {
        let kind = match self.color_type {
            0 => "grayscale",
            2 => "RGB",
            3 => "palette",
            4 => "grayscale and alpha",
            _ => "RGBA",
        };
        format!("{kind}, {} bits", self.bit_depth)
    }
}

/// Header and colors of an image. `to_rgb565` converts a row.
pub struct Image {
    pub header: Header,
    /// Colors of the palette, or the gray levels of a grayscale image
    /// with less than 8 bits.
    colors: Vec<Rgb565>,
}

impl Image {
    /// Converts an unfiltered row to RGB565. The alpha channel stays
    /// out: the test images have no transparency.
    pub fn to_rgb565(&self, row: &[u8], pixels: &mut [Rgb565]) {
        let width = usize::from(self.header.width).min(pixels.len());
        let pixels = &mut pixels[..width];
        match (self.header.color_type, self.header.bit_depth) {
            (2, 8) => {
                for (pixel, [red, green, blue]) in pixels.iter_mut().zip(row.as_chunks::<3>().0) {
                    *pixel = rgb565(*red, *green, *blue);
                }
            }
            (6, 8) => {
                for (pixel, [red, green, blue, _]) in pixels.iter_mut().zip(row.as_chunks::<4>().0)
                {
                    *pixel = rgb565(*red, *green, *blue);
                }
            }
            (0, 8) | (4, 8) => {
                let step = self.header.channels();
                for (pixel, gray) in pixels.iter_mut().zip(row.iter().step_by(step)) {
                    *pixel = rgb565(*gray, *gray, *gray);
                }
            }
            (3, 8) => {
                for (pixel, index) in pixels.iter_mut().zip(row) {
                    *pixel = self.color(usize::from(*index));
                }
            }
            (0 | 3, depth) if depth < 8 => {
                let per_byte = 8 / usize::from(depth);
                let mask = (1u8 << depth) - 1;
                for (index, pixel) in pixels.iter_mut().enumerate() {
                    let byte = row[index / per_byte];
                    let shift = 8 - usize::from(depth) * (index % per_byte + 1);
                    *pixel = self.color(usize::from((byte >> shift) & mask));
                }
            }
            _ => {
                // 16 bits: the first byte of each sample is sufficient.
                let channels = self.header.channels();
                let samples = row.chunks_exact(2 * channels);
                for (pixel, sample) in pixels.iter_mut().zip(samples) {
                    *pixel = if channels < 3 {
                        rgb565(sample[0], sample[0], sample[0])
                    } else {
                        rgb565(sample[0], sample[2], sample[4])
                    };
                }
            }
        }
    }

    fn color(&self, index: usize) -> Rgb565 {
        self.colors.get(index).copied().unwrap_or(Rgb565::BLACK)
    }
}

/// Rows of the image: the filter of each row uses the previous row.
struct Rows {
    current: Vec<u8>,
    previous: Vec<u8>,
    filled: usize,
    index: u16,
    /// Distance in bytes to the same sample of the pixel on the left.
    step: usize,
}

impl Rows {
    fn new(header: &Header) -> Result<Self> {
        let row_size = header.row_size();
        Ok(Self {
            current: memory::buffer(row_size + 1, 0u8)?,
            previous: memory::buffer(row_size, 0u8)?,
            filled: 0,
            index: 0,
            step: header.bits_per_pixel().div_ceil(8),
        })
    }

    /// Adds inflated bytes. Gives each complete row to `on_row`.
    fn push(
        &mut self,
        mut bytes: &[u8],
        image: &Image,
        on_row: &mut impl FnMut(&Image, u16, &[u8]) -> Result<()>,
    ) -> Result<()> {
        while !bytes.is_empty() && self.index < image.header.height {
            let count = bytes.len().min(self.current.len() - self.filled);
            self.current[self.filled..self.filled + count].copy_from_slice(&bytes[..count]);
            self.filled += count;
            bytes = &bytes[count..];
            if self.filled == self.current.len() {
                let (filter, row) = self.current.split_at_mut(1);
                unfilter(filter[0], row, &self.previous, self.step)?;
                on_row(image, self.index, row)?;
                self.previous.copy_from_slice(row);
                self.index += 1;
                self.filled = 0;
            }
        }
        Ok(())
    }
}

/// Reverses the filter of one row (PNG specification, section 9).
fn unfilter(filter: u8, row: &mut [u8], previous: &[u8], step: usize) -> Result<()> {
    match filter {
        0 => {}
        1 => {
            for index in step..row.len() {
                row[index] = row[index].wrapping_add(row[index - step]);
            }
        }
        2 => {
            for (byte, above) in row.iter_mut().zip(previous) {
                *byte = byte.wrapping_add(*above);
            }
        }
        3 => {
            for index in 0..row.len() {
                let left = if index >= step { row[index - step] } else { 0 };
                let average = (u16::from(left) + u16::from(previous[index])) / 2;
                row[index] = row[index].wrapping_add(average as u8);
            }
        }
        4 => {
            for index in 0..row.len() {
                let (left, upper_left) = if index >= step {
                    (row[index - step], previous[index - step])
                } else {
                    (0, 0)
                };
                row[index] = row[index].wrapping_add(paeth(left, previous[index], upper_left));
            }
        }
        other => bail!("unknown filter type {other}"),
    }
    Ok(())
}

fn paeth(left: u8, above: u8, upper_left: u8) -> u8 {
    let estimate = i16::from(left) + i16::from(above) - i16::from(upper_left);
    let distance_left = (estimate - i16::from(left)).abs();
    let distance_above = (estimate - i16::from(above)).abs();
    let distance_upper_left = (estimate - i16::from(upper_left)).abs();
    if distance_left <= distance_above && distance_left <= distance_upper_left {
        left
    } else if distance_above <= distance_upper_left {
        above
    } else {
        upper_left
    }
}

/// State of inflate: the wrapping window keeps the last 32 KiB.
struct Inflater {
    state: Box<DecompressorOxide>,
    window: Vec<u8>,
    position: usize,
    is_done: bool,
}

impl Inflater {
    fn new() -> Result<Self> {
        Ok(Self {
            state: Box::default(),
            window: memory::buffer(WINDOW_SIZE, 0u8)?,
            position: 0,
            is_done: false,
        })
    }

    /// Inflates compressed bytes, and gives the output to `rows`.
    fn feed(
        &mut self,
        input: &[u8],
        rows: &mut Rows,
        image: &Image,
        on_row: &mut impl FnMut(&Image, u16, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut consumed_total = 0;
        while !self.is_done {
            let flags = TINFL_FLAG_PARSE_ZLIB_HEADER | TINFL_FLAG_HAS_MORE_INPUT;
            let (status, consumed, written) = decompress(
                &mut self.state,
                &input[consumed_total..],
                &mut self.window,
                self.position,
                flags,
            );
            consumed_total += consumed;
            // decompress writes to the end of the window, then the
            // next call starts at 0.
            let end = self.position + written;
            let output = self
                .window
                .get(self.position..end)
                .context("inflate wrote past the window")?;
            rows.push(output, image, on_row)?;
            self.position = end % WINDOW_SIZE;
            match status {
                TINFLStatus::Done => self.is_done = true,
                TINFLStatus::NeedsMoreInput => return Ok(()),
                TINFLStatus::HasMoreOutput => {}
                other => bail!("inflate: {other:?}"),
            }
        }
        Ok(())
    }
}

fn read_header(bytes: &[u8; 13]) -> Result<Header> {
    let width = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let height = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let (bit_depth, color_type) = (bytes[8], bytes[9]);
    let (compression, filter, interlace) = (bytes[10], bytes[11], bytes[12]);
    ensure!(
        compression == 0 && filter == 0,
        "unknown compression or filter method"
    );
    ensure!(
        interlace == 0,
        "this decoder does not support interlaced PNG images"
    );
    let is_supported = match color_type {
        0 => matches!(bit_depth, 1 | 2 | 4 | 8 | 16),
        3 => matches!(bit_depth, 1 | 2 | 4 | 8),
        2 | 4 | 6 => matches!(bit_depth, 8 | 16),
        _ => false,
    };
    ensure!(
        is_supported,
        "color type {color_type} with {bit_depth} bits is not correct"
    );
    Ok(Header {
        width: u16::try_from(width)?,
        height: u16::try_from(height)?,
        bit_depth,
        color_type,
    })
}

/// Gray levels of a grayscale image with less than 8 bits.
fn gray_levels(bit_depth: u8) -> Vec<Rgb565> {
    let maximum = (1u16 << bit_depth) - 1;
    (0..=maximum)
        .map(|level| {
            let gray = (level * 255 / maximum) as u8;
            rgb565(gray, gray, gray)
        })
        .collect()
}

fn skip(reader: &mut impl Read, mut count: usize, buffer: &mut [u8]) -> Result<()> {
    while count > 0 {
        let size = count.min(buffer.len());
        reader.read_exact(&mut buffer[..size])?;
        count -= size;
    }
    Ok(())
}

/// Decodes a PNG file from `reader`. `on_row` gets the image, the row
/// number and each unfiltered row, from top to bottom.
pub fn decode(
    mut reader: impl Read,
    mut on_row: impl FnMut(&Image, u16, &[u8]) -> Result<()>,
) -> Result<Header> {
    let mut signature = [0u8; 8];
    reader.read_exact(&mut signature)?;
    ensure!(signature == SIGNATURE, "the file is not a PNG file");
    let mut input = memory::buffer(INPUT_SIZE, 0u8)?;
    let mut image: Option<Image> = None;
    let mut rows: Option<Rows> = None;
    let mut inflater: Option<Inflater> = None;

    loop {
        let mut chunk = [0u8; 8];
        reader.read_exact(&mut chunk)?;
        let length = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as usize;
        match &chunk[4..] {
            b"IHDR" => {
                ensure!(length == 13, "the IHDR chunk has {length} bytes");
                let mut bytes = [0u8; 13];
                reader.read_exact(&mut bytes)?;
                let header = read_header(&bytes)?;
                let colors = if header.color_type == 0 && header.bit_depth < 8 {
                    gray_levels(header.bit_depth)
                } else {
                    Vec::new()
                };
                rows = Some(Rows::new(&header)?);
                inflater = Some(Inflater::new()?);
                image = Some(Image { header, colors });
            }
            b"PLTE" => {
                let image = image.as_mut().context("PLTE before IHDR")?;
                ensure!(
                    length <= MAX_PALETTE_SIZE && length.is_multiple_of(3),
                    "the PLTE chunk has {length} bytes"
                );
                let palette = &mut input[..length];
                reader.read_exact(palette)?;
                image.colors = palette
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|[red, green, blue]| rgb565(*red, *green, *blue))
                    .collect();
            }
            b"IDAT" => {
                let (Some(image), Some(rows), Some(inflater)) =
                    (image.as_ref(), rows.as_mut(), inflater.as_mut())
                else {
                    bail!("IDAT before IHDR");
                };
                let mut remaining = length;
                while remaining > 0 {
                    let size = remaining.min(INPUT_SIZE);
                    reader.read_exact(&mut input[..size])?;
                    inflater.feed(&input[..size], rows, image, &mut on_row)?;
                    remaining -= size;
                }
            }
            b"IEND" => break,
            _ => skip(&mut reader, length, &mut input)?,
        }
        // The CRC of the chunk.
        skip(&mut reader, 4, &mut input)?;
    }

    let (Some(image), Some(rows)) = (image, rows) else {
        bail!("the file has no IHDR chunk");
    };
    ensure!(
        rows.index == image.header.height,
        "the image stopped after {} rows",
        rows.index
    );
    Ok(image.header)
}
