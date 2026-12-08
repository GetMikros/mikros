//! The name and the icon of the package manifest of a base copy
//! (MIKSPEC-0107.R21): the file `manifest.yaml` in the folder of the app.

use mikros_mika::manifest::Manifest;
use std::path::Path;

/// The file of the manifest in the folder of an app.
const FILE: &str = "manifest.yaml";
/// The most bytes that `RegisterSchema` takes of each (MIKSPEC-0108.R26).
const MAX: usize = 256;

/// The `name` and the `icon` of the manifest in `app_folder`, with the name
/// cut at a character boundary to at most 256 bytes and the icon empty when
/// it is longer, and both empty when there is no manifest or it is not valid.
pub fn read(app_folder: &Path) -> (String, String) {
    let Ok(bytes) = std::fs::read(app_folder.join(FILE)) else {
        return (String::new(), String::new());
    };
    let Ok(manifest) = Manifest::parse(&bytes) else {
        return (String::new(), String::new());
    };

    let name = manifest.name.unwrap_or_default();
    let icon = manifest.icon.unwrap_or_default();
    let icon = if icon.len() > MAX {
        String::new()
    } else {
        icon
    };
    (cut(name, MAX), icon)
}

/// `text` cut at a character boundary to at most `max` bytes.
fn cut(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, manifest: Option<&str>) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("manifest-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(text) = manifest {
            std::fs::write(dir.join(FILE), text).unwrap();
        }
        dir
    }

    #[test]
    fn takes_the_name_and_the_icon_of_the_manifest() {
        let text = "id: system.mikros.clock\nkind: app\nversion: 1.0.0\nname: Clock\nicon: icons/clock.svg\n";
        let dir = folder("both", Some(text));
        assert_eq!(read(&dir), ("Clock".into(), "icons/clock.svg".into()));
    }

    #[test]
    fn takes_the_name_of_a_manifest_as_the_image_writes_it() {
        // The shape that xtask writes for the system apps: the name in
        // quotes, a checksum, and no icon.
        let sum = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
        let text = format!(
            "id: system.mikros.clock\nkind: app\nversion: 1.0.0\nname: \"Clock\"\n\
             description: \"Tells the time\"\nchecksum: {sum}\nexecutable: bin/clock\n\
             portable: false\ninstallable: false\n"
        );
        let dir = folder("image", Some(&text));
        assert_eq!(read(&dir), ("Clock".into(), String::new()));
    }

    #[test]
    fn a_manifest_without_them_gives_empty_ones() {
        let text = "id: system.mikros.clock\nkind: app\nversion: 1.0.0\n";
        let dir = folder("none", Some(text));
        assert_eq!(read(&dir), (String::new(), String::new()));
    }

    #[test]
    fn a_missing_or_invalid_manifest_gives_empty_ones() {
        assert_eq!(
            read(&folder("missing", None)),
            (String::new(), String::new())
        );
        let dir = folder("invalid", Some("not: [a manifest\n"));
        assert_eq!(read(&dir), (String::new(), String::new()));
    }

    #[test]
    fn cuts_a_long_name_at_a_character_boundary_and_drops_a_long_icon() {
        let name = "é".repeat(200);
        let icon = "i".repeat(257);
        let text = format!(
            "id: system.mikros.clock\nkind: app\nversion: 1.0.0\nname: {name}\nicon: {icon}\n"
        );
        let (got_name, got_icon) = read(&folder("long", Some(&text)));
        assert_eq!(got_name.len(), 256);
        assert!(got_name.chars().all(|c| c == 'é'));
        assert_eq!(got_icon, "");
    }
}
