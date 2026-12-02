//! The `layout` of a schema file and where its settings are placed
//! (MIKSPEC-0107.R9, MIKSPEC-0107.R16, MIKSPEC-0107.R17).
//!
//! MIKSPEC-0107 does not give the form of an entry of `layout` as an
//! example: an entry is read as a map with one member that names its kind,
//! `page`, `expander`, `note` or `link`, and its other members beside it.

use crate::members;
use crate::problem::Code;
use crate::read::Reader;
use crate::setting::Condition;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use mikros_yaml::{Map, Node};

/// The longest identifier of a section, an expander or a note.
const ID_MAX: usize = 64;
/// The most `summary_keys` of an expander.
const SUMMARY_MAX: usize = 8;

/// A section of the page of a third-party schema.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub id: String,
    pub label: String,
    pub order: Option<i64>,
}

/// An entry of `layout`.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    /// The page of a third-party schema, with its sections.
    Page {
        sections: Vec<Section>,
    },
    Expander {
        id: String,
        place: Option<String>,
        summary_keys: Vec<String>,
        enabled_when: Option<Condition>,
    },
    Note {
        id: String,
        place: Option<String>,
    },
    Link {
        page: String,
        place: Option<String>,
    },
}

impl Reader<'_> {
    /// The entries of `layout`, or none when the file has no `layout`.
    pub fn layout(&mut self, map: &Map<'_>) -> Option<Vec<Entry>> {
        let node = map.get("layout")?;
        let items = self.list(node, None)?;
        let mut entries = Vec::new();
        for item in items {
            entries.extend(self.entry(item));
        }
        Some(entries)
    }

    fn entry(&mut self, node: &Node) -> Option<Entry> {
        let map = self.map(node, None)?;
        let kinds = ["page", "expander", "note", "link"];
        let named: Vec<&str> = kinds.into_iter().filter(|k| map.get(k).is_some()).collect();
        let &[kind] = named.as_slice() else {
            self.problem(Code::InvalidType, node.line, None);
            return None;
        };
        match kind {
            "page" => self.page(&map, node.line),
            "expander" => self.expander(&map, node.line),
            "note" => self.note(&map, node.line),
            _ => self.link(&map, node.line),
        }
    }

    fn page(&mut self, map: &Map<'_>, line: usize) -> Option<Entry> {
        self.check_members(map, members::PAGE, None);
        if self.first_party {
            self.problem(Code::PageEntryInFirstParty, line, None);
            return None;
        }
        let mut sections = Vec::new();
        if let Some(node) = map.get("sections") {
            let items = self.list(node, None)?;
            sections = items.iter().filter_map(|n| self.section(n)).collect();
        }
        self.unique_sections(&sections, line);
        Some(Entry::Page { sections })
    }

    fn section(&mut self, node: &Node) -> Option<Section> {
        let map = self.map(node, None)?;
        self.check_members(&map, members::SECTION, None);
        let id = self.id_of(&map, "id", node.line)?;
        let limit = self.label_limit();
        let Some(label) = self.short_text(&map, "label", limit, None) else {
            self.problem(Code::MissingField, node.line, None);
            return None;
        };
        let order = map
            .get("order")
            .and_then(|n| self.integer(n, 0, 1 << 20, Code::InvalidBounds, None));
        Some(Section { id, label, order })
    }

    /// The identifier of `name`, of at most 64 bytes of `a` to `z`, `0` to
    /// `9` and `_`.
    fn id_of(&mut self, map: &Map<'_>, name: &str, line: usize) -> Option<String> {
        let text = self.required_text(map, name, line, None)?;
        if text.len() > ID_MAX {
            self.problem(Code::LimitExceeded, line, None);
            return None;
        }
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        if text.is_empty() || !text.chars().all(plain) {
            self.problem(Code::InvalidType, line, None);
            return None;
        }
        Some(text)
    }

    /// A section's identifier must not be used by another section of the
    /// page, which no code of MIKSPEC-0107.R17 names: it is reported as a
    /// key declared twice.
    fn unique_sections(&mut self, sections: &[Section], line: usize) {
        let mut seen = BTreeSet::new();
        for section in sections {
            if !seen.insert(section.id.as_str()) {
                self.problem(Code::DuplicateKey, line, None);
            }
        }
    }

    fn expander(&mut self, map: &Map<'_>, line: usize) -> Option<Entry> {
        self.check_members(map, members::EXPANDER, None);
        let id = self.text_of(map, "expander", None)?;
        let mut summary_keys = Vec::new();
        if let Some(node) = map.get("summary_keys") {
            let items = self.list(node, None)?;
            summary_keys = items.iter().filter_map(|n| self.string(n, None)).collect();
            if summary_keys.len() > SUMMARY_MAX {
                self.problem(Code::LimitExceeded, line, None);
            }
        }
        let place = self.text_of(map, "place", None);
        let enabled_when = self.condition(map, None);
        Some(Entry::Expander {
            id,
            place,
            summary_keys,
            enabled_when,
        })
    }

    fn note(&mut self, map: &Map<'_>, _line: usize) -> Option<Entry> {
        self.check_members(map, members::NOTE, None);
        let id = self.text_of(map, "note", None)?;
        let place = self.text_of(map, "place", None);
        Some(Entry::Note { id, place })
    }

    fn link(&mut self, map: &Map<'_>, _line: usize) -> Option<Entry> {
        self.check_members(map, members::LINK, None);
        let page = self.text_of(map, "link", None)?;
        let place = self.text_of(map, "place", None);
        Some(Entry::Link { page, place })
    }
}
