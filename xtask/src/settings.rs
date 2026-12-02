//! The settings schemas of the packages of the user workspace
//! (MIKSPEC-0109.R12): every package whose folder holds a `settings.yaml`,
//! outside the folders of third-party sources, is checked with
//! `settingsgen check`, and any exit code other than 0 is a problem.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The name of the file of the schema.
const FILE: &str = "settings.yaml";

/// The problems of the schemas of the packages, from the paths of their
/// manifests, which `check` finds with `cargo metadata`.
pub fn problems(manifests: &[(String, PathBuf)]) -> Result<Vec<String>> {
    let root = crate::workspace_root();
    let folders = folders(&root, manifests);
    if folders.is_empty() {
        return Ok(Vec::new());
    }

    let mut problems = Vec::new();
    for (name, folder) in folders {
        let output = settingsgen(&folder)?;
        if !output.status.success() {
            let text = String::from_utf8_lossy(&output.stderr);
            problems.push(format!("the settings schema of {name}: {}", text.trim()));
        }
    }
    Ok(problems)
}

/// The packages whose folder holds a schema, by name and folder, not
/// counting those in the folders of third-party sources.
fn folders(root: &Path, manifests: &[(String, PathBuf)]) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    for (name, manifest) in manifests {
        let Some(folder) = manifest.parent() else {
            continue;
        };
        let inside = folder.strip_prefix(root).unwrap_or(folder);
        let relative = format!("{}/", inside.display());
        let excluded = crate::blocks::THIRD_PARTY
            .iter()
            .any(|f| relative.starts_with(f));
        if folder.join(FILE).is_file() && !excluded {
            found.push((name.clone(), folder.to_path_buf()));
        }
    }
    found
}

fn settingsgen(folder: &Path) -> Result<std::process::Output> {
    crate::check::cargo()
        .args(["run", "--quiet", "-p", "settingsgen", "--", "check"])
        .arg(folder)
        .output()
        .context("failed to run settingsgen")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(root: &Path, folder: &str, schema: bool) -> (String, PathBuf) {
        let dir = root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        if schema {
            std::fs::write(dir.join(FILE), "").unwrap();
        }
        (folder.to_string(), dir.join("Cargo.toml"))
    }

    #[test]
    fn a_package_with_a_schema_is_checked_unless_it_is_third_party() {
        let root = std::env::temp_dir().join(format!("xtask-settings-{}", std::process::id()));
        let manifests = [
            manifest(&root, "user/apps/clock", true),
            manifest(&root, "user/apps/plain", false),
            manifest(&root, "user/ports/lib", true),
            manifest(&root, "user/drivers/btrfs/linux/part", true),
        ];

        let names: Vec<String> = folders(&root, &manifests)
            .into_iter()
            .map(|f| f.0)
            .collect();
        assert_eq!(names, ["user/apps/clock"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
