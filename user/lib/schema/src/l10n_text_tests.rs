use crate::check_l10n;
use crate::l10n_text::{is_id_of, select};
use alloc::string::String;
use alloc::vec::Vec;

const FILE: &str = "version: 1
locale: de
strings:
  app.a/size:
    label: Groesse
    description: 'It''s \"big\"'
    keywords: [gross, 'klein: a']
    options:
      small:
        label: Klein
        description: Wenig
  app.b/size:
    label: Anders
  'expander:app.a/more':
    label: Mehr
  'app:app.a':
    label: App A
";

fn keep_a(id: &str) -> bool {
    is_id_of("app.a", id)
}

fn texts(selected: &[u8]) -> String {
    String::from_utf8(selected.to_vec()).unwrap()
}

#[test]
fn only_the_ids_of_the_owner_are_kept_with_version_and_locale() {
    let selected = select(FILE.as_bytes(), &keep_a).unwrap();
    let text = texts(&selected.text);

    assert_eq!(selected.ids, 3);
    assert!(text.starts_with("version: 1\nlocale: \"de\"\nstrings:\n"));
    assert!(text.contains("\"app.a/size\""));
    assert!(text.contains("\"expander:app.a/more\""));
    assert!(text.contains("\"app:app.a\""));
    assert!(!text.contains("app.b/size"));
    assert!(!text.contains("Anders"));
}

#[test]
fn the_selection_is_a_valid_translation_file_with_the_same_strings() {
    let selected = select(FILE.as_bytes(), &keep_a).unwrap();
    assert!(check_l10n(&selected.text, "app.a", None).is_empty());

    // Written again, it gives the same tree.
    let again = select(&selected.text, &|_| true).unwrap();
    assert_eq!(again, selected);

    let root = mikros_yaml::parse(&selected.text).unwrap();
    let strings = root.map().unwrap().get("strings").unwrap().map().unwrap();
    let size = strings.get("app.a/size").unwrap().map().unwrap();
    assert_eq!(size.get("label").unwrap().string().unwrap(), "Groesse");
    assert_eq!(
        size.get("description").unwrap().string().unwrap(),
        "It's \"big\""
    );
    let words: Vec<&str> = size
        .get("keywords")
        .unwrap()
        .list()
        .unwrap()
        .iter()
        .map(|n| n.string().unwrap())
        .collect();
    assert_eq!(words, ["gross", "klein: a"]);

    let small = size.get("options").unwrap().map().unwrap();
    let small = small.get("small").unwrap().map().unwrap();
    assert_eq!(small.get("label").unwrap().string().unwrap(), "Klein");
}

#[test]
fn strings_with_quotes_newlines_backslashes_and_other_text_come_back() {
    let tricky = "line one\nline \"two\"\t\\ back \u{e9}\u{4e2d} \u{85}";
    let mut out = String::new();
    out.push_str("version: 1\nlocale: de\nstrings:\n  app.a/size:\n    label: \"");
    for c in tricky.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\u{85}' => out.push_str("\\x85"),
            c => out.push(c),
        }
    }
    out.push_str("\"\n");

    let selected = select(out.as_bytes(), &keep_a).unwrap();
    let root = mikros_yaml::parse(&selected.text).unwrap();
    let strings = root.map().unwrap().get("strings").unwrap().map().unwrap();
    let label = strings.get("app.a/size").unwrap().map().unwrap();
    assert_eq!(label.get("label").unwrap().string().unwrap(), tricky);
}

#[test]
fn a_selection_without_ids_has_an_empty_strings_map() {
    let selected = select(FILE.as_bytes(), &|_| false).unwrap();
    assert_eq!(selected.ids, 0);
    assert_eq!(
        texts(&selected.text),
        "version: 1\nlocale: \"de\"\nstrings: {}\n"
    );
    assert!(check_l10n(&selected.text, "app.a", None).is_empty());
}

#[test]
fn a_file_that_is_not_a_translation_file_gives_nothing() {
    for bad in [
        "version: 2\nlocale: de\nstrings: {}\n",
        "version: 1\nstrings: {}\n",
        "version: 1\nlocale: de\n",
        "version: 1\nlocale: de\nstrings: 5\n",
        "not: [yaml",
        "",
    ] {
        assert_eq!(select(bad.as_bytes(), &|_| true), None, "{bad}");
    }
}

#[test]
fn the_ids_of_an_owner_are_its_keys_and_its_expanders_notes_links_and_app() {
    for id in [
        "app.a/size",
        "expander:app.a/more",
        "note:app.a/warn",
        "link:app.a/page",
        "app:app.a",
        "page:apps/app.a",
        "section:apps/app.a/main",
    ] {
        assert!(is_id_of("app.a", id), "{id}");
    }

    for id in [
        "app.ab/size",
        "app.a",
        "expander:app.ab/more",
        "app:app.ab",
        "app:app.a/x",
        "page:apps/app.ab",
        "page:apps/app.a/x",
        "section:apps/app.ab/s",
        "section:apps/other/app.a/s",
        "page:display",
        "section:display/layout",
        "other/app.a/size",
    ] {
        assert!(!is_id_of("app.a", id), "{id}");
    }
}
