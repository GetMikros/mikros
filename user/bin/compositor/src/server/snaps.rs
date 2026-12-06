//! Where a window gets its slot (MIKSPEC-0110.R13): every shortcut and every
//! release of a moved window is an intent that the solver of `solve.rs`
//! resolves against the state of the output, and the plan that it gives is
//! committed here, all at once: the groups, the slots, the frames and the
//! stacking.

use super::solve::{self, Class, Home, Intent, Limits, Plan, State, Want, WindowState};
use super::tiles::Slot;
use super::{Server, SurfaceId};

impl Server {
    /// The size limits that the client of `surface` set.
    pub(super) fn limits_of(&self, surface: SurfaceId) -> Limits {
        let xdg = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref());
        xdg.map_or(Limits::NONE, |x| Limits {
            min: x.min_size,
            max: x.max_size,
        })
    }

    /// What the solver needs to know of the output: its work area, its tile
    /// groups and its windows, lowest first.
    pub(super) fn solver_state(&self) -> State {
        let stack = self
            .windows()
            .into_iter()
            .map(|w| {
                let xdg = self.surfaces.get(&w.surface).and_then(|s| s.xdg.as_ref());
                WindowState {
                    id: w.surface,
                    frame: w.frame,
                    limits: self.limits_of(w.surface),
                    group: w.place.slot().map(|s| s.group),
                    minimized: w.minimized,
                    maximized: xdg.is_some_and(|x| x.maximized),
                    fullscreen: xdg.is_some_and(|x| x.fullscreen),
                }
            })
            .collect();

        State {
            area: self.work_area(),
            groups: self.windows.tiles.solver_groups(),
            stack,
        }
    }

    /// Resolves `intent` for the window of `surface` and commits the plan,
    /// and says whether the intent had a valid placement. A placement that
    /// is not valid changes nothing.
    pub(super) fn apply_intent(&mut self, surface: SurfaceId, intent: Intent) -> bool {
        let state = self.solver_state();
        let Some(plan) = solve::solve(&state, surface, intent) else {
            return false;
        };
        self.commit_plan(&plan);

        // A window that was given a slot has the empty slots of its group
        // offered, unless it only exchanged places, kept its slot or was
        // maximized (MIKSPEC-0110.R26).
        let gives = matches!(intent, Intent::Place(_)) && plan.maximize.is_none();
        if gives && !matches!(plan.class, Class::Exchange | Class::Keep) {
            self.offer_after_snap(surface);
        }
        true
    }

    /// Gives the window of `surface` the region `want` as the solver says
    /// (MIKSPEC-0110.R13), and says whether it had a valid placement.
    pub fn place_window(&mut self, surface: SurfaceId, want: Want) -> bool {
        self.apply_intent(surface, Intent::Place(want))
    }

    /// Does what `plan` says, all of it: the window leaves its group, the
    /// home group is made or changes, the windows of the plan get their
    /// regions and then their frames, and the window is placed above its
    /// group (MIKSPEC-0110.R6, MIKSPEC-0110.R13).
    pub(super) fn commit_plan(&mut self, plan: &Plan) {
        let surface = plan.window;
        // A maximization of either form is the maximization of the window,
        // which keeps its slot when it holds one.
        if plan.maximize.is_some() {
            self.maximize_window(surface);
            return;
        }
        let Some(xdg) = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref()) else {
            return;
        };
        let covering = xdg.maximized || xdg.fullscreen;
        let own = self.with_window(surface, |w| w.place.slot()).flatten();

        let tiles = &self.windows.tiles;
        // The window gives up its region in the group that it leaves first,
        // which ends that group when no window is left in it.
        let stays = match &plan.home {
            Home::Group(id) | Home::Remake(id, _) => Some(*id),
            Home::New(_) => None,
        };

        // A plan for a group that is gone changes nothing.
        if stays.is_some_and(|id| tiles.grid(id).is_none()) {
            return;
        }
        if let Some(own) = own.filter(|s| Some(s.group) != stays) {
            tiles.vacate(own, surface);
        }

        let home = match &plan.home {
            Home::Group(id) => *id,
            Home::New(grid) => tiles.create(*grid),
            Home::Remake(id, grid) => {
                tiles.set_grid(*id, *grid);
                *id
            }
        };
        // What it had before it was maximized or snapped is what it goes back
        // to, read while it is still maximized (MIKSPEC-0074.R70).
        for seat in &plan.seats {
            let slot = Slot {
                group: home,
                cells: seat.cells,
            };
            if tiles.put(slot, seat.window) {
                self.with_window(seat.window, |w| w.place.tile(slot, w.frame));
            }
        }

        // The evicted window gets its frame and is stacked below the whole
        // group of the window that took its place (MIKSPEC-0110.R27,
        // MIKSPEC-0110.R6).
        let evicted = plan.evicts.map(|(other, frame)| {
            self.take_restore(other);
            self.set_frame(other, frame);
            other
        });

        if covering && plan.ends_covering() {
            if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
                xdg.maximized = false;
                xdg.fullscreen = false;
                xdg.fullscreen_from_maximized = false;
            }
            self.forget_restore_probe(surface);
        }

        self.gather_group(surface);
        if let Some(other) = evicted {
            let below = self.lowest_of_group(surface).unwrap_or(surface);
            self.place_below(other, below);
        }
        self.fit_plan(plan, covering);
    }

    /// Gives the windows that the plan puts in regions the frames of their
    /// regions. The configure of a window that was maximized or fullscreen
    /// goes out at once (MIKSPEC-0074.R30).
    fn fit_plan(&mut self, plan: &Plan, was_covering: bool) {
        let mut ids: Vec<SurfaceId> = plan.seats.iter().map(|s| s.window).collect();
        if !ids.contains(&plan.window) {
            ids.push(plan.window);
        }

        for id in ids {
            if id != plan.window || !was_covering {
                self.fit_to_slot(id);
                continue;
            }
            let slot = self.with_window(id, |w| w.place.slot()).flatten();
            let limits = self.limits_of(id);
            let frame = slot.and_then(|s| self.slot_frame(s, limits));
            if let Some(frame) = frame {
                self.set_frame(id, frame);
                self.configure_now(id, Some((frame.width, frame.height)));
            }
        }
    }

    /// Gives the window of `surface` a new group of the region `want`, as a
    /// snap that joins no group.
    #[cfg(test)]
    pub fn snap_window(&mut self, surface: SurfaceId, want: Want) {
        let state = self.solver_state();
        let Some(window) = state.window(surface) else {
            return;
        };
        let seat = solve::Seat {
            window: surface,
            cells: want.cells,
        };
        let plan = Plan {
            class: solve::Class::Initial,
            window: surface,
            leaves: window.group,
            home: Home::New(want.grid(state.area)),
            seats: vec![seat],
            maximize: None,
            evicts: None,
        };
        self.commit_plan(&plan);
    }

    /// Gives the window of `surface` the quarters or halves region `cells`.
    #[cfg(test)]
    pub(super) fn snap(&mut self, surface: SurfaceId, cells: super::grid::Cells) -> bool {
        self.place_window(surface, Want::quarters(cells))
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
        let limits = self.limits_of(surface);

        if let Some(frame) = self.slot_frame(slot, limits) {
            self.set_frame(surface, frame);
            self.ask_size(surface, (frame.width, frame.height));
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

#[cfg(test)]
mod tests {
    use super::super::solve::cell;
    use super::super::tiles::Slot;
    use super::super::windows::Placement;
    use super::super::windows::tests::toplevel;
    use super::super::xdg::XdgState;
    use super::*;
    use crate::server::Rect;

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
        server
            .windows()
            .iter()
            .find(|w| w.surface == id)
            .unwrap()
            .frame
    }

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// Every window that holds a slot is a seat of its group, with the same
    /// cells, and every seat belongs to a window that holds it.
    fn assert_consistent(server: &Server) {
        for w in server.windows() {
            let Some(slot) = w.place.slot() else {
                continue;
            };
            assert!(
                server
                    .windows
                    .tiles
                    .seats(slot.group)
                    .contains(&(w.surface, slot.cells))
            );
        }

        for group in server.windows.tiles.solver_groups() {
            for seat in group.seats {
                let held = server
                    .with_window(seat.window, |w| w.place.slot())
                    .flatten();
                let slot = Slot {
                    group: group.id,
                    cells: seat.cells,
                };
                assert_eq!(held, Some(slot));
            }
        }

        assert!(server.groups_are_contiguous());
    }

    #[test]
    fn a_window_wider_than_its_maximum_gets_the_maximum_in_its_slot_corner() {
        let mut server = server(&[1]);
        server.snap(1, cell::RIGHT);
        server.set_size_limit(1, false, (500, 0));
        assert_eq!(frame(&server, 1), rect(643, 6, 500, 788));
        assert_eq!(server.cells_of(1), Some(cell::RIGHT));
        // Lifting the limit gives the region back.
        server.set_size_limit(1, false, (0, 0));
        assert_eq!(frame(&server, 1), rect(643, 6, 631, 788));
    }

    #[test]
    fn a_minimum_that_the_region_cannot_hold_passes_the_work_area_without_a_shift() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        let other = frame(&server, 1);
        server.set_size_limit(2, true, (800, 0));
        assert_eq!(frame(&server, 2), rect(643, 6, 800, 788));
        assert_eq!(frame(&server, 1), other);
        assert_eq!(server.cells_of(2), Some(cell::RIGHT));
    }

    #[test]
    fn a_shrinking_work_area_keeps_a_window_at_its_minimum_and_moves_no_other() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.set_size_limit(2, true, (600, 0));
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 788));

        // A narrower output makes the right region 400 wide.
        server.sync_maximized();
        server.set_screen((800, 800));
        server.sync_maximized();
        let right = frame(&server, 2);
        assert_eq!((right.x, right.width), (403, 600));
        assert_eq!(server.cells_of(2), Some(cell::RIGHT));
        let left = frame(&server, 1);
        assert_eq!((left.x, left.width), (6, 391));
    }

    #[test]
    fn a_swap_of_a_floating_window_evicts_the_window_of_the_slot() {
        let mut server = server(&[1, 2, 3]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        let own = frame(&server, 2);
        server.set_frame(3, rect(700, 500, 100, 100));
        let intent = Intent::Swap {
            with: 2,
            from: (40, 50),
        };
        assert!(server.apply_intent(3, intent));

        let slot = |id| server.with_window(id, |w| w.place.slot()).flatten();
        assert_eq!(slot(2), None);
        assert_eq!(slot(3).map(|s| s.cells), Some(cell::RIGHT));
        assert_eq!(frame(&server, 3), own);
        assert_eq!(frame(&server, 2), rect(40, 50, own.width, own.height));
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        let order: Vec<_> = server.windows().iter().map(|w| w.surface).collect();
        let at = |id| order.iter().position(|&w| w == id).unwrap();
        // The evicted window is below both windows of the group, which stay
        // next to each other.
        assert!(at(2) < at(1) && at(2) < at(3));
        assert_eq!(at(1).abs_diff(at(3)), 1);
        assert_eq!(server.windows.tiles.count(), 1);
    }

    #[test]
    fn windows_snapped_one_after_the_other_end_in_one_group() {
        let mut server = server(&[1, 2, 3]);
        // A on the left, B on the right, B to its upper quarter, C on the
        // right and then to its lower quarter.
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 1);
        server.snap(2, cell::UR);
        assert_eq!(server.windows.tiles.count(), 1);
        // C takes the empty lower right quarter, which matches exactly.
        server.raise(2);
        server.snap(3, cell::LR);

        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 391));
        assert_eq!(frame(&server, 3), rect(643, 403, 631, 391));
        assert_consistent(&server);
    }

    #[test]
    fn a_region_that_holds_a_window_is_not_taken_by_the_half_around_it() {
        let mut server = server(&[1, 2, 3]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::UR);
        server.raise(2);
        // The right half has no exact match free: the window 3 gets a group
        // of its own, and the first group stays as it is.
        server.snap(3, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 2);
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 391));
        assert_eq!(frame(&server, 3), rect(643, 6, 631, 788));
    }

    #[test]
    fn a_window_snapped_to_the_other_side_joins_the_group_of_the_first() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::RIGHT);
        assert_eq!(frame(&server, 1), rect(643, 6, 631, 788));

        server.snap(2, cell::LEFT);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 2), rect(6, 6, 631, 788));
        assert_eq!(frame(&server, 1), rect(643, 6, 631, 788));
    }

    #[test]
    fn a_window_dragged_to_an_edge_joins_the_group_that_has_the_slot_empty() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 1);

        // The window 2 is moved to the left edge of the output and let go.
        server.pointer_motion(500.0, 300.0, 1);
        server.start_move(2, 0x110);
        server.pointer_motion(0.0, 400.0, 2);
        assert!(server.end_move(0x110));

        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 2), rect(6, 6, 631, 788));
        assert_eq!(frame(&server, 1), rect(643, 6, 631, 788));
    }

    #[test]
    fn a_quarter_is_merged_back_into_its_half_when_the_other_part_is_empty() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.snap(2, cell::RIGHT);
        server.snap(2, cell::UR);
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 391));

        server.snap(2, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 788));
    }

    #[test]
    fn a_rule_that_makes_a_new_layout_makes_a_new_group() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        // The group has a minimized window, so it is no candidate, though
        // its right slot is empty.
        server.set_minimized(1, true);
        server.snap(2, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 2);
    }

    #[test]
    fn a_window_that_joins_a_group_goes_directly_above_it() {
        let mut server = server(&[1, 2, 3]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        // The window 2 joins the group, and the window 3 lies between it and
        // the group: the window 2 goes directly above the window 1, so no
        // window lies between the windows of the group (MIKSPEC-0110.R6).
        server.snap(2, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 1);
        assert!(server.groups_are_contiguous());
        let order: Vec<_> = server.windows().iter().map(|w| w.surface).collect();
        assert_eq!(order, [3, 1, 2]);
    }

    #[test]
    fn a_window_mapped_below_a_member_goes_below_the_whole_group() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);
        // A window that does not get the focus goes below the focused window,
        // which would be between the two windows of the group.
        server.focus_keyboard(Some(2));
        toplevel(&mut server, 4, 14, (400, 300));
        let xdg = XdgState::windowed(None, false);
        server.surfaces.get_mut(&4).unwrap().xdg = Some(xdg);
        server.windows();
        assert!(server.groups_are_contiguous());
    }

    #[test]
    fn a_maximization_that_gives_no_frame_within_the_limits_changes_nothing() {
        let maximized = |server: &Server| server.surfaces[&1].xdg.as_ref().unwrap().maximized;
        let mut server = server(&[1]);
        server.move_window(1, 200, 100);
        let before = frame(&server, 1);
        server
            .surfaces
            .get_mut(&1)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .min_size = (2000, 0);

        // Super and F, and the request and the button, which call these.
        server.maximize_window(1);
        assert!(!maximized(&server));
        server.maximize_by_request(1, true);
        assert!(!maximized(&server));
        assert_eq!(frame(&server, 1), before);

        // Limits that the bounds fit let it maximize.
        server
            .surfaces
            .get_mut(&1)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .min_size = (100, 100);
        server.maximize_by_request(1, true);
        assert!(maximized(&server));
    }

    #[test]
    fn a_maximized_window_that_is_snapped_keeps_the_frame_it_goes_back_to() {
        let maximized = |server: &Server| server.surfaces[&1].xdg.as_ref().unwrap().maximized;

        // No group yet: the window gets the slot of a new layout.
        let mut server = server(&[1]);
        server.move_window(1, 200, 100);
        let free = frame(&server, 1);
        server.maximize_window(1);
        server.snap(1, cell::LEFT);
        assert!(!maximized(&server));
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        assert!(server.restore_window(1));
        assert_eq!(frame(&server, 1), free);

        // A group on top has the slot empty: the window takes it.
        let mut server = self::server(&[1, 2]);
        server.snap(2, cell::RIGHT);
        server.raise(2);
        server.move_window(1, 200, 100);
        let free = frame(&server, 1);
        server.maximize_window(1);
        server.snap(1, cell::LEFT);
        assert!(!maximized(&server));
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        assert!(server.restore_window(1));
        assert_eq!(frame(&server, 1), free);
    }

    #[test]
    fn a_maximized_member_leaves_the_other_windows_of_its_group_where_they_are() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);

        server.maximize_window(2);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        assert_eq!(frame(&server, 2).x, 6);
        assert!(server.groups_are_contiguous());

        // Restoring puts it back in its slot, with the frame of the slot.
        assert!(server.unmaximize_window(2));
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 788));
        assert!(!server.unmaximize_window(2));
    }

    #[test]
    fn moving_a_maximized_member_puts_it_in_its_slot_under_the_pointer() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);
        server.maximize_window(2);
        // The client draws at the size of the work area.
        server.buffer_sizes.insert(12, (1268, 788));

        // The move restores the window to the size of its slot, with the
        // pointer at the same relative place along it, and it keeps the slot
        // until it is torn (MIKSPEC-0074.R58).
        server.pointer_motion(640.0, 20.0, 1);
        server.start_move(2, 0x110);
        assert!(!server.surfaces[&2].xdg.as_ref().unwrap().maximized);
        let moved = frame(&server, 2);
        assert_eq!((moved.width, moved.height), (631, 788));
        assert_eq!(moved.x, 325);
        assert!(
            server
                .with_window(2, |w| w.place.slot())
                .flatten()
                .is_some()
        );
        assert_eq!(server.windows.tiles.count(), 1);
    }

    #[test]
    fn a_window_that_is_fullscreen_returns_to_the_state_it_had() {
        let fullscreen =
            |server: &Server, id| server.surfaces[&id].xdg.as_ref().unwrap().fullscreen;
        let maximized = |server: &Server, id| server.surfaces[&id].xdg.as_ref().unwrap().maximized;

        // A free window gets the frame that it had (MIKSPEC-0074.R67).
        let mut server = server(&[1, 2]);
        server.move_window(1, 200, 100);
        let free = frame(&server, 1);
        server.fullscreen_by_request(1, true);
        assert!(fullscreen(&server, 1));
        assert_eq!(frame(&server, 1).x, 0);
        server.fullscreen_by_request(1, false);
        assert!(!fullscreen(&server, 1));
        assert_eq!(frame(&server, 1), free);

        // A maximized window is maximized again.
        server.maximize_window(1);
        server.fullscreen_by_request(1, true);
        server.fullscreen_by_request(1, false);
        assert!(maximized(&server, 1));
        assert!(!fullscreen(&server, 1));

        // A member keeps its slot and its group while it is fullscreen, and
        // is in its slot again, not maximized, when it ends.
        server.snap(2, cell::LEFT);
        server.raise(2);
        server.snap(1, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 1);
        server.maximize_window(1);
        server.fullscreen_by_request(1, true);
        assert!(
            server
                .with_window(1, |w| w.place.slot())
                .flatten()
                .is_some()
        );
        assert_eq!(server.windows.tiles.count(), 1);
        server.fullscreen_by_request(1, false);
        assert!(!maximized(&server, 1));
        assert_eq!(frame(&server, 1), rect(643, 6, 631, 788));
    }

    #[test]
    fn a_snap_ends_the_fullscreen_state_and_super_and_f_changes_nothing() {
        let mut server = server(&[1]);
        server.move_window(1, 200, 100);
        server.fullscreen_by_request(1, true);
        // Unset_maximized and the restore of a maximized window are ignored
        // while the window is fullscreen.
        assert!(!server.unmaximize_window(1));

        server.snap(1, cell::LEFT);
        assert!(!server.surfaces[&1].xdg.as_ref().unwrap().fullscreen);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        assert!(server.restore_window(1));
        assert_eq!(frame(&server, 1).x, 200);
    }

    #[test]
    fn a_minimized_window_ignores_set_fullscreen() {
        let mut server = server(&[1]);
        server.set_minimized(1, true);
        server.fullscreen_by_request(1, true);
        assert!(!server.surfaces[&1].xdg.as_ref().unwrap().fullscreen);
    }

    #[test]
    fn a_held_half_is_not_split_for_another_window() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::TOP);
        server.raise(1);
        assert_eq!(frame(&server, 1), rect(6, 6, 1268, 391));

        // No empty slot gives the upper right quarter: the window gets the
        // slot of a new layout, and the first window stays as it is.
        server.snap(2, cell::UR);
        assert_eq!(server.windows.tiles.count(), 2);
        assert_eq!(frame(&server, 1), rect(6, 6, 1268, 391));
    }

    #[test]
    fn an_empty_half_is_split_for_a_quarter_without_moving_a_window() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.raise(1);

        server.snap(2, cell::UR);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 391));
    }

    #[test]
    fn a_window_above_the_group_separates_it_from_a_new_snap() {
        // A free window above the group is a barrier (MIKSPEC-0110.R7).
        let mut server = server(&[1, 2, 3]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.raise(3);
        server.snap(2, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 2);

        // A maximized window is one too.
        let mut server = self::server(&[1, 2, 3]);
        server.snap(1, cell::LEFT);
        server.maximize_window(3);
        server.raise(3);
        server.snap(2, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 2);
    }

    #[test]
    fn a_member_exchanges_with_its_mate_and_leaves_for_a_region_that_nothing_matches() {
        let mut server = server(&[1, 2, 3]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 1);
        server.raise(2);

        // Left on the window at the left changes nothing, and Right on it
        // exchanges the two windows: they never share a slot.
        server.snap(1, cell::LEFT);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        server.snap(1, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 1), rect(643, 6, 631, 788));
        assert_eq!(frame(&server, 2), rect(6, 6, 631, 788));

        // No region of its group matches the top half and the window cannot
        // take it where the other window holds cells: it gets a group of its
        // own, and the other window stays in the first.
        server.snap(1, cell::TOP);
        assert_eq!(server.windows.tiles.count(), 2);
        assert_eq!(frame(&server, 1), rect(6, 6, 1268, 391));
        assert_eq!(frame(&server, 2), rect(6, 6, 631, 788));
        assert_consistent(&server);
    }

    #[test]
    fn a_torn_member_released_at_the_target_of_its_own_region_is_in_its_slot_again() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);

        // The move tears the window, and the right edge gives the region that
        // it holds: it keeps it, with the frame of its slot.
        server.pointer_motion(900.0, 400.0, 1);
        server.start_move(2, 0x110);
        server.pointer_motion(1200.0, 300.0, 2);
        assert_ne!(frame(&server, 2).width, 631);
        server.pointer_motion(1279.0, 400.0, 3);
        assert!(server.end_move(0x110));
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 788));
        assert_eq!(server.group_mates(2), vec![1]);
        assert_consistent(&server);
    }

    #[test]
    fn a_member_dragged_to_the_other_edge_exchanges_with_its_mate() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);

        // The window 2 starts near the left edge and goes less than 96
        // pixels: it is no tear, and the rules of a member with mates
        // exchange it with the window on the left.
        server.pointer_motion(60.0, 300.0, 1);
        server.start_move(2, 0x110);
        server.pointer_motion(0.0, 300.0, 2);
        assert!(server.end_move(0x110));
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 2), rect(6, 6, 631, 788));
        assert_eq!(frame(&server, 1), rect(643, 6, 631, 788));
    }

    #[test]
    fn a_move_that_ends_at_no_target_keeps_an_untorn_member_and_floats_a_torn_one() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);

        // Moved a little, the window is in its slot again, and a torn one
        // leaves its group with the frame that it has (MIKSPEC-0110.R25).
        server.move_window(2, 700, 40);
        server.end_in_place(2, false);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 788));
        assert_eq!(server.group_mates(2), vec![1]);

        server.move_window(2, 700, 40);
        server.end_in_place(2, true);
        assert_eq!(frame(&server, 2).x, 700);
        assert_eq!(server.group_mates(2), Vec::<SurfaceId>::new());
        assert_eq!(server.group_mates(1), Vec::<SurfaceId>::new());
    }

    #[test]
    fn a_member_moved_96_pixels_takes_its_free_size_and_stays_torn() {
        let mut server = server(&[1, 2]);
        let free = frame(&server, 2);
        assert_ne!((free.width, free.height), (631, 788));
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);

        server.pointer_motion(900.0, 400.0, 1);
        server.start_move(2, 0x110);
        // Less than 96 pixels: the window keeps the size of its slot.
        server.pointer_motion(900.0, 480.0, 2);
        assert_eq!(frame(&server, 2).width, 631);

        // At 96 pixels it takes its free size, the pointer keeping its
        // relative place in it, and it keeps that size when the pointer
        // comes back near where the move started.
        server.pointer_motion(900.0, 496.0, 3);
        let torn = frame(&server, 2);
        assert_eq!((torn.width, torn.height), (free.width, free.height));
        // The pointer held the window 257 pixels from its left edge and 394
        // from its top, in a frame of 631 by 788: the same relative place.
        assert_eq!(torn.x, 900 - 257 * free.width / 631);
        assert_eq!(torn.y, 496 - 394 * free.height / 788);
        server.pointer_motion(900.0, 410.0, 4);
        let back = frame(&server, 2);
        assert_eq!((back.width, back.height), (free.width, free.height));
    }

    #[test]
    fn a_member_that_ends_its_move_in_its_slot_is_next_to_its_group_in_the_stack() {
        let mut server = server(&[1, 2, 3]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);

        // A free window is raised between the two members, and the member
        // released over the top of its own slot is next to its group again
        // (MIKSPEC-0110.R6).
        server.raise(3);
        server.raise(2);
        server.end_in_place(2, false);
        assert!(server.groups_are_contiguous());
        assert_eq!(server.group_mates(2), vec![1]);
    }

    /// A server with the window 1, which appeared maximized.
    fn covered_server() -> Server {
        let mut server = server(&[1]);
        server
            .surfaces
            .get_mut(&1)
            .and_then(|s| s.xdg.as_mut())
            .unwrap()
            .maximized = true;
        server.windows();
        server
    }

    fn two_thirds(server: &Server) -> (i32, i32) {
        let area = server.work_area();
        (area.width * 2 / 3, area.height * 2 / 3)
    }

    #[test]
    fn a_window_that_appeared_maximized_has_no_frame_in_which_it_was_free() {
        let mut server = covered_server();
        let place = server.with_window(1, |w| w.place).unwrap();
        assert_eq!(place, Placement::Away { free: None });

        // Restoring it gives it two thirds of the work area, and it is free
        // from then on (MIKSPEC-0074.R70).
        assert!(server.restore_window(1));
        let now = frame(&server, 1);
        assert_eq!((now.width, now.height), two_thirds(&server));
        assert_eq!(server.with_window(1, |w| w.place).unwrap(), Placement::Free);
    }

    #[test]
    fn a_window_that_was_maximized_later_goes_back_to_the_frame_it_had() {
        let mut server = server(&[1]);
        let before = frame(&server, 1);
        server.maximize_window(1);
        assert_ne!(frame(&server, 1), before);
        assert!(server.restore_window(1));
        assert_eq!(frame(&server, 1), before);
    }

    #[test]
    fn a_window_that_appeared_maximized_can_be_snapped_and_has_still_no_free_frame() {
        let mut server = covered_server();
        server.snap_window(1, Want::quarters(cell::LEFT));
        let place = server.with_window(1, |w| w.place).unwrap();
        assert!(place.slot().is_some());
        assert_eq!(place.free(), None);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));

        // Super and R takes it out of its slot to the same frame.
        assert!(server.restore_window(1));
        let now = frame(&server, 1);
        assert_eq!((now.width, now.height), two_thirds(&server));
        assert_eq!(server.with_window(1, |w| w.place).unwrap(), Placement::Free);
    }

    #[test]
    fn a_snapped_window_that_appeared_maximized_takes_the_same_size_when_torn() {
        let mut server = covered_server();
        server.snap_window(1, Want::quarters(cell::LEFT));
        server.pointer_motion(300.0, 300.0, 1);
        server.start_move(1, 0x110);
        server.pointer_motion(300.0, 420.0, 2);
        let torn = frame(&server, 1);
        assert_eq!((torn.width, torn.height), two_thirds(&server));
        // It still holds its slot until the release.
        assert!(
            server
                .with_window(1, |w| w.place.slot())
                .flatten()
                .is_some()
        );
    }

    #[test]
    fn a_move_that_ends_without_a_release_ends_where_the_window_is() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);

        // Short of the tear the window is in its slot again.
        server.pointer_motion(900.0, 400.0, 1);
        server.start_move(2, 0x110);
        server.pointer_motion(860.0, 400.0, 2);
        server.end_grabs();
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 788));
        assert_eq!(server.group_mates(2), vec![1]);

        // Past it the window floats, with its free size, and snaps to
        // nothing (MIKSPEC-0074.R31).
        server.pointer_motion(900.0, 400.0, 3);
        server.start_move(2, 0x110);
        server.pointer_motion(900.0, 500.0, 4);
        let floating = frame(&server, 2);
        assert_ne!(floating.width, 631);
        server.end_grabs();
        assert_eq!(frame(&server, 2), floating);
        assert_eq!(server.group_mates(2), Vec::<SurfaceId>::new());
    }

    #[test]
    fn a_move_stops_the_window_at_the_work_area_along_one_axis_only() {
        use super::super::panel::Edge;
        let mut server = server(&[1]);
        super::super::windows::tests::panel(&mut server, 90, Edge::Bottom, 48, true);
        let start = frame(&server, 1);
        server.pointer_motion(f64::from(start.x) + 40.0, f64::from(start.y) + 12.0, 1);
        server.start_move(1, 0x110);
        let area = server.work_area();
        assert_eq!(area.height, 752);

        // The pointer goes down over the panel and to the right: the window
        // stops with its anchor at the bottom of the work area, and goes on
        // along the other axis (MIKSPEC-0110.R28).
        server.pointer_motion(900.0, 790.0, 2);
        let moved = frame(&server, 1);
        assert_eq!(moved.y, 752 - 12);
        assert_eq!(moved.x, 900 - 40);

        // Above the work area, over the panel at the top, the same holds.
        server.pointer_motion(900.0, 0.0, 3);
        assert_eq!(frame(&server, 1).y, area.y - 12);
    }

    #[test]
    fn a_fullscreen_window_is_not_moved_and_nothing_else_changes() {
        let mut server = server(&[1, 2]);
        server.pointer_motion(200.0, 200.0, 1);
        server.start_move(1, 0x110);
        assert_eq!(server.pointer.moving().map(|m| m.surface), Some(1));

        // A move of the fullscreen window 2 ends no other grab
        // (MIKSPEC-0110.R17).
        server
            .surfaces
            .get_mut(&2)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .fullscreen = true;
        let before = frame(&server, 2);
        server.start_move(2, 0x110);
        assert_eq!(server.pointer.moving().map(|m| m.surface), Some(1));
        assert_eq!(frame(&server, 2), before);
    }

    #[test]
    fn a_window_without_a_slot_keeps_its_size_when_moved_96_pixels() {
        let mut server = server(&[1]);
        let before = frame(&server, 1);
        server.pointer_motion(before.x as f64 + 10.0, before.y as f64 + 10.0, 1);
        server.start_move(1, 0x110);
        server.pointer_motion(before.x as f64 + 200.0, before.y as f64 + 200.0, 2);
        let after = frame(&server, 1);
        assert_eq!((after.width, after.height), (before.width, before.height));
        assert!(server.end_move(0x110));
        assert_eq!(frame(&server, 1).width, before.width);
    }

    #[test]
    fn a_torn_member_that_ends_its_move_floats_with_its_free_size() {
        let mut server = server(&[1, 2]);
        let free = frame(&server, 2);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);

        server.set_frame(
            2,
            Rect {
                x: 650,
                y: 20,
                ..free
            },
        );
        server.end_in_place(2, true);
        assert_eq!(server.group_mates(1), Vec::<SurfaceId>::new());
        assert_eq!(
            (frame(&server, 2).width, frame(&server, 2).height),
            (free.width, free.height)
        );
    }

    #[test]
    fn a_window_that_holds_no_slot_stays_where_a_move_ends() {
        let mut server = server(&[1, 2, 3]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);

        server.move_window(3, 500, 300);
        let before = frame(&server, 3);
        server.end_in_place(3, false);
        server.end_in_place(3, true);
        assert_eq!(frame(&server, 3), before);
        assert_eq!(server.windows.tiles.count(), 1);
    }

    #[test]
    fn a_release_over_a_slot_of_a_group_snaps_to_nothing() {
        let mut server = server(&[1, 2, 3]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);

        // The window 3 is released over the top of the slot of the window 2,
        // and over the left part of the slot of the window 1: no snap target
        // or swap target is there, so it stays where it is and the group is
        // as it was.
        for point in [(950.0, 10.0), (200.0, 400.0)] {
            server.move_window(3, 400, 300);
            let before = frame(&server, 3);
            server.pointer_motion(450.0, 320.0, 1);
            server.start_move(3, 0x110);
            server.pointer_motion(point.0, point.1, 2);
            assert!(server.end_move(0x110));
            assert_eq!(server.group_mates(1), vec![2]);
            assert_eq!(server.group_mates(3), Vec::<SurfaceId>::new());
            assert_eq!(frame(&server, 2), rect(643, 6, 631, 788));
            assert_ne!(frame(&server, 3), before);
        }
    }

    #[test]
    fn a_member_released_away_from_every_target_is_in_its_slot_again() {
        let mut server = server(&[1, 2]);
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.raise(2);

        // Moved 60 pixels, short of the tear, and released in the middle.
        server.pointer_motion(900.0, 400.0, 1);
        server.start_move(2, 0x110);
        server.pointer_motion(840.0, 400.0, 2);
        assert!(server.end_move(0x110));
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 788));
        assert_eq!(server.group_mates(2), vec![1]);

        // Moved past the tear it floats where it is released.
        server.pointer_motion(900.0, 400.0, 3);
        server.start_move(2, 0x110);
        server.pointer_motion(500.0, 500.0, 4);
        assert!(server.end_move(0x110));
        assert_eq!(server.group_mates(2), Vec::<SurfaceId>::new());
        assert_eq!(server.group_mates(1), Vec::<SurfaceId>::new());
    }

    #[test]
    fn a_window_that_is_not_in_a_group_takes_the_slot_of_the_group_on_top() {
        let mut server = server(&[1, 2, 3, 4]);
        // Two groups of different layouts, made by the snaps of the new
        // layouts: two columns with a window on the left, and four quarters
        // with the window 2 on the upper right.
        server.snap_window(1, Want::quarters(cell::LEFT));
        server.snap_window(2, Want::quarters(cell::UR));
        assert_eq!(server.windows.tiles.count(), 2);
        server.raise(2);

        // The group of the quarters is on top, and it has the lower right
        // and the lower left quarter empty.
        server.snap(3, cell::LR);
        assert_eq!(server.windows.tiles.count(), 2);
        assert_eq!(frame(&server, 3), rect(643, 403, 631, 391));
        server.snap(4, cell::LL);
        assert_eq!(server.windows.tiles.count(), 2);
        assert_eq!(frame(&server, 4), rect(6, 403, 631, 391));
    }
}
