//! The modes of the displays (MIKSPEC-0066.R36): which mode an output
//! shows, from the settings that `/system/config/desktop/displays.yaml`
//! holds for its display, or else from the modes that its connector
//! reports, and the modes to try when a commit with it fails.

pub const CONFIG: &str = "/system/config/desktop/displays.yaml";

/// A mode of a connector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    /// In millihertz.
    pub refresh: u32,
    pub preferred: bool,
}

/// What the file holds for one display.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Setting {
    pub display: String,
    /// The width, the height and the refresh rate, which a map holds
    /// together or not at all.
    pub mode: Option<(u32, u32, u32)>,
    /// Read and checked, and not applied here (MIKSPEC-0066.R32).
    pub position: Option<(i32, i32)>,
    pub scale: Option<u32>,
}

/// Whether a failed commit with the mode that is shown moves on to the next
/// mode to try: only while no commit with that mode has succeeded. A mode
/// that was shown works, and a later failure has another cause, such as a
/// buffer that is gone or a mode list that changed, which must not lower
/// the refresh rate or the size for good. This is an interpretation of
/// MIKSPEC-0066.R36, whose text does not name the cases in which the next
/// mode is tried.
pub fn falls_back(shown_before: bool) -> bool {
    !shown_before
}

/// The settings of the file `text`, or why it is invalid, with the line
/// and column of the first error (MIKSPEC-0082.R5).
pub fn parse(text: &[u8]) -> Result<Vec<Setting>, String> {
    let blank = text
        .split(|&b| b == b'\n')
        .map(|l| l.trim_ascii())
        .all(|l| l.is_empty() || l.starts_with(b"#"));
    if blank {
        return Ok(Vec::new());
    }
    let at =
        |line: usize, column: usize, what: &str| format!("line {line}, column {column}: {what}");

    let root =
        mikros_yaml::parse(text).map_err(|e| at(e.line, e.column, &format!("{:?}", e.kind)))?;
    let map = root.map().map_err(|e| at(e.line, e.column, "not a map"))?;
    let Some(list) = map.get("displays") else {
        return Ok(Vec::new());
    };

    let items = list
        .list()
        .map_err(|_| at(list.line, list.column, "displays is not a list"))?;
    let mut settings = Vec::new();

    for item in items {
        let entry = item
            .map()
            .map_err(|_| at(item.line, item.column, "a display is not a map"))?;

        let integer = |key: &str, min: i64, max: i64| -> Result<Option<i64>, String> {
            match entry.get(key) {
                None => Ok(None),
                Some(node) => node.integer(min, max).map(Some).map_err(|_| {
                    at(
                        node.line,
                        node.column,
                        &format!("{key} is not {min} to {max}"),
                    )
                }),
            }
        };

        let display = match entry.get("display") {
            Some(node) => node
                .string()
                .map_err(|_| at(node.line, node.column, "display is not text"))?
                .to_owned(),
            None => return Err(at(item.line, item.column, "a display has no display key")),
        };

        let (width, height) = (
            integer("width", 1, i64::from(u32::MAX))?,
            integer("height", 1, i64::from(u32::MAX))?,
        );
        let refresh = integer("refresh", 1, i64::from(u32::MAX))?;

        let mode = match (width, height, refresh) {
            (Some(w), Some(h), Some(r)) => Some((w as u32, h as u32, r as u32)),
            (None, None, None) => None,
            _ => {
                return Err(at(
                    item.line,
                    item.column,
                    "width, height and refresh come together",
                ));
            }
        };

        let (x, y) = (integer("x", -32768, 32767)?, integer("y", -32768, 32767)?);
        let position = match (x, y) {
            (Some(x), Some(y)) => Some((x as i32, y as i32)),
            (None, None) => None,
            _ => return Err(at(item.line, item.column, "x and y come together")),
        };

        let scale = integer("scale", 100, 400)?;
        if let Some(scale) = scale
            && scale % 5 != 0
        {
            return Err(at(item.line, item.column, "scale is not a multiple of 5"));
        }

        settings.push(Setting {
            display,
            mode,
            position,
            scale: scale.map(|s| s as u32),
        });
    }
    Ok(settings)
}

/// The key that names a display in the file: the manufacturer, the product
/// and the serial number of its EDID, separated by single spaces, or, for
/// a connector without an EDID, the class `gpu`, a slash, the `instance`
/// that the display's `AddDisplay` gave, a space and the ID of the
/// connector, such as `gpu/gpu0 1`.
pub fn display_key(edid: &[u8], instance: &str, connector: u32) -> String {
    if let Some(key) = edid_key(edid) {
        return key;
    }
    format!("gpu/{instance} {connector}")
}

/// The key of an EDID, or None when it has less than 16 bytes or its
/// manufacturer does not decode to three letters.
fn edid_key(edid: &[u8]) -> Option<String> {
    if edid.len() < 16 {
        return None;
    }

    // The manufacturer is a PnP ID: three letters of five bits each, A
    // being 1, in bytes 8 and 9.
    let id = u16::from_be_bytes([edid[8], edid[9]]);
    let letters = [(id >> 10) & 31, (id >> 5) & 31, id & 31];
    if id >> 15 != 0 || letters.iter().any(|&l| !(1..=26).contains(&l)) {
        return None;
    }
    let manufacturer: String = letters
        .iter()
        .map(|&l| char::from(b'A' + l as u8 - 1))
        .collect();

    let product = u16::from_le_bytes([edid[10], edid[11]]);
    let serial = u32::from_le_bytes([edid[12], edid[13], edid[14], edid[15]]);
    Some(format!("{manufacturer} {product} {serial}"))
}

/// The first setting for `key`, and whether another one has the same key,
/// which the compositor logs (MIKSPEC-0066.R36).
pub fn setting_for<'a>(settings: &'a [Setting], key: &str) -> (Option<&'a Setting>, bool) {
    let mut found = settings.iter().filter(|s| s.display == key);
    let first = found.next();
    (first, found.next().is_some())
}

/// The modes to try for an output, as indices into its connector's modes,
/// in order: the mode that the settings name, or else the highest refresh
/// rate of the size of the preferred mode (the largest size when no mode
/// is marked preferred); then the modes of that size with lower refresh
/// rates, highest first; then the preferred mode.
#[derive(Debug, PartialEq, Eq)]
pub struct Order {
    pub modes: Vec<usize>,

    /// The size of the preferred mode, or the largest size when no mode is
    /// marked preferred.
    pub size: (u32, u32),
    /// Whether the settings name a mode that the connector does not report,
    /// which counts as not named.
    pub named_gone: bool,
}

pub fn order(modes: &[Mode], named: Option<(u32, u32, u32)>) -> Order {
    let size = |m: &Mode| (m.width, m.height);
    let area = |m: &Mode| u64::from(m.width) * u64::from(m.height);

    let mut named_gone = false;
    let mut first = None;
    if let Some((w, h, r)) = named {
        first = modes
            .iter()
            .position(|m| (m.width, m.height, m.refresh) == (w, h, r));
        named_gone = first.is_none();
    }

    let default_size = modes
        .iter()
        .find(|m| m.preferred)
        .map(size)
        .or_else(|| modes.iter().max_by_key(|m| (area(m), m.width)).map(size));

    let fastest = |wanted: (u32, u32)| {
        modes
            .iter()
            .enumerate()
            .filter(|(_, m)| size(m) == wanted)
            .fold(None::<(usize, u32)>, |best, (i, m)| match best {
                Some((_, r)) if r >= m.refresh => best,
                _ => Some((i, m.refresh)),
            })
            .map(|(i, _)| i)
    };
    let preferred = default_size.and_then(fastest);

    let Some(chosen) = first.or(preferred) else {
        return Order {
            modes: Vec::new(),
            size: (0, 0),
            named_gone,
        };
    };

    let mut order = vec![chosen];
    let mut slower: Vec<usize> = modes
        .iter()
        .enumerate()
        .filter(|(i, m)| {
            size(m) == size(&modes[chosen]) && m.refresh < modes[chosen].refresh && *i != chosen
        })
        .map(|(i, _)| i)
        .collect();
    slower.sort_by_key(|&i| std::cmp::Reverse(modes[i].refresh));
    order.extend(slower);

    if let Some(preferred) = preferred
        && !order.contains(&preferred)
    {
        order.push(preferred);
    }
    Order {
        modes: order,
        size: default_size.unwrap_or((0, 0)),
        named_gone,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u32, height: u32, refresh: u32, preferred: bool) -> Mode {
        Mode {
            width,
            height,
            refresh,
            preferred,
        }
    }

    #[test]
    fn a_display_without_a_file_gets_the_fastest_mode_of_the_preferred_size() {
        let modes = [
            mode(1920, 1080, 60_000, true),
            mode(1920, 1080, 144_000, false),
            mode(2560, 1440, 165_000, false),
            mode(1920, 1080, 120_000, false),
        ];
        let order = order(&modes, None);

        // Then the slower modes of that size, then the preferred mode, which
        // the fastest of the size is not.
        assert_eq!(order.modes, [1, 3, 0]);
        assert!(!order.named_gone);
    }

    #[test]
    fn without_a_preferred_mode_the_largest_size_is_used() {
        let modes = [
            mode(1280, 720, 60_000, false),
            mode(2560, 1440, 60_000, false),
            mode(1920, 1080, 144_000, false),
        ];
        assert_eq!(order(&modes, None).modes, [1]);
        assert!(order(&[], None).modes.is_empty());
    }

    #[test]
    fn a_named_mode_comes_first_and_one_that_is_gone_counts_as_not_named() {
        let modes = [
            mode(1920, 1080, 60_000, true),
            mode(1280, 720, 60_000, false),
            mode(1280, 720, 50_000, false),
        ];
        let named = order(&modes, Some((1280, 720, 60_000)));
        assert_eq!(named.modes, [1, 2, 0]);
        assert!(!named.named_gone);

        let gone = order(&modes, Some((1024, 768, 60_000)));
        assert_eq!(gone.modes, [0]);
        assert!(gone.named_gone);
    }

    #[test]
    fn a_mode_that_was_shown_does_not_fall_back() {
        assert!(falls_back(false));
        assert!(!falls_back(true));
    }

    #[test]
    fn reads_the_settings_of_the_displays() {
        let text = b"displays:\n  - display: DEL 41234 99\n    width: 1920\n    height: 1080\n    refresh: 60000\n    x: -10\n    y: 20\n    scale: 150\n  - display: gpu/gpu0 1\n";
        let settings = parse(text).unwrap();

        assert_eq!(settings.len(), 2);
        assert_eq!(settings[0].mode, Some((1920, 1080, 60_000)));
        assert_eq!(settings[0].position, Some((-10, 20)));
        assert_eq!(settings[0].scale, Some(150));
        assert_eq!(settings[1].mode, None);
        assert_eq!(parse(b"# nothing\n"), Ok(Vec::new()));
        assert_eq!(parse(b"inputs: []\n"), Ok(Vec::new()));
    }

    #[test]
    fn a_file_that_breaks_a_rule_is_invalid_with_its_line() {
        let bad = |text: &[u8]| parse(text).unwrap_err();

        assert!(bad(b"displays:\n  - display: a\n    width: 10\n").contains("come together"));
        assert!(bad(b"displays:\n  - display: a\n    x: 1\n").contains("x and y"));
        assert!(bad(b"displays:\n  - display: a\n    scale: 99\n").contains("scale"));
        assert!(bad(b"displays:\n  - display: a\n    scale: 102\n").contains("multiple of 5"));
        assert!(bad(b"displays:\n  - display: a\n    x: 40000\n    y: 0\n").contains("x is not"));
        assert!(bad(b"displays:\n  - width: 1\n").starts_with("line 2"));
        assert!(bad(b"displays: yes\n").contains("not a list"));
    }

    #[test]
    fn names_a_display_by_its_edid_or_by_its_device() {
        let mut edid = vec![0u8; 128];
        // "DEL": D = 4, E = 5, L = 12.
        let id = (4u16 << 10) | (5 << 5) | 12;
        edid[8..10].copy_from_slice(&id.to_be_bytes());
        edid[10..12].copy_from_slice(&41_234u16.to_le_bytes());
        edid[12..16].copy_from_slice(&0x0102_0304u32.to_le_bytes());

        assert_eq!(display_key(&edid, "gpu0", 1), "DEL 41234 16909060");
        assert_eq!(display_key(&[], "gpu0", 1), "gpu/gpu0 1");
        assert_eq!(display_key(&edid[..15], "gpu0", 2), "gpu/gpu0 2");
        // A manufacturer that is not three letters counts as no EDID.
        edid[8] = 0;
        edid[9] = 0;
        assert_eq!(display_key(&edid, "gpu1", 3), "gpu/gpu1 3");
    }

    #[test]
    fn the_first_setting_of_a_key_applies_and_a_duplicate_is_reported() {
        let one = Setting {
            display: "a".into(),
            ..Setting::default()
        };
        let two = Setting {
            display: "a".into(),
            scale: Some(200),
            ..Setting::default()
        };
        let settings = [one.clone(), two];

        assert_eq!(setting_for(&settings, "a"), (Some(&one), true));
        assert_eq!(setting_for(&settings, "b"), (None, false));
    }
}
