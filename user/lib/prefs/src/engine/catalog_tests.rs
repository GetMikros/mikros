//! The tests of the catalog: one for each sentence of MIKSPEC-0107.R19 and
//! MIKSPEC-0107.R20 that says what it holds and in which order.

use super::catalog::*;
use super::support::*;
use super::*;
use crate::store::SchemaFile;

/// The pages of the file: `p` with the sections `s` and `t`, and `q` with
/// `u` and the apps page.
const PAGES: &str = "pages:
  - {id: q, label: Q, icon: i, order: 5, keywords: [], apps_page: true, sections: [{id: u, label: U, order: 0}]}
  - {id: p, label: P, icon: i, order: 1, keywords: [], sections: [{id: t, label: T, order: 1}, {id: s, label: S, order: 0}]}
";

fn engine() -> Engine {
    let mut engine = Engine::new(Store::default(), Box::new(Fake::default()));
    engine.set_pages(Some(mikros_schema::check_pages(PAGES.as_bytes()).pages));
    engine
}

/// A first-party file of `owner`, with `settings` and `layout`.
fn system(engine: &mut Engine, owner: &str, settings: &str, layout: &str) {
    let text = format!("version: 1\nowner: {owner}\nsettings:\n{settings}{layout}");
    engine.load_system(owner, text.as_bytes());
    assert!(engine.take_log().is_empty(), "{owner}");
}

fn third(engine: &mut Engine, owner: &str, extra: &str, settings: &str, layout: &str) {
    let text = format!("version: 1\nowner: {owner}\n{extra}settings:\n{settings}{layout}");
    let file = SchemaFile {
        name: "settings.yaml".into(),
        data: text.into_bytes(),
    };
    engine
        .register(owner, ALL_USERS, vec![file], "", "")
        .unwrap();
}

fn bool_setting(key: &str, extra: &str) -> String {
    format!("  - {{key: {key}, type: bool, default: true{extra}}}\n")
}

/// The keys of the settings in `section` of `page`, by position.
fn keys(catalog: &Catalog, page: &str, section: &str) -> Vec<String> {
    let mut found: Vec<(u32, String)> = catalog
        .settings
        .iter()
        .filter(|s| s.page == page && s.section == section && s.expander.is_empty())
        .filter_map(|s| Some((s.order?, s.key.clone())))
        .collect();
    found.sort();
    found.into_iter().map(|(_, k)| k).collect()
}

#[test]
fn the_pages_of_the_file_come_first_and_their_order_is_their_position_from_0() {
    let engine = engine();
    let catalog = engine.catalog();

    let ids: Vec<(&str, u32)> = catalog
        .pages
        .iter()
        .map(|p| (p.id.as_str(), p.order))
        .collect();
    assert_eq!(ids, [("p", 0), ("q", 1)]);
    assert!(catalog.pages[1].apps_page && !catalog.pages[0].apps_page);

    let sections: Vec<(&str, &str, u32)> = catalog
        .sections
        .iter()
        .map(|s| (s.page.as_str(), s.id.as_str(), s.order))
        .collect();
    assert_eq!(sections, [("p", "s", 0), ("p", "t", 1), ("q", "u", 0)]);
}

#[test]
fn the_pages_of_third_party_schemas_follow_in_the_order_of_their_owners_byte_by_byte() {
    let mut engine = engine();
    for owner in ["app.b", "app.a", "app.B"] {
        third(
            &mut engine,
            owner,
            "",
            &bool_setting(&format!("{owner}/x"), ""),
            "",
        );
    }
    let catalog = engine.catalog();

    let ids: Vec<(&str, u32)> = catalog
        .pages
        .iter()
        .map(|p| (p.id.as_str(), p.order))
        .collect();
    assert_eq!(
        ids,
        [
            ("p", 0),
            ("q", 1),
            ("apps/app.B", 2),
            ("apps/app.a", 3),
            ("apps/app.b", 4)
        ]
    );
}

#[test]
fn the_page_of_a_third_party_schema_has_the_label_of_its_page_entry_or_its_name_or_its_owner() {
    let mut engine = engine();
    let settings = |o: &str| bool_setting(&format!("{o}/x"), ", place: main");
    let layout = "layout:\n  - page: x\n    label: Entry\n    icon: star\n    sections: [{id: main, label: Main}]\n";
    third(
        &mut engine,
        "app.entry",
        "name: Named\nicon: moon\n",
        &settings("app.entry"),
        layout,
    );

    third(
        &mut engine,
        "app.named",
        "name: Named\nicon: moon\n",
        &bool_setting("app.named/x", ""),
        "",
    );
    third(
        &mut engine,
        "app.bare",
        "",
        &bool_setting("app.bare/x", ""),
        "",
    );
    let catalog = engine.catalog();

    let page = |id: &str| catalog.pages.iter().find(|p| p.id == id).unwrap().clone();
    assert_eq!(
        (page("apps/app.entry").label, page("apps/app.entry").icon),
        ("Entry".into(), "star".into())
    );
    assert_eq!(
        (page("apps/app.named").label, page("apps/app.named").icon),
        ("Named".into(), "moon".into())
    );
    assert_eq!(
        (page("apps/app.bare").label, page("apps/app.bare").icon),
        ("app.bare".into(), String::new())
    );
    assert_eq!(page("apps/app.bare").description, "");
}

#[test]
fn settings_notes_expanders_and_links_of_a_section_are_one_sequence_in_the_order_of_the_file() {
    let mut engine = engine();
    let settings =
        bool_setting("app.a/one", ", place: p/s") + &bool_setting("app.a/two", ", place: p/s");
    let layout = "layout:\n  - {note: n, place: p/s}\n  - {expander: e, place: p/s}\n  - {link: q, place: p/s}\n";
    system(&mut engine, "app.a", &settings, layout);
    let catalog = engine.catalog();

    assert_eq!(keys(&catalog, "p", "s"), ["app.a/one", "app.a/two"]);
    assert_eq!(catalog.notes[0].order, 2);
    assert_eq!(catalog.expanders[0].order, 3);
    assert_eq!(catalog.links[0].order, 4);
}

#[test]
fn the_items_that_have_an_order_come_first_by_it() {
    let mut engine = engine();
    let settings = bool_setting("app.a/one", ", place: p/s")
        + &bool_setting("app.a/two", ", place: p/s, order: 7")
        + &bool_setting("app.a/three", ", place: p/s, order: 2");
    let layout = "layout:\n  - {note: n, place: p/s, order: 4}\n";
    system(&mut engine, "app.a", &settings, layout);
    let catalog = engine.catalog();

    assert_eq!(
        keys(&catalog, "p", "s"),
        ["app.a/three", "app.a/two", "app.a/one"]
    );
    assert_eq!(catalog.notes[0].order, 1);
}

#[test]
fn several_files_that_fill_one_section_put_items_with_an_order_first_then_the_files_by_name() {
    let mut engine = engine();
    system(
        &mut engine,
        "app.b",
        &bool_setting("app.b/late", ", place: p/s"),
        "",
    );
    system(
        &mut engine,
        "app.a",
        &(bool_setting("app.a/early", ", place: p/s")
            + &bool_setting("app.a/ordered", ", place: p/s, order: 9")),
        "",
    );
    system(
        &mut engine,
        "app.c",
        &bool_setting("app.c/first", ", place: p/s, order: 1"),
        "",
    );
    let catalog = engine.catalog();

    assert_eq!(
        keys(&catalog, "p", "s"),
        ["app.c/first", "app.a/ordered", "app.a/early", "app.b/late"]
    );
}

#[test]
fn a_setting_that_joins_an_expander_is_counted_among_the_settings_of_that_expander() {
    let mut engine = engine();
    let settings = bool_setting("app.a/one", ", place: p/s")
        + &bool_setting("app.a/in_a", ", expander: e")
        + &bool_setting("app.a/in_b", ", expander: e, order: 0")
        + &bool_setting("app.a/two", ", place: p/s");
    system(
        &mut engine,
        "app.a",
        &settings,
        "layout:\n  - {expander: e, place: p/s}\n",
    );
    let catalog = engine.catalog();

    let of = |key: &str| catalog.settings.iter().find(|s| s.key == key).unwrap();
    assert_eq!(
        (of("app.a/in_b").order, of("app.a/in_a").order),
        (Some(0), Some(1))
    );
    assert_eq!(of("app.a/in_a").expander, "e");
    assert_eq!(
        (
            of("app.a/in_a").page.as_str(),
            of("app.a/in_a").section.as_str()
        ),
        ("p", "s")
    );

    // The settings of the section and the expander are one sequence.
    assert_eq!(keys(&catalog, "p", "s"), ["app.a/one", "app.a/two"]);
    assert_eq!(catalog.expanders[0].order, 2);
}

#[test]
fn a_hidden_setting_has_no_position() {
    let mut engine = engine();
    let settings = bool_setting("app.a/shown", ", place: p/s")
        + &bool_setting("app.a/hidden", ", hidden: true");
    system(&mut engine, "app.a", &settings, "");
    let catalog = engine.catalog();

    let of = |key: &str| catalog.settings.iter().find(|s| s.key == key).unwrap();
    assert_eq!(of("app.a/hidden").order, None);
    assert_eq!(of("app.a/shown").order, Some(0));
}

#[test]
fn the_settings_that_are_not_placed_are_drawn_in_other_which_is_the_last_section_in_file_order() {
    let mut engine = engine();
    let layout = "layout:\n  - page: x\n    label: App\n    icon: i\n    sections: [{id: main, label: Main}, {id: more, label: More, order: 0}]\n";
    let settings = bool_setting("app.a/free_a", "")
        + &bool_setting("app.a/placed", ", place: main")
        + &bool_setting("app.a/free_b", "")
        + &bool_setting("app.a/gone", ", hidden: true");
    third(&mut engine, "app.a", "", &settings, layout);
    let catalog = engine.catalog();

    let page = "apps/app.a";
    let sections: Vec<(&str, u32)> = catalog
        .sections
        .iter()
        .filter(|s| s.page == page)
        .map(|s| (s.id.as_str(), s.order))
        .collect();
    // `more` has an `order`, so it comes before `main`; `other` is last.
    assert_eq!(sections, [("more", 0), ("main", 1), ("other", 2)]);
    assert_eq!(
        keys(&catalog, page, "other"),
        ["app.a/free_a", "app.a/free_b"]
    );
    assert_eq!(keys(&catalog, page, "main"), ["app.a/placed"]);

    let hidden = catalog
        .settings
        .iter()
        .find(|s| s.key == "app.a/gone")
        .unwrap();
    assert_eq!((hidden.section.as_str(), hidden.order), ("", None));
}

#[test]
fn a_schema_without_a_layout_gets_a_section_for_each_first_segment_by_its_first_appearance() {
    let mut engine = engine();
    let settings = bool_setting("app.a/net/one", "")
        + &bool_setting("app.a/ui/two", "")
        + &bool_setting("app.a/net/three", "")
        + &bool_setting("app.a/solo", "");
    third(&mut engine, "app.a", "", &settings, "");
    let catalog = engine.catalog();

    let sections: Vec<(&str, u32)> = catalog
        .sections
        .iter()
        .filter(|s| s.page == "apps/app.a")
        .map(|s| (s.id.as_str(), s.order))
        .collect();
    assert_eq!(sections, [("net", 0), ("ui", 1), ("solo", 2)]);
    assert_eq!(
        keys(&catalog, "apps/app.a", "net"),
        ["app.a/net/one", "app.a/net/three"]
    );
}

#[test]
fn while_pages_yaml_is_ignored_the_first_party_items_stay_without_a_page_and_a_section() {
    let mut engine = Engine::new(Store::default(), Box::new(Fake::default()));
    let text = "version: 1\nowner: app.a\nsettings:\n  - {key: size, type: int, default: 3, place: p/s}\nlayout:\n  - {note: n, place: p/s}\n";
    engine.load_system("app.a", text.as_bytes());
    let catalog = engine.catalog();

    assert!(catalog.pages.is_empty() && catalog.sections.is_empty());
    assert_eq!(catalog.settings.len(), 1);
    assert_eq!(catalog.settings[0].page, "");
    assert_eq!(catalog.settings[0].section, "");
    assert_eq!(
        (
            catalog.notes[0].page.as_str(),
            catalog.notes[0].section.as_str()
        ),
        ("", "")
    );
}

#[test]
fn the_languages_are_the_tags_of_the_files_that_were_kept_once_in_byte_order() {
    let mut engine = engine();
    let l10n = |tag: &str| format!("version: 1\nlocale: {tag}\nstrings: {{}}\n");
    engine.load_system_l10n("fr", l10n("fr").as_bytes());
    engine.load_system_l10n("de", l10n("de").as_bytes());
    engine.load_system_l10n("bad", b"version: 2\nstrings: 5\n");

    let files = vec![
        SchemaFile {
            name: "settings.yaml".into(),
            data: b"version: 1\nowner: app.a\nsettings: []\n".to_vec(),
        },
        SchemaFile {
            name: "l10n/de.yaml".into(),
            data: l10n("de").into_bytes(),
        },
        SchemaFile {
            name: "l10n/en-GB.yaml".into(),
            data: l10n("en-GB").into_bytes(),
        },
    ];
    engine.register("app.a", ALL_USERS, files, "", "").unwrap();

    assert_eq!(engine.catalog().languages, ["de", "en-GB", "fr"]);
}

#[test]
fn a_schema_for_one_user_is_not_in_the_catalog_and_the_version_is_the_stores() {
    let mut engine = engine();
    let text =
        "version: 1\nowner: app.a\nsettings:\n  - {key: app.a/x, type: bool, default: true}\n";
    let file = SchemaFile {
        name: "settings.yaml".into(),
        data: text.as_bytes().to_vec(),
    };
    engine.register("app.a", 5, vec![file], "", "").unwrap();

    let catalog = engine.catalog();
    assert!(catalog.settings.is_empty() && catalog.pages.len() == 2);
    assert_eq!(catalog.version, engine.catalog_version());
    // The registration for one user did not make the version greater.
    assert_eq!(catalog.version, 0);
}

#[test]
fn a_setting_has_its_type_bounds_options_and_texts_as_the_catalog_gives_them() {
    let mut engine = engine();
    let settings = "  - {key: app.a/name, type: string, default: Guest, max_length: 64, unit: chars, keywords: [who]}
  - {key: app.a/ratio, type: number, default: 1.5, min: 0, max: 4, step: 0.5}
  - {key: app.a/size, type: int, default: 48, min: 16, max: 128, step: 16, label: Size, description: How big}
  - {key: app.a/theme, type: enum, default: dark, options: {light: Light, dark: Dark}}
  - {key: app.a/layers, type: multi_enum, default: [grid], options: {grid: Grid, list: List}, min_count: 1, max_count: 2}
  - {key: app.a/wallpaper, type: enum, default: plain.png, options_from: {kind: folder, path: /system/share/wallpapers, pattern: '*.png'}}
  - {key: app.a/accent, type: color, default: red, names: {red: '#ff0000'}, custom: true}
";
    third(&mut engine, "app.a", "", settings, "");
    let catalog = engine.catalog();
    let of = |key: &str| catalog.settings.iter().find(|s| s.key == key).unwrap();

    let name = of("app.a/name");
    assert_eq!((name.kind, name.max_length), (ValueType::String, Some(64)));
    assert_eq!(
        (name.unit.as_str(), name.keywords.as_slice()),
        ("chars", ["who".to_string()].as_slice())
    );

    let ratio = of("app.a/ratio");
    assert_eq!(
        (ratio.kind, ratio.min, ratio.max, ratio.step),
        (ValueType::Number, Some(0.0), Some(4.0), Some(0.5))
    );

    let size = of("app.a/size");
    assert_eq!(
        (size.kind, size.min, size.max, size.step),
        (ValueType::Int, Some(16.0), Some(128.0), Some(16.0))
    );
    assert_eq!(
        (size.label.as_str(), size.description.as_str()),
        ("Size", "How big")
    );
    assert_eq!(size.default, Value::Int(48));

    let theme = of("app.a/theme");
    let values: Vec<(&str, &str)> = theme
        .options
        .iter()
        .map(|o| (o.value.as_str(), o.label.as_str()))
        .collect();
    assert_eq!(
        (theme.kind, values),
        (ValueType::Enum, vec![("light", "Light"), ("dark", "Dark")])
    );

    let layers = of("app.a/layers");
    assert_eq!(
        (layers.kind, layers.min_count, layers.max_count),
        (ValueType::MultiEnum, Some(1), Some(2))
    );

    let wallpaper = of("app.a/wallpaper");
    assert!(wallpaper.options.is_empty());
    assert_eq!(
        wallpaper.options_from,
        Some(OptionsFrom::Folder {
            path: "/system/share/wallpapers".into(),
            pattern: "*.png".into()
        })
    );

    let accent = of("app.a/accent");
    assert_eq!(
        (accent.kind, accent.custom, accent.options.len()),
        (ValueType::Color, true, 1)
    );
    assert_eq!(accent.options[0].value, "red");
}

#[test]
fn a_registration_that_would_make_the_catalog_too_big_is_refused_and_changes_nothing() {
    let mut engine = engine();
    third(&mut engine, "app.a", "", &bool_setting("app.a/x", ""), "");
    let before = engine.catalog();
    let version = engine.catalog_version();

    // At most two settings in all.
    engine.set_catalog_limit(Box::new(|c| c.settings.len() <= 2));
    third(&mut engine, "app.b", "", &bool_setting("app.b/x", ""), "");
    assert_eq!(engine.catalog().settings.len(), 2);

    let many = bool_setting("app.c/x", "") + &bool_setting("app.c/y", "");
    let text = format!("version: 1\nowner: app.c\nsettings:\n{many}");
    let file = SchemaFile {
        name: "settings.yaml".into(),
        data: text.into_bytes(),
    };
    let french = SchemaFile {
        name: "l10n/fr.yaml".into(),
        data: b"version: 1\nlocale: fr\nstrings: {}\n".to_vec(),
    };
    let (written, languages) = (engine.catalog_version(), engine.catalog().languages);
    assert_eq!(
        engine.register("app.c", ALL_USERS, vec![file, french], "", ""),
        Err(Error::InvalidValue)
    );
    assert_eq!(engine.catalog().languages, languages);
    assert!(engine.take_log().is_empty());

    // Nothing was written or installed, and the catalog is what it was.
    assert_eq!(engine.catalog_version(), written);
    assert!(engine.get(&client(1, "app.c"), "x").is_err());
    assert_eq!(engine.catalog().settings.len(), 2);
    assert!(version < written && before.settings.len() == 1);
}

#[test]
fn the_limit_sees_the_catalog_with_the_new_schema_and_the_version_that_it_will_have() {
    use std::sync::{Arc, Mutex};

    let mut engine = engine();
    let seen: Arc<Mutex<Vec<(u64, usize)>>> = Arc::default();
    let log = seen.clone();
    engine.set_catalog_limit(Box::new(move |c| {
        log.lock().unwrap().push((c.version, c.settings.len()));
        true
    }));
    let before = engine.catalog_version();
    third(&mut engine, "app.a", "", &bool_setting("app.a/x", ""), "");

    assert_eq!(*seen.lock().unwrap(), [(before + 1, 1)]);
    assert_eq!(engine.catalog().version, before + 1);
}

#[test]
fn a_schema_that_was_registered_stays_when_its_replacement_does_not_fit() {
    let mut engine = engine();
    third(&mut engine, "app.a", "", &bool_setting("app.a/x", ""), "");
    engine.set_catalog_limit(Box::new(|c| c.settings.len() <= 1));

    let two = bool_setting("app.a/x", "") + &bool_setting("app.a/y", "");
    let text = format!("version: 1\nowner: app.a\nschema_version: 2\nsettings:\n{two}");
    let file = SchemaFile {
        name: "settings.yaml".into(),
        data: text.into_bytes(),
    };
    assert_eq!(
        engine.register("app.a", ALL_USERS, vec![file], "", ""),
        Err(Error::InvalidValue)
    );

    let catalog = engine.catalog();
    assert_eq!(catalog.settings.len(), 1);
    assert_eq!(catalog.settings[0].key, "app.a/x");
}
