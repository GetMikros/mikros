//! The progress bar (MIKSPEC-0106.R6): how far its fill has come, and how far
//! it may go. The fill advances in steps of 2 percent of the bar, one step
//! after each interval of the list of the animation, only toward a limit that
//! the stages of the boot that have been reported give, and never backward;
//! it is full only after `Release`.

/// The stages of the boot, in order, with the share of the bar that each
/// has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Loader = 0,
    Kernel = 1,
    Devices = 2,
    RootFileSystem = 3,
    Services = 4,
    Session = 5,
}

/// The weight of each stage in percent.
const WEIGHTS: [u32; 6] = [8, 12, 20, 15, 25, 20];

/// The size of a step in percent.
const STEP: u32 = 2;

/// The progress bar.
#[derive(Debug)]
pub struct Bar {
    reached: [bool; 6],
    released: bool,
    fill: u32,
    /// How many steps the fill has taken, which tells the next interval.
    steps: usize,
}

impl Default for Bar {
    fn default() -> Bar {
        // The splash service counts the loader and the kernel as reached when
        // it starts (MIKSPEC-0106.R6).
        let mut reached = [false; 6];
        reached[Stage::Loader as usize] = true;
        reached[Stage::Kernel as usize] = true;
        Bar {
            reached,
            released: false,
            fill: 0,
            steps: 0,
        }
    }
}

impl Bar {
    /// Counts `stage` as reached.
    pub fn reach(&mut self, stage: Stage) {
        self.reached[stage as usize] = true;
    }

    /// `Release` was called: the bar may fill.
    pub fn release(&mut self) {
        self.released = true;
    }

    /// How far the fill is, in percent, a multiple of 2.
    pub fn fill(&self) -> u32 {
        self.fill
    }

    /// Whether the bar is full.
    pub fn full(&self) -> bool {
        self.fill >= 100
    }

    /// The percent that the fill may reach now: 2 percent below the end of the
    /// next stage that has not been reported, or 98 when every stage has
    /// been, rounded down to a multiple of 2, and 100 after `Release`.
    pub fn limit(&self) -> u32 {
        if self.released {
            return 100;
        }
        let Some(next) = self.reached.iter().position(|r| !r) else {
            return 100 - STEP;
        };
        let end: u32 = WEIGHTS[..=next].iter().sum();
        (end - STEP) / STEP * STEP
    }

    /// The interval before the next step, from `intervals`, taken in order and
    /// repeated from the start after the last.
    pub fn interval(&self, intervals: &[u32]) -> u32 {
        intervals[self.steps % intervals.len()]
    }

    /// Takes one step toward the limit, and says whether it moved.
    pub fn step(&mut self) -> bool {
        if self.fill >= self.limit() {
            return false;
        }
        self.fill += STEP;
        self.steps += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(bar: &mut Bar) -> u32 {
        while bar.step() {}
        bar.fill()
    }

    #[test]
    fn the_weights_make_the_whole_bar() {
        assert_eq!(WEIGHTS.iter().sum::<u32>(), 100);
    }

    #[test]
    fn stops_short_of_the_end_of_the_next_stage_until_it_is_reported() {
        let mut bar = Bar::default();
        // The loader and the kernel are 20; the devices end at 40.
        assert_eq!(bar.limit(), 38);
        assert_eq!(run(&mut bar), 38);

        bar.reach(Stage::Devices);
        // The root file system ends at 55: 53 rounded down to a multiple of 2.
        assert_eq!(bar.limit(), 52);
        assert_eq!(run(&mut bar), 52);
        bar.reach(Stage::RootFileSystem);
        assert_eq!(run(&mut bar), 78);
        bar.reach(Stage::Services);
        assert_eq!(run(&mut bar), 98);
        // Every stage reported: 98 of the bar, not full.
        bar.reach(Stage::Session);
        assert_eq!(run(&mut bar), 98);
        assert!(!bar.full());
    }

    #[test]
    fn is_full_only_after_release_and_never_moves_backward() {
        let mut bar = Bar::default();
        let mut last = 0;
        for stage in [
            Stage::Devices,
            Stage::RootFileSystem,
            Stage::Services,
            Stage::Session,
        ] {
            bar.reach(stage);
            run(&mut bar);
            assert!(bar.fill() >= last);
            last = bar.fill();
        }
        bar.release();
        assert_eq!(run(&mut bar), 100);
        assert!(bar.full());
    }

    #[test]
    fn counts_a_stage_reported_twice_once() {
        let mut bar = Bar::default();
        bar.reach(Stage::Devices);
        bar.reach(Stage::Devices);
        assert_eq!(bar.limit(), 52);
    }

    #[test]
    fn takes_the_intervals_in_order_and_from_the_start_again() {
        let mut bar = Bar::default();
        let intervals = [100, 250, 80];
        let mut taken = Vec::new();
        for _ in 0..5 {
            taken.push(bar.interval(&intervals));
            assert!(bar.step());
        }
        assert_eq!(taken, [100, 250, 80, 100, 250]);
        // Waiting at the limit does not use an interval.
        let before = bar.interval(&intervals);
        while bar.step() {}
        let after_stop = bar.interval(&intervals);
        assert_ne!(before, 0);
        assert!(!bar.step());
        assert_eq!(bar.interval(&intervals), after_stop);
    }
}
