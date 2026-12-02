//! Where a window that is snapped to a half or a quarter gets its slot
//! (MIKSPEC-0074.R59): the first of seven rules that fits, which joins the
//! tile group of the window or of another window instead of making a group
//! of every snap.
//!
//! `decide` is a pure function of what the groups look like, and
//! `Server::place_window` collects that, runs the choice and fits the
//! windows to their slots.

use super::layout::{MAX_SLOTS, Place};
use super::tiles::Slot;
use super::{Server, SurfaceId};
use crate::server::layout::Direction;

/// A slot of a tile group, as the rules see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SlotInfo {
    pub index: usize,
    /// Where the slot lies in a layout of default bounds, if it is a half or
    /// a quarter (MIKSPEC-0074.R49).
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

/// What a snap does, the first of the rules of MIKSPEC-0074.R59 that fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Choice {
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
/// the first (MIKSPEC-0074.R59).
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
/// default bounds (MIKSPEC-0074.R59): a half is split for a quarter of it,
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

/// The first rule of MIKSPEC-0074.R59 that fits for `window`, which gets a
/// slot with the role `target`. `groups` are the candidate groups: the group
/// of the window first, when it is one, and the others in the order of their
/// highest windows in the stacking order. A window that is `maximized` is
/// given no rule for its own slot.
pub(super) fn decide(
    target: Place,
    window: SurfaceId,
    groups: &[GroupInfo],
    own: Option<Slot>,
    maximized: bool,
) -> Choice {
    let held = own.and_then(|slot| {
        let group = groups.iter().find(|g| g.id == slot.group)?;
        Some((group, group.slot(slot.index)?))
    });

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

    // (c) An empty slot with the role, in a candidate group.
    for group in groups {
        if let Some(slot) = group
            .slots
            .iter()
            .find(|s| s.role == Some(target) && s.holder.is_none())
        {
            return Choice::Take {
                slot: Slot {
                    group: group.id,
                    index: slot.index,
                },
            };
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

    // (e) A slot of another group that gives a part with the role when it is
    // split in two.
    if quarter(target) {
        let own_group = held.map(|(g, _)| g.id);
        for group in groups {
            if Some(group.id) == own_group || group.slots.len() >= MAX_SLOTS {
                continue;
            }
            for slot in &group.slots {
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
    /// The groups that a window of `surface` may be given a slot of: those
    /// that have no minimized window, the group of the window first and the
    /// others in the order of their highest windows in the stacking order.
    fn candidate_groups(&self, surface: SurfaceId) -> Vec<GroupInfo> {
        let area = self.work_area();
        let stack = self.windows();
        let own = stack
            .iter()
            .find(|w| w.surface == surface)
            .and_then(|w| w.place.slot())
            .map(|s| s.group);

        let mut groups: Vec<(usize, GroupInfo)> = Vec::new();
        for info in self.windows.tiles.infos(area) {
            let members: Vec<SurfaceId> = info.slots.iter().filter_map(|s| s.holder).collect();
            let height = |id| stack.iter().position(|w| w.surface == id);
            let minimized = members
                .iter()
                .any(|&m| stack.iter().any(|w| w.surface == m && w.minimized));
            if minimized {
                continue;
            }
            let top = members.iter().filter_map(|&m| height(m)).max().unwrap_or(0);
            let key = if Some(info.id) == own {
                usize::MAX
            } else {
                top
            };
            groups.push((key, info));
        }
        groups.sort_by_key(|(key, _)| std::cmp::Reverse(*key));
        groups.into_iter().map(|(_, g)| g).collect()
    }

    /// Gives the window of `surface` a slot with the role `target`, by the
    /// rules of MIKSPEC-0074.R59: it joins a group instead of making a new
    /// one wherever a rule allows it.
    pub fn place_window(&mut self, surface: SurfaceId, target: Place) {
        let Some(xdg) = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref()) else {
            return;
        };
        if xdg.fullscreen {
            return;
        }
        let maximized = xdg.maximized;

        let own = self.with_window(surface, |w| w.place.slot()).flatten();
        let groups = self.candidate_groups(surface);
        match decide(target, surface, &groups, own, maximized) {
            Choice::Keep => {
                if maximized {
                    self.leave_maximized(surface, own);
                } else {
                    self.fit_to_slot(surface);
                }
            }
            Choice::NewLayout => self.snap_to_layout(surface, target),
            choice => {
                if maximized {
                    self.windows_leave_maximized(surface);
                }
                self.run_choice(surface, choice);
                if maximized {
                    self.finish_leaving_maximized(surface);
                }
            }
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
        }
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
            Choice::Keep | Choice::NewLayout => {}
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
        server.place_window(2, Place::Right);
        assert_eq!(server.windows.tiles.count(), 1);
        server.place_window(2, Place::UpperRight);
        assert_eq!(server.windows.tiles.count(), 1);
        server.place_window(3, Place::Right);
        server.place_window(3, Place::LowerRight);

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
    fn a_top_half_that_is_split_gives_the_quarter_beside_its_window() {
        let mut server = server(&[1, 2]);
        server.place_window(1, Place::Top);
        assert_eq!(frame(&server, 1), rect(6, 6, 1268, 391));

        // The upper right quarter is the second part of the top half split
        // in two side by side, and the window that held the half keeps the
        // first part.
        server.place_window(2, Place::UpperRight);
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server, 1), rect(6, 6, 631, 391));
        assert_eq!(frame(&server, 2), rect(643, 6, 631, 391));
    }

    #[test]
    fn a_window_that_is_not_in_a_group_takes_the_slot_of_the_group_on_top() {
        let mut server = server(&[1, 2, 3, 4]);
        // Two groups of different layouts, made by the snaps of the new
        // layouts: two columns with a window on the left, and four quarters
        // with the windows 2 and 3 on the right.
        server.snap_window(1, Place::Left);
        server.snap_window(2, Place::UpperRight);
        server.place_window(3, Place::LowerRight);
        assert_eq!(server.windows.tiles.count(), 2);

        // The window 4 asks for the lower left quarter, which only the group
        // of the quarters has empty.
        server.place_window(4, Place::LowerLeft);
        assert_eq!(server.windows.tiles.count(), 2);
        assert_eq!(frame(&server, 4), rect(6, 403, 631, 391));
    }
}
