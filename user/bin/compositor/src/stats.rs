//! What the frames of the last second cost, which the compositor logs once a
//! second while it draws, so that a slow run can be read afterwards: how many
//! frames it drew, how many of them drew the whole output or while a haze
//! faded in, how long drawing took in all and for the longest frame, and the
//! size of the output, how many imported buffers it holds and how long the
//! slowest request that it handled took.

/// The frames since the last report.
#[derive(Debug, Default)]
pub struct Frames {
    drawn: u32,
    whole: u32,
    fading: u32,
    total_ns: i64,
    longest_ns: i64,
}

/// The time between two reports, in nanoseconds.
pub const PERIOD: i64 = 1_000_000_000;

impl Frames {
    /// Notes a frame that was drawn: whether it drew the whole output and
    /// whether a haze was fading in, and how long drawing took.
    pub fn drawn(&mut self, whole: bool, fading: bool, took_ns: i64) {
        self.drawn += 1;
        self.whole += u32::from(whole);
        self.fading += u32::from(fading);
        self.total_ns += took_ns;
        self.longest_ns = self.longest_ns.max(took_ns);
    }

    /// The line to log for the frames so far, with the output's size, the
    /// number of buffers and timelines that the compositor holds and the time
    /// of its slowest request in nanoseconds, and none when no frame was
    /// drawn; the count starts again.
    pub fn report(
        &mut self,
        size: (u32, u32),
        held: (usize, usize),
        slowest_ns: i64,
    ) -> Option<String> {
        let frames = std::mem::take(self);

        (frames.drawn > 0).then(|| {
            format!(
                "compositor: {} frames drawn ({} whole, {} fading in) at {}x{}, drawing took {} ms, the longest {} ms, {} buffers and {} timelines held, the slowest request {} ms",
                frames.drawn,
                frames.whole,
                frames.fading,

                size.0,
                size.1,
                frames.total_ns / 1_000_000,
                frames.longest_ns / 1_000_000,
                held.0,

                held.1,
                slowest_ns / 1_000_000,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_nothing_while_no_frame_was_drawn() {
        let mut frames = Frames::default();
        assert_eq!(frames.report((1920, 1080), (0, 0), 0), None);
    }

    #[test]
    fn reports_the_count_the_time_and_the_longest_frame_and_starts_again() {
        let mut frames = Frames::default();
        frames.drawn(false, false, 12_000_000);
        frames.drawn(true, false, 40_000_000);
        frames.drawn(false, true, 8_000_000);
        assert_eq!(
            frames.report((1920, 1080), (7, 2), 3_000_000).as_deref(),
            Some(
                "compositor: 3 frames drawn (1 whole, 1 fading in) at 1920x1080, \
                 drawing took 60 ms, the longest 40 ms, 7 buffers and 2 timelines held, the slowest request 3 ms"
            )
        );
        assert_eq!(frames.report((1920, 1080), (0, 0), 0), None);
    }
}
