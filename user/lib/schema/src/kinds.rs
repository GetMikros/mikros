//! The type of a setting, its bounds, options and default
//! (MIKSPEC-0107.R3).

use crate::options::{Choices, Opt, Sets};
use crate::problem::Code;
use crate::read::Reader;
use crate::value::{Invalid, Kind, Options, Value};
use alloc::vec::Vec;
use mikros_yaml::{Map, Node};

/// The most that a whole number setting holds, in either direction.
const INT_LIMIT: i64 = 1 << 53;
/// The most bytes of a text, and of a value of an option of an
/// enumeration, and of an item of a list.
const TEXT_LIMIT: i64 = 1024;
const OPTION_LIMIT: usize = 128;
const ITEM_LIMIT: usize = 64;
/// The most items of a list.
const LIST_LIMIT: i64 = 16;

/// The type of a setting, as its name says.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Type {
    Bool,
    Int,
    Number,
    String,
    Enum,
    MultiEnum,
    Color,
}

impl Type {
    pub(crate) fn named(name: &str) -> Option<Type> {
        Some(match name {
            "bool" => Type::Bool,
            "int" => Type::Int,
            "number" => Type::Number,
            "string" => Type::String,
            "enum" => Type::Enum,
            "multi_enum" => Type::MultiEnum,
            "color" => Type::Color,
            _ => return None,
        })
    }
}

impl Reader<'_> {
    /// The kind of the setting `map` and where its options come from.
    pub fn kind(
        &mut self,
        map: &Map<'_>,
        ty: Type,
        sets: &Sets,
        line: usize,
        key: Option<&str>,
    ) -> Option<(Kind, Option<Choices>)> {
        let has_options = map.get("options").is_some() || map.get("options_from").is_some();
        if has_options && !matches!(ty, Type::Enum | Type::MultiEnum) {
            self.problem(Code::InvalidOptions, line, key);
            return None;
        }

        match ty {
            Type::Bool => Some((Kind::Bool, None)),
            Type::Int => self.int_kind(map, key).map(|k| (k, None)),
            Type::Number => self.number_kind(map, key).map(|k| (k, None)),
            Type::String => self.string_kind(map, key).map(|k| (k, None)),
            Type::Enum => self.enum_kind(map, sets, line, key),
            Type::MultiEnum => self.multi_kind(map, sets, line, key),
            Type::Color => self.color_kind(map, sets, line, key),
        }
    }

    fn int_kind(&mut self, map: &Map<'_>, key: Option<&str>) -> Option<Kind> {
        let bound = |r: &mut Self, name: &str| match map.get(name) {
            Some(n) => r
                .integer(n, -INT_LIMIT, INT_LIMIT, Code::InvalidBounds, key)
                .map(Some),
            None => Some(None),
        };
        let (min, max, step) = (
            bound(self, "min")?,
            bound(self, "max")?,
            bound(self, "step")?,
        );

        let line = map.0.first().map_or(0, |e| e.line);
        let backwards = matches!((min, max), (Some(a), Some(b)) if a > b);
        if backwards || step.is_some_and(|s| s <= 0 || min.is_none()) {
            self.problem(Code::InvalidBounds, line, key);
            return None;
        }
        Some(Kind::Int { min, max, step })
    }

    fn number_kind(&mut self, map: &Map<'_>, key: Option<&str>) -> Option<Kind> {
        let bound = |r: &mut Self, name: &str| match map.get(name) {
            Some(n) => r.number(n, key).map(Some),
            None => Some(None),
        };
        let (min, max, step) = (
            bound(self, "min")?,
            bound(self, "max")?,
            bound(self, "step")?,
        );

        let line = map.0.first().map_or(0, |e| e.line);
        let backwards = matches!((min, max), (Some(a), Some(b)) if a > b);
        let limit = INT_LIMIT as f64;
        let beyond = [min, max].iter().flatten().any(|v| v.abs() > limit);
        if backwards || beyond || step.is_some_and(|s| s <= 0.0 || min.is_none()) {
            self.problem(Code::InvalidBounds, line, key);
            return None;
        }
        Some(Kind::Number { min, max, step })
    }

    fn string_kind(&mut self, map: &Map<'_>, key: Option<&str>) -> Option<Kind> {
        let max_length = match map.get("max_length") {
            Some(n) => self.integer(n, 0, TEXT_LIMIT, Code::InvalidBounds, key)? as usize,
            None => TEXT_LIMIT as usize,
        };
        Some(Kind::String { max_length })
    }

    /// Exactly one of `options` and `options_from`, as the options and
    /// where they come from.
    fn choices(
        &mut self,
        map: &Map<'_>,
        sets: &Sets,
        value_limit: usize,
        line: usize,
        key: Option<&str>,
    ) -> Option<(Options, Choices)> {
        match (map.get("options"), map.get("options_from")) {
            (Some(list), None) => {
                let options = self.options(list, sets, false, value_limit, key)?;
                let values = options.iter().map(|o| o.value.clone()).collect();
                Some((Options::Listed(values), Choices::Listed(options)))
            }
            (None, Some(from)) => Some((Options::Dynamic, self.choices_from(from, key)?)),

            (None, None) | (Some(_), Some(_)) => {
                self.problem(Code::InvalidOptions, line, key);
                None
            }
        }
    }

    fn enum_kind(
        &mut self,
        map: &Map<'_>,
        sets: &Sets,
        line: usize,
        key: Option<&str>,
    ) -> Option<(Kind, Option<Choices>)> {
        let (options, choices) = self.choices(map, sets, OPTION_LIMIT, line, key)?;
        Some((Kind::Enum { options }, Some(choices)))
    }

    fn multi_kind(
        &mut self,
        map: &Map<'_>,
        sets: &Sets,
        line: usize,
        key: Option<&str>,
    ) -> Option<(Kind, Option<Choices>)> {
        let (options, choices) = self.choices(map, sets, ITEM_LIMIT, line, key)?;
        let count = |r: &mut Self, name: &str, absent: i64| match map.get(name) {
            Some(n) => r.integer(n, 0, LIST_LIMIT, Code::InvalidBounds, key),
            None => Some(absent),
        };
        let (min_count, max_count) = (
            count(self, "min_count", 0)? as usize,
            count(self, "max_count", LIST_LIMIT)? as usize,
        );

        if min_count > max_count {
            self.problem(Code::InvalidBounds, line, key);
            return None;
        }
        let kind = Kind::MultiEnum {
            options,
            min_count,
            max_count,
        };
        Some((kind, Some(choices)))
    }

    fn color_kind(
        &mut self,
        map: &Map<'_>,
        sets: &Sets,
        line: usize,
        key: Option<&str>,
    ) -> Option<(Kind, Option<Choices>)> {
        let custom = self.flag_of(map, "custom", key).unwrap_or(false);
        let names: Vec<Opt> = match map.get("names") {
            Some(node) => self.options(node, sets, true, OPTION_LIMIT, key)?,
            None => Vec::new(),
        };

        if names.is_empty() && !custom {
            self.problem(Code::MissingField, line, key);
            return None;
        }
        let values = names.iter().map(|o| o.value.clone()).collect();
        Some((
            Kind::Color {
                names: values,
                custom,
            },
            Some(Choices::Listed(names)),
        ))
    }

    /// The default of a setting, which is checked against its kind
    /// (MIKSPEC-0107.R3).
    pub fn default_value(&mut self, node: &Node, kind: &Kind, key: Option<&str>) -> Option<Value> {
        let value = match kind {
            Kind::Bool => Value::Bool(self.boolean(node, key)?),
            Kind::Int { .. } => Value::Int(self.integer(
                node,
                -INT_LIMIT,
                INT_LIMIT,
                Code::DefaultOutOfRange,
                key,
            )?),
            Kind::Number { .. } => Value::Number(self.number(node, key)?),
            Kind::String { .. } | Kind::Enum { .. } | Kind::Color { .. } => {
                Value::Text(self.string(node, key)?)
            }
            Kind::MultiEnum { .. } => {
                let mut items = Vec::new();
                for item in self.list(node, key)? {
                    items.push(self.string(item, key)?);
                }
                Value::List(items)
            }
        };

        self.check_default(kind, &value, node.line, key)?;
        Some(value)
    }

    /// Fails with the code that says why `value` is not a valid default.
    fn check_default(
        &mut self,
        kind: &Kind,
        value: &Value,
        line: usize,
        key: Option<&str>,
    ) -> Option<()> {
        let Err(why) = kind.check(value) else {
            return Some(());
        };

        let code = match why {
            Invalid::Type => Code::InvalidType,
            Invalid::Length | Invalid::Count => Code::DefaultOutOfRange,
            Invalid::Option => Code::DefaultNotInOptions,
            Invalid::Range => match kind.without_step().check(value) {
                Ok(()) => Code::DefaultStepMismatch,
                Err(_) => Code::DefaultOutOfRange,
            },
        };
        self.problem(code, line, key);
        None
    }
}
