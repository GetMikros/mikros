//! The last values that the service reported for the keys of the app
//! (MIKSPEC-0109.R3, MIKSPEC-0109.R5).

use crate::defaults::Defaults;
use crate::error::{Origin, Source, Value};
use mikros_prefs::engine::Entry;
use std::collections::BTreeMap;

/// How the entries of an event are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// A first event or a change: every entry is told to the listeners, in
    /// order, with the origin of the event.
    Event,
    /// The first events of a watch after the connection came back: only
    /// the keys whose value is not the one that was kept are told, with
    /// the origin `OTHER` (MIKSPEC-0109.R5).
    Resync,
}

/// A value to tell to the listeners of a key.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub key: String,
    pub value: Value,
    pub origin: Origin,
}

#[derive(Debug, Default)]
pub struct Cache {
    values: BTreeMap<String, (Value, Source)>,
}

impl Cache {
    pub fn new() -> Cache {
        Cache::default()
    }

    /// The last value that the service reported for `key`, and its layer.
    pub fn reported(&self, key: &str) -> Option<&(Value, Source)> {
        self.values.get(key)
    }

    /// The value of `key` that a read gives: the last reported value, and
    /// when there is none the default of the schema (MIKSPEC-0109.R3).
    pub fn value(&self, defaults: &Defaults, key: &str) -> Option<Value> {
        match self.values.get(key) {
            Some((value, _)) => Some(value.clone()),
            None => defaults.default(key).cloned(),
        }
    }

    /// Takes the entries of an event, and returns what to tell the
    /// listeners, in the order of the entries. A value that is not valid for
    /// its key and a key that a known schema does not declare are ignored.
    pub fn apply(
        &mut self,
        defaults: &Defaults,
        entries: Vec<Entry>,
        origin: Origin,
        mode: Mode,
    ) -> Vec<Change> {
        let mut told = Vec::new();

        for entry in entries {
            if defaults.has_schema() && defaults.check(&entry.key, &entry.value).is_err() {
                continue;
            }
            // A removed key of an app without a schema: an empty text from the
            // default layer, until the way to report a removal is decided.
            if !defaults.has_schema() && entry.source == Source::Default {
                self.values.remove(&entry.key);
                continue;
            }

            let before = self.value(defaults, &entry.key);
            self.values
                .insert(entry.key.clone(), (entry.value.clone(), entry.source));

            let changed = before.as_ref() != Some(&entry.value);
            match mode {
                Mode::Event => told.push(Change {
                    key: entry.key,
                    value: entry.value,
                    origin,
                }),
                Mode::Resync if changed => told.push(Change {
                    key: entry.key,
                    value: entry.value,
                    origin: Origin::Other,
                }),
                Mode::Resync => {}
            }
        }
        told
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const YAML: &str = "version: 1
owner: app.test
settings:
  - {place: p/s, key: size, type: int, default: 10, min: 0, max: 100}
  - {place: p/s, key: name, type: string, default: none}
";

    fn defaults() -> Defaults {
        Defaults::from_yaml("app.test", YAML, true).unwrap()
    }

    fn entry(key: &str, value: Value, source: Source) -> Entry {
        Entry {
            key: key.into(),
            value,
            source,
        }
    }

    #[test]
    fn a_read_gives_the_reported_value_and_otherwise_the_default() {
        let d = defaults();
        let mut cache = Cache::new();
        assert_eq!(cache.value(&d, "size"), Some(Value::Int(10)));
        assert_eq!(cache.value(&d, "unknown"), None);

        cache.apply(
            &d,
            vec![entry("size", Value::Int(40), Source::User)],
            Origin::Initial,
            Mode::Event,
        );
        assert_eq!(cache.value(&d, "size"), Some(Value::Int(40)));
        assert_eq!(
            cache.reported("size"),
            Some(&(Value::Int(40), Source::User))
        );
    }

    #[test]
    fn every_entry_of_an_event_is_told_in_order_with_its_origin() {
        let d = defaults();
        let mut cache = Cache::new();
        let entries = vec![
            entry("name", Value::Text("a".into()), Source::User),
            entry("size", Value::Int(10), Source::Default),
        ];
        let told = cache.apply(&d, entries, Origin::SelfMade, Mode::Event);

        let keys: Vec<&str> = told.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, ["name", "size"]);
        assert!(told.iter().all(|c| c.origin == Origin::SelfMade));
    }

    #[test]
    fn a_value_that_is_not_valid_or_not_declared_is_ignored() {
        let d = defaults();
        let mut cache = Cache::new();
        let entries = vec![
            entry("size", Value::Int(500), Source::User),
            entry("size", Value::Text("x".into()), Source::User),
            entry("other", Value::Int(1), Source::User),
        ];
        assert!(
            cache
                .apply(&d, entries, Origin::Other, Mode::Event)
                .is_empty()
        );
        assert_eq!(cache.value(&d, "size"), Some(Value::Int(10)));
        assert_eq!(cache.reported("other"), None);
    }

    #[test]
    fn a_resync_tells_only_what_differs_from_what_was_kept_with_origin_other() {
        let d = defaults();
        let mut cache = Cache::new();
        cache.apply(
            &d,
            vec![entry("size", Value::Int(40), Source::User)],
            Origin::Initial,
            Mode::Event,
        );

        let entries = vec![
            entry("size", Value::Int(40), Source::User),
            entry("name", Value::Text("b".into()), Source::User),
        ];
        let told = cache.apply(&d, entries, Origin::Initial, Mode::Resync);
        assert_eq!(told.len(), 1);
        assert_eq!(
            (told[0].key.as_str(), told[0].origin),
            ("name", Origin::Other)
        );

        // A value that is the default counts as kept, when none was.
        let told = cache.apply(
            &d,
            vec![entry("name", Value::Text("none".into()), Source::Default)],
            Origin::Initial,
            Mode::Resync,
        );
        assert_eq!(told.len(), 1);
    }

    #[test]
    fn a_key_that_vanishes_after_a_resync_keeps_its_value() {
        let d = defaults();
        let mut cache = Cache::new();
        cache.apply(
            &d,
            vec![entry("size", Value::Int(40), Source::User)],
            Origin::Initial,
            Mode::Event,
        );
        assert!(
            cache
                .apply(&d, vec![], Origin::Initial, Mode::Resync)
                .is_empty()
        );
        assert_eq!(cache.value(&d, "size"), Some(Value::Int(40)));
    }

    #[test]
    fn an_app_without_a_schema_has_the_text_it_was_told_and_loses_a_removed_key() {
        let d = Defaults::none();
        let mut cache = Cache::new();
        let told = cache.apply(
            &d,
            vec![entry("note", Value::Text("hi".into()), Source::User)],
            Origin::Initial,
            Mode::Event,
        );
        assert_eq!(told.len(), 1);
        assert_eq!(cache.value(&d, "note"), Some(Value::Text("hi".into())));

        // The way that the service reports a removal for such an app.
        cache.apply(
            &d,
            vec![entry("note", Value::Text(String::new()), Source::Default)],
            Origin::Other,
            Mode::Event,
        );
        assert_eq!(cache.value(&d, "note"), None);
    }
}
