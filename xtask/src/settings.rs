//! The settings schemas of the user workspace (MIKSPEC-0109.R13): every
//! system app whose folder holds a `settings.yaml`, outside the folders of
//! third-party sources, and the schemas of the system image in
//! `user/share/settings/`, are checked with `settingsgen check`, and any exit
//! code other than 0 is a problem. A package that is not a system app must
//! not hold a `settings.yaml`.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The name of the file of the schema.
const FILE: &str = "settings.yaml";
/// The folder of the schemas of the system image, below the root.
const IMAGE: &str = "user/share/settings";

/// A package whose folder holds a schema, with the ID of the app it is, if
/// it is a system app.
#[derive(Debug, PartialEq)]
struct Schema {
    package: String,
    folder: PathBuf,
    app: Option<String>,
}

/// The problems of the schemas, from the paths of the manifests of the
/// packages, which `check` finds with `cargo metadata`.
pub fn problems(manifests: &[(String, PathBuf)]) -> Result<Vec<String>> {
    let root = crate::workspace_root();
    let apps: Vec<(String, String)> = crate::apps::all()?
        .iter()
        .map(|app| (app.package.clone(), app.id()))
        .collect();

    let mut problems = Vec::new();
    for schema in schemas(&root, manifests, &apps) {
        let Some(id) = &schema.app else {
            let name = &schema.package;
            problems.push(format!("{name} holds a {FILE} but is not a system app"));
            continue;
        };
        let check = run(&["check", &path(&schema.folder), "--owner", id])?;
        problems
            .extend(check.map(|text| format!("the settings schema of {}: {text}", schema.package)));
    }
    if root.join(IMAGE).is_dir() {
        let check = run(&["check", IMAGE, "--image"])?;
        problems.extend(check.map(|text| format!("the settings schemas of the image: {text}")));
    }
    Ok(problems)
}

fn path(folder: &Path) -> String {
    folder.display().to_string()
}

/// The packages whose folder holds a schema, not counting those in the
/// folders of third-party sources.
fn schemas(root: &Path, manifests: &[(String, PathBuf)], apps: &[(String, String)]) -> Vec<Schema> {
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
            let app = apps.iter().find(|(package, _)| package == name);
            found.push(Schema {
                package: name.clone(),
                folder: folder.to_path_buf(),
                app: app.map(|(_, id)| id.clone()),
            });
        }
    }
    found
}

/// Runs `settingsgen` with `args`. The text that it printed when it exited
/// with a code other than 0.
fn run(args: &[&str]) -> Result<Option<String>> {
    let output = crate::check::cargo()
        .args(["run", "--quiet", "-p", "settingsgen", "--"])
        .args(args)
        .output()
        .context("failed to run settingsgen")?;
    if output.status.success() {
        return Ok(None);
    }
    Ok(Some(
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
    ))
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
    fn a_package_with_a_schema_is_found_unless_it_is_third_party() {
        let root = std::env::temp_dir().join(format!("xtask-settings-{}", std::process::id()));
        let manifests = [
            manifest(&root, "user/apps/clock", true),
            manifest(&root, "user/apps/plain", false),
            manifest(&root, "user/ports/lib", true),
            manifest(&root, "user/drivers/btrfs/linux/part", true),
            manifest(&root, "user/lib/other", true),
        ];
        let apps = [(
            "user/apps/clock".to_string(),
            "system.mikros.clock".to_string(),
        )];

        let found = schemas(&root, &manifests, &apps);
        let apps: Vec<(&str, Option<&str>)> = found
            .iter()
            .map(|s| (s.package.as_str(), s.app.as_deref()))
            .collect();
        assert_eq!(
            apps,
            [
                ("user/apps/clock", Some("system.mikros.clock")),
                ("user/lib/other", None)
            ]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
