//! What the About page shows (MIKSPEC-0105.R8): the host name, which
//! MIKSPEC-0100.R22 defines, and the system version and the edition that
//! `/system/share/version.yaml` gives (MIKSPEC-0100.R23).

/// The file of the host name and the file of the version.
pub const HOSTNAME: &str = "/system/config/hostname";
pub const VERSION: &str = "/system/share/version.yaml";

/// The host name that the contents of its file give: one line of 1 to 63
/// ASCII letters, digits and `-`, not starting or ending with `-`,
/// optionally followed by a line feed, and `mikros` for a missing file and
/// for anything else.
pub fn host_name(contents: Option<&[u8]>) -> String {
    let valid = |text: &str| {
        (1..=63).contains(&text.len())
            && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !text.starts_with('-')
            && !text.ends_with('-')
    };
    contents
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(|text| text.strip_suffix('\n').unwrap_or(text))
        .filter(|text| valid(text))
        .unwrap_or("mikros")
        .to_owned()
}

/// The system version and the edition of the contents of the version file,
/// each none for a key that the file does not have and both for a missing or
/// invalid file.
pub fn version(contents: Option<&[u8]>) -> (Option<String>, Option<String>) {
    let Some(bytes) = contents else {
        return (None, None);
    };
    let Ok(root) = mikros_yaml::parse(bytes) else {
        return (None, None);
    };
    let Ok(map) = root.map() else {
        return (None, None);
    };
    let text = |key: &str| {
        map.get(key)
            .and_then(|node| node.string().ok())
            .map(str::to_owned)
    };
    (text("version"), text("edition"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_a_valid_host_name_with_or_without_a_line_feed() {
        assert_eq!(host_name(Some(b"laptop-2\n")), "laptop-2");
        assert_eq!(host_name(Some(b"laptop-2")), "laptop-2");
        assert_eq!(host_name(Some(&[b'a'; 63])), "a".repeat(63));
    }

    #[test]
    fn falls_back_to_mikros_for_a_missing_file_and_for_anything_else() {
        assert_eq!(host_name(None), "mikros");
        for bad in [
            &b""[..],
            b"\n",
            b"-lap",
            b"lap-",
            b"la p",
            b"lap\nmore\n",
            b"lap\n\n",
            b"l\xc3\xa4p",
            b"lap.local",
        ] {
            assert_eq!(host_name(Some(bad)), "mikros", "{bad:?}");
        }
        assert_eq!(host_name(Some(&[b'a'; 64])), "mikros");
    }

    #[test]
    fn reads_the_version_and_the_edition() {
        let text = b"version: 2026.12\nedition: desktop\n";
        assert_eq!(
            version(Some(text)),
            (Some("2026.12".into()), Some("desktop".into()))
        );
        assert_eq!(
            version(Some(b"version: 2026.12\n")),
            (Some("2026.12".into()), None)
        );
    }

    #[test]
    fn shows_nothing_for_a_missing_or_invalid_file() {
        assert_eq!(version(None), (None, None));
        assert_eq!(version(Some(b"version: [a\n")), (None, None));
        assert_eq!(version(Some(b"- a\n")), (None, None));
        assert_eq!(
            version(Some(b"version: [a, b]\nedition: x\n")),
            (None, Some("x".into()))
        );
    }
}
