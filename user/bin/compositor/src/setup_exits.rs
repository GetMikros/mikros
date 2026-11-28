//! How often the setup program may exit without a user existing before the
//! compositor in greeter mode gives up (MIKSPEC-0075.R35).

use std::collections::VecDeque;

/// The exits within `WINDOW` that make the compositor give up.
pub const LIMIT: usize = 3;
/// The time that the limit counts over, in nanoseconds.
pub const WINDOW: i64 = 60_000_000_000;

/// The exits of the setup program after which no user existed, by the time of
/// the monotonic clock.
#[derive(Default)]
pub struct SetupExits {
    at: VecDeque<i64>,
}

impl SetupExits {
    /// Counts an exit at `now`, and says whether the setup program is to be
    /// started again: not when it exited `LIMIT` times within `WINDOW`.
    pub fn exited(&mut self, now: i64) -> bool {
        while self.at.front().is_some_and(|&t| now - t >= WINDOW) {
            self.at.pop_front();
        }
        self.at.push_back(now);
        self.at.len() < LIMIT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = 1_000_000_000;

    #[test]
    fn gives_up_at_the_third_exit_within_a_minute() {
        let mut exits = SetupExits::default();
        assert!(exits.exited(0));
        assert!(exits.exited(10 * SECOND));
        assert!(!exits.exited(59 * SECOND));
    }

    #[test]
    fn exits_a_minute_apart_never_add_up() {
        let mut exits = SetupExits::default();
        for i in 0..50 {
            assert!(exits.exited(i * 30 * SECOND));
        }
    }

    #[test]
    fn the_oldest_exit_leaves_the_window_after_a_minute() {
        let mut exits = SetupExits::default();
        assert!(exits.exited(0));
        assert!(exits.exited(30 * SECOND));
        assert!(exits.exited(60 * SECOND));
        assert!(!exits.exited(61 * SECOND));
    }
}
