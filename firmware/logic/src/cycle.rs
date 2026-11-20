//! Times of the client cycle after an error.

/// Times to the next attempt after 1, 2, 3, 4, and 5 or more errors in
/// a row, in seconds.
pub const RETRY_SECONDS: [u64; 5] = [30, 60, 120, 300, 900];
/// After this number of errors in a row, the server is offline: the
/// device shows the clock.
pub const OFFLINE_FAILURES: u32 = 3;
/// Time between 2 `/api/setup` requests while larapaper does not know
/// the device. larapaper accepts 10 setup requests in 1 minute for
/// each address.
pub const SETUP_RETRY_SECONDS: u64 = 60;
/// Smallest time between 2 `/api/display` requests. Each request
/// advances the playlist, and larapaper accepts 60 requests in 1
/// minute for all the devices.
pub const MIN_REQUEST_GAP_SECONDS: u64 = 5;

/// Errors in a row of the server or of the network.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Health {
    failures: u32,
}

impl Health {
    pub fn success(&mut self) {
        self.failures = 0;
    }

    /// Records an error. Gives the time to the next attempt, in
    /// seconds.
    pub fn failure(&mut self) -> u64 {
        let index = (self.failures as usize).min(RETRY_SECONDS.len() - 1);
        self.failures = self.failures.saturating_add(1);
        RETRY_SECONDS[index]
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    pub fn is_offline(&self) -> bool {
        self.failures >= OFFLINE_FAILURES
    }
}

/// True if the device must download the image `name`: the screen does
/// not show it.
pub fn needs_download(shown: Option<&str>, name: &str) -> bool {
    shown != Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_retry_time_increases_to_a_limit() {
        let mut health = Health::default();
        let delays: Vec<u64> = (0..7).map(|_| health.failure()).collect();
        assert_eq!(delays, [30, 60, 120, 300, 900, 900, 900]);
        assert!(health.is_offline());
        health.success();
        assert_eq!(health.failures(), 0);
        assert!(!health.is_offline());
        assert_eq!(health.failure(), 30);
    }

    #[test]
    fn the_server_is_offline_after_three_errors() {
        let mut health = Health::default();
        health.failure();
        health.failure();
        assert!(!health.is_offline());
        health.failure();
        assert!(health.is_offline());
    }

    #[test]
    fn downloads_only_a_new_image() {
        assert!(needs_download(None, "plugin-a-1"));
        assert!(needs_download(Some("plugin-a-1"), "plugin-a-2"));
        assert!(!needs_download(Some("plugin-a-1"), "plugin-a-1"));
    }
}
