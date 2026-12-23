//! The theme of the desktop (MIKSPEC-0066.R27): the values of the
//! system's `theme.yaml`, or of the configuration's, which replaces it as
//! a whole, with those that the user's file sets over them. A file that
//! cannot be read or parsed sets none, and keys that the theme does not
//! have are ignored (MIKSPEC-0082.R5).

/// The system's file, the configuration's and the user's, below the home
/// folder.
pub const SYSTEM: &str = "/system/share/desktop/theme.yaml";
pub const CONFIG: &str = "/system/config/desktop/theme.yaml";
pub const USER: &str = "apps/system.compositor/data/theme.yaml";
/// The file that gives the colours of the names of accents
/// (MIKSPEC-0066.R48).
pub const ACCENTS: &str = "/system/share/desktop/accents.yaml";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scheme {
    #[default]
    Light,
    Dark,
}

/// What a file says of the accent: a colour, or the name of one that
/// `accents.yaml` gives for each scheme.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Accent {
    Colour([u8; 3]),
    Name(String),
}

/// The names of accents and their colours for the schemes `light` and
/// `dark`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accents(Vec<(String, [u8; 3], [u8; 3])>);

impl Default for Accents {
    /// The table of MIKSPEC-0066.R48, which is used when the file is missing
    /// or invalid.
    fn default() -> Accents {
        let row = |name: &str, light: [u8; 3], dark: [u8; 3]| (name.to_owned(), light, dark);

        Accents(vec![
            row("blue", [0x00, 0x66, 0xff], [0x22, 0x79, 0xfb]),
            row("purple", [0xaf, 0x52, 0xde], [0xbf, 0x5a, 0xf2]),
            row("pink", [0xff, 0x2d, 0x55], [0xff, 0x37, 0x5f]),
            row("red", [0xff, 0x3b, 0x30], [0xff, 0x45, 0x3a]),
            row("orange", [0xff, 0x95, 0x00], [0xff, 0x9f, 0x0a]),
            row("yellow", [0xff, 0xcc, 0x00], [0xff, 0xd6, 0x0a]),
            row("green", [0x34, 0xc7, 0x59], [0x30, 0xd1, 0x58]),
            row("graphite", [0x8e, 0x8e, 0x93], [0x98, 0x98, 0x9d]),
        ])
    }
}

impl Accents {
    /// The rows of the table: the name, and the colours in the schemes
    /// `light` and `dark`.
    pub fn rows(&self) -> &[(String, [u8; 3], [u8; 3])] {
        &self.0
    }

    /// The names of `accents.yaml` with their colours, or why the file is
    /// invalid.
    pub fn parse(text: &[u8]) -> Result<Accents, String> {
        let at = |line: usize, column: usize, what: &str| {
            format!("line {line}, column {column}: {what}")
        };
        let root =
            mikros_yaml::parse(text).map_err(|e| at(e.line, e.column, &format!("{:?}", e.kind)))?;
        let map = root.map().map_err(|e| at(e.line, e.column, "not a map"))?;
        let mut rows = Vec::new();

        for entry in map.0.iter() {
            let inner = entry
                .value
                .map()
                .map_err(|_| at(entry.line, entry.column, "an accent is not a map"))?;

            let pick = |key: &str| {
                let node = inner
                    .get(key)
                    .ok_or_else(|| at(entry.line, entry.column, &format!("{key} is missing")))?;
                let text = node
                    .string()
                    .map_err(|_| at(node.line, node.column, "not text"))?;
                colour(text).ok_or_else(|| at(node.line, node.column, "not #rrggbb"))
            };

            rows.push((entry.key.clone(), pick("light")?, pick("dark")?));
        }
        Ok(Accents(rows))
    }

    /// The colour that `accent` stands for in `scheme`, or none for a name
    /// that the table does not give.
    fn colour_of(&self, accent: &Accent, scheme: Scheme) -> Option<[u8; 3]> {
        match accent {
            Accent::Colour(colour) => Some(*colour),

            Accent::Name(name) => {
                self.0
                    .iter()
                    .find(|(n, ..)| n == name)
                    .map(|(_, light, dark)| match scheme {
                        Scheme::Light => *light,
                        Scheme::Dark => *dark,
                    })
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    /// The colour of the accent in the scheme, which `resolve` works out
    /// from what the files say.
    pub accent: [u8; 3],
    /// What the files say of the accent, the last of them last.
    pub(crate) accents: Vec<Accent>,
    /// The amplitude of the noise of the materials, in percent of the full
    /// range of a colour (MIKSPEC-0066.R48).
    pub noise: u32,
    pub accent_folders: bool,

    /// How see-through the materials are, and how much of their colour
    /// correction applies, from 0 to 100, 50 being as designed.
    pub material_transparency: u32,
    pub vibrancy: u32,
    pub scheme: Scheme,
    pub font: String,
    /// In hundredths of a point.
    pub font_size: u32,
    /// The name of the cursor theme, which only the compositor uses.
    pub cursor: String,
}

/// The theme that the system's file sets, for the values that no file
/// sets.
impl Default for Theme {
    fn default() -> Theme {
        Theme {
            accent: [0x00, 0x66, 0xff],
            accents: vec![Accent::Name("blue".into())],
            noise: 2,
            accent_folders: false,

            material_transparency: 50,
            vibrancy: 50,
            scheme: Scheme::Light,
            font: "sans-serif".into(),
            font_size: 1000,
            cursor: "default".into(),
        }
    }
}

/// The values that a file sets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Values {
    accent: Option<Accent>,
    noise: Option<u32>,
    accent_folders: Option<bool>,

    material_transparency: Option<u32>,
    vibrancy: Option<u32>,
    scheme: Option<Scheme>,
    font: Option<String>,
    font_size: Option<u32>,
    cursor: Option<String>,
}

impl Theme {
    pub fn with(mut self, values: &Values) -> Theme {
        if let Some(accent) = &values.accent {
            self.accents.push(accent.clone());
        }
        self.noise = values.noise.unwrap_or(self.noise);
        self.accent_folders = values.accent_folders.unwrap_or(self.accent_folders);

        self.material_transparency = values
            .material_transparency
            .unwrap_or(self.material_transparency);
        self.vibrancy = values.vibrancy.unwrap_or(self.vibrancy);
        self.scheme = values.scheme.unwrap_or(self.scheme);
        self.font = values.font.clone().unwrap_or(self.font);
        self.font_size = values.font_size.unwrap_or(self.font_size);
        self.cursor = values.cursor.clone().unwrap_or(self.cursor);
        self
    }

    /// Works out the accent: the last that a file gave and `accents` knows
    /// in the scheme, since a name that it does not give counts as absent
    /// (MIKSPEC-0066.R48).
    pub fn resolve(mut self, accents: &Accents) -> Theme {
        let known = self
            .accents
            .iter()
            .rev()
            .find_map(|a| accents.colour_of(a, self.scheme));

        self.accent = known
            .or_else(|| accents.colour_of(&Accent::Name("blue".into()), self.scheme))
            .unwrap_or([0x00, 0x66, 0xff]);
        self
    }
}

/// The values of a theme file, with a note for each key that it ignores,
/// or why it has none.
pub fn parse(text: &[u8]) -> Result<(Values, Vec<String>), String> {
    let at =
        |line: usize, column: usize, what: &str| format!("line {line}, column {column}: {what}");
    let mut values = Values::default();
    // A file of only blank lines and comments sets nothing.
    let lines = text.split(|&b| b == b'\n');

    if lines
        .map(|l| l.trim_ascii())
        .all(|l| l.is_empty() || l.starts_with(b"#"))
    {
        return Ok((values, Vec::new()));
    }
    let root =
        mikros_yaml::parse(text).map_err(|e| at(e.line, e.column, &format!("{:?}", e.kind)))?;
    let map = root.map().map_err(|e| at(e.line, e.column, "not a map"))?;

    let known = [
        "accent",
        "scheme",
        "font",
        "font_size",
        "cursor",
        "noise",
        "accent_folders",
        "material_transparency",
        "vibrancy",
    ];

    let mut ignored: Vec<String> = map
        .unknown(&known)
        .map(|e| {
            at(
                e.line,
                e.column,
                &format!("the unknown key {} is ignored", e.key),
            )
        })
        .collect();

    let text = |key: &str| match map.get(key) {
        None => Ok(None),
        Some(node) => match node.string() {
            Ok(text) => Ok(Some(((node.line, node.column), text))),
            Err(_) => Err(at(node.line, node.column, &format!("{key} is not text"))),
        },
    };

    let at = |(line, column): (usize, usize), what: &str| at(line, column, what);

    // A value that is neither a colour nor a name counts as absent: an
    // unquoted colour is a comment, which leaves nothing.
    if let Some((place, text)) = text("accent")? {
        if let Some(rgb) = colour(text) {
            values.accent = Some(Accent::Colour(rgb));
        } else if !text.is_empty() && !text.starts_with('#') {
            values.accent = Some(Accent::Name(text.into()));
        } else {
            ignored.push(at(
                place,
                "accent is neither a colour nor a name, and is ignored",
            ));
        }
    }

    // An integer outside its range is clamped to it, as an exception to
    // MIKSPEC-0082.R4.
    let mut integer = |key: &str, max: i64| -> Result<Option<u32>, String> {
        let Some(node) = map.get(key) else {
            return Ok(None);
        };
        let value = node.integer(i64::MIN, i64::MAX).map_err(|_| {
            at(
                (node.line, node.column),
                &format!("{key} is not an integer"),
            )
        })?;

        if !(0..=max).contains(&value) {
            let note = format!("{key} is {value}, outside 0 to {max}, and is clamped to it");
            ignored.push(at((node.line, node.column), &note));
        }
        Ok(Some(value.clamp(0, max) as u32))
    };
    values.noise = integer("noise", 5)?;
    values.material_transparency = integer("material_transparency", 100)?;
    values.vibrancy = integer("vibrancy", 100)?;

    if let Some(node) = map.get("accent_folders") {
        values.accent_folders = Some(node.boolean().map_err(|_| {
            at(
                (node.line, node.column),
                "accent_folders is neither true nor false",
            )
        })?);
    }

    if let Some((place, text)) = text("scheme")? {
        values.scheme = Some(match text {
            "light" => Scheme::Light,
            "dark" => Scheme::Dark,
            _ => return Err(at(place, "scheme is neither light nor dark")),
        });
    }

    if let Some((place, text)) = text("font")? {
        if text.is_empty() {
            return Err(at(place, "font is empty"));
        }
        values.font = Some(text.into());
    }

    if let Some((place, text)) = text("cursor")? {
        // A file name in /system/share/cursors.
        let name = text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        if text.is_empty() || text.starts_with('.') || !name {
            return Err(at(place, "cursor is not the name of a cursor theme"));
        }
        values.cursor = Some(text.into());
    }

    if let Some((place, text)) = text("font_size")? {
        let size = hundredths(text).filter(|&s| (100..=100_000).contains(&s));
        values.font_size =
            Some(size.ok_or_else(|| at(place, "font_size is not 1 to 1000 points"))?);
    }
    Ok((values, ignored))
}

/// The red, green and blue of `#rrggbb`.
fn colour(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#').filter(|h| h.len() == 6)?;
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// The hundredths in a number of points, with at most two decimals.
fn hundredths(text: &str) -> Option<u32> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || (!fraction.is_empty() && !digits(fraction)) || fraction.len() > 2 {
        return None;
    }

    let fraction = format!("{fraction:0<2}").parse::<u32>().ok()?;
    whole
        .parse::<u32>()
        .ok()?
        .checked_mul(100)?
        .checked_add(fraction)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_key() {
        let text =
            b"accent: \"#2279fb\"\nscheme: dark\nfont: DejaVu Sans\nfont_size: 10.5\ncursor: big\n\
              noise: 4\naccent_folders: true\nmaterial_transparency: 70\nvibrancy: 30\n";
        let theme = Theme::default()
            .with(&parse(text).unwrap().0)
            .resolve(&Accents::default());

        assert_eq!(theme.accent, [0x22, 0x79, 0xfb]);
        assert_eq!(theme.scheme, Scheme::Dark);
        assert_eq!(theme.font, "DejaVu Sans");
        assert_eq!(theme.font_size, 1050);
        assert_eq!(theme.cursor, "big");
        assert_eq!(theme.noise, 4);
        assert!(theme.accent_folders);
        assert_eq!((theme.material_transparency, theme.vibrancy), (70, 30));
    }

    #[test]
    fn sets_only_the_values_a_file_has() {
        let system =
            parse(b"accent: \"#0066ff\"\nscheme: light\nfont: sans-serif\nfont_size: 10\n");
        let user = parse(b"scheme: dark\n").unwrap().0;
        let theme = Theme::default()
            .with(&system.unwrap().0)
            .with(&user)
            .resolve(&Accents::default());

        assert_eq!(theme.scheme, Scheme::Dark);
        // The accent of the system file is a colour, the same in both schemes.
        assert_eq!(theme.accent, [0x00, 0x66, 0xff]);
        assert_eq!(theme.font_size, 1000);
        assert_eq!(parse(b"").unwrap().0, Values::default());
        assert_eq!(parse(b"# nothing\n\n").unwrap().0, Values::default());
    }

    #[test]
    fn refuses_values_that_are_not_valid() {
        for text in [
            &b"scheme: grey\n"[..],
            b"font: \"\"\n",
            b"font_size: 0\n",
            b"font_size: 10.555\n",
            b"font_size: ten\n",
            b"cursor: ../x\n",
            b"cursor: \"\"\n",
            b"noise: loud\n",
            b"accent_folders: sometimes\n",
            b"- accent\n",
        ] {
            assert!(parse(text).is_err(), "{}", String::from_utf8_lossy(text));
        }
    }

    #[test]
    fn ignores_unknown_keys() {
        let (values, ignored) = parse(b"scheme: dark\ncolour: \"#000000\"\n").unwrap();
        assert_eq!(values.scheme, Some(Scheme::Dark));
        assert_eq!(
            ignored,
            ["line 2, column 1: the unknown key colour is ignored"]
        );
    }

    fn resolved(texts: &[&[u8]]) -> Theme {
        let accents = Accents::default();
        texts
            .iter()
            .fold(Theme::default(), |t, text| t.with(&parse(text).unwrap().0))
            .resolve(&accents)
    }

    #[test]
    fn a_name_of_an_accent_stands_for_a_colour_in_the_scheme() {
        let light = resolved(&[b"accent: purple\n"]);
        let dark = resolved(&[b"accent: purple\nscheme: dark\n"]);
        assert_eq!(light.accent, [0xaf, 0x52, 0xde]);
        assert_eq!(dark.accent, [0xbf, 0x5a, 0xf2]);
        // A colour is the same in both schemes.
        let both = resolved(&[b"accent: \"#123456\"\nscheme: dark\n"]);
        assert_eq!(both.accent, [0x12, 0x34, 0x56]);
        // Without a file it is blue.
        assert_eq!(resolved(&[]).accent, [0x00, 0x66, 0xff]);
    }

    #[test]
    fn an_accent_that_is_nothing_valid_counts_as_absent() {
        // A name that the table does not give: the layer below applies.
        let theme = resolved(&[b"accent: red\n", b"accent: magenta\n"]);
        assert_eq!(theme.accent, [0xff, 0x3b, 0x30]);
        // An unquoted colour is a comment, which leaves no value.
        let (values, notes) = parse(b"accent: #ff0000\n").unwrap();
        assert_eq!(values, Values::default());
        assert!(notes.is_empty());
        assert_eq!(resolved(&[b"accent: magenta\n"]).accent, [0x00, 0x66, 0xff]);
    }

    #[test]
    fn integers_outside_their_range_are_clamped_and_noted() {
        let (values, notes) =
            parse(b"noise: 9\nvibrancy: 150\nmaterial_transparency: -3\n").unwrap();
        let theme = Theme::default().with(&values);
        assert_eq!(
            (theme.noise, theme.vibrancy, theme.material_transparency),
            (5, 100, 0)
        );

        assert_eq!(notes.len(), 3);
        // The defaults of the keys when no file sets them.
        let theme = Theme::default();
        assert_eq!(
            (theme.noise, theme.vibrancy, theme.material_transparency),
            (2, 50, 50)
        );
        assert!(!theme.accent_folders);
    }

    #[test]
    fn reads_the_names_of_accents_from_their_file() {
        let text = b"night:\n  light: \"#112233\"\n  dark: \"#445566\"\n";
        let accents = Accents::parse(text).unwrap();
        let theme = Theme::default()
            .with(&parse(b"accent: night\nscheme: dark\n").unwrap().0)
            .resolve(&accents);
        assert_eq!(theme.accent, [0x44, 0x55, 0x66]);
        // A name that the file does not give is absent, even `blue`.
        let theme = Theme::default().resolve(&accents);
        assert_eq!(theme.accent, [0x00, 0x66, 0xff]);

        for bad in [
            &b"night:\n  light: \"#112233\"\n"[..],
            b"night: 1\n",
            b"- a\n",
        ] {
            assert!(Accents::parse(bad).is_err());
        }
    }
}
