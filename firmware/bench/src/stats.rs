//! Summary of repeated measures.

use std::time::Duration;

/// Median, minimum and maximum of the measures, with their unit.
pub fn summary(values: &[f32], unit: &str) -> String {
    if values.is_empty() {
        return "no measure".to_owned();
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let middle = sorted.len() / 2;
    let median = if sorted.len().is_multiple_of(2) {
        (sorted[middle - 1] + sorted[middle]) / 2.0
    } else {
        sorted[middle]
    };
    format!(
        "median {median:.1} {unit} (minimum {:.1}, maximum {:.1}, {} measures)",
        sorted[0],
        sorted[sorted.len() - 1],
        sorted.len()
    )
}

pub fn milliseconds(duration: Duration) -> f32 {
    duration.as_secs_f32() * 1000.0
}

/// Frames for each second, for `frames` frames in `duration`.
pub fn rate(frames: usize, duration: Duration) -> f32 {
    let seconds = duration.as_secs_f32();
    if seconds > 0.0 {
        frames as f32 / seconds
    } else {
        0.0
    }
}
