//! The keys of `shell.yaml` that the compositor reads itself (MIKSPEC-0075.R19):
//! `taskbar_form`, `auto`, which is the default, or `filled`
//! (MIKSPEC-0075.R42), and `wallpaper`, the name of an image file
//! (MIKSPEC-0075.R43). The other keys of the file belong to others.

/// The system's file, the configuration's file that overrides it as a whole,
/// and the user's, below the home folder.
pub const SYSTEM: &str = "/system/share/desktop/shell.yaml";
pub const CONFIG: &str = "/system/config/desktop/shell.yaml";
pub const USER: &str = "apps/system.compositor/data/shell.yaml";

/// What a file says of the keys.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Values {
    /// 1 for `auto` and 2 for `filled`.
    pub taskbar_form: Option<u32>,
    pub wallpaper: Option<String>,
}

/// The values of a file, or why it cannot be read.
pub fn parse(text: &[u8]) -> Result<Values, String> {
    let mut values = Values::default();
    let lines = text.split(|&b| b == b'\n');
    if lines
        .map(|l| l.trim_ascii())
        .all(|l| l.is_empty() || l.starts_with(b"#"))
    {
        return Ok(values);
    }

    let at =
        |line: usize, column: usize, what: &str| format!("line {line}, column {column}: {what}");
    let root =
        mikros_yaml::parse(text).map_err(|e| at(e.line, e.column, &format!("{:?}", e.kind)))?;
    let map = root.map().map_err(|e| at(e.line, e.column, "not a map"))?;

    if let Some(node) = map.get("taskbar_form") {
        values.taskbar_form = Some(match node.string() {
            Ok("auto") => 1,
            Ok("filled") => 2,
            Ok(_) => {
                let what = "taskbar_form is neither auto nor filled";
                return Err(at(node.line, node.column, what));
            }
            Err(e) => return Err(at(e.line, e.column, "taskbar_form is not text")),
        });
    }

    if let Some(node) = map.get("wallpaper") {
        values.wallpaper = Some(match node.string() {
            Ok(name) => name.to_owned(),
            Err(e) => return Err(at(e.line, e.column, "wallpaper is not text")),
        });
    }
    Ok(values)
}

/// The name that the compositor tells the `desktop`: the empty name when the
/// value is empty or holds `/`, or is `.` or `..`, which name no file
/// (MIKSPEC-0075.R43).
pub fn wallpaper_name(value: Option<&str>) -> String {
    match value {
        Some(name) if !name.is_empty() && !name.contains('/') && name != "." && name != ".." => {
            name.to_owned()
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_form_and_the_wallpaper() {
        let text = b"shell: system.mikros.shell\ntaskbar_form: filled\nwallpaper: blue.png\n";
        let values = parse(text).unwrap();
        assert_eq!(values.taskbar_form, Some(2));
        assert_eq!(values.wallpaper.as_deref(), Some("blue.png"));
        assert_eq!(
            parse(b"taskbar_form: auto\n").unwrap().taskbar_form,
            Some(1)
        );
    }

    #[test]
    fn says_nothing_without_the_keys() {
        assert_eq!(parse(b""), Ok(Values::default()));
        assert_eq!(parse(b"# nothing\n"), Ok(Values::default()));
        assert_eq!(
            parse(b"shell: system.mikros.shell\n"),
            Ok(Values::default())
        );
    }

    #[test]
    fn refuses_other_values_of_the_form_and_texts_that_are_not_text() {
        assert!(
            parse(b"taskbar_form: wide\n")
                .unwrap_err()
                .contains("neither")
        );
        assert!(parse(b"taskbar_form: [a]\n").is_err());
        assert!(parse(b"wallpaper: [a]\n").is_err());
    }

    #[test]
    fn a_name_with_a_slash_or_a_dot_names_no_file() {
        assert_eq!(wallpaper_name(Some("blue.png")), "blue.png");
        assert_eq!(wallpaper_name(None), "");
        assert_eq!(wallpaper_name(Some("")), "");
        assert_eq!(wallpaper_name(Some("a/b.png")), "");
        assert_eq!(wallpaper_name(Some("../x.png")), "");
        assert_eq!(wallpaper_name(Some(".")), "");
        assert_eq!(wallpaper_name(Some("..")), "");
    }
}
