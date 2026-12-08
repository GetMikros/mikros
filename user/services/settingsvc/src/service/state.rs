//! What the connections share: the settings, the watches, and the
//! connections that events go to (MIKSPEC-0108.R10).

use super::catalog::encode;
use super::convert::{admin_entries_out, entries_out, origin_out};
use crate::announce::Told;
use mikros_prefs::engine::{Client, Engine, Entry, Notice};
use mikros_prefs::rate::Rate;
use mikros_prefs::watch::{self, Event, Origin, Watches};
use mikros_rt::interfaces::mikros::settings::{
    AdminAsyncServer, AdminEntry, PreferencesAsyncServer,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::{Rc, Weak};

/// The server that a connection's events go to.
pub enum Peer {
    Preferences(Weak<PreferencesAsyncServer>),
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
    /// The catalog as its message, for the version that it was built for,
    /// none when it does not fit (MIKSPEC-0108.R29).
    catalog: Option<(u64, Option<Rc<Vec<u8>>>)>,
    /// The version of the catalog that each administrator was told of.
    told: Told,
}

/// What a watch is sent: the entries of the keys of one owner, or all of
/// those under its prefix, with an origin.
#[derive(Clone, Copy)]
struct Sending<'a> {
    owner: Option<&'a str>,
    origin: Origin,
}

pub type Shared = Rc<RefCell<State>>;

impl State {
    pub fn new(engine: Engine) -> State {
        State {
            told: Told::default(),
            catalog: None,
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
        if matches!(connection.peer, Peer::Admin(_)) {
            self.told.connect(self.next, self.engine.catalog_version());
        }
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
        self.told.close(id);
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

    /// The message of the catalog and its version. It is built when the
    /// version of the engine is not the one that was built for, and not for
    /// each request (MIKSPEC-0108.R29).
    pub fn catalog(&mut self) -> Option<(u64, Rc<Vec<u8>>)> {
        let version = self.engine.catalog_version();
        if !matches!(&self.catalog, Some((built, _)) if *built == version) {
            let bytes = encode(&self.engine.catalog()).map(Rc::new);
            if bytes.is_none() {
                mikros_rt::log!(Error, "settingsvc: the catalog does not fit its message");
            }
            self.catalog = Some((version, bytes));
        }
        let (_, bytes) = self.catalog.as_ref()?;
        bytes.clone().map(|bytes| (version, bytes))
    }

    /// Tells the administrators that the version of the catalog is not the
    /// one that they were told of. An event that cannot be queued is dropped,
    /// and the latest version is sent when this is called again, which the
    /// service does every tick (MIKSPEC-0108.R29).
    pub fn announce_catalog(&mut self) {
        let version = self.engine.catalog_version();

        for id in self.told.due(version) {
            let Some(Peer::Admin(server)) = self.connections.get(&id).map(|c| &c.peer) else {
                continue;
            };
            let Some(server) = server.upgrade() else {
                continue;
            };

            // A closed channel is not a loss: its connection ends.
            match server.server().send_on_catalog_changed(version) {
                Err(e) if e != mikros_rt::interfaces::__midl::Error::Closed => {}
                _ => self.told.told(id, version),
            }
        }
    }

    /// Sends the events of the keys `keys`, whose value is not the same for
    /// every user, to the watchers of them, each with its own user's value
    /// (MIKSPEC-0108.R10), made by the connection `by`.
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

    /// Sends each watch of the connections of the users that the schema of
    /// `owner` for `changed` now applies to, or no longer applies to, that a
    /// key of the owner starts with the prefix of, the entries of the keys
    /// of the owner under it that are served now, as for a new watch but
    /// with the origin `OTHER`, and nothing to any other watch
    /// (MIKSPEC-0108.R30).
    pub fn schema_changed(&mut self, owner: &str, changed: u32) {
        let all: Vec<(u64, u32, bool)> = self
            .connections
            .iter()
            .map(|(id, c)| (*id, c.client.user, matches!(c.peer, Peer::Admin(_))))
            .collect();

        for (id, user, admin) in all {
            if !self.engine.applying_changed(owner, changed, user) {
                continue;
            }
            for watch in self.watches.of_connection(id) {
                let to = Sending {
                    owner: Some(owner),
                    origin: Origin::Other,
                };
                match admin {
                    true => self.send_admin(id, watch, to),
                    false => self.send_prefs(id, watch, to),
                }
            }
        }
    }

    /// Sends every entry of the prefix of the watch `watch` of the
    /// administrator's connection `id`, in the order of the keys, in events
    /// of at most 32 (MIKSPEC-0108.R10).
    pub fn send_initial_admin(&mut self, id: u64, watch: u64) {
        let to = Sending {
            owner: None,
            origin: Origin::Initial,
        };
        self.send_admin(id, watch, to);
    }

    /// Sends every entry of the prefix of the watch `watch` of the
    /// connection `id`, as a new watch gets them.
    pub fn send_initial(&mut self, id: u64, watch: u64) {
        let to = Sending {
            owner: None,
            origin: Origin::Initial,
        };
        self.send_prefs(id, watch, to);
    }

    /// Sends the entries of the watch of an administrator's connection, of
    /// the keys of one owner only when `to` names it, and none when there
    /// are none.
    fn send_admin(&mut self, id: u64, watch: u64, to: Sending<'_>) {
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

        let entries = match to.owner {
            None => {
                self.lost.remove(&(id, watch));
                self.engine.admin_entries(user, &prefix)
            }
            Some(_) if self.lost.contains(&(id, watch)) => return,
            Some(owner) => self.engine.admin_owner_entries(user, owner, &prefix),
        };

        for chunk in entries.chunks(32) {
            let wire: Vec<AdminEntry> = chunk
                .iter()
                .map(|(key, value)| AdminEntry {
                    key: key.clone(),
                    value: value.as_ref().map(|(v, _)| super::convert::value_out(v)),
                    source: super::convert::source_out(
                        value
                            .as_ref()
                            .map_or(mikros_prefs::engine::Source::Default, |(_, s)| *s),
                    ),
                })
                .collect();
            let sent = server
                .server()
                .send_on_changed(watch, wire, origin_out(to.origin));
            if matches!(sent, Err(e) if e != mikros_rt::interfaces::__midl::Error::Closed) {
                self.lost.insert((id, watch));
                return;
            }
        }
    }

    /// Sends the entries of the watch of an app's connection, of the keys of
    /// one owner only when `to` names it, and none when there are none.
    fn send_prefs(&mut self, id: u64, watch: u64, to: Sending<'_>) {
        let Some((prefix, _)) = self.watches.prefix(watch).map(|(p, u)| (p.to_string(), u)) else {
            return;
        };
        let Some(client) = self.connections.get(&id).map(|c| c.client.clone()) else {
            return;
        };
        let relative = prefix
            .strip_prefix(&format!("{}/", client.app))
            .unwrap_or("");
        let groups = match to.owner {
            None => watch::initial(&mut self.engine, &client, relative),
            Some(owner) => watch::initial_of_owner(&mut self.engine, &client, owner, relative),
        };
        let Ok(groups) = groups else {
            return;
        };

        if to.owner.is_none() {
            self.lost.remove(&(id, watch));
        }
        for entries in groups {
            self.send(Event {
                connection: id,
                watch,
                entries,
                origin: to.origin,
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
