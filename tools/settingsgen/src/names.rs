//! The names in the generated files, which come from the keys and the
//! options of the schema alone (MIKSPEC-0109.R8): the same schema always
//! gives the same names, and a key that is added never renames another.

/// The words that a field of a Rust struct cannot be named.
const KEYWORDS: &[&str] = &[
    "Self", "abstract", "as", "async", "await", "become", "box", "break", "const", "continue",
    "crate", "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if",
    "impl", "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub",
    "ref", "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// The name of the field that holds the accessor of the key `path`.
pub fn field(path: &str) -> String {
    let mut name = path.replace('/', "_");
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert(0, '_');
    }
    if name == "_" {
        return "__".into();
    }
    if KEYWORDS.contains(&name.as_str()) {
        name.push('_');
    }
    name
}

/// The name of the type of the key `path`, and of the enumeration of its
/// options.
pub fn type_name(path: &str) -> String {
    let mut name = String::new();
    for word in path.split(['/', '_']).filter(|w| !w.is_empty()) {
        name.push_str(&capitalised(word));
    }
    if name.is_empty() {
        name.push('K');
    }
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert(0, 'K');
    }
    if name == "Self" {
        name.push('_');
    }
    name
}

/// The names of the variants of an enumeration of `options`, in their
/// order. An option that gives no name, or one that is already taken, is
/// named by its position.
pub fn variants(options: &[String]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (index, option) in options.iter().enumerate() {
        let mut name = String::new();
        for word in option.split(|c: char| !c.is_ascii_alphanumeric()) {
            name.push_str(&capitalised(word));
        }
        if name.starts_with(|c: char| c.is_ascii_digit()) {
            name.insert(0, 'V');
        } else if name.is_empty() || names.contains(&name) {
            name = format!("V_{index}");
        }
        if name == "Self" {
            name.push('_');
        }
        names.push(name);
    }
    names
}

/// Whether a name from `variants` is not in the style of Rust.
pub fn is_unusual(variant: &str) -> bool {
    variant.contains('_')
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_field_is_the_path_with_underscores() {
        assert_eq!(field("size"), "size");
        assert_eq!(field("view/icon_size"), "view_icon_size");
    }

    #[test]
    fn a_field_that_is_a_keyword_or_a_digit_is_changed() {
        assert_eq!(field("type"), "type_");
        assert_eq!(field("self"), "self_");
        assert_eq!(field("3d/mode"), "_3d_mode");
        assert_eq!(field("_"), "__");
    }

    #[test]
    fn a_type_name_joins_the_words_of_the_path() {
        assert_eq!(type_name("size"), "Size");
        assert_eq!(type_name("view/icon_size"), "ViewIconSize");
        assert_eq!(type_name("3d/mode"), "K3dMode");
        assert_eq!(type_name("self"), "Self_");
        assert_eq!(type_name("_"), "K");
    }

    #[test]
    fn variants_come_from_the_words_of_an_option() {
        let names = variants(&options(&["light", "high_contrast", "plain.png"]));
        assert_eq!(names, ["Light", "HighContrast", "PlainPng"]);
    }

    #[test]
    fn an_option_that_gives_no_name_or_a_taken_one_is_named_by_position() {
        let names = variants(&options(&["light", "Light", "", "é", "3d", "self"]));
        assert_eq!(names, ["Light", "V_1", "V_2", "V_3", "V3d", "Self_"]);
        assert!(is_unusual("V_1"));
        assert!(!is_unusual("V3d"));
    }
}
