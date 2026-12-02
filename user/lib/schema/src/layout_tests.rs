//! The reading of the layout (MIKSPEC-0107.R9, MIKSPEC-0107.R16,
//! MIKSPEC-0107.R17).

use crate::*;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const OWNER: &str = "app.test";

fn read(text: &str, first_party: bool) -> Parsed {
    let source = Source {
        owner: OWNER,
        first_party,
        registered_version: None,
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
    assert_eq!(codes(&parsed), Vec::<String>::new());

    let schema = parsed.schema.unwrap();
    let Some(Entry::Page { sections }) = schema.layout.unwrap().into_iter().next() else {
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
    let layout = "layout:\n  - {expander: e, place: a, label: E, summary_keys: [a/y]}\n  - {note: n, level: info, label: Hi}\n  - {link: other, label: Go}\n";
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
fn an_expander_has_at_most_eight_summary_keys() {
    let keys = "[a/x, a/y, a/x, a/y, a/x, a/y, a/x, a/y, a/x]";
    let layout = format!("layout:\n  - {{expander: e, summary_keys: {keys}}}\n");
    assert!(codes(&read(&file("", &layout), false)).contains(&"limit_exceeded".into()));
}
