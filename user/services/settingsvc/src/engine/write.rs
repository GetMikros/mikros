//! Changing the values of a client (MIKSPEC-0108.R8, MIKSPEC-0108.R11).

use super::*;

impl Engine {
    /// What `key` is for `user`, with the schema `declared` of its owner.
    pub(super) fn current(
        &mut self,
        user: u32,
        declared: &Option<Declared>,
        key: &str,
    ) -> Option<(Value, Source)> {
        match declared {
            Some(declared) => declared.get(key).map(|d| self.resolve(user, d)),
            None if self.transient.contains_key(&(user, key.to_string())) => self
                .transient
                .get(&(user, key.to_string()))
                .map(|h| (h.value.clone(), Source::User)),
            None => self
                .store
                .users
                .get(&user)
                .and_then(|v| v.get(key))
                .map(|v| (v.clone(), Source::User)),
        }
    }

    /// What the keys `fulls` are for `user` now.
    pub(super) fn values_of(
        &mut self,
        user: u32,
        app: &str,
        fulls: &[String],
    ) -> Vec<(String, Option<(Value, Source)>)> {
        let declared = self.schema(user, app).cloned();
        fulls
            .iter()
            .map(|key| (key.clone(), self.current(user, &declared, key)))
            .collect()
    }

    /// The notices for the keys whose value was `before` (MIKSPEC-0108.R10):
    /// those whose value or layer is not the same now.
    pub(super) fn notices(
        &mut self,
        user: u32,
        app: &str,
        before: Vec<(String, Option<(Value, Source)>)>,
    ) -> Vec<Notice> {
        let declared = self.schema(user, app).cloned();
        let mut notices = Vec::new();

        for (key, was) in before {
            let now = self.current(user, &declared, &key);
            if now == was {
                continue;
            }
            // Interim, until a clarification of how a removal is reported:
            // the key of an app without a schema that is gone has an empty
            // text with the source DEFAULT, which that app never has.
            let gone = (Value::Text(String::new()), Source::Default);
            let (value, source) = match (now, declared.is_none()) {
                (Some(now), _) => now,
                (None, true) => gone,
                (None, false) => continue,
            };
            notices.push(Notice {
                user: Some(user),
                key,
                value,
                source,
            });
        }
        notices
    }

    /// Whether a client may change `key` and the value is valid for it:
    /// the full key to change.
    pub(super) fn changeable(
        &self,
        client: &Client,
        key: &str,
        value: Option<&Value>,
    ) -> Result<String, Error> {
        let full = Engine::full(client, key)?;

        match self.schema(client.user, &client.app) {
            Some(declared) => {
                let definition = declared.get(&full).ok_or(Error::UnknownKey)?;
                if definition.owner_backed || definition.is_admin() {
                    return Err(Error::NotAllowed);
                }
                match value {
                    Some(v) if definition.check(v).is_err() => Err(Error::InvalidValue),
                    _ => Ok(full),
                }
            }
            None => {
                Key::new(&client.app, key).map_err(|_| Error::InvalidValue)?;
                match value {
                    Some(Value::Text(text)) if text.len() > MAX_TEXT => Err(Error::InvalidValue),
                    Some(Value::Text(_)) | None => Ok(full),
                    Some(_) => Err(Error::InvalidValue),
                }
            }
        }
    }

    /// Whether `values` hold more keys or bytes for `app` than one app and
    /// user may (MIKSPEC-0108.R11).
    pub(super) fn over_limits(values: &Values, app: &str) -> bool {
        let own = format!("{app}/");
        let (mut keys, mut bytes) = (0, 0);

        for (key, value) in values.iter().filter(|(k, _)| k.starts_with(&own)) {
            keys += 1;
            bytes += key.len()
                + match value {
                    Value::Bool(_) => 1,
                    Value::Int(_) | Value::Number(_) => 8,
                    Value::Text(t) => t.len(),
                    Value::List(items) => items.iter().map(|i| i.len() + 1).sum(),
                };
        }
        keys > MAX_KEYS || bytes > MAX_BYTES
    }

    /// Makes `next` the store, as a generation that is durable
    /// (MIKSPEC-0108.R4), and fails with what the file system says.
    pub(super) fn commit(&mut self, next: Store) -> Result<(), Error> {
        match self.persist.write(&next) {
            Ok(()) => {
                self.store = next;
                Ok(())
            }
            Err(WriteError::NoSpace) => Err(Error::NoSpace),
            Err(WriteError::Unavailable) => Err(Error::Unavailable),
        }
    }

    /// Changes the values of the client, all or nothing, as one durable
    /// change, and says what changed (MIKSPEC-0108.R8, MIKSPEC-0108.R11).
    pub fn set(
        &mut self,
        client: &Client,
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
        let mut next = self.store.clone();
        let values = next.users.entry(client.user).or_default();
        for (full, (_, value)) in fulls.iter().zip(changes) {
            values.insert(full.clone(), value.clone());
        }
        if Engine::over_limits(values, &client.app) {
            return Err(Error::NoResources);
        }

        self.commit(next)?;
        for full in &fulls {
            self.transient.remove(&(client.user, full.clone()));
        }
        Ok(self.notices(client.user, &client.app, before))
    }

    /// Removes the values of the user for the keys, so that they fall back
    /// to the next layer, all or nothing (MIKSPEC-0108.R8).
    pub fn reset(&mut self, client: &Client, keys: &[String]) -> Result<Vec<Notice>, Error> {
        if keys.len() > MAX_CHANGES {
            return Err(Error::NoResources);
        }
        let mut fulls = Vec::new();
        for key in keys {
            fulls.push(self.changeable(client, key, None)?);
        }

        let before = self.values_of(client.user, &client.app, &fulls);
        let mut next = self.store.clone();
        let values = next.users.entry(client.user).or_default();
        let removed = fulls.iter().filter(|f| values.remove(*f).is_some()).count();
        let held = fulls
            .iter()
            .filter(|f| {
                self.transient
                    .remove(&(client.user, (*f).clone()))
                    .is_some()
            })
            .count();
        if removed == 0 {
            return Ok(if held == 0 {
                Vec::new()
            } else {
                self.notices(client.user, &client.app, before)
            });
        }

        self.commit(next)?;
        Ok(self.notices(client.user, &client.app, before))
    }
}

#[cfg(test)]
mod tests {
    use super::super::support::*;
    use super::*;
    use mikros_schema::Protection;

    fn text(s: &str) -> Value {
        Value::Text(s.to_string())
    }

    fn set(engine: &mut Engine, key: &str, value: i64) -> Result<Vec<Notice>, Error> {
        engine.set(&client(1, "app.a"), &[(key.to_string(), Value::Int(value))])
    }

    /// An engine with the schema of `engine()` and a fake that is kept.
    fn watched() -> (Engine, Fake) {
        let fake = Fake::default();
        let mut engine = engine();
        engine.persist = Box::new(fake.clone());
        (engine, fake)
    }

    #[test]
    fn a_change_is_written_as_a_generation_and_noticed() {
        let (mut engine, fake) = watched();
        let notices = set(&mut engine, "size", 40).unwrap();

        assert_eq!(fake.written.borrow().len(), 1);
        assert_eq!(
            fake.written.borrow()[0].users[&1]["app.a/size"],
            Value::Int(40)
        );
        assert_eq!(
            notices,
            [Notice {
                user: Some(1),
                key: "app.a/size".into(),
                value: Value::Int(40),
                source: Source::User
            }]
        );
        let entry = engine.get(&client(1, "app.a"), "size").unwrap();
        assert_eq!((entry.value, entry.source), (Value::Int(40), Source::User));
        // Another user is not touched.
        assert_eq!(
            engine.get(&client(2, "app.a"), "size").unwrap().value,
            Value::Int(10)
        );
    }

    #[test]
    fn a_change_that_is_not_valid_changes_nothing() {
        let (mut engine, fake) = watched();
        let both = [
            ("size".to_string(), Value::Int(40)),
            ("view/zoom".to_string(), Value::Int(500)),
        ];
        assert_eq!(
            engine.set(&client(1, "app.a"), &both),
            Err(Error::InvalidValue)
        );
        assert!(fake.written.borrow().is_empty());
        assert_eq!(
            engine.get(&client(1, "app.a"), "size").unwrap().source,
            Source::Default
        );

        assert_eq!(set(&mut engine, "unknown", 1), Err(Error::UnknownKey));
        let wrong = [("size".to_string(), text("big"))];
        assert_eq!(
            engine.set(&client(1, "app.a"), &wrong),
            Err(Error::InvalidValue)
        );
    }

    #[test]
    fn keys_of_the_system_or_an_administrator_or_an_owner_are_not_allowed() {
        let mut engine = Engine::new(Store::default(), Box::new(Fake::default()));
        let mut declared = Declared::new();
        let mut system = int("app.a/system", 1);
        system.scope = Scope::System;
        let mut admin = int("app.a/admin", 1);
        admin.protection = Protection::Admin;
        let mut owned = int("app.a/owned", 1);
        owned.owner_backed = true;
        for d in [system, admin, owned] {
            declared.insert(d.key.clone(), d);
        }
        engine.set_schema("app.a", ALL_USERS, declared);

        for key in ["system", "admin", "owned"] {
            assert_eq!(set(&mut engine, key, 2), Err(Error::NotAllowed), "{key}");
            let reset = [key.to_string()];
            assert_eq!(
                engine.reset(&client(1, "app.a"), &reset),
                Err(Error::NotAllowed)
            );
        }
    }

    #[test]
    fn reset_falls_back_to_the_next_layer() {
        let (mut engine, fake) = watched();
        engine
            .store
            .defaults
            .insert("app.a/size".into(), Value::Int(20));
        set(&mut engine, "size", 40).unwrap();

        let notices = engine
            .reset(&client(1, "app.a"), &["size".to_string()])
            .unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(
            (notices[0].value.clone(), notices[0].source),
            (Value::Int(20), Source::System)
        );
        assert_eq!(fake.written.borrow().len(), 2);

        // Nothing to remove writes nothing.
        let again = engine
            .reset(&client(1, "app.a"), &["size".to_string()])
            .unwrap();
        assert!(again.is_empty());
        assert_eq!(fake.written.borrow().len(), 2);
    }

    #[test]
    fn a_failure_of_the_file_system_keeps_the_values() {
        let (mut engine, fake) = watched();
        set(&mut engine, "size", 40).unwrap();

        fake.fail.set(Some(WriteError::NoSpace));
        assert_eq!(set(&mut engine, "size", 41), Err(Error::NoSpace));
        fake.fail.set(Some(WriteError::Unavailable));
        assert_eq!(set(&mut engine, "size", 42), Err(Error::Unavailable));

        // Reads go on, and show what was acknowledged.
        let entry = engine.get(&client(1, "app.a"), "size").unwrap();
        assert_eq!(entry.value, Value::Int(40));
        fake.fail.set(None);
        assert!(set(&mut engine, "size", 43).is_ok());
    }

    #[test]
    fn limits_of_a_request_are_checked_before_anything_changes() {
        let (mut engine, fake) = watched();
        let many: Vec<(String, Value)> = (0..33)
            .map(|_| ("size".to_string(), Value::Int(1)))
            .collect();
        assert_eq!(
            engine.set(&client(1, "app.a"), &many),
            Err(Error::NoResources)
        );
        let keys: Vec<String> = (0..33).map(|_| "size".to_string()).collect();
        assert_eq!(
            engine.reset(&client(1, "app.a"), &keys),
            Err(Error::NoResources)
        );
        assert!(fake.written.borrow().is_empty());
    }

    #[test]
    fn an_app_without_a_schema_stores_text_under_its_own_keys() {
        let fake = Fake::default();
        let mut engine = Engine::new(Store::default(), Box::new(fake.clone()));
        let c = client(1, "app.z");

        let notices = engine
            .set(&c, &[("note".to_string(), text("hello"))])
            .unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(engine.get(&c, "note").unwrap().value, text("hello"));

        let number = [("n".to_string(), Value::Int(1))];
        assert_eq!(engine.set(&c, &number), Err(Error::InvalidValue));
        let upper = [("Note".to_string(), text("x"))];
        assert_eq!(engine.set(&c, &upper), Err(Error::InvalidValue));
        let long = [("long".to_string(), text(&"a".repeat(1025)))];
        assert_eq!(engine.set(&c, &long), Err(Error::InvalidValue));

        let removed = engine.reset(&c, &["note".to_string()]).unwrap();
        assert_eq!(engine.get(&c, "note"), Err(Error::UnknownKey));
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].value, text(""));
        assert_eq!(removed[0].source, Source::Default);
    }

    #[test]
    fn an_app_without_a_schema_may_hold_1024_keys() {
        let mut engine = Engine::new(Store::default(), Box::new(Fake::default()));
        let c = client(1, "app.z");
        for batch in 0..32 {
            let changes: Vec<(String, Value)> = (0..32)
                .map(|i| (format!("k{}", batch * 32 + i), text("v")))
                .collect();
            engine.set(&c, &changes).unwrap();
        }
        let one_more = [("extra".to_string(), text("v"))];
        assert_eq!(engine.set(&c, &one_more), Err(Error::NoResources));
        // A key that is held can still change.
        let again = [("k0".to_string(), text("w"))];
        assert!(engine.set(&c, &again).is_ok());
    }
}
