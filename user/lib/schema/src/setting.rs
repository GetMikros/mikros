//! One setting of a schema file (MIKSPEC-0107.R2 to MIKSPEC-0107.R8,
//! MIKSPEC-0107.R10).

use crate::key::Key;
use crate::kinds::Type;
use crate::members;
use crate::options::{Choices, Sets};
use crate::problem::Code;
use crate::read::Reader;
use crate::value::{Definition, Kind, Protection, Scope, Value};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use mikros_yaml::{Map, Node, Style, Value as Yaml};

/// How a setting is drawn (MIKSPEC-0107.R7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Switch,
    Checkbox,
    SliderValue,
    Slider,
    Stepper,
    Dropdown,
    Radio,
    Cards,
    ImageCards,
    Checkboxes,
    Text,
    Multiline,
    Swatches,
}

impl View {
    fn named(name: &str) -> Option<View> {
        Some(match name {
            "switch" => View::Switch,
            "checkbox" => View::Checkbox,
            "slider_value" => View::SliderValue,
            "slider" => View::Slider,
            "stepper" => View::Stepper,
            "dropdown" => View::Dropdown,
            "radio" => View::Radio,
            "cards" => View::Cards,
            "image_cards" => View::ImageCards,
            "checkboxes" => View::Checkboxes,
            "text" => View::Text,
            "multiline" => View::Multiline,
            "swatches" => View::Swatches,
            _ => return None,
        })
    }

    /// The views of a type, of which the first is the one that a setting
    /// has when it names none.
    pub fn allowed(kind: &Kind) -> &'static [View] {
        match kind {
            Kind::Bool => &[View::Switch, View::Checkbox],
            Kind::Int { .. } | Kind::Number { .. } => {
                &[View::SliderValue, View::Slider, View::Stepper]
            }
            Kind::Enum { .. } => &[View::Dropdown, View::Radio, View::Cards, View::ImageCards],
            Kind::MultiEnum { .. } => &[View::Checkboxes, View::Cards],
            Kind::String { .. } => &[View::Text, View::Multiline],
            Kind::Color { .. } => &[View::Swatches],
        }
    }
}

/// The method that keeps the value of an owner-backed setting
/// (MIKSPEC-0107.R6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerMethod {
    pub protocol: String,
    pub get: String,
    pub set: String,
    pub permission: String,
}

/// When a setting is enabled (MIKSPEC-0107.R10).
#[derive(Clone, Debug, PartialEq)]
pub struct Condition {
    pub key: String,
    pub equals: Option<Value>,
    pub not_equals: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub def: Definition,
    pub view: View,
    pub label: Option<String>,
    pub description: Option<String>,
    pub unit: Option<String>,
    pub keywords: Vec<String>,
    pub choices: Option<Choices>,
    pub owner_method: Option<OwnerMethod>,
    pub since: Option<u64>,
    pub renamed_from: Option<Key>,
    pub deprecated: bool,
    /// `place`, as written.
    pub place: Option<String>,
    pub expander: Option<String>,
    pub enabled_when: Option<Condition>,
    pub order: Option<u32>,
    pub line: usize,
}

impl Reader<'_> {
    /// The key that `text` writes, relative to the owner or in full.
    pub fn setting_key(&mut self, text: &str, line: usize) -> Option<Key> {
        // The first segment of a full key is the owner, an app ID, which has
        // a `.`, and no segment of a path has.
        let first = text.split('/').next().unwrap_or("");
        let inside = text
            .strip_prefix(self.owner)
            .and_then(|t| t.strip_prefix('/'));
        if first.contains('.') && inside.is_none() {
            self.problem(Code::KeyOutsideOwnerNamespace, line, Some(text));
            return None;
        }

        match Key::parse(text, Some(self.owner)) {
            Ok(key) => Some(key),
            Err(_) => {
                self.problem(Code::InvalidKey, line, Some(text));
                None
            }
        }
    }

    /// The setting that `node` declares, or none when it has an error,
    /// which is reported.
    pub fn setting(&mut self, node: &Node, sets: &Sets) -> Option<Setting> {
        let before = self.problems.len();
        let setting = self.setting_inside(node, sets);
        let broken = self.problems[before..].iter().any(|p| !p.warning);
        setting.filter(|_| !broken)
    }

    fn setting_inside(&mut self, node: &Node, sets: &Sets) -> Option<Setting> {
        let map = self.map(node, None)?;
        self.check_members(&map, &members::setting(), None);
        let text = self.required_text(&map, "key", node.line, None)?;
        let key = self.setting_key(&text, node.line)?;
        let name = Some(key.as_str());

        let type_name = self.required_text(&map, "type", node.line, name)?;
        let Some(ty) = Type::named(&type_name) else {
            self.problem(Code::InvalidType, node.line, name);
            return None;
        };
        let (kind, choices) = self.kind(&map, ty, sets, node.line, name)?;

        let Some(default) = map.get("default") else {
            self.problem(Code::MissingField, node.line, name);
            return None;
        };
        let default = self.default_value(default, &kind, name)?;

        let scope = self.scope(&map, node.line, name)?;
        let protection = self.protection(&map, scope, node.line, name)?;
        let view = self.view(&map, &kind, node.line, name)?;
        let owner_method = self.owner_method(&map, node.line, name)?;
        let read_permission = self.text_of(&map, "read_permission", name);
        self.first_party_only(
            scope,
            protection,
            &read_permission,
            &owner_method,
            node.line,
            name,
        );

        let def = Definition {
            key: key.as_str().to_string(),
            kind,
            scope,
            protection,
            hidden: self.flag_of(&map, "hidden", name).unwrap_or(false),
            owner_backed: owner_method.is_some(),
            read_permission,
            default,
        };
        self.setting_rest(map, def, view, choices, owner_method, node.line)
    }

    /// The members of a setting that need no checks of each other.
    fn setting_rest(
        &mut self,
        map: Map<'_>,
        def: Definition,
        view: View,
        choices: Option<Choices>,
        owner_method: Option<OwnerMethod>,
        line: usize,
    ) -> Option<Setting> {
        let name = Some(def.key.clone());
        let name = name.as_deref();

        Some(Setting {
            label: self.short_text(&map, "label", self.label_limit(), name),
            description: self.short_text(&map, "description", self.description_limit(), name),
            unit: self.short_text(&map, "unit", 16, name),
            keywords: self.keywords(&map, name),
            since: self.whole(&map, "since", name),
            renamed_from: self.renamed_from(&map, line, name),
            deprecated: self.flag_of(&map, "deprecated", name).unwrap_or(false),
            place: self.text_of(&map, "place", name),
            expander: self.text_of(&map, "expander", name),
            enabled_when: self.condition(&map, name),
            order: self.whole(&map, "order", name).map(|o| o as u32),
            def,
            view,
            choices,
            owner_method,
            line,
        })
    }

    fn whole(&mut self, map: &Map<'_>, name: &str, key: Option<&str>) -> Option<u64> {
        let node = map.get(name)?;
        self.integer(node, 0, u32::MAX.into(), Code::InvalidBounds, key)
            .map(|v| v as u64)
    }

    fn keywords(&mut self, map: &Map<'_>, key: Option<&str>) -> Vec<String> {
        let Some(node) = map.get("keywords") else {
            return Vec::new();
        };
        let Some(items) = self.list(node, key) else {
            return Vec::new();
        };
        if items.len() > 16 {
            self.problem(Code::LimitExceeded, node.line, key);
        }

        let mut keywords = Vec::new();
        for item in items {
            match self.string(item, key) {
                Some(word) if word.len() <= 64 => keywords.push(word),
                Some(_) => self.problem(Code::LimitExceeded, item.line, key),
                None => {}
            }
        }
        keywords
    }

    fn renamed_from(&mut self, map: &Map<'_>, line: usize, key: Option<&str>) -> Option<Key> {
        let text = self.text_of(map, "renamed_from", key)?;
        self.setting_key(&text, line)
    }

    fn scope(&mut self, map: &Map<'_>, line: usize, key: Option<&str>) -> Option<Scope> {
        match self.text_of(map, "scope", key).as_deref() {
            None | Some("user") => Some(Scope::User),
            Some("system") => Some(Scope::System),
            Some(_) => {
                self.problem(Code::InvalidType, line, key);
                None
            }
        }
    }

    /// The protection of a setting: a setting of scope system is protected
    /// as admin without saying so, and cannot say open.
    fn protection(
        &mut self,
        map: &Map<'_>,
        scope: Scope,
        line: usize,
        key: Option<&str>,
    ) -> Option<Protection> {
        let said = match self.text_of(map, "protection", key).as_deref() {
            None => None,
            Some("open") => Some(Protection::Open),
            Some("admin") => Some(Protection::Admin),
            Some(_) => {
                self.problem(Code::InvalidType, line, key);
                return None;
            }
        };

        if scope == Scope::System && said == Some(Protection::Open) {
            self.problem(Code::ProtectionConflict, line, key);
            return None;
        }
        Some(said.unwrap_or(if scope == Scope::System {
            Protection::Admin
        } else {
            Protection::Open
        }))
    }

    /// What a schema of a third party may not have (MIKSPEC-0107.R4,
    /// MIKSPEC-0107.R5, MIKSPEC-0107.R6).
    fn first_party_only(
        &mut self,
        scope: Scope,
        protection: Protection,
        read_permission: &Option<String>,
        owner_method: &Option<OwnerMethod>,
        line: usize,
        key: Option<&str>,
    ) {
        let said_admin = protection == Protection::Admin && scope == Scope::User;
        let first_party_only = scope == Scope::System
            || said_admin
            || read_permission.is_some()
            || owner_method.is_some();

        if !self.first_party && first_party_only {
            self.problem(Code::ThirdPartyScopeNotAllowed, line, key);
        }
    }

    fn view(&mut self, map: &Map<'_>, kind: &Kind, line: usize, key: Option<&str>) -> Option<View> {
        let allowed = View::allowed(kind);
        let Some(name) = self.text_of(map, "view", key) else {
            return Some(allowed[0]);
        };

        match View::named(&name) {
            Some(view) if allowed.contains(&view) => Some(view),
            _ => {
                self.problem(Code::ViewNotAllowed, line, key);
                None
            }
        }
    }

    /// `owner_method`, whose members are all required; `Some(None)` when
    /// the setting has none.
    fn owner_method(
        &mut self,
        map: &Map<'_>,
        line: usize,
        key: Option<&str>,
    ) -> Option<Option<OwnerMethod>> {
        let Some(node) = map.get("owner_method") else {
            return Some(None);
        };
        let inner = self.map(node, key)?;
        self.check_members(&inner, members::OWNER_METHOD, key);

        Some(Some(OwnerMethod {
            protocol: self.required_text(&inner, "protocol", line, key)?,
            get: self.required_text(&inner, "get", line, key)?,
            set: self.required_text(&inner, "set", line, key)?,
            permission: self.required_text(&inner, "permission", line, key)?,
        }))
    }

    pub(crate) fn condition(&mut self, map: &Map<'_>, key: Option<&str>) -> Option<Condition> {
        let node = map.get("enabled_when")?;
        let inner = self.map(node, key)?;
        self.check_members(&inner, members::CONDITION, key);
        let on = self.required_text(&inner, "key", node.line, key)?;
        let equals = inner.get("equals").and_then(|n| self.scalar(n, key));
        let not_equals = inner.get("not_equals").and_then(|n| self.scalar(n, key));

        if equals.is_none() == not_equals.is_none() {
            self.problem(Code::MissingField, node.line, key);
            return None;
        }
        Some(Condition {
            key: on,
            equals,
            not_equals,
        })
    }

    /// A scalar as the value that it is written as.
    fn scalar(&mut self, node: &Node, key: Option<&str>) -> Option<Value> {
        let Yaml::Scalar(text, style) = &node.value else {
            self.problem(Code::InvalidType, node.line, key);
            return None;
        };
        if *style != Style::Plain {
            return Some(Value::Text(text.clone()));
        }

        Some(match text.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => match node.integer(i64::MIN, i64::MAX) {
                Ok(i) => Value::Int(i),
                Err(_) => match crate::decimal::decimal(text) {
                    Some(n) => Value::Number(n),
                    None => Value::Text(text.clone()),
                },
            },
        })
    }
}
