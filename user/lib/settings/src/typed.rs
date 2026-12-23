//! Keys with a type, which a tool generates from the `settings.yaml` of an
//! app (MIKSPEC-0109.R14): a key that the schema does not declare has no
//! type to name, and a value of another type does not compile.

use crate::error::{Error, Origin, Value};
use crate::reply::Reply;
use crate::shared::{Settings, Subscription};

/// A declared key and the type of its value, which a generated marker type
/// implements.
pub trait Key: 'static {
    /// The key, relative to the app ID.
    const KEY: &'static str;
    /// The type of the value.
    type Value: Clone + PartialEq + Send + 'static;

    /// The default of the schema, compiled in.
    fn default() -> Self::Value;
    fn to_value(value: &Self::Value) -> Value;
    /// The value of the type, or none for a value that is not one of it,
    /// such as an option that the app does not know.
    fn from_value(value: &Value) -> Option<Self::Value>;
}

/// One declared key of a handle, whose value is of the type `T`
/// (MIKSPEC-0109.R14).
///
/// A value of another type does not compile:
///
/// ```compile_fail
/// # use mikros_settings::{Key, Memory, Setting, Value};
/// # struct Size;
/// # impl Key for Size {
/// #     const KEY: &'static str = "size";
/// #     type Value = i64;
/// #     fn default() -> i64 { 1 }
/// #     fn to_value(v: &i64) -> Value { Value::Int(*v) }
/// #     fn from_value(v: &Value) -> Option<i64> { if let Value::Int(i) = v { Some(*i) } else { None } }
/// # }
/// # let memory = Memory::new("a.b", "version: 1\nowner: a.b\nsettings: []\n").unwrap();
/// let size: Setting<i64> = memory.handle().setting::<Size>();
/// let _ = size.set(&"text");
/// ```
///
/// and the same call with a value of its type does:
///
/// ```
/// # use mikros_settings::{Key, Memory, Setting, Value};
/// # struct Size;
/// # impl Key for Size {
/// #     const KEY: &'static str = "size";
/// #     type Value = i64;
/// #     fn default() -> i64 { 1 }
/// #     fn to_value(v: &i64) -> Value { Value::Int(*v) }
/// #     fn from_value(v: &Value) -> Option<i64> { if let Value::Int(i) = v { Some(*i) } else { None } }
/// # }
/// # let memory = Memory::new("a.b", "version: 1\nowner: a.b\nsettings: []\n").unwrap();
/// let size: Setting<i64> = memory.handle().setting::<Size>();
/// let _ = size.set(&5);
/// ```
pub struct Setting<T> {
    settings: Settings,
    key: &'static str,
    default: fn() -> T,
    to_value: fn(&T) -> Value,
    from_value: fn(&Value) -> Option<T>,
}

// Written by hand, since a derive would ask the type of the value to be
// `Clone`, which the function pointers do not need.
impl<T> Clone for Setting<T> {
    fn clone(&self) -> Setting<T> {
        Setting {
            settings: self.settings.clone(),
            key: self.key,
            default: self.default,
            to_value: self.to_value,
            from_value: self.from_value,
        }
    }
}

impl<T> Setting<T> {
    pub fn new<K: Key<Value = T>>(settings: &Settings) -> Setting<T> {
        Setting {
            settings: settings.clone(),
            key: K::KEY,
            default: K::default,
            to_value: K::to_value,
            from_value: K::from_value,
        }
    }

    /// The value, which is the default when the service reported none or
    /// reported a value that this type cannot hold (MIKSPEC-0109.R3).
    pub fn get(&self) -> T {
        let value = self.settings.value(self.key);
        let held = value.and_then(|v| (self.from_value)(&v));
        held.unwrap_or_else(self.default)
    }

    pub fn set(&self, value: &T) -> Reply {
        self.settings.set(&[(self.key, (self.to_value)(value))])
    }

    pub fn reset(&self) -> Reply {
        self.settings.reset(&[self.key])
    }

    pub fn transient(&self, value: &T) -> Result<(), Error> {
        let change = [(self.key, (self.to_value)(value))];
        self.settings.transient(&change)
    }

    /// Calls `callback` with the new value and the origin of each change. A
    /// value that the type cannot hold is reported as the default, which
    /// `get` returns for it too (MIKSPEC-0109.R15); the cache keeps the value
    /// that the service reported.
    pub fn on_change(&self, mut callback: impl FnMut(T, Origin) + Send + 'static) -> Subscription
    where
        T: 'static,
    {
        let (from, default) = (self.from_value, self.default);
        self.settings.on_change(self.key, move |value, origin| {
            callback(from(value).unwrap_or_else(default), origin);
        })
    }
}

/// Changes of several keys that are sent as one `Set`, so that they apply
/// all or nothing (MIKSPEC-0109.R6).
pub struct Batch<'a> {
    settings: &'a Settings,
    changes: Vec<(&'static str, Value)>,
}

impl<'a> Batch<'a> {
    pub fn new(settings: &'a Settings) -> Batch<'a> {
        Batch {
            settings,
            changes: Vec::new(),
        }
    }

    pub fn set<K: Key>(mut self, value: &K::Value) -> Batch<'a> {
        self.changes.push((K::KEY, K::to_value(value)));
        self
    }

    pub fn send(self) -> Reply {
        self.settings.set(&self.changes)
    }
}

impl Settings {
    /// The key `K` of this handle.
    pub fn setting<K: Key>(&self) -> Setting<K::Value> {
        Setting::new::<K>(self)
    }

    /// Changes of several keys, to send as one `Set`.
    pub fn batch(&self) -> Batch<'_> {
        Batch::new(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const YAML: &str = "version: 1
owner: app.test
settings:
  - {key: size, type: int, default: 10, min: 0, max: 100}
  - {key: theme, type: enum, default: light, options: {light: Light, dark: Dark}}
";

    struct Size;

    impl Key for Size {
        const KEY: &'static str = "size";
        type Value = i64;

        fn default() -> i64 {
            10
        }

        fn to_value(value: &i64) -> Value {
            Value::Int(*value)
        }

        fn from_value(value: &Value) -> Option<i64> {
            match value {
                Value::Int(i) => Some(*i),
                _ => None,
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Mode {
        Light,
        Dark,
    }

    struct Theme;

    impl Key for Theme {
        const KEY: &'static str = "theme";
        type Value = Mode;

        fn default() -> Mode {
            Mode::Light
        }

        fn to_value(value: &Mode) -> Value {
            Value::Text(
                match value {
                    Mode::Light => "light",
                    Mode::Dark => "dark",
                }
                .into(),
            )
        }

        fn from_value(value: &Value) -> Option<Mode> {
            match value {
                Value::Text(t) if t == "light" => Some(Mode::Light),
                Value::Text(t) if t == "dark" => Some(Mode::Dark),
                _ => None,
            }
        }
    }

    fn done(reply: Reply) -> Result<(), Error> {
        reply.wait_timeout(Duration::from_secs(1))
    }

    #[test]
    fn a_typed_key_reads_changes_and_resets_with_its_type() {
        let memory = Memory::new("app.test", YAML).unwrap();
        let settings = memory.handle();
        let size = settings.setting::<Size>();
        assert_eq!(size.get(), 10);

        assert_eq!(done(size.set(&40)), Ok(()));
        assert_eq!(size.get(), 40);
        assert_eq!(done(size.set(&500)), Err(Error::InvalidValue));
        assert_eq!(done(size.reset()), Ok(()));
        assert_eq!(size.get(), 10);
    }

    #[test]
    fn a_listener_gets_the_typed_value_and_the_origin() {
        let memory = Memory::new("app.test", YAML).unwrap();
        let (one, two) = (memory.handle(), memory.handle());
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        let _subscription = two
            .setting::<Theme>()
            .on_change(move |mode, origin| seen.lock().unwrap().push((mode, origin)));

        done(one.setting::<Theme>().set(&Mode::Dark)).unwrap();
        assert_eq!(*log.lock().unwrap(), [(Mode::Dark, Origin::Other)]);
        assert_eq!(two.setting::<Theme>().get(), Mode::Dark);
    }

    #[test]
    fn a_listener_gets_the_default_for_a_value_the_type_cannot_hold() {
        struct Wrong;

        impl Key for Wrong {
            const KEY: &'static str = "theme";
            type Value = i64;

            fn default() -> i64 {
                -1
            }

            fn to_value(value: &i64) -> Value {
                Value::Int(*value)
            }

            fn from_value(value: &Value) -> Option<i64> {
                match value {
                    Value::Int(i) => Some(*i),
                    _ => None,
                }
            }
        }

        let memory = Memory::new("app.test", YAML).unwrap();
        let (one, two) = (memory.handle(), memory.handle());
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        let wrong = two.setting::<Wrong>();
        let _subscription = wrong.on_change(move |value, _| seen.lock().unwrap().push(value));

        done(one.setting::<Theme>().set(&Mode::Dark)).unwrap();
        assert_eq!(*log.lock().unwrap(), [-1]);
        assert_eq!(wrong.get(), -1);
        assert_eq!(two.value("theme"), Some(Value::Text("dark".into())));
    }

    #[test]
    fn a_batch_is_one_set_that_applies_all_or_nothing() {
        let memory = Memory::new("app.test", YAML).unwrap();
        let settings = memory.handle();

        let sent = settings
            .batch()
            .set::<Size>(&20)
            .set::<Theme>(&Mode::Dark)
            .send();
        assert_eq!(done(sent), Ok(()));
        assert_eq!(
            (
                settings.setting::<Size>().get(),
                settings.setting::<Theme>().get()
            ),
            (20, Mode::Dark)
        );

        let sent = settings.batch().set::<Size>(&30).set::<Size>(&500).send();
        assert_eq!(done(sent), Err(Error::InvalidValue));
        assert_eq!(settings.setting::<Size>().get(), 20);
    }

    #[test]
    fn a_value_of_another_type_falls_back_to_the_default() {
        struct Wrong;

        impl Key for Wrong {
            const KEY: &'static str = "theme";
            type Value = i64;

            fn default() -> i64 {
                -1
            }

            fn to_value(value: &i64) -> Value {
                Value::Int(*value)
            }

            fn from_value(value: &Value) -> Option<i64> {
                match value {
                    Value::Int(i) => Some(*i),
                    _ => None,
                }
            }
        }

        let memory = Memory::new("app.test", YAML).unwrap();
        assert_eq!(memory.handle().setting::<Wrong>().get(), -1);
    }
}
