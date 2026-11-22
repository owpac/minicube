//! Composition of the frames of a GIF animation.
//!
//! The firmware cannot read the pixels of the display, and the RAM
//! cannot hold a frame in RGB565 (115 KB). Thus the composition uses a
//! canvas of palette indexes: 1 byte for each pixel. The GIF files of
//! marbre have one global palette, frames that cover only the changed
//! rectangle, and a transparent index for the pixels that do not change
//! (`gifsicle -O3`).
//!
//! For each frame, [`Animation::next_frame`] writes the frame into the
//! canvas, and gives the area of the canvas that changed. The caller
//! converts the indexes of this area to colors, and sends them to the
//! display.

use std::fmt;
use std::io::Read;

use gif::{ColorOutput, DecodeOptions, Decoder, DecodingError, DisposalMethod};

/// Number of rows in each band of the canvas. Small bands keep each
/// allocation small: without PSRAM, the heap has no free block for the
/// full canvas after some hours.
pub const BAND_ROWS: u16 = 16;
/// Delay of a frame with a delay of 0 or 10 ms, as in the browsers.
const DEFAULT_DELAY_MS: u32 = 100;
/// The browsers use the default delay below this value.
const MIN_DELAY_UNITS: u16 = 2;
const DELAY_UNIT_MS: u32 = 10;
/// Characters of a file name that the header `Animation-Stats` keeps.
const NAME_CHARACTERS: &str = "-_.";

/// A rectangle of the canvas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    pub left: u16,
    pub top: u16,
    pub width: u16,
    pub height: u16,
}

impl Area {
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// The smallest area that contains the 2 areas.
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let left = self.left.min(other.left);
        let top = self.top.min(other.top);
        let right = (self.left + self.width).max(other.left + other.width);
        let bottom = (self.top + self.height).max(other.top + other.height);
        Self {
            left,
            top,
            width: right - left,
            height: bottom - top,
        }
    }
}

/// Palette indexes of all the pixels of the screen, in bands of
/// `BAND_ROWS` rows.
pub struct Canvas {
    width: u16,
    height: u16,
    bands: Vec<Vec<u8>>,
}

impl Canvas {
    /// RAM of a canvas, in bytes.
    pub const fn memory(width: u16, height: u16) -> usize {
        width as usize * height as usize
    }

    /// Allocates a canvas. Gives an error if the RAM is not sufficient.
    pub fn new(width: u16, height: u16) -> Result<Self, String> {
        let band_count = usize::from(height.div_ceil(BAND_ROWS));
        let mut bands = Vec::new();
        bands
            .try_reserve_exact(band_count)
            .map_err(|_| "not sufficient RAM for the canvas".to_owned())?;
        let mut top = 0;
        while top < height {
            let rows = BAND_ROWS.min(height - top);
            let size = usize::from(width) * usize::from(rows);
            let mut band = Vec::new();
            band.try_reserve_exact(size)
                .map_err(|_| "not sufficient RAM for the canvas".to_owned())?;
            band.resize(size, 0);
            bands.push(band);
            top += rows;
        }
        Ok(Self {
            width,
            height,
            bands,
        })
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    fn full_area(&self) -> Area {
        Area {
            left: 0,
            top: 0,
            width: self.width,
            height: self.height,
        }
    }

    /// The palette indexes of the row `y`.
    pub fn row(&self, y: u16) -> &[u8] {
        let start = usize::from(y % BAND_ROWS) * usize::from(self.width);
        &self.bands[usize::from(y / BAND_ROWS)][start..start + usize::from(self.width)]
    }

    fn row_mut(&mut self, y: u16) -> &mut [u8] {
        let start = usize::from(y % BAND_ROWS) * usize::from(self.width);
        &mut self.bands[usize::from(y / BAND_ROWS)][start..start + usize::from(self.width)]
    }

    fn fill(&mut self, area: Area, index: u8) {
        let range = usize::from(area.left)..usize::from(area.left + area.width);
        for y in area.top..area.top + area.height {
            self.row_mut(y)[range.clone()].fill(index);
        }
    }
}

/// An error of a GIF file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnimationError {
    /// The file is not a GIF file that the device can show.
    Format(String),
    /// The device cannot read the file.
    Read(String),
}

impl fmt::Display for AnimationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format(text) => write!(formatter, "GIF format: {text}"),
            Self::Read(text) => write!(formatter, "GIF read: {text}"),
        }
    }
}

impl From<DecodingError> for AnimationError {
    fn from(error: DecodingError) -> Self {
        match error {
            DecodingError::Io(error) => Self::Read(error.to_string()),
            DecodingError::Format(error) => Self::Format(error.to_string()),
        }
    }
}

fn format_error(text: &str) -> AnimationError {
    AnimationError::Format(text.to_owned())
}

/// One frame in the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The area of the canvas to send to the display.
    pub area: Area,
    /// Time from the start of this frame to the start of the next
    /// frame.
    pub delay_ms: u32,
}

/// One pass on the frames of a GIF file.
pub struct Animation<R: Read> {
    decoder: Decoder<R>,
    background: u8,
    /// Area that the next frame also changes: the full canvas for the
    /// first frame.
    pending_area: Area,
    /// Disposal method and area of the last frame.
    disposal: Option<(DisposalMethod, Area)>,
    row: Vec<u8>,
    frames: u32,
    approximated_disposals: u32,
}

impl<R: Read> Animation<R> {
    /// Reads the header of a GIF file, and clears the canvas to the
    /// background color of the file.
    ///
    /// The screen of the file must have the size of the canvas, and the
    /// file must have a global palette.
    pub fn open(reader: R, canvas: &mut Canvas) -> Result<Self, AnimationError> {
        let mut options = DecodeOptions::new();
        options.set_color_output(ColorOutput::Indexed);
        let decoder = options.read_info(reader)?;
        if decoder.width() != canvas.width() || decoder.height() != canvas.height() {
            return Err(AnimationError::Format(format!(
                "the GIF file has {} x {} pixels, the display has {} x {}",
                decoder.width(),
                decoder.height(),
                canvas.width(),
                canvas.height()
            )));
        }
        if decoder.global_palette().is_none() {
            return Err(format_error("the GIF file has no global palette"));
        }
        // The decoder ignores a background index out of the palette.
        let background = decoder
            .bg_color()
            .and_then(|index| u8::try_from(index).ok())
            .unwrap_or(0);
        let mut row = Vec::new();
        row.try_reserve_exact(usize::from(canvas.width()))
            .map_err(|_| format_error("not sufficient RAM for a row"))?;
        row.resize(usize::from(canvas.width()), 0);
        let full_area = canvas.full_area();
        canvas.fill(full_area, background);
        Ok(Self {
            decoder,
            background,
            pending_area: full_area,
            disposal: None,
            row,
            frames: 0,
            approximated_disposals: 0,
        })
    }

    /// The global palette: 3 bytes (red, green, blue) for each index.
    pub fn palette(&self) -> &[u8] {
        self.decoder.global_palette().unwrap_or(&[])
    }

    /// Number of frames of this pass.
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// Number of frames with the disposal "previous". The device
    /// cannot keep a copy of the canvas: it keeps the frame, as the
    /// disposal "keep".
    pub fn approximated_disposals(&self) -> u32 {
        self.approximated_disposals
    }

    /// Writes the next frame into the canvas. Gives `None` at the end
    /// of the file.
    pub fn next_frame(&mut self, canvas: &mut Canvas) -> Result<Option<Frame>, AnimationError> {
        let mut area = std::mem::take(&mut self.pending_area);
        if let Some((method, previous)) = self.disposal.take() {
            match method {
                DisposalMethod::Background => {
                    canvas.fill(previous, self.background);
                    area = area.union(previous);
                }
                DisposalMethod::Previous => {
                    self.approximated_disposals = self.approximated_disposals.saturating_add(1);
                }
                DisposalMethod::Any | DisposalMethod::Keep => {}
            }
        }
        let Some(frame) = self.decoder.next_frame_info()? else {
            return Ok(None);
        };
        let frame_area = Area {
            left: frame.left,
            top: frame.top,
            width: frame.width,
            height: frame.height,
        };
        let transparent = frame.transparent;
        let is_interlaced = frame.interlaced;
        let delay = frame.delay;
        let dispose = frame.dispose;
        if frame.palette.is_some() {
            return Err(format_error("a frame has a local palette"));
        }
        let is_inside = u32::from(frame_area.left) + u32::from(frame_area.width)
            <= u32::from(canvas.width())
            && u32::from(frame_area.top) + u32::from(frame_area.height)
                <= u32::from(canvas.height());
        if !is_inside {
            return Err(format_error("a frame is out of the screen"));
        }
        if !frame_area.is_empty() {
            self.draw_rows(canvas, frame_area, transparent, is_interlaced)?;
        }
        self.frames = self.frames.saturating_add(1);
        self.disposal = Some((dispose, frame_area));
        Ok(Some(Frame {
            area: area.union(frame_area),
            delay_ms: delay_ms(delay),
        }))
    }

    /// Decodes the rows of the frame into the canvas. A transparent
    /// pixel keeps the pixel of the canvas.
    fn draw_rows(
        &mut self,
        canvas: &mut Canvas,
        area: Area,
        transparent: Option<u8>,
        is_interlaced: bool,
    ) -> Result<(), AnimationError> {
        let columns = usize::from(area.left)..usize::from(area.left + area.width);
        for index in 0..area.height {
            let offset = if is_interlaced {
                interlaced_row(index, area.height)
            } else {
                index
            };
            let row = &mut self.row[..usize::from(area.width)];
            if !self.decoder.fill_buffer(row)? {
                return Err(format_error("a frame stops before its last row"));
            }
            let target = &mut canvas.row_mut(area.top + offset)[columns.clone()];
            match transparent {
                Some(transparent) => {
                    for (pixel, index) in target.iter_mut().zip(row.iter()) {
                        if *index != transparent {
                            *pixel = *index;
                        }
                    }
                }
                None => target.copy_from_slice(row),
            }
        }
        Ok(())
    }
}

/// Delay of a frame in milliseconds, from the delay of the file in
/// units of 10 ms.
pub fn delay_ms(delay: u16) -> u32 {
    if delay < MIN_DELAY_UNITS {
        DEFAULT_DELAY_MS
    } else {
        u32::from(delay) * DELAY_UNIT_MS
    }
}

/// Row of the frame for the row `index` of the file, in an interlaced
/// frame: the file gives the rows 0, 8, 16, ..., then 4, 12, ..., then
/// 2, 6, ..., then 1, 3, ...
pub fn interlaced_row(index: u16, height: u16) -> u16 {
    const PASSES: [(u16, u16); 4] = [(0, 8), (4, 8), (2, 4), (1, 2)];
    let mut remaining = index;
    for (start, step) in PASSES {
        let count = if height > start {
            (height - start).div_ceil(step)
        } else {
            0
        };
        if remaining < count {
            return start + remaining * step;
        }
        remaining -= count;
    }
    // The decoder gives `height` rows at most.
    height.saturating_sub(1)
}

/// Speed of one loop of an animation on the device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoopSpeed {
    pub frames: u32,
    /// Sum of the times to decode and to show the frames.
    pub busy_ms: u64,
    pub max_frame_ms: u32,
    /// Time from the start of the first frame to the end of the loop,
    /// with the delays.
    pub elapsed_ms: u64,
}

impl LoopSpeed {
    pub fn add_frame(&mut self, frame_ms: u32) {
        self.frames = self.frames.saturating_add(1);
        self.busy_ms = self.busy_ms.saturating_add(u64::from(frame_ms));
        self.max_frame_ms = self.max_frame_ms.max(frame_ms);
    }

    /// Average time to decode and show one frame.
    pub fn average_frame_ms(&self) -> u64 {
        if self.frames == 0 {
            return 0;
        }
        self.busy_ms / u64::from(self.frames)
    }

    /// Real frames for each second, in tenths: 124 is 12.4 frames/s.
    pub fn frames_per_second_tenths(&self) -> u64 {
        if self.elapsed_ms == 0 {
            return 0;
        }
        u64::from(self.frames) * 10_000 / self.elapsed_ms
    }

    fn frames_per_second_text(&self) -> String {
        let tenths = self.frames_per_second_tenths();
        format!("{}.{}", tenths / 10, tenths % 10)
    }

    /// Text for the report of the device.
    pub fn text(&self) -> String {
        format!(
            "{} frames, {} frames/s, {} ms for each frame ({} ms at most)",
            self.frames,
            self.frames_per_second_text(),
            self.average_frame_ms(),
            self.max_frame_ms
        )
    }
}

/// Value of the header `Animation-Stats` for the last loop of a GIF
/// file. The characters of the name other than letters, digits, `-`,
/// `_` and `.` become `_`.
pub fn stats_header(filename: &str, speed: &LoopSpeed) -> String {
    let name: String = filename
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || NAME_CHARACTERS.contains(character) {
                character
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "filename={name}; frames={}; frame_ms={}; max_frame_ms={}; fps={}",
        speed.frames,
        speed.average_frame_ms(),
        speed.max_frame_ms,
        speed.frames_per_second_text()
    )
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use gif::{Encoder, Repeat};

    use super::*;

    const SIZE: u16 = 4;
    /// 4 colors: black, red, green, blue.
    const PALETTE: [u8; 12] = [0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255];

    struct TestFrame {
        area: Area,
        pixels: Vec<u8>,
        transparent: Option<u8>,
        dispose: DisposalMethod,
        delay: u16,
        interlaced: bool,
    }

    fn full_frame(index: u8) -> TestFrame {
        TestFrame {
            area: Area {
                left: 0,
                top: 0,
                width: SIZE,
                height: SIZE,
            },
            pixels: vec![index; usize::from(SIZE) * usize::from(SIZE)],
            transparent: None,
            dispose: DisposalMethod::Keep,
            delay: 7,
            interlaced: false,
        }
    }

    fn encode(width: u16, height: u16, frames: &[TestFrame]) -> Vec<u8> {
        let mut data = Vec::new();
        {
            let mut encoder = Encoder::new(&mut data, width, height, &PALETTE).unwrap();
            encoder.set_repeat(Repeat::Infinite).unwrap();
            for test_frame in frames {
                let mut frame = gif::Frame::from_indexed_pixels(
                    test_frame.area.width,
                    test_frame.area.height,
                    test_frame.pixels.clone(),
                    test_frame.transparent,
                );
                frame.left = test_frame.area.left;
                frame.top = test_frame.area.top;
                frame.dispose = test_frame.dispose;
                frame.delay = test_frame.delay;
                frame.interlaced = test_frame.interlaced;
                encoder.write_frame(&frame).unwrap();
            }
        }
        data
    }

    fn canvas_rows(canvas: &Canvas) -> Vec<Vec<u8>> {
        (0..canvas.height())
            .map(|y| canvas.row(y).to_vec())
            .collect()
    }

    #[test]
    fn the_first_frame_changes_the_full_canvas() {
        let data = encode(SIZE, SIZE, &[full_frame(1)]);
        let mut canvas = Canvas::new(SIZE, SIZE).unwrap();
        let mut animation = Animation::open(Cursor::new(data), &mut canvas).unwrap();

        let frame = animation.next_frame(&mut canvas).unwrap().unwrap();

        assert_eq!(
            frame,
            Frame {
                area: Area {
                    left: 0,
                    top: 0,
                    width: 4,
                    height: 4
                },
                delay_ms: 70
            }
        );
        assert_eq!(canvas_rows(&canvas), vec![vec![1; 4]; 4]);
        assert_eq!(animation.next_frame(&mut canvas).unwrap(), None);
        assert_eq!(animation.frames(), 1);
        assert_eq!(animation.palette(), &PALETTE);
    }

    #[test]
    fn a_partial_frame_keeps_the_transparent_pixels() {
        let partial = TestFrame {
            area: Area {
                left: 1,
                top: 2,
                width: 2,
                height: 2,
            },
            pixels: vec![2, 3, 3, 2],
            transparent: Some(3),
            ..full_frame(0)
        };
        let data = encode(SIZE, SIZE, &[full_frame(1), partial]);
        let mut canvas = Canvas::new(SIZE, SIZE).unwrap();
        let mut animation = Animation::open(Cursor::new(data), &mut canvas).unwrap();
        animation.next_frame(&mut canvas).unwrap();

        let frame = animation.next_frame(&mut canvas).unwrap().unwrap();

        assert_eq!(
            frame.area,
            Area {
                left: 1,
                top: 2,
                width: 2,
                height: 2
            }
        );
        assert_eq!(
            canvas_rows(&canvas),
            vec![
                vec![1, 1, 1, 1],
                vec![1, 1, 1, 1],
                vec![1, 2, 1, 1],
                vec![1, 1, 2, 1],
            ]
        );
    }

    #[test]
    fn the_disposal_background_clears_the_area_before_the_next_frame() {
        let first = TestFrame {
            area: Area {
                left: 0,
                top: 0,
                width: 2,
                height: 1,
            },
            pixels: vec![2, 2],
            dispose: DisposalMethod::Background,
            ..full_frame(0)
        };
        let second = TestFrame {
            area: Area {
                left: 3,
                top: 3,
                width: 1,
                height: 1,
            },
            pixels: vec![3],
            ..full_frame(0)
        };
        let data = encode(SIZE, SIZE, &[full_frame(1), first, second]);
        let mut canvas = Canvas::new(SIZE, SIZE).unwrap();
        let mut animation = Animation::open(Cursor::new(data), &mut canvas).unwrap();
        animation.next_frame(&mut canvas).unwrap();
        animation.next_frame(&mut canvas).unwrap();

        let frame = animation.next_frame(&mut canvas).unwrap().unwrap();

        // The background index of the encoder is 0.
        assert_eq!(
            frame.area,
            Area {
                left: 0,
                top: 0,
                width: 4,
                height: 4
            }
        );
        assert_eq!(
            canvas_rows(&canvas),
            vec![
                vec![0, 0, 1, 1],
                vec![1, 1, 1, 1],
                vec![1, 1, 1, 1],
                vec![1, 1, 1, 3],
            ]
        );
    }

    #[test]
    fn the_disposal_previous_keeps_the_frame_and_counts_it() {
        let first = TestFrame {
            dispose: DisposalMethod::Previous,
            ..full_frame(2)
        };
        let data = encode(SIZE, SIZE, &[first, full_frame(1)]);
        let mut canvas = Canvas::new(SIZE, SIZE).unwrap();
        let mut animation = Animation::open(Cursor::new(data), &mut canvas).unwrap();
        animation.next_frame(&mut canvas).unwrap();

        animation.next_frame(&mut canvas).unwrap();

        assert_eq!(animation.approximated_disposals(), 1);
    }

    #[test]
    fn an_interlaced_frame_gives_its_rows_in_order() {
        let height = 10;
        // The encoder writes the rows in the order of the buffer: the
        // order of the 4 passes.
        let file_rows = [0, 8, 4, 2, 6, 1, 3, 5, 7, 9];
        let pixels: Vec<u8> = file_rows.iter().map(|row| row % 4).collect();
        let frame = TestFrame {
            area: Area {
                left: 0,
                top: 0,
                width: 1,
                height,
            },
            pixels,
            interlaced: true,
            ..full_frame(0)
        };
        let data = encode(1, height, &[frame]);
        let mut canvas = Canvas::new(1, height).unwrap();
        let mut animation = Animation::open(Cursor::new(data), &mut canvas).unwrap();

        animation.next_frame(&mut canvas).unwrap();

        let rows: Vec<u8> = (0..height).map(|y| canvas.row(y)[0]).collect();
        assert_eq!(rows, vec![0, 1, 2, 3, 0, 1, 2, 3, 0, 1]);
    }

    #[test]
    fn the_interlaced_rows_follow_the_4_passes() {
        let rows: Vec<u16> = (0..10).map(|index| interlaced_row(index, 10)).collect();

        assert_eq!(rows, vec![0, 8, 4, 2, 6, 1, 3, 5, 7, 9]);
    }

    #[test]
    fn refuses_a_file_of_another_size() {
        let data = encode(5, 4, &[]);
        let mut canvas = Canvas::new(SIZE, SIZE).unwrap();

        let result = Animation::open(Cursor::new(data), &mut canvas);

        assert!(matches!(result, Err(AnimationError::Format(_))));
    }

    #[test]
    fn refuses_a_file_that_is_not_a_gif_file() {
        let mut canvas = Canvas::new(SIZE, SIZE).unwrap();

        let result = Animation::open(Cursor::new(b"\x89PNG\r\n\x1a\n".to_vec()), &mut canvas);

        assert!(matches!(result, Err(AnimationError::Format(_))));
    }

    #[test]
    fn refuses_a_frame_with_a_local_palette() {
        let mut data = Vec::new();
        {
            let mut encoder = Encoder::new(&mut data, SIZE, SIZE, &PALETTE).unwrap();
            let mut frame = gif::Frame::from_indexed_pixels(SIZE, SIZE, vec![1; 16], None);
            frame.palette = Some(PALETTE.to_vec());
            encoder.write_frame(&frame).unwrap();
        }
        let mut canvas = Canvas::new(SIZE, SIZE).unwrap();
        let mut animation = Animation::open(Cursor::new(data), &mut canvas).unwrap();

        let result = animation.next_frame(&mut canvas);

        assert_eq!(
            result,
            Err(AnimationError::Format(
                "a frame has a local palette".to_owned()
            ))
        );
    }

    #[test]
    fn refuses_a_frame_out_of_the_screen() {
        let frame = TestFrame {
            area: Area {
                left: 3,
                top: 0,
                width: 2,
                height: 1,
            },
            pixels: vec![1, 1],
            ..full_frame(0)
        };
        let data = encode(SIZE, SIZE, &[frame]);
        let mut canvas = Canvas::new(SIZE, SIZE).unwrap();
        let mut animation = Animation::open(Cursor::new(data), &mut canvas).unwrap();

        let result = animation.next_frame(&mut canvas);

        assert_eq!(
            result,
            Err(AnimationError::Format(
                "a frame is out of the screen".to_owned()
            ))
        );
    }

    #[test]
    fn refuses_a_file_that_stops_in_a_frame() {
        let mut data = encode(SIZE, SIZE, &[full_frame(1)]);
        data.truncate(data.len() - 6);
        let mut canvas = Canvas::new(SIZE, SIZE).unwrap();
        let mut animation = Animation::open(Cursor::new(data), &mut canvas).unwrap();

        let result = animation.next_frame(&mut canvas);

        assert!(result.is_err());
    }

    #[test]
    fn a_short_delay_becomes_100_ms() {
        assert_eq!(delay_ms(0), 100);
        assert_eq!(delay_ms(1), 100);
        assert_eq!(delay_ms(2), 20);
        assert_eq!(delay_ms(7), 70);
    }

    #[test]
    fn the_canvas_uses_bands_of_16_rows() {
        let canvas = Canvas::new(240, 240).unwrap();

        assert_eq!(canvas.bands.len(), 15);
        assert!(canvas.bands.iter().all(|band| band.len() == 3840));
        assert_eq!(Canvas::memory(240, 240), 57_600);
    }

    #[test]
    fn the_union_contains_the_2_areas() {
        let first = Area {
            left: 10,
            top: 20,
            width: 5,
            height: 5,
        };
        let second = Area {
            left: 0,
            top: 22,
            width: 2,
            height: 10,
        };

        assert_eq!(
            first.union(second),
            Area {
                left: 0,
                top: 20,
                width: 15,
                height: 12
            }
        );
        assert_eq!(Area::default().union(first), first);
    }

    #[test]
    fn the_speed_gives_the_header_and_the_text() {
        let mut speed = LoopSpeed::default();
        speed.add_frame(40);
        speed.add_frame(60);
        speed.add_frame(50);
        speed.elapsed_ms = 240;

        assert_eq!(
            stats_header("video-12-ab;c=d", &speed),
            "filename=video-12-ab_c_d; frames=3; frame_ms=50; max_frame_ms=60; fps=12.5"
        );
        assert_eq!(
            speed.text(),
            "3 frames, 12.5 frames/s, 50 ms for each frame (60 ms at most)"
        );
    }
}
