//! The `layout` of a schema file and where its settings are placed
//! (MIKSPEC-0107.R9, MIKSPEC-0107.R16, MIKSPEC-0107.R17).
//!
//! MIKSPEC-0107 does not give the form of an entry of `layout` as an
//! example: an entry is read as a map with one member that names its kind,
//! `page`, `expander`, `note` or `link`, and its other members beside it.

use crate::members;
use crate::pages::Page;
use crate::problem::Code;
use crate::read::Reader;
use crate::setting::{Condition, Setting};
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use mikros_yaml::{Map, Node};

/// The longest identifier of a section, an expander or a note.
const ID_MAX: usize = 64;
/// The longest label of an entry of `layout`, and its icons, in bytes, which
/// the catalog can hold (MIKSPEC-0107.R15).
const LABEL_MAX: usize = 256;
const NOTE_MAX: usize = 512;
const ICON_MAX: usize = 64;
const PAGE_ICON_MAX: usize = 256;
/// The most `summary_keys` of an expander.
const SUMMARY_MAX: usize = 8;
/// The most items on the page of a third-party schema.
const ITEMS_MAX: usize = 60;

/// A section of the page of a third-party schema.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub id: String,
    pub label: String,
    pub order: Option<i64>,
}

/// How serious a note is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteLevel {
    Info,
    Warning,
}

/// An entry of `layout`. A text that the entry does not give is empty.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    /// The page of a third-party schema, with its sections.
    Page {
        label: String,
        icon: String,
        sections: Vec<Section>,
    },

    Expander {
        id: String,
        place: Option<String>,
        label: String,
        icon: String,
        open: bool,
        summary_keys: Vec<String>,
        enabled_when: Option<Condition>,
        order: Option<u32>,
    },

    Note {
        id: String,
        place: Option<String>,
        level: NoteLevel,
        icon: String,
        label: String,
        order: Option<u32>,
    },
    Link {
        page: String,
        place: Option<String>,
        label: String,
        order: Option<u32>,
    },
}

/// The page and the section that a `place` names. A first-party `place` is
/// `<page>/<section>`; a third-party one is a section of the page of the
/// app, so the page is none (MIKSPEC-0107.R9). None when the text is not
/// of the form of its kind of file.
pub fn split_place(place: &str, first_party: bool) -> Option<(Option<&str>, &str)> {
    if !first_party {
        return (!place.is_empty() && !place.contains('/')).then_some((None, place));
    }
    if !is_page_section(place) {
        return None;
    }
    let (page, section) = place.split_once('/')?;
    Some((Some(page), section))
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
        let label = self.entry_text(map, "label", LABEL_MAX);
        let icon = self.entry_text(map, "icon", PAGE_ICON_MAX);
        Some(Entry::Page {
            label,
            icon,
            sections,
        })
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

    /// The identifier of an expander or a note, of at most 64 bytes.
    fn entry_id(&mut self, map: &Map<'_>, name: &str, line: usize) -> Option<String> {
        let id = self.text_of(map, name, None)?;
        if id.len() > ID_MAX {
            self.problem(Code::LimitExceeded, line, None);
            return None;
        }
        Some(id)
    }

    /// The `place` of an entry, which each of them must have.
    fn entry_place(&mut self, map: &Map<'_>, line: usize) -> Option<String> {
        if map.get("place").is_none() {
            self.problem(Code::MissingField, line, None);
        }
        self.text_of(map, "place", None)
    }

    fn expander(&mut self, map: &Map<'_>, line: usize) -> Option<Entry> {
        self.check_members(map, members::EXPANDER, None);
        let id = self.entry_id(map, "expander", line)?;
        let mut summary_keys = Vec::new();
        if let Some(node) = map.get("summary_keys") {
            let items = self.list(node, None)?;
            summary_keys = items.iter().filter_map(|n| self.string(n, None)).collect();
            if summary_keys.len() > SUMMARY_MAX {
                self.problem(Code::LimitExceeded, line, None);
            }
        }
        let place = self.entry_place(map, line);
        let enabled_when = self.condition(map, None);
        Some(Entry::Expander {
            id,
            place,
            label: self.entry_text(map, "label", LABEL_MAX),
            icon: self.entry_text(map, "icon", ICON_MAX),
            open: self.flag_of(map, "open", None).unwrap_or(false),
            summary_keys,
            enabled_when,
            order: self.entry_order(map),
        })
    }

    fn note(&mut self, map: &Map<'_>, line: usize) -> Option<Entry> {
        self.check_members(map, members::NOTE, None);
        let id = self.entry_id(map, "note", line)?;
        let place = self.entry_place(map, line);
        Some(Entry::Note {
            id,
            place,
            level: self.note_level(map),
            icon: self.entry_text(map, "icon", ICON_MAX),
            label: self.entry_text(map, "label", NOTE_MAX),
            order: self.entry_order(map),
        })
    }

    fn link(&mut self, map: &Map<'_>, line: usize) -> Option<Entry> {
        self.check_members(map, members::LINK, None);
        let page = self.text_of(map, "link", None)?;
        let place = self.entry_place(map, line);
        Some(Entry::Link {
            page,
            place,
            label: self.entry_text(map, "label", LABEL_MAX),
            order: self.entry_order(map),
        })
    }

    /// A text member of an entry of at most `max` bytes, empty when the
    /// entry does not give it.
    fn entry_text(&mut self, map: &Map<'_>, name: &str, max: usize) -> String {
        self.short_text(map, name, max, None).unwrap_or_default()
    }

    /// The `order` of an entry.
    fn entry_order(&mut self, map: &Map<'_>) -> Option<u32> {
        let node = map.get("order")?;
        let order = self.integer(node, 0, 1 << 20, Code::InvalidBounds, None)?;
        Some(order as u32)
    }

    /// The `level` of a note: `info` unless it says `warning`.
    fn note_level(&mut self, map: &Map<'_>) -> NoteLevel {
        let Some(node) = map.get("level") else {
            return NoteLevel::Info;
        };
        match self.string(node, None).as_deref() {
            Some("info") => NoteLevel::Info,
            Some("warning") => NoteLevel::Warning,
            Some(_) => {
                self.problem(Code::InvalidType, node.line, None);
                NoteLevel::Info
            }
            None => NoteLevel::Info,
        }
    }
}

/// What the checks of the placement read: the settings, the entries of
/// `layout` when the file has one, and the full keys that it declares.
pub struct Placement<'a> {
    pub settings: &'a [Setting],
    pub layout: Option<&'a [Entry]>,
    pub declared: &'a BTreeSet<String>,
    /// The pages of `pages.yaml`, when it was read.
    pub pages: Option<&'a [Page]>,
}

impl Reader<'_> {
    /// The checks of where the settings and the entries are placed, which
    /// need all of them.
    pub fn check_placement(&mut self, p: &Placement<'_>) {
        self.check_summary_keys(p);
        // As long as `pages.yaml` is missing or ignored there is no page to
        // put a first-party setting into, and neither
        // `unknown_page_or_section` nor `key_not_in_layout` applies to its
        // file (MIKSPEC-0107.R20).
        let placed_by_pages = !self.first_party || p.pages.is_some();
        if self.first_party && placed_by_pages {
            self.check_first_party_places(p);
        } else if !self.first_party {
            self.check_third_party_places(p);
        }
        self.check_coverage(p, placed_by_pages);
    }

    fn check_summary_keys(&mut self, p: &Placement<'_>) {
        for entry in p.layout.unwrap_or_default() {
            let Entry::Expander {
                summary_keys,
                enabled_when,
                ..
            } = entry
            else {
                continue;
            };
            for text in summary_keys {
                if !self.declares(p, text) {
                    self.problem(Code::UnknownKeyInLayout, 0, Some(text));
                }
            }
            if let Some(on) = enabled_when
                && !self.declares(p, &on.key)
            {
                self.problem(Code::EnabledWhenUnknownKey, 0, Some(&on.key));
            }
        }
    }

    fn declares(&self, p: &Placement<'_>, text: &str) -> bool {
        crate::Key::parse(text, Some(self.owner)).is_ok_and(|k| p.declared.contains(k.as_str()))
    }

    fn check_third_party_places(&mut self, p: &Placement<'_>) {
        let sections = sections_of(p);
        let expanders = expanders_of(p);
        for setting in p.settings {
            let key = Some(setting.def.key.as_str());
            if let Some(place) = &setting.place {
                self.third_party_place(&sections, place, setting.line, key);
            }
            if let Some(id) = &setting.expander
                && !expanders.contains(id.as_str())
            {
                self.problem(Code::UnknownPageOrSection, setting.line, key);
            }
        }
        for entry in p.layout.unwrap_or_default() {
            if let Some(place) = entry_place(entry) {
                self.third_party_place(&sections, place, 0, None);
            }
        }
        self.check_items(p);
    }

    fn third_party_place(
        &mut self,
        sections: &BTreeSet<&str>,
        place: &str,
        line: usize,
        key: Option<&str>,
    ) {
        if place.contains('/') {
            self.problem(Code::ThirdPartyRootPage, line, key);
        } else if !sections.contains(place) {
            self.problem(Code::UnknownPageOrSection, line, key);
        }
    }

    /// A first-party `place` is `<page>/<section>` of the pages and sections
    /// of `pages.yaml` (MIKSPEC-0107.R9, MIKSPEC-0107.R20).
    fn check_first_party_places(&mut self, p: &Placement<'_>) {
        let known = |place: &str| {
            is_page_section(place) && p.pages.is_some_and(|pages| names(pages, place))
        };
        for entry in p.layout.unwrap_or_default() {
            if entry_place(entry).is_some_and(|s| !known(s)) {
                self.problem(Code::UnknownPageOrSection, 0, None);
            }
        }

        let expanders = expanders_of(p);
        for setting in p.settings {
            let key = Some(setting.def.key.as_str());
            if setting.place.as_deref().is_some_and(|s| !known(s)) {
                self.problem(Code::UnknownPageOrSection, setting.line, key);
            }
            if let Some(id) = &setting.expander
                && !expanders.contains(id.as_str())
            {
                self.problem(Code::UnknownPageOrSection, setting.line, key);
            }
        }
    }

    /// The items of the page of a third-party schema: each setting that is
    /// not hidden and does not join an expander, and each expander, note and
    /// link (MIKSPEC-0107.R16).
    fn check_items(&mut self, p: &Placement<'_>) {
        let entries = p.layout.unwrap_or_default();
        let others = entries
            .iter()
            .filter(|e| !matches!(e, Entry::Page { .. }))
            .count();
        let free = p
            .settings
            .iter()
            .filter(|s| !s.def.hidden && s.expander.is_none());
        if free.count() + others > ITEMS_MAX {
            self.problem(Code::LayoutTooManyRows, 1, None);
        }
    }

    /// A setting that is not hidden must be placed in a first-party file,
    /// with a `layout` or without one, and in a third-party file with a
    /// `layout`, where the service makes the page for a file without one. A
    /// setting that is hidden is not drawn where it is placed. `layout` has
    /// no entry that names a setting, so a setting is placed by its own
    /// `place` and `expander` (MIKSPEC-0107.R9, MIKSPEC-0107.R17).
    fn check_coverage(&mut self, p: &Placement<'_>, unplaced_applies: bool) {
        if p.layout.is_none() && !self.first_party {
            return;
        }
        for setting in p.settings {
            let key = Some(setting.def.key.as_str());
            let placed = setting.place.is_some() || setting.expander.is_some();
            if setting.def.hidden && placed {
                self.warning(Code::HiddenKeyInLayout, setting.line, key);
            } else if !setting.def.hidden && !placed && unplaced_applies {
                self.unplaced(setting.line, key);
            }
        }
    }

    /// An error for a first-party schema and a warning for a third-party
    /// one.
    fn unplaced(&mut self, line: usize, key: Option<&str>) {
        if self.first_party {
            self.problem(Code::KeyNotInLayout, line, key);
        } else {
            self.warning(Code::KeyNotInLayout, line, key);
        }
    }
}

/// The ids of the sections of the page of a third-party schema: those of
/// its `page` entry, or else a section for each first segment of the path of
/// a setting, which is what the service makes (MIKSPEC-0107.R9).
fn sections_of<'a>(p: &Placement<'a>) -> BTreeSet<&'a str> {
    let page = p.layout.unwrap_or_default().iter().find_map(|e| match e {
        Entry::Page { sections, .. } if !sections.is_empty() => Some(sections),
        _ => None,
    });
    match page {
        Some(sections) => sections.iter().map(|s| s.id.as_str()).collect(),
        None => p
            .settings
            .iter()
            .filter_map(|s| first_segment(&s.def.key))
            .collect(),
    }
}

/// Whether `place`, which is `<page>/<section>`, names a section of a page
/// of `pages`.
fn names(pages: &[Page], place: &str) -> bool {
    let Some((page, section)) = place.split_once('/') else {
        return false;
    };
    let page = pages.iter().find(|p| p.id == page);
    page.is_some_and(|p| p.sections.iter().any(|s| s.id == section))
}

/// Whether `place` is `<page>/<section>`, which are not empty.
fn is_page_section(place: &str) -> bool {
    let mut parts = place.split('/');
    let (page, section, rest) = (parts.next(), parts.next(), parts.next());
    rest.is_none() && page.is_some_and(|p| !p.is_empty()) && section.is_some_and(|s| !s.is_empty())
}

/// The first segment of the path of a full key.
fn first_segment(key: &str) -> Option<&str> {
    let (_, path) = key.split_once('/')?;
    path.split('/').next()
}

fn expanders_of<'a>(p: &Placement<'a>) -> BTreeSet<&'a str> {
    let entries = p.layout.unwrap_or_default();
    entries
        .iter()
        .filter_map(|e| match e {
            Entry::Expander { id, .. } => Some(id.as_str()),
            _ => None,
        })
        .collect()
}

fn entry_place(entry: &Entry) -> Option<&str> {
    match entry {
        Entry::Expander { place, .. } | Entry::Note { place, .. } | Entry::Link { place, .. } => {
            place.as_deref()
        }
        Entry::Page { .. } => None,
    }
}
