//! A schema file as a whole (MIKSPEC-0107.R1, MIKSPEC-0107.R12,
//! MIKSPEC-0107.R13, MIKSPEC-0107.R14).

use crate::layout::{Entry, Placement};
use crate::members;
use crate::options::{Opt, Sets};
use crate::pages::Page;
use crate::problem::{Code, Problem};
use crate::read::Reader;
use crate::setting::Setting;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use mikros_yaml::{ErrorKind, Node};

/// The most settings that a schema declares, and the longest file.
const SETTINGS_MAX: usize = 1024;
const FILE_MAX: usize = 1 << 20;
/// The longest owner of a third-party schema, whose page is `apps/<owner>`.
const OWNER_MAX: usize = 122;

/// Whose file it is, and what the service knows of the owner.
pub struct Source<'a> {
    /// The app ID of a component, or the package ID.
    pub owner: &'a str,
    /// Whether the file is of the system image or of a package of the kind
    /// system (MIKSPEC-0107.R1).
    pub first_party: bool,
    /// The `schema_version` of the schema that is registered for the owner.
    pub registered_version: Option<u64>,
    /// The pages of `pages.yaml`, which the `place` of a first-party file
    /// names (MIKSPEC-0107.R18). Without them the file is not checked for
    /// `unknown_page_or_section` and `key_not_in_layout`, as long as that
    /// file is missing or ignored.
    pub pages: Option<&'a [Page]>,
}

/// What a valid schema file declares.
#[derive(Clone, Debug, PartialEq)]
pub struct Schema {
    pub owner: String,
    pub name: Option<String>,
    pub icon: Option<String>,
    pub schema_version: Option<u64>,
    pub settings: Vec<Setting>,
    /// The entries of `layout`, when the file has one.
    pub layout: Option<Vec<Entry>>,
}

/// The result of reading a file: the schema when it has no error, and the
/// problems that were found, which include the warnings.
pub struct Parsed {
    pub schema: Option<Schema>,
    pub problems: Vec<Problem>,
}

/// Reads and checks the schema file `bytes` (MIKSPEC-0107.R14).
pub fn parse(bytes: &[u8], source: &Source<'_>) -> Parsed {
    let mut reader = Reader::new(source.owner, source.first_party);

    let schema = if bytes.len() > FILE_MAX {
        reader.problem(Code::LimitExceeded, 1, None);
        None
    } else {
        match mikros_yaml::parse(bytes) {
            Ok(root) => schema(&mut reader, &root, source),
            Err(e) => {
                let code = match e.kind {
                    ErrorKind::Unsupported | ErrorKind::MultipleDocuments => Code::YamlNotAllowed,
                    _ => Code::YamlParseError,
                };
                reader.problem(code, e.line, None);
                None
            }
        }
    };

    let schema = schema.filter(|_| !reader.failed());
    Parsed {
        schema,
        problems: reader.problems,
    }
}

fn schema(r: &mut Reader<'_>, root: &Node, source: &Source<'_>) -> Option<Schema> {
    let map = r.map(root, None)?;
    r.check_members(&map, members::FILE, None);

    match map.get("version") {
        Some(v) if v.integer(1, 1).is_ok() => {}
        Some(v) => r.problem(Code::OwnerMismatch, v.line, None),
        None => r.problem(Code::MissingField, root.line, None),
    }
    match r.text_of(&map, "owner", None) {
        Some(owner) if owner == source.owner => {}
        Some(_) => r.problem(Code::OwnerMismatch, root.line, None),
        None => r.problem(Code::MissingField, root.line, None),
    }

    let schema_version = map.get("schema_version").and_then(|n| {
        r.integer(n, 0, i64::MAX, Code::InvalidBounds, None)
            .map(|v| v as u64)
    });
    if source
        .registered_version
        .is_some_and(|v| schema_version.unwrap_or(0) < v)
    {
        r.problem(Code::SchemaVersionDecreased, root.line, None);
    }

    let sets = option_sets(r, &map);
    let settings = settings(r, &map, &sets, schema_version);
    let layout = r.layout(&map);
    let declared: BTreeSet<String> = settings.iter().map(|s| s.def.key.clone()).collect();
    r.check_placement(&Placement {
        settings: &settings,
        layout: layout.as_deref(),
        declared: &declared,
        pages: source.pages,
    });
    if !source.first_party && source.owner.len() > OWNER_MAX {
        r.problem(Code::LimitExceeded, root.line, None);
    }
    Some(Schema {
        owner: source.owner.into(),
        name: r.text_of(&map, "name", None),
        icon: r.text_of(&map, "icon", None),
        schema_version,
        settings,
        layout,
    })
}

/// The named lists of options of the file (MIKSPEC-0107.R8).
fn option_sets(r: &mut Reader<'_>, map: &mikros_yaml::Map<'_>) -> Sets {
    let mut sets = Sets::new();
    let Some(node) = map.get("option_sets") else {
        return sets;
    };
    let Some(inner) = r.map(node, None) else {
        return sets;
    };

    for entry in inner.0 {
        if let Some(options) = r.options(&entry.value, &sets, false, 128, None) {
            let options: Vec<Opt> = options;
            sets.insert(entry.key.clone(), options);
        }
    }
    sets
}

/// The full key that the condition of `setting` names, or none when it has
/// no condition or the key is no key, which another check reports.
fn condition_key(owner: &str, setting: &Setting) -> Option<crate::Key> {
    let condition = setting.enabled_when.as_ref()?;
    crate::Key::parse(&condition.key, Some(owner)).ok()
}

/// The settings, with the checks that need all of them.
fn settings(
    r: &mut Reader<'_>,
    map: &mikros_yaml::Map<'_>,
    sets: &Sets,
    schema_version: Option<u64>,
) -> Vec<Setting> {
    let Some(node) = map.get("settings") else {
        return Vec::new();
    };
    let Some(items) = r.list(node, None) else {
        return Vec::new();
    };
    if items.len() > SETTINGS_MAX {
        r.problem(Code::LimitExceeded, node.line, None);
        return Vec::new();
    }

    let mut settings: Vec<Setting> = items.iter().filter_map(|n| r.setting(n, sets)).collect();
    let mut seen = BTreeSet::new();
    for setting in &settings {
        if !seen.insert(setting.def.key.clone()) {
            r.problem(Code::DuplicateKey, setting.line, Some(&setting.def.key));
        }
    }

    for setting in &settings {
        check_setting(r, setting, schema_version, &seen);
    }
    settings.shrink_to_fit();
    settings
}

/// The checks of one setting that need the keys of all of them.
fn check_setting(
    r: &mut Reader<'_>,
    setting: &Setting,
    schema_version: Option<u64>,
    seen: &BTreeSet<String>,
) {
    let key = Some(setting.def.key.as_str());
    let since = setting.since.zip(schema_version);
    if since.is_some_and(|(s, v)| s > v) {
        r.problem(Code::SinceExceedsSchemaVersion, setting.line, key);
    }

    let renamed = setting.renamed_from.as_ref();
    if renamed.is_some_and(|k| seen.contains(k.as_str())) {
        r.problem(Code::RenamedFromCollision, setting.line, key);
    }

    let on = condition_key(r.owner, setting);
    if on.is_some_and(|on| !seen.contains(on.as_str())) {
        r.problem(Code::EnabledWhenUnknownKey, setting.line, key);
    }
}
