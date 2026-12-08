//! What the schema of the app says without the service (MIKSPEC-0109.R3,
//! MIKSPEC-0109.R4): which keys exist, their defaults, and what values
//! they take.

use crate::error::{Error, Value};
use mikros_schema::{Definition, Problem, Source};
use std::collections::BTreeMap;
use std::path::Path;

/// The most bytes of a text for a key that no schema declares
/// (MIKSPEC-0108.R15).
const TEXT_MAX: usize = 1024;

/// The settings of the app's schema, by key relative to its app ID.
#[derive(Clone, Debug, Default)]
pub struct Defaults {
    /// The declared settings, without those that their owner keeps
    /// (MIKSPEC-0109.R3). None when the app has no schema.
    declared: Option<BTreeMap<String, Definition>>,
}

impl Defaults {
    /// The defaults of an app that has no schema, which declares no key.
    pub fn none() -> Defaults {
        Defaults { declared: None }
    }

    /// The defaults that the text of a `settings.yaml` of `app_id` gives.
    /// A schema of a package that is not of the kind system is third-party
    /// (MIKSPEC-0107.R1), which `first_party` says it is not.
    pub fn from_yaml(
        app_id: &str,
        text: &str,
        first_party: bool,
    ) -> Result<Defaults, Vec<Problem>> {
        let source = Source {
            owner: app_id,
            first_party,
            registered_version: None,
            pages: None,
        };
        let parsed = mikros_schema::parse(text.as_bytes(), &source);
        let Some(schema) = parsed.schema else {
            return Err(parsed.problems);
        };

        let prefix = format!("{app_id}/");
        let declared = schema
            .settings
            .into_iter()
            .filter(|s| !s.def.owner_backed)
            .filter_map(|s| {
                let key = s.def.key.strip_prefix(&prefix)?.to_string();
                Some((key, s.def))
            })
            .collect();
        Ok(Defaults {
            declared: Some(declared),
        })
    }

    /// The defaults of the file `/apps/<id>/package/settings.yaml` below
    /// `root`, which is `/` in a process, and not of the file in the data
    /// folder, which the app can change (MIKSPEC-0109.R4). A file that is
    /// missing or not valid leaves every key undeclared.
    pub fn read_package(root: &Path, app_id: &str, first_party: bool) -> Defaults {
        let path = root
            .join("apps")
            .join(app_id)
            .join("package")
            .join("settings.yaml");

        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| Defaults::from_yaml(app_id, &text, first_party).ok())
            .unwrap_or_default()
    }

    /// Whether the schema declares `key`.
    pub fn is_declared(&self, key: &str) -> bool {
        self.declared.as_ref().is_some_and(|d| d.contains_key(key))
    }

    /// Whether the app has a schema at all.
    pub fn has_schema(&self) -> bool {
        self.declared.is_some()
    }

    /// The default of `key`, when the schema declares it.
    pub fn default(&self, key: &str) -> Option<&Value> {
        self.declared.as_ref()?.get(key).map(|d| &d.default)
    }

    /// The declared keys, in order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.declared
            .iter()
            .flat_map(|d| d.keys().map(String::as_str))
    }

    /// Whether `value` is a valid value of `key`: of the type and in the
    /// bounds that the schema gives, or for an app without a schema a text
    /// (MIKSPEC-0109.R6).
    pub fn check(&self, key: &str, value: &Value) -> Result<(), Error> {
        match &self.declared {
            Some(declared) => {
                let def = declared.get(key).ok_or(Error::UnknownKey)?;
                def.check(value).map_err(|_| Error::InvalidValue)
            }
            None => match value {
                Value::Text(text) if text.len() <= TEXT_MAX => Ok(()),
                _ => Err(Error::InvalidValue),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const YAML: &str = "version: 1
owner: app.test
settings:
  - {place: p/s, key: size, type: int, default: 10, min: 0, max: 100}
  - {place: p/s, key: theme, type: enum, default: light, options: {light: Light, dark: Dark}}
  - {place: p/s, key: view/zoom, type: number, default: 1.5, min: 0.5, max: 4}
  - {place: p/s, key: backed, type: bool, default: true, owner_method: {protocol: p, get: g, set: s, permission: a.b.c}}
";

    fn defaults() -> Defaults {
        Defaults::from_yaml("app.test", YAML, true).unwrap()
    }

    #[test]
    fn knows_the_keys_and_defaults_of_the_schema() {
        let d = defaults();
        assert!(d.has_schema());
        assert_eq!(d.default("size"), Some(&Value::Int(10)));
        assert_eq!(d.default("theme"), Some(&Value::Text("light".into())));
        assert_eq!(d.default("view/zoom"), Some(&Value::Number(1.5)));
        assert_eq!(d.keys().collect::<Vec<_>>(), ["size", "theme", "view/zoom"]);
    }

    #[test]
    fn leaves_out_the_keys_that_the_owner_keeps_and_the_undeclared() {
        let d = defaults();
        assert!(!d.is_declared("backed"));
        assert_eq!(d.default("backed"), None);
        assert_eq!(d.default("nothing"), None);
        assert_eq!(
            d.check("backed", &Value::Bool(true)),
            Err(Error::UnknownKey)
        );
    }

    #[test]
    fn checks_values_against_the_schema() {
        let d = defaults();
        assert_eq!(d.check("size", &Value::Int(50)), Ok(()));
        assert_eq!(d.check("size", &Value::Int(500)), Err(Error::InvalidValue));
        assert_eq!(
            d.check("size", &Value::Text("x".into())),
            Err(Error::InvalidValue)
        );
        assert_eq!(d.check("theme", &Value::Text("dark".into())), Ok(()));
        assert_eq!(
            d.check("theme", &Value::Text("blue".into())),
            Err(Error::InvalidValue)
        );
        assert_eq!(d.check("none", &Value::Int(1)), Err(Error::UnknownKey));
    }

    #[test]
    fn an_app_without_a_schema_declares_no_key_and_takes_text() {
        let d = Defaults::none();
        assert!(!d.has_schema() && !d.is_declared("a") && d.default("a").is_none());
        assert_eq!(d.check("a", &Value::Text("x".into())), Ok(()));
        assert_eq!(d.check("a", &Value::Int(1)), Err(Error::InvalidValue));
        let long = Value::Text("x".repeat(1025));
        assert_eq!(d.check("a", &long), Err(Error::InvalidValue));
    }

    #[test]
    fn a_schema_that_is_not_valid_gives_its_problems() {
        let bad = "version: 1\nowner: app.test\nsettings:\n  - {key: a, type: int, default: 500, max: 10}\n";
        let problems = Defaults::from_yaml("app.test", bad, true).unwrap_err();
        assert_eq!(problems[0].code.name(), "default_out_of_range");
    }

    #[test]
    fn a_third_party_schema_has_no_system_keys() {
        let system = "version: 1\nowner: app.test\nsettings:\n  - {place: p/s, key: a, type: int, default: 1, scope: system}\n";
        assert!(Defaults::from_yaml("app.test", system, true).is_ok());
        assert!(Defaults::from_yaml("app.test", system, false).is_err());
    }

    #[test]
    fn reads_the_file_of_the_package_and_not_the_data_folder() {
        let root = std::env::temp_dir().join(format!("settings-defaults-{}", std::process::id()));
        let package = root.join("apps/app.test/package");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("settings.yaml"), YAML).unwrap();
        // The data folder's file, which the app can change, is not read.
        std::fs::write(root.join("apps/app.test/settings.yaml"), "not: [valid").unwrap();

        let d = Defaults::read_package(&root, "app.test", true);
        assert_eq!(d.default("size"), Some(&Value::Int(10)));
        assert!(!Defaults::read_package(&root, "app.other", true).has_schema());

        // A file that is not valid leaves every key undeclared.
        std::fs::write(package.join("settings.yaml"), "not: [valid").unwrap();
        assert!(!Defaults::read_package(&root, "app.test", true).has_schema());
        let _ = std::fs::remove_dir_all(&root);
    }
}
