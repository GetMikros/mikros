//! The keyboard file `/system/config/keyboard.yaml`: the setup sets its
//! `layout` and `variant` and keeps every other line (MIKSPEC-0104.R3).

pub const PATH: &str = "/system/config/keyboard.yaml";

/// The YAML for a value: plain when it is a name, quoted otherwise.
fn value(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.');
    match plain {
        true => text.to_owned(),
        false => format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")),
    }
}

/// Whether `line` sets the top-level key `key`.
fn sets(line: &str, key: &str) -> bool {
    line.strip_prefix(key)
        .is_some_and(|rest| rest.trim_start().starts_with(':'))
}

/// The text of the keyboard file `existing`, with `layout` and `variant` set
/// as given and every other line kept, as it was. A key that the file has
/// already is replaced where it stands, and one that it lacks is added at the
/// end.
pub fn with_layout(existing: &str, layout: &str, variant: &str) -> String {
    // Split at line feeds only, so that a carriage return stays with its line.
    let mut lines: Vec<String> = existing.split('\n').map(str::to_owned).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    for (key, text) in [("layout", layout), ("variant", variant)] {
        let line = format!("{key}: {}", value(text));
        match lines.iter().position(|l| sets(l, key)) {
            Some(at) => lines[at] = line,
            None => lines.push(line),
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_file_that_has_nothing() {
        assert_eq!(with_layout("", "de", ""), "layout: de\nvariant: \"\"\n");
        assert_eq!(with_layout("", "us", "intl"), "layout: us\nvariant: intl\n");
    }

    #[test]
    fn replaces_the_keys_where_they_stand_and_keeps_every_other_line() {
        let before = "# the keyboard\nmodel: pc105\nlayout: us\noptions: ctrl:nocaps\nrepeat_rate: 30\nvariant: intl\n";
        let after = with_layout(before, "de", "nodeadkeys");
        assert_eq!(
            after,
            "# the keyboard\nmodel: pc105\nlayout: de\noptions: ctrl:nocaps\nrepeat_rate: 30\nvariant: nodeadkeys\n"
        );
    }

    #[test]
    fn adds_a_missing_key_at_the_end_and_does_not_mistake_a_longer_key() {
        let before = "layout: us\nlayout_extra: 1\n";
        let after = with_layout(before, "fr", "");
        assert_eq!(after, "layout: fr\nlayout_extra: 1\nvariant: \"\"\n");
    }

    #[test]
    fn keeps_carriage_returns_comments_and_indented_keys_of_other_lines() {
        let before = "# a\r\nmodel: pc105\r\n  layout: nested\r\nlayout: us # now\r\n";
        let after = with_layout(before, "fr", "oss");
        assert_eq!(
            after,
            "# a\r\nmodel: pc105\r\n  layout: nested\r\nlayout: fr\nvariant: oss\n"
        );
    }

    #[test]
    fn quotes_what_is_not_a_plain_name() {
        assert_eq!(value("a b"), "\"a b\"");
        assert_eq!(value("a\"b"), "\"a\\\"b\"");
        assert_eq!(value("us"), "us");
        assert_eq!(value(""), "\"\"");
    }

    #[test]
    fn the_result_parses_as_a_yaml_map_with_the_keys() {
        let text = with_layout("repeat_rate: 20\n", "gb", "extd");
        let root = mikros_yaml::parse(text.as_bytes()).unwrap();
        let map = root.map().unwrap();
        assert_eq!(map.get("layout").unwrap().string().unwrap(), "gb");
        assert_eq!(map.get("variant").unwrap().string().unwrap(), "extd");
        assert_eq!(map.get("repeat_rate").unwrap().integer(0, 100).unwrap(), 20);
    }
}
