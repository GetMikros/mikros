//! The program as it is run: its exit codes, what it prints and what it
//! writes (MIKSPEC-0109.R12). The folders are made for each test.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const OWNER: &str = "app.test";

const GOOD: &str = "version: 1
owner: app.test
settings:
  - {key: size, type: int, default: 48, min: 16, max: 128, step: 16}
  - {key: theme, type: enum, default: dark, options: {light: Light, dark: Dark}}
";

/// The same, as a file of the image, whose settings must be placed.
const PLACED: &str = "version: 1
owner: app.test
settings:
  - {key: size, type: int, default: 48, min: 16, max: 128, step: 16, place: p/s}
  - {key: theme, type: enum, default: dark, options: {light: Light, dark: Dark}, place: p/s}
";

/// The pages of the image that `PLACED` names: the section `s` of the page
/// `p`.
const PAGES: &str = "pages:
  - {id: p, label: P, icon: i, order: 0, keywords: [], sections: [{id: s, label: S, order: 0}]}
";

const DUPLICATE: &str = "version: 1
owner: app.test
settings:
  - {key: size, type: int, default: 48}
  - {key: size, type: int, default: 50}
";

const COLLISION: &str = "version: 1
owner: app.test
settings:
  - {key: a/b, type: bool, default: true}
  - {key: a_b, type: bool, default: true}
";

fn folder(test: &str, yaml: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("settingsgen")
        .join(test);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("settings.yaml"), yaml).unwrap();
    root
}

/// The exit code and what the program printed to its error output.
fn run(args: &[&str]) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_settingsgen"))
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stderr).into_owned();
    (output.status.code().unwrap(), text)
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn a_file_without_an_error_passes_the_check() {
    let root = folder("passes", GOOD);
    assert_eq!(run(&["check", path(&root), "--owner", OWNER]).0, 0);
}

#[test]
fn an_error_in_the_file_gives_1_and_a_line_that_names_it() {
    let root = folder("error", DUPLICATE);
    let (code, text) = run(&["check", path(&root), "--owner", OWNER]);
    assert_eq!(code, 1);
    assert!(
        text.contains("settings.yaml:5: error: duplicate_key"),
        "{text}"
    );
}

#[test]
fn what_cannot_be_done_gives_2() {
    let root = folder("refused", GOOD);
    let empty = root.join("empty");
    fs::create_dir(&empty).unwrap();
    assert_eq!(run(&["build", path(&root)]).0, 2);
    assert_eq!(run(&["check"]).0, 2);
    assert_eq!(
        run(&["check", path(&root), "--owner", OWNER, "--fast"]).0,
        2
    );
    assert_eq!(run(&["rust", path(&root), "--owner", OWNER]).0, 2);
    assert_eq!(run(&["check", path(&empty), "--owner", OWNER]).0, 2);
}

#[test]
fn an_out_that_is_a_file_gives_2() {
    let root = folder("out-file", GOOD);
    let out = root.join("settings.yaml");
    assert_eq!(
        run(&["rust", path(&root), "--owner", OWNER, "--out", path(&out)]).0,
        2
    );
}

#[test]
fn rust_writes_the_accessors_into_the_folder_it_creates() {
    let root = folder("writes", GOOD);
    let out = root.join("generated").join("deeper");
    assert_eq!(
        run(&["rust", path(&root), "--owner", OWNER, "--out", path(&out)]).0,
        0
    );
    let text = fs::read_to_string(out.join("settings_accessors.rs")).unwrap();
    assert!(text.contains("pub struct Size;"));
    assert!(text.contains("pub enum Theme"));
}

#[test]
fn an_error_leaves_the_out_folder_uncreated() {
    let root = folder("no-write", DUPLICATE);
    let out = root.join("generated");
    assert_eq!(
        run(&["rust", path(&root), "--owner", OWNER, "--out", path(&out)]).0,
        1
    );
    assert!(!out.exists());
}

#[test]
fn keys_that_give_one_name_are_an_error_that_writes_nothing() {
    let root = folder("collision", COLLISION);
    let out = root.join("generated");
    let (code, text) = run(&["rust", path(&root), "--owner", OWNER, "--out", path(&out)]);
    assert_eq!((code, out.exists()), (1, false));
    assert!(text.contains("a/b") && text.contains("a_b"), "{text}");
}

#[test]
fn the_bytes_depend_on_the_schema_alone() {
    let root = folder("bytes", GOOD);
    let first = root.join("first");
    assert_eq!(
        run(&["rust", path(&root), "--owner", OWNER, "--out", path(&first)]).0,
        0
    );

    let moved = folder("bytes-moved", GOOD);
    fs::create_dir(moved.join("l10n")).unwrap();
    fs::write(
        moved.join("l10n").join("de.yaml"),
        "version: 1\nlocale: de\nstrings: {}\n",
    )
    .unwrap();
    let second = moved.join("second");
    assert_eq!(
        run(&[
            "rust",
            path(&moved),
            "--owner",
            OWNER,
            "--out",
            path(&second)
        ])
        .0,
        0
    );

    let (one, two) = (
        first.join("settings_accessors.rs"),
        second.join("settings_accessors.rs"),
    );
    assert_eq!(fs::read(one).unwrap(), fs::read(two).unwrap());
}

#[test]
fn an_owner_that_the_file_does_not_name_is_an_error() {
    let root = folder("owner", GOOD);
    let (code, text) = run(&["check", path(&root), "--owner", "other.app"]);
    assert_eq!(code, 1);
    assert!(text.contains("owner_mismatch"), "{text}");
}

#[test]
fn a_place_of_the_image_names_a_section_of_a_page_of_pages_yaml() {
    let root = folder("places", GOOD);
    let share = root.join("share");
    fs::create_dir(&share).unwrap();
    fs::write(share.join("app.test.yaml"), PLACED).unwrap();

    // Without the file the one error is the missing file, and no place is
    // checked, as when the file has an error.
    let (code, text) = run(&["check", path(&share), "--image"]);
    assert_eq!(code, 1);
    assert_eq!(text.matches("file_missing").count(), 1, "{text}");
    assert!(text.contains("pages.yaml"), "{text}");
    assert!(!text.contains("unknown_page_or_section"), "{text}");
    fs::write(share.join("pages.yaml"), "pages: [\n").unwrap();
    let (code, text) = run(&["check", path(&share), "--image"]);
    assert_eq!(code, 1);
    assert!(!text.contains("unknown_page_or_section"), "{text}");

    // With pages that do not have `p/s`, the place is unknown.
    fs::write(share.join("pages.yaml"), "pages: []\n").unwrap();
    let (code, text) = run(&["check", path(&share), "--image"]);
    assert_eq!(code, 1);
    assert!(
        text.contains("app.test.yaml") && text.contains("unknown_page_or_section"),
        "{text}"
    );

    fs::write(share.join("pages.yaml"), PAGES).unwrap();
    assert_eq!(run(&["check", path(&share), "--image"]).0, 0);
}

#[test]
fn the_image_form_checks_pages_yaml_and_names_the_file() {
    let root = folder("pages", GOOD);
    let share = root.join("share");
    fs::create_dir(&share).unwrap();
    let ok = "pages:\n  - {id: display, label: D, icon: i, order: 0, keywords: [], sections: []}\n";
    fs::write(share.join("pages.yaml"), ok).unwrap();
    assert_eq!(run(&["check", path(&share), "--image"]).0, 0);

    // A member that the file does not list is a warning, not an error.
    let warned = format!("{ok}extra: 1\n");
    fs::write(share.join("pages.yaml"), warned).unwrap();
    let (code, text) = run(&["check", path(&share), "--image"]);
    assert_eq!(code, 0);
    assert!(
        text.contains("pages.yaml") && text.contains("warning: unknown_member"),
        "{text}"
    );

    let bad =
        "pages:\n  - {id: Display, label: D, icon: i, order: 0, keywords: [], sections: []}\n";
    fs::write(share.join("pages.yaml"), bad).unwrap();
    let (code, text) = run(&["check", path(&share), "--image"]);
    assert_eq!(code, 1);
    assert!(
        text.contains("pages.yaml") && text.contains("error: invalid_page_id"),
        "{text}"
    );

    fs::write(share.join("pages.yaml"), "pages: [\n").unwrap();
    let (code, text) = run(&["check", path(&share), "--image"]);
    assert_eq!(code, 1);
    assert!(text.contains("yaml_parse_error"), "{text}");
}

#[test]
fn the_image_form_reads_each_file_but_pages_as_the_schema_of_its_name() {
    let root = folder("image", GOOD);
    let share = root.join("share");
    fs::create_dir(&share).unwrap();
    fs::write(share.join("app.test.yaml"), PLACED).unwrap();
    fs::write(share.join("pages.yaml"), PAGES).unwrap();
    assert_eq!(run(&["check", path(&share), "--image"]).0, 0);

    fs::write(share.join("other.yaml"), PLACED).unwrap();
    let (code, text) = run(&["check", path(&share), "--image"]);
    assert_eq!(code, 1);
    assert!(
        text.contains("other.yaml") && text.contains("owner_mismatch"),
        "{text}"
    );
}

#[test]
fn the_image_form_writes_the_accessors_of_the_owner_that_is_named() {
    let root = folder("image-rust", GOOD);
    let share = root.join("share");
    fs::create_dir(&share).unwrap();
    fs::write(share.join("app.test.yaml"), PLACED).unwrap();
    fs::write(share.join("pages.yaml"), PAGES).unwrap();

    let out = root.join("generated");
    let args = [
        "rust",
        path(&share),
        "--image",
        "--owner",
        OWNER,
        "--out",
        path(&out),
    ];
    assert_eq!(run(&args).0, 0);
    assert!(out.join("settings_accessors.rs").is_file());

    let missing = [
        "rust",
        path(&share),
        "--image",
        "--owner",
        "none.here",
        "--out",
        path(&out),
    ];
    assert_eq!(run(&missing).0, 2);
}

/// The folder with the schema and the translation file `l10n/de.yaml`.
fn translated(test: &str, strings: &str) -> PathBuf {
    let root = folder(test, GOOD);
    fs::create_dir(root.join("l10n")).unwrap();
    let text = format!("version: 1\nlocale: de\nstrings:\n{strings}");
    fs::write(root.join("l10n").join("de.yaml"), text).unwrap();
    root
}

#[test]
fn a_translation_file_of_the_form_passes_and_an_unknown_id_only_warns() {
    let root = translated("l10n-ok", "  app.test/size: {label: Groesse}\n");
    assert_eq!(run(&["check", path(&root), "--owner", OWNER]).0, 0);

    let root = translated("l10n-warn", "  app.test/nothing: {label: x}\n");
    let (code, text) = run(&["check", path(&root), "--owner", OWNER]);
    assert_eq!(code, 0);
    assert!(
        text.contains("de.yaml") && text.contains("l10n_unknown_id"),
        "{text}"
    );
}

#[test]
fn a_translation_file_of_another_form_is_an_error() {
    let root = translated("l10n-bad", "  app.test/size: [x]\n");
    let (code, text) = run(&["check", path(&root), "--owner", OWNER]);
    assert_eq!(code, 1);
    assert!(
        text.contains("de.yaml") && text.contains("invalid_l10n"),
        "{text}"
    );
}

#[test]
fn the_translations_of_the_image_are_checked_for_their_form_only() {
    let root = translated("l10n-image", "  other.app/x/y: {label: x}\n");
    let share = root.join("share");
    fs::create_dir(&share).unwrap();
    fs::write(share.join("app.test.yaml"), PLACED).unwrap();
    fs::write(share.join("pages.yaml"), PAGES).unwrap();
    fs::create_dir(share.join("l10n")).unwrap();
    fs::copy(
        root.join("l10n").join("de.yaml"),
        share.join("l10n").join("de.yaml"),
    )
    .unwrap();
    assert_eq!(run(&["check", path(&share), "--image"]).0, 0);

    fs::write(share.join("l10n").join("de.yaml"), "version: 2\n").unwrap();
    assert_eq!(run(&["check", path(&share), "--image"]).0, 1);
}
