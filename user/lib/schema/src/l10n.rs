//! The translation files `l10n/<tag>.yaml` of a schema (MIKSPEC-0107.R11)
//! and their checks (MIKSPEC-0107.R17): a file of another form is an
//! error, and an id or a field that the schema does not have is a warning.

use crate::file::Schema;
use crate::layout::Entry;
use crate::problem::{Code, Problem};
use crate::read::Reader;
use crate::value::{Kind, Options};
use alloc::vec::Vec;
use mikros_yaml::{Map, Node};

/// The members of the strings of an option or a name.
const OPTION_FIELDS: &[&str] = &["label", "description"];
/// The largest translation file, in bytes.
const FILE_MAX: usize = 1 << 20;

/// What the ids of a file are checked against: the schema of its owner, or
/// none, when the file holds the strings of other owners as well.
pub struct Against<'a> {
    pub schema: &'a Schema,
    pub first_party: bool,
}

/// The problems of the translation file `bytes`. With `against`, an id or a
/// field that the schema does not have is a warning too.
pub fn check(bytes: &[u8], owner: &str, against: Option<Against<'_>>) -> Vec<Problem> {
    let first_party = against.as_ref().is_some_and(|a| a.first_party);
    let mut r = Reader::new(owner, first_party);
    if bytes.len() > FILE_MAX {
        r.problem(Code::InvalidL10n, 1, None);
        return r.problems;
    }
    match mikros_yaml::parse(bytes) {
        Ok(root) => file(&mut r, &root, against.as_ref()),
        Err(e) => {
            r.problem(Code::InvalidL10n, e.line, None);
        }
    }
    r.problems
}

fn file(r: &mut Reader<'_>, root: &Node, against: Option<&Against<'_>>) {
    let Ok(map) = root.map() else {
        r.problem(Code::InvalidL10n, root.line, None);
        return;
    };
    let version = map.get("version").is_some_and(|v| v.integer(1, 1).is_ok());
    let locale = map.get("locale").is_some_and(|v| v.string().is_ok());
    let strings = map
        .get("strings")
        .and_then(|n| n.map().ok().map(|m| (n.line, m)));
    if !version || !locale {
        r.problem(Code::InvalidL10n, root.line, None);
    }
    let Some((_, strings)) = strings else {
        r.problem(Code::InvalidL10n, root.line, None);
        return;
    };
    entries(r, &strings, against);
}

/// The ids of the file, each with its strings.
fn entries(r: &mut Reader<'_>, strings: &Map<'_>, against: Option<&Against<'_>>) {
    for entry in strings.0 {
        let Some(fields) = entry.value.map().ok() else {
            r.problem(Code::InvalidL10n, entry.line, Some(&entry.key));
            continue;
        };
        if !id_is_valid(&entry.key) {
            r.problem(Code::InvalidL10n, entry.line, Some(&entry.key));
        } else if let Some(against) = against {
            id_exists(r, against, &entry.key, entry.line);
        }
        strings_of(r, &fields, &entry.key, against);
    }
}

/// Whether `id` has one of the forms of an id.
fn id_is_valid(id: &str) -> bool {
    let parts = [
        ("page:", 0),
        ("section:", 1),
        ("expander:", 1),
        ("note:", 1),
        ("link:", 1),
        ("app:", 0),
    ];
    for (prefix, slashes) in parts {
        if let Some(rest) = id.strip_prefix(prefix) {
            return !rest.is_empty() && (slashes == 0 || rest.contains('/'));
        }
    }
    id.contains('/')
}

/// Warns when the id names something that the schema does not have.
fn id_exists(r: &mut Reader<'_>, against: &Against<'_>, id: &str, line: usize) {
    if !exists(against, id) {
        r.warning(Code::L10nUnknownId, line, Some(id));
    }
}

fn exists(against: &Against<'_>, id: &str) -> bool {
    let schema = against.schema;
    let owner = schema.owner.as_str();
    if let Some(app) = id.strip_prefix("app:") {
        return app == owner;
    }

    if let Some(rest) = id.strip_prefix("expander:") {
        return entry_ids(
            schema,
            |e| matches!(e, Entry::Expander { id, .. } if rest == alloc::format!("{owner}/{id}")),
        );
    }

    if let Some(rest) = id.strip_prefix("note:") {
        return entry_ids(
            schema,
            |e| matches!(e, Entry::Note { id, .. } if rest == alloc::format!("{owner}/{id}")),
        );
    }

    if let Some(rest) = id.strip_prefix("link:") {
        return entry_ids(
            schema,
            |e| matches!(e, Entry::Link { page, .. } if rest == alloc::format!("{owner}/{page}")),
        );
    }

    if let Some(rest) = id.strip_prefix("section:") {
        return section_exists(schema, rest, against.first_party);
    }

    if let Some(page) = id.strip_prefix("page:") {
        return against.first_party || page == alloc::format!("apps/{owner}");
    }
    schema.settings.iter().any(|s| s.def.key == id)
}

/// Whether an entry of the layout is one that `is` says.
fn entry_ids(schema: &Schema, is: impl Fn(&Entry) -> bool) -> bool {
    schema.layout.as_deref().unwrap_or_default().iter().any(is)
}

/// A section is `<page>/<id>`: of a first-party file, that of a page of
/// `pages.yaml`, which this check does not read; of a third-party file, a
/// section of the page `apps/<owner>`.
fn section_exists(schema: &Schema, rest: &str, first_party: bool) -> bool {
    if first_party {
        return true;
    }

    // The id is `apps/<owner>/<section>`, with the slash between them.
    let Some(id) = rest
        .strip_prefix("apps/")
        .and_then(|r| r.strip_prefix(schema.owner.as_str()))
        .and_then(|r| r.strip_prefix('/'))
    else {
        return false;
    };
    let sections = schema
        .layout
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find_map(|e| match e {
            Entry::Page { sections, .. } if !sections.is_empty() => Some(sections),
            _ => None,
        });
    match sections {
        Some(list) => list.iter().any(|s| s.id == id),
        None => schema
            .settings
            .iter()
            .any(|s| first_segment(&s.def.key) == Some(id)),
    }
}

fn first_segment(key: &str) -> Option<&str> {
    key.split_once('/')?.1.split('/').next()
}

/// The strings of one id: plain texts, and the maps of `options` and
/// `names`, each from a value to its `label` and `description`.
fn strings_of(r: &mut Reader<'_>, fields: &Map<'_>, id: &str, against: Option<&Against<'_>>) {
    for entry in fields.0 {
        let name = entry.key.as_str();
        let ok = match name {
            "label" | "description" | "unit" => entry.value.string().is_ok(),

            "keywords" => entry
                .value
                .list()
                .is_ok_and(|l| l.iter().all(|k| k.string().is_ok())),

            "options" | "names" => values_of(r, &entry.value, id, against),
            _ => {
                r.warning(Code::L10nUnknownId, entry.line, Some(id));
                true
            }
        };
        if !ok {
            r.problem(Code::InvalidL10n, entry.line, Some(id));
        }
    }
}

/// The map of `options` or `names`, whose values have only a `label` and a
/// `description`. Whether it is a map of that form.
fn values_of(r: &mut Reader<'_>, node: &Node, id: &str, against: Option<&Against<'_>>) -> bool {
    let Ok(map) = node.map() else {
        return false;
    };
    for entry in map.0 {
        let Ok(inner) = entry.value.map() else {
            return false;
        };
        let known = inner
            .0
            .iter()
            .all(|e| OPTION_FIELDS.contains(&e.key.as_str()));
        let texts = inner.0.iter().all(|e| e.value.string().is_ok());
        if !known || !texts {
            return false;
        }
        if let Some(against) = against
            && !has_value(against, id, &entry.key)
        {
            r.warning(Code::L10nUnknownId, entry.line, Some(id));
        }
    }
    true
}

/// Whether the key `id` lists the option or the name `value`.
fn has_value(against: &Against<'_>, id: &str, value: &str) -> bool {
    let Some(setting) = against.schema.settings.iter().find(|s| s.def.key == id) else {
        return true;
    };
    match &setting.def.kind {
        Kind::Enum { options } | Kind::MultiEnum { options, .. } => match options {
            Options::Listed(list) => list.iter().any(|o| o == value),
            Options::Dynamic => true,
        },
        Kind::Color { names, .. } => names.iter().any(|n| n == value),
        _ => false,
    }
}
