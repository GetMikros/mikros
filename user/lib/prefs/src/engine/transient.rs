//! Values that change quickly and are not written (MIKSPEC-0108.R9): a
//! connection holds them for a time, and they go back to what the store
//! has when it closes or does not renew them.

use super::*;

/// How long a transient value is held without a new `Set` of its key, in
/// nanoseconds.
pub const HOLD: i64 = 5_000_000_000;

/// A value that a connection holds.
pub struct Held {
    pub value: Value,
    pub connection: u64,
    /// When it goes back to the store, on the clock of the caller.
    pub expires: i64,
}

impl Engine {
    /// Holds the values for the connection `connection`, from `now`, as
    /// the value of the user with the source `USER`, and says what
    /// changed. Refuses a key of an administrator (MIKSPEC-0108.R9).
    pub fn set_transient(
        &mut self,
        client: &Client,
        connection: u64,
        now: i64,
        changes: &[(String, Value)],
    ) -> Result<Vec<Notice>, Error> {
        if changes.len() > MAX_CHANGES {
            return Err(Error::NoResources);
        }
        let mut fulls = Vec::new();
        for (key, value) in changes {
            fulls.push(self.changeable(client, key, Some(value))?);
        }

        let before = self.values_of(client.user, &client.app, &fulls);
        for (full, (_, value)) in fulls.into_iter().zip(changes) {
            let held = Held {
                value: value.clone(),
                connection,
                expires: now + HOLD,
            };
            self.transient.insert((client.user, full), held);
        }
        Ok(self.notices(client.user, &client.app, before))
    }

    /// The time at which the first value goes back to the store.
    pub fn next_expiry(&self) -> Option<i64> {
        self.transient.values().map(|h| h.expires).min()
    }

    /// Returns the values that nobody renewed by `now` to the store, and
    /// says what changed.
    pub fn expire(&mut self, now: i64) -> Vec<Notice> {
        self.release(|held| held.expires <= now)
    }

    /// Returns the values that `connection` held to the store, and says
    /// what changed.
    pub fn connection_closed(&mut self, connection: u64) -> Vec<Notice> {
        self.release(|held| held.connection == connection)
    }

    fn release(&mut self, gone: impl Fn(&Held) -> bool) -> Vec<Notice> {
        let keys: Vec<(u32, String)> = self
            .transient
            .iter()
            .filter(|(_, held)| gone(held))
            .map(|(key, _)| key.clone())
            .collect();

        let mut notices = Vec::new();
        for (user, full) in keys {
            let app = full.split('/').next().unwrap_or("").to_string();
            let before = self.values_of(user, &app, std::slice::from_ref(&full));
            self.transient.remove(&(user, full));
            notices.extend(self.notices(user, &app, before));
        }
        notices
    }
}

#[cfg(test)]
mod tests {
    use super::super::support::*;
    use super::*;

    const SECOND: i64 = 1_000_000_000;

    fn change(key: &str, value: i64) -> Vec<(String, Value)> {
        vec![(key.to_string(), Value::Int(value))]
    }

    #[test]
    fn a_transient_value_is_shown_as_the_value_of_the_user_and_not_written() {
        let fake = Fake::default();
        let mut engine = engine();
        engine.persist = Box::new(fake.clone());
        let c = client(1, "app.a");

        let notices = engine.set_transient(&c, 1, 0, &change("size", 40)).unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].value, Value::Int(40));
        assert!(fake.written.borrow().is_empty());

        let entry = engine.get(&c, "size").unwrap();
        assert_eq!((entry.value, entry.source), (Value::Int(40), Source::User));
        let (all, _) = engine.get_all(&c, "", "").unwrap();
        assert_eq!(all[0].value, Value::Int(40));
        // Another user does not see it.
        assert_eq!(
            engine.get(&client(2, "app.a"), "size").unwrap().value,
            Value::Int(10)
        );
    }

    #[test]
    fn a_value_goes_back_after_five_seconds_without_a_new_set() {
        let mut engine = engine();
        let c = client(1, "app.a");
        engine.set_transient(&c, 1, 0, &change("size", 40)).unwrap();
        assert_eq!(engine.next_expiry(), Some(5 * SECOND));

        // A new transient set renews it.
        engine
            .set_transient(&c, 1, 3 * SECOND, &change("size", 41))
            .unwrap();
        assert!(engine.expire(5 * SECOND).is_empty());
        assert_eq!(engine.get(&c, "size").unwrap().value, Value::Int(41));

        let back = engine.expire(8 * SECOND);
        assert_eq!(back.len(), 1);
        assert_eq!(
            (back[0].value.clone(), back[0].source),
            (Value::Int(10), Source::Default)
        );
        assert_eq!(engine.next_expiry(), None);
    }

    #[test]
    fn a_closed_connection_gives_its_values_back() {
        let mut engine = engine();
        let c = client(1, "app.a");
        engine.set_transient(&c, 1, 0, &change("size", 40)).unwrap();
        engine
            .set_transient(&c, 2, 0, &change("view/zoom", 60))
            .unwrap();

        let back = engine.connection_closed(1);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].key, "app.a/size");
        assert_eq!(engine.get(&c, "view/zoom").unwrap().value, Value::Int(60));
    }

    #[test]
    fn a_durable_set_makes_the_value_durable_and_a_reset_removes_both() {
        let fake = Fake::default();
        let mut engine = engine();
        engine.persist = Box::new(fake.clone());
        let c = client(1, "app.a");

        engine.set_transient(&c, 1, 0, &change("size", 40)).unwrap();
        engine.set(&c, &change("size", 40)).unwrap();
        assert_eq!(fake.written.borrow().len(), 1);
        assert!(engine.expire(100 * SECOND).is_empty());
        assert_eq!(engine.get(&c, "size").unwrap().value, Value::Int(40));

        engine.set_transient(&c, 1, 0, &change("size", 55)).unwrap();
        let notices = engine.reset(&c, &["size".to_string()]).unwrap();
        assert_eq!(notices.len(), 1);
        let entry = engine.get(&c, "size").unwrap();
        assert_eq!(
            (entry.value, entry.source),
            (Value::Int(10), Source::Default)
        );
        assert_eq!(engine.next_expiry(), None);
    }

    #[test]
    fn a_key_of_an_administrator_cannot_be_transient() {
        let mut engine = Engine::new(Store::default(), Box::new(Fake::default()));
        let mut admin = int("app.a/admin", 1);
        admin.protection = mikros_schema::Protection::Admin;
        let mut declared = Declared::new();
        declared.insert(admin.key.clone(), admin);
        engine.set_schema("app.a", ALL_USERS, declared);

        let c = client(1, "app.a");
        assert_eq!(
            engine.set_transient(&c, 1, 0, &change("admin", 2)),
            Err(Error::NotAllowed)
        );
        let invalid = engine.set_transient(&c, 1, 0, &[("admin".into(), Value::Bool(true))]);
        assert!(invalid.is_err());
    }
}
