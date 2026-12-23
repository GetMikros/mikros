//! Watching keys (MIKSPEC-0108.R10): who watches which prefix, and the
//! events that a change makes for them.

use crate::engine::{Client, Engine, Entry, Error, Notice};
use std::collections::BTreeMap;

/// The most entries in one event.
const PAGE: usize = 32;
/// The most watches that one connection has open (MIKSPEC-0108.R11).
const MAX_WATCHES: usize = 64;

/// Who made a change, as the watcher sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Initial,
    SelfMade,
    Other,
}

/// What a watcher watches.
struct Watch {
    connection: u64,
    user: u32,
    /// The full prefix of the keys that it watches.
    prefix: String,
    /// What is in front of the keys that it sees, which is the app ID and
    /// `/` for a client of an app, and nothing for the keys on the admin
    /// protocol.
    strip: String,
}

/// A watch that a key is in, for the events of changes that are not of one
/// user's value.
pub struct Watching {
    pub watch: u64,
    pub connection: u64,
    pub user: u32,
    /// What is cut off the front of the keys that the watch sees.
    pub strip: String,
}

/// An event for one watch.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub connection: u64,
    pub watch: u64,
    pub entries: Vec<Entry>,
    pub origin: Origin,
}

#[derive(Default)]
pub struct Watches {
    next: u64,
    watches: BTreeMap<u64, Watch>,
}

impl Watches {
    /// Opens a watch of the keys of an app that start with `prefix` for
    /// `client` on `connection`, which has the number that it returns.
    pub fn open(&mut self, connection: u64, client: &Client, prefix: &str) -> Result<u64, Error> {
        let strip = format!("{}/", client.app);
        self.add(connection, client.user, format!("{strip}{prefix}"), strip)
    }

    /// Opens a watch of every key that starts with `prefix`, with its full
    /// key, for an administrator.
    pub fn open_admin(&mut self, connection: u64, user: u32, prefix: &str) -> Result<u64, Error> {
        self.add(connection, user, prefix.to_string(), String::new())
    }

    fn add(
        &mut self,
        connection: u64,
        user: u32,
        prefix: String,
        strip: String,
    ) -> Result<u64, Error> {
        if prefix.len() > 256 {
            return Err(Error::InvalidValue);
        }
        let open = self
            .watches
            .values()
            .filter(|w| w.connection == connection)
            .count();
        if open >= MAX_WATCHES {
            return Err(Error::NoResources);
        }

        self.next += 1;
        let watch = Watch {
            connection,
            user,
            prefix,
            strip,
        };
        self.watches.insert(self.next, watch);
        Ok(self.next)
    }

    /// Closes the watch `watch` of `connection`.
    pub fn close(&mut self, connection: u64, watch: u64) {
        if self
            .watches
            .get(&watch)
            .is_some_and(|w| w.connection == connection)
        {
            self.watches.remove(&watch);
        }
    }

    /// Closes every watch of `connection`.
    pub fn close_all(&mut self, connection: u64) {
        self.watches.retain(|_, w| w.connection != connection);
    }

    /// The events that `notices` make, made by `by`: for each watch the
    /// entries that its prefix has, at most 32 in an event, in the order
    /// of the notices (MIKSPEC-0108.R10).
    pub fn events(&self, notices: &[Notice], by: Option<u64>) -> Vec<Event> {
        let mut events = Vec::new();

        for (&id, watch) in &self.watches {
            let entries: Vec<Entry> = notices
                .iter()
                .filter(|n| {
                    n.user.is_none_or(|u| u == watch.user) && n.key.starts_with(&watch.prefix)
                })
                .map(|n| Entry {
                    key: n.key[watch.strip.len()..].to_string(),
                    value: n.value.clone(),
                    source: n.source,
                })
                .collect();

            let origin = if by == Some(watch.connection) {
                Origin::SelfMade
            } else {
                Origin::Other
            };
            for chunk in entries.chunks(PAGE) {
                events.push(Event {
                    connection: watch.connection,
                    watch: id,
                    entries: chunk.to_vec(),
                    origin,
                });
            }
        }
        events
    }

    /// The watches whose prefix starts `key`.
    pub fn watching(&self, key: &str) -> Vec<Watching> {
        self.watches
            .iter()
            .filter(|(_, w)| key.starts_with(&w.prefix))
            .map(|(&watch, w)| Watching {
                watch,
                connection: w.connection,
                user: w.user,
                strip: w.strip.clone(),
            })
            .collect()
    }

    /// The watches that the connection `connection` has open.
    pub fn of_connection(&self, connection: u64) -> Vec<u64> {
        let own = |(_, w): &(&u64, &Watch)| w.connection == connection;
        self.watches
            .iter()
            .filter(own)
            .map(|(&watch, _)| watch)
            .collect()
    }

    /// The prefix of `watch`, with its full key, and who watches.
    pub fn prefix(&self, watch: u64) -> Option<(&str, u32)> {
        self.watches
            .get(&watch)
            .map(|w| (w.prefix.as_str(), w.user))
    }
}

/// The events of the entries that a watch of `client` gets for the keys of
/// `owner` when the schema that applies to its user changes: those of
/// `initial` when the client is the owner, and none for a client of another
/// app, whose prefix no key of the owner starts with (MIKSPEC-0108.R30).
pub fn initial_of_owner(
    engine: &mut Engine,
    client: &Client,
    owner: &str,
    prefix: &str,
) -> Result<Vec<Vec<Entry>>, Error> {
    match client.app == owner {
        true => initial(engine, client, prefix),
        false => Ok(Vec::new()),
    }
}

/// The events of entries that a new watch gets, which hold every entry whose
/// key starts with `prefix`, at most 32 in each, in the order of the keys
/// (MIKSPEC-0108.R10).
pub fn initial(
    engine: &mut Engine,
    client: &Client,
    prefix: &str,
) -> Result<Vec<Vec<Entry>>, Error> {
    let mut events = Vec::new();
    let mut after = String::new();

    loop {
        let (entries, last) = engine.get_all(client, prefix, &after)?;
        if let Some(entry) = entries.last() {
            after = entry.key.clone();
        }
        if !entries.is_empty() {
            events.push(entries);
        }
        if last {
            return Ok(events);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Source;
    use mikros_schema::Value;

    fn client(user: u32) -> Client {
        Client {
            user,
            app: "app.a".into(),
        }
    }

    fn notice(user: Option<u32>, key: &str, value: i64) -> Notice {
        Notice {
            user,
            key: key.into(),
            value: Value::Int(value),
            source: Source::User,
        }
    }

    #[test]
    fn the_watches_of_a_connection_are_those_that_it_opened() {
        let mut watches = Watches::default();
        let first = watches.open(1, &client(1), "").unwrap();
        let admin = watches.open_admin(1, 1, "app.a/").unwrap();
        let other = watches.open(2, &client(2), "").unwrap();

        assert_eq!(watches.of_connection(1), [first, admin]);
        assert_eq!(watches.of_connection(2), [other]);
        assert!(watches.of_connection(3).is_empty());
    }

    #[test]
    fn a_change_reaches_the_watchers_of_its_prefix_with_the_origin() {
        let mut watches = Watches::default();
        let mine = watches.open(1, &client(1), "").unwrap();
        let other_connection = watches.open(2, &client(1), "view/").unwrap();
        let narrow = watches.open(3, &client(1), "size").unwrap();

        let events = watches.events(&[notice(Some(1), "app.a/view/zoom", 5)], Some(1));
        assert_eq!(events.len(), 2);
        assert_eq!(
            (events[0].watch, events[0].origin),
            (mine, Origin::SelfMade)
        );
        assert_eq!(events[0].entries[0].key, "view/zoom");
        assert_eq!(
            (events[1].watch, events[1].origin),
            (other_connection, Origin::Other)
        );
        assert!(events.iter().all(|e| e.watch != narrow));
    }

    #[test]
    fn another_user_and_another_app_see_nothing() {
        let mut watches = Watches::default();
        watches.open(1, &client(1), "").unwrap();
        watches
            .open(
                2,
                &Client {
                    user: 1,
                    app: "app.b".into(),
                },
                "",
            )
            .unwrap();

        assert!(
            watches
                .events(&[notice(Some(2), "app.a/x", 1)], None)
                .is_empty()
        );
        let for_everyone = watches.events(&[notice(None, "app.a/x", 1)], None);
        assert_eq!(for_everyone.len(), 1);
        assert_eq!(for_everyone[0].connection, 1);
    }

    #[test]
    fn many_changes_make_events_of_32_in_order() {
        let mut watches = Watches::default();
        watches.open(1, &client(1), "").unwrap();
        let notices: Vec<Notice> = (0..70)
            .map(|i| notice(Some(1), &format!("app.a/k{i:02}"), i))
            .collect();

        let events = watches.events(&notices, None);
        let sizes: Vec<usize> = events.iter().map(|e| e.entries.len()).collect();
        assert_eq!(sizes, [32, 32, 6]);
        assert_eq!(events[2].entries[0].key, "k64");
    }

    #[test]
    fn a_new_watch_gets_every_entry_of_its_prefix_in_events_of_32() {
        use crate::engine::support::{engine, int};
        use crate::engine::{ALL_USERS, Declared};

        let mut engine = engine();
        let mut declared = Declared::new();
        for i in 0..40 {
            let d = int(&format!("app.a/k{i:02}"), i);
            declared.insert(d.key.clone(), d);
        }
        engine.set_schema("app.a", ALL_USERS, declared);

        let events = initial(&mut engine, &client(1), "").unwrap();
        let sizes: Vec<usize> = events.iter().map(|e| e.len()).collect();
        assert_eq!(sizes, [32, 8]);
        assert!(
            initial(&mut engine, &client(1), "nothing")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn the_admin_sees_full_keys() {
        let mut watches = Watches::default();
        watches.open_admin(1, 1, "app.a/").unwrap();
        let events = watches.events(&[notice(Some(1), "app.a/x", 1)], Some(1));
        assert_eq!(events[0].entries[0].key, "app.a/x");
    }

    #[test]
    fn a_connection_has_64_watches_and_closes_them() {
        let mut watches = Watches::default();
        let ids: Vec<u64> = (0..64)
            .map(|_| watches.open(1, &client(1), "").unwrap())
            .collect();
        assert_eq!(watches.open(1, &client(1), ""), Err(Error::NoResources));
        assert!(watches.open(2, &client(1), "").is_ok());

        watches.close(2, ids[0]); // not its watch
        assert_eq!(watches.open(1, &client(1), ""), Err(Error::NoResources));
        watches.close(1, ids[0]);
        assert!(watches.open(1, &client(1), "").is_ok());
        watches.close_all(1);
        assert!(
            watches
                .events(&[notice(Some(1), "app.a/x", 1)], None)
                .iter()
                .all(|e| e.connection == 2)
        );
    }
}
