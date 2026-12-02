//! What the generated files hold for each key of a schema: the model that
//! both writers read (MIKSPEC-0109.R8). The type that each kind of key has
//! is chosen here and nowhere else.

use crate::names;
use mikros_schema::{Kind, Options, Schema, Value};
use std::collections::BTreeMap;

/// The longest text of an option or a color that a key holds, in bytes.
const TEXT_LIMIT: usize = 128;

/// The options of an enumeration, with the name of each variant.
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
    /// The name of its field, and of the function that reads it.
    pub field: String,
    /// The name of its type, and of the enumeration of its options.
    pub type_name: String,
    pub shape: Shape,
}

/// Two keys that give the same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collision {
    pub first: String,
    pub second: String,
    pub name: String,
}

/// The accessors of `schema`, in the order of their key paths: the
/// settings that the owner keeps have none.
pub fn accessors(schema: &Schema) -> Result<Vec<Accessor>, Collision> {
    let mut found = BTreeMap::new();
    for setting in schema.settings.iter().filter(|s| !s.def.owner_backed) {
        let path = setting
            .def
            .key
            .strip_prefix(&schema.owner)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(&setting.def.key);
        let shape = shape(&setting.def.kind, &setting.def.default);
        found.insert(path.to_string(), accessor(path, shape));
    }
    let list: Vec<Accessor> = found.into_values().collect();
    no_collisions(&list)?;
    Ok(list)
}

fn accessor(path: &str, shape: Shape) -> Accessor {
    Accessor {
        path: path.into(),
        field: names::field(path),
        type_name: names::type_name(path),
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
        variants: names::variants(options),
    }
}

/// Whether two accessors have the same field or the same type name.
fn no_collisions(list: &[Accessor]) -> Result<(), Collision> {
    let mut fields: BTreeMap<&str, &str> = BTreeMap::new();
    let mut types: BTreeMap<&str, &str> = BTreeMap::new();
    for item in list {
        for (taken, name) in [(&mut fields, &item.field), (&mut types, &item.type_name)] {
            if let Some(first) = taken.insert(name, &item.path) {
                return Err(Collision {
                    first: first.into(),
                    second: item.path.clone(),
                    name: name.clone(),
                });
            }
        }
    }
    Ok(())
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
        };
        let parsed = parse(text.as_bytes(), &source);
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        parsed.schema.unwrap()
    }

    #[test]
    fn the_accessors_are_in_the_order_of_their_paths() {
        let list = accessors(&schema(SCHEMA)).unwrap();
        let paths: Vec<&str> = list.iter().map(|a| a.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "name",
                "notifications",
                "ratio",
                "size",
                "theme",
                "wallpaper"
            ]
        );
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
            (["Light", "Dark"].map(String::from).to_vec(), 1)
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
        let text = "version: 1
owner: app.test
settings:
  - {key: a/b, type: bool, default: true}
  - {key: a_b, type: bool, default: true}
";
        let collision = accessors(&schema(text)).unwrap_err();
        assert_eq!(collision.first, "a/b");
        assert_eq!(collision.second, "a_b");
    }
}
