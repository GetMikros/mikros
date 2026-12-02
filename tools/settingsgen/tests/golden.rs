//! The file that the program writes for the fixture of the client library
//! is the one that is committed there, and that library's tests use
//! (MIKSPEC-0109.R8). After a change of the program, write the file again
//! with `settingsgen rust user/lib/settings/tests/accessors --owner app.test --out
//! user/lib/settings/tests/accessors`.

use std::path::Path;
use std::process::Command;

#[test]
fn the_committed_accessors_are_what_the_program_writes() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../user/lib/settings/tests/accessors");
    let out = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("settingsgen")
        .join("golden");
    let _ = std::fs::remove_dir_all(&out);

    let status = Command::new(env!("CARGO_BIN_EXE_settingsgen"))
        .args([
            "rust",
            "--owner",
            "app.test",
            fixture.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());

    let written = std::fs::read(out.join("settings_accessors.rs")).unwrap();
    let committed = std::fs::read(fixture.join("settings_accessors.rs")).unwrap();
    assert!(written == committed, "write the committed file again");
}
