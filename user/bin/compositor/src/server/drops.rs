//! Where a window goes when the user releases it after a move
//! (MIKSPEC-0074.R63): into its own slot again, into the slot of a tile group
//! under the pointer, into half of such a slot, or nowhere.

use super::layout::Direction;
use super::tiles::Slot;
use super::{Rect, Server, SurfaceId};

/// The height of the top of a slot over which a released window takes the
/// slot, in logical pixels.
const TOP: i32 = 32;

/// A group of the output has at most this many slots to be divided.
const DIVIDABLE_BELOW: usize = 4;

/// Where in a slot a point lies, for the rules of a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// The top 32 pixels of the slot, or the slot when it is empty.
    Take,
    /// The left, right or lower band, which divide the slot.
    Left,
    Right,
    Lower,
    /// Nowhere that a rule covers.
    Elsewhere,
}

/// The part of the slot `rect` that `point` lies in, when the slot has a
/// window (`empty` false) or none: the top, then the bands of the left and
/// right quarter of its width over its whole height and the lower quarter of
/// its height between them.
pub(super) fn part_at(rect: Rect, point: (i32, i32), empty: bool) -> Part {
    let (x, y) = (point.0 - rect.x, point.1 - rect.y);
    if empty || y < TOP {
        return Part::Take;
    }
    if x < rect.width / 4 {
        Part::Left
    } else if x >= rect.width - rect.width / 4 {
        Part::Right
    } else if y >= rect.height - rect.height / 4 {
        Part::Lower
    } else {
        Part::Elsewhere
    }
}

/// What the release of a moved window does where no snap target is
/// (MIKSPEC-0074.R63).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Release {
    /// The window keeps the slot that it holds.
    Keep,
    /// The window leaves its group, keeping the frame that it has.
    Leave,
    /// The window takes the slot, exchanging with the window that holds it.
    Take(Slot),
    /// The window splits the slot and takes the part given by `Part`.
    Divide(Slot, Part),
}

impl Server {
    /// The slot of a tile group at `point` and its rectangle, the one of the
    /// group whose window lies highest first.
    fn slot_at(&self, point: (i32, i32)) -> Option<(Slot, Rect)> {
        let area = self.work_area();
        let order: Vec<SurfaceId> = self.windows().iter().map(|w| w.surface).collect();
        let height = |slot: Slot| {
            let members = self.windows.tiles.members(slot.group);
            order.iter().rposition(|s| members.contains(s))
        };

        let mut found: Vec<(Slot, Rect)> = self
            .windows
            .tiles
            .all(area)
            .into_iter()
            .filter(|(_, r)| {
                point.0 >= r.x
                    && point.0 < r.x + r.width
                    && point.1 >= r.y
                    && point.1 < r.y + r.height
            })
            .collect();
        found.sort_by_key(|(slot, _)| std::cmp::Reverse(height(*slot)));
        found.into_iter().next()
    }

    /// Fits the window of `surface` to the slot that it holds: its frame
    /// and its client's size.
    pub(super) fn fit_to_slot(&mut self, surface: SurfaceId) {
        let Some(slot) = self.with_window(surface, |w| w.place.slot()).flatten() else {
            return;
        };
        // A maximized or fullscreen window keeps its slot, not its frame.
        let covering = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .is_some_and(|x| x.maximized || x.fullscreen);
        if covering {
            return;
        }
        let min = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .map_or((0, 0), |x| x.min_size);

        if let Some(frame) = self.slot_frame(slot, min) {
            self.set_frame(surface, frame);
            self.ask_size(surface, (frame.width, frame.height));
        }
    }

    /// Takes the window of `surface` out of its slot without ending the
    /// slot's hold, which another window has taken: it keeps the frame that
    /// it has, and not the one that it had before it was snapped
    /// (MIKSPEC-0074.R65).
    fn free_from_slot(&mut self, surface: SurfaceId) {
        self.with_window(surface, |w| w.place.reset());
    }

    /// Puts the window of `surface` in `slot` of a group, which keeps the
    /// frame it has to restore.
    pub(super) fn hold(&mut self, surface: SurfaceId, slot: Slot) {
        self.windows.tiles.put(slot, surface);
        self.with_window(surface, |w| w.place.tile(slot, w.frame));
    }

    /// The window of `surface` takes `slot`, and the window that was in it,
    /// if any, the slot that the first held or, if it held none, leaves its
    /// group (MIKSPEC-0074.R63).
    pub(super) fn take_slot(&mut self, surface: SurfaceId, slot: Slot) {
        let held = self.with_window(surface, |w| w.place.slot()).flatten();
        let occupant = self.windows.tiles.occupant(slot).filter(|&o| o != surface);

        self.hold(surface, slot);
        match (occupant, held) {
            (Some(other), Some(old)) => {
                self.hold(other, old);
                self.fit_to_slot(other);
            }
            (Some(other), None) => self.free_from_slot(other),
            (None, Some(old)) => self.windows.tiles.vacate(old),
            (None, None) => {}
        }
        self.fit_to_slot(surface);
    }

    /// Divides the slot `slot`, which has a window, by the band `part`: the
    /// window of `surface` takes the part on the side of the band, which is
    /// the first part for the left band and the second for the others, and
    /// the slot that it held stays empty. The other part is kept for the
    /// window that held `slot` (MIKSPEC-0074.R63).
    fn divide_slot(&mut self, surface: SurfaceId, slot: Slot, part: Part) {
        let direction = match part {
            Part::Lower => Direction::Horizontal,
            _ => Direction::Vertical,
        };
        self.carve_slot(surface, slot, direction, part == Part::Left);
    }

    /// Divides the slot `slot` in two by `direction`, and the window of
    /// `surface` takes the first part when `first` is set and the second
    /// otherwise. The slot that it held stays empty, and the other part is
    /// kept for the window that held `slot`, if there was one.
    pub(super) fn carve_slot(
        &mut self,
        surface: SurfaceId,
        slot: Slot,
        direction: Direction,
        first: bool,
    ) {
        let occupant = self.windows.tiles.occupant(slot);
        if let Some(held) = self.with_window(surface, |w| w.place.untile()).flatten() {
            self.windows.tiles.vacate(held);
        }

        let Some(moved) = self.windows.tiles.split(slot, direction) else {
            return;
        };
        for (id, at) in moved {
            self.with_window(id, |w| w.place.tile(at, w.frame));
        }

        let group = slot.group;
        let first_part = Slot {
            group,
            index: slot.index,
        };
        let second_part = Slot {
            group,
            index: slot.index + 1,
        };
        if first {
            // The window that held the slot goes to the second part.
            if let Some(other) = occupant {
                self.hold(other, second_part);
            }
            self.hold(surface, first_part);
        } else {
            self.hold(surface, second_part);
        }
        for id in self.windows.tiles.members(group) {
            self.fit_to_slot(id);
        }
    }

    /// Applies the rules of a release of the window of `surface` with the
    /// pointer at `point` where no snap target is (MIKSPEC-0074.R63).
    pub(super) fn drop_on_slots(&mut self, surface: SurfaceId, point: (i32, i32), torn: bool) {
        match self.release_at(surface, point, torn) {
            Release::Keep => self.fit_to_slot(surface),
            Release::Leave => self.leave_group(surface),
            Release::Take(slot) => self.take_slot(surface, slot),
            Release::Divide(slot, part) => self.divide_slot(surface, slot, part),
        }
        // A window that got a slot goes next to the windows of its group
        // (MIKSPEC-0074.R66).
        self.gather_group(surface);
    }

    /// What a release of the window of `surface` with the pointer at
    /// `point` does where no snap target is, without doing it
    /// (MIKSPEC-0074.R63).
    pub(super) fn release_at(&self, surface: SurfaceId, point: (i32, i32), torn: bool) -> Release {
        let held = self.with_window(surface, |w| w.place.slot()).flatten();
        let stays = if held.is_some() && !torn {
            Release::Keep
        } else {
            Release::Leave
        };
        let Some((slot, rect)) = self.slot_at(point) else {
            return stays;
        };

        // Over the top or a band of the slot that it holds, the window keeps
        // it. Over the middle, an untorn window keeps it and a torn one
        // leaves its group.
        if Some(slot) == held {
            let keep = part_at(rect, point, false) != Part::Elsewhere || !torn;
            return if keep { Release::Keep } else { Release::Leave };
        }
        let occupant = self.windows.tiles.occupant(slot);
        let part = part_at(rect, point, occupant.is_none());
        let dividable = self.windows.tiles.slot_count(slot.group) < DIVIDABLE_BELOW;

        match part {
            Part::Take => Release::Take(slot),
            Part::Left | Part::Right | Part::Lower if dividable => Release::Divide(slot, part),
            _ => stays,
        }
    }

    /// The window of `surface` leaves its tile group and becomes a free
    /// window with the frame that it has.
    fn leave_group(&mut self, surface: SurfaceId) {
        // The frame to restore goes first, or the window would be put back
        // where it was before it was snapped.
        self.take_restore(surface);
        self.unsnap(surface);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Rect {
        Rect {
            x: 100,
            y: 50,
            width: 400,
            height: 300,
        }
    }

    #[test]
    fn the_top_of_a_slot_and_an_empty_slot_are_taken() {
        assert_eq!(part_at(rect(), (300, 50), false), Part::Take);
        assert_eq!(part_at(rect(), (300, 82), false), Part::Elsewhere);
        assert_eq!(part_at(rect(), (300, 200), true), Part::Take);
        // The top comes before the bands.
        assert_eq!(part_at(rect(), (101, 60), false), Part::Take);
    }

    #[test]
    fn the_bands_are_the_outer_quarters_and_the_lower_quarter_between() {
        assert_eq!(part_at(rect(), (150, 200), false), Part::Left);
        assert_eq!(part_at(rect(), (199, 349), false), Part::Left);
        assert_eq!(part_at(rect(), (200, 200), false), Part::Elsewhere);
        assert_eq!(part_at(rect(), (400, 200), false), Part::Right);
        assert_eq!(part_at(rect(), (300, 280), false), Part::Lower);
        assert_eq!(part_at(rect(), (300, 270), false), Part::Elsewhere);
    }
}
