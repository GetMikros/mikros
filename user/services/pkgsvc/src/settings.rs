//! What pkgsvc hands to the settings service for a package that has a file
//! `settings.yaml` in its root (MIKSPEC-0101.R91): which of its files, and
//! the name and the icon of its manifest, in the bounds of the protocol.

use crate::records::Owner;

/// The schema of a package, in its root.
pub const SETTINGS: &str = "settings.yaml";
/// The folder of its translations, `l10n/<tag>.yaml`.
const L10N: &str = "l10n/";
/// The user ID that stands for every user.
pub const ALL_USERS: u32 = u32::MAX;
/// The bounds of `RegisterSchema`: the bytes of the name of a file, the
/// files, the bytes of the name and of the icon, and of one file.
const FILE_NAME_MAX: usize = 64;
const FILES_MAX: usize = 64;
const NAME_MAX: usize = 256;
const ICON_MAX: usize = 256;
pub const FILE_MAX: u64 = 1 << 20;

/// The user ID for the schema of a package that `owner` has: every user for
/// a global one, and the user for a local one.
pub fn user_of(owner: Owner) -> u32 {
    match owner {
        Owner::Global => ALL_USERS,
        Owner::User(id) => id,
    }
}

/// The name of the manifest, cut at a character boundary to the bytes
/// that `RegisterSchema` takes.
pub fn name_of(name: Option<&str>) -> String {
    let name = name.unwrap_or_default();
    let mut end = name.len().min(NAME_MAX);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_owned()
}

/// The icon of the manifest, empty when it has none or has more bytes than
/// `RegisterSchema` takes.
pub fn icon_of(icon: Option<&str>) -> String {
    match icon {
        Some(icon) if icon.len() <= ICON_MAX => icon.to_owned(),
        _ => String::new(),
    }
}

/// The files of a package to hand over: `settings.yaml` and the
/// `l10n/<tag>.yaml` of its root in the order of their paths, with the
/// translations whose name does not fit in `left_out`. Nothing when it has no
/// `settings.yaml`. The call takes at most 64 files, which `has_room` says
/// when the files are read, as one that cannot be read is left out and does
/// not count.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Chosen {
    pub paths: Vec<String>,
    pub left_out: Vec<String>,
}

/// Whether a call that holds `taken` files has room for one more.
pub fn has_room(taken: usize) -> bool {
    taken < FILES_MAX
}

/// Chooses among the paths of the files of a package.
pub fn chosen<'a>(files: impl IntoIterator<Item = &'a str>) -> Chosen {
    let mut all: Vec<&str> = files.into_iter().collect();
    all.sort_unstable();

    if !all.contains(&SETTINGS) {
        return Chosen::default();
    }
    let translation = |path: &str| {
        let tag = path
            .strip_prefix(L10N)
            .and_then(|rest| rest.strip_suffix(".yaml"));
        tag.is_some_and(|tag| !tag.is_empty() && !tag.contains('/'))
    };

    let mut found = Chosen {
        paths: vec![SETTINGS.to_owned()],
        left_out: Vec::new(),
    };
    for path in all.iter().copied().filter(|p| translation(p)) {
        let list = if path.len() <= FILE_NAME_MAX {
            &mut found.paths
        } else {
            &mut found.left_out
        };
        list.push(path.to_owned());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_global_package_registers_for_every_user_and_a_local_one_for_its_user() {
        assert_eq!(user_of(Owner::Global), ALL_USERS);
        assert_eq!(user_of(Owner::User(1001)), 1001);
    }

    #[test]
    fn the_name_is_cut_at_a_character_boundary_and_the_icon_is_dropped_when_too_long() {
        assert_eq!(name_of(None), "");
        assert_eq!(name_of(Some("Clock")), "Clock");
        let long = "é".repeat(200);
        let cut = name_of(Some(&long));
        assert_eq!(cut.len(), 256);
        assert!(cut.chars().all(|c| c == 'é'));

        assert_eq!(icon_of(None), "");
        assert_eq!(icon_of(Some("icons/a.svg")), "icons/a.svg");
        assert_eq!(icon_of(Some(&"i".repeat(256))).len(), 256);
        assert_eq!(icon_of(Some(&"i".repeat(257))), "");
    }

    #[test]
    fn a_package_without_settings_yaml_has_nothing_to_register() {
        let none = chosen(["bin/app", "l10n/de.yaml"]);
        assert_eq!(none, Chosen::default());
    }

    #[test]
    fn the_schema_comes_first_and_then_the_translations_by_path() {
        let found = chosen([
            "l10n/fr.yaml",
            "bin/app",
            "settings.yaml",
            "l10n/de.yaml",
            "l10n/notes.txt",
            "l10n/sub/x.yaml",
            "l10n/.yaml",
            "l10n",
        ]);
        assert_eq!(
            found.paths,
            ["settings.yaml", "l10n/de.yaml", "l10n/fr.yaml"]
        );
        assert!(found.left_out.is_empty());
    }

    #[test]
    fn a_name_that_does_not_fit_is_left_out_and_the_others_keep_the_order_of_their_names() {
        let long = format!("l10n/{}.yaml", "t".repeat(60));
        assert!(long.len() > 64);
        let many: Vec<String> = (0..70).map(|i| format!("l10n/t{i:02}.yaml")).collect();

        let mut all: Vec<&str> = vec!["settings.yaml", long.as_str()];
        all.extend(many.iter().map(String::as_str));
        let found = chosen(all);

        assert_eq!(found.paths.len(), 1 + 70);
        assert_eq!(found.paths[0], "settings.yaml");
        assert_eq!(found.paths[1], "l10n/t00.yaml");
        assert_eq!(found.left_out, [long]);
    }

    #[test]
    fn a_call_has_room_for_64_files_with_the_schema_among_them() {
        assert!(has_room(0));
        assert!(has_room(63));
        assert!(!has_room(64));
    }
}
