//! The settings that the Settings app reads and changes through
//! `mikros_settings_v1` (MIKSPEC-0076.R34): which keys there are and what
//! values they take, what each has now and where it comes from, and how a
//! change is written into the user's file with every other key kept. It reads
//! and writes no file itself.

use std::collections::BTreeMap;

/// The file that a key is in (MIKSPEC-0075.R19).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum File {
    Theme,
    Shell,
    Accessibility,
}

impl File {
    pub const ALL: [File; 3] = [File::Theme, File::Shell, File::Accessibility];

    pub fn name(self) -> &'static str {
        match self {
            File::Theme => "theme.yaml",
            File::Shell => "shell.yaml",
            File::Accessibility => "accessibility.yaml",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// What values a key takes.
#[derive(Clone, Copy, Debug)]
enum Kind {
    /// One of these words.
    Choice(&'static [&'static str]),
    Bool,
    /// An integer in the range, which counts as the nearest in it when
    /// `clamp`.
    Int {
        min: i64,
        max: i64,
        clamp: bool,
    },
    /// A colour `#rrggbb` or one of the names of the accents.
    Accent,
    /// A file name of the wallpapers' folder.
    Wallpaper,
}

/// A key of the settings.
#[derive(Debug)]
pub struct Key {
    pub name: &'static str,
    pub file: File,
    kind: Kind,
    /// The value when no file gives the key.
    default: &'static str,
}

/// The names of the accents (MIKSPEC-0066.R48).
pub const ACCENTS: [&str; 8] = [
    "blue", "purple", "pink", "red", "orange", "yellow", "green", "graphite",
];

const fn key(name: &'static str, file: File, kind: Kind, default: &'static str) -> Key {
    Key {
        name,
        file,
        kind,
        default,
    }
}

const fn int(min: i64, max: i64, clamp: bool) -> Kind {
    Kind::Int { min, max, clamp }
}

/// The keys of `theme.yaml`.
const THEME: [Key; 6] = [
    key(
        "scheme",
        File::Theme,
        Kind::Choice(&["light", "dark"]),
        "light",
    ),
    key("accent", File::Theme, Kind::Accent, "blue"),
    key("accent_folders", File::Theme, Kind::Bool, "false"),
    key(
        "material_transparency",
        File::Theme,
        int(0, 100, true),
        "50",
    ),
    key("vibrancy", File::Theme, int(0, 100, true), "50"),
    key("noise", File::Theme, int(0, 5, true), "2"),
];

/// The keys of `shell.yaml`.
const SHELL: [Key; 3] = [
    key("taskbar_form", File::Shell, Kind::Choice(FORMS), "auto"),
    key(
        "taskbar_form_maximized",
        File::Shell,
        Kind::Choice(FORMS),
        "auto",
    ),
    key("wallpaper", File::Shell, Kind::Wallpaper, ""),
];

/// The values of the forms of the taskbar (MIKSPEC-0075.R49).
const FORMS: &[&str] = &["auto", "detached", "floating", "filled"];

/// The keys of `accessibility.yaml` for the look of the desktop.
const LOOK: [Key; 3] = [
    key("reduce_motion", File::Accessibility, Kind::Bool, "false"),
    key(
        "reduce_transparency",
        File::Accessibility,
        Kind::Bool,
        "false",
    ),
    key(
        "contrast",
        File::Accessibility,
        Kind::Choice(&["normal", "high"]),
        "normal",
    ),
];

/// The keys of `accessibility.yaml` for sizes.
const SIZES: [Key; 2] = [
    key(
        "text_scale",
        File::Accessibility,
        int(100, 300, false),
        "100",
    ),
    key(
        "pointer_size",
        File::Accessibility,
        int(24, 128, false),
        "24",
    ),
];

/// The keys of `accessibility.yaml` for the keyboard, with those of the key
/// repeat, which the system's `/system/config/keyboard.yaml` gives too.
const KEYBOARD: [Key; 5] = [
    key("sticky_keys", File::Accessibility, Kind::Bool, "false"),
    key("slow_keys", File::Accessibility, int(0, 2000, false), "0"),
    key("bounce_keys", File::Accessibility, int(0, 2000, false), "0"),
    key("repeat_rate", File::Accessibility, int(0, 100, false), "25"),
    key(
        "repeat_delay",
        File::Accessibility,
        int(100, 2000, false),
        "600",
    ),
];

/// The key `name`, if it is one that the Settings app may use.
pub fn find(name: &str) -> Option<&'static Key> {
    all().find(|k| k.name == name)
}

/// All keys, in the order in which the compositor tells their values.
pub fn all() -> impl Iterator<Item = &'static Key> {
    THEME
        .iter()
        .chain(&SHELL)
        .chain(&LOOK)
        .chain(&SIZES)
        .chain(&KEYBOARD)
}

/// Why a request fails, with the code of the protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    UnknownKey = 1,
    InvalidValue = 2,
    WriteFailed = 3,
    InvalidFile = 4,
}

/// A colour `#rrggbb` with hex digits in either case, written in lower case.
fn colour(text: &str) -> Option<String> {
    let hex = text.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("#{}", hex.to_ascii_lowercase()))
}

/// The digits of a number written with decimal digits only.
fn digits(text: &str) -> Option<i64> {
    (!text.is_empty() && text.len() <= 9 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

impl Key {
    /// The value in its written form, when `text` fits the key: `true` or
    /// `false`, decimal digits, a word, a colour in lower case or a name.
    pub fn normalise(&self, text: &str) -> Result<String, Error> {
        let invalid = Err(Error::InvalidValue);

        match self.kind {
            Kind::Choice(words) => words
                .contains(&text)
                .then(|| text.to_owned())
                .ok_or(Error::InvalidValue),
            Kind::Bool => match text {
                "true" | "false" => Ok(text.to_owned()),
                _ => invalid,
            },
            Kind::Int { min, max, clamp } => {
                let Some(n) = digits(text) else {
                    return invalid;
                };
                if (min..=max).contains(&n) {
                    Ok(n.to_string())
                } else if clamp {
                    Ok(n.clamp(min, max).to_string())
                } else {
                    invalid
                }
            }

            Kind::Accent => match ACCENTS.contains(&text) {
                true => Ok(text.to_owned()),
                false => colour(text).ok_or(Error::InvalidValue),
            },
            Kind::Wallpaper => match text {
                "" | "." | ".." => invalid,
                t if t.contains('/') => invalid,
                t => Ok(t.to_owned()),
            },
        }
    }

    /// The value as the text of a file's line: a colour is quoted
    /// (MIKSPEC-0066.R48), and so is any text that is not plain.
    fn written(&self, value: &str) -> String {
        let plain = value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        match (self.kind, plain) {
            (Kind::Accent, _) if value.starts_with('#') => format!("\"{value}\""),
            (_, true) => value.to_owned(),
            _ => format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")),
        }
    }
}

/// What a file says: the value of each of its keys that it has, in the
/// written form.
pub type Values = BTreeMap<&'static str, String>;

/// The keys of `file` that `text` gives, or why the file is invalid. A value
/// that does not fit its key is left out, as the readers of the files do.
pub fn parse(file: File, text: &[u8]) -> Result<Values, String> {
    let mut values = Values::new();
    let comment = |l: &[u8]| l.trim_ascii().is_empty() || l.trim_ascii().starts_with(b"#");
    if text.split(|&b| b == b'\n').all(comment) {
        return Ok(values);
    }

    let at =
        |line: usize, column: usize, what: &str| format!("line {line}, column {column}: {what}");
    let root =
        mikros_yaml::parse(text).map_err(|e| at(e.line, e.column, &format!("{:?}", e.kind)))?;
    let map = root.map().map_err(|e| at(e.line, e.column, "not a map"))?;

    for key in all().filter(|k| k.file == file) {
        let Some(node) = map.get(key.name) else {
            continue;
        };
        let read = match key.kind {
            Kind::Bool => node.boolean().ok().map(|b| b.to_string()),
            Kind::Int { .. } => node.integer(i64::MIN, i64::MAX).ok().map(|n| n.to_string()),
            _ => node.string().ok().map(str::to_owned),
        };
        if let Some(value) = read.and_then(|r| key.normalise(&r).ok()) {
            values.insert(key.name, value);
        }
    }
    Ok(values)
}

/// A user's file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum User {
    Absent,
    /// The file is not valid, so that its keys count as none until it is
    /// removed.
    Invalid,
    Present(Values),
}

/// The files that give the settings: for each file the system's, with the
/// configuration's file instead when there is one, the user's, and for the
/// key repeat `/system/config/keyboard.yaml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layers {
    pub base: [Values; 3],
    pub repeat: Values,
    pub user: [User; 3],
}

impl Default for Layers {
    fn default() -> Layers {
        Layers {
            base: Default::default(),
            repeat: Values::new(),
            user: [User::Absent, User::Absent, User::Absent],
        }
    }
}

impl Layers {
    /// What `key` has now, and where it comes from: 1 when no file gives it,
    /// 2 for a system file and 3 for the user's.
    pub fn value(&self, key: &Key) -> (String, u32) {
        if let User::Present(values) = &self.user[key.file.index()]
            && let Some(v) = values.get(key.name)
        {
            return (v.clone(), 3);
        }
        let repeat = key.name.starts_with("repeat_");
        let base = if repeat {
            &self.repeat
        } else {
            &self.base[key.file.index()]
        };
        match base.get(key.name) {
            Some(v) => (v.clone(), 2),
            None => (key.default.to_owned(), 1),
        }
    }

    /// Makes `user` what the user's file of `file` is.
    pub fn set_user(&mut self, file: File, user: User) {
        self.user[file.index()] = user;
    }

    /// The value and source of every key.
    pub fn values(&self) -> Vec<(&'static str, String, u32)> {
        all()
            .map(|k| {
                let (value, source) = self.value(k);
                (k.name, value, source)
            })
            .collect()
    }

    /// Whether the user's file of `file` is invalid.
    pub fn invalid(&self, file: File) -> bool {
        self.user[file.index()] == User::Invalid
    }
}

/// `old`, the text of a user's file or none, with the line of `key` set to
/// `value` or, without one, removed, and every other line kept.
pub fn edit(old: Option<&str>, key: &Key, value: Option<&str>) -> String {
    let mut lines: Vec<String> = old.unwrap_or("").lines().map(str::to_owned).collect();
    let at = lines.iter().position(|l| {
        l.strip_prefix(key.name)
            .is_some_and(|rest| rest.trim_start().starts_with(':'))
    });

    match (at, value) {
        (Some(i), Some(v)) => lines[i] = format!("{}: {}", key.name, key.written(v)),
        (Some(i), None) => {
            lines.remove(i);
        }
        (None, Some(v)) => lines.push(format!("{}: {}", key.name, key.written(v))),
        (None, None) => {}
    }
    match lines.is_empty() {
        true => String::new(),
        false => lines.join("\n") + "\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> &'static Key {
        find(name).unwrap()
    }

    #[test]
    fn knows_the_keys_that_the_requirement_names_and_no_others() {
        assert_eq!(all().count(), 19);
        for name in [
            "scheme",
            "accent",
            "wallpaper",
            "taskbar_form",
            "repeat_delay",
            "slow_keys",
        ] {
            assert!(find(name).is_some(), "{name}");
        }

        for name in [
            "font",
            "font_size",
            "cursor",
            "tools",
            "screen_reader",
            "reader_key",
            "login_tools",
            "nope",
            "",
        ] {
            assert!(find(name).is_none(), "{name}");
        }
        assert_eq!(key("noise").file, File::Theme);
        assert_eq!(key("taskbar_form").file, File::Shell);
        assert_eq!(key("repeat_rate").file, File::Accessibility);
    }

    #[test]
    fn takes_values_of_the_form_and_the_range_of_the_key() {
        let ok = |k: &str, v: &str| key(k).normalise(v);
        assert_eq!(ok("accent_folders", "true"), Ok("true".into()));
        assert_eq!(ok("accent_folders", "True"), Err(Error::InvalidValue));
        assert_eq!(ok("accent_folders", ""), Err(Error::InvalidValue));
        assert_eq!(ok("scheme", "dark"), Ok("dark".into()));
        assert_eq!(ok("scheme", "blue"), Err(Error::InvalidValue));
        assert_eq!(ok("text_scale", "100"), Ok("100".into()));
        assert_eq!(ok("text_scale", "99"), Err(Error::InvalidValue));
        assert_eq!(ok("text_scale", "1e2"), Err(Error::InvalidValue));
        assert_eq!(ok("text_scale", "+150"), Err(Error::InvalidValue));
        assert_eq!(ok("repeat_delay", "2000"), Ok("2000".into()));
        assert_eq!(ok("repeat_delay", "2001"), Err(Error::InvalidValue));
    }

    #[test]
    fn counts_an_integer_outside_the_range_as_the_nearest_where_the_theme_says_so() {
        assert_eq!(key("vibrancy").normalise("150"), Ok("100".into()));
        assert_eq!(key("noise").normalise("9"), Ok("5".into()));
        assert_eq!(key("material_transparency").normalise("0"), Ok("0".into()));
        // The accessibility keys have no such rule.
        assert_eq!(
            key("pointer_size").normalise("200"),
            Err(Error::InvalidValue)
        );
    }

    #[test]
    fn takes_an_accent_as_a_name_or_a_colour_in_either_case() {
        assert_eq!(key("accent").normalise("purple"), Ok("purple".into()));
        assert_eq!(key("accent").normalise("#FF8800"), Ok("#ff8800".into()));
        assert_eq!(key("accent").normalise("#ff880"), Err(Error::InvalidValue));
        assert_eq!(key("accent").normalise("teal"), Err(Error::InvalidValue));
        assert_eq!(key("accent").normalise("ff8800"), Err(Error::InvalidValue));
    }

    #[test]
    fn takes_a_wallpaper_that_names_a_file() {
        assert_eq!(
            key("wallpaper").normalise("blue.png"),
            Ok("blue.png".into())
        );
        for bad in ["", ".", "..", "a/b.png", "/x"] {
            assert_eq!(
                key("wallpaper").normalise(bad),
                Err(Error::InvalidValue),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn reads_the_keys_of_a_file_and_leaves_out_what_does_not_fit() {
        let text = b"scheme: dark\naccent: \"#0A84FF\"\nvibrancy: 80\nnoise: 99\nfont: serif\naccent_folders: maybe\n";
        let values = parse(File::Theme, text).unwrap();
        assert_eq!(values.get("scheme").unwrap(), "dark");
        assert_eq!(values.get("accent").unwrap(), "#0a84ff");
        assert_eq!(values.get("vibrancy").unwrap(), "80");
        assert_eq!(values.get("noise").unwrap(), "5");
        // A key of another file, an unknown one and a value that does not fit.
        assert!(!values.contains_key("font") && !values.contains_key("accent_folders"));
        assert!(parse(File::Theme, b"# nothing\n").unwrap().is_empty());
        assert!(parse(File::Theme, b"scheme: [dark\n").is_err());
        assert!(parse(File::Theme, b"- a\n").is_err());
    }

    #[test]
    fn gives_each_key_the_value_of_its_layer_and_tells_which() {
        let mut layers = Layers::default();
        assert_eq!(layers.value(key("noise")), ("2".into(), 1));
        layers.base[File::Theme.index()].insert("noise", "4".into());
        assert_eq!(layers.value(key("noise")), ("4".into(), 2));
        let mut user = Values::new();
        user.insert("noise", "0".into());
        layers.user[File::Theme.index()] = User::Present(user);
        assert_eq!(layers.value(key("noise")), ("0".into(), 3));

        // The key repeat's system layer is another file.
        layers.repeat.insert("repeat_rate", "40".into());
        assert_eq!(layers.value(key("repeat_rate")), ("40".into(), 2));
        assert_eq!(layers.value(key("repeat_delay")), ("600".into(), 1));
        // An invalid file of the user gives nothing.
        layers.user[File::Theme.index()] = User::Invalid;
        assert_eq!(layers.value(key("noise")), ("4".into(), 2));
        assert!(layers.invalid(File::Theme));
        assert_eq!(layers.values().len(), 19);
    }

    #[test]
    fn writes_a_key_into_a_file_with_the_others_kept() {
        let old = "# my theme\nscheme: dark\nnoise: 3\n";
        assert_eq!(
            edit(Some(old), key("noise"), Some("1")),
            "# my theme\nscheme: dark\nnoise: 1\n"
        );
        assert_eq!(
            edit(Some(old), key("vibrancy"), Some("70")),
            format!("{old}vibrancy: 70\n")
        );
        assert_eq!(edit(None, key("scheme"), Some("light")), "scheme: light\n");

        assert_eq!(
            edit(Some(old), key("scheme"), None),
            "# my theme\nnoise: 3\n"
        );
        assert_eq!(edit(Some(old), key("accent"), None), old);
        assert_eq!(edit(Some("noise: 3\n"), key("noise"), None), "");
        // A colour is quoted, and a key whose name only starts like it is left.
        assert_eq!(
            edit(None, key("accent"), Some("#ff8800")),
            "accent: \"#ff8800\"\n"
        );
        assert_eq!(
            edit(Some("accent_folders: true\n"), key("accent"), Some("red")),
            "accent_folders: true\naccent: red\n"
        );
    }

    #[test]
    fn quotes_text_that_is_not_plain() {
        assert_eq!(
            edit(None, key("wallpaper"), Some("my wall.png")),
            "wallpaper: \"my wall.png\"\n"
        );
        assert_eq!(
            edit(None, key("wallpaper"), Some("a\"b.png")),
            "wallpaper: \"a\\\"b.png\"\n"
        );
        // What is written is read back as it was.
        let text = edit(None, key("wallpaper"), Some("my: wall.png"));
        assert_eq!(
            parse(File::Shell, text.as_bytes())
                .unwrap()
                .get("wallpaper")
                .unwrap(),
            "my: wall.png"
        );
    }
}
