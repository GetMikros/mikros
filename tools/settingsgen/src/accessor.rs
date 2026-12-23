//! What the generated files hold for each key of a schema: the model that
//! both writers read (MIKSPEC-0109.R14). The type that each kind of key has
//! is chosen here and nowhere else, and so are the checks of the names.

use crate::names;
use mikros_schema::{Kind, Options, Schema, Value};
use std::collections::BTreeMap;

/// The longest text of an option or a color that a key holds, in bytes.
const TEXT_LIMIT: usize = 128;

/// The types of `mikros/settings_client.h`.
const RESERVED_TYPES: &[&str] = &[
    "mikros_settings_status_t",
    "mikros_settings_origin_t",
    "mikros_settings_watch_t",
    "mikros_settings_value",
    "mikros_settings_value_t",
    "mikros_settings_trampoline_t",
];

/// The constants of the header: the status, the origin, the limits and the
/// kinds of a value.
const RESERVED_CONSTANTS: &[&str] = &[
    "MIKROS_SETTINGS_OK",
    "MIKROS_SETTINGS_INITIAL",
    "MIKROS_SETTINGS_SELF",
    "MIKROS_SETTINGS_OTHER",
    "MIKROS_SETTINGS_UNKNOWN_KEY",
    "MIKROS_SETTINGS_INVALID_VALUE",
    "MIKROS_SETTINGS_NOT_ALLOWED",
    "MIKROS_SETTINGS_DENIED",
    "MIKROS_SETTINGS_NO_SPACE",
    "MIKROS_SETTINGS_UNAVAILABLE",
    "MIKROS_SETTINGS_NO_RESOURCES",
];

const RESERVED_LIMITS: &[&str] = &[
    "MIKROS_SETTINGS_TEXT_MAX",
    "MIKROS_SETTINGS_LIST_MAX",
    "MIKROS_SETTINGS_ITEM_MAX",
    "MIKROS_SETTINGS_LIST_BYTES",
    "MIKROS_SETTINGS_BOOL",
    "MIKROS_SETTINGS_INT",
    "MIKROS_SETTINGS_NUMBER",
    "MIKROS_SETTINGS_TEXT",
    "MIKROS_SETTINGS_LIST",
];

/// The generic functions of the header.
const RESERVED_FUNCTIONS: &[&str] = &[
    "mikros_settings_get_bool",
    "mikros_settings_get_int",
    "mikros_settings_get_number",
    "mikros_settings_get_text",
    "mikros_settings_get_list",
    "mikros_settings_set_bool",
    "mikros_settings_set_int",
    "mikros_settings_set_number",
    "mikros_settings_set_text",
    "mikros_settings_set_list",
    "mikros_settings_reset",
    "mikros_settings_watch",
    "mikros_settings_unwatch",
];

/// The identifiers that `mikros/settings_client.h` defines, which no
/// generated name may be.
fn reserved() -> Vec<&'static str> {
    let groups = [
        RESERVED_TYPES,
        RESERVED_CONSTANTS,
        RESERVED_LIMITS,
        RESERVED_FUNCTIONS,
    ];
    groups.concat()
}

/// The options of an enumeration: their values, and the name of the variant
/// of each in Rust.
#[derive(Debug, Clone, PartialEq)]
pub struct Enumeration {
    pub options: Vec<String>,
    pub variants: Vec<String>,
}

/// The type of the value of a key.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Bool(bool),
    Int(i64),
    Number(f64),
    /// Text with its longest length, for a string, a color, or an
    /// enumeration whose options only the owner or a folder knows.
    Text {
        default: String,
        max: usize,
    },
    /// One of the listed options, by its index.
    Choice {
        values: Enumeration,
        default: usize,
    },
    /// Several of the listed options, by index.
    Choices {
        values: Enumeration,
        default: Vec<usize>,
    },
    /// Several texts.
    Texts {
        default: Vec<String>,
    },
}

/// One accessor.
#[derive(Debug, Clone, PartialEq)]
pub struct Accessor {
    /// The key, relative to the app.
    pub path: String,
    /// The name of the key, which the names of C are made from.
    pub name: String,
    /// The name of its field in Rust.
    pub field: String,
    /// The name of its type in Rust, and of the enumeration of its options.
    pub type_name: String,
    pub shape: Shape,
}

/// A problem with the names that the keys and the options give, by the code
/// that `settingsgen check` prints, the keys involved and the name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameProblem {
    pub code: &'static str,
    pub keys: Vec<String>,
    pub name: String,
}

/// The accessors of `schema`, in the order of their key paths: the
/// settings that the owner keeps have none. The names are checked first.
pub fn accessors(schema: &Schema) -> Result<Vec<Accessor>, Vec<NameProblem>> {
    let mut found = BTreeMap::new();
    for setting in schema.settings.iter().filter(|s| !s.def.owner_backed) {
        let key = setting.def.key.as_str();
        let path = key
            .strip_prefix(&schema.owner)
            .and_then(|r| r.strip_prefix('/'));
        let path = path.unwrap_or(key);
        let shape = shape(&setting.def.kind, &setting.def.default);
        found.insert(path.to_string(), accessor(path, shape));
    }
    let list: Vec<Accessor> = found.into_values().collect();
    let problems = problems(&list);
    if problems.is_empty() {
        Ok(list)
    } else {
        Err(problems)
    }
}

fn accessor(path: &str, shape: Shape) -> Accessor {
    let name = names::key(path);
    Accessor {
        path: path.into(),
        field: names::field(&name),
        type_name: names::camel(&name),
        name,
        shape,
    }
}

fn shape(kind: &Kind, default: &Value) -> Shape {
    match (kind, default) {
        (Kind::Bool, Value::Bool(flag)) => Shape::Bool(*flag),
        (Kind::Int { .. }, Value::Int(int)) => Shape::Int(*int),
        (Kind::Number { .. }, Value::Number(number)) => Shape::Number(*number),
        (Kind::Number { .. }, Value::Int(int)) => Shape::Number(*int as f64),
        (Kind::String { max_length }, Value::Text(text)) => text_shape(text, *max_length),
        (Kind::Color { .. }, Value::Text(text)) => text_shape(text, TEXT_LIMIT),
        (Kind::Enum { options }, Value::Text(text)) => choice(options, text),
        (Kind::MultiEnum { options, .. }, Value::List(items)) => choices(options, items),
        _ => unreachable!("the schema checks the default against the kind"),
    }
}

fn text_shape(default: &str, max: usize) -> Shape {
    Shape::Text {
        default: default.into(),
        max,
    }
}

fn choice(options: &Options, default: &str) -> Shape {
    match options {
        Options::Listed(list) => Shape::Choice {
            values: enumeration(list),
            default: list.iter().position(|o| o == default).unwrap_or(0),
        },
        Options::Dynamic => text_shape(default, TEXT_LIMIT),
    }
}

fn choices(options: &Options, default: &[String]) -> Shape {
    match options {
        Options::Listed(list) => Shape::Choices {
            values: enumeration(list),
            default: default
                .iter()
                .filter_map(|item| list.iter().position(|o| o == item))
                .collect(),
        },
        Options::Dynamic => Shape::Texts {
            default: default.to_vec(),
        },
    }
}

fn enumeration(options: &[String]) -> Enumeration {
    Enumeration {
        options: options.to_vec(),
        variants: options
            .iter()
            .map(|o| names::camel(&names::option(o)))
            .collect(),
    }
}

/// The options of an accessor, if it lists any.
pub fn enumeration_of(shape: &Shape) -> Option<&Enumeration> {
    match shape {
        Shape::Choice { values, .. } | Shape::Choices { values, .. } => Some(values),
        _ => None,
    }
}

/// The names that the accessors give, claimed one by one so that a name
/// that two of them give is found, with the key that had it first.
#[derive(Default)]
struct Claims {
    taken: BTreeMap<String, String>,
    problems: Vec<NameProblem>,
}

impl Claims {
    /// Claims `name` for `key`, or reports who has it.
    fn claim(&mut self, name: &str, key: &str) {
        match self.taken.get(name) {
            Some(first) => {
                let keys = vec![first.clone(), key.to_string()];
                self.problems.push(NameProblem {
                    code: "name_collision",
                    keys,
                    name: name.into(),
                });
            }
            None => {
                self.taken.insert(name.into(), key.into());
            }
        }
    }
}

/// The problems of the names of `list`.
fn problems(list: &[Accessor]) -> Vec<NameProblem> {
    let mut fields = Claims::default();
    let mut types = Claims::default();
    let mut c = Claims::default();
    for reserved in reserved() {
        c.taken
            .insert(reserved.into(), "mikros/settings_client.h".into());
    }
    for item in list {
        if !names::is_named(&item.name) {
            c.problems.push(empty(&item.path));
            continue;
        }
        fields.claim(&item.field, &item.path);
        types.claim(&item.type_name, &item.path);
        claim_c(&mut c, item);
    }
    let mut problems = c.problems;
    problems.extend(fields.problems);
    problems.extend(types.problems);
    problems
}

fn empty(path: &str) -> NameProblem {
    NameProblem {
        code: "empty_name",
        keys: vec![path.into()],
        name: String::new(),
    }
}

/// Claims the identifiers that the C file defines for `item`, and the
/// variants in Rust, which must differ within the options of one key.
fn claim_c(claims: &mut Claims, item: &Accessor) {
    let prefix = format!("mikros_settings_{}", item.name);
    let own = [
        "get",
        "set",
        "reset",
        "watch_start",
        "watch_stop",
        "function",
        "trampoline",
    ];
    for function in own {
        claims.claim(&format!("{prefix}_{function}"), &item.path);
    }
    let Some(values) = enumeration_of(&item.shape) else {
        return;
    };
    claims.claim(&prefix, &item.path);
    claims.claim(&format!("{prefix}_text"), &item.path);
    claims.claim(&format!("{prefix}_parse"), &item.path);
    claims.claim(&format!("{prefix}_valid"), &item.path);
    claims.claim(&format!("{prefix}_default"), &item.path);
    claim_options(claims, item, values);
}

/// Claims the constants of the options in C and their variants in Rust.
fn claim_options(claims: &mut Claims, item: &Accessor, values: &Enumeration) {
    let mut variants = Claims::default();
    for (value, variant) in values.options.iter().zip(&values.variants) {
        let option = names::option(value);
        if !names::is_named(&option) {
            claims.problems.push(empty(&item.path));
            continue;
        }
        variants.claim(variant, &item.path);
        let constant = format!("MIKROS_SETTINGS_{}_{}", item.name, option);
        claims.claim(&constant.to_ascii_uppercase(), &item.path);
    }
    claims.problems.extend(variants.problems);
}

#[cfg(test)]
mod tests {
    use super::*;
    use mikros_schema::{Source, parse};

    const SCHEMA: &str = "version: 1
owner: app.test
settings:
  - {key: size, type: int, default: 48, min: 16, max: 128, step: 16}
  - {key: name, type: string, default: Guest, max_length: 64}
  - {key: notifications, type: bool, default: true}
  - {key: ratio, type: number, default: 1.5}
  - {key: theme, type: enum, default: dark, options: {light: Light, dark: Dark}}
  - {key: wallpaper, type: enum, default: a.png, options_from: {kind: folder, path: /system/share/wallpapers, pattern: '*.png'}}
";

    fn schema(text: &str) -> Schema {
        let source = Source {
            owner: "app.test",
            first_party: false,
            registered_version: None,
            pages: None,
        };
        let parsed = parse(text.as_bytes(), &source);
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        parsed.schema.unwrap()
    }

    fn rejected(settings: &str) -> Vec<NameProblem> {
        let text = format!("version: 1\nowner: app.test\nsettings:\n{settings}");
        accessors(&schema(&text)).unwrap_err()
    }

    #[test]
    fn the_accessors_are_in_the_order_of_their_paths() {
        let list = accessors(&schema(SCHEMA)).unwrap();
        let paths: Vec<&str> = list.iter().map(|a| a.path.as_str()).collect();
        let expected = [
            "name",
            "notifications",
            "ratio",
            "size",
            "theme",
            "wallpaper",
        ];
        assert_eq!(paths, expected);
    }

    #[test]
    fn each_kind_has_its_type() {
        let list = accessors(&schema(SCHEMA)).unwrap();
        let shapes: Vec<&Shape> = list.iter().map(|a| &a.shape).collect();
        assert!(matches!(shapes[0], Shape::Text { max: 64, .. }));
        assert_eq!(shapes[1], &Shape::Bool(true));
        assert_eq!(shapes[2], &Shape::Number(1.5));
        assert_eq!(shapes[3], &Shape::Int(48));
        let Shape::Choice { values, default } = shapes[4] else {
            panic!("an enumeration was expected");
        };
        assert_eq!(
            (values.variants.clone(), *default),
            (vec!["Light".into(), "Dark".into()], 1)
        );
        assert!(matches!(
            shapes[5],
            Shape::Text {
                max: TEXT_LIMIT,
                ..
            }
        ));
    }

    #[test]
    fn keys_that_give_one_name_are_a_collision() {
        let found = rejected(
            "  - {key: a/b, type: bool, default: true}\n  - {key: a_b, type: bool, default: true}\n",
        );
        assert!(found.iter().all(|p| p.code == "name_collision"));
        assert!(found.iter().any(|p| p.keys == ["a/b", "a_b"]));
    }

    #[test]
    fn options_that_give_one_name_are_a_collision() {
        let found =
            rejected("  - {key: a, type: enum, default: x.y, options: {x.y: One, x_y: Two}}\n");
        assert!(
            found
                .iter()
                .any(|p| p.code == "name_collision" && p.keys == ["a", "a"])
        );
    }

    #[test]
    fn identifiers_of_two_keys_in_c_can_collide() {
        let found = rejected(
            "  - {key: a, type: enum, default: b_c, options: {b_c: One}}\n  - {key: a_b, type: enum, default: c, options: {c: Two}}\n",
        );
        assert!(found.iter().any(|p| p.name == "MIKROS_SETTINGS_A_B_C"));
    }

    #[test]
    fn a_name_that_the_header_defines_is_a_collision() {
        let found = rejected("  - {key: status_t, type: enum, default: x, options: {x: One}}\n");
        assert!(found.iter().any(|p| p.name == "mikros_settings_status_t"));
    }

    #[test]
    fn an_option_without_a_letter_or_a_digit_has_no_name() {
        let found = rejected("  - {key: a, type: enum, default: \"é\", options: {\"é\": One}}\n");
        assert!(found.iter().any(|p| p.code == "empty_name"));
    }
}
