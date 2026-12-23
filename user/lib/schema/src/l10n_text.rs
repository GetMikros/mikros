//! The text of a translation file that holds only some of its ids
//! (MIKSPEC-0108.R12): the file is read as MIKSPEC-0107.R11 gives its form,
//! and written again with `version`, `locale` and the strings of the ids
//! that are kept.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use mikros_yaml::{Node, Value};

/// A translation file with the ids that were kept.
#[derive(Debug, PartialEq, Eq)]
pub struct Selected {
    /// The text of the file, which has the form of MIKSPEC-0107.R11.
    pub text: Vec<u8>,
    /// How many ids it holds.
    pub ids: usize,
}

/// The file `bytes`, with the strings of the ids for which `keep` is true.
/// None when `bytes` is not a translation file of the form of
/// MIKSPEC-0107.R11.
pub fn select(bytes: &[u8], keep: &dyn Fn(&str) -> bool) -> Option<Selected> {
    let root = mikros_yaml::parse(bytes).ok()?;
    let map = root.map().ok()?;
    map.get("version")?.integer(1, 1).ok()?;
    let locale = map.get("locale")?.string().ok()?;
    let strings = map.get("strings")?.map().ok()?;

    let mut out = String::new();
    out.push_str("version: 1\nlocale: ");
    quote(&mut out, locale);
    out.push_str("\nstrings:\n");

    let mut ids = 0;
    for entry in strings.0.iter().filter(|e| keep(&e.key)) {
        out.push_str("  ");
        quote(&mut out, &entry.key);
        out.push_str(":\n");
        write_map(&mut out, &entry.value, 4);
        ids += 1;
    }
    if ids == 0 {
        out.truncate(out.len() - "strings:\n".len());
        out.push_str("strings: {}\n");
    }
    Some(Selected {
        text: out.into_bytes(),
        ids,
    })
}

/// Writes the entries of the map `node`, each on a line of its own that
/// begins with `indent` spaces; an empty map writes nothing.
fn write_map(out: &mut String, node: &Node, indent: usize) {
    let Value::Map(entries) = &node.value else {
        return;
    };
    for entry in entries.iter().filter(|e| !e.value.is_absent()) {
        out.push_str(&" ".repeat(indent));
        quote(out, &entry.key);
        write_value(out, &entry.value, indent);
    }
}

/// Writes the value of a key whose line has begun, at `indent`.
fn write_value(out: &mut String, node: &Node, indent: usize) {
    match &node.value {
        Value::Scalar(text, _) => {
            out.push_str(": ");
            quote(out, text);
            out.push('\n');
        }
        Value::List(items) => {
            out.push_str(":\n");
            for item in items {
                out.push_str(&" ".repeat(indent + 2));
                out.push_str("- ");
                if let Value::Scalar(text, _) = &item.value {
                    quote(out, text);
                }
                out.push('\n');
            }
        }
        Value::Map(_) => {
            out.push_str(":\n");
            write_map(out, node, indent + 2);
        }
    }
}

/// Writes `text` as a double-quoted scalar.
fn quote(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32 & 0xff)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Whether `id` is one of the ids of the owner `owner`: one of its keys,
/// `expander:`, `note:` and `link:` followed by `<owner>/`, `app:<owner>`,
/// and the page `apps/<owner>` of a third-party schema with its sections
/// (MIKSPEC-0108.R12, MIKSPEC-0107.R11, MIKSPEC-0107.R16).
pub fn is_id_of(owner: &str, id: &str) -> bool {
    let prefix = format!("{owner}/");
    id.starts_with(&prefix)
        || ["expander:", "note:", "link:"].iter().any(|kind| {
            id.strip_prefix(kind)
                .is_some_and(|rest| rest.starts_with(&prefix))
        })
        || id.strip_prefix("app:") == Some(owner)
        || id.strip_prefix("page:apps/") == Some(owner)
        || id
            .strip_prefix("section:apps/")
            .is_some_and(|rest| rest.starts_with(&prefix))
}
