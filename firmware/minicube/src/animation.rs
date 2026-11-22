//! Player of the GIF files of the cache.
//!
//! The main loop calls `Player::draw_next` when the time of the next
//! frame comes. The player decodes the frame into the canvas of palette
//! indexes, then sends the changed area to the display in strips of
//! RGB565 pixels. At the end of the file, it opens the file again: the
//! GIF files of marbre loop without end.
//!
//! The player needs approximately 105 KiB of RAM. Thus the main loop
//! stops it before each network request: the TLS connection needs this
//! RAM.

use std::fs::File;
use std::time::{Duration, Instant};

use embedded_graphics::pixelcolor::{Rgb565, RgbColor};
use minicube_device::memory;
use minicube_device::png::rgb565;
use minicube_logic::animation::{Animation, AnimationError, Canvas, LoopSpeed};

use crate::cache::Cache;
use crate::screen::{HEIGHT, STRIP_ROWS, Screen, WIDTH};

/// RAM of the GIF decoder: the input buffer of 8 KiB, the LZW tables
/// (approximately 24 KiB, measured by the bench), and a margin.
const DECODER_MEMORY: usize = 48 * 1024;
/// Largest block of the decoder: the LZW table.
pub const LARGEST_BLOCK: usize = 16 * 1024;
const PALETTE_SIZE: usize = 256;
/// The schedule of the frames starts again if the player is late by
/// more than this time: the player does not show a burst of frames.
const MAX_LATE: Duration = Duration::from_millis(250);

/// RAM of a player, in bytes.
pub const fn memory() -> usize {
    Canvas::memory(WIDTH, HEIGHT) + DECODER_MEMORY
}

/// A GIF file on the display.
pub struct Player {
    /// Key of the file in the cache.
    pub key: String,
    canvas: Canvas,
    animation: Option<Animation<File>>,
    colors: [Rgb565; PALETTE_SIZE],
    /// Time of the next frame.
    pub next_frame: Instant,
    loop_start: Option<Instant>,
    speed: LoopSpeed,
    /// Speed of the last complete loop.
    pub last_loop: Option<LoopSpeed>,
    pub loops: u32,
    pub frames_shown: u32,
    /// Frames with the disposal "previous", which the player cannot
    /// apply.
    pub approximated_disposals: u32,
}

fn read_error(text: String) -> AnimationError {
    AnimationError::Read(text)
}

impl Player {
    /// Allocates the canvas and opens the file `key` of the cache. The
    /// caller checks the free RAM before.
    pub fn start(cache: &mut Cache, key: &str) -> Result<Self, AnimationError> {
        let canvas = Canvas::new(WIDTH, HEIGHT).map_err(read_error)?;
        let mut player = Self {
            key: key.to_owned(),
            canvas,
            animation: None,
            colors: [Rgb565::BLACK; PALETTE_SIZE],
            next_frame: Instant::now(),
            loop_start: None,
            speed: LoopSpeed::default(),
            last_loop: None,
            loops: 0,
            frames_shown: 0,
            approximated_disposals: 0,
        };
        player.open_loop(cache)?;
        Ok(player)
    }

    /// Opens the file for a new loop, and makes the color table.
    fn open_loop(&mut self, cache: &mut Cache) -> Result<(), AnimationError> {
        if let Some(animation) = self.animation.take() {
            self.approximated_disposals = self
                .approximated_disposals
                .saturating_add(animation.approximated_disposals());
        }
        let file = cache
            .open(&self.key)
            .map_err(|cause| read_error(format!("open {}: {cause}", self.key)))?;
        let animation = Animation::open(file, &mut self.canvas)?;
        self.colors = [Rgb565::BLACK; PALETTE_SIZE];
        for (color, [red, green, blue]) in self
            .colors
            .iter_mut()
            .zip(animation.palette().as_chunks::<3>().0)
        {
            *color = rgb565(*red, *green, *blue);
        }
        self.animation = Some(animation);
        Ok(())
    }

    /// Time to wait for the next frame.
    pub fn wait(&self) -> Duration {
        self.next_frame.saturating_duration_since(Instant::now())
    }

    /// Decodes the next frame and sends it to the display. `strip` is
    /// the pixel buffer of the client: `STRIP_ROWS` rows of the display
    /// width.
    pub fn draw_next(
        &mut self,
        cache: &mut Cache,
        screen: &mut Screen,
        strip: &mut [Rgb565],
    ) -> Result<(), AnimationError> {
        let start = Instant::now();
        let frame = match self.next_frame_in_canvas()? {
            Some(frame) => frame,
            None => {
                self.complete_loop(start)?;
                self.open_loop(cache)?;
                self.next_frame_in_canvas()?
                    .ok_or_else(|| AnimationError::Format("the file has no frame".to_owned()))?
            }
        };
        self.loop_start.get_or_insert(start);
        let area = frame.area;
        let width = usize::from(area.width);
        let mut top = area.top;
        while top < area.top + area.height {
            let rows = STRIP_ROWS.min(area.top + area.height - top);
            let pixels = &mut strip[..width * usize::from(rows)];
            for (row, target) in (top..top + rows).zip(pixels.chunks_exact_mut(width)) {
                let indexes =
                    &self.canvas.row(row)[usize::from(area.left)..usize::from(area.left) + width];
                for (pixel, index) in target.iter_mut().zip(indexes) {
                    *pixel = self.colors[usize::from(*index)];
                }
            }
            screen
                .draw_rect(area.left, top, area.width, pixels)
                .map_err(|cause| read_error(format!("display: {cause:#}")))?;
            top += rows;
        }
        let frame_ms = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
        self.speed.add_frame(frame_ms);
        self.frames_shown = self.frames_shown.saturating_add(1);
        // The next frame comes at a fixed time after the planned time of
        // this frame. The main loop wakes up after the time (FreeRTOS
        // tick of 10 ms): the next frame then comes earlier, and the
        // speed of the file stays. A frame that takes more time than its
        // delay makes the next frame come at once.
        let delay = Duration::from_millis(u64::from(frame.delay_ms));
        let planned = self.next_frame.min(start);
        self.next_frame = planned + delay;
        let now = Instant::now();
        if now.saturating_duration_since(self.next_frame) > MAX_LATE {
            self.next_frame = now;
        }
        Ok(())
    }

    fn next_frame_in_canvas(
        &mut self,
    ) -> Result<Option<minicube_logic::animation::Frame>, AnimationError> {
        match self.animation.as_mut() {
            Some(animation) => animation.next_frame(&mut self.canvas),
            None => Ok(None),
        }
    }

    /// Records the speed of the loop that ends at `end`.
    fn complete_loop(&mut self, end: Instant) -> Result<(), AnimationError> {
        if self.speed.frames == 0 {
            return Err(AnimationError::Format("the file has no frame".to_owned()));
        }
        if let Some(loop_start) = self.loop_start.take() {
            let elapsed = end.saturating_duration_since(loop_start);
            self.speed.elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
            self.last_loop = Some(self.speed);
            self.loops = self.loops.saturating_add(1);
        }
        self.speed = LoopSpeed::default();
        Ok(())
    }
}

/// Gives an error if the RAM is not sufficient for a player.
pub fn ensure_memory(reserve: usize) -> anyhow::Result<()> {
    memory::ensure_free_with(memory(), LARGEST_BLOCK, reserve)
}
