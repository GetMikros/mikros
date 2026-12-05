//! Where a window that is snapped to a half or a quarter gets its slot
//! (MIKSPEC-0074.R68): the first of seven rules that fits, which joins the
//! tile group of the window or of another window instead of making a group
//! of every snap.
//!
//! `decide` is a pure function of what the groups look like, and
//! `Server::place_window` collects that, runs the choice and fits the
//! windows to their slots.

use super::layout::{Layout, MAX_SLOTS, Place};
use super::tiles::Slot;
use super::windows::Placement;
use super::{Rect, Server, SurfaceId};
use crate::server::layout::Direction;

/// A slot of a tile group, as the rules see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SlotInfo {
    pub index: usize,
    /// Where the slot lies in a layout of default bounds, if it is a half or
    /// a quarter (MIKSPEC-0074.R65).
    pub role: Option<Place>,
    pub holder: Option<SurfaceId>,
    /// The slot that is the other part of its split, when that part is a
    /// slot.
    pub sibling: Option<usize>,
}

/// A tile group, as the rules see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GroupInfo {
    pub id: u32,
    pub slots: Vec<SlotInfo>,
}

impl GroupInfo {
    fn slot(&self, index: usize) -> Option<&SlotInfo> {
        self.slots.iter().find(|s| s.index == index)
    }

    fn has_other_window_than(&self, window: SurfaceId) -> bool {
        self.slots
            .iter()
            .any(|s| s.holder.is_some_and(|h| h != window))
    }
}

/// What a snap does, the first of the rules of MIKSPEC-0074.R68 that fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    /// Nothing changes: a member with mates that no rule of its group fits.
    Nothing,
    /// The window keeps the slot that it holds.
    Keep,
    /// It splits its own half in two, and takes the upper part, or the
    /// lower when `first` is not set.
    CarveOwn { slot: Slot, first: bool },
    /// It takes the whole of the split that its quarter is a part of.
    CollapseOwn { slot: Slot },
    /// It takes an empty slot.
    Take { slot: Slot },
    /// It exchanges slots with another window of its group.
    Exchange { with: Slot },
    /// It splits the slot of a group that is not its own in two by
    /// `direction`, takes the first part or the second, and leaves the other
    /// part to the window that held the slot.
    CarveOther {
        slot: Slot,
        direction: Direction,
        first: bool,
    },
    /// It gets the slot of a new layout, which is a new group.
    NewLayout,
}

/// The slots that split in two give a part with the role `target`, a quarter:
/// the role of the slot, the direction of the split and whether the part is
/// the first (MIKSPEC-0074.R68).
fn splits_into(target: Place) -> [(Place, Direction, bool); 2] {
    use Direction::{Horizontal as H, Vertical as V};
    match target {
        Place::UpperLeft => [(Place::Left, H, true), (Place::Top, V, true)],
        Place::LowerLeft => [(Place::Left, H, false), (Place::Bottom, V, true)],
        Place::UpperRight => [(Place::Right, H, true), (Place::Top, V, false)],
        _ => [(Place::Right, H, false), (Place::Bottom, V, false)],
    }
}

/// Whether `place` is an upper quarter.
fn upper(place: Place) -> bool {
    matches!(place, Place::UpperLeft | Place::UpperRight)
}

/// Whether `place` is a quarter.
fn quarter(place: Place) -> bool {
    !matches!(
        place,
        Place::Left | Place::Right | Place::Top | Place::Bottom
    )
}

/// The rules for the slot that a window holds, when the group has its
/// default bounds (MIKSPEC-0074.R68): a half is split for a quarter of it,
/// a quarter is merged into its half when the other part is empty, and is
/// kept when the other part holds a window.
fn own_rules(target: Place, group: &GroupInfo, slot: &SlotInfo) -> Option<Choice> {
    let at = Slot {
        group: group.id,
        index: slot.index,
    };
    let role = slot.role?;

    match role {
        Place::Left | Place::Right
            if quarter(target) && target.half() == role && group.slots.len() < MAX_SLOTS =>
        {
            Some(Choice::CarveOwn {
                slot: at,
                first: upper(target),
            })
        }
        role if quarter(role) && !quarter(target) && target == role.half() => {
            let other = group.slot(slot.sibling?)?;
            Some(match other.holder {
                None => Choice::CollapseOwn { slot: at },
                Some(_) => Choice::Keep,
            })
        }
        _ => None,
    }
}

/// The quarters that a half holds, upper before lower and left before right
/// (MIKSPEC-0074.R68).
fn inside(target: Place) -> &'static [Place] {
    match target {
        Place::Left => &[Place::UpperLeft, Place::LowerLeft],
        Place::Right => &[Place::UpperRight, Place::LowerRight],
        Place::Top => &[Place::UpperLeft, Place::UpperRight],
        Place::Bottom => &[Place::LowerLeft, Place::LowerRight],
        _ => &[],
    }
}

/// The first rule of MIKSPEC-0074.R68 that fits for `window`, which gets a
/// slot with the role `target`. `groups` are the candidate groups: the group
/// of the window first, when it has one, and the top group. A window that is
/// `maximized` is given no rule for its own slot, and one that is `torn` by a
/// drag is no member with mates, which stays in its own group.
pub(super) fn decide(
    target: Place,
    window: SurfaceId,
    groups: &[GroupInfo],
    own: Option<Slot>,
    maximized: bool,
    torn: bool,
) -> Choice {
    let held = own.and_then(|slot| {
        let group = groups.iter().find(|g| g.id == slot.group)?;
        Some((group, group.slot(slot.index)?))
    });
    let mates = !torn && held.is_some_and(|(group, _)| group.has_other_window_than(window));
    let pool: Vec<&GroupInfo> = groups
        .iter()
        .filter(|g| !mates || Some(g.id) == own.map(|s| s.group))
        .collect();

    // (a) The slot that it holds has the role.
    if let Some((_, slot)) = held
        && slot.role == Some(target)
    {
        return Choice::Keep;
    }

    // (b) The rules for its own slot, when its group holds another window.
    if let Some((group, slot)) = held
        && !maximized
        && group.has_other_window_than(window)
        && let Some(choice) = own_rules(target, group, slot)
    {
        return choice;
    }

    // (c) An empty slot with the role, or else one inside it, in a candidate
    // group, or in its own group for a member with mates.
    let wanted = std::iter::once(target).chain(inside(target).iter().copied());
    for role in wanted {
        for group in &pool {
            let found = group
                .slots
                .iter()
                .find(|s| s.role == Some(role) && s.holder.is_none());
            if let Some(slot) = found {
                return Choice::Take {
                    slot: Slot {
                        group: group.id,
                        index: slot.index,
                    },
                };
            }
        }
    }

    // (d) A slot with the role that another window of its group holds.
    if let Some((group, _)) = held
        && let Some(slot) = group
            .slots
            .iter()
            .find(|s| s.role == Some(target) && s.holder.is_some_and(|h| h != window))
    {
        return Choice::Exchange {
            with: Slot {
                group: group.id,
                index: slot.index,
            },
        };
    }
    if mates {
        return Choice::Nothing;
    }

    // (e) An empty slot of another group that gives a part with the role
    // when it is split in two, which moves no window.
    if quarter(target) {
        let own_group = held.map(|(g, _)| g.id);
        for group in groups {
            if Some(group.id) == own_group || group.slots.len() >= MAX_SLOTS {
                continue;
            }
            for slot in group.slots.iter().filter(|s| s.holder.is_none()) {
                let split = splits_into(target)
                    .into_iter()
                    .find(|(role, ..)| slot.role == Some(*role));
                if let Some((_, direction, first)) = split {
                    return Choice::CarveOther {
                        slot: Slot {
                            group: group.id,
                            index: slot.index,
                        },
                        direction,
                        first,
                    };
                }
            }
        }
    }

    // (f) The rules for its own slot, when it is alone in its group.
    if let Some((group, slot)) = held
        && !maximized
        && !group.has_other_window_than(window)
        && let Some(choice) = own_rules(target, group, slot)
    {
        return choice;
    }

    // (g) The slot of a new layout.
    Choice::NewLayout
}

impl Server {
    /// The groups that a window of `surface` may be given a slot of
    /// (MIKSPEC-0074.R68): the group of the window first, when it has one, and
    /// the top group, which is the group, other than that, with no minimized,
    /// maximized or fullscreen window and the highest window among such
    /// groups, when no window above that one overlaps its bounds, the window
    /// itself and the windows of its group aside.
    fn candidate_groups(&self, surface: SurfaceId) -> Vec<GroupInfo> {
        let area = self.work_area();
        let bounds = Layout::bounds(area);
        let stack = self.windows();
        let height = |id: SurfaceId| stack.iter().position(|w| w.surface == id);
        let own = stack
            .iter()
            .find(|w| w.surface == surface)
            .and_then(|w| w.place.slot())
            .map(|s| s.group);

        let state = |id: SurfaceId| {
            self.surfaces
                .get(&id)
                .and_then(|s| s.xdg.as_ref())
                .map(|x| (x.minimized, x.maximized, x.fullscreen))
                .unwrap_or_default()
        };
        let members = |info: &GroupInfo| -> Vec<SurfaceId> {
            info.slots.iter().filter_map(|s| s.holder).collect()
        };

        let infos = self.windows.tiles.infos(area);
        let mut out: Vec<GroupInfo> = Vec::new();
        if let Some(info) = infos.iter().find(|g| Some(g.id) == own) {
            out.push(info.clone());
        }
        let own_members = out.first().map(members).unwrap_or_default();

        // The top group among those that have no such window.
        let top = infos
            .iter()
            .filter(|g| Some(g.id) != own)
            .filter(|g| {
                members(g).iter().all(|&m| {
                    let (minimized, maximized, fullscreen) = state(m);
                    !(minimized || maximized || fullscreen)
                })
            })
            .filter_map(|g| {
                let highest = members(g).iter().filter_map(|&m| height(m)).max()?;
                Some((highest, g))
            })
            .max_by_key(|(highest, _)| *highest);

        if let Some((highest, group)) = top {
            let covered = stack[highest + 1..].iter().any(|w| {
                !w.minimized
                    && w.surface != surface
                    && !own_members.contains(&w.surface)
                    && overlaps(w.frame, bounds)
            });
            if !covered {
                out.push(group.clone());
            }
        }
        out
    }

    /// Gives the window of `surface` a slot with the role `target`, by the
    /// rules of MIKSPEC-0074.R68: it joins a group instead of making a new
    /// one wherever a rule allows it.
    pub fn place_window(&mut self, surface: SurfaceId, target: Place) {
        self.place_window_with(surface, target, false);
    }

    /// Does `place_window` for a window that was `torn` by a drag, which is
    /// no member with mates (MIKSPEC-0074.R63).
    pub fn place_window_with(&mut self, surface: SurfaceId, target: Place, torn: bool) {
        let Some(xdg) = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref()) else {
            return;
        };
        // A snap ends the maximized or the fullscreen state of a window
        // (MIKSPEC-0074.R68).
        let maximized = xdg.maximized || xdg.fullscreen;

        let own = self.with_window(surface, |w| w.place.slot()).flatten();
        let groups = self.candidate_groups(surface);
        match decide(target, surface, &groups, own, maximized, torn) {
            Choice::Nothing => {}
            Choice::Keep => {
                if maximized {
                    self.leave_maximized(surface, own);
                } else {
                    self.fit_to_slot(surface);
                }
            }
            Choice::NewLayout => self.snap_to_layout(surface, target),
            choice => self.run_choice_of(surface, choice, maximized),
        }
        self.gather_group(surface);
    }

    /// Runs `choice` for a window that may be `maximized`: the frame that it
    /// goes back to is read while it is maximized, and given to the slot it
    /// gets.
    fn run_choice_of(&mut self, surface: SurfaceId, choice: Choice, maximized: bool) {
        let free = maximized
            .then(|| self.with_window(surface, |w| w.place.free()))
            .flatten()
            .flatten();
        if maximized {
            self.windows_leave_maximized(surface);
        }
        self.run_choice(surface, choice);

        if let Some(free) = free {
            self.with_window(surface, |w| {
                if let Some(slot) = w.place.slot() {
                    w.place = Placement::Tiled {
                        slot,
                        free: Some(free),
                    };
                }
            });
        }
        if maximized {
            self.finish_leaving_maximized(surface);
        }
    }

    /// The window of `surface` is no longer maximized, and is fitted to the
    /// slot that it holds.
    fn leave_maximized(&mut self, surface: SurfaceId, own: Option<Slot>) {
        self.windows_leave_maximized(surface);
        if own.is_some() {
            self.fit_to_slot(surface);
        }
        self.finish_leaving_maximized(surface);
    }

    fn windows_leave_maximized(&mut self, surface: SurfaceId) {
        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.maximized = false;
            xdg.fullscreen = false;
            xdg.fullscreen_from_maximized = false;
        }
        self.forget_restore_probe(surface);
    }

    /// A configure that drops the maximized state goes out at once
    /// (MIKSPEC-0074.R30).
    fn finish_leaving_maximized(&mut self, surface: SurfaceId) {
        let frame = self
            .windows()
            .into_iter()
            .find(|w| w.surface == surface)
            .map(|w| w.frame);
        if let Some(frame) = frame {
            self.configure_now(surface, Some((frame.width, frame.height)));
        }
    }

    /// Does what `choice` says for the window of `surface`.
    fn run_choice(&mut self, surface: SurfaceId, choice: Choice) {
        match choice {
            Choice::Nothing | Choice::Keep | Choice::NewLayout => {}
            Choice::CarveOwn { slot, first } => {
                self.carve_own(surface, slot, first);
            }

            Choice::CollapseOwn { slot } => {
                if let Some(moved) = self.windows.tiles.collapse(slot) {
                    for (id, at) in moved {
                        self.with_window(id, |w| w.place.tile(at, w.frame));
                    }
                    self.fit_group(slot.group);
                }
            }
            Choice::Take { slot } => self.take_slot(surface, slot),
            Choice::Exchange { with } => self.take_slot(surface, with),
            Choice::CarveOther {
                slot,
                direction,
                first,
            } => {
                self.carve_slot(surface, slot, direction, first);
            }
        }
    }

    /// The window of `surface` splits its slot `slot` in two, takes the
    /// first part or the second, and leaves the other part empty.
    fn carve_own(&mut self, surface: SurfaceId, slot: Slot, first: bool) {
        let Some(moved) = self.windows.tiles.split(slot, Direction::Horizontal) else {
            return;
        };
        for (id, at) in moved {
            self.with_window(id, |w| w.place.tile(at, w.frame));
        }
        if !first {
            let lower = Slot {
                group: slot.group,
                index: slot.index + 1,
            };
            self.hold(surface, lower);
            self.windows.tiles.vacate(slot);
        }
        self.fit_group(slot.group);
    }

    /// Fits every window of the group `group` to its slot.
    fn fit_group(&mut self, group: u32) {
        for id in self.windows.tiles.members(group) {
            self.fit_to_slot(id);
        }
    }
}

/// Whether the rectangles `a` and `b` share an area of more than 0 pixels.
fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn windows_snapped_one_after_the_other_end_in_one_group() {
        let mut server = server(&[1, 2, 3]);
        // A on the left, B on the right, B to its upper quarter, C on the
        // right and then to its lower quarter.
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
        assert_eq!(server.windows.tiles.count(), 1);
        server.place_window(2, Place::UpperRight);
        assert_eq!(server.windows.tiles.count(), 1);
        // C takes the empty lower right quarter, which is inside the half
        // that it asked for.
        server.raise(2);
        server.place_window(3, Place::Right);

        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 391));
        assert_eq!(frame(&server, 3), rect(643, 403, 631, 391));
    }

    #[test]
    fn a_window_snapped_to_the_other_side_joins_the_group_of_the_first() {
        let mut server = server(&[1, 2]);
        server.place_window(1, Place::Right);
        assert_eq!(frame(&server, 1), rect(643, 6, 631, 788));

        server.place_window(2, Place::Left);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 2), rect(6, 6, 631, 788));
        assert_eq!(frame(&server, 1), rect(643, 6, 631, 788));
    }

    #[test]
    fn a_window_dragged_to_an_edge_joins_the_group_that_has_the_slot_empty() {
        let mut server = server(&[1, 2]);
        server.place_window(1, Place::Right);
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
        server.place_window(1, Place::Left);
        server.place_window(2, Place::Right);
        server.place_window(2, Place::UpperRight);
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 391));

        server.place_window(2, Place::Right);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 788));
    }

    #[test]
    fn a_rule_that_makes_a_new_layout_makes_a_new_group() {
        let mut server = server(&[1, 2]);
        server.place_window(1, Place::Left);
        // The group has a minimized window, so it is no candidate, though
        // its right slot is empty.
        server.set_minimized(1, true);
        server.place_window(2, Place::Right);
        assert_eq!(server.windows.tiles.count(), 2);
    }

    #[test]
    fn a_window_that_joins_a_group_goes_directly_above_it() {
        let mut server = server(&[1, 2, 3]);
        server.place_window(1, Place::Left);
        server.raise(1);
        // The window 2 joins the group, and the window 3 lies between it and
        // the group: the window 2 goes directly above the window 1, so no
        // window lies between the windows of the group (MIKSPEC-0074.R66).
        server.place_window(2, Place::Right);
        assert_eq!(server.windows.tiles.count(), 1);
        assert!(server.groups_are_contiguous());
        let order: Vec<_> = server.windows().iter().map(|w| w.surface).collect();
        assert_eq!(order, [3, 1, 2]);
    }

    #[test]
    fn a_window_mapped_below_a_member_goes_below_the_whole_group() {
        let mut server = server(&[1, 2]);
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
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
    fn a_maximized_window_that_is_snapped_keeps_the_frame_it_goes_back_to() {
        let maximized = |server: &Server| server.surfaces[&1].xdg.as_ref().unwrap().maximized;

        // No group yet: the window gets the slot of a new layout.
        let mut server = server(&[1]);
        server.move_window(1, 200, 100);
        let free = frame(&server, 1);
        server.maximize_window(1);
        server.place_window(1, Place::Left);
        assert!(!maximized(&server));
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        assert!(server.restore_window(1));
        assert_eq!(frame(&server, 1), free);

        // A group on top has the slot empty: the window takes it.
        let mut server = self::server(&[1, 2]);
        server.place_window(2, Place::Right);
        server.raise(2);
        server.move_window(1, 200, 100);
        let free = frame(&server, 1);
        server.maximize_window(1);
        server.place_window(1, Place::Left);
        assert!(!maximized(&server));
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        assert!(server.restore_window(1));
        assert_eq!(frame(&server, 1), free);
    }

    #[test]
    fn a_maximized_member_leaves_the_other_windows_of_its_group_where_they_are() {
        let mut server = server(&[1, 2]);
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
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
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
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
        server.place_window(2, Place::Left);
        server.raise(2);
        server.place_window(1, Place::Right);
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

        server.place_window(1, Place::Left);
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
        server.place_window(1, Place::Top);
        server.raise(1);
        assert_eq!(frame(&server, 1), rect(6, 6, 1268, 391));

        // No empty slot gives the upper right quarter: the window gets the
        // slot of a new layout, and the first window stays as it is.
        server.place_window(2, Place::UpperRight);
        assert_eq!(server.windows.tiles.count(), 2);
        assert_eq!(frame(&server, 1), rect(6, 6, 1268, 391));
    }

    #[test]
    fn an_empty_half_is_split_for_a_quarter_without_moving_a_window() {
        let mut server = server(&[1, 2]);
        server.place_window(1, Place::Left);
        server.raise(1);

        server.place_window(2, Place::UpperRight);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 391));
    }

    #[test]
    fn a_window_above_the_group_separates_it_from_a_new_snap() {
        // A free window above the group is a barrier (MIKSPEC-0074.R68).
        let mut server = server(&[1, 2, 3]);
        server.place_window(1, Place::Left);
        server.raise(1);
        server.raise(3);
        server.place_window(2, Place::Right);
        assert_eq!(server.windows.tiles.count(), 2);

        // A maximized window is one too.
        let mut server = self::server(&[1, 2, 3]);
        server.place_window(1, Place::Left);
        server.maximize_window(3);
        server.raise(3);
        server.place_window(2, Place::Right);
        assert_eq!(server.windows.tiles.count(), 2);
    }

    #[test]
    fn a_member_with_mates_stays_in_its_group() {
        let mut server = server(&[1, 2, 3]);
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
        assert_eq!(server.windows.tiles.count(), 1);
        server.raise(2);

        // Left on the window at the left changes nothing, and Right on it
        // exchanges the two windows: they never share a slot.
        server.place_window(1, Place::Left);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 788));
        server.place_window(1, Place::Right);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 1), rect(643, 6, 631, 788));
        assert_eq!(frame(&server, 2), rect(6, 6, 631, 788));

        // No slot of its group has the role of the top half: nothing.
        server.place_window(1, Place::Top);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 1), rect(643, 6, 631, 788));
    }

    #[test]
    fn a_member_dragged_to_the_other_edge_exchanges_with_its_mate() {
        let mut server = server(&[1, 2]);
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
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
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
        server.raise(2);

        // Moved a little, the window is in its slot again, and a torn one
        // leaves its group with the frame that it has (MIKSPEC-0110.R5).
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
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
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
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
        server.raise(2);

        // A free window is raised between the two members, and the member
        // released over the top of its own slot is next to its group again
        // (MIKSPEC-0074.R66).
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
        server.snap_window(1, Place::Left);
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
        server.snap_window(1, Place::Left);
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
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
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
        // along the other axis (MIKSPEC-0110.R3).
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
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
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
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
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
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
        server.raise(2);

        // The window 3 is released over the top of the slot of the window 2,
        // and over the middle of the slot of the window 1: no snap target is
        // there, so it stays where it is and the group is as it was.
        for point in [(950.0, 10.0), (320.0, 400.0)] {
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
        server.place_window(1, Place::Left);
        server.raise(1);
        server.place_window(2, Place::Right);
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
        server.snap_window(1, Place::Left);
        server.snap_window(2, Place::UpperRight);
        assert_eq!(server.windows.tiles.count(), 2);
        server.raise(2);

        // The group of the quarters is on top, and it has the lower right
        // and the lower left quarter empty.
        server.place_window(3, Place::LowerRight);
        assert_eq!(server.windows.tiles.count(), 2);
        assert_eq!(frame(&server, 3), rect(643, 403, 631, 391));
        server.place_window(4, Place::LowerLeft);
        assert_eq!(server.windows.tiles.count(), 2);
        assert_eq!(frame(&server, 4), rect(6, 403, 631, 391));
    }
}
