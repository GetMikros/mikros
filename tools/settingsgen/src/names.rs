//! The names in the generated files, which come from the keys and the
//! options of the schema alone (MIKSPEC-0109.R14): the same schema always
//! gives the same names, and a key that is added never renames another.

/// The words that a name in Rust cannot be, as written in the file: the
/// keywords in lower case, and `Self`, which is the only one that upper
/// camel case can make.
const KEYWORDS: &[&str] = &[
    "Self", "abstract", "as", "async", "await", "become", "box", "break", "const", "continue",
    "crate", "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if",
    "impl", "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub",
    "ref", "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// The name of a key: its path, with each `/` replaced by `_`.
pub fn key(path: &str) -> String {
    path.replace('/', "_")
}

/// The name of an option: its value, with each byte that is not a letter, a
/// digit or `_` replaced by `_`.
pub fn option(value: &str) -> String {
    let byte = |b: u8| {
        if b.is_ascii_alphanumeric() || b == b'_' {
            b as char
        } else {
            '_'
        }
    };
    value.bytes().map(byte).collect()
}

/// Whether a name has a letter or a digit, and so gives a name in Rust.
pub fn is_named(name: &str) -> bool {
    name.bytes().any(|b| b.is_ascii_alphanumeric())
}

/// A name in upper camel case: the first letter of each part between `_` is
/// a capital, `V` comes first when it starts with a digit, and `_` follows
/// when it is a keyword of Rust.
pub fn camel(name: &str) -> String {
    let mut out = String::new();
    for part in name.split('_').filter(|p| !p.is_empty()) {
        let mut chars = part.chars();
        let first = chars.next().unwrap_or_default();
        out.push(first.to_ascii_uppercase());
        out.push_str(chars.as_str());
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, 'V');
    }
    keyword_safe(out)
}

/// The name of the field of a key: the name in lower case, with `k_` first
/// when it starts with a digit and `_` after it when it is a keyword.
pub fn field(name: &str) -> String {
    let mut out = name.to_ascii_lowercase();
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert_str(0, "k_");
    }
    keyword_safe(out)
}

fn keyword_safe(mut name: String) -> String {
    if KEYWORDS.contains(&name.as_str()) {
        name.push('_');
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_its_path_with_underscores() {
        assert_eq!(key("size"), "size");
        assert_eq!(key("view/icon_size"), "view_icon_size");
    }

    #[test]
    fn an_option_is_its_value_with_other_bytes_replaced() {
        assert_eq!(option("high_contrast"), "high_contrast");
        assert_eq!(option("plain.png"), "plain_png");
        assert_eq!(option("é"), "__");
        assert!(!is_named(&option("é")));
        assert!(is_named("a_"));
    }

    #[test]
    fn upper_camel_case_joins_the_parts() {
        assert_eq!(camel("view_icon_size"), "ViewIconSize");
        assert_eq!(camel("plain_png"), "PlainPng");
        assert_eq!(camel("a__b"), "AB");
        assert_eq!(camel("3d_mode"), "V3dMode");
        assert_eq!(camel("self"), "Self_");
    }

    #[test]
    fn a_field_is_in_lower_case_and_is_no_keyword_or_digit() {
        assert_eq!(field("view_icon_size"), "view_icon_size");
        assert_eq!(field("type"), "type_");
        assert_eq!(field("3d_mode"), "k_3d_mode");
        assert_eq!(field("Self"), "self_");
    }
}
