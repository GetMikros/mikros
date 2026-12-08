//! The checks of the translation files (MIKSPEC-0107.R11,
//! MIKSPEC-0107.R17).

use crate::*;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const OWNER: &str = "app.test";

const SCHEMA: &str = "version: 1
owner: app.test
settings:
  - {key: a/size, type: int, default: 1}
  - {key: a/theme, type: enum, default: x, options: {x: X, y: Y}, expander: e}
layout:
  - {expander: e, place: a, label: E}
  - {note: n, place: a, label: N}
";

fn schema() -> Schema {
    let source = Source {
        owner: OWNER,
        first_party: false,
        registered_version: None,
        pages: None,
    };
    parse(SCHEMA.as_bytes(), &source).schema.unwrap()
}

/// The codes that checking `text` against the schema gives, with a `*`
/// after those of a warning.
fn codes(text: &str) -> Vec<String> {
    let schema = schema();
    let against = Against {
        schema: &schema,
        first_party: false,
    };
    let mark = |p: &Problem| format!("{}{}", p.code.name(), if p.warning { "*" } else { "" });
    check_l10n(text.as_bytes(), OWNER, Some(against))
        .iter()
        .map(mark)
        .collect()
}

fn file(strings: &str) -> String {
    format!("version: 1\nlocale: de\nstrings:\n{strings}")
}

#[test]
fn a_file_of_the_form_has_no_problem() {
    let strings = "  app.test/a/size: {label: Groesse, unit: px, keywords: [gross]}\n  \
        app.test/a/theme: {options: {x: {label: Ex, description: d}}}\n  \
        app:app.test: {label: App}\n  \
        expander:app.test/e: {label: E}\n  \
        note:app.test/n: {label: N}\n  \
        page:apps/app.test: {label: P}\n";
    assert_eq!(codes(&file(strings)), Vec::<String>::new());
}

#[test]
fn a_file_without_the_members_or_the_form_is_invalid() {
    assert_eq!(codes("locale: de\nstrings: {}\n"), ["invalid_l10n"]);
    assert_eq!(codes("version: 1\nstrings: {}\n"), ["invalid_l10n"]);
    assert_eq!(codes("version: 1\nlocale: de\n"), ["invalid_l10n"]);
    assert_eq!(codes("- a\n"), ["invalid_l10n"]);
    assert_eq!(codes("a: [\n"), ["invalid_l10n"]);
}

#[test]
fn an_id_has_one_of_the_forms_and_its_strings_are_plain() {
    assert_eq!(codes(&file("  nonsense: {label: x}\n")), ["invalid_l10n"]);
    assert_eq!(
        codes(&file("  page: {label: x}\n"))
            .first()
            .map(String::as_str),
        Some("invalid_l10n")
    );
    assert_eq!(
        codes(&file("  app:app.test: {label: {en: x}}\n")),
        ["invalid_l10n"]
    );
    assert_eq!(codes(&file("  app:app.test: [x]\n")), ["invalid_l10n"]);
    assert_eq!(
        codes(&file("  app.test/a/theme: {options: {x: {size: 1}}}\n")),
        ["invalid_l10n"]
    );
}

#[test]
fn an_id_or_a_field_that_does_not_exist_is_a_warning() {
    assert_eq!(
        codes(&file("  app.test/a/none: {label: x}\n")),
        ["l10n_unknown_id*"]
    );
    assert_eq!(
        codes(&file("  app:other.app: {label: x}\n")),
        ["l10n_unknown_id*"]
    );
    assert_eq!(
        codes(&file("  note:app.test/zz: {label: x}\n")),
        ["l10n_unknown_id*"]
    );
    assert_eq!(
        codes(&file("  app.test/a/size: {colour: red}\n")),
        ["l10n_unknown_id*"]
    );
    assert_eq!(
        codes(&file("  app.test/a/theme: {options: {z: {label: x}}}\n")),
        ["l10n_unknown_id*"]
    );
}

#[test]
fn a_section_id_is_the_page_the_owner_and_the_section_with_slashes() {
    let id = |section: &str| format!("  section:{section}: {{label: x}}\n");
    assert_eq!(codes(&file(&id("apps/app.test/a"))), Vec::<String>::new());
    assert_eq!(codes(&file(&id("apps/app.testa"))), ["l10n_unknown_id*"]);
    assert_eq!(codes(&file(&id("apps/app.test/"))), ["l10n_unknown_id*"]);
}

#[test]
fn without_a_schema_only_the_form_is_checked() {
    let text = file("  app.test/a/none: {label: x}\n  other.app/b/c: {label: y}\n");
    assert!(check_l10n(text.as_bytes(), OWNER, None).is_empty());
}
