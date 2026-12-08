//! The catalog of the settings in plain Rust: the tables of the type
//! `Catalog` of MIKSPEC-0107.R15 with the same members, so that the service
//! copies each field to the message and nothing else is left to it
//! (MIKSPEC-0108.R25). The catalog is built in `build`.

use mikros_schema::{Condition, OwnerMethod, Protection, Scope, View};

pub use mikros_schema::Value;

/// The type of a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueType {
    Bool,
    Int,
    Number,
    String,
    Enum,
    MultiEnum,
    Color,
}

/// One option of an enumeration, or one named colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionDef {
    pub value: String,
    pub label: String,
    pub description: String,
    pub image: String,
    pub light: String,
    pub dark: String,
}

/// Where the options of a setting come from when the schema does not list
/// them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionsFrom {
    Folder { path: String, pattern: String },
    Owner { protocol: String, method: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct SettingDef {
    /// The full key.
    pub key: String,
    pub kind: ValueType,
    pub scope: Scope,
    pub protection: Protection,
    pub hidden: bool,
    pub view: View,

    pub label: String,
    pub description: String,
    pub unit: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub max_length: Option<u32>,
    pub min_count: Option<u32>,
    pub max_count: Option<u32>,

    pub options: Vec<OptionDef>,
    pub custom: bool,
    pub default: Value,
    pub keywords: Vec<String>,
    pub enabled_when: Option<Condition>,
    pub owner_method: Option<OwnerMethod>,
    /// The page and the section where it is drawn, empty when it is not
    /// placed. The id of the expander that it joins, empty when it joins
    /// none.
    pub page: String,
    pub section: String,
    pub expander: String,
    /// Its position in its section or its expander, none for a hidden
    /// setting (MIKSPEC-0107.R19).
    pub order: Option<u32>,
    pub options_from: Option<OptionsFrom>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageDef {
    pub id: String,
    pub label: String,
    pub description: String,
    pub icon: String,
    pub keywords: Vec<String>,
    pub order: u32,
    pub apps_page: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionDef {
    pub page: String,
    pub id: String,
    pub label: String,
    pub order: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExpanderDef {
    pub page: String,
    pub section: String,
    pub id: String,
    pub label: String,
    pub icon: String,
    pub open: bool,
    pub summary_keys: Vec<String>,
    pub enabled_when: Option<Condition>,
    pub order: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteLevel {
    Info,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteDef {
    pub page: String,
    pub section: String,
    pub id: String,
    pub level: NoteLevel,
    pub icon: String,
    pub label: String,
    pub order: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkDef {
    pub page: String,
    pub section: String,
    pub target: String,
    pub label: String,
    pub order: u32,
}

/// The catalog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    pub version: u64,
    pub pages: Vec<PageDef>,
    pub sections: Vec<SectionDef>,
    pub expanders: Vec<ExpanderDef>,
    pub notes: Vec<NoteDef>,
    pub links: Vec<LinkDef>,
    pub settings: Vec<SettingDef>,
    pub languages: Vec<String>,
}
