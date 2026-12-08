//! Which administrators were told of which version of the catalog
//! (MIKSPEC-0108.R25): an event that cannot be queued is dropped, and the
//! latest version is sent once the connection can take an event, without the
//! versions in between.

use std::collections::BTreeMap;

/// The version that each connection of an administrator knows of.
#[derive(Default)]
pub struct Told {
    known: BTreeMap<u64, u64>,
}

impl Told {
    /// A new connection, which asks for the catalog when it needs it, so it
    /// is told of the versions after `version`.
    pub fn connect(&mut self, id: u64, version: u64) {
        self.known.insert(id, version);
    }

    pub fn close(&mut self, id: u64) {
        self.known.remove(&id);
    }

    /// The connections that were not told of `version`, which is the latest,
    /// in the order of their ids.
    pub fn due(&self, version: u64) -> Vec<u64> {
        let behind = |(_, known): &(&u64, &u64)| **known < version;
        self.known
            .iter()
            .filter(behind)
            .map(|(id, _)| *id)
            .collect()
    }

    /// The event for `version` was queued for the connection `id`.
    pub fn told(&mut self, id: u64, version: u64) {
        if let Some(known) = self.known.get_mut(&id) {
            *known = (*known).max(version);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_connection_is_told_of_the_versions_after_the_one_it_joined_at() {
        let mut told = Told::default();
        told.connect(1, 4);
        assert!(told.due(4).is_empty());
        assert_eq!(told.due(5), [1]);
    }

    #[test]
    fn a_connection_that_took_the_event_is_not_due_again() {
        let mut told = Told::default();
        told.connect(1, 4);
        told.connect(2, 4);
        told.told(1, 5);
        assert_eq!(told.due(5), [2]);
        told.told(2, 5);
        assert!(told.due(5).is_empty());
    }

    #[test]
    fn a_dropped_event_leaves_the_connection_due_for_the_latest_version_only() {
        let mut told = Told::default();
        told.connect(1, 4);
        // The events for 5 and 6 could not be queued.
        assert_eq!(told.due(5), [1]);
        assert_eq!(told.due(6), [1]);
        // When it can take one, the latest is sent and nothing in between.
        told.told(1, 6);
        assert!(told.due(6).is_empty());
        assert_eq!(told.due(7), [1]);
    }

    #[test]
    fn an_older_version_does_not_take_the_place_of_a_newer_one() {
        let mut told = Told::default();
        told.connect(1, 4);
        told.told(1, 6);
        told.told(1, 5);
        assert!(told.due(6).is_empty());
    }

    #[test]
    fn a_closed_connection_is_forgotten() {
        let mut told = Told::default();
        told.connect(1, 4);
        told.close(1);
        assert!(told.due(9).is_empty());
        told.told(1, 9);
        assert!(told.due(10).is_empty());
    }
}
