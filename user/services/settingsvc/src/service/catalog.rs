//! The catalog of the engine as the message of `GetCatalog` has it
//! (MIKSPEC-0107.R15, MIKSPEC-0108.R29): each member is copied, and a text
//! that is empty, a flag that is false and a list that is empty are left
//! out of the table.

use super::convert::{protection_out, scope_out, value_out};
use mikros_prefs::engine::catalog::{
    Catalog, ExpanderDef, LinkDef, NoteDef, NoteLevel, OptionDef, OptionsFrom, PageDef, SectionDef,
    SettingDef, ValueType,
};
use mikros_rt::interfaces::mikros::settings as wire;
use mikros_schema::{Condition, OwnerMethod, View};

fn text(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

fn flag(b: bool) -> Option<bool> {
    b.then_some(true)
}

fn list<T, U>(items: &[T], f: impl Fn(&T) -> U) -> Option<Vec<U>> {
    (!items.is_empty()).then(|| items.iter().map(f).collect())
}

fn value_type(kind: ValueType) -> wire::ValueType {
    match kind {
        ValueType::Bool => wire::ValueType::Bool,
        ValueType::Int => wire::ValueType::Int,
        ValueType::Number => wire::ValueType::Number,
        ValueType::String => wire::ValueType::String,
        ValueType::Enum => wire::ValueType::Enum,
        ValueType::MultiEnum => wire::ValueType::MultiEnum,
        ValueType::Color => wire::ValueType::Color,
    }
}

fn view(view: View) -> wire::View {
    match view {
        View::Switch => wire::View::Switch,
        View::Checkbox => wire::View::Checkbox,
        View::SliderValue => wire::View::SliderValue,
        View::Slider => wire::View::Slider,
        View::Stepper => wire::View::Stepper,
        View::Dropdown => wire::View::Dropdown,
        View::Radio => wire::View::Radio,
        View::Cards => wire::View::Cards,
        View::ImageCards => wire::View::ImageCards,
        View::Checkboxes => wire::View::Checkboxes,
        View::Text => wire::View::Text,
        View::Multiline => wire::View::Multiline,
        View::Swatches => wire::View::Swatches,
    }
}

fn option(o: &OptionDef) -> wire::OptionDef {
    wire::OptionDef {
        value: text(&o.value),
        label: text(&o.label),
        description: text(&o.description),
        image: text(&o.image),
        light: text(&o.light),
        dark: text(&o.dark),
    }
}

fn condition(c: &Condition) -> wire::Condition {
    wire::Condition {
        key: text(&c.key),
        equals: c.equals.as_ref().map(value_out),
        not_equals: c.not_equals.as_ref().map(value_out),
    }
}

fn owner_method(m: &OwnerMethod) -> wire::OwnerMethod {
    wire::OwnerMethod {
        protocol: text(&m.protocol),
        get: text(&m.get),
        set: text(&m.set),
        permission: text(&m.permission),
    }
}

fn options_from(o: &OptionsFrom) -> wire::OptionsFrom {
    match o {
        OptionsFrom::Folder { path, pattern } => wire::OptionsFrom {
            kind: Some(wire::OptionsKind::Folder),
            path: text(path),
            pattern: text(pattern),
            ..Default::default()
        },
        OptionsFrom::Owner { protocol, method } => wire::OptionsFrom {
            kind: Some(wire::OptionsKind::Owner),
            protocol: text(protocol),
            method: text(method),
            ..Default::default()
        },
    }
}

fn setting(s: &SettingDef) -> wire::SettingDef {
    wire::SettingDef {
        key: text(&s.key),
        r#type: Some(value_type(s.kind)),
        scope: Some(scope_out(s.scope)),
        protection: Some(protection_out(s.protection)),
        hidden: flag(s.hidden),
        view: Some(view(s.view)),

        label: text(&s.label),
        description: text(&s.description),
        unit: text(&s.unit),
        min: s.min,
        max: s.max,
        step: s.step,
        max_length: s.max_length,
        min_count: s.min_count,
        max_count: s.max_count,

        options: list(&s.options, option),
        custom: flag(s.custom),
        default: Some(value_out(&s.default)),
        keywords: list(&s.keywords, String::clone),
        enabled_when: s.enabled_when.as_ref().map(condition),
        owner_method: s.owner_method.as_ref().map(owner_method),
        page: text(&s.page),
        section: text(&s.section),
        expander: text(&s.expander),
        order: s.order,
        options_from: s.options_from.as_ref().map(options_from),
    }
}

fn page(p: &PageDef) -> wire::PageDef {
    wire::PageDef {
        id: text(&p.id),
        label: text(&p.label),
        description: text(&p.description),
        icon: text(&p.icon),
        keywords: list(&p.keywords, String::clone),
        order: Some(p.order),
        apps_page: flag(p.apps_page),
    }
}

fn section(s: &SectionDef) -> wire::SectionDef {
    wire::SectionDef {
        page: text(&s.page),
        id: text(&s.id),
        label: text(&s.label),
        order: Some(s.order),
    }
}

fn expander(e: &ExpanderDef) -> wire::ExpanderDef {
    wire::ExpanderDef {
        page: text(&e.page),
        section: text(&e.section),
        id: text(&e.id),
        label: text(&e.label),
        icon: text(&e.icon),
        open: flag(e.open),
        summary_keys: list(&e.summary_keys, String::clone),
        enabled_when: e.enabled_when.as_ref().map(condition),
        order: Some(e.order),
    }
}

fn note(n: &NoteDef) -> wire::NoteDef {
    wire::NoteDef {
        page: text(&n.page),
        section: text(&n.section),
        id: text(&n.id),
        level: Some(match n.level {
            NoteLevel::Info => wire::NoteLevel::Info,
            NoteLevel::Warning => wire::NoteLevel::Warning,
        }),
        icon: text(&n.icon),
        label: text(&n.label),
        order: Some(n.order),
    }
}

fn link(l: &LinkDef) -> wire::LinkDef {
    wire::LinkDef {
        page: text(&l.page),
        section: text(&l.section),
        target: text(&l.target),
        label: text(&l.label),
        order: Some(l.order),
    }
}

/// The catalog as its message has it.
pub fn catalog_out(c: &Catalog) -> wire::Catalog {
    wire::Catalog {
        version: Some(c.version),
        pages: list(&c.pages, page),
        sections: list(&c.sections, section),
        expanders: list(&c.expanders, expander),
        notes: list(&c.notes, note),
        links: list(&c.links, link),
        settings: list(&c.settings, setting),
        languages: list(&c.languages, String::clone),
    }
}

/// The bytes of the catalog `c`, which are none when it does not fit the
/// bounds of its type.
pub fn encode(c: &Catalog) -> Option<Vec<u8>> {
    catalog_out(c).encode_value().ok()
}
