//! Literals in the generated files. Their bytes depend on the value alone,
//! not on tables of the toolchain that runs the tool (MIKSPEC-0109.R12).

use std::fmt::Write;

/// A Rust string literal: printable ASCII is kept, except `"` and `\`, and
/// every other character is written as a `\u{...}` escape.
pub fn rust_text(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            ' '..='~' => out.push(c),
            _ => write!(out, "\\u{{{:x}}}", c as u32).unwrap(),
        }
    }
    out.push('"');
    out
}

/// A C string literal: printable ASCII is kept, except `\`, `"` and `?`
/// (which could start a trigraph), and every other byte is a three digit
/// octal escape.
// The writer of the C file, which comes with its command, uses it.
#[allow(dead_code)]
pub fn c_text(text: &str) -> String {
    let mut out = String::from("\"");
    for byte in text.bytes() {
        match byte {
            b'"' | b'\\' | b'?' => {
                out.push('\\');
                out.push(byte as char);
            }
            b' '..=b'~' => out.push(byte as char),
            _ => write!(out, "\\{byte:03o}").unwrap(),
        }
    }
    out.push('"');
    out
}

/// A floating point literal that reads back as the same number, in Rust and
/// in C.
pub fn number(value: f64) -> String {
    format!("{value:?}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_text_escapes_what_is_not_plain_ascii() {
        assert_eq!(rust_text("a \"b\" \\ c"), r#""a \"b\" \\ c""#);
        assert_eq!(rust_text("é\n"), r#""\u{e9}\u{a}""#);
    }

    #[test]
    fn c_text_escapes_bytes_and_question_marks() {
        assert_eq!(c_text("a\"b\\?"), r#""a\"b\\\?""#);
        assert_eq!(c_text("é\n"), r#""\303\251\012""#);
    }

    #[test]
    fn numbers_read_back_as_the_same_value() {
        for value in [1.5, 2.0, 1e21, 1e-7, -0.5, 0.1] {
            assert_eq!(number(value).parse::<f64>().unwrap(), value);
        }
        assert_eq!(number(2.0), "2.0");
        assert_eq!(number(1e21), "1e21");
    }
}
