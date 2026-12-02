//! The listeners that an app registered for keys (MIKSPEC-0109.R5).

use crate::cache::Change;
use crate::error::{Origin, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// What a listener is: it gets the new value and the origin of the change.
pub type Callback = Arc<Mutex<Box<dyn FnMut(&Value, Origin) + Send>>>;

/// One call to make, which does not depend on the listeners any more, so
/// that a listener may read, change and register others while it runs.
pub struct Call {
    pub callback: Callback,
    pub value: Value,
    pub origin: Origin,
}

impl Call {
    /// Calls the listener. One that a call before it left poisoned is not
    /// called again.
    pub fn run(self) {
        if let Ok(mut callback) = self.callback.lock() {
            callback(&self.value, self.origin);
        }
    }
}

#[derive(Default)]
pub struct Listeners {
    next: u64,
    by_key: BTreeMap<String, Vec<(u64, Callback)>>,
}

impl Listeners {
    pub fn new() -> Listeners {
        Listeners::default()
    }

    /// Registers `callback` for `key`, and returns the number that
    /// `remove` takes.
    pub fn add(&mut self, key: &str, callback: impl FnMut(&Value, Origin) + Send + 'static) -> u64 {
        self.next += 1;
        let callback: Callback = Arc::new(Mutex::new(Box::new(callback)));
        self.by_key
            .entry(key.to_string())
            .or_default()
            .push((self.next, callback));
        self.next
    }

    pub fn remove(&mut self, id: u64) {
        for list in self.by_key.values_mut() {
            list.retain(|(i, _)| *i != id);
        }
        self.by_key.retain(|_, list| !list.is_empty());
    }

    /// The calls that `changes` make: in the order of the changes, and for
    /// one key in the order that its listeners were registered.
    pub fn calls(&self, changes: Vec<Change>) -> Vec<Call> {
        let mut calls = Vec::new();
        for change in changes {
            for (_, callback) in self.by_key.get(&change.key).into_iter().flatten() {
                calls.push(Call {
                    callback: callback.clone(),
                    value: change.value.clone(),
                    origin: change.origin,
                });
            }
        }
        calls
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(key: &str, value: i64, origin: Origin) -> Change {
        Change {
            key: key.into(),
            value: Value::Int(value),
            origin,
        }
    }

    /// A listener that adds what it is told to `log`, with a label.
    fn logging(
        log: &Arc<Mutex<Vec<String>>>,
        label: &str,
    ) -> impl FnMut(&Value, Origin) + Send + 'static {
        let (log, label) = (log.clone(), label.to_string());
        move |value, origin| {
            log.lock()
                .unwrap()
                .push(format!("{label} {value:?} {origin:?}"))
        }
    }

    #[test]
    fn calls_follow_the_order_of_the_changes_then_of_the_registration() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut listeners = Listeners::new();
        listeners.add("b", logging(&log, "b1"));
        listeners.add("a", logging(&log, "a1"));
        listeners.add("b", logging(&log, "b2"));

        let changes = vec![
            change("b", 1, Origin::Initial),
            change("a", 2, Origin::Other),
            change("c", 3, Origin::Other),
        ];
        for call in listeners.calls(changes) {
            call.run();
        }
        assert_eq!(
            *log.lock().unwrap(),
            ["b1 Int(1) Initial", "b2 Int(1) Initial", "a1 Int(2) Other"]
        );
    }

    #[test]
    fn a_removed_listener_is_not_called() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut listeners = Listeners::new();
        let first = listeners.add("a", logging(&log, "x"));
        listeners.add("a", logging(&log, "y"));
        listeners.remove(first);

        for call in listeners.calls(vec![change("a", 1, Origin::SelfMade)]) {
            call.run();
        }
        assert_eq!(*log.lock().unwrap(), ["y Int(1) SelfMade"]);
    }

    #[test]
    fn calls_do_not_depend_on_the_listeners_that_made_them() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut listeners = Listeners::new();
        let id = listeners.add("a", logging(&log, "x"));

        let calls = listeners.calls(vec![change("a", 1, Origin::Other)]);
        // A listener may remove itself or others while the calls run.
        listeners.remove(id);
        for call in calls {
            call.run();
        }
        assert_eq!(log.lock().unwrap().len(), 1);
        assert!(
            listeners
                .calls(vec![change("a", 2, Origin::Other)])
                .is_empty()
        );
    }
}
