//! The schemas of the owners (MIKSPEC-0108.R3, MIKSPEC-0108.R26,
//! MIKSPEC-0108.R18, MIKSPEC-0108.R28): the ones that the system image
//! declares, and the ones that the registry registers.

use super::{ALL_USERS, CatalogLimit, Declared, Engine, Error, Registered, WriteError};
use crate::store::{Registered as Stored, SchemaFile, Store};
use mikros_schema::{Against, Parsed, Schema, Source};

/// A schema, its kept translations and its text, as a registration makes them.
type Candidate = (Schema, Vec<(String, Vec<u8>)>, Vec<u8>);

/// The name of the file of a package that declares its settings.
const SCHEMA_FILE: &str = "settings.yaml";
/// The folder of the translation files of a package, in front of the
/// language tag and `.yaml`.
const L10N_FOLDER: &str = "l10n/";
/// The most files of a registration (MIKSPEC-0108.R26).
const FILES_MAX: usize = 64;
/// The longest language tag, which `GetL10n` takes (MIKSPEC-0108.R12).
const TAG_MAX: usize = 16;
/// The owner of the Settings app, whose translation holds the strings of
/// the root pages and their sections too (MIKSPEC-0108.R12).
const SETTINGS_APP: &str = "system.mikros.settings";

impl Engine {
    /// The version of the catalog, which is greater after every start and
    /// every change of the schemas (MIKSPEC-0108.R28).
    #[allow(dead_code)]
    pub fn catalog_version(&self) -> u64 {
        self.catalog_version
    }

    /// Takes the version of the catalog for a start: the one that the file
    /// held plus one, or `without_file` when the file was missing or its
    /// checksum failed, and writes it to the file (MIKSPEC-0108.R29). When
    /// the file cannot be written the version in use is `random`, a number
    /// that a restart that starts from the file as it was does not give
    /// again, the file is not current until a change that grows the version
    /// writes it, and the error is for the caller to log, as a start does not
    /// fail. The generation is written with the version in use.
    pub fn start_catalog(
        &mut self,
        previous: Option<u64>,
        without_file: u64,
        random: u64,
    ) -> Result<(), Error> {
        let version = previous.map_or(without_file, |version| version.saturating_add(1));
        let file = self.write_catalog_version(version);
        let version = if file.is_ok() { version } else { random };
        self.catalog_version = version;
        self.version_in_file = file.is_ok();

        let mut next = self.store.clone();
        next.catalog_version = version;
        let generation = self.commit(next);
        file.and(generation)
    }

    /// Makes the version of the catalog greater, as a start does.
    #[cfg(test)]
    pub fn bump_catalog(&mut self) -> Result<(), Error> {
        self.start_catalog(Some(self.catalog_version), 0, 0)
    }

    /// Whether the file of the version holds the version in use, which
    /// `GetCatalog` needs to reply without a catalog for the current version
    /// (MIKSPEC-0108.R29).
    pub fn catalog_file_current(&self) -> bool {
        self.version_in_file
    }

    /// Writes `version` to the file of the version of the catalog and
    /// makes it the version, as the generation of a change that grows it is
    /// written only after it, and fails as a generation does when it cannot
    /// (MIKSPEC-0108.R28). A version that was written is not used again.
    fn write_catalog_version(&mut self, version: u64) -> Result<(), Error> {
        match self.persist.write_version(version) {
            Ok(()) => {
                self.catalog_version = version;
                self.version_in_file = true;
                Ok(())
            }
            Err(WriteError::NoSpace) => Err(Error::NoSpace),
            Err(WriteError::Unavailable) => Err(Error::Unavailable),
        }
    }

    /// Reads the schema file `bytes` of `owner` and logs what is wrong with
    /// it (MIKSPEC-0107.R17, MIKSPEC-0108.R17). `version` is the one of the
    /// schema that it replaces.
    fn read(
        &mut self,
        owner: &str,
        first_party: bool,
        version: Option<u64>,
        bytes: &[u8],
    ) -> Option<Schema> {
        let source = Source {
            owner,
            first_party,
            registered_version: version,
            pages: self.pages.as_deref(),
        };
        let Parsed { schema, problems } = mikros_schema::parse(bytes, &source);

        for p in &problems {
            let key = p
                .key
                .as_deref()
                .map_or(String::new(), |k| format!(" key {k}"));
            let level = if p.warning { "warning" } else { "error" };
            self.log.push(format!(
                "schema of {owner}: {level} {} at line {}{key}",
                p.code.name(),
                p.line
            ));
        }
        schema.filter(|_| !problems.iter().any(|p| !p.warning))
    }

    /// The settings of a schema, by full key.
    fn declared(schema: &Schema) -> Declared {
        schema
            .settings
            .iter()
            .map(|s| (s.def.key.clone(), s.def.clone()))
            .collect()
    }

    /// The version of the schema of `owner` for `user` that is installed.
    fn version_of(&self, owner: &str, user: u32) -> Option<u64> {
        let list = self.schemas.get(owner)?;
        list.iter().find(|r| r.user == user).and_then(|r| r.version)
    }

    /// Takes a schema file of the system image, which is of `owner` for
    /// every user (MIKSPEC-0107.R1). A file that is not valid is ignored.
    pub fn load_system(&mut self, owner: &str, bytes: &[u8]) {
        if let Some(schema) = self.read(owner, true, None, bytes) {
            let declared = Engine::declared(&schema);
            let version = schema.schema_version;
            let text = bytes.to_vec();
            self.install(owner, ALL_USERS, declared, version, text, Some(schema));
            if let Some(list) = self.schemas.get_mut(owner) {
                list.iter_mut().for_each(|r| r.first_party = true);
            }
        }
    }

    /// Takes the translation file of the language `tag` of the system
    /// image, which holds the strings of the first-party owners. A file
    /// that is not valid is ignored and logged (MIKSPEC-0107.R17).
    pub fn load_system_l10n(&mut self, tag: &str, bytes: &[u8]) {
        if tag.is_empty() || tag.len() > TAG_MAX {
            self.log
                .push(format!("l10n {tag} of the system: ignored, not a tag"));
            return;
        }
        let problems = mikros_schema::check_l10n(bytes, "", None);
        for p in &problems {
            let level = if p.warning { "warning" } else { "error" };
            let (code, line) = (p.code.name(), p.line);
            self.log.push(format!(
                "l10n {tag} of the system: {level} {code} at line {line}"
            ));
        }
        if !problems.iter().any(|p| !p.warning) {
            self.system_l10n.insert(tag.to_owned(), bytes.to_vec());
        }
    }

    /// Takes the pages of `pages.yaml`, which the `place` of the first-party
    /// schemas names and whose ids belong to the Settings app in a
    /// translation file. None when the file is missing or has an error
    /// (MIKSPEC-0107.R20). They are taken before the schemas of the system
    /// image are.
    pub fn set_pages(&mut self, pages: Option<Vec<mikros_schema::Page>>) {
        self.pages = pages;
    }

    /// The translation file of the language `tag` with the strings of the
    /// ids of `owner` that applies to `user`, which has no strings when the
    /// file holds none of the owner's, or none when there is no file for
    /// the tag (MIKSPEC-0108.R22).
    pub fn l10n(&self, user: u32, owner: &str, tag: &str) -> Option<Vec<u8>> {
        let settings = owner == SETTINGS_APP;
        let record = self.schemas.get(owner).and_then(|list| {
            let own = list.iter().find(|r| r.user == user);
            own.or_else(|| list.iter().find(|r| r.user == ALL_USERS))
        });
        let first_party = settings || record.is_some_and(|r| r.first_party);
        if record.is_none() && !settings {
            return None;
        }

        let source = match first_party {
            true => self.system_l10n.get(tag)?,
            false => {
                let (_, text) = record?.translations.iter().find(|(t, _)| t == tag)?;
                text
            }
        };
        let root = settings
            .then(|| self.pages.as_deref().map(mikros_schema::page_ids))
            .flatten();
        let keep = |id: &str| {
            mikros_schema::is_id_of(owner, id)
                || root.as_ref().is_some_and(|ids| ids.iter().any(|i| i == id))
        };
        Some(mikros_schema::select_l10n(source, &keep)?.text)
    }

    /// Takes the schema file of the base copy of the system app `app`, which
    /// is the third-party schema of `app` for every user whatever its
    /// `owner` says, unless a schema for every user is installed already:
    /// one that was registered, or one of the system image
    /// (MIKSPEC-0108.R21). `translations` are its files `l10n/<tag>.yaml`
    /// by tag; one that is not valid is ignored and logged
    /// (MIKSPEC-0107.R17), and the others are kept with the schema. Whether
    /// the schema was taken.
    pub fn load_base(
        &mut self,
        app: &str,
        bytes: &[u8],
        translations: &[(String, Vec<u8>)],
    ) -> bool {
        if self.has_schema_for_all(app) {
            return false;
        }

        let Some(schema) = self.read(app, false, None, bytes) else {
            return false;
        };
        let kept = self.valid_translations(app, &schema, translations);
        let declared = Engine::declared(&schema);
        let version = schema.schema_version;

        self.install(
            app,
            ALL_USERS,
            declared,
            version,
            bytes.to_vec(),
            Some(schema),
        );
        self.set_translations(app, ALL_USERS, kept);
        true
    }

    /// Keeps the `name` and the `icon` of the package manifest with the
    /// schema of `owner` for `user` (MIKSPEC-0107.R21).
    pub fn set_manifest(&mut self, owner: &str, user: u32, name: &str, icon: &str) {
        let list = self.schemas.get_mut(owner);
        if let Some(r) = list.and_then(|l| l.iter_mut().find(|r| r.user == user)) {
            r.name = name.to_owned();
            r.icon = icon.to_owned();
        }
    }

    /// Keeps `translations` with the schema of `owner` for `user`.
    fn set_translations(&mut self, owner: &str, user: u32, translations: Vec<(String, Vec<u8>)>) {
        let list = self.schemas.get_mut(owner);
        if let Some(r) = list.and_then(|l| l.iter_mut().find(|r| r.user == user)) {
            r.translations = translations;
        }
    }

    /// The files of `translations` that are valid translations of
    /// `schema`, which belongs to `owner` and is third-party. What is wrong
    /// with a file is logged, as that of a schema file is.
    fn valid_translations(
        &mut self,
        owner: &str,
        schema: &Schema,
        translations: &[(String, Vec<u8>)],
    ) -> Vec<(String, Vec<u8>)> {
        let mut kept: Vec<(String, Vec<u8>)> = Vec::new();

        for (tag, bytes) in translations {
            let fits = !tag.is_empty() && tag.len() <= TAG_MAX && kept.len() + 1 < FILES_MAX;
            if !fits {
                let what = "ignored, not a tag or too many";
                self.log.push(format!("l10n {tag} of {owner}: {what}"));
                continue;
            }

            if self.translation_is_valid(owner, tag, schema, bytes) {
                kept.push((tag.clone(), bytes.clone()));
            }
        }
        kept
    }

    /// Whether the translation file `bytes` of the language `tag` has no
    /// error, logging every error and warning that it has.
    fn translation_is_valid(
        &mut self,
        owner: &str,
        tag: &str,
        schema: &Schema,
        bytes: &[u8],
    ) -> bool {
        let first_party = false;
        let against = Some(Against {
            schema,
            first_party,
        });
        let problems = mikros_schema::check_l10n(bytes, owner, against);

        for p in &problems {
            let level = if p.warning { "warning" } else { "error" };
            let (code, line) = (p.code.name(), p.line);
            self.log.push(format!(
                "l10n {tag} of {owner}: {level} {code} at line {line}"
            ));
        }
        !problems.iter().any(|p| !p.warning)
    }

    /// Whether a schema of `owner` for every user is installed.
    fn has_schema_for_all(&self, owner: &str) -> bool {
        let list = self.schemas.get(owner);
        list.is_some_and(|list| list.iter().any(|r| r.user == ALL_USERS))
    }

    /// Takes the schemas that were registered, which the store holds, as
    /// the service starts.
    pub fn load_registered(&mut self) {
        let stored: Vec<Stored> = self.store.schemas.clone();
        for registered in stored {
            let file = registered.files.iter().find(|f| f.name == SCHEMA_FILE);
            let Some(file) = file else { continue };
            if let Some(schema) = self.read(&registered.owner, false, None, &file.data) {
                let declared = Engine::declared(&schema);
                let text = file.data.clone();
                let (owner, user) = (&registered.owner, registered.user);
                let kept =
                    self.valid_translations(owner, &schema, &translations_in(&registered.files));
                let version = schema.schema_version;
                self.install(owner, user, declared, version, text, Some(schema));
                self.set_translations(owner, user, kept);
                self.set_manifest(owner, user, &registered.name, &registered.icon);
            }
        }
    }

    /// Registers the schema of `owner` for `user`, which is `ALL_USERS` for
    /// every user (MIKSPEC-0108.R26), as one durable change.
    pub fn register(
        &mut self,
        owner: &str,
        user: u32,
        files: Vec<SchemaFile>,
        name: &str,
        icon: &str,
    ) -> Result<(), Error> {
        if files.len() > FILES_MAX || files.iter().any(|f| f.name.len() > 64) {
            return Err(Error::InvalidValue);
        }
        let file = files
            .iter()
            .find(|f| f.name == SCHEMA_FILE)
            .ok_or(Error::InvalidValue)?;
        let (text, version) = (file.data.clone(), self.version_of(owner, user));
        let schema = self
            .read(owner, false, version, &text)
            .ok_or(Error::InvalidValue)?;

        // A translation file that is not valid refuses the registration as
        // a whole, with a schema file that is not (MIKSPEC-0108.R26).
        let translations = translations_in(&files);
        let kept = self.valid_translations(owner, &schema, &translations);
        if kept.len() != translations.len() {
            return Err(Error::InvalidValue);
        }

        let mut next = self.store.clone();
        next.schemas
            .retain(|r| !(r.owner == owner && r.user == user));
        next.schemas.push(Stored {
            owner: owner.to_string(),
            user,
            files,
            name: name.to_owned(),
            icon: icon.to_owned(),
        });
        // The catalog holds the schemas for every user only
        // (MIKSPEC-0108.R28).
        let version = match user {
            ALL_USERS => self.catalog_version + 1,
            _ if per_user_fits(&next.schemas, user) => self.catalog_version,
            _ => return Err(Error::InvalidValue),
        };
        next.catalog_version = version;
        migrate(&mut next, &schema);

        if !self.catalog_fits(
            owner,
            user,
            (schema.clone(), kept.clone(), text.clone()),
            version,
        ) {
            return Err(Error::InvalidValue);
        }

        // The version is written before the generation, and before any
        // client can be told of it.
        if user == ALL_USERS {
            self.write_catalog_version(version)?;
        }
        self.commit(next)?;
        let declared = Engine::declared(&schema);
        let version = schema.schema_version;
        self.install(owner, user, declared, version, text, Some(schema));
        self.set_translations(owner, user, kept);
        self.set_manifest(owner, user, name, icon);
        Ok(())
    }

    /// Takes the test of whether a catalog is within its bounds, which a
    /// registration has to meet (MIKSPEC-0108.R26).
    pub fn set_catalog_limit(&mut self, limit: CatalogLimit) {
        self.limit = Some(limit);
    }

    /// Whether the catalog that has the schema of `candidate` for `owner`
    /// and `user` in place of the one that is installed, with the version
    /// `version`, is within its bounds. Nothing is kept of the candidate.
    fn catalog_fits(&mut self, owner: &str, user: u32, candidate: Candidate, version: u64) -> bool {
        let Some(limit) = self.limit.take() else {
            return true;
        };
        let before = self.schemas.get(owner).cloned();
        let (schema, kept, text) = candidate;
        let (declared, schema_version) = (Engine::declared(&schema), schema.schema_version);
        self.install(owner, user, declared, schema_version, text, Some(schema));
        self.set_translations(owner, user, kept);
        let fits = limit(&self.catalog_at(version));

        match before {
            Some(list) => self.schemas.insert(owner.to_owned(), list),
            None => self.schemas.remove(owner),
        };
        self.limit = Some(limit);
        fits
    }

    /// Whether the schema that applies to `user` for `owner` changed when the
    /// schema of `owner` for `changed` was registered or removed: for one
    /// user it is that user, and for every user it is each user that has no
    /// schema of its own for the owner (MIKSPEC-0108.R27).
    pub fn applying_changed(&self, owner: &str, changed: u32, user: u32) -> bool {
        if changed != ALL_USERS {
            return user == changed;
        }
        let own = |list: &Vec<Registered>| list.iter().any(|r| r.user == user);
        !self.schemas.get(owner).is_some_and(own)
    }

    /// Removes the schema of `owner` for `user`, and unless `keep_values`
    /// the values of that app for every user, or for `user`
    /// (MIKSPEC-0108.R26, MIKSPEC-0108.R18).
    pub fn unregister(&mut self, owner: &str, user: u32, keep_values: bool) -> Result<(), Error> {
        let mut next = self.store.clone();
        next.schemas
            .retain(|r| !(r.owner == owner && r.user == user));
        let version = self.catalog_version + u64::from(user == ALL_USERS);
        next.catalog_version = version;

        if !keep_values {
            let own = format!("{owner}/");
            for (id, values) in next.users.iter_mut() {
                if user == ALL_USERS || *id == user {
                    values.retain(|key, _| !key.starts_with(&own));
                }
            }
        }

        if user == ALL_USERS {
            self.write_catalog_version(version)?;
        }
        self.commit(next)?;
        if let Some(list) = self.schemas.get_mut(owner) {
            list.retain(|r: &Registered| r.user != user);
        }
        Ok(())
    }

    /// Deletes every value of `user` and every schema that was registered
    /// for `user` (MIKSPEC-0108.R18, MIKSPEC-0108.R26). The schemas for
    /// every user stay, and the version of the catalog does not change, as
    /// a schema for one user is not in it.
    pub fn user_removed(&mut self, user: u32) -> Result<(), Error> {
        // The ID that stands for every user is no user, and nothing changes
        // (MIKSPEC-0108.R26).
        if user == ALL_USERS {
            return Err(Error::InvalidValue);
        }
        let mut next = self.store.clone();
        next.users.remove(&user);
        next.schemas.retain(|r| r.user != user);
        self.commit(next)?;
        self.transient.retain(|(id, _), _| *id != user);

        for list in self.schemas.values_mut() {
            list.retain(|r: &Registered| r.user != user);
        }
        self.schemas.retain(|_, list| !list.is_empty());
        Ok(())
    }
}

/// The most owners that have a schema registered for one user, and the most
/// bytes of the files of those schemas (MIKSPEC-0108.R26).
const OWNERS_PER_USER: usize = 512;
const BYTES_PER_USER: usize = 16 << 20;

/// Whether the schemas registered for `user` among `schemas` keep the bounds
/// for one user.
fn per_user_fits(schemas: &[Stored], user: u32) -> bool {
    let own = || schemas.iter().filter(|r| r.user == user);
    let bytes: usize = own().flat_map(|r| &r.files).map(|f| f.data.len()).sum();
    own().count() <= OWNERS_PER_USER && bytes <= BYTES_PER_USER
}

/// The files `l10n/<tag>.yaml` among `files`, as pairs of the tag and the
/// bytes.
fn translations_in(files: &[SchemaFile]) -> Vec<(String, Vec<u8>)> {
    files
        .iter()
        .filter_map(|f| {
            let tag = f.name.strip_prefix(L10N_FOLDER)?.strip_suffix(".yaml")?;
            Some((tag.to_owned(), f.data.clone()))
        })
        .collect()
}

/// Moves the values that are under the old key of a setting to its new
/// key, in every layer; where a layer has a value under both, the new
/// one stays (MIKSPEC-0107.R12).
fn migrate(store: &mut Store, schema: &Schema) {
    let renames: Vec<(String, String)> = schema
        .settings
        .iter()
        .filter_map(|s| {
            let old = s.renamed_from.as_ref()?;
            Some((old.as_str().to_string(), s.def.key.clone()))
        })
        .collect();
    if renames.is_empty() {
        return;
    }

    let mut layers = vec![&mut store.defaults, &mut store.system];
    layers.extend(store.users.values_mut());
    for layer in layers {
        for (old, new) in &renames {
            if let Some(value) = layer.remove(old) {
                layer.entry(new.clone()).or_insert(value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::support::*;
    use super::*;
    use crate::engine::Source as Layer;
    use crate::engine::WriteError;
    use mikros_schema::Value;

    fn files(version: u32, settings: &str) -> Vec<SchemaFile> {
        let text =
            format!("version: 1\nowner: app.a\nschema_version: {version}\nsettings:\n{settings}");
        vec![SchemaFile {
            name: "settings.yaml".into(),
            data: text.into_bytes(),
        }]
    }

    const SIZE: &str = "  - {key: size, type: int, default: 10, min: 0, max: 100}\n";

    fn fresh() -> (Engine, Fake) {
        let fake = Fake::default();
        let engine = Engine::new(Store::default(), Box::new(fake.clone()));
        (engine, fake)
    }

    #[test]
    fn a_registered_schema_gives_the_keys_of_its_app() {
        let (mut engine, fake) = fresh();
        let c = client(1, "app.a");
        assert!(engine.get(&c, "size").is_err());

        engine
            .register("app.a", ALL_USERS, files(1, SIZE), "", "")
            .unwrap();
        assert_eq!(fake.written.borrow().len(), 1);
        assert_eq!(fake.written.borrow()[0].catalog_version, 1);
        assert_eq!(fake.written.borrow()[0].schemas[0].owner, "app.a");

        let entry = engine.get(&c, "size").unwrap();
        assert_eq!(entry.value, Value::Int(10));
        assert_eq!(entry.source, Layer::Default);
        assert!(engine.set(&c, &[("size".into(), Value::Int(500))]).is_err());
    }

    fn base_text(owner: &str) -> Vec<u8> {
        format!("version: 1\nowner: {owner}\nsettings:\n{SIZE}").into_bytes()
    }

    #[test]
    fn a_base_copy_is_a_third_party_schema_for_every_user() {
        let (mut engine, fake) = fresh();
        assert!(engine.load_base("app.a", &base_text("app.a"), &[]));
        assert!(fake.written.borrow().is_empty());

        let entry = engine.get(&client(1, "app.a"), "size").unwrap();
        assert_eq!(entry.value, Value::Int(10));
        assert_eq!(
            engine.get(&client(2, "app.a"), "size").unwrap().value,
            Value::Int(10)
        );

        let system = "  - {key: size, type: int, default: 1, scope: system}\n";
        let text = format!("version: 1\nowner: app.b\nsettings:\n{system}").into_bytes();
        assert!(!engine.load_base("app.b", &text, &[]));
        assert!(
            engine
                .take_log()
                .iter()
                .any(|l| l.contains("third_party_scope_not_allowed"))
        );
    }

    #[test]
    fn a_base_copy_is_not_read_when_a_schema_for_every_user_is_there() {
        let (mut engine, _) = fresh();
        engine
            .register("app.a", ALL_USERS, files(1, SIZE), "", "")
            .unwrap();
        assert!(!engine.load_base("app.a", &base_text("app.a"), &[]));

        let placed = "version: 1\nowner: app.s\nsettings:\n  - {key: size, type: int, default: 10, place: p/s}\n";
        engine.load_system("app.s", placed.as_bytes());
        assert!(engine.get(&client(1, "app.s"), "size").is_ok());
        assert!(!engine.load_base("app.s", &base_text("app.s"), &[]));
    }

    #[test]
    fn a_base_copy_applies_again_when_the_registered_schema_is_removed() {
        let (mut engine, _) = fresh();
        engine
            .register("app.a", ALL_USERS, files(1, SIZE), "", "")
            .unwrap();
        engine.unregister("app.a", ALL_USERS, true).unwrap();
        assert!(engine.get(&client(1, "app.a"), "size").is_err());

        assert!(engine.load_base("app.a", &base_text("app.a"), &[]));
        assert_eq!(
            engine.get(&client(1, "app.a"), "size").unwrap().value,
            Value::Int(10)
        );
    }

    const GERMAN: &str = "version: 1\nlocale: de\nstrings:\n  app.a/size:\n    label: Groesse\n";

    fn german() -> Vec<(String, Vec<u8>)> {
        vec![("de".to_owned(), GERMAN.as_bytes().to_vec())]
    }

    #[test]
    fn the_translations_of_a_base_copy_belong_to_its_schema() {
        let (mut engine, _) = fresh();
        assert!(engine.load_base("app.a", &base_text("app.a"), &german()));
        let log = engine.take_log();
        assert!(log.is_empty(), "{log:?}");

        assert_eq!(
            engine.translation(1, "app.a", "de"),
            Some(GERMAN.as_bytes())
        );
        assert_eq!(
            engine.translation(2, "app.a", "de"),
            engine.translation(1, "app.a", "de")
        );
        assert_eq!(engine.translation(1, "app.a", "fr"), None);
        assert_eq!(engine.translation(1, "app.b", "de"), None);
    }

    #[test]
    fn a_translation_file_that_is_not_valid_is_ignored_and_logged() {
        let (mut engine, _) = fresh();
        let mut files = german();
        files.push(("fr".to_owned(), b"version: 2\nstrings: 5\n".to_vec()));
        files.push(("it".to_owned(), vec![b'x'; (1 << 20) + 1]));

        // The schema and the valid file still apply.
        assert!(engine.load_base("app.a", &base_text("app.a"), &files));
        assert!(engine.get(&client(1, "app.a"), "size").is_ok());
        assert!(engine.translation(1, "app.a", "de").is_some());
        assert_eq!(engine.translation(1, "app.a", "fr"), None);
        assert_eq!(engine.translation(1, "app.a", "it"), None);

        let log = engine.take_log();
        assert!(
            log.iter()
                .any(|l| l.contains("l10n fr of app.a") && l.contains("invalid_l10n"))
        );
        assert!(
            log.iter()
                .any(|l| l.contains("l10n it of app.a") && l.contains("invalid_l10n"))
        );
        assert!(!log.iter().any(|l| l.contains("l10n de")));
    }

    #[test]
    fn a_translation_of_an_id_that_does_not_exist_is_kept_with_a_warning() {
        let (mut engine, _) = fresh();
        let text = "version: 1\nlocale: de\nstrings:\n  app.a/nothing:\n    label: x\n";
        let files = vec![("de".to_owned(), text.as_bytes().to_vec())];
        assert!(engine.load_base("app.a", &base_text("app.a"), &files));

        assert!(engine.translation(1, "app.a", "de").is_some());
        let log = engine.take_log();
        assert!(
            log.iter()
                .any(|l| l.contains("warning") && l.contains("l10n_unknown_id"))
        );
    }

    #[test]
    fn a_tag_that_is_too_long_and_too_many_files_are_ignored() {
        let (mut engine, _) = fresh();
        let mut files = vec![(
            "a-very-long-language-tag".to_owned(),
            GERMAN.as_bytes().to_vec(),
        )];
        for n in 0..70 {
            files.push((format!("t{n:02}"), GERMAN.as_bytes().to_vec()));
        }
        assert!(engine.load_base("app.a", &base_text("app.a"), &files));

        assert_eq!(
            engine.translation(1, "app.a", "a-very-long-language-tag"),
            None
        );
        assert!(engine.translation(1, "app.a", "t00").is_some());
        // Together with `settings.yaml` there are 64 files at most.
        assert!(engine.translation(1, "app.a", "t62").is_some());
        assert_eq!(engine.translation(1, "app.a", "t63"), None);
    }

    #[test]
    fn the_translations_apply_again_with_the_base_copy_after_the_registered_schema_goes() {
        let (mut engine, _) = fresh();
        assert!(engine.load_base("app.a", &base_text("app.a"), &german()));
        engine
            .register("app.a", ALL_USERS, files(1, SIZE), "", "")
            .unwrap();
        assert_eq!(engine.translation(1, "app.a", "de"), None);

        engine.unregister("app.a", ALL_USERS, true).unwrap();
        assert!(engine.load_base("app.a", &base_text("app.a"), &german()));
        assert!(engine.translation(1, "app.a", "de").is_some());
    }

    fn with_l10n(mut files: Vec<SchemaFile>, name: &str, text: &str) -> Vec<SchemaFile> {
        files.push(SchemaFile {
            name: name.to_owned(),
            data: text.as_bytes().to_vec(),
        });
        files
    }

    #[test]
    fn a_registered_translation_is_kept_with_its_schema() {
        let (mut engine, _) = fresh();
        let files = with_l10n(files(1, SIZE), "l10n/de.yaml", GERMAN);
        engine.register("app.a", ALL_USERS, files, "", "").unwrap();

        assert_eq!(
            engine.translation(1, "app.a", "de"),
            Some(GERMAN.as_bytes())
        );
        assert_eq!(engine.translation(1, "app.a", "fr"), None);
    }

    #[test]
    fn a_translation_that_is_not_valid_refuses_the_registration() {
        let (mut engine, fake) = fresh();
        let bad = with_l10n(files(1, SIZE), "l10n/de.yaml", "version: 2\nstrings: 5\n");
        assert_eq!(
            engine.register("app.a", ALL_USERS, bad, "", ""),
            Err(Error::InvalidValue)
        );

        assert!(fake.written.borrow().is_empty());
        assert!(engine.get(&client(1, "app.a"), "size").is_err());
        let log = engine.take_log();
        assert!(
            log.iter()
                .any(|l| l.contains("l10n de of app.a") && l.contains("invalid_l10n"))
        );
    }

    #[test]
    fn a_translation_with_a_warning_only_is_accepted() {
        let (mut engine, _) = fresh();
        let text = "version: 1\nlocale: de\nstrings:\n  app.a/nothing:\n    label: x\n";
        let files = with_l10n(files(1, SIZE), "l10n/de.yaml", text);

        assert_eq!(engine.register("app.a", ALL_USERS, files, "", ""), Ok(()));
        assert!(engine.translation(1, "app.a", "de").is_some());
    }

    #[test]
    fn a_file_that_is_not_a_translation_is_not_checked_as_one() {
        let (mut engine, _) = fresh();
        let files = with_l10n(files(1, SIZE), "notes.txt", "not yaml: [");
        assert_eq!(engine.register("app.a", ALL_USERS, files, "", ""), Ok(()));
        assert_eq!(engine.translation(1, "app.a", "notes"), None);
    }

    #[test]
    fn the_translations_that_were_registered_come_back_at_the_next_start() {
        let (mut engine, fake) = fresh();
        let files = with_l10n(files(1, SIZE), "l10n/de.yaml", GERMAN);
        engine.register("app.a", ALL_USERS, files, "", "").unwrap();
        let store = fake.written.borrow().last().unwrap().clone();

        let mut restarted = Engine::new(store, Box::new(Fake::default()));
        restarted.load_registered();
        assert_eq!(
            restarted.translation(1, "app.a", "de"),
            Some(GERMAN.as_bytes())
        );
    }

    const MIXED: &str = "version: 1
locale: de
strings:
  app.a/size:
    label: Groesse
  app.b/size:
    label: Anders
  'page:apps/app.a':
    label: Seite
  'page:display':
    label: Anzeige
  'section:display/layout':
    label: Anordnung
  'app:system.mikros.settings':
    label: Einstellungen
";

    fn texts(bytes: Option<Vec<u8>>) -> String {
        String::from_utf8(bytes.expect("a translation")).unwrap()
    }

    #[test]
    fn a_third_party_owner_gets_only_its_own_ids_from_its_file() {
        let (mut engine, _) = fresh();
        let files = with_l10n(files(1, SIZE), "l10n/de.yaml", MIXED);
        engine.register("app.a", ALL_USERS, files, "", "").unwrap();

        let text = texts(engine.l10n(1, "app.a", "de"));
        assert!(text.contains("\"app.a/size\"") && text.contains("\"page:apps/app.a\""));
        assert!(!text.contains("app.b") && !text.contains("page:display"));
        assert_eq!(engine.l10n(1, "app.a", "fr"), None);
        assert_eq!(engine.l10n(1, "app.b", "de"), None);
    }

    #[test]
    fn a_file_without_a_string_of_the_owner_has_no_strings_and_no_file_is_none() {
        let (mut engine, _) = fresh();
        let only_b = "version: 1\nlocale: de\nstrings:\n  app.b/size:\n    label: x\n";
        let files = with_l10n(files(1, SIZE), "l10n/de.yaml", only_b);
        engine.register("app.a", ALL_USERS, files, "", "").unwrap();

        let text = texts(engine.l10n(1, "app.a", "de"));
        assert_eq!(text, "version: 1\nlocale: \"de\"\nstrings: {}\n");
        assert_eq!(engine.l10n(1, "app.a", "fr"), None);
    }

    #[test]
    fn a_first_party_owner_takes_its_strings_from_the_files_of_the_system() {
        let (mut engine, _) = fresh();
        let placed = "version: 1\nowner: app.s\nsettings:\n  - {key: size, type: int, default: 10, place: p/s}\n";
        engine.load_system("app.s", placed.as_bytes());
        let both = MIXED.replace("app.a/size", "app.s/size");
        engine.load_system_l10n("de", both.as_bytes());

        let text = texts(engine.l10n(1, "app.s", "de"));
        assert!(text.contains("\"app.s/size\""));
        assert!(!text.contains("app.b") && !text.contains("Einstellungen"));
        assert_eq!(engine.l10n(1, "app.s", "fr"), None);
    }

    #[test]
    fn the_settings_app_also_gets_the_root_pages_and_their_sections() {
        let (mut engine, _) = fresh();
        engine.load_system_l10n("de", MIXED.as_bytes());
        let pages = "pages:\n  - id: display\n    label: D\n    icon: i\n    order: 0\n    keywords: []\n    sections:\n      - {id: layout, label: L, order: 0}\n";
        engine.set_pages(Some(mikros_schema::check_pages(pages.as_bytes()).pages));

        let text = texts(engine.l10n(1, "system.mikros.settings", "de"));
        assert!(text.contains("\"app:system.mikros.settings\""));
        assert!(text.contains("\"page:display\"") && text.contains("\"section:display/layout\""));
        assert!(!text.contains("app.a/size") && !text.contains("page:apps/app.a"));
    }

    #[test]
    fn a_translation_file_of_the_system_that_is_not_valid_is_ignored_and_logged() {
        let (mut engine, _) = fresh();
        engine.load_system_l10n("de", b"version: 2\nstrings: 5\n");
        engine.load_system_l10n("a-very-long-language-tag", MIXED.as_bytes());

        assert_eq!(engine.l10n(1, "system.mikros.settings", "de"), None);
        let log = engine.take_log();
        assert!(
            log.iter()
                .any(|l| l.contains("l10n de of the system") && l.contains("invalid_l10n"))
        );
        assert!(log.iter().any(|l| l.contains("not a tag")));
    }

    const PAGES: &str = "pages:\n  - {id: p, label: P, icon: i, order: 0, keywords: [], sections: [{id: s, label: S, order: 0}]}\n";

    fn placed(owner: &str, place: &str) -> Vec<u8> {
        format!("version: 1\nowner: {owner}\nsettings:\n  - {{key: size, type: int, default: 10, place: {place}}}\n").into_bytes()
    }

    fn with_pages() -> Engine {
        let (mut engine, _) = fresh();
        engine.set_pages(Some(mikros_schema::check_pages(PAGES.as_bytes()).pages));
        engine
    }

    #[test]
    fn a_first_party_schema_is_placed_on_the_pages_that_were_taken() {
        let mut engine = with_pages();
        engine.load_system("app.s", &placed("app.s", "p/s"));
        assert!(engine.get(&client(1, "app.s"), "size").is_ok());

        engine.load_system("app.t", &placed("app.t", "p/none"));
        assert!(engine.get(&client(1, "app.t"), "size").is_err());
        let log = engine.take_log();
        assert!(
            log.iter().any(|l| l.contains("unknown_page_or_section")),
            "{log:?}"
        );
    }

    #[test]
    fn a_first_party_schema_is_taken_unplaced_while_pages_yaml_is_ignored() {
        let (mut engine, _) = fresh();
        engine.load_system("app.s", &placed("app.s", "no/such"));
        let unplaced =
            "version: 1\nowner: app.u\nsettings:\n  - {key: size, type: int, default: 10}\n";
        engine.load_system("app.u", unplaced.as_bytes());

        assert!(engine.get(&client(1, "app.s"), "size").is_ok());
        assert!(engine.get(&client(1, "app.u"), "size").is_ok());
        assert!(engine.take_log().is_empty());
    }

    #[test]
    fn a_file_that_is_not_valid_registers_nothing() {
        let (mut engine, fake) = fresh();
        let bad = files(
            1,
            "  - {key: size, type: int, default: 500, min: 0, max: 100}\n",
        );
        assert_eq!(
            engine.register("app.a", ALL_USERS, bad, "", ""),
            Err(Error::InvalidValue)
        );
        assert_eq!(
            engine.register("app.a", ALL_USERS, vec![], "", ""),
            Err(Error::InvalidValue)
        );
        assert!(fake.written.borrow().is_empty());

        let log = engine.take_log();
        assert_eq!(log.len(), 1);
        assert!(log[0].contains("default_out_of_range") && log[0].contains("app.a/size"));
    }

    #[test]
    fn a_schema_version_may_not_go_down() {
        let (mut engine, _) = fresh();
        engine
            .register("app.a", ALL_USERS, files(3, SIZE), "", "")
            .unwrap();
        assert_eq!(
            engine.register("app.a", ALL_USERS, files(2, SIZE), "", ""),
            Err(Error::InvalidValue)
        );
        assert!(
            engine
                .register("app.a", ALL_USERS, files(3, SIZE), "", "")
                .is_ok()
        );
        assert!(
            engine
                .register("app.a", ALL_USERS, files(4, SIZE), "", "")
                .is_ok()
        );
    }

    #[test]
    fn a_third_party_schema_has_no_system_scope() {
        let (mut engine, _) = fresh();
        let system = files(1, "  - {key: size, type: int, default: 1, scope: system}\n");
        assert_eq!(
            engine.register("app.a", ALL_USERS, system, "", ""),
            Err(Error::InvalidValue)
        );
    }

    #[test]
    fn a_failed_write_keeps_the_schemas() {
        let (mut engine, fake) = fresh();
        engine
            .register("app.a", ALL_USERS, files(1, SIZE), "", "")
            .unwrap();
        fake.fail.set(Some(WriteError::NoSpace));
        let two = format!("{SIZE}  - {{key: other, type: bool, default: true}}\n");
        assert_eq!(
            engine.register("app.a", ALL_USERS, files(2, &two), "", ""),
            Err(Error::NoSpace)
        );
        assert_eq!(
            engine.get(&client(1, "app.a"), "other"),
            Err(Error::UnknownKey)
        );
        // The version was written before the generation failed, so it is
        // not used again.
        assert_eq!(engine.catalog_version(), 2);
    }

    #[test]
    fn unregistering_removes_the_schema_and_the_values_unless_kept() {
        let (mut engine, _) = fresh();
        engine
            .register("app.a", ALL_USERS, files(1, SIZE), "", "")
            .unwrap();
        let (one, two) = (client(1, "app.a"), client(2, "app.a"));
        engine
            .set(&one, &[("size".into(), Value::Int(30))])
            .unwrap();
        engine
            .set(&two, &[("size".into(), Value::Int(40))])
            .unwrap();

        engine.unregister("app.a", ALL_USERS, true).unwrap();
        assert_eq!(engine.get(&one, "size"), Err(Error::UnknownKey));

        // The values were kept, so a registration finds them again.
        engine
            .register("app.a", ALL_USERS, files(1, SIZE), "", "")
            .unwrap();
        assert_eq!(engine.get(&one, "size").unwrap().value, Value::Int(30));

        engine.unregister("app.a", ALL_USERS, false).unwrap();
        engine
            .register("app.a", ALL_USERS, files(1, SIZE), "", "")
            .unwrap();
        assert_eq!(engine.get(&one, "size").unwrap().source, Layer::Default);
        assert_eq!(engine.get(&two, "size").unwrap().source, Layer::Default);
    }

    #[test]
    fn unregistering_for_one_user_leaves_the_others() {
        let (mut engine, _) = fresh();
        engine.register("app.a", 1, files(1, SIZE), "", "").unwrap();
        engine.register("app.a", 2, files(1, SIZE), "", "").unwrap();
        let (one, two) = (client(1, "app.a"), client(2, "app.a"));
        engine
            .set(&one, &[("size".into(), Value::Int(30))])
            .unwrap();
        engine
            .set(&two, &[("size".into(), Value::Int(40))])
            .unwrap();

        engine.unregister("app.a", 1, false).unwrap();
        assert_eq!(engine.get(&one, "size"), Err(Error::UnknownKey));
        assert_eq!(engine.get(&two, "size").unwrap().value, Value::Int(40));
    }

    #[test]
    fn a_removed_user_has_no_values_left() {
        let (mut engine, fake) = fresh();
        engine
            .register("app.a", ALL_USERS, files(1, SIZE), "", "")
            .unwrap();
        let (one, two) = (client(1, "app.a"), client(2, "app.a"));
        engine
            .set(&one, &[("size".into(), Value::Int(30))])
            .unwrap();
        engine
            .set(&two, &[("size".into(), Value::Int(40))])
            .unwrap();

        engine.user_removed(1).unwrap();
        assert_eq!(engine.get(&one, "size").unwrap().source, Layer::Default);
        assert_eq!(engine.get(&two, "size").unwrap().value, Value::Int(40));
        assert!(!fake.written.borrow().last().unwrap().users.contains_key(&1));
    }

    #[test]
    fn a_renamed_key_keeps_its_value_and_the_new_key_wins() {
        let (mut engine, fake) = fresh();
        engine
            .register(
                "app.a",
                ALL_USERS,
                files(1, "  - {key: old, type: int, default: 1}\n"),
                "",
                "",
            )
            .unwrap();
        let c = client(1, "app.a");
        engine.set(&c, &[("old".into(), Value::Int(7))]).unwrap();

        let renamed = "  - {key: new, type: int, default: 1, renamed_from: old, since: 2}\n";
        engine
            .register("app.a", ALL_USERS, files(2, renamed), "", "")
            .unwrap();
        assert_eq!(engine.get(&c, "new").unwrap().value, Value::Int(7));
        let last = fake.written.borrow().last().unwrap().clone();
        assert!(!last.users[&1].contains_key("app.a/old"));

        // Under both keys, the new one stays.
        let mut both = last;
        both.users
            .get_mut(&1)
            .unwrap()
            .insert("app.a/old".into(), Value::Int(9));
        let mut engine = Engine::new(both, Box::new(Fake::default()));
        engine
            .register("app.a", ALL_USERS, files(2, renamed), "", "")
            .unwrap();
        assert_eq!(engine.get(&c, "new").unwrap().value, Value::Int(7));
        assert_eq!(engine.store.users[&1].get("app.a/old"), None);
    }

    #[test]
    fn registered_schemas_come_back_with_the_store() {
        let (mut engine, fake) = fresh();
        engine
            .register("app.a", ALL_USERS, files(1, SIZE), "", "")
            .unwrap();
        let store = fake.written.borrow().last().unwrap().clone();

        let mut again = Engine::new(store, Box::new(Fake::default()));
        again.load_registered();
        assert_eq!(
            again.get(&client(1, "app.a"), "size").unwrap().value,
            Value::Int(10)
        );
    }

    #[test]
    fn a_schema_of_the_system_image_may_have_system_keys() {
        let (mut engine, _) = fresh();
        let text = "version: 1\nowner: app.a\nsettings:\n  - {key: limit, type: int, default: 5, scope: system, place: p/s}\n";
        engine.load_system("app.a", text.as_bytes());
        assert_eq!(
            engine.get(&client(1, "app.a"), "limit").unwrap().value,
            Value::Int(5)
        );

        // A file that is not valid is ignored, and said.
        engine.load_system("app.b", b"not: [valid");
        assert_eq!(engine.get(&client(1, "app.b"), "x"), Err(Error::UnknownKey));
        assert!(!engine.take_log().is_empty());
    }

    #[test]
    fn the_catalog_version_grows_with_a_start_and_a_change() {
        let (mut engine, _) = fresh();
        engine.bump_catalog().unwrap();
        assert_eq!(engine.catalog_version(), 1);
        engine
            .register("app.a", ALL_USERS, files(1, SIZE), "", "")
            .unwrap();
        assert_eq!(engine.catalog_version(), 2);
        engine.unregister("app.a", ALL_USERS, true).unwrap();
        assert_eq!(engine.catalog_version(), 3);
    }
}
