//! The members that each object of a schema file may have, which a member
//! outside them is reported for as the warning `unknown_member`
//! (MIKSPEC-0107.R17).
//!
//! MIKSPEC-0107 has no single table of them: these lists are read from
//! R1, R3 to R12 and R16 and kept in this one place, so that a corrected
//! list is a change of one line.

use crate::problem::Code;
use crate::read::Reader;
use alloc::vec::Vec;
use mikros_yaml::Map;

pub const FILE: &[&str] = &[
    "version",
    "owner",
    "name",
    "icon",
    "schema_version",
    "option_sets",
    "settings",
    "layout",
];

const SETTING_WHO: &[&str] = &[
    "key",
    "type",
    "default",
    "scope",
    "protection",
    "hidden",
    "read_permission",
    "owner_method",
];

const SETTING_TEXT: &[&str] = &["view", "label", "description", "unit", "keywords"];

const SETTING_BOUNDS: &[&str] = &["min", "max", "step", "max_length", "min_count", "max_count"];

const SETTING_CHOICES: &[&str] = &["options", "options_from", "names", "custom"];

const SETTING_PLACE: &[&str] = &[
    "enabled_when",
    "place",
    "expander",
    "order",
    "since",
    "renamed_from",
    "deprecated",
];

/// The members of a setting.
pub fn setting() -> Vec<&'static str> {
    let groups = [
        SETTING_WHO,
        SETTING_TEXT,
        SETTING_BOUNDS,
        SETTING_CHOICES,
        SETTING_PLACE,
    ];
    groups.concat()
}

pub const OPTION: &[&str] = &["value", "label", "description", "image", "light", "dark"];
pub const OPTIONS_FROM: &[&str] = &["kind", "path", "pattern", "protocol", "method"];
pub const OWNER_METHOD: &[&str] = &["protocol", "get", "set", "permission"];
pub const CONDITION: &[&str] = &["key", "equals", "not_equals"];
pub const SECTION: &[&str] = &["id", "label", "order"];
pub const PAGE: &[&str] = &["page", "label", "icon", "sections"];
pub const EXPANDER: &[&str] = &[
    "expander",
    "label",
    "icon",
    "open",
    "summary_keys",
    "place",
    "enabled_when",
    "order",
];
pub const NOTE: &[&str] = &["note", "level", "icon", "label", "place", "order"];
pub const LINK: &[&str] = &["link", "label", "place", "order"];

/// The lines of the members of `map` that are not in `allowed`.
pub fn unknown_members(map: &Map<'_>, allowed: &[&str]) -> Vec<usize> {
    let unknown = map.0.iter().filter(|e| !allowed.contains(&e.key.as_str()));
    unknown.map(|e| e.line).collect()
}

impl Reader<'_> {
    /// Warns of each member of `map` that is not in `allowed`.
    pub fn check_members(&mut self, map: &Map<'_>, allowed: &[&str], key: Option<&str>) {
        for entry in map.0 {
            if !allowed.contains(&entry.key.as_str()) {
                self.warning(Code::UnknownMember, entry.line, key);
            }
        }
    }
}
