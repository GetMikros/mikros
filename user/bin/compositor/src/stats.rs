//! What the frames of the last second cost, which the compositor logs once a
//! second while it draws, so that a slow run can be read afterwards: how many
//! frames it drew, how many of them drew the whole output or while a haze
//! faded in, how long drawing took in all and for the longest frame, and the
//! size of the output, how many imported buffers it holds, how long the
//! slowest request that it handled took, how long the display took to show
//! the frames, and the longest time between two frames.

/// The frames since the last report.
#[derive(Debug, Default)]
pub struct Frames {
    drawn: u32,
    whole: u32,
    fading: u32,
    total_ns: i64,
    longest_ns: i64,
    shown_ns: i64,
    shown_longest_ns: i64,
    gap_longest_ns: i64,
}

/// What the compositor holds: imported buffers and timelines, the protocol
/// objects of its clients with the surfaces and regions among them, and the
/// acquire points that it waits for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Held {
    pub buffers: usize,
    pub timelines: usize,
    pub objects: usize,
    pub surfaces: usize,
    pub regions: usize,
    pub acquiring: usize,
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

    /// Notes how long the display took to show a frame.
    pub fn shown(&mut self, took_ns: i64) {
        self.shown_ns += took_ns;
        self.shown_longest_ns = self.shown_longest_ns.max(took_ns);
    }

    /// Notes the time from the start of the frame before to the start of
    /// this one.
    pub fn gap(&mut self, ns: i64) {
        self.gap_longest_ns = self.gap_longest_ns.max(ns);
    }

    /// The line to log for the frames so far, with the output's size, what
    /// the compositor holds and the time of its slowest request in
    /// nanoseconds, and none when no frame was drawn; the count starts again.
    pub fn report(&mut self, size: (u32, u32), held: Held, slowest_ns: i64) -> Option<String> {
        let frames = std::mem::take(self);

        (frames.drawn > 0).then(|| {
            format!(
                "compositor: {} frames drawn ({} whole, {} fading in) at {}x{}, drawing took {} ms, the longest {} ms, showing took {} ms in all and {} ms at most, the longest gap between frames {} ms, {} buffers, {} timelines, {} objects of clients with {} surfaces and {} regions, and {} acquire points held, the slowest request {} ms",
                frames.drawn,
                frames.whole,
                frames.fading,

                size.0,
                size.1,
                frames.total_ns / 1_000_000,
                frames.longest_ns / 1_000_000,
                frames.shown_ns / 1_000_000,
                frames.shown_longest_ns / 1_000_000,
                frames.gap_longest_ns / 1_000_000,
                held.buffers,
                held.timelines,
                held.objects,
                held.surfaces,
                held.regions,
                held.acquiring,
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
        assert_eq!(frames.report((1920, 1080), Held::default(), 0), None);
    }

    #[test]
    fn reports_the_count_the_time_and_the_longest_frame_and_starts_again() {
        let mut frames = Frames::default();
        frames.drawn(false, false, 12_000_000);
        frames.drawn(true, false, 40_000_000);
        frames.drawn(false, true, 8_000_000);
        frames.shown(5_000_000);
        frames.shown(9_000_000);
        frames.gap(30_000_000);
        frames.gap(70_000_000);

        assert_eq!(
            frames
                .report(
                    (1920, 1080),
                    Held {
                        buffers: 7,
                        timelines: 2,
                        objects: 40,
                        surfaces: 3,
                        regions: 5,
                        acquiring: 1
                    },
                    3_000_000
                )
                .as_deref(),
            Some(
                "compositor: 3 frames drawn (1 whole, 1 fading in) at 1920x1080, \
                 drawing took 60 ms, the longest 40 ms, showing took 14 ms in all and 9 ms at most, \
                 the longest gap between frames 70 ms, 7 buffers, 2 timelines, 40 objects of clients with 3 surfaces and 5 regions, \
                 and 1 acquire points held, the slowest request 3 ms"
            )
        );

        assert_eq!(frames.report((1920, 1080), Held::default(), 0), None);
    }
}
