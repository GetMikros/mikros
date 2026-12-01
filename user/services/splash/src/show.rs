//! What the splash shows at a time (MIKSPEC-0106.R6, MIKSPEC-0106.R7,
//! MIKSPEC-0106.R8): the frame of the animation and the fill of the bar,
//! from the milliseconds since the first frame, the stages that were
//! reported, and `Release`; and when the splash may end after `Release`. It
//! draws nothing and reads no clock.

use crate::animation::Animation;
use crate::bar::{Bar, Stage};

/// How long the splash stays at least, from its first frame, once `Release`
/// has been called, in milliseconds.
pub const MINIMUM_MS: u64 = 2000;

/// What to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    /// The index of the frame.
    pub frame: usize,
    /// The fill of the bar in percent.
    pub fill: u32,
}

pub struct Show {
    animation: Animation,
    bar: Bar,
    /// When `Release` was called.
    released: Option<u64>,
    /// When the bar takes its next step.
    next_step: u64,
}

impl Show {
    pub fn new(animation: Animation) -> Show {
        let bar = Bar::default();
        let next_step = u64::from(bar.interval(&animation.step_intervals_ms));
        Show {
            animation,
            bar,
            released: None,
            next_step,
        }
    }

    /// Counts `stage` as reached.
    pub fn reach(&mut self, stage: Stage) {
        self.bar.reach(stage);
    }

    /// `Release` was called at `now`. A second call changes nothing.
    pub fn release(&mut self, now: u64) {
        if self.released.is_none() {
            self.released = Some(now);
            self.bar.release();
        }
    }

    /// The frame and the fill at `now`, after the steps of the bar that
    /// are due. A step that the limit refuses is tried again after the next
    /// interval.
    pub fn view(&mut self, now: u64) -> View {
        while self.next_step <= now {
            let moved = self.bar.step();
            let interval = u64::from(self.bar.interval(&self.animation.step_intervals_ms));
            self.next_step = match moved {
                true => self.next_step + interval,
                false => now + interval,
            };
        }
        View {
            frame: self.animation.frame_at(now, self.released).0,
            fill: self.bar.fill(),
        }
    }

    /// Whether the splash may end at `now` after `Release`: the bar is full,
    /// the animation is on its hold frame, and the minimum time has passed.
    pub fn done(&self, now: u64) -> bool {
        self.released.is_some()
            && self.bar.full()
            && now >= MINIMUM_MS
            && self.animation.frame_at(now, self.released).1
    }

    /// The time at which the view changes next: the next frame of the
    /// animation or the next step of the bar, and with `Release` called and
    /// all else done, the minimum time.
    pub fn next_change(&self, now: u64) -> u64 {
        let rate = u64::from(self.animation.frame_rate);
        let tick = now * rate / 1000 + 1;
        let frame = (tick * 1000).div_ceil(rate);
        let mut next = frame.min(self.next_step.max(now + 1));
        if self.released.is_some() && self.bar.full() && now < MINIMUM_MS {
            next = next.min(MINIMUM_MS);
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::parse;

    /// Ten frames a second, a hold frame at 3 of 4 frames, steps every 100
    /// and 250 milliseconds.
    fn show() -> Show {
        let text = b"background: \"#101018\"\nframe_rate: 10\nframes: [a.bmp, b.bmp, c.bmp, d.bmp]\nloop_from: 1\nhold: 3\nstep_intervals_ms: [100, 250]\n";
        Show::new(parse(text).unwrap())
    }

    #[test]
    fn starts_on_the_first_frame_with_an_empty_bar() {
        let mut show = show();
        assert_eq!(show.view(0), View { frame: 0, fill: 0 });
        assert_eq!(show.view(99), View { frame: 0, fill: 0 });
    }

    #[test]
    fn takes_a_step_after_each_interval_in_order() {
        let mut show = show();
        assert_eq!(show.view(100).fill, 2);
        assert_eq!(show.view(349).fill, 2);
        assert_eq!(show.view(350).fill, 4);
        assert_eq!(show.view(450).fill, 6);
        // A late view takes the steps that are due, one after another.
        assert_eq!(show.view(800).fill, 10);
    }

    #[test]
    fn stops_at_the_limit_of_the_next_stage_that_was_not_reported() {
        let mut show = show();
        // The loader and the kernel are reached: the devices end at 40
        // percent, and the fill stops one step short of it.
        assert_eq!(show.view(60_000).fill, 38);
        show.reach(Stage::Devices);
        assert_eq!(show.view(120_000).fill, 52);
    }

    #[test]
    fn plays_the_frames_at_the_frame_rate_and_loops() {
        let mut show = show();
        let frames: Vec<usize> = [0, 100, 200, 300, 400, 500, 600]
            .map(|t| show.view(t).frame)
            .to_vec();
        assert_eq!(frames, [0, 1, 2, 3, 1, 2, 3]);
    }

    #[test]
    fn ends_only_when_the_bar_is_full_on_the_hold_frame_after_the_minimum_time() {
        let mut show = show();
        for stage in [
            Stage::Devices,
            Stage::RootFileSystem,
            Stage::Services,
            Stage::Session,
        ] {
            show.reach(stage);
        }
        show.view(30_000);
        assert!(!show.done(30_000), "not released");

        show.release(30_000);
        let mut now = 30_000;
        while !show.done(now) {
            now += 10;
            show.view(now);
            assert!(now < 40_000, "never done");
        }
        let view = show.view(now);
        assert_eq!((view.fill, view.frame), (100, 3));
        assert!(now >= MINIMUM_MS);
    }

    #[test]
    fn waits_for_the_minimum_time_since_the_first_frame() {
        let mut show = show();
        for stage in [
            Stage::Devices,
            Stage::RootFileSystem,
            Stage::Services,
            Stage::Session,
        ] {
            show.reach(stage);
        }
        // A fast boot: the bar needs about 12 s from empty, so the minimum
        // time does not bind there; start it from a full bar instead.
        show.view(20_000);
        show.release(20_000);
        while show.view(20_000 + 100_000).fill < 100 {}
        assert!(show.done(120_000));
        assert!(!show.done(MINIMUM_MS - 1));
    }

    #[test]
    fn a_second_release_changes_nothing() {
        let mut show = show();
        show.release(500);
        show.release(900);
        assert_eq!(show.view(2000).frame, show.view(2000).frame);
        assert!(show.released == Some(500));
    }

    #[test]
    fn tells_when_the_view_changes_next() {
        let mut show = show();
        show.view(0);
        assert_eq!(show.next_change(0), 100);
        show.view(100);
        assert_eq!(show.next_change(100), 200);
        // The step at 350 comes before the frame at 400.
        show.view(300);
        assert_eq!(show.next_change(300), 350);
        // A bar that waits at its limit is looked at again after an interval.
        let mut waiting = self::show();
        waiting.view(60_000);
        assert!(waiting.next_change(60_000) > 60_000);
    }
}
