//! Where a window goes when a move ends where no snap target gives it a
//! placement (MIKSPEC-0110.R25): into its own slot again, or out of its
//! group.

use super::layout::Direction;
use super::tiles::Slot;
use super::{Server, SurfaceId};

impl Server {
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
    /// (MIKSPEC-0110.R24).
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
    /// group (MIKSPEC-0110.R25).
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

    /// Ends the move of the window of `surface` where no snap target gives it
    /// a placement: a window that was not torn and holds a slot is in it
    /// again, and a torn one is a floating window with the frame that it has
    /// and leaves its group (MIKSPEC-0110.R25). A window that holds no slot
    /// stays where it is.
    pub(super) fn end_in_place(&mut self, surface: SurfaceId, torn: bool) {
        let holds = self.with_window(surface, |w| w.place.slot().is_some());
        if holds != Some(true) {
            return;
        }
        if torn {
            self.leave_group(surface);
        } else {
            self.fit_to_slot(surface);
        }
        self.gather_group(surface);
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
