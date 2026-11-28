//! What the pages offer, read from the system: the keyboard layouts and the
//! time zones.

use crate::{layouts, zones};
use std::path::Path;

/// A keyboard layout and variant that the keyboard page offers.
#[derive(Clone, Debug)]
pub struct Keyboard {
    pub code: String,
    pub variant: String,
    pub label: String,
}

/// The layouts, each followed by its variants, in the order of the list; the
/// plain United States layout when the list cannot be read.
pub fn keyboards() -> Vec<Keyboard> {
    let text = std::fs::read_to_string(layouts::LIST).unwrap_or_default();
    let mut list = Vec::new();
    for layout in layouts::parse(&text) {
        list.push(Keyboard {
            code: layout.code.clone(),
            variant: String::new(),
            label: layout.name.clone(),
        });
        for (variant, name) in &layout.variants {
            list.push(Keyboard {
                code: layout.code.clone(),
                variant: variant.clone(),
                label: format!("{} \u{2013} {name}", layout.name),
            });
        }
    }
    if list.is_empty() {
        list.push(Keyboard {
            code: "us".to_owned(),
            variant: String::new(),
            label: "English (US)".to_owned(),
        });
    }
    list
}

/// The zone names that the zone folder offers.
pub fn zone_names() -> Vec<String> {
    let mut files = Vec::new();
    walk(Path::new(zones::FOLDER), "", &mut files);
    let names = zones::names(&files);
    if names.is_empty() {
        vec!["UTC".to_owned()]
    } else {
        names
    }
}

/// Adds the paths of the files below `dir`, relative to it, with `prefix`
/// in front, to `files`.
fn walk(dir: &Path, prefix: &str, files: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let path = format!("{prefix}{name}");
        // The copies for POSIX rules and with leap seconds hold the same zones
        // again.
        if prefix.is_empty() && matches!(name.as_str(), "posix" | "right") {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => walk(&entry.path(), &format!("{path}/"), files),
            Ok(_) => files.push(path),
            Err(_) => {}
        }
    }
}
