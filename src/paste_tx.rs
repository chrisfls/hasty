//! Reliable paste (output.reliable_paste), ported from Handy's paste_tx
//! (MIT). The plain paste restores the old clipboard after a fixed delay,
//! and a slow app can then paste the old clipboard. This one publishes the
//! transcript as a promise: the system asks hasty for the text when an app
//! really reads it, and the old clipboard comes back only after that read,
//! once reads go quiet.
//!
//! Only reads after the paste chord count; earlier ones are clipboard
//! managers. The old clipboard is restored only while hasty still owns the
//! clipboard, so a copy the user made meanwhile wins.

use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod win;
#[cfg(target_os = "macos")]
pub use mac::paste;
#[cfg(windows)]
pub use win::paste;

const QUIET: Duration = Duration::from_millis(200);
const TIMEOUT: Duration = Duration::from_secs(8);
const FAILED_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug)]
struct Tx {
    published_at: Instant,
    injected_at: Option<Instant>,
    injection_failed: bool,
    receipts: Vec<Instant>,
    ownership_lost: bool,
    cancelled: bool,
    /// Windows only: auto-submit happens once across the timer and a flush.
    #[cfg_attr(not(windows), allow(dead_code))]
    submitted: bool,
}

impl Tx {
    fn new() -> Tx {
        Tx {
            published_at: Instant::now(),
            injected_at: None,
            injection_failed: false,
            receipts: Vec::new(),
            ownership_lost: false,
            cancelled: false,
            submitted: false,
        }
    }

    fn last_read(&self) -> Option<Instant> {
        let inj = self.injected_at?;
        self.receipts.iter().copied().rev().find(|t| *t >= inj)
    }

    /// Whether to stop waiting for the target app.
    fn done(&self, now: Instant) -> bool {
        if self.ownership_lost || self.cancelled {
            return true;
        }
        if self.last_read().is_some_and(|l| now.duration_since(l) >= QUIET) {
            return true;
        }
        let limit = if self.injection_failed { FAILED_TIMEOUT } else { TIMEOUT };
        now.duration_since(self.published_at) >= limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_a_read_after_the_chord() {
        let now = Instant::now();
        let mut t = Tx::new();
        t.published_at = now - Duration::from_millis(300);
        assert!(!t.done(now));
        t.receipts.push(now - Duration::from_millis(280));
        t.injected_at = Some(now - Duration::from_millis(250));
        assert!(!t.done(now), "a read before the chord does not count");
        t.receipts.push(now - QUIET);
        assert!(t.done(now));
        let mut t = Tx::new();
        t.published_at = now - TIMEOUT;
        assert!(t.done(now));
        let mut t = Tx::new();
        t.published_at = now - FAILED_TIMEOUT;
        t.injection_failed = true;
        assert!(t.done(now));
    }
}
