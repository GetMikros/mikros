//! The settings that clients read and change (MIKSPEC-0108.R6,
//! MIKSPEC-0108.R8): the values of the layers resolved for a key, and the
//! keys of one app that its clients see.

use crate::store::{Store, Values};
use mikros_schema::{Definition, Key, Scope, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The user ID of a schema that is registered for every user.
pub const ALL_USERS: u32 = u32::MAX;
/// The longest full key (MIKSPEC-0108.R2).
const MAX_KEY: usize = 256;
/// The most entries that one reply holds.
const PAGE: usize = 32;
/// The most changes in one request (MIKSPEC-0108.R11).
const MAX_CHANGES: usize = 32;
/// The most keys with a stored value for one app and user, and the most
/// bytes of them (MIKSPEC-0108.R11).
const MAX_KEYS: usize = 1024;
const MAX_BYTES: usize = 1 << 20;
/// The longest text that an app without a schema stores.
const MAX_TEXT: usize = 1024;

/// Where a value came from (MIKSPEC-0107.R4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Default,
    System,
    User,
}

/// A failure that a client sees (MIKSPEC-0108.R7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    UnknownKey,
    InvalidValue,
    NotAllowed,
    /// Until the administrator's protocol asks the broker.
    #[allow(dead_code)]
    Denied,
    NoSpace,
    Unavailable,
    NoResources,
}

/// The identity of a client, which the service manager gives
/// (MIKSPEC-0108.R2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub user: u32,
    pub app: String,
}

/// A key of a client, without the app ID, with its value.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub key: String,
    pub value: Value,
    pub source: Source,
}

/// The settings that an owner declared, by full key.
pub type Declared = BTreeMap<String, Definition>;

/// A schema and whom it is for.
#[derive(Clone)]
struct Registered {
    user: u32,
    declared: Declared,
    /// The `schema_version` of the file.
    version: Option<u64>,
    /// The text of the schema file, which `GetSchema` gives.
    text: Vec<u8>,
    /// The translation files that were taken with it, by language tag.
    translations: Vec<(String, Vec<u8>)>,
    /// The `name` and the `icon` of the package manifest, empty when it has
    /// none (MIKSPEC-0107.R21).
    name: String,
    icon: String,
    /// Whether the schema is first-party, whose strings the system image
    /// holds in its translation files for every component.
    first_party: bool,
    /// The schema as it was read, which the catalog is built from. None
    /// only in the tests that install a bare set of definitions.
    parsed: Option<mikros_schema::Schema>,
}

/// Why a generation could not be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteError {
    /// The file system is full or read-only.
    NoSpace,
    /// The file system cannot be reached, or failed in another way.
    Unavailable,
}

/// Where a new generation of the store goes (MIKSPEC-0108.R4).
pub trait Persist: Send {
    fn write(&mut self, store: &Store) -> Result<(), WriteError>;

    /// Writes the version of the catalog, outside the generations, which
    /// is durable when this returns (MIKSPEC-0108.R29).
    fn write_version(&mut self, version: u64) -> Result<(), WriteError>;
}

/// A key whose value changed, for the watchers (MIKSPEC-0108.R10).
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// The user whose value changed, and none for a change that every user
    /// sees.
    pub user: Option<u32>,
    pub key: String,
    pub value: Value,
    pub source: Source,
}

mod admin;
pub use admin::KeyInfo;

/// A test of whether a catalog is within its bounds.
pub type CatalogLimit = Box<dyn Fn(&catalog::Catalog) -> bool + Send>;
#[cfg(test)]
mod applying_tests;
pub mod catalog;
mod catalog_build;
#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod per_user_tests;
#[cfg(test)]
mod registration_tests;
mod schemas;
mod transient;
#[cfg(test)]
mod version_tests;
mod write;

pub struct Engine {
    persist: Box<dyn Persist>,
    store: Store,
    schemas: BTreeMap<String, Vec<Registered>>,
    /// The values that connections hold without writing them, by user and
    /// full key (MIKSPEC-0108.R9).
    transient: BTreeMap<(u32, String), transient::Held>,
    /// The keys whose stored value was found invalid, which are logged once.
    reported: BTreeSet<(u32, String)>,
    /// What to log, until the service takes it.
    log: Vec<String>,
    /// Whether a catalog is within the bounds of its message, which the
    /// service gives, and which a registration has to meet
    /// (MIKSPEC-0108.R26).
    limit: Option<CatalogLimit>,
    /// The version of the catalog, which the file `catalog.version` holds
    /// and not the generations (MIKSPEC-0108.R29).
    catalog_version: u64,
    /// Whether the file `catalog.version` holds the version in use, which a
    /// start that could not write it leaves false until a change that grows
    /// the version writes it (MIKSPEC-0108.R29).
    version_in_file: bool,
    /// The translation files of the system image, by language tag, which
    /// hold the strings of every first-party owner (MIKSPEC-0107.R1).
    system_l10n: BTreeMap<String, Vec<u8>>,
    /// The pages of `pages.yaml`, none when the file is missing or was
    /// ignored (MIKSPEC-0107.R20), whose ids belong to the Settings app in
    /// a translation file (MIKSPEC-0108.R22).
    pages: Option<Vec<mikros_schema::Page>>,
}

impl Engine {
    pub fn new(store: Store, persist: Box<dyn Persist>) -> Engine {
        let store_version = store.catalog_version;
        Engine {
            persist,
            store,
            schemas: BTreeMap::new(),
            transient: BTreeMap::new(),
            reported: BTreeSet::new(),
            log: Vec::new(),
            limit: None,
            catalog_version: store_version,
            version_in_file: true,
            system_l10n: BTreeMap::new(),
            pages: None,
        }
    }

    /// The lines to log since the last call.
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// Makes `declared` the schema of `owner` for `user`, which is
    /// `ALL_USERS` for every user, in place of one that was there.
    fn install(
        &mut self,
        owner: &str,
        user: u32,
        declared: Declared,
        version: Option<u64>,
        text: Vec<u8>,
        parsed: Option<mikros_schema::Schema>,
    ) {
        let list = self.schemas.entry(owner.to_string()).or_default();
        list.retain(|r| r.user != user);
        list.push(Registered {
            user,
            declared,
            version,
            text,
            translations: Vec::new(),
            name: String::new(),
            icon: String::new(),
            first_party: false,
            parsed,
        });
    }

    /// The text of the translation file of the language `tag` that belongs
    /// to the schema of `owner` that applies to `user`.
    pub fn translation(&self, user: u32, owner: &str, tag: &str) -> Option<&[u8]> {
        let list = self.schemas.get(owner)?;
        let own = list.iter().find(|r| r.user == user);
        let found = own.or_else(|| list.iter().find(|r| r.user == ALL_USERS))?;
        let (_, text) = found.translations.iter().find(|(t, _)| t == tag)?;
        Some(text)
    }

    /// The text of the schema file of `owner` that applies to `user`.
    pub fn schema_text(&self, user: u32, owner: &str) -> Option<&[u8]> {
        let list = self.schemas.get(owner)?;
        let own = list.iter().find(|r| r.user == user);
        own.or_else(|| list.iter().find(|r| r.user == ALL_USERS))
            .map(|r| r.text.as_slice())
    }

    /// Makes `declared` the schema of `owner` for `user`, for the tests.
    #[cfg(test)]
    pub fn set_schema(&mut self, owner: &str, user: u32, declared: Declared) {
        self.install(owner, user, declared, None, Vec::new(), None);
    }

    /// The schema of `owner` that applies to `user`: the one registered for
    /// the user, and otherwise the one for every user.
    fn schema(&self, user: u32, owner: &str) -> Option<&Declared> {
        let list = self.schemas.get(owner)?;
        let own = list.iter().find(|r| r.user == user);
        own.or_else(|| list.iter().find(|r| r.user == ALL_USERS))
            .map(|r| &r.declared)
    }

    /// The full key of `key` of the client, which must fit the limits.
    fn full(client: &Client, key: &str) -> Result<String, Error> {
        let full = format!("{}/{key}", client.app);
        if full.len() > MAX_KEY {
            return Err(Error::InvalidValue);
        }
        Ok(full)
    }

    /// The value of `definition` for `user`, with where it came from. A
    /// stored value that is not valid any more counts as absent
    /// (MIKSPEC-0108.R6).
    fn resolve(&mut self, user: u32, definition: &Definition) -> (Value, Source) {
        let key = &definition.key;
        if let Some(held) = self.transient.get(&(user, key.clone())) {
            return (held.value.clone(), Source::User);
        }
        let layers: [(Option<&Value>, Source); 2] = match definition.scope {
            Scope::User => [
                (
                    self.store.users.get(&user).and_then(|v| v.get(key)),
                    Source::User,
                ),
                (self.store.defaults.get(key), Source::System),
            ],
            Scope::System => [
                (self.store.system.get(key), Source::System),
                (None, Source::Default),
            ],
        };

        let mut stale = false;
        let mut found = None;
        for (value, source) in layers {
            match value {
                Some(v) if definition.check(v).is_ok() => {
                    found = Some((v.clone(), source));
                    break;
                }
                Some(_) => stale = true,
                None => {}
            }
        }
        if stale && self.reported.insert((user, key.clone())) {
            self.log
                .push(format!("the stored value of {key} is not valid: ignored"));
        }
        found.unwrap_or_else(|| (definition.default.clone(), Source::Default))
    }

    /// The entry of one key of the client (MIKSPEC-0108.R8).
    pub fn get(&mut self, client: &Client, key: &str) -> Result<Entry, Error> {
        let full = Engine::full(client, key)?;
        let declared = self.schema(client.user, &client.app).cloned();

        let Some(declared) = declared else {
            return self.schemaless(client, &full, key).ok_or(Error::UnknownKey);
        };
        let definition = declared.get(&full).ok_or(Error::UnknownKey)?;
        if definition.owner_backed {
            return Err(Error::NotAllowed);
        }
        let (value, source) = self.resolve(client.user, definition);
        Ok(Entry {
            key: key.to_string(),
            value,
            source,
        })
    }

    /// The text that an app without a schema holds for a key
    /// (MIKSPEC-0108.R15).
    fn schemaless(&self, client: &Client, full: &str, key: &str) -> Option<Entry> {
        let held = self.transient.get(&(client.user, full.to_string()));
        let value = held
            .map(|h| &h.value)
            .or_else(|| self.store.users.get(&client.user)?.get(full))?;
        // An app without a schema has text only; other values are what a
        // schema that was removed left.
        if !matches!(value, Value::Text(_)) {
            return None;
        }
        Some(Entry {
            key: key.to_string(),
            value: value.clone(),
            source: Source::User,
        })
    }

    /// The entries of the client whose key starts with `prefix` and sorts
    /// after `after`, in the order of the keys, at most 32, and whether
    /// none follows (MIKSPEC-0108.R8).
    pub fn get_all(
        &mut self,
        client: &Client,
        prefix: &str,
        after: &str,
    ) -> Result<(Vec<Entry>, bool), Error> {
        let start = Engine::full(client, prefix)?;
        let after = if after.is_empty() {
            None
        } else {
            Some(Engine::full(client, after)?)
        };
        let own = format!("{}/", client.app);
        let past = |full: &str| after.as_deref().is_none_or(|a| full > a);

        let mut entries = Vec::new();
        match self.schema(client.user, &client.app).cloned() {
            Some(declared) => {
                for (full, definition) in &declared {
                    if full.starts_with(&start) && past(full) && !definition.owner_backed {
                        let (value, source) = self.resolve(client.user, definition);
                        entries.push(Entry {
                            key: full[own.len()..].to_string(),
                            value,
                            source,
                        });
                    }
                    if entries.len() > PAGE {
                        break;
                    }
                }
            }

            None => {
                let values = self.store.users.get(&client.user);
                for (full, value) in values.into_iter().flatten() {
                    let text = matches!(value, Value::Text(_));
                    if text && full.starts_with(&own) && full.starts_with(&start) && past(full) {
                        entries.push(Entry {
                            key: full[own.len()..].to_string(),
                            value: value.clone(),
                            source: Source::User,
                        });
                    }
                    if entries.len() > PAGE {
                        break;
                    }
                }
            }
        }

        let last = entries.len() <= PAGE;
        entries.truncate(PAGE);
        Ok((entries, last))
    }
}

#[cfg(test)]
pub(crate) mod support {
    use super::*;
    use mikros_schema::{Kind, Protection};
    use std::sync::{Arc, Mutex, MutexGuard};

    /// A value that is shared and can be read and changed through a
    /// reference, from any thread, like `Rc<RefCell<T>>` that the tests
    /// were written with.
    #[derive(Default)]
    pub struct Shared<T>(Arc<Mutex<T>>);

    impl<T> Clone for Shared<T> {
        fn clone(&self) -> Shared<T> {
            Shared(self.0.clone())
        }
    }

    impl<T> Shared<T> {
        pub fn borrow(&self) -> MutexGuard<'_, T> {
            self.0.lock().unwrap()
        }

        pub fn borrow_mut(&self) -> MutexGuard<'_, T> {
            self.0.lock().unwrap()
        }
    }

    impl<T: Copy> Shared<T> {
        pub fn get(&self) -> T {
            *self.0.lock().unwrap()
        }

        pub fn set(&self, value: T) {
            *self.0.lock().unwrap() = value;
        }
    }

    /// A store that writes into memory, and fails when told to.
    #[derive(Default, Clone)]
    pub struct Fake {
        pub written: Shared<Vec<Store>>,
        pub fail: Shared<Option<WriteError>>,
        /// The versions of the catalog that were written, and an error
        /// that fails them alone.
        pub versions: Shared<Vec<u64>>,
        pub fail_version: Shared<Option<WriteError>>,
    }

    impl Persist for Fake {
        fn write(&mut self, store: &Store) -> Result<(), WriteError> {
            match self.fail.get() {
                Some(error) => Err(error),
                None => {
                    self.written.borrow_mut().push(store.clone());
                    Ok(())
                }
            }
        }

        fn write_version(&mut self, version: u64) -> Result<(), WriteError> {
            match self.fail_version.get() {
                Some(error) => Err(error),
                None => {
                    self.versions.borrow_mut().push(version);
                    Ok(())
                }
            }
        }
    }

    pub fn definition(key: &str, kind: Kind, default: Value) -> Definition {
        Definition {
            key: key.to_string(),
            kind,
            scope: Scope::User,
            protection: Protection::Open,
            hidden: false,
            owner_backed: false,
            read_permission: None,
            default,
        }
    }

    pub fn int(key: &str, default: i64) -> Definition {
        let kind = Kind::Int {
            min: Some(0),
            max: Some(100),
            step: None,
        };
        definition(key, kind, Value::Int(default))
    }

    pub fn client(user: u32, app: &str) -> Client {
        Client {
            user,
            app: app.to_string(),
        }
    }

    pub fn engine() -> Engine {
        let mut engine = Engine::new(Store::default(), Box::new(Fake::default()));
        let mut declared = Declared::new();
        for d in [int("app.a/size", 10), int("app.a/view/zoom", 50)] {
            declared.insert(d.key.clone(), d);
        }
        engine.set_schema("app.a", ALL_USERS, declared);
        engine
    }
}

#[cfg(test)]
mod tests {
    use super::support::*;
    use super::*;

    #[test]
    fn a_declared_key_has_its_default() {
        let mut engine = engine();
        let entry = engine.get(&client(1, "app.a"), "size").unwrap();
        assert_eq!(entry.key, "size");
        assert_eq!(entry.value, Value::Int(10));
        assert_eq!(entry.source, Source::Default);
    }

    #[test]
    fn the_user_value_beats_the_system_default_beats_the_schema() {
        let mut engine = engine();
        let c = client(1, "app.a");
        engine
            .store
            .defaults
            .insert("app.a/size".into(), Value::Int(20));
        let entry = engine.get(&c, "size").unwrap();
        assert_eq!(
            (entry.value, entry.source),
            (Value::Int(20), Source::System)
        );

        engine
            .store
            .users
            .entry(1)
            .or_default()
            .insert("app.a/size".into(), Value::Int(30));
        let entry = engine.get(&c, "size").unwrap();
        assert_eq!((entry.value, entry.source), (Value::Int(30), Source::User));

        // Another user has the system default.
        let other = engine.get(&client(2, "app.a"), "size").unwrap();
        assert_eq!(
            (other.value, other.source),
            (Value::Int(20), Source::System)
        );
    }

    #[test]
    fn a_system_key_has_the_system_value_or_the_default() {
        let mut engine = Engine::new(Store::default(), Box::new(Fake::default()));
        let mut d = int("app.a/limit", 5);
        d.scope = Scope::System;
        let mut declared = Declared::new();
        declared.insert(d.key.clone(), d);
        engine.set_schema("app.a", ALL_USERS, declared);

        let c = client(1, "app.a");
        assert_eq!(engine.get(&c, "limit").unwrap().source, Source::Default);
        engine
            .store
            .system
            .insert("app.a/limit".into(), Value::Int(7));
        let entry = engine.get(&c, "limit").unwrap();
        assert_eq!((entry.value, entry.source), (Value::Int(7), Source::System));
    }

    #[test]
    fn a_stored_value_that_is_not_valid_counts_as_absent_and_is_logged_once() {
        let mut engine = engine();
        let c = client(1, "app.a");
        engine
            .store
            .users
            .entry(1)
            .or_default()
            .insert("app.a/size".into(), Value::Int(500));

        for _ in 0..3 {
            let entry = engine.get(&c, "size").unwrap();
            assert_eq!(
                (entry.value, entry.source),
                (Value::Int(10), Source::Default)
            );
        }
        assert_eq!(engine.take_log().len(), 1);
        assert!(engine.take_log().is_empty());
    }

    #[test]
    fn an_undeclared_key_is_unknown_and_other_owners_are_out_of_reach() {
        let mut engine = engine();
        let c = client(1, "app.a");
        assert_eq!(engine.get(&c, "nothing"), Err(Error::UnknownKey));
        // The key of another owner is a key of this one, which is unknown.
        assert_eq!(engine.get(&c, "app.b/size"), Err(Error::UnknownKey));
        assert_eq!(
            engine.get(&client(1, "app.b"), "size"),
            Err(Error::UnknownKey)
        );
        assert_eq!(engine.get(&c, &"k".repeat(300)), Err(Error::InvalidValue));
    }

    #[test]
    fn an_owner_backed_key_is_not_given() {
        let mut engine = Engine::new(Store::default(), Box::new(Fake::default()));
        let mut d = int("app.a/backed", 1);
        d.owner_backed = true;
        let mut declared = Declared::new();
        declared.insert(d.key.clone(), d);
        engine.set_schema("app.a", ALL_USERS, declared);

        let c = client(1, "app.a");
        assert_eq!(engine.get(&c, "backed"), Err(Error::NotAllowed));
        assert_eq!(engine.get_all(&c, "", "").unwrap(), (vec![], true));
    }

    #[test]
    fn the_schema_of_a_user_replaces_the_one_for_every_user() {
        let mut engine = engine();
        let mut declared = Declared::new();
        let d = int("app.a/size", 99);
        declared.insert(d.key.clone(), d);
        engine.set_schema("app.a", 7, declared);

        assert_eq!(
            engine.get(&client(7, "app.a"), "size").unwrap().value,
            Value::Int(99)
        );
        assert_eq!(
            engine.get(&client(7, "app.a"), "view/zoom"),
            Err(Error::UnknownKey)
        );
        assert_eq!(
            engine.get(&client(8, "app.a"), "size").unwrap().value,
            Value::Int(10)
        );
    }

    #[test]
    fn get_all_lists_keys_in_order_by_prefix_and_cursor() {
        let mut engine = engine();
        let c = client(1, "app.a");
        let (all, last) = engine.get_all(&c, "", "").unwrap();
        let keys: Vec<&str> = all.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["size", "view/zoom"]);
        assert!(last);

        let (view, _) = engine.get_all(&c, "view/", "").unwrap();
        assert_eq!(view.len(), 1);
        let (rest, _) = engine.get_all(&c, "", "size").unwrap();
        assert_eq!(rest[0].key, "view/zoom");
        let (none, last) = engine.get_all(&c, "", "view/zoom").unwrap();
        assert!(none.is_empty() && last);
    }

    #[test]
    fn get_all_pages_by_32() {
        let mut engine = Engine::new(Store::default(), Box::new(Fake::default()));
        let mut declared = Declared::new();
        for i in 0..70 {
            let d = int(&format!("app.a/k{i:02}"), i);
            declared.insert(d.key.clone(), d);
        }
        engine.set_schema("app.a", ALL_USERS, declared);

        let c = client(1, "app.a");
        let (first, last) = engine.get_all(&c, "", "").unwrap();
        assert_eq!((first.len(), last), (32, false));
        let (second, last) = engine.get_all(&c, "", &first[31].key).unwrap();
        assert_eq!((second.len(), last), (32, false));
        let (third, last) = engine.get_all(&c, "", &second[31].key).unwrap();
        assert_eq!((third.len(), last), (6, true));
        assert_eq!(third[0].key, "k64");
    }

    #[test]
    fn an_app_without_a_schema_has_the_text_it_stored() {
        let mut engine = Engine::new(Store::default(), Box::new(Fake::default()));
        let values = engine.store.users.entry(1).or_default();
        values.insert("app.z/a".into(), Value::Text("one".into()));
        values.insert("app.z/b".into(), Value::Text("two".into()));
        values.insert("app.y/a".into(), Value::Text("other".into()));

        let c = client(1, "app.z");
        assert_eq!(
            engine.get(&c, "a").unwrap().value,
            Value::Text("one".into())
        );
        assert_eq!(engine.get(&c, "c"), Err(Error::UnknownKey));
        let (all, last) = engine.get_all(&c, "", "").unwrap();
        assert_eq!(all.len(), 2);
        assert!(last);
        // Another user has none of them.
        assert_eq!(engine.get(&client(2, "app.z"), "a"), Err(Error::UnknownKey));
    }
}
