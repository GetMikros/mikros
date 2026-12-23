//! The backend that works in memory, for the tests of an app
//! (MIKSPEC-0109.R10): the settings service's own engine, without a service
//! and without files, so that calls, limits, validation and events are the
//! service's. A change that a handle makes has the origin `SELF` for it and
//! `OTHER` for another handle of the same backend.

use crate::core::Action;
use crate::defaults::Defaults;
use crate::error::{Error, Origin, Value};
use crate::reply::ReplyTx;
use crate::shared::{Backend, Settings, WeakSettings};
use mikros_prefs::engine::{ALL_USERS, Client, Engine, Notice, Persist, WriteError};
use mikros_prefs::rate::Rate;
use mikros_prefs::store::{SchemaFile, Store};
use mikros_prefs::watch::{self, Watches};
use mikros_schema::Problem;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// The user that every handle of a memory backend is.
const USER: u32 = 1;

/// A store that writes nothing.
struct Nowhere;

impl Persist for Nowhere {
    fn write(&mut self, _: &Store) -> Result<(), WriteError> {
        Ok(())
    }

    fn write_version(&mut self, _: u64) -> Result<(), WriteError> {
        Ok(())
    }
}

/// An event for a handle, which is told outside the lock of the backend.
type Delivery = (WeakSettings, Vec<mikros_prefs::engine::Entry>, Origin);

struct Connection {
    settings: WeakSettings,
    rate: Rate,
}

struct State {
    engine: Engine,
    watches: Watches,
    connections: BTreeMap<u64, Connection>,
    next: u64,
    now: i64,
    client: Client,
}

pub struct Memory(Arc<Hub>);

struct Hub {
    state: Mutex<State>,
    defaults: Defaults,
}

/// The backend of one handle.
struct Handle {
    hub: Arc<Hub>,
    id: u64,
}

impl Hub {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("the memory backend")
    }

    /// Tells the handles what happened, outside the lock.
    fn tell(deliveries: Vec<Delivery>) {
        for (settings, entries, origin) in deliveries {
            if let Some(settings) = settings.upgrade() {
                settings.on_event(entries, origin);
            }
        }
    }
}

impl Hub {
    /// Sends the transient changes of the handle that are due at `now`.
    fn flush(&self, id: u64, now: i64) {
        let Some(settings) = self.settings(id) else {
            return;
        };
        for action in settings.poll(now).actions {
            if let Action::SendTransient(batch) = action {
                self.transient(id, &settings, batch, now);
            }
        }
    }

    fn settings(&self, id: u64) -> Option<Settings> {
        let state = self.lock();
        state.connections.get(&id)?.settings.upgrade()
    }

    fn transient(&self, id: u64, settings: &Settings, batch: Vec<(String, Value)>, now: i64) {
        let keys: Vec<String> = batch.iter().map(|(k, _)| k.clone()).collect();
        let (result, deliveries) = {
            let mut state = self.lock();
            let allowed = state
                .connections
                .get_mut(&id)
                .is_some_and(|c| c.rate.allow(now));
            if !allowed {
                (Err(Error::NoResources), Vec::new())
            } else {
                let client = state.client.clone();
                match state.engine.set_transient(&client, id, now, &batch) {
                    Ok(notices) => (Ok(()), state.events(&notices, Some(id))),
                    Err(e) => (Err(e), Vec::new()),
                }
            }
        };

        if let Err(error) = result {
            settings.transient_failed(&keys, error);
        }
        Hub::tell(deliveries);
    }
}

impl State {
    /// The events that `notices` make, made by the handle `by`, for the
    /// handles that watch the keys.
    fn events(&self, notices: &[Notice], by: Option<u64>) -> Vec<Delivery> {
        self.watches
            .events(notices, by)
            .into_iter()
            .filter_map(|e| {
                let settings = self.connections.get(&e.connection)?.settings.clone();
                Some((settings, e.entries, e.origin))
            })
            .collect()
    }
}

impl Memory {
    /// A backend for the app `app_id` whose `settings.yaml` is `yaml`, or
    /// the problems that make the file not valid.
    pub fn new(app_id: &str, yaml: &str) -> Result<Memory, Vec<Problem>> {
        let defaults = Defaults::from_yaml(app_id, yaml, false)?;

        let mut engine = Engine::new(Store::default(), Box::new(Nowhere));
        let file = SchemaFile {
            name: "settings.yaml".into(),
            data: yaml.as_bytes().to_vec(),
        };
        // The file passed the same checks, so the registration holds.
        engine
            .register(app_id, ALL_USERS, vec![file], "", "")
            .map_err(|_| Vec::new())?;

        let client = Client {
            user: USER,
            app: app_id.to_string(),
        };
        let state = State {
            engine,
            watches: Watches::default(),
            connections: BTreeMap::new(),
            next: 0,
            now: 0,
            client,
        };
        Ok(Memory(Arc::new(Hub {
            state: Mutex::new(state),
            defaults,
        })))
    }

    /// A new connection, with its own cache and listeners, that is up
    /// and has the first events of its keys.
    pub fn handle(&self) -> Settings {
        let mut state = self.0.lock();
        state.next += 1;
        let id = state.next;
        let backend = Arc::new(Handle {
            hub: self.0.clone(),
            id,
        });
        let settings = Settings::new(self.0.defaults.clone(), backend);
        let connection = Connection {
            settings: settings.downgrade(),
            rate: Rate::default(),
        };
        state.connections.insert(id, connection);

        let client = state.client.clone();
        let _ = state.watches.open(id, &client, "");
        let first = watch::initial(&mut state.engine, &client, "").unwrap_or_default();
        drop(state);

        settings.up_now();
        for entries in first {
            settings.on_event(entries, Origin::Initial);
        }
        settings
    }

    /// The value that the backend keeps for `key`, for a test to look at.
    pub fn stored(&self, key: &str) -> Option<Value> {
        let mut state = self.0.lock();
        let full = format!("{}/{key}", state.client.app);
        state.engine.entry_of(USER, &full).map(|(value, _)| value)
    }

    /// Lets time pass to `to` nanoseconds on the clock of the backend: the
    /// transient changes of the handles are sent in time and held for
    /// five seconds at most, as the service does.
    pub fn advance(&self, to: i64) {
        loop {
            let (now, next) = {
                let state = self.0.lock();
                (state.now, self.next_event(&state))
            };
            let at = next.filter(|&t| t > now && t <= to).unwrap_or(to);
            self.0.lock().now = at;
            self.run(at);
            if at >= to {
                return;
            }
        }
    }

    /// When the next thing happens: a value expires or a handle sends.
    fn next_event(&self, state: &State) -> Option<i64> {
        let expiry = state.engine.next_expiry();
        let wakes = state
            .connections
            .values()
            .filter_map(|c| c.settings.upgrade())
            .filter_map(|s| s.next_wake());
        wakes.chain(expiry).min()
    }

    /// Gives back what expired at `now` and sends what the handles have
    /// waiting.
    fn run(&self, now: i64) {
        let expired = {
            let mut state = self.0.lock();
            let notices = state.engine.expire(now);
            state.events(&notices, None)
        };
        Hub::tell(expired);

        let ids: Vec<u64> = self.0.lock().connections.keys().copied().collect();
        for id in ids {
            self.0.flush(id, now);
        }
    }
}

impl Handle {
    /// Runs `change` on the engine and tells the handles what it did.
    fn change(
        &self,
        reply: ReplyTx,
        change: impl FnOnce(&mut Engine, &Client) -> Result<Vec<Notice>, Error>,
    ) {
        let (result, deliveries) = {
            let mut state = self.hub.lock();
            let client = state.client.clone();
            match change(&mut state.engine, &client) {
                Ok(notices) => (Ok(()), state.events(&notices, Some(self.id))),
                Err(e) => (Err(e), Vec::new()),
            }
        };
        Hub::tell(deliveries);
        reply.send(result);
    }
}

impl Backend for Handle {
    fn set(&self, changes: Vec<(String, Value)>, reply: ReplyTx) {
        self.change(reply, |engine, client| engine.set(client, &changes));
    }

    fn reset(&self, keys: Vec<String>, reply: ReplyTx) {
        self.change(reply, |engine, client| engine.reset(client, &keys));
    }

    fn wake(&self) {
        let now = self.hub.lock().now;
        self.hub.flush(self.id, now);
    }
}

impl Drop for Handle {
    /// The connection closes: its transient values go back and its watches
    /// end (MIKSPEC-0108.R9).
    fn drop(&mut self) {
        let deliveries = {
            let mut state = self.hub.lock();
            state.watches.close_all(self.id);
            state.connections.remove(&self.id);
            let notices = state.engine.connection_closed(self.id);
            state.events(&notices, None)
        };
        Hub::tell(deliveries);
    }
}
