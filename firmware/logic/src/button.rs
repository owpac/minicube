//! Events of the touch pad: click, double click and long press.
//!
//! The firmware reads the raw value of the touch pad at a fixed
//! interval (25 ms). The raw value decreases when a finger touches the
//! pad. The tests on the device of 2026-11-20 gave approximately 1150
//! without a touch, and values down to 3 during a touch.
//!
//! A touch starts after 2 raw values in a row below the threshold, and
//! stops after 2 raw values in a row above the release level. A moving
//! average of 4 values stopped the touch approximately 350 ms after the
//! end, because the values during a touch are very low: the 2 touches
//! of a double click became one touch. The filtered value stays in the
//! report only. The decoder also follows a slow change of the value
//! without a touch (temperature, humidity).

/// The pad is touched when a raw value is less than this part of the
/// baseline.
pub const THRESHOLD_PERCENT: u32 = 80;
/// The touch stops when a raw value is more than this part of the
/// baseline. The difference with the threshold prevents a fast series
/// of touches near the threshold.
pub const RELEASE_PERCENT: u32 = 85;
/// Number of raw values in a row that start or stop a touch.
const CONFIRM_READS: u8 = 2;
/// The filtered value (for the report) is the average of
/// approximately this number of last reads.
const FILTER_READS: u32 = 4;
/// The baseline follows the value without a touch with this time
/// constant, in reads (512 reads of 25 ms: approximately 13 s).
const BASELINE_READS: u32 = 512;
/// The baseline does not change during this time after a touch.
const BASELINE_PAUSE_MS: u64 = 2_000;
/// A touch of less than this time is a click.
pub const CLICK_MAX_MS: u64 = 1_000;
/// A second click must start before this time after the end of the
/// first click to make a double click.
pub const DOUBLE_CLICK_GAP_MS: u64 = 500;
/// A touch of this time or more is a long press.
pub const LONG_PRESS_MS: u64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Click,
    DoubleClick,
    /// The decoder gives this event during the touch, when the touch
    /// reaches `LONG_PRESS_MS`.
    LongPress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Idle,
    /// Touch in progress, from this time.
    Touched {
        since: u64,
        is_second: bool,
    },
    /// A short touch stopped at this time. A second touch can follow.
    WaitSecond {
        released: u64,
    },
    /// A touch that is not a click: wait for its end.
    WaitRelease,
}

/// Values of the decoder, for the report of the firmware.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub raw: u16,
    pub filtered: u16,
    pub baseline: u16,
    /// Smallest raw value after the start.
    pub minimum_raw: u16,
    pub is_touched: bool,
}

pub struct Decoder {
    /// Values multiplied by 16 for the integer filters.
    filtered_x16: u32,
    baseline_x16: u32,
    state: State,
    last_touch: Option<u64>,
    /// Raw values in a row below the threshold, and above the release
    /// level.
    low_reads: u8,
    high_reads: u8,
    reading: Reading,
}

impl Decoder {
    /// `baseline` is the average of the first reads, without a touch.
    pub fn new(baseline: u16) -> Self {
        let baseline_x16 = u32::from(baseline) * 16;
        Self {
            filtered_x16: baseline_x16,
            baseline_x16,
            state: State::Idle,
            last_touch: None,
            low_reads: 0,
            high_reads: 0,
            reading: Reading {
                raw: baseline,
                filtered: baseline,
                baseline,
                minimum_raw: baseline,
                is_touched: false,
            },
        }
    }

    pub fn reading(&self) -> Reading {
        self.reading
    }

    /// Adds a raw value read at the time `now` (ms after the start).
    /// Gives an event if one occurs.
    pub fn update(&mut self, now: u64, raw: u16) -> Option<Event> {
        let raw_x16 = u32::from(raw) * 16;
        self.filtered_x16 = (self.filtered_x16 * (FILTER_READS - 1) + raw_x16) / FILTER_READS;
        let threshold = self.baseline_x16 * THRESHOLD_PERCENT / 100;
        let release = self.baseline_x16 * RELEASE_PERCENT / 100;
        let was_touched = self.reading.is_touched;
        self.low_reads = if raw_x16 < threshold {
            self.low_reads.saturating_add(1)
        } else {
            0
        };
        self.high_reads = if raw_x16 > release {
            self.high_reads.saturating_add(1)
        } else {
            0
        };
        let is_touched = if was_touched {
            self.high_reads < CONFIRM_READS
        } else {
            self.low_reads >= CONFIRM_READS
        };
        if is_touched {
            self.last_touch = Some(now);
        } else if self
            .last_touch
            .is_none_or(|time| now.saturating_sub(time) >= BASELINE_PAUSE_MS)
        {
            self.baseline_x16 =
                (self.baseline_x16 * (BASELINE_READS - 1) + raw_x16) / BASELINE_READS;
        }
        self.reading = Reading {
            raw,
            filtered: (self.filtered_x16 / 16) as u16,
            baseline: (self.baseline_x16 / 16) as u16,
            minimum_raw: self.reading.minimum_raw.min(raw),
            is_touched,
        };
        self.step(now, was_touched, is_touched)
    }

    fn step(&mut self, now: u64, was_touched: bool, is_touched: bool) -> Option<Event> {
        let (state, event) = match (self.state, was_touched, is_touched) {
            (State::Idle, false, true) => (
                State::Touched {
                    since: now,
                    is_second: false,
                },
                None,
            ),
            (State::WaitSecond { .. }, false, true) => (
                State::Touched {
                    since: now,
                    is_second: true,
                },
                None,
            ),
            (State::WaitSecond { released }, _, false)
                if now.saturating_sub(released) > DOUBLE_CLICK_GAP_MS =>
            {
                (State::Idle, Some(Event::Click))
            }
            (State::Touched { since, .. }, _, true)
                if now.saturating_sub(since) >= LONG_PRESS_MS =>
            {
                (State::WaitRelease, Some(Event::LongPress))
            }
            (State::Touched { since, is_second }, _, false) => {
                let duration = now.saturating_sub(since);
                match (duration < CLICK_MAX_MS, is_second) {
                    (true, false) => (State::WaitSecond { released: now }, None),
                    (true, true) => (State::Idle, Some(Event::DoubleClick)),
                    // A touch between 1 s and 5 s gives no event.
                    (false, _) => (State::Idle, None),
                }
            }
            (State::WaitRelease, _, false) => (State::Idle, None),
            (state, _, _) => (state, None),
        };
        self.state = state;
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u16 = 1150;
    /// A raw value during a touch, as measured on the device.
    const TOUCH: u16 = 3;
    const STEP: u64 = 25;

    /// Sends `count` reads of `raw`, from the time `*now`. Gives the
    /// events.
    fn feed(decoder: &mut Decoder, now: &mut u64, raw: u16, count: usize) -> Vec<Event> {
        let mut events = Vec::new();
        for _ in 0..count {
            *now += STEP;
            events.extend(decoder.update(*now, raw));
        }
        events
    }

    #[test]
    fn a_short_touch_is_one_click_after_the_gap() {
        let mut decoder = Decoder::new(BASE);
        let mut now = 0;
        let mut events = feed(&mut decoder, &mut now, TOUCH, 6);
        events.extend(feed(&mut decoder, &mut now, BASE, 12));
        assert!(events.is_empty(), "the click waits for the gap");
        events.extend(feed(&mut decoder, &mut now, BASE, 20));
        assert_eq!(events, [Event::Click]);
    }

    #[test]
    fn a_fast_double_touch_is_one_double_click() {
        // Touches of 100 ms with a gap of 100 ms.
        let mut decoder = Decoder::new(BASE);
        let mut now = 0;
        let mut events = feed(&mut decoder, &mut now, TOUCH, 4);
        events.extend(feed(&mut decoder, &mut now, BASE, 4));
        events.extend(feed(&mut decoder, &mut now, TOUCH, 4));
        events.extend(feed(&mut decoder, &mut now, BASE, 40));
        assert_eq!(events, [Event::DoubleClick]);
    }

    #[test]
    fn a_slow_double_touch_is_one_double_click() {
        // Touches of 200 ms with a gap of 400 ms.
        let mut decoder = Decoder::new(BASE);
        let mut now = 0;
        let mut events = feed(&mut decoder, &mut now, TOUCH, 8);
        events.extend(feed(&mut decoder, &mut now, BASE, 16));
        events.extend(feed(&mut decoder, &mut now, TOUCH, 8));
        events.extend(feed(&mut decoder, &mut now, BASE, 40));
        assert_eq!(events, [Event::DoubleClick]);
    }

    #[test]
    fn a_touch_of_five_seconds_is_one_long_press() {
        let mut decoder = Decoder::new(BASE);
        let mut now = 0;
        let mut events = feed(&mut decoder, &mut now, TOUCH, 240);
        events.extend(feed(&mut decoder, &mut now, BASE, 40));
        assert_eq!(events, [Event::LongPress]);
    }

    #[test]
    fn a_touch_of_two_seconds_gives_no_event() {
        let mut decoder = Decoder::new(BASE);
        let mut now = 0;
        let mut events = feed(&mut decoder, &mut now, TOUCH, 80);
        events.extend(feed(&mut decoder, &mut now, BASE, 40));
        assert!(events.is_empty());
    }

    #[test]
    fn one_low_read_is_not_a_touch() {
        let mut decoder = Decoder::new(BASE);
        let mut now = 0;
        let mut events = feed(&mut decoder, &mut now, TOUCH, 1);
        events.extend(feed(&mut decoder, &mut now, BASE, 40));
        assert!(events.is_empty());
        assert!(!decoder.reading().is_touched);
    }

    #[test]
    fn the_baseline_follows_a_slow_change_but_not_a_touch() {
        let mut decoder = Decoder::new(BASE);
        let mut now = 0;
        feed(&mut decoder, &mut now, 1000, 4000);
        let baseline = decoder.reading().baseline;
        assert!((995..=1005).contains(&baseline), "baseline {baseline}");
        // A touch relative to the new baseline is a click.
        let mut events = feed(&mut decoder, &mut now, 500, 6);
        events.extend(feed(&mut decoder, &mut now, 1000, 40));
        assert_eq!(events, [Event::Click]);
        assert_eq!(decoder.reading().minimum_raw, 500);
    }
}
