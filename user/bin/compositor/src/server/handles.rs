//! The handles on the gaps of tile groups (MIKSPEC-0074.R39): a press at a
//! gap, or within a few pixels of it, drags the handle, which changes the
//! ratio of the split that the gap belongs to, so that the windows beside it
//! are resized together.

use super::layout::Direction;
use super::seat::Grab;
use super::{Rect, Server, SurfaceId};

/// How wide the area of a handle is across its gap, in logical pixels
/// (MIKSPEC-0074.R55).
pub(super) const AREA: i32 = 20;

/// How wide the fill over a gap is across it, in logical pixels
/// (MIKSPEC-0074.R55).
const FILL: i32 = 16;

/// How near to a gap a press starts the drag of its handle: the distance
/// that widens a gap to `AREA` across, on each side of it.
const NEAR: i32 = (AREA - super::layout::GAP) / 2;

/// How far a keyboard move of a split goes, in logical pixels.
const STEP: i32 = 24;

/// How long a pointer must stay near a gap before the fill over it fades in,
/// the time of the fade, and how long a keyboard rearrangement of a split
/// lasts after its last key, in milliseconds (MIKSPEC-0074.R39,
/// MIKSPEC-0074.R24).
const DELAY: u64 = 200;
const FADE: u64 = 200;
const KEYBOARD: u64 = 1_000;

/// The evdev code of the primary button.
const BTN_LEFT: u32 = 0x110;

/// The gap that a fill covers: the group and the path of its split.
pub(super) type Key = (u32, Vec<bool>);

/// What the fill over a gap is doing: which gap it is over, whether the
/// trigger holds, and the fade between not shown and shown.
#[derive(Debug, Default)]
pub(super) struct Hover {
    key: Option<Key>,
    trigger: bool,
    since: u64,
    target: bool,
    changed_at: u64,
    from: f32,
    /// The gap of a keyboard rearrangement and when it ends.
    pub(super) keyboard: Option<(Key, u64)>,
    animating: bool,
}

/// The ease-out curve of MIKSPEC-0074.R24 at `t`, from 0 to 1.
fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

impl Hover {
    /// How much of the fill shows at `now`.
    fn opacity(&self, now: u64) -> f32 {
        let t = now.saturating_sub(self.changed_at) as f32 / FADE as f32;
        let to = if self.target { 1.0 } else { 0.0 };
        self.from + (to - self.from) * ease_out(t)
    }

    /// Takes the trigger of the frame at `now`: the gap that it is at, if it
    /// is at one, and whether it shows at once (the drag of the handle or a
    /// keyboard rearrangement), and returns how much of the fill shows and
    /// for which gap.
    fn step(&mut self, trigger: Option<(Key, bool)>, now: u64) -> Option<(Key, f32)> {
        let mut immediate = false;
        match trigger {
            Some((key, now_at_once)) => {
                immediate = now_at_once;
                if self.key.as_ref() != Some(&key) {
                    // Another gap: the fill starts again, and the old one
                    // does not wait to go (MIKSPEC-0074.R39).
                    self.key = Some(key);
                    (self.target, self.from, self.changed_at) = (false, 0.0, now);
                    self.trigger = false;
                }
                if !self.trigger {
                    (self.trigger, self.since) = (true, now);
                }
            }
            None => self.trigger = false,
        }

        let want = self.trigger && (immediate || now >= self.since + DELAY);
        if want != self.target {
            self.from = self.opacity(now);
            (self.target, self.changed_at) = (want, now);
        }
        let opacity = self.opacity(now);
        let settled = now.saturating_sub(self.changed_at) >= FADE;
        self.animating = (self.trigger && !self.target) || !settled;
        if !self.target && settled && !self.trigger {
            self.key = None;
        }
        self.key.clone().map(|k| (k, opacity))
    }
}

/// A fill that the compositor draws over the gap of a tile group: the part
/// of the haze at its place with its shadow and the indicator of the
/// handle, as one layer above the windows of the group
/// (MIKSPEC-0074.R39).
#[derive(Clone, Debug, PartialEq)]
pub struct Fill {
    pub rect: Rect,
    pub vertical: bool,
    /// The window that the fill lies directly above.
    pub above: SurfaceId,
    pub opacity: f32,
}

/// A handle that the pointer drags.
#[derive(Clone, Debug)]
pub(super) struct Handle {
    pub group: u32,
    path: Vec<bool>,
    direction: Direction,
    pub button: u32,
}

/// The rectangle of a gap widened to `across` pixels across and centered on
/// it, along its whole length.
fn widened(rect: Rect, vertical: bool, across: i32) -> Rect {
    if vertical {
        let extra = (across - rect.width).max(0);
        Rect {
            x: rect.x - extra / 2,
            width: rect.width + extra,
            ..rect
        }
    } else {
        let extra = (across - rect.height).max(0);
        Rect {
            y: rect.y - extra / 2,
            height: rect.height + extra,
            ..rect
        }
    }
}

/// Whether `point` lies in `rect` grown by `slop` on every side.
fn near(rect: Rect, point: (i32, i32), slop: i32) -> bool {
    point.0 >= rect.x - slop
        && point.0 < rect.x + rect.width + slop
        && point.1 >= rect.y - slop
        && point.1 < rect.y + rect.height + slop
}

impl Server {
    /// The gap of a tile group within `slop` of `point`, with the group and
    /// the path of its split, unless a window that is not of the group lies
    /// above the group at `point` (MIKSPEC-0074.R39).
    fn handle_at(&self, point: (i32, i32), slop: i32) -> Option<(u32, Vec<bool>, Direction)> {
        let stack = self.windows();

        // Where the areas of two handles overlap, as at a crossing or a
        // junction of splits, the handle whose centre line is nearest to the
        // point has it, and of two equally near the one of the split
        // nearest the root (MIKSPEC-0074.R50).
        let mut best: Option<(i32, usize, u32, Vec<bool>, Direction)> = None;
        for (group, gap) in self.windows.tiles.handle_gaps(self.work_area()) {
            if !near(gap.rect, point, slop) {
                continue;
            }
            let members = self.windows.tiles.members(group);
            // A group with a maximized or fullscreen window has no handle in
            // reach: that window covers the others.
            let covering = members.iter().any(|m| {
                self.surfaces
                    .get(m)
                    .and_then(|s| s.xdg.as_ref())
                    .is_some_and(|x| x.maximized || x.fullscreen)
            });
            if covering {
                continue;
            }
            let top = stack.iter().rposition(|w| members.contains(&w.surface));
            let covered = top.is_some_and(|top| {
                stack[top + 1..].iter().any(|w| {
                    !w.minimized && !members.contains(&w.surface) && near(w.frame, point, 0)
                })
            });
            if covered {
                continue;
            }

            // Twice the distance from the point to the centre line.
            let away = match gap.direction {
                Direction::Vertical => (2 * point.0 - (2 * gap.rect.x + gap.rect.width)).abs(),
                Direction::Horizontal => (2 * point.1 - (2 * gap.rect.y + gap.rect.height)).abs(),
            };
            let key = (away, gap.path.len());
            if best.as_ref().is_none_or(|b| key < (b.0, b.1)) {
                best = Some((away, gap.path.len(), group, gap.path, gap.direction));
            }
        }
        best.map(|(_, _, group, path, direction)| (group, path, direction))
    }

    /// The fills over the gaps of tile groups for a frame, which are drawn
    /// above the windows of their group and below those above it
    /// (MIKSPEC-0074.R39).
    pub fn fills(&self) -> Vec<Fill> {
        let now = self.clock();
        let point = (self.pointer.x as i32, self.pointer.y as i32);

        let mut hover = self.windows.tiles.hover.borrow_mut();
        let trigger = if let Some(h) = self.pointer.handle() {
            Some(((h.group, h.path.clone()), true))
        } else if let Some((key, until)) = hover.keyboard.clone().filter(|(_, u)| *u > now) {
            let _ = until;
            Some((key, true))
        } else {
            self.handle_at(point, NEAR)
                .map(|(group, path, _)| ((group, path), false))
        };
        let Some((key, opacity)) = hover.step(trigger, now) else {
            return Vec::new();
        };
        if opacity <= 0.0 {
            return Vec::new();
        }

        let area = self.work_area();
        let gaps = self.windows.tiles.gaps(area);
        let Some((_, gap)) = gaps
            .into_iter()
            .find(|(g, gap)| *g == key.0 && gap.path == key.1)
        else {
            return Vec::new();
        };

        let members = self.windows.tiles.members(key.0);
        let stack = self.windows();
        let Some(top) = stack.iter().rev().find(|w| members.contains(&w.surface)) else {
            return Vec::new();
        };
        vec![Fill {
            rect: widened(gap.rect, gap.direction == Direction::Vertical, FILL),
            vertical: gap.direction == Direction::Vertical,
            above: top.surface,
            opacity,
        }]
    }

    /// Whether a fill is waiting to appear or is fading, so that frames must
    /// follow each other.
    pub fn fills_animating(&self) -> bool {
        self.windows.tiles.hover.borrow().animating
    }

    /// Starts the drag of the handle that a press of `button` is at, and
    /// says whether it did, which no client gets.
    pub(super) fn press_handle(&mut self, button: u32) -> bool {
        if button != BTN_LEFT || self.grabbing() {
            return false;
        }
        let point = (self.pointer.x as i32, self.pointer.y as i32);
        let Some((group, path, direction)) = self.handle_at(point, NEAR) else {
            return false;
        };

        self.pointer.grab = Some(Grab::Handle(Handle {
            group,
            path,
            direction,
            button,
        }));
        self.leave_pointer_focus();
        true
    }

    /// The minimum size that the client of `surface` set.
    fn min_size_of(&self, surface: SurfaceId) -> (i32, i32) {
        let xdg = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref());
        xdg.map_or((0, 0), |x| x.min_size)
    }

    /// Moves the gap that the pointer drags to the pointer, and resizes the
    /// windows of its group to the slots that follow, and says whether a
    /// handle is dragged.
    pub(super) fn handle_with_pointer(&mut self) -> bool {
        let Some(handle) = self.pointer.handle().cloned() else {
            return false;
        };
        let to = match handle.direction {
            Direction::Vertical => self.pointer.x,
            Direction::Horizontal => self.pointer.y,
        };

        let area = self.work_area();
        let min = |surface| self.min_size_of(surface);
        let changed = self
            .windows
            .tiles
            .drag(handle.group, &handle.path, to, area, &min);
        if changed {
            for id in self.windows.tiles.members(handle.group) {
                self.fit_to_slot(id);
            }
        }
        true
    }

    /// Moves the split around the window of `surface` by 24 logical pixels
    /// toward the start of the group for Left and Up and toward its end for
    /// Right and Down, and says whether it changed (MIKSPEC-0074.R39).
    pub(super) fn move_split(
        &mut self,
        surface: SurfaceId,
        direction: Direction,
        back: bool,
    ) -> bool {
        let Some(slot) = self.with_window(surface, |w| w.place.slot()).flatten() else {
            return false;
        };
        let area = self.work_area();
        let min = |id| self.min_size_of(id);
        let delta = if back { -STEP } else { STEP };

        let Some((group, path)) = self.windows.tiles.nudge(slot, direction, delta, area, &min)
        else {
            return false;
        };
        let until = self.clock() + KEYBOARD;
        self.windows.tiles.hover.borrow_mut().keyboard = Some(((group, path), until));
        for id in self.windows.tiles.members(group) {
            self.fit_to_slot(id);
            self.send_final_size(id);
        }
        true
    }

    /// Ends the drag of a handle when `button` is the button that dragged it,
    /// and says whether it did. The clients of the windows are told their
    /// final sizes at once (MIKSPEC-0074.R30).
    pub(super) fn end_handle(&mut self, button: u32) -> bool {
        if self.pointer.handle().is_none_or(|h| h.button != button) {
            return false;
        }
        self.finish_grab();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::tiles::tests::grouped;
    use super::*;

    fn frame(server: &Server, surface: SurfaceId) -> Rect {
        server
            .windows()
            .into_iter()
            .find(|w| w.surface == surface)
            .unwrap()
            .frame
    }

    /// The server of the group of the windows 1 and 3, fitted to their
    /// slots, with the window 2 below them.
    fn fitted() -> Server {
        let mut server = grouped();
        for id in [1, 3] {
            server.fit_to_slot(id);
        }
        server
    }

    #[test]
    fn the_area_of_a_handle_is_20_pixels_across_its_gap() {
        let mut server = fitted();
        // The gap is at 637 to 643, so its area is at 630 to 650.
        for (x, handle) in [(630.0, true), (649.0, true), (629.0, false), (650.0, false)] {
            server.pointer_motion(x, 400.0, 1);
            server.pointer_button(BTN_LEFT, true, 2);
            assert_eq!(server.pointer.handle().is_some(), handle, "{x}");
            server.pointer_button(BTN_LEFT, false, 3);
            assert!(server.pointer.handle().is_none());
        }
    }

    #[test]
    fn the_loss_of_the_device_that_drags_a_handle_ends_the_drag() {
        let mut server = fitted();
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button_of("mouse", BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_some());

        server.pointer_device_gone("mouse", 3);
        assert!(server.pointer.handle().is_none());
        assert!(!server.grabbing());
    }

    #[test]
    fn a_gap_next_to_an_empty_slot_has_no_handle() {
        let mut server = fitted();
        let slot = server.with_window(3, |w| w.place.slot()).flatten().unwrap();
        server.windows.tiles.vacate(slot);

        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_none());
        server.pointer_button(BTN_LEFT, false, 3);
    }

    #[test]
    fn at_a_junction_the_handle_whose_centre_line_is_nearest_has_the_press() {
        use super::super::layout::{Layout, Preset};
        use super::super::tiles::Slot;
        use super::super::windows::tests::toplevel;
        let mut server = Server::new();
        server.set_screen((1280, 800));
        for (id, buffer) in [(1, 10), (2, 11), (3, 12), (4, 13)] {
            toplevel(&mut server, id, buffer, (400, 300));
            let xdg = super::super::xdg::XdgState::windowed(None, false);
            server.surfaces.get_mut(&id).unwrap().xdg = Some(xdg);
        }
        let area = server.work_area();
        let group = server
            .windows
            .tiles
            .create(Layout::new(Preset::Quarters, area));
        for (id, index) in [(1, 0), (2, 1), (3, 2), (4, 3)] {
            let slot = Slot { group, index };
            server.windows.tiles.put(slot, id);
            server.with_window(id, |w| w.place.tile(slot, w.frame));
            server.fit_to_slot(id);
        }

        let gaps = server.windows.tiles.gaps(area);
        let vertical = gaps
            .iter()
            .find(|(_, g)| g.direction == Direction::Vertical)
            .unwrap();
        let horizontal = gaps
            .iter()
            .find(|(_, g)| g.direction == Direction::Horizontal && g.rect.x < vertical.1.rect.x)
            .unwrap();
        let x = vertical.1.rect.x + vertical.1.rect.width / 2;
        let y = horizontal.1.rect.y + horizontal.1.rect.height / 2;

        // 2 pixels from the horizontal centre line and 8 from the vertical
        // one, the horizontal gap's handle has it; the other way round, the
        // vertical gap's.
        let hit = |server: &Server, x, y| server.handle_at((x, y), NEAR).map(|h| h.2);
        assert_eq!(hit(&server, x - 8, y + 2), Some(Direction::Horizontal));
        assert_eq!(hit(&server, x - 2, y + 8), Some(Direction::Vertical));
    }

    #[test]
    fn a_gap_is_widened_to_the_fill_across_and_centered() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        assert_eq!(
            widened(rect(637, 6, 6, 788), true, FILL),
            rect(632, 6, 16, 788)
        );
        assert_eq!(
            widened(rect(6, 400, 600, 6), false, FILL),
            rect(6, 395, 600, 16)
        );
        // A gap that is wider already stays as it is.
        assert_eq!(
            widened(rect(100, 6, 30, 788), true, FILL),
            rect(100, 6, 30, 788)
        );
    }

    #[test]
    fn a_fill_waits_200_ms_and_then_fades_in_over_200_ms() {
        let key: Key = (1, vec![]);
        let mut hover = Hover::default();
        let at = |hover: &mut Hover, now| hover.step(Some((key.clone(), false)), now).map(|k| k.1);
        assert_eq!(at(&mut hover, 1_000), Some(0.0));
        assert_eq!(at(&mut hover, 1_199), Some(0.0));
        assert!(hover.animating);
        // The trigger has lasted 200 ms: the fade starts.
        assert_eq!(at(&mut hover, 1_200), Some(0.0));
        let half = at(&mut hover, 1_300).unwrap();
        assert!(half > 0.5 && half < 1.0, "{half}");
        assert_eq!(at(&mut hover, 1_400), Some(1.0));
        assert!(!hover.animating);
    }

    #[test]
    fn a_drag_shows_the_fill_at_once_and_a_lapsed_trigger_fades_it_out() {
        let key: Key = (1, vec![]);
        let mut hover = Hover::default();
        hover.step(Some((key.clone(), true)), 5_000);
        let shown = hover.step(Some((key.clone(), true)), 5_200).unwrap().1;
        assert_eq!(shown, 1.0);
        // No trigger: no waiting, the fade out starts and the gap is forgotten.
        let fading = hover.step(None, 5_300).unwrap().1;
        assert!(fading == 1.0);
        let less = hover.step(None, 5_400).unwrap().1;
        assert!(less < 1.0 && less > 0.0, "{less}");
        assert_eq!(hover.step(None, 5_500).map(|k| k.1), None);
        assert!(!hover.animating);
    }

    #[test]
    fn dragging_a_gap_resizes_the_windows_beside_it_together() {
        let mut server = fitted();
        assert_eq!(
            frame(&server, 1),
            Rect {
                x: 6,
                y: 6,
                width: 631,
                height: 788
            }
        );
        // The gap is at 637 to 643; a press within 7 pixels of it is the
        // handle's, even on the edge of a window.
        server.pointer_motion(634.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_some());

        server.pointer_motion(400.0, 400.0, 3);
        assert_eq!(frame(&server, 1).width, 400 - 3 - 6);
        assert_eq!(frame(&server, 3).x, 400 + 3);
        assert_eq!(frame(&server, 3).width, 1280 - 6 - 403);
        server.pointer_button(BTN_LEFT, false, 4);
        assert!(server.pointer.handle().is_none());
    }

    fn chord(server: &mut Server, keys: &[u32]) {
        for &key in keys {
            server.keyboard_key(key, true, 0, Default::default());
        }
        for &key in keys.iter().rev() {
            server.keyboard_key(key, false, 0, Default::default());
        }
    }

    #[test]
    fn super_ctrl_and_an_arrow_move_the_split_of_the_focused_window_by_24_pixels() {
        let mut server = fitted();
        server.focus_keyboard(Some(1));
        chord(&mut server, &[125, 29, 106]);
        assert_eq!(frame(&server, 1).width, 631 + 24);
        assert_eq!(frame(&server, 3).x, 643 + 24);
        chord(&mut server, &[125, 29, 105]);
        chord(&mut server, &[125, 29, 105]);
        assert_eq!(frame(&server, 1).width, 631 - 24);
        // The window on the other side moves the same split the same way.
        server.focus_keyboard(Some(3));
        chord(&mut server, &[125, 29, 106]);
        assert_eq!(frame(&server, 1).width, 631);
        // Up and Down have no horizontal split to move here.
        chord(&mut server, &[125, 29, 108]);
        assert_eq!(frame(&server, 1).width, 631);
        assert_eq!(frame(&server, 1).height, 788);
    }

    #[test]
    fn a_press_far_from_a_gap_is_not_a_handle() {
        let mut server = fitted();
        server.pointer_motion(500.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_none());
        server.pointer_button(BTN_LEFT, false, 3);
        server.pointer_motion(648.0, 400.0, 4);
        server.pointer_button(BTN_LEFT, true, 5);
        assert!(server.pointer.handle().is_none());
    }

    #[test]
    fn a_window_that_is_not_of_the_group_above_it_keeps_the_press() {
        let mut server = fitted();
        server.raise(2);
        server.move_window(2, 600, 300);
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_none());
    }

    #[test]
    fn the_handle_stops_where_a_window_keeps_its_minimum_size() {
        let mut server = fitted();
        server
            .surfaces
            .get_mut(&3)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .min_size = (500, 0);
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        server.pointer_motion(1200.0, 400.0, 3);
        assert_eq!(frame(&server, 3).width, 500);
        server.pointer_button(BTN_LEFT, false, 4);
    }
}
