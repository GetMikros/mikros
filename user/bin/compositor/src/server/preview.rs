//! What the commitment of an intent would give, which the compositor shows as
//! a ghost while the intent is pending (MIKSPEC-0110.R22): worked out by the
//! solver of `solve.rs`, from the plan that the commitment makes, without
//! changing anything.

use super::handles::{FADE, ease_out};
use super::solve::{self, Class, Intent, State, WindowId};
use super::{Rect, Server, SurfaceId};

/// The frames that a commitment would give: the region of the window and
/// those of the other windows that it moves (MIKSPEC-0110.R22).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub frames: Vec<Rect>,
}

/// What the intent `intent` of `window` would give in `state`, or none when
/// it has no valid placement or changes nothing, so that nothing is shown for
/// it (MIKSPEC-0110.R22). The frames are those of the plan that
/// `solve::solve` makes, which the commitment makes too: the regions that
/// change, with the window's first, and for a maximization the frame that
/// maximizing gives.
pub fn preview_of(state: &State, window: WindowId, intent: Intent) -> Option<Preview> {
    let plan = solve::solve(state, window, intent)?;
    if plan.class == Class::Keep {
        return None;
    }
    let frames = if plan.maximize.is_some() {
        let min = state.window(window)?.limits.min;
        vec![Server::maximized_frame(state.area, min)]
    } else {
        plan.frames(state).into_iter().map(|(_, r)| r).collect()
    };
    (!frames.is_empty()).then_some(Preview { frames })
}

/// A preview that is shown or is going, with the fade between not shown and
/// shown.
#[derive(Debug)]
struct Fading {
    preview: Preview,
    wanted: bool,
    from: f32,
    changed_at: u64,
}

impl Fading {
    /// How much of the preview shows at `now`.
    fn opacity(&self, now: u64) -> f32 {
        let t = now.saturating_sub(self.changed_at) as f32 / FADE as f32;
        let to = if self.wanted { 1.0 } else { 0.0 };
        self.from + (to - self.from) * ease_out(t)
    }

    /// Starts the fade towards `wanted` from where it is.
    fn go(&mut self, wanted: bool, now: u64) {
        if self.wanted != wanted {
            (self.from, self.changed_at, self.wanted) = (self.opacity(now), now, wanted);
        }
    }

    fn settled(&self, now: u64) -> bool {
        now.saturating_sub(self.changed_at) >= FADE
    }
}

/// The previews that show while a window is moved, with their opacities: the
/// wanted one fades in and the ones it replaced fade out (MIKSPEC-0110.R22).
#[derive(Debug, Default)]
pub(super) struct Shown {
    fading: Vec<Fading>,
    animating: bool,
}

/// How many previews show at once when they replace each other slowly: the
/// one that is wanted and the one that it replaced. Quicker changes show more
/// until the older ones have faded out.
const AT_ONCE: usize = 2;

impl Shown {
    /// Takes the preview that a release would give at `now`, or none, and
    /// returns the previews that show with how much of each. With
    /// `reduce_motion` they appear and go at once.
    pub(super) fn step(
        &mut self,
        preview: Option<Preview>,
        now: u64,
        reduce_motion: bool,
    ) -> Vec<(Preview, f32)> {
        for fading in &mut self.fading {
            let wanted = preview.as_ref() == Some(&fading.preview);
            fading.go(wanted, now);
        }
        if let Some(preview) = preview
            && !self.fading.iter().any(|f| f.preview == preview)
        {
            self.fading.push(Fading {
                preview,
                wanted: true,
                from: 0.0,
                changed_at: now,
            });
        }

        // What has gone is forgotten. Beyond `AT_ONCE` only the previews
        // that show nothing are dropped, so that none pops out while it
        // still shows; the rest leave by their own fade.
        self.fading
            .retain(|f| f.wanted || !(f.settled(now) || reduce_motion));
        while self.fading.len() > AT_ONCE {
            let Some(gone) = self
                .fading
                .iter()
                .position(|f| !f.wanted && f.opacity(now) <= 0.0)
            else {
                break;
            };
            self.fading.remove(gone);
        }
        self.animating = !reduce_motion && self.fading.iter().any(|f| !f.settled(now));

        self.fading
            .iter()
            .map(|f| {
                let opacity = match (reduce_motion, f.wanted) {
                    (true, wanted) => f32::from(u8::from(wanted)),
                    (false, _) => f.opacity(now),
                };
                (f.preview.clone(), opacity)
            })
            .filter(|(_, opacity)| *opacity > 0.0)
            .collect()
    }
}

/// The radius of the corners of an outline, in logical pixels: the compositor's
/// choice.
pub(super) const RADIUS: i32 = 10;

/// An outline to draw for a frame: its rectangle, the radius of its corners,
/// how much of it shows, and the window that it is drawn above
/// (MIKSPEC-0110.R22).
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub rect: Rect,
    pub radius: i32,
    pub opacity: f32,
    pub above: SurfaceId,
}

impl Server {
    /// What the commitment of the pending operation would give: for a
    /// window that is moved, the intent of the snap target under the pointer,
    /// as the release resolves it, and otherwise the intent of the arrows
    /// that are held (MIKSPEC-0110.R21, MIKSPEC-0110.R22).
    fn wanted_preview(&self) -> Option<Preview> {
        let (surface, intent) = match self.pointer.moving() {
            Some(moving) => {
                self.update_picker();
                let point = (self.pointer.x as i32, self.pointer.y as i32);
                (moving.surface, self.target_intent(&moving, point)?)
            }
            None => self
                .pending_intent()
                .or_else(|| self.picker_button_intent())?,
        };
        preview_of(&self.solver_state(), surface, intent)
    }

    /// The ghosts that show for a frame: the one that the pending operation
    /// gives and the one that it replaced, each with how much of it shows,
    /// and nothing while no operation is pending and the ghosts have gone.
    pub fn previews(&self) -> Vec<(Preview, f32)> {
        let wanted = self.wanted_preview();
        let mut shown = self.windows.tiles.preview.borrow_mut();
        shown.step(wanted, self.clock(), self.reduce_motion())
    }

    /// The outlines that the frame draws for the ghosts: one for each frame
    /// of each, drawn directly above the topmost window, so over all windows
    /// and below panels and layer surfaces. A frame that two ghosts share is
    /// drawn once, with the more of the two.
    pub fn outlines(&self) -> Vec<Outline> {
        let previews = self.previews();
        let Some(above) = self
            .windows()
            .iter()
            .rev()
            .find(|w| !w.minimized)
            .map(|w| w.surface)
        else {
            return Vec::new();
        };

        let mut out: Vec<Outline> = Vec::new();
        for (preview, opacity) in previews {
            for rect in preview.frames {
                match out.iter_mut().find(|o| o.rect == rect) {
                    Some(same) => same.opacity = same.opacity.max(opacity),
                    None => out.push(Outline {
                        rect,
                        radius: RADIUS,
                        opacity,
                        above,
                    }),
                }
            }
        }
        out
    }

    /// Whether a ghost waits to appear or is fading, so that frames must
    /// follow each other.
    pub fn previews_animating(&self) -> bool {
        self.windows.tiles.preview.borrow().animating
    }
}

#[cfg(test)]
mod tests {
    use super::super::grid::{Grid, Kind};
    use super::super::solve::{Group, Limits, Seat, Want, WindowState, cell::*};
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 1000,
        height: 600,
    };

    fn window(id: WindowId, group: Option<u32>, limits: Limits) -> WindowState {
        WindowState {
            id,
            frame: Rect {
                x: 100,
                y: 100,
                width: 300,
                height: 300,
            },
            limits,
            group,
            minimized: false,
            maximized: false,
            fullscreen: false,
        }
    }

    fn state(seats: &[(WindowId, u8)], free: &[WindowId]) -> State {
        let seats: Vec<Seat> = seats
            .iter()
            .map(|&(window, cells)| Seat { window, cells })
            .collect();
        let mut stack: Vec<WindowState> = seats
            .iter()
            .map(|s| window(s.window, Some(1), Limits::NONE))
            .collect();
        stack.extend(free.iter().map(|&id| window(id, None, Limits::NONE)));
        State {
            area: AREA,
            groups: group_of(seats),
            stack,
        }
    }

    fn group_of(seats: Vec<Seat>) -> Vec<Group> {
        let grid = Grid::new(Kind::Quarters, AREA);
        let group = Group { id: 1, grid, seats };
        vec![group]
            .into_iter()
            .filter(|g| !g.seats.is_empty())
            .collect()
    }

    fn place(cells: u8) -> Intent {
        Intent::Place(Want::quarters(cells))
    }

    #[test]
    fn a_free_window_that_takes_a_half_shows_the_region_that_it_gets() {
        let state = state(&[], &[1]);
        let grid = Grid::new(Kind::Quarters, AREA);
        let preview = preview_of(&state, 1, place(LEFT)).unwrap();
        assert_eq!(preview.frames, vec![grid.region_rect(LEFT, AREA)]);
    }

    #[test]
    fn an_exchange_shows_the_frames_of_both_windows() {
        let state = state(&[(1, UL), (2, UR)], &[]);
        let grid = Grid::new(Kind::Quarters, AREA);
        let preview = preview_of(&state, 1, place(UR)).unwrap();
        assert_eq!(
            preview.frames,
            vec![grid.region_rect(UR, AREA), grid.region_rect(UL, AREA)]
        );
    }

    #[test]
    fn what_is_shown_is_what_the_plan_of_the_commitment_gives() {
        let state = state(&[(1, LEFT), (2, UR), (3, LR)], &[]);
        let plan = solve::solve(&state, 1, place(RIGHT)).unwrap();
        let given: Vec<Rect> = plan.frames(&state).into_iter().map(|(_, r)| r).collect();
        assert!(given.len() > 1);
        assert_eq!(preview_of(&state, 1, place(RIGHT)).unwrap().frames, given);
    }

    #[test]
    fn a_maximization_shows_the_maximized_frame() {
        let mut state = state(&[], &[1]);
        state.stack[0].limits.min = (400, 300);
        let preview = preview_of(&state, 1, Intent::Maximize).unwrap();
        assert_eq!(
            preview.frames,
            vec![Server::maximized_frame(AREA, (400, 300))]
        );
    }

    #[test]
    fn nothing_is_shown_for_a_keep_or_for_an_intent_that_is_not_valid() {
        // The window already holds the region.
        let held = state(&[(1, LEFT)], &[]);
        assert_eq!(preview_of(&held, 1, place(LEFT)), None);

        // A region that breaks the limits of the window gives no placement.
        let mut wide = state(&[], &[1]);
        wide.stack[0].limits.min = (800, 0);
        assert_eq!(preview_of(&wide, 1, place(LEFT)), None);
        assert!(preview_of(&wide, 1, Intent::Maximize).is_some());
        assert_eq!(preview_of(&wide, 9, place(LEFT)), None);
    }

    fn preview(x: i32) -> Preview {
        Preview {
            frames: vec![Rect {
                x,
                y: 0,
                width: 100,
                height: 50,
            }],
        }
    }

    /// The previews that show, as their x and how much of each.
    fn opacity(shown: &mut Shown, now: u64, wanted: Option<i32>, reduce: bool) -> Vec<(i32, f32)> {
        shown
            .step(wanted.map(preview), now, reduce)
            .into_iter()
            .map(|(p, o)| (p.frames[0].x, o))
            .collect()
    }

    fn only(shown: &mut Shown, now: u64, wanted: Option<i32>) -> f32 {
        opacity(shown, now, wanted, false)
            .first()
            .map_or(0.0, |&(_, o)| o)
    }

    #[test]
    fn a_preview_fades_in_and_out_over_the_time_of_the_animations() {
        let mut shown = Shown::default();
        assert!(opacity(&mut shown, 0, None, false).is_empty());

        // It starts at nothing, follows the ease-out curve and is whole after
        // 200 milliseconds (MIKSPEC-0110.R22).
        assert_eq!(only(&mut shown, 1_000, Some(1)), 0.0);
        assert!(shown.animating);
        let half = only(&mut shown, 1_100, Some(1));
        assert!((half - ease_out(0.5)).abs() < 1e-6, "{half}");
        assert_eq!(only(&mut shown, 1_200, Some(1)), 1.0);
        assert!(!shown.animating);

        // It goes the same way, and is gone when the fade ends.
        assert_eq!(only(&mut shown, 1_300, None), 1.0);
        assert!(shown.animating);
        let later = only(&mut shown, 1_400, None);
        assert!(later < 1.0 && later > 0.0);
        assert_eq!(only(&mut shown, 1_500, None), 0.0);
        assert!(shown.fading.is_empty() && !shown.animating);
    }

    #[test]
    fn another_preview_fades_in_while_the_old_one_fades_out() {
        let mut shown = Shown::default();
        only(&mut shown, 0, Some(1));
        assert_eq!(only(&mut shown, 200, Some(1)), 1.0);

        // The old one goes down from where it is and the new one comes up
        // from nothing (MIKSPEC-0110.R22).
        let at_start = opacity(&mut shown, 250, Some(2), false);
        assert_eq!(at_start, vec![(1, 1.0)]);
        let halfway = opacity(&mut shown, 350, Some(2), false);
        let [(1, old), (2, new)] = halfway[..] else {
            panic!("{halfway:?}");
        };
        assert!((old - (1.0 - ease_out(0.5))).abs() < 1e-6, "{old}");
        assert!((new - ease_out(0.5)).abs() < 1e-6, "{new}");

        // When the fade ends only the new one is left.
        let later = opacity(&mut shown, 450, Some(2), false);
        assert_eq!(later, vec![(2, 1.0)]);
    }

    #[test]
    fn a_preview_that_would_be_a_third_is_never_removed_while_it_shows() {
        let mut shown = Shown::default();
        let mut last = Vec::new();
        for (now, x) in [(0, 1), (60, 2), (120, 3), (180, 1)] {
            let now_shown = opacity(&mut shown, now, Some(x), false);
            for &(id, before) in &last {
                // A preview that showed does not vanish before it is faded out.
                let after = now_shown.iter().find(|&&(i, _)| i == id).map(|&(_, o)| o);
                assert!(after.is_some() || before == 0.0, "{id} popped at {now}");
            }
            last = now_shown;
        }
        // Once the fades end, only the wanted one is left.
        let later = opacity(&mut shown, 600, Some(1), false);
        assert_eq!(later, vec![(1, 1.0)]);
    }

    #[test]
    fn a_preview_that_comes_back_while_it_goes_fades_in_from_where_it_is() {
        let mut shown = Shown::default();
        only(&mut shown, 0, Some(1));
        only(&mut shown, 200, Some(1));
        only(&mut shown, 300, None);
        let low = only(&mut shown, 400, None);
        let back = only(&mut shown, 400, Some(1));
        assert!((back - low).abs() < 1e-6);
        assert!(only(&mut shown, 500, Some(1)) > back);
    }

    #[test]
    fn with_reduced_motion_a_preview_appears_and_goes_at_once() {
        let mut shown = Shown::default();
        assert_eq!(opacity(&mut shown, 1_000, Some(1), true), vec![(1, 1.0)]);
        assert!(!shown.animating);

        // Another one replaces it at once, and none leaves none.
        assert_eq!(opacity(&mut shown, 1_001, Some(2), true), vec![(2, 1.0)]);
        assert!(opacity(&mut shown, 1_002, None, true).is_empty());
        assert!(shown.fading.is_empty() && !shown.animating);
    }
}

#[cfg(test)]
mod pointer_tests {
    use super::super::windows::tests::toplevel;
    use super::super::xdg::XdgState;
    use super::*;
    use crate::settings::{File, Layers, User};

    fn server(windows: &[SurfaceId]) -> Server {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        for &id in windows {
            toplevel(&mut server, id, 10 + id, (400, 300));
            let xdg = XdgState::windowed(None, false);
            server.surfaces.get_mut(&id).unwrap().xdg = Some(xdg);
        }
        server
    }

    fn frame(server: &Server, id: SurfaceId) -> Rect {
        let windows = server.windows();
        windows.iter().find(|w| w.surface == id).unwrap().frame
    }

    /// The window 2 is held over the left edge of the output, where the
    /// window 1 holds the right half.
    fn over_the_left_edge() -> Server {
        let mut server = server(&[1, 2]);
        server.snap(1, super::super::solve::cell::RIGHT);
        server.set_clock(1_000);
        server.pointer_motion(500.0, 300.0, 1);
        server.start_move(2, 0x110);
        server.pointer_motion(0.0, 400.0, 2);
        server
    }

    #[test]
    fn a_ghost_shows_the_frame_that_the_release_gives() {
        let mut server = over_the_left_edge();
        assert!(server.previews().is_empty());
        assert!(server.previews_animating());
        server.set_clock(1_200);
        let shown = server.previews();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].1, 1.0);
        assert!(!server.previews_animating());

        assert!(server.end_move(0x110));
        assert_eq!(shown[0].0.frames, vec![frame(&server, 2)]);
    }

    #[test]
    fn the_ghost_is_drawn_above_the_top_window_as_an_outline() {
        let mut server = over_the_left_edge();
        server.outlines();
        server.set_clock(1_200);
        let outlines = server.outlines();
        assert_eq!(outlines.len(), 1);
        let top = server.windows().last().unwrap().surface;
        assert_eq!(outlines[0].above, top);
        assert_eq!(outlines[0].opacity, 1.0);
        assert_eq!(outlines[0].radius, RADIUS);
    }

    #[test]
    fn the_ghost_fades_when_the_pointer_leaves_the_target_and_when_the_move_ends() {
        let mut server = over_the_left_edge();
        server.previews();
        server.set_clock(1_200);
        assert_eq!(server.previews().len(), 1);

        // Away from every target nothing is wanted: the ghost goes down
        // from the moment that a frame sees it.
        server.pointer_motion(500.0, 300.0, 3);
        server.previews();
        server.set_clock(1_300);
        let going = server.previews();
        assert!(going[0].1 < 1.0 && going[0].1 > 0.0);
        server.set_clock(1_400);
        assert!(server.previews().is_empty() && !server.previews_animating());

        // The end of the move does the same.
        server.pointer_motion(0.0, 400.0, 4);
        server.previews();
        server.set_clock(1_600);
        assert_eq!(server.previews().len(), 1);
        assert!(server.end_move(0x110));
        server.previews();
        server.set_clock(1_700);
        assert!(server.previews()[0].1 < 1.0);
        server.set_clock(1_800);
        assert!(server.previews().is_empty());
    }

    #[test]
    fn nothing_shows_while_no_window_is_moved() {
        let mut server = server(&[1]);
        server.set_clock(1_000);
        server.pointer_motion(0.0, 400.0, 1);
        assert!(server.previews().is_empty() && server.outlines().is_empty());
        assert!(!server.previews_animating());
    }

    #[test]
    fn the_ghost_of_a_window_that_holds_the_target_slot_is_not_shown() {
        let mut server = server(&[1]);
        server.snap(1, super::super::solve::cell::LEFT);
        server.set_clock(1_000);
        server.pointer_motion(500.0, 300.0, 1);
        server.start_move(1, 0x110);
        server.pointer_motion(0.0, 400.0, 2);
        assert!(server.previews().is_empty());
        assert!(!server.previews_animating());
    }

    #[test]
    fn with_reduce_motion_the_ghost_shows_at_once() {
        let mut server = over_the_left_edge();
        let mut layers = Layers::default();
        layers.set_user(
            File::Accessibility,
            User::Present([("reduce_motion", "true".to_string())].into()),
        );
        server.set_settings(layers, &[]);
        assert!(server.reduce_motion());
        assert_eq!(server.previews()[0].1, 1.0);
        assert!(!server.previews_animating());
    }
}
