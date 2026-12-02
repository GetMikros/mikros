//! What the connections share: the settings, the watches, and the
//! connections that events go to (MIKSPEC-0108.R10).

use super::convert::{admin_entries_out, entries_out, origin_out};
use crate::engine::{Client, Engine, Entry, Notice};
use crate::rate::Rate;
use crate::watch::{self, Event, Origin, Watches};
use mikros_rt::interfaces::mikros::settings::{
    AdminAsyncServer, AdminEntry, PreferencesAsyncServer,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::{Rc, Weak};

/// The server that a connection's events go to.
pub enum Peer {
    Preferences(Weak<PreferencesAsyncServer>),
    #[allow(dead_code)]
    Admin(Weak<AdminAsyncServer>),
}

/// A connection of a client.
pub struct Connection {
    pub peer: Peer,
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

    pub fn add(&mut self, peer: Peer, client: Client) -> u64 {
        self.next += 1;
        let connection = Connection {
            peer,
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
        let Some(connection) = self.connections.get(&event.connection) else {
            return;
        };
        let user = connection.client.user;

        let sent = match &connection.peer {
            Peer::Preferences(server) => server.upgrade().map(|server| {
                server.server().send_on_changed(
                    event.watch,
                    entries_out(&event.entries),
                    origin_out(event.origin),
                )
            }),
            Peer::Admin(server) => server.upgrade().map(|server| {
                let shown = |key: &str| !self.engine.read_protected(user, key);
                server.server().send_on_changed(
                    event.watch,
                    admin_entries_out(&event.entries, shown),
                    origin_out(event.origin),
                )
            }),
        };

        // A closed channel is not a loss: its connection ends.
        if matches!(sent, Some(Err(e)) if e != mikros_rt::interfaces::__midl::Error::Closed) {
            self.lost.insert(key);
        }
    }

    /// Sends the events of the keys `keys`, whose value is not the same for
    /// every user, to the watchers of them, each with its own user's value
    /// (MIKSPEC-0108.R10), made by the connection `by`.
    #[allow(dead_code)]
    pub fn deliver_keys(&mut self, keys: &[String], by: Option<u64>) {
        let mut events: BTreeMap<(u64, u64), Vec<Entry>> = BTreeMap::new();

        for key in keys {
            for w in self.watches.watching(key) {
                let Some((value, source)) = self.engine.entry_of(w.user, key) else {
                    continue;
                };
                let entry = Entry {
                    key: key[w.strip.len()..].to_string(),
                    value,
                    source,
                };
                events
                    .entry((w.connection, w.watch))
                    .or_default()
                    .push(entry);
            }
        }

        for ((connection, watch), entries) in events {
            let origin = match by == Some(connection) {
                true => Origin::SelfMade,
                false => Origin::Other,
            };
            for chunk in entries.chunks(32) {
                let entries = chunk.to_vec();
                self.send(Event {
                    connection,
                    watch,
                    entries,
                    origin,
                });
            }
        }
    }

    /// Sends every entry of the prefix of the watch `watch` of the
    /// administrator's connection `id`, in the order of the keys, in events
    /// of at most 32 (MIKSPEC-0108.R10).
    #[allow(dead_code)]
    pub fn send_initial_admin(&mut self, id: u64, watch: u64) {
        let Some((prefix, user)) = self.watches.prefix(watch).map(|(p, u)| (p.to_string(), u))
        else {
            return;
        };
        let Some(Peer::Admin(server)) = self.connections.get(&id).map(|c| &c.peer) else {
            return;
        };
        let Some(server) = server.upgrade() else {
            return;
        };

        self.lost.remove(&(id, watch));
        let entries = self.engine.admin_entries(user, &prefix);
        for chunk in entries.chunks(32) {
            let wire: Vec<AdminEntry> = chunk
                .iter()
                .map(|(key, value)| AdminEntry {
                    key: key.clone(),
                    value: value.as_ref().map(|(v, _)| super::convert::value_out(v)),
                    source: super::convert::source_out(
                        value
                            .as_ref()
                            .map_or(crate::engine::Source::Default, |(_, s)| *s),
                    ),
                })
                .collect();
            let sent = server
                .server()
                .send_on_changed(watch, wire, origin_out(Origin::Initial));
            if matches!(sent, Err(e) if e != mikros_rt::interfaces::__midl::Error::Closed) {
                self.lost.insert((id, watch));
                return;
            }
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
            match self
                .connections
                .get(&id)
                .map(|c| matches!(c.peer, Peer::Admin(_)))
            {
                Some(true) => self.send_initial_admin(id, watch),
                _ => self.send_initial(id, watch),
            }
        }
    }
}
