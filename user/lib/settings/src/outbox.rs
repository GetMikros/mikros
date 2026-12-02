//! The transient changes of values that change quickly (MIKSPEC-0109.R7):
//! at most one `Set` in 34 milliseconds with every key that waits, the
//! newest value of each, and the values that are held sent again every three
//! seconds, so that the service does not give them back.

use crate::change::MAX_CHANGES;
use crate::error::{Error, Value};
use std::collections::BTreeMap;

/// The shortest time between two `Set` calls, in nanoseconds.
pub const SPACING: i64 = 34_000_000;
/// How long a held value is, before it is sent again.
pub const RENEW: i64 = 3_000_000_000;

/// A value that was sent, and when. None when it is due again at once.
#[derive(Debug)]
struct Held {
    value: Value,
    sent: Option<i64>,
}

#[derive(Debug, Default)]
pub struct Outbox {
    /// What waits to be sent, by key, the newest value of each.
    pending: BTreeMap<String, Value>,
    held: BTreeMap<String, Held>,
    last_send: Option<i64>,
}

impl Outbox {
    pub fn new() -> Outbox {
        Outbox::default()
    }

    /// A new transient value of `key`, which replaces one that waits.
    pub fn hold(&mut self, key: &str, value: Value) {
        self.pending.insert(key.to_string(), value);
    }

    /// Whether there is nothing to send, now or later.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.held.is_empty()
    }

    /// When the earliest send is due, at the earliest at the time that the
    /// spacing allows.
    pub fn next_wake(&self) -> Option<i64> {
        let allowed = self.last_send.map_or(0, |last| last + SPACING);
        let pending = (!self.pending.is_empty()).then_some(allowed);
        let renewed = self
            .held
            .values()
            .map(|h| h.sent.map_or(allowed, |sent| (sent + RENEW).max(allowed)))
            .min();

        [pending, renewed].into_iter().flatten().min()
    }

    /// The changes to send as one `Set` at `now`, which is none before the
    /// spacing has passed or when nothing is due: the keys that wait, then
    /// the held ones that are due again, at most 32.
    pub fn take_due(&mut self, now: i64) -> Option<Vec<(String, Value)>> {
        if self.last_send.is_some_and(|last| now < last + SPACING) {
            return None;
        }

        let mut keys: Vec<String> = self.pending.keys().take(MAX_CHANGES).cloned().collect();
        for (key, held) in &self.held {
            let due = held.sent.is_none_or(|sent| sent + RENEW <= now);
            if due && keys.len() < MAX_CHANGES && !self.pending.contains_key(key) {
                keys.push(key.clone());
            }
        }
        if keys.is_empty() {
            return None;
        }

        let mut batch = Vec::new();
        for key in keys {
            let value = match self.pending.remove(&key) {
                Some(value) => value,
                None => self.held[&key].value.clone(),
            };
            batch.push((key.clone(), value.clone()));
            self.held.insert(
                key,
                Held {
                    value,
                    sent: Some(now),
                },
            );
        }
        self.last_send = Some(now);
        Some(batch)
    }

    /// A durable change or a reset of `keys`: no value of them that waits or
    /// is held is sent any more.
    pub fn drop_keys(&mut self, keys: &[String]) {
        for key in keys {
            self.pending.remove(key);
            self.held.remove(key);
        }
    }

    /// The `Set` that carried `keys` failed with `error`: the keys that the
    /// service refused are dropped and returned, for the app to be told,
    /// and the others wait to be sent again.
    pub fn failed(&mut self, keys: &[String], error: Error) -> Vec<String> {
        let mut dropped = Vec::new();
        for key in keys {
            let Some(held) = self.held.remove(key) else {
                continue;
            };
            match error {
                Error::NoResources | Error::Unavailable => {
                    self.pending.entry(key.clone()).or_insert(held.value);
                }
                _ => dropped.push(key.clone()),
            }
        }
        dropped
    }

    /// The connection came back: every held value goes out at the first
    /// send.
    pub fn resend_all(&mut self) {
        for held in self.held.values_mut() {
            held.sent = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1_000_000;

    fn int(v: i64) -> Value {
        Value::Int(v)
    }

    #[test]
    fn the_first_change_goes_out_at_once_and_the_next_waits_34_ms() {
        let mut outbox = Outbox::new();
        outbox.hold("a", int(1));
        assert_eq!(outbox.next_wake(), Some(0));
        assert_eq!(
            outbox.take_due(100 * MS),
            Some(vec![("a".to_string(), int(1))])
        );

        outbox.hold("a", int(2));
        assert_eq!(outbox.next_wake(), Some(134 * MS));
        assert_eq!(outbox.take_due(133 * MS), None);
        assert_eq!(
            outbox.take_due(134 * MS),
            Some(vec![("a".to_string(), int(2))])
        );
    }

    #[test]
    fn a_newer_value_replaces_one_that_waits_and_keys_go_in_one_set() {
        let mut outbox = Outbox::new();
        outbox.hold("a", int(1));
        outbox.hold("b", int(5));
        outbox.hold("a", int(2));
        let batch = outbox.take_due(0).unwrap();
        assert_eq!(
            batch,
            [("a".to_string(), int(2)), ("b".to_string(), int(5))]
        );
        assert_eq!(outbox.take_due(40 * MS), None);
    }

    #[test]
    fn more_than_32_keys_go_out_in_several_sets_34_ms_apart() {
        let mut outbox = Outbox::new();
        for i in 0..40 {
            outbox.hold(&format!("k{i:02}"), int(i));
        }
        assert_eq!(outbox.take_due(0).unwrap().len(), 32);
        assert_eq!(outbox.take_due(10 * MS), None);
        assert_eq!(outbox.next_wake(), Some(34 * MS));
        assert_eq!(outbox.take_due(34 * MS).unwrap().len(), 8);
    }

    #[test]
    fn held_values_are_sent_again_every_three_seconds() {
        let mut outbox = Outbox::new();
        outbox.hold("a", int(1));
        outbox.take_due(0).unwrap();
        assert_eq!(outbox.next_wake(), Some(RENEW));
        assert_eq!(outbox.take_due(RENEW - MS), None);
        assert_eq!(
            outbox.take_due(RENEW),
            Some(vec![("a".to_string(), int(1))])
        );
        assert_eq!(outbox.next_wake(), Some(2 * RENEW));
    }

    #[test]
    fn a_durable_change_or_a_reset_ends_the_values_of_the_keys() {
        let mut outbox = Outbox::new();
        outbox.hold("a", int(1));
        outbox.hold("b", int(2));
        outbox.take_due(0).unwrap();
        outbox.hold("a", int(3));

        outbox.drop_keys(&["a".to_string()]);
        assert_eq!(
            outbox.take_due(RENEW),
            Some(vec![("b".to_string(), int(2))])
        );
        outbox.drop_keys(&["b".to_string()]);
        assert!(outbox.is_empty() && outbox.next_wake().is_none());
    }

    #[test]
    fn a_refused_key_is_dropped_and_a_busy_one_waits_again() {
        let mut outbox = Outbox::new();
        outbox.hold("a", int(1));
        outbox.hold("b", int(2));
        let keys: Vec<String> = outbox
            .take_due(0)
            .unwrap()
            .into_iter()
            .map(|c| c.0)
            .collect();

        assert_eq!(outbox.failed(&keys, Error::NotAllowed), ["a", "b"]);
        assert!(outbox.is_empty());

        outbox.hold("a", int(1));
        outbox.take_due(100 * MS).unwrap();
        assert!(
            outbox
                .failed(&["a".to_string()], Error::NoResources)
                .is_empty()
        );
        assert_eq!(
            outbox.take_due(134 * MS),
            Some(vec![("a".to_string(), int(1))])
        );
    }

    #[test]
    fn held_values_go_out_at_the_first_send_after_the_connection_came_back() {
        let mut outbox = Outbox::new();
        outbox.hold("a", int(1));
        outbox.take_due(0).unwrap();
        outbox.resend_all();
        assert_eq!(outbox.next_wake(), Some(34 * MS));
        assert_eq!(
            outbox.take_due(34 * MS),
            Some(vec![("a".to_string(), int(1))])
        );
    }
}
