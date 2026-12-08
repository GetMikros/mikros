//! Building the catalog from the schemas (MIKSPEC-0107.R15,
//! MIKSPEC-0107.R20, MIKSPEC-0107.R19). The function is pure: what it reads
//! is in `Input`, and the same input gives the same catalog.

use super::catalog::*;
use super::{ALL_USERS, Engine};
use mikros_schema::{Choices, Entry, Kind, Page, Schema, Setting, split_place};
use std::collections::{BTreeMap, BTreeSet};

/// The schema of one owner, which applies to every user.
pub struct Owner<'a> {
    pub name: &'a str,
    pub schema: &'a Schema,
    /// Whether the schema is first-party (MIKSPEC-0107.R1).
    pub first_party: bool,
}

/// What the catalog is built from.
pub struct Input<'a> {
    pub version: u64,
    /// The pages of `pages.yaml`, none while the file is missing or ignored
    /// (MIKSPEC-0107.R20).
    pub pages: Option<&'a [Page]>,
    /// The owners in the order of the names of their files: the
    /// first-party ones as `<owner>.yaml` and the others after them.
    pub owners: Vec<Owner<'a>>,
    /// The tags of the translation files that were kept, once each.
    pub languages: Vec<String>,
    /// The label and the icon of the page of a third-party schema that has
    /// no `name` and no `page` entry, from the owner.
    pub fallback: &'a dyn Fn(&str) -> (String, String),
}

/// What an item of a section is.
enum Item<'a> {
    Setting(&'a Setting),
    Expander(&'a Entry),
    Note(&'a Entry),
    Link(&'a Entry),
}

/// An item and where it is placed, with what orders it: the items that
/// have an `order` come first, by it, then the files by name and the order
/// of the file (MIKSPEC-0107.R9, MIKSPEC-0107.R19).
struct Placed<'a> {
    owner: &'a str,
    page: String,
    section: String,
    /// The id of the expander that a setting joins.
    expander: String,
    order: Option<u32>,
    file: usize,
    seq: usize,
    item: Item<'a>,
}

impl Placed<'_> {
    fn sort_key(&self) -> (bool, u32, usize, usize) {
        let order = self.order;
        (order.is_none(), order.unwrap_or(0), self.file, self.seq)
    }
}

/// The page of a third-party schema: its sections in order, and the
/// section `other` last when a setting needs it.
struct Apps {
    owner: String,
    page: PageDef,
    sections: Vec<(String, String)>,
}

/// The path of a full key after its owner, whose first segment names the
/// section that the service makes (MIKSPEC-0107.R9).
fn first_segment<'k>(owner: &str, key: &'k str) -> &'k str {
    let rest = key.strip_prefix(owner).and_then(|p| p.strip_prefix('/'));
    let path = rest.unwrap_or(key);
    path.split('/').next().unwrap_or(path)
}

fn empty_option(value: &str) -> OptionDef {
    OptionDef {
        value: value.to_owned(),
        label: String::new(),
        description: String::new(),
        image: String::new(),
        light: String::new(),
        dark: String::new(),
    }
}

/// The options of a setting that the schema lists, or its named colours.
fn options_of(setting: &Setting) -> Vec<OptionDef> {
    let opt = |o: &mikros_schema::Opt| OptionDef {
        label: o.label.clone(),
        description: o.description.clone().unwrap_or_default(),
        image: o.image.clone().unwrap_or_default(),
        light: o.light.clone().unwrap_or_default(),
        dark: o.dark.clone().unwrap_or_default(),
        ..empty_option(&o.value)
    };
    match (&setting.choices, &setting.def.kind) {
        (Some(Choices::Listed(list)), _) => list.iter().map(opt).collect(),
        (_, Kind::Color { names, .. }) => names.iter().map(|n| empty_option(n)).collect(),
        _ => Vec::new(),
    }
}

type Bounds = ([Option<f64>; 3], [Option<u32>; 3]);

/// The type of a setting, and its numeric bounds and its counts as the
/// catalog gives them: `[min, max, step]` and `[max_length, min_count,
/// max_count]`.
fn bounds(kind: &Kind) -> (ValueType, Bounds) {
    let none = ([None; 3], [None; 3]);
    match kind {
        Kind::Bool => (ValueType::Bool, none),
        Kind::Int { min, max, step } => {
            let f = |v: &Option<i64>| v.map(|v| v as f64);
            (ValueType::Int, ([f(min), f(max), f(step)], [None; 3]))
        }
        Kind::Number { min, max, step } => (ValueType::Number, ([*min, *max, *step], [None; 3])),

        Kind::String { max_length } => (
            ValueType::String,
            ([None; 3], [Some(*max_length as u32), None, None]),
        ),
        Kind::Enum { .. } => (ValueType::Enum, none),
        Kind::MultiEnum {
            min_count,
            max_count,
            ..
        } => {
            let counts = [None, Some(*min_count as u32), Some(*max_count as u32)];
            (ValueType::MultiEnum, ([None; 3], counts))
        }
        Kind::Color { .. } => (ValueType::Color, none),
    }
}

fn options_from(setting: &Setting) -> Option<OptionsFrom> {
    match &setting.choices {
        Some(Choices::Folder { path, pattern }) => Some(OptionsFrom::Folder {
            path: path.clone(),
            pattern: pattern.clone(),
        }),
        Some(Choices::Owner { protocol, method }) => Some(OptionsFrom::Owner {
            protocol: protocol.clone(),
            method: method.clone(),
        }),
        _ => None,
    }
}

/// Where a setting is drawn.
struct Spot {
    page: String,
    section: String,
    expander: String,
    order: Option<u32>,
}

/// The definition of a setting, with where it is drawn.
fn setting_def(setting: &Setting, spot: Spot) -> SettingDef {
    let def = &setting.def;
    let (kind, ([min, max, step], [max_length, min_count, max_count])) = bounds(&def.kind);
    let text = |t: &Option<String>| t.clone().unwrap_or_default();

    SettingDef {
        key: def.key.clone(),
        kind,
        scope: def.scope,
        protection: def.protection,
        hidden: def.hidden,
        view: setting.view,
        label: text(&setting.label),
        description: text(&setting.description),
        unit: text(&setting.unit),

        min,
        max,
        step,
        max_length,
        min_count,
        max_count,

        options: options_of(setting),
        custom: matches!(def.kind, Kind::Color { custom: true, .. }),
        default: def.default.clone(),
        keywords: setting.keywords.clone(),
        enabled_when: setting.enabled_when.clone(),
        owner_method: setting.owner_method.clone(),

        page: spot.page,
        section: spot.section,
        expander: spot.expander,
        order: spot.order,
        options_from: options_from(setting),
    }
}

/// The page and the section that `place` names in the file of `owner`:
/// `<page>/<section>` of the pages that were read in a first-party file, and
/// a section of the page `apps/<owner>` in another. Empty when there is none
/// (MIKSPEC-0107.R20).
fn location(owner: &Owner<'_>, pages_read: bool, place: Option<&str>) -> (String, String) {
    let none = (String::new(), String::new());
    let Some(place) = place else {
        return none;
    };
    match split_place(place, owner.first_party) {
        Some((Some(page), section)) if pages_read => (page.to_owned(), section.to_owned()),
        Some((None, section)) => (format!("apps/{}", owner.name), section.to_owned()),
        _ => none,
    }
}

/// The id, the place and the `order` of an entry of `layout`, when it has
/// them.
fn entry_parts(entry: &Entry) -> Option<(&str, Option<&str>, Option<u32>)> {
    match entry {
        Entry::Page { .. } => None,
        Entry::Expander {
            id, place, order, ..
        }
        | Entry::Note {
            id, place, order, ..
        } => Some((id, place.as_deref(), *order)),
        Entry::Link {
            page, place, order, ..
        } => Some((page, place.as_deref(), *order)),
    }
}

/// The expander with `id` in the layout of a schema.
fn expander_place<'a>(schema: &'a Schema, id: &str) -> Option<&'a str> {
    let entries = schema.layout.as_deref().unwrap_or_default();
    entries.iter().find_map(|e| match e {
        Entry::Expander { id: i, place, .. } if i == id => place.as_deref(),
        _ => None,
    })
}

/// The id of the section that a third-party schema without a place for a
/// setting draws it in (MIKSPEC-0107.R9).
const OTHER: &str = "other";

/// The sections of the page of a third-party schema: those of its `page`
/// entry in the order that MIKSPEC-0107.R9 gives, or else one for each first
/// segment of the path of a setting that is not hidden, by its first
/// appearance (MIKSPEC-0107.R19).
fn made_sections(owner: &Owner<'_>) -> Vec<(String, String)> {
    let entries = owner.schema.layout.as_deref().unwrap_or_default();
    let page = entries.iter().find_map(|e| match e {
        Entry::Page { sections, .. } if !sections.is_empty() => Some(sections),
        _ => None,
    });
    if let Some(sections) = page {
        let mut list: Vec<_> = sections.iter().enumerate().collect();
        list.sort_by_key(|(i, s)| (s.order.is_none(), s.order.unwrap_or(0), *i));
        return list
            .into_iter()
            .map(|(_, s)| (s.id.clone(), s.label.clone()))
            .collect();
    }

    let mut found: Vec<(String, String)> = Vec::new();
    for setting in owner.schema.settings.iter().filter(|s| !s.def.hidden) {
        let segment = first_segment(owner.name, &setting.def.key);
        if !found.iter().any(|(id, _)| id == segment) {
            found.push((segment.to_owned(), segment.to_owned()));
        }
    }
    found
}

/// The page of a third-party schema (MIKSPEC-0107.R9, MIKSPEC-0107.R16): the
/// label and the icon of its `page` entry, or else the `name` and the `icon`
/// of the schema, or else what `fallback` gives for the owner.
fn apps_page(owner: &Owner<'_>, fallback: &dyn Fn(&str) -> (String, String)) -> Apps {
    let schema = owner.schema;
    let entries = schema.layout.as_deref().unwrap_or_default();
    let entry = entries.iter().find_map(|e| match e {
        Entry::Page { label, icon, .. } => Some((label.clone(), icon.clone())),
        _ => None,
    });
    let (label, icon) = entry.unwrap_or_default();
    let (fallback_label, fallback_icon) = fallback(owner.name);

    let pick = |own: String, schema: &Option<String>, fallback: String| {
        if !own.is_empty() {
            return own;
        }
        schema.clone().filter(|s| !s.is_empty()).unwrap_or(fallback)
    };
    let page = PageDef {
        id: format!("apps/{}", owner.name),
        label: pick(label, &schema.name, fallback_label),
        description: String::new(),
        icon: pick(icon, &schema.icon, fallback_icon),
        keywords: Vec::new(),
        order: 0,
        apps_page: false,
    };
    Apps {
        owner: owner.name.to_owned(),
        page,
        sections: made_sections(owner),
    }
}

/// Where a setting of a third-party schema is drawn: the section that its
/// `place` names, else the one that is made for the first segment of its
/// path when the file has no `layout`, else `other`, which a hidden setting
/// does not need (MIKSPEC-0107.R9).
fn apps_section(owner: &Owner<'_>, setting: &Setting) -> String {
    if let Some(place) = &setting.place {
        return place.clone();
    }
    match (owner.schema.layout.is_some(), setting.def.hidden) {
        (_, true) => String::new(),
        (false, false) => first_segment(owner.name, &setting.def.key).to_owned(),
        (true, false) => OTHER.to_owned(),
    }
}

/// The page and the section of a setting, and the expander that it joins.
fn spot_of(owner: &Owner<'_>, pages_read: bool, setting: &Setting) -> (String, String) {
    let joined = setting.expander.as_deref();
    let place = match joined {
        Some(id) => expander_place(owner.schema, id),
        None => setting.place.as_deref(),
    };
    if joined.is_none() && setting.place.is_none() && !owner.first_party {
        return (format!("apps/{}", owner.name), apps_section(owner, setting));
    }
    location(owner, pages_read, place)
}

/// The items of one schema with where they are placed.
fn place_owner<'a>(owner: &'a Owner<'a>, file: usize, pages_read: bool) -> Vec<Placed<'a>> {
    let schema = owner.schema;
    let mut placed = Vec::new();

    for (seq, setting) in schema.settings.iter().enumerate() {
        let (page, section) = spot_of(owner, pages_read, setting);
        placed.push(Placed {
            owner: owner.name,
            page,
            section,
            expander: setting.expander.clone().unwrap_or_default(),
            order: setting.order,
            file,
            seq,
            item: Item::Setting(setting),
        });
    }

    let entries = schema.layout.as_deref().unwrap_or_default();
    for (i, entry) in entries.iter().enumerate() {
        let Some((_, place, order)) = entry_parts(entry) else {
            continue;
        };
        let (page, section) = location(owner, pages_read, place);
        let item = match entry {
            Entry::Expander { .. } => Item::Expander(entry),
            Entry::Note { .. } => Item::Note(entry),
            _ => Item::Link(entry),
        };
        placed.push(Placed {
            owner: owner.name,
            page,
            section,
            expander: String::new(),
            order,
            file,
            seq: schema.settings.len() + i,
            item,
        });
    }
    placed
}

/// The catalog of `input` (MIKSPEC-0108.R25).
pub fn build(input: &Input<'_>) -> Catalog {
    let pages_read = input.pages.is_some();
    let mut catalog = Catalog {
        version: input.version,
        languages: input.languages.clone(),
        ..Catalog::default()
    };
    root_pages(&mut catalog, input.pages.unwrap_or_default());

    let mut placed = Vec::new();
    let mut apps = Vec::new();
    for (file, owner) in input.owners.iter().enumerate() {
        placed.extend(place_owner(owner, file, pages_read));
        if !owner.first_party {
            apps.push(apps_page(owner, input.fallback));
        }
    }

    // The pages of the third-party schemas follow those of the file, in the
    // order of their owners compared byte by byte (MIKSPEC-0107.R20).
    apps.sort_by(|a, b| a.owner.cmp(&b.owner));
    for page in apps {
        let other = placed
            .iter()
            .any(|p| p.page == page.page.id && p.section == OTHER);
        add_apps_page(&mut catalog, page, other);
    }
    fill_items(&mut catalog, &placed);
    catalog
}

/// The pages of `pages.yaml` and their sections, whose `order` is their
/// position (MIKSPEC-0107.R20).
fn root_pages(catalog: &mut Catalog, pages: &[Page]) {
    for page in pages {
        catalog.pages.push(PageDef {
            id: page.id.clone(),
            label: page.label.clone(),
            description: page.description.clone(),
            icon: page.icon.clone(),
            keywords: page.keywords.clone(),
            order: catalog.pages.len() as u32,
            apps_page: page.apps_page,
        });
        for (at, section) in page.sections.iter().enumerate() {
            catalog.sections.push(SectionDef {
                page: page.id.clone(),
                id: section.id.clone(),
                label: section.label.clone(),
                order: at as u32,
            });
        }
    }
}

/// The page of a third-party schema, with `other` as its last section when
/// a setting is drawn there.
fn add_apps_page(catalog: &mut Catalog, apps: Apps, other: bool) {
    let mut sections = apps.sections;
    if other {
        sections.push((OTHER.to_owned(), "Other".to_owned()));
    }
    let mut page = apps.page;
    page.order = catalog.pages.len() as u32;
    for (at, (id, label)) in sections.into_iter().enumerate() {
        let order = at as u32;
        catalog.sections.push(SectionDef {
            page: page.id.clone(),
            id,
            label,
            order,
        });
    }
    catalog.pages.push(page);
}

/// The position of each item that is drawn: in its section, or among the
/// settings of its expander (MIKSPEC-0107.R19). A hidden setting has none.
fn positions(placed: &[Placed<'_>]) -> BTreeMap<(usize, usize), u32> {
    type Group = (String, String, String, String);
    let mut groups: BTreeMap<Group, Vec<&Placed<'_>>> = BTreeMap::new();
    for p in placed {
        let hidden = matches!(p.item, Item::Setting(s) if s.def.hidden);
        if hidden {
            continue;
        }
        let owner = if p.expander.is_empty() { "" } else { p.owner };
        let group = (
            p.page.clone(),
            p.section.clone(),
            owner.to_owned(),
            p.expander.clone(),
        );
        groups.entry(group).or_default().push(p);
    }

    let mut found = BTreeMap::new();
    for items in groups.values_mut() {
        items.sort_by_key(|p| p.sort_key());
        for (at, p) in items.iter().enumerate() {
            found.insert((p.file, p.seq), at as u32);
        }
    }
    found
}

/// The expanders, the notes, the links and the settings of the catalog.
fn fill_items(catalog: &mut Catalog, placed: &[Placed<'_>]) {
    let at = positions(placed);
    for p in placed {
        let order = at.get(&(p.file, p.seq)).copied();
        match &p.item {
            Item::Setting(setting) => {
                let spot = Spot {
                    page: p.page.clone(),
                    section: p.section.clone(),
                    expander: p.expander.clone(),
                    order,
                };
                catalog.settings.push(setting_def(setting, spot));
            }
            item => push_entry(catalog, p, item, order.unwrap_or(0)),
        }
    }
}

/// The expander, the note or the link of an entry of `layout`.
fn push_entry(catalog: &mut Catalog, p: &Placed<'_>, item: &Item<'_>, order: u32) {
    let (page, section) = (p.page.clone(), p.section.clone());
    match item {
        Item::Expander(Entry::Expander {
            id,
            label,
            icon,
            open,
            summary_keys,
            enabled_when,
            ..
        }) => catalog.expanders.push(ExpanderDef {
            page,
            section,
            id: id.clone(),
            label: label.clone(),
            icon: icon.clone(),
            open: *open,
            summary_keys: summary_keys.clone(),
            enabled_when: enabled_when.clone(),
            order,
        }),

        Item::Note(Entry::Note {
            id,
            level,
            icon,
            label,
            ..
        }) => catalog.notes.push(NoteDef {
            page,
            section,
            id: id.clone(),
            level: match level {
                mikros_schema::NoteLevel::Info => NoteLevel::Info,
                mikros_schema::NoteLevel::Warning => NoteLevel::Warning,
            },
            icon: icon.clone(),
            label: label.clone(),
            order,
        }),

        Item::Link(Entry::Link {
            page: target,
            label,
            ..
        }) => catalog.links.push(LinkDef {
            page,
            section,
            target: target.clone(),
            label: label.clone(),
            order,
        }),
        _ => {}
    }
}

/// The most bytes of the name of a manifest that a page takes
/// (MIKSPEC-0107.R21).
const NAME_MAX: usize = 160;

/// `text` cut at a character boundary to at most `max` bytes.
fn cut(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

impl Engine {
    /// The catalog of every schema that applies to every user, with the
    /// version that the store holds (MIKSPEC-0108.R25, MIKSPEC-0107.R19).
    pub fn catalog(&self) -> Catalog {
        self.catalog_at(self.store.catalog_version)
    }

    /// The catalog with the version `version`.
    pub(super) fn catalog_at(&self, version: u64) -> Catalog {
        let mut owners: Vec<Owner<'_>> = Vec::new();
        let mut languages: BTreeSet<String> = self.system_l10n.keys().cloned().collect();

        for (name, list) in &self.schemas {
            let Some(record) = list.iter().find(|r| r.user == ALL_USERS) else {
                continue;
            };
            let Some(schema) = &record.parsed else {
                continue;
            };
            languages.extend(record.translations.iter().map(|(tag, _)| tag.clone()));
            let first_party = record.first_party;
            owners.push(Owner {
                name,
                schema,
                first_party,
            });
        }

        // The first-party files come first, by their names, and the others
        // by owner (MIKSPEC-0107.R19).
        owners.sort_by_key(|o| match o.first_party {
            true => (false, format!("{}.yaml", o.name)),
            false => (true, o.name.to_owned()),
        });

        let manifests: BTreeMap<&str, (&str, &str)> = self
            .schemas
            .iter()
            .filter_map(|(owner, list)| {
                let record = list.iter().find(|r| r.user == ALL_USERS)?;
                Some((owner.as_str(), (record.name.as_str(), record.icon.as_str())))
            })
            .collect();
        // The name and the icon of the manifest, and else the owner and no
        // icon (MIKSPEC-0107.R21).
        let fallback = |owner: &str| {
            let (name, icon) = manifests.get(owner).copied().unwrap_or_default();
            let name = cut(name, NAME_MAX);
            let name = if name.is_empty() { owner } else { name };
            (name.to_owned(), icon.to_owned())
        };
        build(&Input {
            version,
            pages: self.pages.as_deref(),
            owners,
            languages: languages.into_iter().collect(),
            fallback: &fallback,
        })
    }
}
