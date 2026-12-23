//! When to connect to the service again (MIKSPEC-0109.R5).

/// The wait after a connection closed, and after the first failure of a
/// try, in nanoseconds.
pub const FIRST_WAIT: i64 = 100_000_000;
/// The longest wait between two tries.
pub const MAX_WAIT: i64 = 5_000_000_000;

/// The state of the connection, with the time of the next try.
#[derive(Debug)]
pub struct Link {
    up: bool,
    ever_up: bool,
    /// When the next try is due, while the connection is not up.
    due: Option<i64>,
    /// How long to wait after the next failure.
    next_wait: i64,
}

impl Link {
    /// A connection that was never up, whose first try is due at once.
    pub fn new() -> Link {
        Link {
            up: false,
            ever_up: false,
            due: Some(0),
            next_wait: FIRST_WAIT,
        }
    }

    pub fn is_up(&self) -> bool {
        self.up
    }

    /// Whether the connection was up once.
    pub fn ever_up(&self) -> bool {
        self.ever_up
    }

    /// Whether a try is due at `now`.
    pub fn attempt_due(&self, now: i64) -> bool {
        !self.up && self.due.is_some_and(|due| due <= now)
    }

    /// When the next try is due, while the connection is not up.
    pub fn next_wake(&self) -> Option<i64> {
        self.due.filter(|_| !self.up)
    }

    /// The watch of the prefix of the app is open: the connection is up.
    pub fn up(&mut self) {
        self.up = true;
        self.ever_up = true;
        self.due = None;
        self.next_wait = FIRST_WAIT;
    }

    /// The connection closed at `now`: the next try is due after 100
    /// milliseconds.
    pub fn closed(&mut self, now: i64) {
        self.up = false;
        self.due = Some(now + FIRST_WAIT);
        self.next_wait = FIRST_WAIT * 2;
    }

    /// A try failed at `now`: the next one is due after the wait, which
    /// doubles up to five seconds.
    pub fn failed(&mut self, now: i64) {
        self.due = Some(now + self.next_wait);
        self.next_wait = (self.next_wait * 2).min(MAX_WAIT);
    }

    /// Makes a try due at once, as the service directory reporting the
    /// protocol does.
    pub fn kick(&mut self) {
        if !self.up {
            self.due = Some(0);
        }
    }
}

impl Default for Link {
    fn default() -> Link {
        Link::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1_000_000;

    #[test]
    fn the_first_try_is_due_at_once() {
        let link = Link::new();
        assert!(link.attempt_due(0));
        assert!(!link.is_up() && !link.ever_up());
    }

    #[test]
    fn failures_wait_100_ms_and_double_up_to_five_seconds() {
        let mut link = Link::new();
        let mut now = 0;
        let mut waits = Vec::new();

        for _ in 0..8 {
            link.failed(now);
            let due = link.next_wake().unwrap();
            waits.push((due - now) / MS);
            assert!(!link.attempt_due(due - 1));
            assert!(link.attempt_due(due));
            now = due;
        }
        assert_eq!(waits, [100, 200, 400, 800, 1600, 3200, 5000, 5000]);
    }

    #[test]
    fn a_closed_connection_is_tried_again_after_100_ms() {
        let mut link = Link::new();
        link.up();
        assert!(link.is_up() && link.ever_up() && link.next_wake().is_none());
        assert!(!link.attempt_due(i64::MAX));

        link.closed(1000 * MS);
        assert!(!link.is_up() && link.ever_up());
        assert_eq!(link.next_wake(), Some(1100 * MS));
        // Failures after that double, starting at 200 ms.
        link.failed(1100 * MS);
        assert_eq!(link.next_wake(), Some(1300 * MS));
    }

    #[test]
    fn coming_up_starts_the_waits_again() {
        let mut link = Link::new();
        for i in 0..5 {
            link.failed(i);
        }
        link.up();
        link.closed(0);
        link.failed(100 * MS);
        assert_eq!(link.next_wake(), Some(300 * MS));
    }

    #[test]
    fn a_kick_makes_a_try_due_at_once_unless_the_connection_is_up() {
        let mut link = Link::new();
        link.failed(0);
        assert!(!link.attempt_due(MS));
        link.kick();
        assert!(link.attempt_due(0));

        link.up();
        link.kick();
        assert!(link.next_wake().is_none());
    }
}
