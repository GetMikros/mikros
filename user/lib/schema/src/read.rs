//! Reading the typed members of a schema file, and collecting what is
//! wrong with them (MIKSPEC-0107.R14).

use crate::decimal::decimal;
use crate::problem::{Code, Problem};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use mikros_yaml::{Map, Node, Style, Value};

/// What a file is read for, and what has been found wrong with it.
pub struct Reader<'a> {
    /// The app ID or the package ID that the file is for.
    pub owner: &'a str,
    /// Whether the file is of the system image or of a package of the kind
    /// system (MIKSPEC-0107.R1).
    pub first_party: bool,
    pub problems: Vec<Problem>,
}

impl<'a> Reader<'a> {
    pub fn new(owner: &'a str, first_party: bool) -> Reader<'a> {
        Reader {
            owner,
            first_party,
            problems: Vec::new(),
        }
    }

    pub fn problem(&mut self, code: Code, line: usize, key: Option<&str>) {
        self.problems.push(Problem {
            code,
            line,
            key: key.map(ToString::to_string),
            warning: false,
        });
    }

    /// A warning, which does not make the file invalid.
    pub fn warning(&mut self, code: Code, line: usize, key: Option<&str>) {
        self.problems.push(Problem {
            code,
            line,
            key: key.map(ToString::to_string),
            warning: true,
        });
    }

    /// The longest label, in bytes (MIKSPEC-0107.R13).
    pub fn label_limit(&self) -> usize {
        if self.first_party { 256 } else { 160 }
    }

    /// The longest description, in bytes.
    pub fn description_limit(&self) -> usize {
        if self.first_party { 512 } else { 480 }
    }

    pub fn failed(&self) -> bool {
        self.problems.iter().any(|p| !p.warning)
    }

    /// The map of `node`, which is an error when it is something else.
    pub fn map<'n>(&mut self, node: &'n Node, key: Option<&str>) -> Option<Map<'n>> {
        node.map().ok().or_else(|| {
            self.problem(Code::InvalidType, node.line, key);
            None
        })
    }

    /// The items of the list `node`.
    pub fn list<'n>(&mut self, node: &'n Node, key: Option<&str>) -> Option<&'n [Node]> {
        node.list().ok().or_else(|| {
            self.problem(Code::InvalidType, node.line, key);
            None
        })
    }

    /// The text of the scalar `node`.
    pub fn string(&mut self, node: &Node, key: Option<&str>) -> Option<String> {
        match node.string() {
            Ok(text) => Some(text.to_string()),
            Err(_) => {
                self.problem(Code::InvalidType, node.line, key);
                None
            }
        }
    }

    pub fn boolean(&mut self, node: &Node, key: Option<&str>) -> Option<bool> {
        node.boolean().ok().or_else(|| {
            self.problem(Code::InvalidType, node.line, key);
            None
        })
    }

    /// A whole number from `min` to `max`, with `code` for a number
    /// outside them.
    pub fn integer(
        &mut self,
        node: &Node,
        min: i64,
        max: i64,
        code: Code,
        key: Option<&str>,
    ) -> Option<i64> {
        match node.integer(min, max) {
            Ok(value) => Some(value),
            Err(e) if e.kind == mikros_yaml::ErrorKind::OutOfRange => {
                self.problem(code, node.line, key);
                None
            }
            Err(_) => {
                self.problem(Code::InvalidType, node.line, key);
                None
            }
        }
    }

    /// A plain decimal number (MIKSPEC-0107.R3).
    pub fn number(&mut self, node: &Node, key: Option<&str>) -> Option<f64> {
        let value = match &node.value {
            Value::Scalar(text, Style::Plain) => decimal(text),
            _ => None,
        };
        if value.is_none() {
            self.problem(Code::InvalidType, node.line, key);
        }
        value
    }

    /// The text of `name` in `map`, when it has one.
    pub fn text_of(&mut self, map: &Map<'_>, name: &str, key: Option<&str>) -> Option<String> {
        let node = map.get(name)?;
        self.string(node, key)
    }

    pub fn flag_of(&mut self, map: &Map<'_>, name: &str, key: Option<&str>) -> Option<bool> {
        let node = map.get(name)?;
        self.boolean(node, key)
    }

    /// A text that is at most `limit` bytes, with `LimitExceeded` for a
    /// longer one.
    pub fn short_text(
        &mut self,
        map: &Map<'_>,
        name: &str,
        limit: usize,
        key: Option<&str>,
    ) -> Option<String> {
        let node = map.get(name)?;
        let text = self.string(node, key)?;
        if text.len() > limit {
            self.problem(Code::LimitExceeded, node.line, key);
            return None;
        }
        Some(text)
    }

    /// A text member that must be there, with `MissingField` otherwise.
    pub fn required_text(
        &mut self,
        map: &Map<'_>,
        name: &str,
        line: usize,
        key: Option<&str>,
    ) -> Option<String> {
        match map.get(name) {
            Some(node) => self.string(node, key),
            None => {
                self.problem(Code::MissingField, line, key);
                None
            }
        }
    }
}
