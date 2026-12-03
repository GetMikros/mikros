//! The state of one connection of an app to the service, without the
//! connection: what a driver, which reads the service's events and makes
//! the calls, asks of it (MIKSPEC-0109.R3, MIKSPEC-0109.R5, MIKSPEC-0109.R7).

use crate::cache::{Cache, Mode};
use crate::change::check_changes;
use crate::defaults::Defaults;
use crate::error::{Error, Origin, Value};
use crate::link::Link;
use crate::listeners::{Call, Listeners};
use crate::outbox::Outbox;
use mikros_prefs::engine::Entry;

/// What the driver is to do.
#[derive(Debug, PartialEq)]
pub enum Action {
    /// Connect to the service and open the watch of the app's keys.
    Connect,
    /// Send these transient changes as one `Set`.
    SendTransient(Vec<(String, Value)>),
}

/// What to do now, and when to ask again.
#[derive(Debug, PartialEq)]
pub struct Poll {
    pub actions: Vec<Action>,
    /// The time of the next thing that is due, if any.
    pub wake: Option<i64>,
}

pub struct Core {
    pub defaults: Defaults,
    pub cache: Cache,
    pub listeners: Listeners,
    pub link: Link,
    pub outbox: Outbox,
    /// Whether a try to connect is under way.
    attempting: bool,
    /// Whether the connection came back, so that its first events are a
    /// resynchronisation.
    reconnected: bool,
}

impl Core {
    pub fn new(defaults: Defaults) -> Core {
        Core {
            defaults,
            cache: Cache::new(),
            listeners: Listeners::new(),
            link: Link::new(),
            outbox: Outbox::new(),
            attempting: false,
            reconnected: false,
        }
    }

    /// The value that a read gives (MIKSPEC-0109.R3).
    pub fn value(&self, key: &str) -> Option<Value> {
        self.cache.value(&self.defaults, key)
    }

    /// Takes the entries of an event and returns the calls to make
    /// (MIKSPEC-0109.R5).
    pub fn on_event(&mut self, entries: Vec<Entry>, origin: Origin) -> Vec<Call> {
        let mode = match origin == Origin::Initial && self.reconnected {
            true => Mode::Resync,
            false => Mode::Event,
        };
        let told = self.cache.apply(&self.defaults, entries, origin, mode);
        self.listeners.calls(told)
    }

    /// The watch is open: the connection is up. Values that were held go
    /// out again, and the first events are told as a resynchronisation when
    /// the connection was up before.
    pub fn connected(&mut self) {
        self.attempting = false;
        self.reconnected = self.link.ever_up();
        if self.reconnected {
            self.outbox.resend_all();
        }
        self.link.up();
    }

    /// A try to connect failed at `now`.
    pub fn connect_failed(&mut self, now: i64) {
        self.attempting = false;
        self.link.failed(now);
    }

    /// The connection closed at `now`.
    pub fn closed(&mut self, now: i64) {
        self.attempting = false;
        self.link.closed(now);
    }

    /// A transient change (MIKSPEC-0109.R7): it fails with `UNAVAILABLE`
    /// at once without a connection, and with the errors of a change when
    /// it is not valid.
    pub fn transient(&mut self, changes: &[(String, Value)]) -> Result<(), Error> {
        if !self.link.is_up() {
            return Err(Error::Unavailable);
        }
        check_changes(&self.defaults, changes)?;
        for (key, value) in changes {
            self.outbox.hold(key, value.clone());
        }
        Ok(())
    }

    /// The `Set` of transient changes failed with `error`: returns the keys
    /// that the service refused, which are dropped.
    pub fn transient_failed(&mut self, keys: &[String], error: Error) -> Vec<String> {
        self.outbox.failed(keys, error)
    }

    /// What to do at `now`, and when to ask again.
    pub fn poll(&mut self, now: i64) -> Poll {
        let mut actions = Vec::new();

        if !self.attempting && self.link.attempt_due(now) {
            self.attempting = true;
            actions.push(Action::Connect);
        }
        if self.link.is_up()
            && let Some(batch) = self.outbox.take_due(now)
        {
            actions.push(Action::SendTransient(batch));
        }

        Poll {
            actions,
            wake: self.next_wake(),
        }
    }

    /// When the next thing is due: a try to connect or a send of transient
    /// changes.
    pub fn next_wake(&self) -> Option<i64> {
        let connecting = (!self.attempting).then(|| self.link.next_wake()).flatten();
        let sending = self.link.is_up().then(|| self.outbox.next_wake()).flatten();
        [connecting, sending].into_iter().flatten().min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Source;
    use std::sync::{Arc, Mutex};

    const MS: i64 = 1_000_000;
    const YAML: &str = "version: 1
owner: app.test
settings:
  - {place: p/s, key: size, type: int, default: 10, min: 0, max: 100}
  - {place: p/s, key: name, type: string, default: none}
";

    fn core() -> Core {
        Core::new(Defaults::from_yaml("app.test", YAML, true).unwrap())
    }

    fn entry(key: &str, value: Value, source: Source) -> Entry {
        Entry {
            key: key.into(),
            value,
            source,
        }
    }

    /// Registers a listener of `key` that logs what it is told.
    fn listen(core: &mut Core, key: &str) -> Arc<Mutex<Vec<(Value, Origin)>>> {
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        core.listeners
            .add(key, move |v, o| seen.lock().unwrap().push((v.clone(), o)));
        log
    }

    fn run(calls: Vec<Call>) {
        calls.into_iter().for_each(Call::run);
    }

    #[test]
    fn the_first_poll_connects_once_and_then_waits_for_the_answer() {
        let mut core = core();
        assert_eq!(
            core.poll(0),
            Poll {
                actions: vec![Action::Connect],
                wake: None
            }
        );
        // No second try while one is under way.
        assert_eq!(core.poll(MS).actions, vec![]);

        core.connect_failed(MS);
        let poll = core.poll(MS);
        assert!(poll.actions.is_empty());
        assert_eq!(poll.wake, Some(101 * MS));
        assert_eq!(core.poll(101 * MS).actions, vec![Action::Connect]);

        core.connected();
        assert_eq!(
            core.poll(200 * MS),
            Poll {
                actions: vec![],
                wake: None
            }
        );
    }

    #[test]
    fn reads_give_defaults_and_then_the_reported_values() {
        let mut core = core();
        assert_eq!(core.value("size"), Some(Value::Int(10)));
        let first = vec![entry("size", Value::Int(40), Source::User)];
        run(core.on_event(first, Origin::Initial));
        assert_eq!(core.value("size"), Some(Value::Int(40)));
        assert_eq!(core.value("other"), None);
    }

    #[test]
    fn the_first_events_are_told_and_those_after_a_reconnect_only_when_they_differ() {
        let mut core = core();
        let log = listen(&mut core, "size");
        core.connected();
        run(core.on_event(
            vec![entry("size", Value::Int(40), Source::User)],
            Origin::Initial,
        ));
        assert_eq!(log.lock().unwrap().len(), 1);

        core.closed(0);
        core.connected();
        // The same value: not told. A different one: told with OTHER.
        run(core.on_event(
            vec![entry("size", Value::Int(40), Source::User)],
            Origin::Initial,
        ));
        assert_eq!(log.lock().unwrap().len(), 1);
        run(core.on_event(
            vec![entry("size", Value::Int(50), Source::User)],
            Origin::Initial,
        ));
        assert_eq!(
            log.lock().unwrap().last(),
            Some(&(Value::Int(50), Origin::Other))
        );

        // A change after that is told with its own origin.
        run(core.on_event(
            vec![entry("size", Value::Int(60), Source::User)],
            Origin::SelfMade,
        ));
        assert_eq!(
            log.lock().unwrap().last(),
            Some(&(Value::Int(60), Origin::SelfMade))
        );
    }

    #[test]
    fn a_transient_change_needs_a_connection_and_a_valid_value() {
        let mut core = core();
        let change = vec![("size".to_string(), Value::Int(20))];
        assert_eq!(core.transient(&change), Err(Error::Unavailable));

        core.connected();
        assert_eq!(
            core.transient(&[("size".to_string(), Value::Int(500))]),
            Err(Error::InvalidValue)
        );
        assert_eq!(core.transient(&change), Ok(()));
        let poll = core.poll(0);
        assert_eq!(poll.actions, vec![Action::SendTransient(change.clone())]);
        assert_eq!(poll.wake, Some(3000 * MS));
    }

    #[test]
    fn held_values_are_sent_again_after_a_reconnect() {
        let mut core = core();
        core.connected();
        core.transient(&[("size".to_string(), Value::Int(20))])
            .unwrap();
        core.poll(0);

        core.closed(MS);
        assert_eq!(core.poll(MS).actions, vec![]);
        core.poll(101 * MS);
        core.connected();
        let sent = core.poll(150 * MS).actions;
        assert_eq!(
            sent,
            vec![Action::SendTransient(vec![(
                "size".to_string(),
                Value::Int(20)
            )])]
        );
    }

    #[test]
    fn a_refused_transient_key_is_dropped() {
        let mut core = core();
        core.connected();
        core.transient(&[("size".to_string(), Value::Int(20))])
            .unwrap();
        core.poll(0);
        let dropped = core.transient_failed(&["size".to_string()], Error::NotAllowed);
        assert_eq!(dropped, ["size"]);
        assert_eq!(core.poll(10_000 * MS).actions, vec![]);
    }
}
