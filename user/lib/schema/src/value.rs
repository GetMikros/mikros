//! Values and the bounds that a setting gives them (MIKSPEC-0107.R3).

use alloc::string::String;
use alloc::vec::Vec;

/// The most that a whole number setting holds, in either direction.
const INT_LIMIT: i64 = 1 << 53;
/// The most bytes of a text value.
const TEXT_LIMIT: usize = 1024;
/// The most items of a list value.
const LIST_LIMIT: usize = 16;
/// The most bytes of an item of a list value.
const ITEM_LIMIT: usize = 64;
/// The most bytes of the value of an option of an enumeration.
const OPTION_LIMIT: usize = 128;

/// A value of a setting.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Number(f64),
    Text(String),
    List(Vec<String>),
}

/// The values that the options of an enumeration give.
#[derive(Debug, Clone, PartialEq)]
pub enum Options {
    /// The schema lists them.
    Listed(Vec<String>),
    /// A folder of the system image or a method of the owner gives them,
    /// which the service does not know, so that any value of the right
    /// size is accepted.
    Dynamic,
}

/// The type of a setting and the bounds of its values.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Bool,
    Int {
        min: Option<i64>,
        max: Option<i64>,
        step: Option<i64>,
    },

    Number {
        min: Option<f64>,
        max: Option<f64>,
        step: Option<f64>,
    },
    String {
        max_length: usize,
    },
    Enum {
        options: Options,
    },

    MultiEnum {
        options: Options,
        min_count: usize,
        max_count: usize,
    },
    Color {
        names: Vec<String>,
        custom: bool,
    },
}

/// Why a value is not valid for a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    /// The value is not of the type of the setting.
    Type,

    /// A number is not in the bounds, is not finite, or does not lie a
    /// whole number of steps from the minimum.
    Range,

    /// A text or an item is too long.
    Length,
    /// The value is not one of the options.
    Option,
    /// A list has too few or too many items, or repeats one.
    Count,
}

/// Whether a setting is of the user or of the system (MIKSPEC-0107.R4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    User,
    System,
}

/// Who may change a setting (MIKSPEC-0107.R5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protection {
    Open,
    Admin,
}

/// What a schema says of a setting that the service needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Definition {
    /// The full key.
    pub key: String,
    pub kind: Kind,
    pub scope: Scope,
    pub protection: Protection,
    pub hidden: bool,
    /// Whether the owner keeps the value (MIKSPEC-0107.R6).
    pub owner_backed: bool,
    /// The permission that reading the value needs, besides being the
    /// owner (MIKSPEC-0107.R5).
    pub read_permission: Option<String>,
    pub default: Value,
}

impl Definition {
    /// Whether `value` is a valid value of the setting.
    pub fn check(&self, value: &Value) -> Result<(), Invalid> {
        self.kind.check(value)
    }

    /// Whether changing the setting takes an administrator
    /// (MIKSPEC-0107.R5): a setting of scope system is protected as admin
    /// without saying so.
    pub fn is_admin(&self) -> bool {
        self.protection == Protection::Admin || self.scope == Scope::System
    }
}

impl Kind {
    /// The same kind without the step of a number, which tells a number
    /// that is out of the bounds from one that is off the step.
    pub fn without_step(&self) -> Kind {
        match self {
            Kind::Int { min, max, .. } => Kind::Int {
                min: *min,
                max: *max,
                step: None,
            },
            Kind::Number { min, max, .. } => Kind::Number {
                min: *min,
                max: *max,
                step: None,
            },
            other => other.clone(),
        }
    }

    pub fn check(&self, value: &Value) -> Result<(), Invalid> {
        match (self, value) {
            (Kind::Bool, Value::Bool(_)) => Ok(()),
            (Kind::Int { min, max, step }, Value::Int(v)) => check_int(*v, *min, *max, *step),
            (Kind::Number { min, max, step }, Value::Number(v)) => {
                check_number(*v, *min, *max, *step)
            }
            (Kind::String { max_length }, Value::Text(text)) => {
                if text.len() <= (*max_length).min(TEXT_LIMIT) {
                    Ok(())
                } else {
                    Err(Invalid::Length)
                }
            }

            (Kind::Enum { options }, Value::Text(text)) => check_option(options, text),
            (
                Kind::MultiEnum {
                    options,
                    min_count,
                    max_count,
                },
                Value::List(items),
            ) => check_list(options, items, *min_count, *max_count),

            (Kind::Color { names, custom }, Value::Text(text)) => check_color(names, *custom, text),
            _ => Err(Invalid::Type),
        }
    }
}

fn check_int(
    value: i64,
    min: Option<i64>,
    max: Option<i64>,
    step: Option<i64>,
) -> Result<(), Invalid> {
    if !(-INT_LIMIT..=INT_LIMIT).contains(&value)
        || min.is_some_and(|m| value < m)
        || max.is_some_and(|m| value > m)
    {
        return Err(Invalid::Range);
    }
    match (step, min) {
        (Some(step), Some(min)) if step > 0 && (value - min) % step != 0 => Err(Invalid::Range),
        _ => Ok(()),
    }
}

fn check_number(
    value: f64,
    min: Option<f64>,
    max: Option<f64>,
    step: Option<f64>,
) -> Result<(), Invalid> {
    if !value.is_finite() || min.is_some_and(|m| value < m) || max.is_some_and(|m| value > m) {
        return Err(Invalid::Range);
    }
    match (step, min) {
        (Some(step), Some(min)) if step > 0.0 => {
            let steps = (value - min) / step;
            let off = (steps - round(steps)).abs();
            if off > 1e-9 * steps.abs().max(1.0) {
                return Err(Invalid::Range);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// `value` rounded to the nearest whole number, as `f64::round` does,
/// which `core` does not have.
fn round(value: f64) -> f64 {
    let whole = value as i64 as f64;
    let fraction = value - whole;
    if fraction >= 0.5 {
        whole + 1.0
    } else if fraction <= -0.5 {
        whole - 1.0
    } else {
        whole
    }
}

fn check_option(options: &Options, text: &str) -> Result<(), Invalid> {
    if text.len() > OPTION_LIMIT {
        return Err(Invalid::Length);
    }
    match options {
        Options::Dynamic => Ok(()),
        Options::Listed(list) if list.iter().any(|o| o == text) => Ok(()),
        Options::Listed(_) => Err(Invalid::Option),
    }
}

fn check_list(
    options: &Options,
    items: &[String],
    min_count: usize,
    max_count: usize,
) -> Result<(), Invalid> {
    if items.len() < min_count || items.len() > max_count.min(LIST_LIMIT) {
        return Err(Invalid::Count);
    }
    for (i, item) in items.iter().enumerate() {
        if item.len() > ITEM_LIMIT {
            return Err(Invalid::Length);
        }
        check_option(options, item)?;
        if items[..i].contains(item) {
            return Err(Invalid::Count);
        }
    }
    Ok(())
}

fn check_color(names: &[String], custom: bool, text: &str) -> Result<(), Invalid> {
    if names.iter().any(|n| n == text) {
        return Ok(());
    }
    let digits = text.strip_prefix('#');
    if custom && digits.is_some_and(|d| d.len() == 6 && d.chars().all(|c| c.is_ascii_hexdigit())) {
        return Ok(());
    }
    Err(Invalid::Option)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    fn text(s: &str) -> Value {
        Value::Text(s.to_string())
    }

    fn listed(values: &[&str]) -> Options {
        Options::Listed(values.iter().map(|v| v.to_string()).collect())
    }

    #[test]
    fn wrong_types_are_invalid() {
        assert_eq!(Kind::Bool.check(&Value::Int(1)), Err(Invalid::Type));
        assert_eq!(Kind::Bool.check(&Value::Bool(true)), Ok(()));
        let string = Kind::String { max_length: 8 };
        assert_eq!(string.check(&Value::Bool(true)), Err(Invalid::Type));
    }

    #[test]
    fn whole_numbers_have_bounds_and_steps() {
        let kind = Kind::Int {
            min: Some(10),
            max: Some(30),
            step: Some(5),
        };
        assert_eq!(kind.check(&Value::Int(10)), Ok(()));
        assert_eq!(kind.check(&Value::Int(25)), Ok(()));
        assert_eq!(kind.check(&Value::Int(30)), Ok(()));
        assert_eq!(kind.check(&Value::Int(9)), Err(Invalid::Range));
        assert_eq!(kind.check(&Value::Int(35)), Err(Invalid::Range));
        assert_eq!(kind.check(&Value::Int(12)), Err(Invalid::Range));
    }

    #[test]
    fn whole_numbers_stay_inside_two_to_the_53() {
        let kind = Kind::Int {
            min: None,
            max: None,
            step: None,
        };
        assert_eq!(kind.check(&Value::Int(1 << 53)), Ok(()));
        assert_eq!(kind.check(&Value::Int(-(1 << 53))), Ok(()));
        assert_eq!(kind.check(&Value::Int((1 << 53) + 1)), Err(Invalid::Range));
    }

    #[test]
    fn decimal_numbers_have_bounds_and_steps() {
        let kind = Kind::Number {
            min: Some(0.0),
            max: Some(1.0),
            step: Some(0.1),
        };
        assert_eq!(kind.check(&Value::Number(0.3)), Ok(()));
        assert_eq!(kind.check(&Value::Number(0.7)), Ok(()));
        assert_eq!(kind.check(&Value::Number(0.35)), Err(Invalid::Range));
        assert_eq!(kind.check(&Value::Number(1.1)), Err(Invalid::Range));
        assert_eq!(kind.check(&Value::Number(f64::NAN)), Err(Invalid::Range));
        assert_eq!(
            kind.check(&Value::Number(f64::INFINITY)),
            Err(Invalid::Range)
        );
    }

    #[test]
    fn text_has_a_length() {
        let kind = Kind::String { max_length: 4 };
        assert_eq!(kind.check(&text("abcd")), Ok(()));
        assert_eq!(kind.check(&text("abcde")), Err(Invalid::Length));

        let long = Kind::String { max_length: 5000 };
        assert_eq!(long.check(&text(&"a".repeat(1024))), Ok(()));
        assert_eq!(long.check(&text(&"a".repeat(1025))), Err(Invalid::Length));
    }

    #[test]
    fn an_enumeration_takes_its_options() {
        let kind = Kind::Enum {
            options: listed(&["light", "dark"]),
        };
        assert_eq!(kind.check(&text("dark")), Ok(()));
        assert_eq!(kind.check(&text("blue")), Err(Invalid::Option));

        let dynamic = Kind::Enum {
            options: Options::Dynamic,
        };
        assert_eq!(dynamic.check(&text("anything.png")), Ok(()));
        assert_eq!(dynamic.check(&text(&"a".repeat(129))), Err(Invalid::Length));
    }

    #[test]
    fn a_multiple_choice_takes_a_list_of_options() {
        let kind = Kind::MultiEnum {
            options: listed(&["a", "b", "c"]),
            min_count: 1,
            max_count: 2,
        };
        assert_eq!(kind.check(&Value::List(vec!["a".to_string()])), Ok(()));
        assert_eq!(
            kind.check(&Value::List(vec!["a".to_string(), "c".to_string()])),
            Ok(())
        );
        assert_eq!(kind.check(&Value::List(vec![])), Err(Invalid::Count));
        let three = ["a", "b", "c"].map(|s| s.to_string()).to_vec();
        assert_eq!(kind.check(&Value::List(three)), Err(Invalid::Count));
        let repeated = vec!["a".to_string(), "a".to_string()];
        assert_eq!(kind.check(&Value::List(repeated)), Err(Invalid::Count));
        assert_eq!(
            kind.check(&Value::List(vec!["z".to_string()])),
            Err(Invalid::Option)
        );
    }

    #[test]
    fn a_colour_is_a_name_or_a_custom_value() {
        let kind = Kind::Color {
            names: vec!["accent".to_string()],
            custom: true,
        };
        assert_eq!(kind.check(&text("accent")), Ok(()));
        assert_eq!(kind.check(&text("#12abEF")), Ok(()));
        assert_eq!(kind.check(&text("#12abE")), Err(Invalid::Option));
        assert_eq!(kind.check(&text("#12abEG")), Err(Invalid::Option));
        assert_eq!(kind.check(&text("red")), Err(Invalid::Option));

        let names_only = Kind::Color {
            names: vec!["accent".to_string()],
            custom: false,
        };
        assert_eq!(names_only.check(&text("#112233")), Err(Invalid::Option));
    }
}
