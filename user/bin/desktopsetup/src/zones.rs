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
}
