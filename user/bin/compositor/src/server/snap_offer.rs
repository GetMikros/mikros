//! `mikros_snap_offer_v1` (MIKSPEC-0076.R40): after a window was given a
//! slot and its group has slots with no window, the part of the shell with
//! the role `snap-offer` is told the empty slots and the windows that fit
//! them, and may pick one pair. This module keeps the offer that is open,
//! which is at most one, builds it from the solver's state and gives the
//! picked window its slot (MIKSPEC-0110.R26).

use super::grid::Cells;
use super::solve::{self, GroupId, WindowId};
use super::{ClientId, ProtocolError, Rect, Request, Resource, Server, SurfaceId};
use crate::wayland::protocols::mikros_snap_offer_v1;
use crate::wayland::wire::{Arg, ObjectId};
use std::collections::BTreeSet;

pub const VERSION: u32 = 1;
/// The role of the client that sees the global.
pub const ROLES: &[&str] = &["snap-offer"];
/// The most bytes of a title that an offer tells.
const TITLE_MAX: usize = 256;

/// What an offer looked like when it began, which tells whether the group
/// or one of its windows changed since.
#[derive(Clone, Debug, PartialEq)]
struct Stamp {
    group: Option<solve::Group>,
    windows: Vec<(SurfaceId, bool)>,
    area: Rect,
}

/// The offer that is open.
#[derive(Debug)]
pub(super) struct Offer {
    serial: u32,
    /// The part's client and its `mikros_snap_offer_v1` object.
    client: ClientId,
    object: ObjectId,
    group: GroupId,
    /// The cells of each slot by its index, and each candidate by its id.
    slots: Vec<Cells>,
    candidates: Vec<WindowId>,
    /// The pairs of a slot's index and a candidate's id that fit.
    fits: BTreeSet<(u32, u32)>,
    stamp: Stamp,
    /// The window that had the keyboard focus when the offer began.
    focus: Option<SurfaceId>,
}

/// The offer of the server.
#[derive(Debug, Default)]
pub(super) struct Offers {
    current: Option<Offer>,
}

/// `title` cut at a character boundary to at most `TITLE_MAX` bytes.
fn cut(title: &str) -> &str {
    let mut end = title.len().min(TITLE_MAX);
    while !title.is_char_boundary(end) {
        end -= 1;
    }
    &title[..end]
}

impl Server {
    pub(super) fn snap_offer_request(
        &mut self,
        request: Request,
        args: Vec<Arg>,
    ) -> Result<(), ProtocolError> {
        let decoded = mikros_snap_offer_v1::Request::decode(request.opcode, args)
            .map_err(|e| ProtocolError::invalid_method(request.object, format!("{e:?}")))?;
        let is_current = |o: &Offer, serial| {
            o.client == request.client && o.object == request.object && o.serial == serial
        };

        match decoded {
            mikros_snap_offer_v1::Request::Pick { serial, index, id } => {
                let offer = self.offers.current.as_ref();
                let chosen = offer
                    .filter(|o| is_current(o, serial) && o.fits.contains(&(index, id)))
                    .map(|o| (o.group, o.slots[index as usize], o.candidates[id as usize]));
                if let Some((group, cells, window)) = chosen {
                    let state = self.solver_state();
                    // A window that closed or was minimized since is not placed.
                    let present = state.window(window).is_some_and(|w| !w.minimized);
                    let plan = solve::into_slot(&state, window, group, cells).filter(|_| present);
                    if let Some(plan) = plan {
                        self.commit_plan(&plan);
                    }
                    self.end_offer();
                }
            }

            mikros_snap_offer_v1::Request::Dismiss { serial } => {
                if self
                    .offers
                    .current
                    .as_ref()
                    .is_some_and(|o| is_current(o, serial))
                {
                    self.end_offer();
                }
            }

            mikros_snap_offer_v1::Request::Destroy => {
                // The object goes, so nothing is sent to it.
                if self
                    .offers
                    .current
                    .as_ref()
                    .is_some_and(|o| o.client == request.client && o.object == request.object)
                {
                    self.offers.current = None;
                }
                self.client_mut(request).destroy(request.object);
            }
        }
        Ok(())
    }

    /// Forgets the offer of `client`, which went.
    pub(super) fn forget_client_offer(&mut self, client: ClientId) {
        if self
            .offers
            .current
            .as_ref()
            .is_some_and(|o| o.client == client)
        {
            self.offers.current = None;
        }
    }

    /// Ends the offer that is open, if one is, and tells its part.
    pub(super) fn end_offer(&mut self) -> bool {
        let Some(offer) = self.offers.current.take() else {
            return false;
        };
        if let Some(c) = self.clients.get_mut(&offer.client) {
            mikros_snap_offer_v1::send_end(&mut c.out, offer.object, offer.serial);
        }
        true
    }

    /// The part to offer to: the first client with the role that bound the
    /// offer global and the output, with the object and the output.
    fn offer_part(&self) -> Option<(ClientId, ObjectId, ObjectId)> {
        self.clients
            .iter()
            .filter(|(_, c)| c.has_role("snap-offer"))
            .find_map(|(&id, _)| {
                let object = self.objects_of(id, Resource::SnapOffer).first()?.0;
                let output = self.objects_of(id, Resource::Output).first()?.0;
                Some((id, object, output))
            })
    }

    /// What the group `group`, its windows and the `candidates` look like now.
    fn offer_stamp(&self, group: GroupId, candidates: &[WindowId]) -> Stamp {
        let state = self.solver_state();
        let windows = state.stack.iter().map(|w| (w.id, w.minimized));
        let mut members = state.group(group).map_or_else(Vec::new, |g| {
            g.seats.iter().map(|s| s.window).collect::<Vec<_>>()
        });
        members.extend_from_slice(candidates);

        Stamp {
            group: state.group(group).cloned(),
            windows: windows.filter(|(id, _)| members.contains(id)).collect(),
            area: state.area,
        }
    }

    /// Makes the offer of the empty slots of the group of `window`, which
    /// was just given a slot, to the part that provides the role, and ends
    /// an offer that was open. It does nothing when no part is there to
    /// offer to or the group has no empty slot (MIKSPEC-0110.R26).
    pub(super) fn offer_after_snap(&mut self, window: SurfaceId) {
        self.end_offer();
        let Some((client, object, output)) = self.offer_part() else {
            return;
        };

        let state = self.solver_state();
        let group = state
            .window(window)
            .and_then(|w| w.group)
            .and_then(|id| state.group(id))
            .filter(|g| g.grid.kind != super::grid::Kind::Maximized);
        let Some(group) = group else {
            return;
        };

        let held = group.seats.iter().fold(0, |all, s| all | s.cells);
        let slots: Vec<Cells> = (0..group.grid.cells())
            .map(|c| 1 << c)
            .filter(|c| held & c == 0)
            .collect();
        if slots.is_empty() {
            return;
        }

        let candidates: Vec<WindowId> = state
            .stack
            .iter()
            .filter(|w| w.id != window && !w.minimized)
            .map(|w| w.id)
            .collect();
        let rect = |cells| group.grid.region_rect(cells, state.area);
        let mut fits = BTreeSet::new();

        for (i, &cells) in slots.iter().enumerate() {
            for (j, &candidate) in candidates.iter().enumerate() {
                if solve::fits(&state, candidate, rect(cells)) {
                    fits.insert((i as u32, j as u32));
                }
            }
        }

        let serial = self.next_serial();
        let stamp = self.offer_stamp(group.id, &candidates);
        let offer = Offer {
            serial,
            client,
            object,
            group: group.id,
            slots,
            candidates,
            fits,
            stamp,
            focus: self.keyboard_focus(),
        };
        let rects: Vec<Rect> = offer.slots.iter().map(|&c| rect(c)).collect();
        self.send_offer(&offer, output, &rects);
        self.offers.current = Some(offer);
    }

    /// Escape ends the offer and is the compositor's, which says whether an
    /// offer was open.
    pub(super) fn escape_offer(&mut self) -> bool {
        self.end_offer()
    }

    /// A press of a pointer button ends the offer unless the surface under
    /// the pointer is one of the part's.
    pub(super) fn press_ends_offer(&mut self) {
        let part = self.offers.current.as_ref().map(|o| o.client);
        let under = self.pointer_client();
        if part.is_some() && under != part {
            self.end_offer();
        }
    }

    /// A change of the keyboard focus to `focus` ends the offer when it is
    /// another than the one that the offer began with.
    pub(super) fn focus_ends_offer(&mut self, focus: Option<SurfaceId>) {
        if self
            .offers
            .current
            .as_ref()
            .is_some_and(|o| o.focus != focus)
        {
            self.end_offer();
        }
    }

    /// Ends the offer when its group or one of the windows of its group
    /// changed, closed or was minimized, or the output went.
    pub(super) fn update_offer(&mut self) {
        let Some(offer) = self.offers.current.as_ref() else {
            return;
        };
        if self.screen.is_none() || self.offer_stamp(offer.group, &offer.candidates) != offer.stamp
        {
            self.end_offer();
        }
    }

    /// Sends the events of `offer`, which has the slots `rects` and the
    /// output `output` of its part.
    fn send_offer(&mut self, offer: &Offer, output: ObjectId, rects: &[Rect]) {
        let described: Vec<(String, String)> = offer
            .candidates
            .iter()
            .map(|&id| {
                let s = self.surfaces.get(&id);
                let title = s.and_then(|s| s.xdg.as_ref()).map(|x| x.title.clone());
                let app_id = s.and_then(|s| self.clients.get(&s.client)?.app_id.clone());
                (title.unwrap_or_default(), app_id.unwrap_or_default())
            })
            .collect();
        let Some(c) = self.clients.get_mut(&offer.client) else {
            return;
        };

        let (o, serial) = (offer.object, offer.serial);
        mikros_snap_offer_v1::send_begin(&mut c.out, o, serial, output);
        for (i, r) in rects.iter().enumerate() {
            let size = (r.width.max(0) as u32, r.height.max(0) as u32);
            mikros_snap_offer_v1::send_slot(
                &mut c.out, o, serial, i as u32, r.x, r.y, size.0, size.1,
            );
        }

        for (id, (title, app_id)) in described.iter().enumerate() {
            let title = cut(title);
            mikros_snap_offer_v1::send_candidate(&mut c.out, o, serial, id as u32, title, app_id);
        }
        for &(index, id) in &offer.fits {
            mikros_snap_offer_v1::send_fit(&mut c.out, o, serial, index, id);
        }
        mikros_snap_offer_v1::send_done(&mut c.out, o, serial);
    }
}

#[cfg(test)]
mod tests {
    use super::super::solve::cell;
    use super::super::tests::TestClient;
    use super::super::windows::tests::toplevel;
    use super::super::xdg::XdgState;
    use super::*;
    use crate::wayland::protocols::{wl_display, wl_output, wl_registry};
    use crate::wayland::wire::NewId;

    /// The server with the windows 1, 2 and 3 of the client 1, titled
    /// "one", "two" and "three", and the part, the client 2, with the
    /// registry 2, the output 4 and the offer object 10.
    fn setup() -> (Server, TestClient) {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        server.connect();
        for (id, title) in [(1, "one"), (2, "two"), (3, "three")] {
            toplevel(&mut server, id, 10 + id, (400, 300));
            let mut xdg = XdgState::windowed(None, false);
            xdg.title = title.into();
            server.surfaces.get_mut(&id).unwrap().xdg = Some(xdg);
        }
        let part = TestClient {
            id: server.connect_component(vec!["snap-offer".into()], "test.snap".into()),
            imports: Default::default(),
        };
        part.send(&mut server, 1, 1, vec![Arg::NewId(NewId(2))]);
        part.bind(&mut server, 2, &wl_output::INTERFACE, 4);
        part.bind(&mut server, 2, &mikros_snap_offer_v1::INTERFACE, 10);
        part.drain(&mut server);
        (server, part)
    }

    fn events(server: &mut Server, part: &TestClient) -> Vec<(u16, Vec<Arg>)> {
        let all = part.events(server, &|id| match id {
            1 => &wl_display::EVENTS,
            4 => &wl_output::EVENTS,
            10 => &mikros_snap_offer_v1::EVENTS,
            _ => &wl_registry::EVENTS,
        });
        all.into_iter()
            .filter(|e| e.0 == 10)
            .map(|e| (e.1, e.2))
            .collect()
    }

    const BEGIN: u16 = 0;
    const SLOT: u16 = 1;
    const CANDIDATE: u16 = 2;
    const FIT: u16 = 3;
    const DONE: u16 = 4;
    const END: u16 = 5;

    fn opcodes(events: &[(u16, Vec<Arg>)]) -> Vec<u16> {
        events.iter().map(|e| e.0).collect()
    }

    /// The serial of the first `begin` in `events`.
    fn serial_of(events: &[(u16, Vec<Arg>)]) -> u32 {
        let begin = events.iter().find(|e| e.0 == BEGIN).unwrap();
        match begin.1[0] {
            Arg::Uint(s) => s,
            _ => panic!("a serial"),
        }
    }

    /// The id of the candidate with the title `title` in `events`.
    fn candidate(events: &[(u16, Vec<Arg>)], title: &str) -> u32 {
        let found = events
            .iter()
            .find(|e| e.0 == CANDIDATE && e.1[2] == Arg::String(Some(title.into())));
        match found.unwrap().1[1] {
            Arg::Uint(id) => id,
            _ => panic!("an id"),
        }
    }

    fn pick(server: &mut Server, part: &TestClient, args: [u32; 3]) {
        part.send(server, 10, 0, args.into_iter().map(Arg::Uint).collect());
    }

    fn frame(server: &Server, id: SurfaceId) -> Rect {
        server
            .windows()
            .iter()
            .find(|w| w.surface == id)
            .unwrap()
            .frame
    }

    #[test]
    fn offers_the_empty_slots_and_the_other_windows_after_a_snap() {
        let (mut server, part) = setup();
        server.snap(1, cell::LEFT);
        let sent = events(&mut server, &part);

        // begin, the two slots of the right half, two windows that each fit
        // both, and done.
        assert_eq!(
            opcodes(&sent),
            [
                BEGIN, SLOT, SLOT, CANDIDATE, CANDIDATE, FIT, FIT, FIT, FIT, DONE
            ]
        );
        let serial = serial_of(&sent);
        assert_eq!(sent[0].1, [Arg::Uint(serial), Arg::Object(Some(4))]);

        let rect = |i: usize, r: [i32; 4]| {
            let want = [Arg::Uint(i as u32), Arg::Int(r[0]), Arg::Int(r[1])]
                .into_iter()
                .chain([Arg::Uint(r[2] as u32), Arg::Uint(r[3] as u32)]);
            assert!(
                sent[1 + i].1[1..]
                    .iter()
                    .eq(want.collect::<Vec<_>>().iter())
            );
        };
        rect(0, [643, 6, 631, 391]);
        rect(1, [643, 403, 631, 391]);
        let (two, three) = (candidate(&sent, "two"), candidate(&sent, "three"));
        assert_ne!(two, three);
        assert!(sent.iter().all(|e| e.1[0] == Arg::Uint(serial)));
        assert_eq!(sent[3].1[3], Arg::String(Some(String::new())));
    }

    #[test]
    fn makes_no_offer_without_a_part_that_bound_the_global_and_the_output() {
        let (mut server, part) = setup();
        let nothing = TestClient {
            id: server.connect_component(vec!["taskbar".into()], "x".into()),
            imports: Default::default(),
        };
        server.snap(1, cell::LEFT);
        assert!(events(&mut server, &nothing).is_empty());
        assert!(server.offers.current.is_some());
        drop(part);

        // A part that did not bind the output or the global.
        let mut server = Server::new();
        server.set_screen((1280, 800));
        server.connect();
        for id in [1, 2] {
            toplevel(&mut server, id, 10 + id, (400, 300));
            server.surfaces.get_mut(&id).unwrap().xdg = Some(XdgState::windowed(None, false));
        }
        let id = server.connect_component(vec!["snap-offer".into()], "p".into());
        let lazy = TestClient {
            id,
            imports: Default::default(),
        };
        lazy.send(&mut server, 1, 1, vec![Arg::NewId(NewId(2))]);
        server.snap(1, cell::LEFT);
        assert!(server.offers.current.is_none());
        lazy.bind(&mut server, 2, &mikros_snap_offer_v1::INTERFACE, 10);
        server.snap(2, cell::RIGHT);
        assert!(server.offers.current.is_none());
    }

    #[test]
    fn offers_the_global_only_to_the_part_of_the_role() {
        let mut server = Server::new();
        let listed = |server: &mut Server, id: ClientId| {
            let client = TestClient {
                id,
                imports: Default::default(),
            };
            client.send(server, 1, 1, vec![Arg::NewId(NewId(2))]);
            let name = Arg::String(Some("mikros_snap_offer_v1".into()));
            let events = client.events(server, &|_| &wl_registry::EVENTS);
            events.iter().any(|e| e.2.get(1) == Some(&name))
        };
        let part = server.connect_component(vec!["snap-offer".into()], "a".into());
        let taskbar = server.connect_component(vec!["taskbar".into()], "b".into());
        let bare = server.connect_component(vec![], "c".into());
        let app = server.connect_client("org.example.app".into());
        assert!(listed(&mut server, part));
        assert!(
            ![taskbar, bare, app]
                .into_iter()
                .any(|id| listed(&mut server, id))
        );
    }

    #[test]
    fn makes_no_offer_after_an_exchange_a_swap_or_a_maximization_or_when_nothing_is_empty() {
        use super::super::solve::{Intent, Want};
        let (mut server, part) = setup();
        // 1 in the upper left, 2 in the lower left: the right half is empty.
        server.snap(1, cell::UL);
        server.raise(1);
        server.snap(2, cell::LL);
        events(&mut server, &part);

        // An exchange of the two.
        assert!(server.apply_intent(1, Intent::Place(Want::quarters(cell::LL))));
        assert!(events(&mut server, &part).is_empty());
        // The window keeps the slot that it holds.
        assert!(server.apply_intent(1, Intent::Place(Want::quarters(cell::LL))));
        assert!(events(&mut server, &part).is_empty());
        // A swap with the window of the other slot.
        let swap = Intent::Swap {
            with: 2,
            from: (0, 0),
        };
        assert!(server.apply_intent(1, swap));
        assert!(events(&mut server, &part).is_empty());
        // A maximization.
        assert!(server.apply_intent(1, Intent::Maximize));
        assert!(events(&mut server, &part).is_empty());

        // A group with no empty slot.
        let (mut server, part) = setup();
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        let sent = events(&mut server, &part);
        assert_eq!(opcodes(&sent).iter().filter(|&&o| o == BEGIN).count(), 1);
        let ended = opcodes(&sent).iter().filter(|&&o| o == END).count();
        assert_eq!(ended, 1);
        assert!(server.offers.current.is_none());
    }

    #[test]
    fn lists_only_the_windows_that_are_not_minimized_and_fit_each_slot() {
        let (mut server, part) = setup();
        server.set_minimized(2, true);
        // 3 needs more width than a quarter has.
        server
            .surfaces
            .get_mut(&3)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .min_size = (700, 0);
        server.snap(1, cell::LEFT);
        let sent = events(&mut server, &part);
        let titles: Vec<_> = sent.iter().filter(|e| e.0 == CANDIDATE).collect();
        assert_eq!(titles.len(), 1);
        assert_eq!(titles[0].1[2], Arg::String(Some("three".into())));
        // The right half is two slots of 631 by 391, narrower than 700.
        assert!(sent.iter().all(|e| e.0 != FIT));
    }

    #[test]
    fn cuts_a_title_at_a_character_boundary() {
        assert_eq!(cut("abc"), "abc");
        let long = "é".repeat(300);
        assert_eq!(cut(&long).len(), 256);
        let odd = format!("a{}", "é".repeat(200));
        assert_eq!(cut(&odd).len(), 255);

        let (mut server, part) = setup();
        server
            .surfaces
            .get_mut(&2)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .title = long;
        server.snap(1, cell::LEFT);
        let sent = events(&mut server, &part);
        let told = sent
            .iter()
            .find(|e| e.0 == CANDIDATE && e.1[1] == Arg::Uint(0));
        let Some((_, args)) = told else {
            panic!("a candidate")
        };
        let Arg::String(Some(title)) = &args[2] else {
            panic!("a title")
        };
        assert!(title.len() <= 256 && title.starts_with('é'));
    }

    #[test]
    fn a_pick_of_a_pair_that_fit_gives_the_window_the_slot_and_ends_the_offer() {
        let (mut server, part) = setup();
        server.snap(1, cell::LEFT);
        let sent = events(&mut server, &part);
        let serial = serial_of(&sent);
        let (before1, before3) = (frame(&server, 1), frame(&server, 3));
        let two = candidate(&sent, "two");

        pick(&mut server, &part, [serial, 1, two]);
        assert_eq!(
            frame(&server, 2),
            Rect {
                x: 643,
                y: 403,
                width: 631,
                height: 391
            }
        );
        assert_eq!((frame(&server, 1), frame(&server, 3)), (before1, before3));
        let after = events(&mut server, &part);
        assert_eq!(opcodes(&after), [END]);
        assert_eq!(after[0].1, [Arg::Uint(serial)]);
        assert!(server.offers.current.is_none());
        // The group holds both windows and no offer follows the pick.
        assert_eq!(server.windows.tiles.count(), 1);
    }

    #[test]
    fn a_pick_gives_a_maximized_window_of_another_group_the_slot_and_leaves_its_slot_empty() {
        use super::super::solve::Want;
        let (mut server, part) = setup();
        // 3 alone in a group of thirds, 2 maximized, then 1 on the left.
        server.place_window(3, Want::thirds(0));
        server.maximize_window(2);
        events(&mut server, &part);
        server.snap(1, cell::LEFT);
        let sent = events(&mut server, &part);
        let serial = serial_of(&sent);
        let three = candidate(&sent, "three");
        let groups = server.windows.tiles.count();

        pick(&mut server, &part, [serial, 0, three]);
        let in_group = |server: &Server, id| server.with_window(id, |w| w.place.slot()).flatten();
        let slot = in_group(&server, 3).unwrap();
        assert_eq!(slot.cells, cell::UR);
        assert_eq!(in_group(&server, 1).unwrap().group, slot.group);
        // The group of thirds ended with its only window.
        assert_eq!(server.windows.tiles.count(), groups - 1);

        // The maximized window is picked as well: it is no longer maximized.
        events(&mut server, &part);
        server.snap(1, cell::UL);
        let sent = events(&mut server, &part);
        let (serial, two) = (serial_of(&sent), candidate(&sent, "two"));
        pick(&mut server, &part, [serial, 1, two]);
        let xdg = server.surfaces[&2].xdg.as_ref().unwrap();
        assert!(!xdg.maximized);
        assert_eq!(in_group(&server, 2).unwrap().cells, cell::LR);
    }

    #[test]
    fn ignores_a_pick_or_a_dismissal_with_another_serial_or_a_pair_that_did_not_fit() {
        let (mut server, part) = setup();
        server
            .surfaces
            .get_mut(&3)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .min_size = (700, 0);
        server.snap(1, cell::LEFT);
        let sent = events(&mut server, &part);
        let serial = serial_of(&sent);
        let (two, three) = (candidate(&sent, "two"), candidate(&sent, "three"));
        let before = frame(&server, 2);

        pick(&mut server, &part, [serial + 1, 0, two]);
        pick(&mut server, &part, [serial, 0, three]);
        pick(&mut server, &part, [serial, 5, two]);
        pick(&mut server, &part, [serial, 0, 9]);
        part.send(&mut server, 10, 1, vec![Arg::Uint(serial + 1)]);
        assert_eq!(part.error(&mut server), None);
        assert!(events(&mut server, &part).is_empty());
        assert_eq!(frame(&server, 2), before);
        assert!(server.offers.current.is_some());

        part.send(&mut server, 10, 1, vec![Arg::Uint(serial)]);
        let ended = events(&mut server, &part);
        assert_eq!(opcodes(&ended), [END]);
        assert!(server.offers.current.is_none());
        // Nothing is open, so a pick with the old serial changes nothing.
        pick(&mut server, &part, [serial, 0, two]);
        assert!(events(&mut server, &part).is_empty());
    }

    #[test]
    fn a_new_offer_ends_the_open_one_first_and_the_part_exiting_drops_it() {
        let (mut server, part) = setup();
        server.snap(1, cell::UL);
        let first = serial_of(&events(&mut server, &part));
        server.snap(2, cell::UR);
        let sent = events(&mut server, &part);
        assert_eq!(opcodes(&sent)[..2], [END, BEGIN]);
        assert_eq!(sent[0].1, [Arg::Uint(first)]);
        assert_ne!(serial_of(&sent[1..]), first);

        server.disconnect(&mut super::super::tests::FakeImports::default(), part.id);
        assert!(server.offers.current.is_none());
    }

    /// An open offer of the windows 2 and 3 to the group of 1 on the left.
    fn open_offer() -> (Server, TestClient, u32) {
        let (mut server, part) = setup();
        server.focus_keyboard(Some(1));
        server.snap(1, cell::LEFT);
        let serial = serial_of(&events(&mut server, &part));
        (server, part, serial)
    }

    /// The id that the open offer gives the window `window`.
    fn index_of(server: &Server, window: SurfaceId) -> u32 {
        let offer = server.offers.current.as_ref().unwrap();
        offer.candidates.iter().position(|&c| c == window).unwrap() as u32
    }

    fn ended(server: &mut Server, part: &TestClient, serial: u32) -> bool {
        let sent = events(server, part);
        sent.iter()
            .any(|e| e.0 == END && e.1 == [Arg::Uint(serial)])
            && server.offers.current.is_none()
    }

    #[test]
    fn escape_ends_the_offer_and_is_the_compositors_only_while_one_is_open() {
        let (mut server, part, serial) = open_offer();
        assert!(server.shortcut(1, true));
        assert!(ended(&mut server, &part, serial));
        // The release of the key that was consumed is not a client's either,
        // and a later Escape is the keyboard's.
        assert!(server.shortcut(1, false));
        assert!(!server.shortcut(1, true));
        assert!(events(&mut server, &part).is_empty());
    }

    /// A panel of 32 at the top, which is a surface of the part.
    fn part_panel(server: &mut Server) {
        use super::super::panel::Edge;
        super::super::windows::tests::panel(server, 50, Edge::Top, 32, false);
        server.surfaces.get_mut(&50).unwrap().client = 2;
        server.surfaces.get_mut(&50).unwrap().current.buffer = Some(60);
        server.buffer_sizes.insert(60, (1280, 32));
    }

    #[test]
    fn a_press_ends_the_offer_unless_it_is_on_a_surface_of_the_part() {
        let (mut server, part, serial) = open_offer();
        part_panel(&mut server);
        server.pointer_motion(300.0, 10.0, 0);
        server.pointer_button(272, true, 0);
        server.pointer_button(272, false, 0);
        assert!(server.offers.current.is_some());
        assert!(events(&mut server, &part).is_empty());

        // On the empty desktop, away from every surface.
        server.pointer_motion(1100.0, 700.0, 0);
        server.pointer_button(272, true, 0);
        assert!(ended(&mut server, &part, serial));
    }

    #[test]
    fn a_press_on_a_window_of_another_client_ends_the_offer() {
        let (mut server, part, serial) = open_offer();
        let at = frame(&server, 2);
        server.pointer_motion(f64::from(at.x + 20), f64::from(at.y + 20), 0);
        server.pointer_button(272, true, 0);
        assert!(ended(&mut server, &part, serial));
    }

    #[test]
    fn a_change_of_keyboard_focus_ends_the_offer_and_the_part_gets_no_focus() {
        let (mut server, part, serial) = open_offer();
        assert_eq!(server.keyboard_focus(), Some(1));
        // The same focus changes nothing.
        server.focus_keyboard(Some(1));
        assert!(server.offers.current.is_some());

        server.focus_keyboard(Some(2));
        assert!(ended(&mut server, &part, serial));
        assert_eq!(server.keyboard_focus(), Some(2));
    }

    #[test]
    fn the_offer_ends_when_a_window_of_its_group_changes_closes_or_is_minimized() {
        for change in 0..3 {
            let (mut server, part, serial) = open_offer();
            server.update_toplevel_lists();
            assert!(server.offers.current.is_some());
            match change {
                0 => server.set_minimized(1, true),
                1 => {
                    server.surfaces.remove(&1);
                }
                _ => {
                    // The group changes: its window takes another region.
                    use super::super::grid::{Grid, Kind};
                    let area = server.work_area();
                    let grid = Grid::with_first_line(Kind::Quarters, area, 0.3);
                    server.windows.tiles.set_grid(1, grid);
                }
            }
            server.update_toplevel_lists();
            assert!(ended(&mut server, &part, serial), "change {change}");
        }
    }

    #[test]
    fn the_offer_ends_when_the_output_goes() {
        let (mut server, part, serial) = open_offer();
        server.update_toplevel_lists();
        assert!(server.offers.current.is_some());
        server.screen = None;
        server.update_toplevel_lists();
        assert!(ended(&mut server, &part, serial));
    }

    #[test]
    fn a_pick_of_a_candidate_that_closed_or_was_minimized_places_nothing_and_ends_the_offer() {
        for minimize in [false, true] {
            let (mut server, part, serial) = open_offer();
            // No update runs between the change and the pick.
            let two = index_of(&server, 2);
            if minimize {
                server.set_minimized(2, true);
            } else {
                server.surfaces.remove(&2);
            }
            let before = frame(&server, 3);
            pick(&mut server, &part, [serial, 0, two]);
            assert!(ended(&mut server, &part, serial), "minimize {minimize}");
            assert_eq!(frame(&server, 3), before);
            let in_slot = server.with_window(2, |w| w.place.slot()).flatten();
            assert!(in_slot.is_none());
        }
    }

    #[test]
    fn the_offer_ends_when_a_candidate_closes_or_is_minimized() {
        for minimize in [false, true] {
            let (mut server, part, serial) = open_offer();
            // Window 3 is a candidate, and in no group.
            if minimize {
                server.set_minimized(3, true);
            } else {
                server.surfaces.remove(&3);
            }
            server.update_toplevel_lists();
            assert!(ended(&mut server, &part, serial), "minimize {minimize}");
        }
    }

    #[test]
    fn a_change_of_the_group_ends_the_offer_without_a_refocus() {
        use super::super::grid::{Grid, Kind};
        let (mut server, part, serial) = open_offer();
        server.take_damage();
        assert!(server.offers.current.is_some());
        let area = server.work_area();
        let grid = Grid::with_first_line(Kind::Quarters, area, 0.3);
        server.windows.tiles.set_grid(1, grid);
        server.take_damage();
        assert!(ended(&mut server, &part, serial));
    }

    #[test]
    fn an_expansion_offers_nothing_and_a_contraction_offers_the_slot_it_leaves() {
        use super::super::solve::Want;
        let (mut server, part, serial) = open_offer();
        let two = index_of(&server, 2);
        // 2 takes the upper right, 1 the left half, the lower right is empty.
        pick(&mut server, &part, [serial, 0, two]);
        events(&mut server, &part);
        assert!(server.offers.current.is_none());

        // 2 expands over the lower right: no slot is empty.
        server.place_window(2, Want::quarters(cell::RIGHT));
        assert!(events(&mut server, &part).is_empty());
        assert!(server.offers.current.is_none());

        // 2 contracts: the lower right is empty again and is offered.
        server.place_window(2, Want::quarters(cell::UR));
        let sent = events(&mut server, &part);
        assert_eq!(opcodes(&sent)[..2], [BEGIN, SLOT]);
        assert_eq!(opcodes(&sent).iter().filter(|&&o| o == SLOT).count(), 1);
        assert!(server.offers.current.is_some());
    }
}
