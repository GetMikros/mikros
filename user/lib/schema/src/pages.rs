//! The root pages of the Settings app, in the file `pages.yaml` of the
//! system image: its form, its members, its limits and its checks
//! (MIKSPEC-0107.R18). The catalog (MIKSPEC-0107.R15) and the translations
//! of the root pages (MIKSPEC-0108.R22) are built from it.

use crate::members::unknown_members;
use crate::problem::{Code, Problem};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use mikros_yaml::{ErrorKind, Map, Node};

/// The largest file, in bytes.
const FILE_MAX: usize = 1 << 20;
/// The most pages of the file, and the most sections of all of them.
const PAGES_MAX: usize = 64;
const SECTIONS_MAX: usize = 512;
const PAGE_ID_MAX: usize = 128;
const SECTION_ID_MAX: usize = 64;
const LABEL_MAX: usize = 256;
const DESCRIPTION_MAX: usize = 512;
const ICON_MAX: usize = 256;
const KEYWORDS_MAX: usize = 16;
const KEYWORD_MAX: usize = 64;

const FILE: &[&str] = &["pages"];
const PAGE: &[&str] = &[
    "id",
    "label",
    "description",
    "icon",
    "order",
    "keywords",
    "sections",
    "apps_page",
];
const SECTION: &[&str] = &["id", "label", "order"];

/// A section of a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSection {
    pub id: String,
    pub label: String,
    pub order: u32,
}

/// A root page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub id: String,
    pub label: String,
    pub description: String,
    pub icon: String,
    pub keywords: Vec<String>,
    pub order: u32,
    pub apps_page: bool,
    pub sections: Vec<PageSection>,
}

/// The pages of a file, in the order that MIKSPEC-0107.R18 gives, and what
/// the check found. There are no pages when it found an error.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Pages {
    pub pages: Vec<Page>,
    pub problems: Vec<Problem>,
}

impl Pages {
    /// Whether the check found an error, which makes the file be ignored.
    pub fn failed(&self) -> bool {
        self.problems.iter().any(|p| !p.warning)
    }
}

/// The ids in a translation file of the pages, and of the sections of
/// them.
pub fn ids(pages: &[Page]) -> Vec<String> {
    let mut found = Vec::new();
    for page in pages {
        found.push(alloc::format!("page:{}", page.id));
        for section in &page.sections {
            found.push(alloc::format!("section:{}/{}", page.id, section.id));
        }
    }
    found
}

#[derive(Default)]
struct Check {
    problems: Vec<Problem>,
}

impl Check {
    fn error(&mut self, code: Code, line: usize, key: Option<&str>) {
        let key = key.map(ToString::to_string);
        self.problems.push(Problem {
            code,
            line,
            key,
            warning: false,
        });
    }

    /// Warns of each member of `map` that is not in `allowed`.
    fn unknown(&mut self, map: &Map<'_>, allowed: &[&str]) {
        for line in unknown_members(map, allowed) {
            self.problems.push(Problem {
                code: Code::UnknownMember,
                line,
                key: None,
                warning: true,
            });
        }
    }
}

/// Reads and checks the file `bytes`. The pages are in the order of their
/// `order`, ties going by the order of the file, and so are their sections.
pub fn check(bytes: &[u8]) -> Pages {
    let mut check = Check::default();
    let pages = read(&mut check, bytes);
    let failed = check.problems.iter().any(|p| !p.warning);

    Pages {
        pages: if failed { Vec::new() } else { pages },
        problems: check.problems,
    }
}

fn read(check: &mut Check, bytes: &[u8]) -> Vec<Page> {
    if bytes.len() > FILE_MAX {
        check.error(Code::LimitExceeded, 1, None);
        return Vec::new();
    }
    let root = match mikros_yaml::parse(bytes) {
        Ok(root) => root,
        Err(e) => {
            check.error(code_of(e.kind), e.line, None);
            return Vec::new();
        }
    };
    let Ok(map) = root.map() else {
        check.error(Code::InvalidType, root.line, None);
        return Vec::new();
    };
    check.unknown(&map, FILE);

    let Some(list) = map.get("pages") else {
        check.error(Code::MissingField, root.line, Some("pages"));
        return Vec::new();
    };
    let Ok(items) = list.list() else {
        check.error(Code::InvalidType, list.line, Some("pages"));
        return Vec::new();
    };

    let mut pages: Vec<Page> = Vec::new();
    for item in items {
        if let Some(page) = page(check, item, &pages) {
            pages.push(page);
        }
    }
    check_totals(check, &pages, list.line);

    // The order of the file breaks ties, which a stable sort keeps.
    pages.sort_by_key(|p| p.order);
    for page in &mut pages {
        page.sections.sort_by_key(|s| s.order);
    }
    pages
}

/// The code that a YAML error is reported as.
fn code_of(kind: ErrorKind) -> Code {
    match kind {
        ErrorKind::Unsupported | ErrorKind::MultipleDocuments => Code::YamlNotAllowed,
        ErrorKind::DuplicateKey | ErrorKind::NonScalarKey | ErrorKind::RootNotMap => {
            Code::InvalidType
        }
        _ => Code::YamlParseError,
    }
}

/// The limits of the whole file, and the pages that list the apps.
fn check_totals(check: &mut Check, pages: &[Page], line: usize) {
    let sections: usize = pages.iter().map(|p| p.sections.len()).sum();
    if pages.len() > PAGES_MAX || sections > SECTIONS_MAX {
        check.error(Code::LimitExceeded, line, Some("pages"));
    }
    if pages.iter().filter(|p| p.apps_page).count() > 1 {
        check.error(Code::SeveralAppsPages, line, Some("pages"));
    }
}

/// The identifier of a page or a section: `a` to `z`, `0` to `9` and `_`.
fn is_id(id: &str, max: usize) -> bool {
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    !id.is_empty() && id.len() <= max && id.bytes().all(plain)
}

/// A member that is a string of at most `max` bytes. When it is absent
/// that is an error if `required`.
fn text(check: &mut Check, map: &Map<'_>, name: &str, line: usize, max: usize) -> Option<String> {
    let Some(node) = map.get(name) else {
        check.error(Code::MissingField, line, Some(name));
        return None;
    };
    match node.string() {
        Ok(value) if value.len() <= max => Some(value.to_string()),
        Ok(_) => {
            check.error(Code::LimitExceeded, node.line, Some(name));
            None
        }
        Err(_) => {
            check.error(Code::InvalidType, node.line, Some(name));
            None
        }
    }
}

/// The optional `description`, which is empty when absent.
fn description(check: &mut Check, map: &Map<'_>) -> String {
    let Some(node) = map.get("description") else {
        return String::new();
    };
    match node.string() {
        Ok(value) if value.len() <= DESCRIPTION_MAX => value.to_string(),
        Ok(_) => {
            check.error(Code::LimitExceeded, node.line, Some("description"));
            String::new()
        }
        Err(_) => {
            check.error(Code::InvalidType, node.line, Some("description"));
            String::new()
        }
    }
}

fn order(check: &mut Check, map: &Map<'_>, line: usize) -> Option<u32> {
    let Some(node) = map.get("order") else {
        check.error(Code::MissingField, line, Some("order"));
        return None;
    };
    match node.integer(0, u32::MAX as i64) {
        Ok(value) => Some(value as u32),
        Err(_) => {
            check.error(Code::InvalidType, node.line, Some("order"));
            None
        }
    }
}

fn keywords(check: &mut Check, map: &Map<'_>, line: usize) -> Option<Vec<String>> {
    let Some(node) = map.get("keywords") else {
        check.error(Code::MissingField, line, Some("keywords"));
        return None;
    };
    let Ok(items) = node.list() else {
        check.error(Code::InvalidType, node.line, Some("keywords"));
        return None;
    };
    if items.len() > KEYWORDS_MAX {
        check.error(Code::LimitExceeded, node.line, Some("keywords"));
        return None;
    }

    let mut found = Vec::new();
    for item in items {
        match item.string() {
            Ok(word) if word.len() <= KEYWORD_MAX => found.push(word.to_string()),
            Ok(_) => check.error(Code::LimitExceeded, item.line, Some("keywords")),
            Err(_) => check.error(Code::InvalidType, item.line, Some("keywords")),
        }
    }
    Some(found)
}

fn apps_page(check: &mut Check, map: &Map<'_>) -> bool {
    let Some(node) = map.get("apps_page") else {
        return false;
    };
    node.boolean().unwrap_or_else(|_| {
        check.error(Code::InvalidType, node.line, Some("apps_page"));
        false
    })
}

fn page(check: &mut Check, node: &Node, before: &[Page]) -> Option<Page> {
    let Ok(map) = node.map() else {
        check.error(Code::InvalidType, node.line, None);
        return None;
    };
    check.unknown(&map, PAGE);

    let line = node.line;
    let id = text(check, &map, "id", line, usize::MAX);
    if let Some(id) = &id
        && (!is_id(id, PAGE_ID_MAX) || before.iter().any(|p| &p.id == id))
    {
        check.error(Code::InvalidPageId, line, Some(id));
    }

    let label = text(check, &map, "label", line, LABEL_MAX);
    let icon = text(check, &map, "icon", line, ICON_MAX);
    let description = description(check, &map);
    let (order, keywords) = (order(check, &map, line), keywords(check, &map, line));
    let apps_page = apps_page(check, &map);

    Some(Page {
        id: id?,
        label: label?,
        description,
        icon: icon?,
        keywords: keywords?,
        order: order?,
        apps_page,
        sections: sections(check, &map, line)?,
    })
}

fn sections(check: &mut Check, map: &Map<'_>, line: usize) -> Option<Vec<PageSection>> {
    let Some(node) = map.get("sections") else {
        check.error(Code::MissingField, line, Some("sections"));
        return None;
    };
    let Ok(items) = node.list() else {
        check.error(Code::InvalidType, node.line, Some("sections"));
        return None;
    };

    let mut found: Vec<PageSection> = Vec::new();
    for item in items {
        if let Some(section) = section(check, item, &found) {
            found.push(section);
        }
    }
    Some(found)
}

fn section(check: &mut Check, node: &Node, before: &[PageSection]) -> Option<PageSection> {
    let Ok(map) = node.map() else {
        check.error(Code::InvalidType, node.line, None);
        return None;
    };
    check.unknown(&map, SECTION);

    let line = node.line;
    let id = text(check, &map, "id", line, usize::MAX);
    if let Some(id) = &id
        && (!is_id(id, SECTION_ID_MAX) || before.iter().any(|s| &s.id == id))
    {
        check.error(Code::InvalidSectionId, line, Some(id));
    }

    let label = text(check, &map, "label", line, LABEL_MAX);
    Some(PageSection {
        id: id?,
        label: label?,
        order: order(check, &map, line)?,
    })
}
