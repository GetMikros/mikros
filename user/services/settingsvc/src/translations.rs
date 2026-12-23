//! The translation files of a system app's base copy: the files
//! `l10n/<tag>.yaml` in its folder (MIKSPEC-0108.R21).

use std::path::Path;

/// The folder of the translations in the folder of an app.
const FOLDER: &str = "l10n";

/// The files `<tag>.yaml` in the folder `l10n` of `app_folder`, as pairs of
/// the tag and the bytes, sorted by tag. Only a file whose name ends in
/// `.yaml` is one, and one that cannot be read is left out.
pub fn read(app_folder: &Path) -> Vec<(String, Vec<u8>)> {
    let Ok(entries) = std::fs::read_dir(app_folder.join(FOLDER)) else {
        return Vec::new();
    };
    let mut files: Vec<(String, Vec<u8>)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            let tag = name.strip_suffix(".yaml")?;
            let bytes = std::fs::read(&path).ok()?;
            Some((tag.to_owned(), bytes))
        })
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("translations-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(FOLDER)).unwrap();
        dir
    }

    #[test]
    fn the_files_are_the_yaml_files_of_the_folder_by_tag_in_order() {
        let dir = folder("order");
        for (name, text) in [("de.yaml", "d"), ("en-GB.yaml", "e"), ("fr.yaml", "f")] {
            std::fs::write(dir.join(FOLDER).join(name), text).unwrap();
        }
        let found = read(&dir);
        let tags: Vec<&str> = found.iter().map(|(t, _)| t.as_str()).collect();

        assert_eq!(tags, ["de", "en-GB", "fr"]);
        assert_eq!(found[1].1, b"e");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn other_files_and_folders_are_left_out() {
        let dir = folder("others");
        let l10n = dir.join(FOLDER);
        std::fs::write(l10n.join("note.txt"), "x").unwrap();
        std::fs::write(l10n.join("de.yml"), "x").unwrap();
        std::fs::create_dir_all(l10n.join("sub.yaml")).unwrap();
        std::fs::write(l10n.join("de.yaml"), "x").unwrap();

        let tags: Vec<String> = read(&dir).into_iter().map(|(t, _)| t).collect();
        assert_eq!(tags, ["de"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_app_without_the_folder_has_no_translations() {
        let dir = std::env::temp_dir().join(format!("translations-none-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(read(&dir).is_empty());
        assert!(read(&dir.join("missing")).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
