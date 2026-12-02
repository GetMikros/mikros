//! What the connections share: the settings, the watches, and the
//! connections that events go to (MIKSPEC-0108.R10).

use super::convert::{entries_out, origin_out};
use crate::engine::{Client, Engine, Notice};
use crate::rate::Rate;
use crate::watch::{self, Event, Origin, Watches};
use mikros_rt::interfaces::mikros::settings::PreferencesAsyncServer;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::{Rc, Weak};

/// A connection of a client.
pub struct Connection {
    pub server: Weak<PreferencesAsyncServer>,
    pub client: Client,
    pub rate: Rate,
}

pub struct State {
    pub engine: Engine,
    pub watches: Watches,
    connections: BTreeMap<u64, Connection>,
    next: u64,
    /// The watches that an event could not be queued for, which get every
    /// entry of their prefix again (MIKSPEC-0108.R10).
    lost: BTreeSet<(u64, u64)>,
}

pub type Shared = Rc<RefCell<State>>;

impl State {
    pub fn new(engine: Engine) -> State {
        State {
            engine,
            watches: Watches::default(),
            connections: BTreeMap::new(),
            next: 0,
            lost: BTreeSet::new(),
        }
    }

    pub fn add(&mut self, server: Weak<PreferencesAsyncServer>, client: Client) -> u64 {
        self.next += 1;
        let connection = Connection {
            server,
            client,
            rate: Rate::default(),
        };
        self.connections.insert(self.next, connection);
        self.next
    }

    pub fn connection(&mut self, id: u64) -> Option<&mut Connection> {
        self.connections.get_mut(&id)
    }

    /// Forgets the connection `id`, gives back the transient values that
    /// it held and says so to the watchers.
    pub fn close(&mut self, id: u64) {
        self.watches.close_all(id);
        self.lost.retain(|(c, _)| *c != id);
        self.connections.remove(&id);
        let notices = self.engine.connection_closed(id);
        self.deliver(&notices, None);
    }

    /// Sends the events that `notices` make, made by the connection `by`.
    pub fn deliver(&mut self, notices: &[Notice], by: Option<u64>) {
        let events = self.watches.events(notices, by);
        for event in events {
            self.send(event);
        }
    }

    fn send(&mut self, event: Event) {
        let key = (event.connection, event.watch);
        if self.lost.contains(&key) {
            return;
        }
        let Some(server) = self
            .connections
            .get(&event.connection)
            .and_then(|c| c.server.upgrade())
        else {
            return;
        };

        let sent = server.server().send_on_changed(
            event.watch,
            entries_out(&event.entries),
            origin_out(event.origin),
        );
        // A closed channel is not a loss: its connection ends.
        if matches!(sent, Err(e) if e != mikros_rt::interfaces::__midl::Error::Closed) {
            self.lost.insert(key);
        }
    }

    /// Sends every entry of the prefix of the watch `watch` of the
    /// connection `id`, as a new watch gets them.
    pub fn send_initial(&mut self, id: u64, watch: u64) {
        let Some((prefix, _)) = self.watches.prefix(watch).map(|(p, u)| (p.to_string(), u)) else {
            return;
        };
        let Some(client) = self.connections.get(&id).map(|c| c.client.clone()) else {
            return;
        };
        let relative = prefix
            .strip_prefix(&format!("{}/", client.app))
            .unwrap_or("");
        let Ok(groups) = watch::initial(&mut self.engine, &client, relative) else {
            return;
        };

        self.lost.remove(&(id, watch));
        for entries in groups {
            self.send(Event {
                connection: id,
                watch,
                entries,
                origin: Origin::Initial,
            });
        }
    }

    /// Tries again for the watches that lost an event.
    pub fn resend_lost(&mut self) {
        let lost: Vec<(u64, u64)> = self.lost.iter().copied().collect();
        for (id, watch) in lost {
            self.send_initial(id, watch);
        }
    }
}
