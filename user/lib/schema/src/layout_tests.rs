//! The reading of the layout (MIKSPEC-0107.R9, MIKSPEC-0107.R16,
//! MIKSPEC-0107.R17).

use crate::*;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const OWNER: &str = "app.test";

/// The pages that the first-party files of these tests name: the section
/// `s` of the page `p`.
const PAGES: &str = "pages:
  - id: p
    label: P
    icon: i
    order: 0
    keywords: []
    sections: [{id: s, label: S, order: 0}]
";

fn read(text: &str, first_party: bool) -> Parsed {
    let pages = check_pages(PAGES.as_bytes()).pages;
    let source = Source {
        owner: OWNER,
        first_party,
        registered_version: None,
        pages: first_party.then_some(pages.as_slice()),
    };
    parse(text.as_bytes(), &source)
}

/// A file with the settings `a/x` and `a/y`, the rest of the text, and an
/// optional `layout`, which the caller writes with its own indentation.
fn file(extra: &str, layout: &str) -> String {
    let base = "version: 1\nowner: app.test\nsettings:\n  - {key: a/x, type: bool, default: true";
    format!("{base}{extra}}}\n  - {{key: a/y, type: bool, default: true}}\n{layout}")
}

/// The codes of the problems, with a `*` after those of a warning.
fn codes(parsed: &Parsed) -> Vec<String> {
    let mark = |p: &Problem| format!("{}{}", p.code.name(), if p.warning { "*" } else { "" });
    parsed.problems.iter().map(mark).collect()
}

#[test]
fn a_file_without_a_layout_has_none() {
    let parsed = read(&file("", ""), false);
    assert_eq!(codes(&parsed), Vec::<String>::new());
    assert_eq!(parsed.schema.unwrap().layout, None);
}

#[test]
fn the_page_entry_has_its_sections() {
    let layout = "layout:\n  - {page: apps, label: App, sections: [{id: main, label: Main}, {id: more, label: More, order: 2}]}\n";
    let parsed = read(&file("", layout), false);
    assert!(parsed.problems.iter().all(|p| p.warning));

    let schema = parsed.schema.unwrap();
    let Some(Entry::Page { sections, .. }) = schema.layout.unwrap().into_iter().next() else {
        panic!("a page entry was expected");
    };
    let ids: Vec<(&str, Option<i64>)> = sections.iter().map(|s| (s.id.as_str(), s.order)).collect();
    assert_eq!(ids, [("main", None), ("more", Some(2))]);
}

#[test]
fn a_section_of_a_page_has_a_label_and_a_unique_id() {
    let twice = "layout:\n  - {page: apps, sections: [{id: m, label: M}, {id: m, label: N}]}\n";
    assert!(codes(&read(&file("", twice), false)).contains(&"duplicate_key".into()));

    let unlabelled = "layout:\n  - {page: apps, sections: [{id: m}]}\n";
    assert!(codes(&read(&file("", unlabelled), false)).contains(&"missing_field".into()));

    let long = format!(
        "layout:\n  - {{page: apps, sections: [{{id: {}, label: M}}]}}\n",
        "m".repeat(65)
    );
    assert!(codes(&read(&file("", &long), false)).contains(&"limit_exceeded".into()));
}

#[test]
fn a_first_party_file_has_no_page_entry() {
    let layout = "layout:\n  - {page: apps, sections: []}\n";
    let parsed = read(&file("", layout), true);
    assert!(codes(&parsed).contains(&"page_entry_in_first_party".into()));
}

#[test]
fn the_other_entries_have_an_id_or_a_page() {
    let layout = "layout:\n  - {expander: e, place: a, label: E, summary_keys: [a/y]}\n  - {note: n, place: a, level: info, label: Hi}\n  - {link: other, place: a, label: Go}\n";
    let schema = read(&file("", layout), false).schema.unwrap();
    let entries = schema.layout.unwrap();
    assert!(
        matches!(&entries[0], Entry::Expander { id, summary_keys, .. } if id == "e" && summary_keys == &["a/y"])
    );
    assert!(matches!(&entries[1], Entry::Note { id, .. } if id == "n"));
    assert!(matches!(&entries[2], Entry::Link { page, .. } if page == "other"));
}

#[test]
fn an_entry_is_one_kind_and_has_known_members() {
    let two = "layout:\n  - {note: n, link: l}\n";
    assert!(codes(&read(&file("", two), false)).contains(&"invalid_type".into()));

    let typo = "layout:\n  - {link: l, place: a, labell: x}\n";
    assert!(codes(&read(&file("", typo), false)).contains(&"unknown_member*".into()));
}

#[test]
fn the_id_of_an_expander_or_a_note_is_at_most_64_bytes() {
    let long = "x".repeat(65);
    let expander = format!("layout:\n  - {{expander: {long}, place: a}}\n");
    assert!(codes(&read(&file("", &expander), false)).contains(&"limit_exceeded".into()));

    let note = format!("layout:\n  - {{note: {long}, place: a}}\n");
    assert!(codes(&read(&file("", &note), false)).contains(&"limit_exceeded".into()));
}

#[test]
fn an_entry_without_a_place_is_a_missing_field() {
    for entry in ["expander: e", "note: n", "link: l"] {
        let layout = format!("layout:\n  - {{{entry}}}\n");
        let found = codes(&read(&file("", &layout), false));
        assert!(
            found.contains(&"missing_field".into()),
            "{entry}: {found:?}"
        );
    }
}

#[test]
fn a_first_party_place_has_a_page_and_a_section() {
    for place in ["/", "page/", "/section", "a/b/c"] {
        let found = codes(&read(&file(&format!(", place: \"{place}\""), ""), true));
        assert!(
            found.contains(&"unknown_page_or_section".into()),
            "{place}: {found:?}"
        );
    }
    let layout = "layout:\n  - {note: n, place: nosuchsection}\n";
    let found = codes(&read(&file(", place: p/s", layout), true));
    assert!(
        found.contains(&"unknown_page_or_section".into()),
        "{found:?}"
    );
}

fn read_with(text: &str, pages: Option<&str>) -> Parsed {
    let found = pages.map(|p| check_pages(p.as_bytes()).pages);
    let source = Source {
        owner: OWNER,
        first_party: true,
        registered_version: None,
        pages: found.as_deref(),
    };
    parse(text.as_bytes(), &source)
}

#[test]
fn a_first_party_place_names_a_section_of_a_page_of_pages_yaml() {
    for (place, ok) in [
        ("p/s", true),
        ("p/other", false),
        ("other/s", false),
        ("s/p", false),
    ] {
        let found = codes(&read(&file(&format!(", place: {place}"), ""), true));
        assert_eq!(
            !found.contains(&"unknown_page_or_section".into()),
            ok,
            "{place}: {found:?}"
        );
    }

    let layout = "layout:\n  - {note: n, place: p/s}\n  - {note: m, place: p/none}\n";
    let found = codes(&read(&file(", place: p/s", layout), true));
    assert_eq!(
        found
            .iter()
            .filter(|c| *c == "unknown_page_or_section")
            .count(),
        1,
        "{found:?}"
    );
}

#[test]
fn a_first_party_file_is_not_placed_while_pages_yaml_is_missing_or_ignored() {
    // Neither `unknown_page_or_section` nor `key_not_in_layout` applies
    // (MIKSPEC-0107.R20), so a file with no `place` and one with a `place`
    // that names no page are both read.
    for extra in ["", ", place: no/such", ", place: nonsense"] {
        let parsed = read_with(&file(extra, ""), None);
        assert_eq!(codes(&parsed), Vec::<String>::new(), "{extra}");
        assert!(parsed.schema.is_some(), "{extra}");
    }

    // The other checks of the file still apply.
    let layout = "layout:\n  - {expander: e, summary_keys: [a/none]}\n";
    let found = codes(&read_with(&file("", layout), None));
    assert!(found.contains(&"unknown_key_in_layout".into()), "{found:?}");

    // When the pages are read again, the file is checked as before.
    let pages = Some(PAGES);
    let found = codes(&read_with(&file("", ""), pages));
    assert!(found.contains(&"key_not_in_layout".into()), "{found:?}");
    let found = codes(&read_with(&file(", place: no/such", ""), pages));
    assert!(
        found.contains(&"unknown_page_or_section".into()),
        "{found:?}"
    );
}

#[test]
fn a_hidden_setting_that_is_placed_is_still_warned_of_while_pages_yaml_is_ignored() {
    let text = file(", hidden: true, place: no/such", "");
    let found = codes(&read_with(&text, None));
    assert_eq!(found, ["hidden_key_in_layout*"]);
}

#[test]
fn a_third_party_file_is_checked_with_or_without_pages() {
    let layout = "layout:\n  - {note: n, place: nosuch}\n";
    let found = codes(&read(&file("", layout), false));
    assert!(
        found.contains(&"unknown_page_or_section".into()),
        "{found:?}"
    );
}

#[test]
fn an_expander_has_at_most_eight_summary_keys() {
    let keys = "[a/x, a/y, a/x, a/y, a/x, a/y, a/x, a/y, a/x]";
    let layout = format!("layout:\n  - {{expander: e, summary_keys: {keys}}}\n");
    assert!(codes(&read(&file("", &layout), false)).contains(&"limit_exceeded".into()));
}

#[test]
fn a_file_without_a_layout_has_a_section_for_each_first_segment() {
    let parsed = read(&file(", place: a", ""), false);
    assert_eq!(codes(&parsed), Vec::<String>::new());

    let unknown = read(&file(", place: b", ""), false);
    assert_eq!(codes(&unknown), ["unknown_page_or_section"]);
}

#[test]
fn a_third_party_place_has_no_slash() {
    let parsed = read(&file(", place: apps/a", ""), false);
    assert_eq!(codes(&parsed), ["third_party_root_page"]);
}

#[test]
fn the_sections_of_the_page_entry_are_the_places() {
    let layout = "layout:\n  - {page: apps, label: App, sections: [{id: main, label: Main}, {id: more, label: More}]}\n";
    let parsed = read(&file(", place: main", layout), false);
    assert_eq!(codes(&parsed), ["key_not_in_layout*"]);

    let wrong = read(&file(", place: a", layout), false);
    assert!(codes(&wrong).contains(&"unknown_page_or_section".into()));
}

#[test]
fn a_setting_that_is_not_placed_is_a_warning_or_an_error_with_a_layout() {
    let layout = "layout:\n  - {note: n, place: a, level: info, label: Hi}\n";
    let third = read(&file("", layout), false);
    assert_eq!(codes(&third), ["key_not_in_layout*", "key_not_in_layout*"]);
    assert!(third.schema.is_some());

    let first = read(&file("", layout), true);
    assert!(codes(&first).contains(&"key_not_in_layout".into()));
    assert!(first.schema.is_none());
}

#[test]
fn a_first_party_setting_must_be_placed_with_or_without_a_layout() {
    let text =
        "version: 1\nowner: app.test\nsettings:\n  - {key: a/x, type: bool, default: true}\n";
    let first = read(text, true);
    assert_eq!(codes(&first), ["key_not_in_layout"]);
    assert!(first.schema.is_none());

    let hidden = text.replace("default: true", "default: true, hidden: true");
    assert!(codes(&read(&hidden, true)).is_empty());

    let expander = format!("{text}layout:\n  - {{expander: e, place: p/s}}\n");
    let joined = expander.replace("default: true}", "default: true, expander: e}");
    assert!(codes(&read(&joined, true)).is_empty());

    // A third-party file without a layout gets its page from the service.
    assert!(codes(&read(text, false)).is_empty());
}

#[test]
fn a_hidden_setting_that_is_placed_is_a_warning() {
    let layout = "layout:\n  - {note: n, place: a, label: Hi}\n";
    let parsed = read(&file(", hidden: true, place: a", layout), false);
    assert_eq!(
        codes(&parsed),
        ["hidden_key_in_layout*", "key_not_in_layout*"]
    );
}

#[test]
fn a_first_party_place_names_a_page_and_a_section() {
    let parsed = read(&file(", place: onlyone", ""), true);
    assert!(codes(&parsed).contains(&"unknown_page_or_section".into()));
}

#[test]
fn an_expander_joins_settings_and_names_declared_keys() {
    let layout = "layout:\n  - {expander: e, place: a, label: E, summary_keys: [a/y], enabled_when: {key: a/y, equals: true}}\n";
    let parsed = read(&file(", expander: e", layout), false);
    assert_eq!(codes(&parsed), ["key_not_in_layout*"]);

    let missing = "layout:\n  - {expander: e, place: a, summary_keys: [nope], enabled_when: {key: nope, equals: true}}\n";
    let bad = read(&file(", expander: e", missing), false);
    assert!(codes(&bad).contains(&"unknown_key_in_layout".into()));
    assert!(codes(&bad).contains(&"enabled_when_unknown_key".into()));

    let none = read(&file(", expander: nothere", ""), false);
    assert_eq!(codes(&none), ["unknown_page_or_section"]);
}

#[test]
fn the_page_of_a_third_party_has_at_most_sixty_items() {
    let mut text = String::from("version: 1\nowner: app.test\nsettings:\n");
    for index in 0..61 {
        text.push_str(&format!(
            "  - {{key: k{index}, type: bool, default: true}}\n"
        ));
    }
    assert_eq!(codes(&read(&text, false)), ["layout_too_many_rows"]);

    let fewer = text.replacen("  - {key: k0, type: bool, default: true}\n", "", 1);
    assert!(codes(&read(&fewer, false)).is_empty());
}

#[test]
fn the_owner_of_a_third_party_file_is_at_most_122_bytes() {
    let owner = format!("a.{}", "b".repeat(121));
    let text = format!("version: 1\nowner: {owner}\nsettings: []\n");
    let source = Source {
        owner: &owner,
        first_party: false,
        registered_version: None,
        pages: None,
    };
    assert_eq!(codes(&parse(text.as_bytes(), &source)), ["limit_exceeded"]);
}

/// A first-party file whose two settings are placed, with the `layout`.
fn placed_file(layout: &str) -> String {
    let base = "version: 1\nowner: app.test\nsettings:\n";
    let x = "  - {key: a/x, type: bool, default: true, place: p/s}\n";
    let y = "  - {key: a/y, type: bool, default: true, place: p/s}\n";
    format!("{base}{x}{y}{layout}")
}

fn layout_of(text: &str, first_party: bool) -> Vec<Entry> {
    let parsed = read(text, first_party);
    let found = codes(&parsed);
    let schema = parsed.schema.unwrap_or_else(|| panic!("{found:?}"));
    schema.layout.unwrap()
}

#[test]
fn an_expander_keeps_its_label_icon_open_and_order() {
    let layout = "layout:\n  - {expander: e, place: p/s, label: More, icon: dots, open: true, order: 3, summary_keys: [a/x]}\n  - {expander: f, place: p/s}\n";
    let entries = layout_of(&placed_file(layout), true);

    let Entry::Expander {
        label,
        icon,
        open,
        order,
        place,
        ..
    } = &entries[0]
    else {
        panic!("{entries:?}");
    };
    assert_eq!(
        (label.as_str(), icon.as_str(), *open, *order),
        ("More", "dots", true, Some(3))
    );
    assert_eq!(place.as_deref(), Some("p/s"));

    // What an entry does not give is empty, closed and without an order.
    let Entry::Expander {
        label,
        icon,
        open,
        order,
        ..
    } = &entries[1]
    else {
        panic!("{entries:?}");
    };
    assert_eq!(
        (label.as_str(), icon.as_str(), *open, *order),
        ("", "", false, None)
    );
}

#[test]
fn a_note_keeps_its_level_icon_label_and_order() {
    let layout = "layout:\n  - {note: n, place: p/s, level: warning, icon: bang, label: Careful, order: 7}\n  - {note: m, place: p/s}\n";
    let entries = layout_of(&placed_file(layout), true);

    let Entry::Note {
        level,
        icon,
        label,
        order,
        ..
    } = &entries[0]
    else {
        panic!("{entries:?}");
    };
    assert_eq!(*level, NoteLevel::Warning);
    assert_eq!(
        (icon.as_str(), label.as_str(), *order),
        ("bang", "Careful", Some(7))
    );

    let Entry::Note {
        level,
        icon,
        label,
        order,
        ..
    } = &entries[1]
    else {
        panic!("{entries:?}");
    };
    assert_eq!(*level, NoteLevel::Info);
    assert_eq!((icon.as_str(), label.as_str(), *order), ("", "", None));
}

#[test]
fn a_link_keeps_its_label_and_order() {
    let layout = "layout:\n  - {link: other, place: p/s, label: Go, order: 2}\n";
    let entries = layout_of(&placed_file(layout), true);

    let Entry::Link {
        page, label, order, ..
    } = &entries[0]
    else {
        panic!("{entries:?}");
    };
    assert_eq!(
        (page.as_str(), label.as_str(), *order),
        ("other", "Go", Some(2))
    );
}

#[test]
fn the_page_of_a_third_party_file_keeps_its_label_and_icon() {
    let layout = "layout:\n  - page: x\n    label: My app\n    icon: star\n    sections: [{id: main, label: Main}]\n";
    let entries = layout_of(&file(", place: main", layout), false);

    let Entry::Page {
        label,
        icon,
        sections,
    } = &entries[0]
    else {
        panic!("{entries:?}");
    };
    assert_eq!(
        (label.as_str(), icon.as_str(), sections.len()),
        ("My app", "star", 1)
    );
}

#[test]
fn a_level_that_is_neither_info_nor_warning_and_texts_over_the_catalog_are_refused() {
    let note = |extra: &str| format!("layout:\n  - {{note: n, place: p/s, {extra}}}\n");
    let long = |n: usize| "x".repeat(n);
    for (extra, bad) in [
        (String::from("level: loud"), "invalid_type"),
        (format!("icon: {}", long(65)), "limit_exceeded"),
        (format!("label: {}", long(513)), "limit_exceeded"),
        (String::from("order: -1"), "invalid_bounds"),
    ] {
        let found = codes(&read(&placed_file(&note(&extra)), true));
        assert!(found.contains(&String::from(bad)), "{extra}: {found:?}");
    }
    let ok = format!("label: {}, icon: {}", long(512), long(64));
    let found = codes(&read(&placed_file(&note(&ok)), true));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_place_splits_into_its_page_and_section() {
    assert_eq!(
        split_place("display/layout", true),
        Some((Some("display"), "layout"))
    );
    assert_eq!(split_place("main", false), Some((None, "main")));

    for bad in ["", "/", "page/", "/section", "a/b/c", "nosuch"] {
        assert_eq!(split_place(bad, true), None, "{bad}");
    }
    for bad in ["", "a/b", "/"] {
        assert_eq!(split_place(bad, false), None, "{bad}");
    }
}
