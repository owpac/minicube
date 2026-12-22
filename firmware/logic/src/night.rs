//! Night schedule of the backlight.

/// Brightness levels and the night period. The times are minutes after
/// midnight, in the local time zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schedule {
    /// 0 is off, 255 is the maximum.
    pub day_level: u8,
    pub night_level: u8,
    pub night_start: u16,
    pub night_end: u16,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            day_level: 255,
            night_level: 20,
            night_start: 22 * 60,
            night_end: 7 * 60,
        }
    }
}

impl Schedule {
    /// True if the time is in the night period. The period can include
    /// midnight. If the start and the end are equal, there is no night.
    pub fn is_night(&self, minutes: u16) -> bool {
        let (start, end) = (self.night_start, self.night_end);
        if start <= end {
            (start..end).contains(&minutes)
        } else {
            minutes >= start || minutes < end
        }
    }

    /// Level for a time. Without the time (no NTP time yet), the day
    /// level.
    pub fn level(&self, minutes: Option<u16>) -> u8 {
        match minutes {
            Some(minutes) if self.is_night(minutes) => self.night_level,
            _ => self.day_level,
        }
    }
}

/// Minutes after midnight of a time `HH:MM` (24 hours).
pub fn parse_time(text: &str) -> Option<u16> {
    let (hours, minutes) = text.split_once(':')?;
    let is_two_digits =
        |part: &str| part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_digit());
    if !is_two_digits(hours) || !is_two_digits(minutes) {
        return None;
    }
    let hours: u16 = hours.parse().ok()?;
    let minutes: u16 = minutes.parse().ok()?;
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

/// Text `HH:MM` of minutes after midnight.
pub fn format_time(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_night_period_can_include_midnight() {
        let schedule = Schedule::default();
        assert!(schedule.is_night(23 * 60));
        assert!(schedule.is_night(0));
        assert!(schedule.is_night(6 * 60 + 59));
        assert!(!schedule.is_night(7 * 60));
        assert!(!schedule.is_night(21 * 60 + 59));
        assert!(schedule.is_night(22 * 60));
    }

    #[test]
    fn a_night_period_can_be_in_one_day() {
        let schedule = Schedule {
            night_start: 13 * 60,
            night_end: 14 * 60,
            ..Schedule::default()
        };
        assert!(schedule.is_night(13 * 60 + 30));
        assert!(!schedule.is_night(14 * 60));
        assert!(!schedule.is_night(23 * 60));
    }

    #[test]
    fn equal_times_give_no_night() {
        let schedule = Schedule {
            night_start: 600,
            night_end: 600,
            ..Schedule::default()
        };
        assert!(!schedule.is_night(600));
        assert_eq!(schedule.level(Some(600)), 255);
    }

    #[test]
    fn without_time_the_level_is_the_day_level() {
        let schedule = Schedule::default();
        assert_eq!(schedule.level(None), 255);
        assert_eq!(schedule.level(Some(0)), 20);
    }

    #[test]
    fn parses_and_formats_times() {
        assert_eq!(parse_time("07:05"), Some(425));
        assert_eq!(parse_time("23:59"), Some(1439));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("7:05"), None);
        assert_eq!(parse_time("07:60"), None);
        // `u16::from_str` accepts a sign: the 2 characters must be
        // digits.
        assert_eq!(parse_time("+7:00"), None);
        assert_eq!(parse_time("07:+5"), None);
        assert_eq!(parse_time(" 7:00"), None);
        assert_eq!(format_time(425), "07:05");
    }
}
