//! The rows of the Settings app's categories (MIKSPEC-0105.R3,
//! MIKSPEC-0105.R8, MIKSPEC-0105.R11 to MIKSPEC-0105.R13) and the search over
//! them. It draws nothing and speaks no protocol.

/// The categories, in the order of the navigation list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    Personalisation,
    Taskbar,
    Accessibility,
    About,
}

impl Category {
    pub const ALL: [Category; 4] = [
        Category::Personalisation,
        Category::Taskbar,
        Category::Accessibility,
        Category::About,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Category::Personalisation => "Personalisation",
            Category::Taskbar => "Taskbar",
            Category::Accessibility => "Accessibility",
            Category::About => "About",
        }
    }
}

/// The control of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// A choice among values, each with its label.
    Choice(&'static [(&'static str, &'static str)]),
    /// A switch: `true` or `false`.
    Switch,
    /// A slider of integers.
    Slider { min: i64, max: i64 },
    /// One of the eight named colours, or a custom `#rrggbb`.
    Accent,
    /// An image file of the wallpapers' folder.
    Wallpaper,
    /// A value that is only shown (MIKSPEC-0105.R8).
    Info,
}

/// A row of a category: a setting with its title, description and control,
/// under a heading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub category: Category,
    pub heading: &'static str,
    /// The key of the compositor's settings, or the name of what an `Info`
    /// row shows.
    pub key: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub control: Control,
}

const SCHEMES: &[(&str, &str)] = &[("light", "Light"), ("dark", "Dark")];
const CONTRASTS: &[(&str, &str)] = &[("normal", "Normal"), ("high", "High")];
const FORMS: &[(&str, &str)] = &[
    ("auto", "Automatic"),
    ("detached", "Floating, detached"),
    ("floating", "Floating, full width"),
    ("filled", "Full width"),
];

macro_rules! row {
    ($category:ident, $heading:expr, $key:expr, $title:expr, $description:expr, $control:expr) => {
        Row {
            category: Category::$category,
            heading: $heading,
            key: $key,
            title: $title,
            description: $description,
            control: $control,
        }
    };
}

#[rustfmt::skip]
const APPEARANCE: [Row; 3] = [
    row!(Personalisation, "Appearance", "scheme", "Colour scheme", "Light or dark windows and materials", Control::Choice(SCHEMES)),
    row!(Personalisation, "Appearance", "accent", "Accent", "The colour of selections and controls", Control::Accent),
    row!(Personalisation, "Appearance", "accent_folders", "Accent for folders", "Colour folders with the accent", Control::Switch),
];

#[rustfmt::skip]
const MATERIALS: [Row; 3] = [
    row!(Personalisation, "Materials", "material_transparency", "Transparency of materials", "Values above 50 are more see-through than designed and can lower the contrast of text on materials", Control::Slider { min: 0, max: 100 }),
    row!(Personalisation, "Materials", "vibrancy", "Vibrancy", "Values above 50 are stronger than designed and can lower the contrast of text on materials", Control::Slider { min: 0, max: 100 }),
    row!(Personalisation, "Materials", "noise", "Noise", "How much grain the materials carry", Control::Slider { min: 0, max: 5 }),
];

#[rustfmt::skip]
const DESKTOP: [Row; 1] = [row!(
    Personalisation,
    "Desktop",
    "wallpaper",
    "Wallpaper",
    "The picture behind the windows",
    Control::Wallpaper
)];

#[rustfmt::skip]
const TASKBAR: [Row; 2] = [
    row!(Taskbar, "Form", "taskbar_form", "Taskbar", "Its form while no window is maximized", Control::Choice(FORMS)),
    row!(Taskbar, "Form", "taskbar_form_maximized", "Taskbar beside a maximized window", "Its form while a window is maximized", Control::Choice(FORMS)),
];

#[rustfmt::skip]
const DISPLAY: [Row; 5] = [
    row!(Accessibility, "Display", "reduce_motion", "Reduce motion", "Show no animations of windows", Control::Switch),
    row!(Accessibility, "Display", "reduce_transparency", "Reduce transparency", "Draw materials as flat colours", Control::Switch),
    row!(Accessibility, "Display", "contrast", "Contrast", "Stronger outlines and decorations", Control::Choice(CONTRASTS)),
    row!(Accessibility, "Display", "text_scale", "Text size", "In percent of the normal size", Control::Slider { min: 100, max: 300 }),
    row!(Accessibility, "Display", "pointer_size", "Pointer size", "In logical pixels", Control::Slider { min: 24, max: 128 }),
];

#[rustfmt::skip]
const KEYBOARD: [Row; 5] = [
    row!(Accessibility, "Keyboard", "sticky_keys", "Sticky keys", "Press modifier keys one after another", Control::Switch),
    row!(Accessibility, "Keyboard", "slow_keys", "Slow keys", "Milliseconds a key must be held, 0 for off", Control::Slider { min: 0, max: 2000 }),
    row!(Accessibility, "Keyboard", "bounce_keys", "Bounce keys", "Milliseconds to ignore a key pressed again, 0 for off", Control::Slider { min: 0, max: 2000 }),
    row!(Accessibility, "Keyboard", "repeat_rate", "Key repeat rate", "Repeats a second, 0 for off", Control::Slider { min: 0, max: 100 }),
    row!(Accessibility, "Keyboard", "repeat_delay", "Key repeat delay", "Milliseconds before a key repeats", Control::Slider { min: 100,  max: 2000 }),
];

#[rustfmt::skip]
const ABOUT: [Row; 3] = [
    row!(About, "This computer", "name", "Name of the computer", "The host name", Control::Info),
    row!(About, "This computer", "version", "System version", "The version of the system", Control::Info),
    row!(About, "This computer", "edition", "Edition", "The edition of the system", Control::Info),
];

/// Every row, by category and in the order of the pages.
pub fn rows() -> impl Iterator<Item = &'static Row> {
    APPEARANCE
        .iter()
        .chain(&MATERIALS)
        .chain(&DESKTOP)
        .chain(&TASKBAR)
        .chain(&DISPLAY)
        .chain(&KEYBOARD)
        .chain(&ABOUT)
}

/// The rows of `category`, in the order of its page.
pub fn rows_of(category: Category) -> impl Iterator<Item = &'static Row> {
    rows().filter(move |r| r.category == category)
}

/// The categories that have a row whose title or description contains `query`,
/// ignoring case, and those rows; all categories with all their rows when
/// the query is empty (MIKSPEC-0105.R3).
pub fn search(query: &str) -> Vec<(Category, Vec<&'static Row>)> {
    let query = query.trim().to_lowercase();
    Category::ALL
        .iter()
        .filter_map(|&category| {
            let rows: Vec<&Row> = rows_of(category)
                .filter(|r| {
                    query.is_empty()
                        || r.title.to_lowercase().contains(&query)
                        || r.description.to_lowercase().contains(&query)
                })
                .collect();
            (!rows.is_empty()).then_some((category, rows))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(found: &[(Category, Vec<&Row>)]) -> Vec<(Category, Vec<&'static str>)> {
        found
            .iter()
            .map(|(c, rows)| (*c, rows.iter().map(|r| r.title).collect()))
            .collect()
    }

    #[test]
    fn has_the_four_categories_in_order_with_every_key_of_the_requirements() {
        let names: Vec<_> = Category::ALL.iter().map(|c| c.name()).collect();
        assert_eq!(
            names,
            ["Personalisation", "Taskbar", "Accessibility", "About"]
        );

        let keys = |c| rows_of(c).map(|r| r.key).collect::<Vec<_>>();
        assert_eq!(
            keys(Category::Personalisation),
            [
                "scheme",
                "accent",
                "accent_folders",
                "material_transparency",
                "vibrancy",
                "noise",
                "wallpaper"
            ]
        );

        assert_eq!(
            keys(Category::Taskbar),
            ["taskbar_form", "taskbar_form_maximized"]
        );
        assert_eq!(rows_of(Category::Accessibility).count(), 10);
        assert_eq!(keys(Category::About), ["name", "version", "edition"]);
        // The keys that the app never sends are not among its rows.
        for key in [
            "tools",
            "screen_reader",
            "reader_key",
            "login_tools",
            "shell",
        ] {
            assert!(rows().all(|r| r.key != key), "{key}");
        }
    }

    #[test]
    fn describes_the_range_of_each_slider_by_its_requirement() {
        let range = |key: &str| {
            let row = rows().find(|r| r.key == key).unwrap();
            match row.control {
                Control::Slider { min, max } => (min, max),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(range("material_transparency"), (0, 100));
        assert_eq!(range("noise"), (0, 5));
        assert_eq!(range("text_scale"), (100, 300));
        assert_eq!(range("pointer_size"), (24, 128));
        assert_eq!(range("slow_keys"), (0, 2000));
        assert_eq!(range("repeat_rate"), (0, 100));
        assert_eq!(range("repeat_delay"), (100, 2000));
    }

    #[test]
    fn the_warnings_about_contrast_are_in_the_descriptions_of_transparency_and_vibrancy() {
        for key in ["material_transparency", "vibrancy"] {
            let row = rows().find(|r| r.key == key).unwrap();
            assert!(row.description.contains("above 50"), "{key}");
            assert!(row.description.contains("contrast"), "{key}");
        }
    }

    #[test]
    fn shows_every_category_while_the_search_is_empty() {
        assert_eq!(search("").len(), 4);
        assert_eq!(search("   ").len(), 4);
    }

    #[test]
    fn keeps_the_categories_and_rows_that_hold_the_text_ignoring_case() {
        let found = titles(&search("TRANSPARENCY"));
        assert_eq!(
            found,
            [
                (Category::Personalisation, vec!["Transparency of materials"]),
                (Category::Accessibility, vec!["Reduce transparency"]),
            ]
        );
        // The description counts as well as the title.
        let found = titles(&search("host name"));
        assert_eq!(found, [(Category::About, vec!["Name of the computer"])]);
        assert!(search("no such setting").is_empty());
    }
}
