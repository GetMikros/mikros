//! The root pages of the Settings app, in the file `pages.yaml` of the
//! system image (MIKSPEC-0107.R9): the pages and their sections, which a
//! catalog (MIKSPEC-0107.R15) and the translations of the root pages
//! (MIKSPEC-0108.R12) are built from.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use mikros_yaml::Node;

/// A section of a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSection {
    pub id: String,
    pub label: String,
    pub order: Option<u32>,
}

/// A root page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub id: String,
    pub label: String,
    pub description: String,
    pub icon: String,
    pub keywords: Vec<String>,
    pub order: Option<u32>,
    pub apps_page: bool,
    pub sections: Vec<PageSection>,
}

impl Page {
    /// The ids of the page and of its sections in a translation file.
    fn ids(&self) -> impl Iterator<Item = String> + '_ {
        let page = alloc::format!("page:{}", self.id);
        let sections = self
            .sections
            .iter()
            .map(|s| alloc::format!("section:{}/{}", self.id, s.id));
        core::iter::once(page).chain(sections)
    }
}

/// The ids in a translation file of the pages, and of the sections of
/// them.
pub fn ids(pages: &[Page]) -> Vec<String> {
    pages.iter().flat_map(Page::ids).collect()
}

/// The pages of the file `bytes`: a map with the list `pages`. A member
/// that the file does not know is ignored. None when the file is not YAML
/// or a page or a section does not have an `id`, or has a member of the
/// wrong type.
pub fn parse(bytes: &[u8]) -> Option<Vec<Page>> {
    let root = mikros_yaml::parse(bytes).ok()?;
    let list = match root.map().ok()?.get("pages") {
        Some(node) => node.list().ok()?,
        None => return Some(Vec::new()),
    };
    list.iter().map(page).collect()
}

fn text(node: Option<&Node>) -> Option<String> {
    match node {
        Some(node) => Some(node.string().ok()?.to_string()),
        None => Some(String::new()),
    }
}

fn order(node: Option<&Node>) -> Option<Option<u32>> {
    match node {
        Some(node) => Some(Some(node.integer(0, u32::MAX as i64).ok()? as u32)),
        None => Some(None),
    }
}

fn page(node: &Node) -> Option<Page> {
    let map = node.map().ok()?;
    let id = map.get("id")?.string().ok()?.to_string();
    let keywords = match map.get("keywords") {
        Some(list) => list
            .list()
            .ok()?
            .iter()
            .map(|k| Some(k.string().ok()?.to_string()))
            .collect::<Option<Vec<String>>>()?,
        None => Vec::new(),
    };

    let sections = match map.get("sections") {
        Some(list) => list
            .list()
            .ok()?
            .iter()
            .map(section)
            .collect::<Option<Vec<PageSection>>>()?,
        None => Vec::new(),
    };
    let apps_page = match map.get("apps_page") {
        Some(node) => node.boolean().ok()?,
        None => false,
    };

    Some(Page {
        id,
        label: text(map.get("label"))?,
        description: text(map.get("description"))?,
        icon: text(map.get("icon"))?,
        keywords,
        order: order(map.get("order"))?,
        apps_page,
        sections,
    })
}

fn section(node: &Node) -> Option<PageSection> {
    let map = node.map().ok()?;
    Some(PageSection {
        id: map.get("id")?.string().ok()?.to_string(),
        label: text(map.get("label"))?,
        order: order(map.get("order"))?,
    })
}
