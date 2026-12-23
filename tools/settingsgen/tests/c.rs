//! The C file that the program writes for the fixture of the client
//! library, compiled and run over a backend that prints what it is asked
//! (MIKSPEC-0109.R14): the accessors read, change, reset and watch their own
//! key with the default compiled in, and a key that the schema does not
//! declare has no function.

use std::path::{Path, PathBuf};
use std::process::Command;

/// What the reads print: each call of the backend and the value that the
/// accessor gave.
const READS: &str = "get_int size 48
size 48
get_bool notifications 1
notifications 1
get_number ratio 1.5
ratio 1.5
get_bool type 0
type 0
get_text name Guest
name 5
get_text theme dark
theme 1
get_list view/layers 1
layers 1 0
get_text wallpaper plain.png
wallpaper 9
";

/// What the changes print.
const WRITES: &str = "set_int size 64
set_text theme light
set_list view/layers 2 list tiles
set_text name Ann
reset size
";

/// What a value that is none of the options, or of another kind, prints: the
/// default (MIKSPEC-0109.R15).
const UNKNOWNS: &str = "get_list view/layers 1
unknown_layers 1 0
get_list view/layers 1
big_layers 1 0
watch size
on_size 48 3 ctx
watch theme
on_theme 1 3
watch name
on_name Guest 3
watch view/layers
on_layers 1 3 0
";

/// What the watches print.
const WATCHES: &str = "watch size
on_size 7 3 ctx
unwatch 7
watch theme
on_theme 0 3
on_theme 1 3
watch view/layers
on_layers 2 3 2 1
watch name
on_name Bob 3
";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The folder for a test, made empty.
fn work(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("settingsgen-c")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes the header for the fixture into `dir`.
fn generate(dir: &Path) {
    let fixture = root().join("user/lib/settings/tests/accessors");
    let status = Command::new(env!("CARGO_BIN_EXE_settingsgen"))
        .args([
            "c",
            fixture.to_str().unwrap(),
            "--owner",
            "app.test",
            "--out",
        ])
        .arg(dir)
        .status()
        .unwrap();
    assert!(status.success());
}

/// Compiles `source` with the warnings of a strict build, to `program`.
fn compile(dir: &Path, source: &Path, program: &Path, extra: &[&str]) -> std::process::Output {
    let include = root().join("user/lib/settings/include");
    Command::new("cc")
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-pedantic"])
        .args(extra)
        .arg("-I")
        .arg(&include)
        .arg("-I")
        .arg(dir)
        .arg(source)
        .arg("-o")
        .arg(program)
        .output()
        .unwrap()
}

#[test]
fn the_accessors_in_c_read_change_reset_and_watch_their_key() {
    let dir = work("run");
    generate(&dir);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/c/main.c");
    let program = dir.join("program");

    let built = compile(&dir, &source, &program, &[]);
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );

    let run = Command::new(&program).output().unwrap();
    let expected = [READS, WRITES, WATCHES, UNKNOWNS].concat();
    assert_eq!(String::from_utf8_lossy(&run.stdout), expected);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn a_list_of_options_is_read_only_when_it_fits_the_buffer() {
    let dir = work("needed");
    generate(&dir);
    let text = std::fs::read_to_string(dir.join("settings_accessors.h")).unwrap();

    // The function of a list of options takes the default when the bytes
    // that the list needs are more than the buffer holds, and reads the
    // items only after that.
    let check = text.find("bool known = needed <= sizeof buffer;").unwrap();
    let first_read = text[check..].find("_valid(at)").unwrap();
    assert!(first_read > 0);
    assert!(text.contains("size_t needed = mikros_settings_get_list("));

    // The loop that reads the items stops as soon as one is not valid,
    // and does not run at all when the buffer was too small, which is what
    // keeps it from reading past the end of the buffer.
    let after = &text[check..];
    let loop_head = after.find("for (size_t i = 0; known && i < count; i++) {");
    assert!(loop_head.is_some(), "{after}");
    let fallback = after.find("if (!known) {").unwrap();
    assert!(loop_head.unwrap() < first_read && first_read < fallback);
    assert!(after[fallback..].contains("_default(items, max)"));
}

#[test]
fn a_key_that_the_schema_does_not_declare_has_no_function() {
    let dir = work("undeclared");
    generate(&dir);
    let source = dir.join("undeclared.c");
    std::fs::write(
        &source,
        "#include \"settings_accessors.h\"\nint main(void) { return mikros_settings_nothing_get(); }\n",
    )
    .unwrap();

    let built = compile(&dir, &source, &dir.join("program"), &[]);
    assert!(!built.status.success());
    let text = String::from_utf8_lossy(&built.stderr);
    assert!(text.contains("mikros_settings_nothing_get"), "{text}");
}

#[test]
fn the_same_schema_gives_the_same_bytes_in_c() {
    let (one, two) = (work("bytes-one"), work("bytes-two"));
    generate(&one);
    generate(&two);
    let name = "settings_accessors.h";
    assert_eq!(
        std::fs::read(one.join(name)).unwrap(),
        std::fs::read(two.join(name)).unwrap()
    );
}
