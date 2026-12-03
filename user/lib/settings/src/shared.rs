//! The handle that an app uses (MIKSPEC-0109.R1, MIKSPEC-0109.R3,
//! MIKSPEC-0109.R5, MIKSPEC-0109.R6): reads that never fail, listeners, and
//! changes that are sent to a backend, which is the connection to the
//! service or an in-memory one for tests.

use crate::change::{check_changes, check_keys};
use crate::core::{Core, Poll};
use crate::defaults::Defaults;
use crate::error::{Error, Origin, Value};
use crate::listeners::Call;
use crate::reply::{Reply, ReplyTx};
use mikros_prefs::engine::Entry;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

/// What carries the calls of a handle.
pub trait Backend: Send + Sync {
    /// Sends one `Set`, whose answer completes `reply`.
    fn set(&self, changes: Vec<(String, Value)>, reply: ReplyTx);
    /// Sends one `Reset`.
    fn reset(&self, keys: Vec<String>, reply: ReplyTx);
    /// The transient changes or the connection changed: ask the core what to
    /// do again.
    fn wake(&self);
}

/// The calls to make that are waiting, and whether one thread is making them.
#[derive(Default)]
struct Delivery {
    queue: VecDeque<Call>,
    running: bool,
}

pub struct Shared {
    core: Mutex<Core>,
    backend: Arc<dyn Backend>,
    delivery: Mutex<Delivery>,
}

/// The handle of an app. Copies of it share the connection.
#[derive(Clone)]
pub struct Settings(Arc<Shared>);

/// A registered listener, which is removed when this is dropped.
pub struct Subscription {
    shared: Weak<Shared>,
    id: u64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.lock().listeners.remove(self.id);
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Core> {
        self.core.lock().expect("the core of a connection")
    }

    /// Makes the calls, outside the lock of the core, in order. A call that
    /// comes while another is being made, as a listener that changes a key
    /// makes, waits its turn.
    fn deliver(&self, calls: Vec<Call>) {
        let mut delivery = self.delivery.lock().expect("the calls to make");
        delivery.queue.extend(calls);
        if delivery.running {
            return;
        }
        delivery.running = true;

        loop {
            let Some(call) = delivery.queue.pop_front() else {
                delivery.running = false;
                return;
            };
            drop(delivery);
            call.run();
            delivery = self.delivery.lock().expect("the calls to make");
        }
    }
}

/// A handle that does not keep the connection alive.
#[derive(Clone)]
pub struct WeakSettings(Weak<Shared>);

impl WeakSettings {
    pub fn upgrade(&self) -> Option<Settings> {
        self.0.upgrade().map(Settings)
    }
}

impl Settings {
    pub fn downgrade(&self) -> WeakSettings {
        WeakSettings(Arc::downgrade(&self.0))
    }

    pub fn new(defaults: Defaults, backend: Arc<dyn Backend>) -> Settings {
        Settings(Arc::new(Shared {
            core: Mutex::new(Core::new(defaults)),
            backend,
            delivery: Mutex::new(Delivery::default()),
        }))
    }

    /// The value of `key`: the last that the service reported, and without
    /// one the default. A key that the schema does not declare has none. A
    /// read never fails and never waits (MIKSPEC-0109.R3).
    pub fn value(&self, key: &str) -> Option<Value> {
        self.0.lock().value(key)
    }

    /// Calls `callback` with the new value and the origin of each change of
    /// `key` (MIKSPEC-0109.R5), until the subscription is dropped.
    pub fn on_change(
        &self,
        key: &str,
        callback: impl FnMut(&Value, Origin) + Send + 'static,
    ) -> Subscription {
        let id = self.0.lock().listeners.add(key, callback);
        Subscription {
            shared: Arc::downgrade(&self.0),
            id,
        }
    }

    /// Whether the connection is up.
    pub fn connected(&self) -> bool {
        self.0.lock().link.is_up()
    }

    /// Changes keys all or nothing, with one `Set` (MIKSPEC-0109.R6). The
    /// value that a read gives changes with the event, not before.
    pub fn set(&self, changes: &[(&str, Value)]) -> Reply {
        let changes: Vec<(String, Value)> = changes
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();

        let mut core = self.0.lock();
        let checked = check_changes(&core.defaults, &changes);
        if let Err(e) = checked.and_then(|()| self.up(&core)) {
            return Reply::ready(Err(e));
        }
        // The durable change ends the transient values that wait.
        let keys: Vec<String> = changes.iter().map(|(k, _)| k.clone()).collect();
        core.outbox.drop_keys(&keys);
        drop(core);

        let (tx, reply) = Reply::pending();
        self.0.backend.set(changes, tx);
        reply
    }

    /// Resets keys to the next layer, all or nothing, with one `Reset`.
    pub fn reset(&self, keys: &[&str]) -> Reply {
        let keys: Vec<String> = keys.iter().map(|k| k.to_string()).collect();

        let mut core = self.0.lock();
        let checked = check_keys(&core.defaults, &keys);
        if let Err(e) = checked.and_then(|()| self.up(&core)) {
            return Reply::ready(Err(e));
        }
        core.outbox.drop_keys(&keys);
        drop(core);

        let (tx, reply) = Reply::pending();
        self.0.backend.reset(keys, tx);
        reply
    }

    /// A transient change of values that change quickly, which is sent in
    /// time (MIKSPEC-0109.R7).
    pub fn transient(&self, changes: &[(&str, Value)]) -> Result<(), Error> {
        let changes: Vec<(String, Value)> = changes
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        self.0.lock().transient(&changes)?;
        self.0.backend.wake();
        Ok(())
    }

    fn up(&self, core: &Core) -> Result<(), Error> {
        match core.link.is_up() {
            true => Ok(()),
            false => Err(Error::Unavailable),
        }
    }

    // What a backend calls.

    /// An event of the service: the entries of a `OnChanged`.
    pub fn on_event(&self, entries: Vec<Entry>, origin: Origin) {
        let calls = self.0.lock().on_event(entries, origin);
        self.0.deliver(calls);
    }

    /// The watch is open: the connection is up.
    pub fn up_now(&self) {
        self.0.lock().connected();
    }

    /// The connection closed at `now`.
    pub fn down(&self, now: i64) {
        self.0.lock().closed(now);
    }

    /// A try to connect failed at `now`.
    pub fn connect_failed(&self, now: i64) {
        self.0.lock().connect_failed(now);
    }

    /// When the next thing is due.
    pub fn next_wake(&self) -> Option<i64> {
        self.0.lock().next_wake()
    }

    /// What to do at `now` and when to ask again.
    pub fn poll(&self, now: i64) -> Poll {
        self.0.lock().poll(now)
    }

    /// The `Set` of transient changes failed: the keys that the service
    /// refused are dropped and returned.
    pub fn transient_failed(&self, keys: &[String], error: Error) -> Vec<String> {
        self.0.lock().transient_failed(keys, error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Source;

    const YAML: &str = "version: 1
owner: app.test
settings:
  - {place: p/s, key: size, type: int, default: 10, min: 0, max: 100}
";

    /// A backend that records the calls and answers them as told.
    #[derive(Default)]
    struct Fake {
        sets: Mutex<Vec<Vec<(String, Value)>>>,
        resets: Mutex<Vec<Vec<String>>>,
        wakes: Mutex<u32>,
        answer: Mutex<Option<Result<(), Error>>>,
    }

    impl Backend for Fake {
        fn set(&self, changes: Vec<(String, Value)>, reply: ReplyTx) {
            self.sets.lock().unwrap().push(changes);
            reply.send(self.answer.lock().unwrap().unwrap_or(Ok(())));
        }

        fn reset(&self, keys: Vec<String>, reply: ReplyTx) {
            self.resets.lock().unwrap().push(keys);
            reply.send(Ok(()));
        }

        fn wake(&self) {
            *self.wakes.lock().unwrap() += 1;
        }
    }

    fn handle() -> (Settings, Arc<Fake>) {
        let fake = Arc::new(Fake::default());
        let defaults = Defaults::from_yaml("app.test", YAML, true).unwrap();
        (Settings::new(defaults, fake.clone()), fake)
    }

    fn block_on(reply: Reply) -> Result<(), Error> {
        reply.wait_timeout(std::time::Duration::from_secs(1))
    }

    fn entry(key: &str, value: i64) -> Entry {
        Entry {
            key: key.into(),
            value: Value::Int(value),
            source: Source::User,
        }
    }

    #[test]
    fn reads_never_fail_and_follow_the_events() {
        let (settings, _) = handle();
        assert_eq!(settings.value("size"), Some(Value::Int(10)));
        assert_eq!(settings.value("other"), None);
        settings.on_event(vec![entry("size", 30)], Origin::Initial);
        assert_eq!(settings.value("size"), Some(Value::Int(30)));
    }

    #[test]
    fn a_change_that_is_not_valid_or_has_no_connection_makes_no_call() {
        let (settings, fake) = handle();
        assert_eq!(
            block_on(settings.set(&[("size", Value::Int(500))])),
            Err(Error::InvalidValue)
        );
        assert_eq!(
            block_on(settings.set(&[("size", Value::Int(5))])),
            Err(Error::Unavailable)
        );
        assert_eq!(block_on(settings.reset(&["size"])), Err(Error::Unavailable));
        assert!(fake.sets.lock().unwrap().is_empty() && fake.resets.lock().unwrap().is_empty());
    }

    #[test]
    fn a_change_is_one_set_and_the_cache_changes_only_with_the_event() {
        let (settings, fake) = handle();
        settings.up_now();

        assert_eq!(block_on(settings.set(&[("size", Value::Int(5))])), Ok(()));
        assert_eq!(fake.sets.lock().unwrap().len(), 1);
        assert_eq!(settings.value("size"), Some(Value::Int(10)));

        *fake.answer.lock().unwrap() = Some(Err(Error::NotAllowed));
        assert_eq!(
            block_on(settings.set(&[("size", Value::Int(6))])),
            Err(Error::NotAllowed)
        );
        assert_eq!(block_on(settings.reset(&["size"])), Ok(()));
    }

    #[test]
    fn a_transient_change_wakes_the_backend_and_a_durable_one_ends_it() {
        let (settings, fake) = handle();
        assert_eq!(
            settings.transient(&[("size", Value::Int(7))]),
            Err(Error::Unavailable)
        );
        settings.up_now();
        assert_eq!(settings.transient(&[("size", Value::Int(7))]), Ok(()));
        assert_eq!(*fake.wakes.lock().unwrap(), 1);

        block_on(settings.set(&[("size", Value::Int(8))])).unwrap();
        let sends = |p: Poll| {
            p.actions
                .iter()
                .filter(|a| matches!(a, crate::core::Action::SendTransient(_)))
                .count()
        };
        assert_eq!(sends(settings.poll(0)), 0);
    }

    #[test]
    fn a_listener_may_read_change_and_register_while_it_is_called() {
        let (settings, fake) = handle();
        settings.up_now();
        let log = Arc::new(Mutex::new(Vec::new()));

        let (inner, seen) = (settings.clone(), log.clone());
        let _subscription = settings.on_change("size", move |value, origin| {
            seen.lock()
                .unwrap()
                .push((value.clone(), origin, inner.value("size")));
            drop(inner.set(&[("size", Value::Int(1))]));
            let _later = inner.on_change("size", |_, _| {});
        });

        settings.on_event(vec![entry("size", 20)], Origin::Other);
        assert_eq!(log.lock().unwrap().len(), 1);
        // The read inside the listener saw the value it was told.
        assert_eq!(log.lock().unwrap()[0].2, Some(Value::Int(20)));
        assert_eq!(fake.sets.lock().unwrap().len(), 1);
    }

    #[test]
    fn events_made_while_one_is_told_wait_their_turn_in_order() {
        let (settings, _) = handle();
        let log = Arc::new(Mutex::new(Vec::new()));

        let (inner, seen) = (settings.clone(), log.clone());
        let _subscription = settings.on_change("size", move |value, _| {
            seen.lock().unwrap().push(value.clone());
            if *value == Value::Int(1) {
                inner.on_event(vec![entry("size", 2)], Origin::SelfMade);
                seen.lock().unwrap().push(Value::Text("after".into()));
            }
        });

        settings.on_event(vec![entry("size", 1)], Origin::Other);
        assert_eq!(
            *log.lock().unwrap(),
            [Value::Int(1), Value::Text("after".into()), Value::Int(2)]
        );
    }

    #[test]
    fn a_dropped_subscription_is_not_called() {
        let (settings, _) = handle();
        let log = Arc::new(Mutex::new(0));
        let seen = log.clone();
        let subscription = settings.on_change("size", move |_, _| *seen.lock().unwrap() += 1);

        settings.on_event(vec![entry("size", 1)], Origin::Other);
        drop(subscription);
        settings.on_event(vec![entry("size", 2)], Origin::Other);
        assert_eq!(*log.lock().unwrap(), 1);
    }
}
