//! Options and colours of a setting (MIKSPEC-0107.R8).

use crate::members;
use crate::problem::Code;
use crate::read::Reader;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use mikros_yaml::{Map, Node};

/// The most options that a setting has (MIKSPEC-0107.R13).
const OPTIONS_MAX: usize = 256;

/// One option, or one named colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opt {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
    pub image: Option<String>,
    /// The colour of a named colour in the light and the dark scheme.
    pub light: Option<String>,
    pub dark: Option<String>,
}

/// The lists that a file names, for `{use: <name>}`.
pub type Sets = BTreeMap<String, Vec<Opt>>;

/// Where the options of an enumeration come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choices {
    Listed(Vec<Opt>),
    /// The files of a folder of the system image.
    Folder {
        path: String,
        pattern: String,
    },
    /// A method of a protocol of the owner.
    Owner {
        protocol: String,
        method: String,
    },
}

/// Whether `text` is `#` and six hexadecimal digits.
pub fn is_colour(text: &str) -> bool {
    text.strip_prefix('#')
        .is_some_and(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl Reader<'_> {
    /// The options that `node` gives, as a list, as a map from a value to
    /// a label, or as `{use: <name>}`. `colours` asks for `light` and
    /// `dark` too, and `value_limit` is the most bytes of a value.
    pub fn options(
        &mut self,
        node: &Node,
        sets: &Sets,
        colours: bool,
        value_limit: usize,
        key: Option<&str>,
    ) -> Option<Vec<Opt>> {
        if let Ok(map) = node.map() {
            if let [only] = map.0
                && only.key == "use"
            {
                return self.named(&only.value, sets, key);
            }
            return self.options_map(map, value_limit, key);
        }

        let items = self.list(node, key)?;
        if items.len() > OPTIONS_MAX {
            self.problem(Code::LimitExceeded, node.line, key);
            return None;
        }
        let mut options = Vec::new();
        for item in items {
            options.push(self.option(item, colours, value_limit, key)?);
        }
        Some(options)
    }

    fn named(&mut self, node: &Node, sets: &Sets, key: Option<&str>) -> Option<Vec<Opt>> {
        let name = self.string(node, key)?;
        match sets.get(&name) {
            Some(options) => Some(options.clone()),
            None => {
                self.problem(Code::UnknownOptionSet, node.line, key);
                None
            }
        }
    }

    /// Options as a map from a value to a label.
    fn options_map(
        &mut self,
        map: Map<'_>,
        value_limit: usize,
        key: Option<&str>,
    ) -> Option<Vec<Opt>> {
        if map.0.len() > OPTIONS_MAX {
            self.problem(
                Code::LimitExceeded,
                map.0.first().map_or(0, |e| e.line),
                key,
            );
            return None;
        }

        let mut options = Vec::new();
        for entry in map.0 {
            if entry.key.len() > value_limit {
                self.problem(Code::InvalidBounds, entry.line, key);
                return None;
            }

            let label = self.string(&entry.value, key)?;
            self.label_fits(&label, entry.line, key)?;
            options.push(Opt {
                value: entry.key.clone(),
                label,
                description: None,
                image: None,
                light: None,
                dark: None,
            });
        }
        Some(options)
    }

    fn label_fits(&mut self, label: &str, line: usize, key: Option<&str>) -> Option<()> {
        if label.len() > self.label_limit() {
            self.problem(Code::LimitExceeded, line, key);
            return None;
        }
        Some(())
    }

    fn option(
        &mut self,
        node: &Node,
        colours: bool,
        value_limit: usize,
        key: Option<&str>,
    ) -> Option<Opt> {
        let map = self.map(node, key)?;
        self.check_members(&map, members::OPTION, key);
        let value = self.required_text(&map, "value", node.line, key)?;
        if value.len() > value_limit {
            self.problem(Code::InvalidBounds, node.line, key);
            return None;
        }

        let label = self.required_text(&map, "label", node.line, key)?;
        self.label_fits(&label, node.line, key)?;
        let description = self.short_text(&map, "description", self.description_limit(), key);
        let image = self.text_of(&map, "image", key);
        let (light, dark) = if colours {
            (
                self.colour(&map, "light", node.line, key)?,
                self.colour(&map, "dark", node.line, key)?,
            )
        } else {
            (None, None)
        };

        Some(Opt {
            value,
            label,
            description,
            image,
            light,
            dark,
        })
    }

    /// The colour `name` of a named colour, which must be there.
    fn colour(
        &mut self,
        map: &Map<'_>,
        name: &str,
        line: usize,
        key: Option<&str>,
    ) -> Option<Option<String>> {
        let text = self.required_text(map, name, line, key)?;
        if !is_colour(&text) {
            self.problem(Code::InvalidType, line, key);
            return None;
        }
        Some(Some(text))
    }

    /// `options_from` as a folder or a method of the owner.
    pub fn choices_from(&mut self, node: &Node, key: Option<&str>) -> Option<Choices> {
        let map = self.map(node, key)?;
        self.check_members(&map, members::OPTIONS_FROM, key);
        let kind = self.required_text(&map, "kind", node.line, key)?;

        match kind.as_str() {
            "folder" => Some(Choices::Folder {
                path: self.required_text(&map, "path", node.line, key)?,
                pattern: self.required_text(&map, "pattern", node.line, key)?,
            }),
            "owner" => Some(Choices::Owner {
                protocol: self.required_text(&map, "protocol", node.line, key)?,
                method: self.required_text(&map, "method", node.line, key)?,
            }),
            _ => {
                self.problem(Code::InvalidType, node.line, key);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_colour;

    #[test]
    fn a_colour_is_a_hash_and_six_digits() {
        assert!(is_colour("#00aAfF"));
        assert!(!is_colour("00aaff"));
        assert!(!is_colour("#00aaf"));
        assert!(!is_colour("#00aaffa"));
        assert!(!is_colour("#00aagg"));
    }
}
