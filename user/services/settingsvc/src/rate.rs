//! The most transient calls that a connection may make in a second
//! (MIKSPEC-0108.R11).

use std::collections::VecDeque;

/// How many calls are allowed in `WINDOW`.
const LIMIT: usize = 30;
/// The length of the window, in nanoseconds.
const WINDOW: i64 = 1_000_000_000;

/// The calls of one connection that are in the window.
#[derive(Default)]
pub struct Rate {
    calls: VecDeque<i64>,
}

impl Rate {
    /// Whether a call at `now` is allowed, which counts it when it is.
    pub fn allow(&mut self, now: i64) -> bool {
        while self.calls.front().is_some_and(|&t| now - t >= WINDOW) {
            self.calls.pop_front();
        }
        if self.calls.len() >= LIMIT {
            return false;
        }
        self.calls.push_back(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_thirty_calls_in_a_second() {
        let mut rate = Rate::default();
        for i in 0..30 {
            assert!(rate.allow(i * 1_000_000), "call {i}");
        }
        assert!(!rate.allow(500_000_000));
        // The first call leaves the window after a second.
        assert!(rate.allow(1_000_000_000));
        assert!(!rate.allow(1_000_000_001));
    }

    #[test]
    fn a_refused_call_is_not_counted() {
        let mut rate = Rate::default();
        for _ in 0..30 {
            assert!(rate.allow(0));
        }
        for _ in 0..10 {
            assert!(!rate.allow(1));
        }
        assert!(rate.allow(WINDOW));
    }
}
