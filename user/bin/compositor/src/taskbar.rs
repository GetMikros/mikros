//! The form of the taskbar that the user chose with the key `taskbar_form` of
//! their `shell.yaml` (MIKSPEC-0075.R42): `auto`, which is the default, or
//! `filled`.

/// The user's file, below the home folder (MIKSPEC-0075.R19).
pub const USER: &str = "apps/system.compositor/data/shell.yaml";

/// The form that the file says, 1 for `auto` and 2 for `filled`, or none when
/// it does not say; or why the file cannot be read. The other keys of the
/// file belong to others and are not looked at.
pub fn form(text: &[u8]) -> Result<Option<u32>, String> {
    let lines = text.split(|&b| b == b'\n');
    if lines
        .map(|l| l.trim_ascii())
        .all(|l| l.is_empty() || l.starts_with(b"#"))
    {
        return Ok(None);
    }

    let at =
        |line: usize, column: usize, what: &str| format!("line {line}, column {column}: {what}");
    let root =
        mikros_yaml::parse(text).map_err(|e| at(e.line, e.column, &format!("{:?}", e.kind)))?;
    let map = root.map().map_err(|e| at(e.line, e.column, "not a map"))?;
    let Some(node) = map.get("taskbar_form") else {
        return Ok(None);
    };

    match node.string() {
        Ok("auto") => Ok(Some(1)),
        Ok("filled") => Ok(Some(2)),
        Ok(_) => Err(at(
            node.line,
            node.column,
            "taskbar_form is neither auto nor filled",
        )),
        Err(e) => Err(at(e.line, e.column, "taskbar_form is not text")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_auto_and_filled() {
        assert_eq!(form(b"taskbar_form: filled\n"), Ok(Some(2)));
        assert_eq!(form(b"taskbar_form: auto\n"), Ok(Some(1)));
        assert_eq!(
            form(b"shell: system.mikros.shell\ntaskbar_form: filled\n"),
            Ok(Some(2))
        );
    }

    #[test]
    fn says_nothing_without_the_key() {
        assert_eq!(form(b""), Ok(None));
        assert_eq!(form(b"# nothing\n"), Ok(None));
        assert_eq!(form(b"shell: system.mikros.shell\n"), Ok(None));
    }

    #[test]
    fn refuses_other_values() {
        assert!(
            form(b"taskbar_form: wide\n")
                .unwrap_err()
                .contains("neither")
        );
        assert!(form(b"taskbar_form: [a]\n").is_err());
    }
}
