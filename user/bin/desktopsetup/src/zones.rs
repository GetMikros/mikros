//! The time zones that the zone folder holds (MIKSPEC-0104.R4).

/// The folder of the zone files, in the system.
pub const FOLDER: &str = "/system/share/zoneinfo";

/// The names that `files`, paths below the zone folder, offer as zones:
/// the files of the regions such as `Europe/Berlin`, and `UTC`, in order.
/// The copies of the zones for POSIX rules and the leap-second ones, and the
/// files that are no zone, are left out.
pub fn names(files: &[String]) -> Vec<String> {
    let mut names: Vec<String> = files
        .iter()
        .filter(|f| offered(f))
        .cloned()
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
}

/// Whether the zone file `path` is offered.
fn offered(path: &str) -> bool {
    let mut parts = path.split('/');
    let first = parts.next().unwrap_or("");
    let region = parts.next().is_some();
    let named = path.split('/').all(|p| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-+".contains(&b))
    });
    if !named || matches!(first, "posix" | "right" | "Etc" | "SystemV") {
        return false;
    }
    match region {
        // `UTC` stands alone; the other folders hold regions of one level
        // or more, whose first letter is a capital.
        false => path == "UTC",
        true => first.starts_with(|c: char| c.is_ascii_uppercase()),
    }
}

/// The zones of `names` whose name holds `filter`, ignoring case and taking
/// an underscore for a space.
pub fn matching<'a>(names: &'a [String], filter: &str) -> Vec<&'a String> {
    let filter = filter.trim().to_lowercase().replace(' ', "_");
    names
        .iter()
        .filter(|n| filter.is_empty() || n.to_lowercase().contains(&filter))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn offers_the_regions_and_utc_and_nothing_else() {
        let found = names(&files(&[
            "UTC",
            "Europe/Berlin",
            "America/Argentina/Buenos_Aires",
            "Asia/Kolkata",
            "posix/Europe/Berlin",
            "right/Europe/Berlin",
            "Etc/GMT+1",
            "EST5EDT",
            "tzdata.zi",
            "zone.tab",
            "Europe/Berlin",
            "Europe/",
            "Europe/Zürich",
        ]));
        assert_eq!(
            found,
            [
                "America/Argentina/Buenos_Aires",
                "Asia/Kolkata",
                "Europe/Berlin",
                "UTC"
            ]
        );
    }

    #[test]
    fn filters_by_a_part_of_the_name() {
        let found = names(&files(&["Europe/Berlin", "America/New_York", "UTC"]));
        assert_eq!(matching(&found, "new york").len(), 1);
        assert_eq!(matching(&found, "BERL")[0], "Europe/Berlin");
        assert_eq!(matching(&found, "").len(), 3);
        assert!(matching(&found, "zzz").is_empty());
    }
}
