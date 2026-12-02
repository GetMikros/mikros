//! The command line (MIKSPEC-0109.R12).

use std::path::PathBuf;

/// What the program is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Check,
    Rust,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub command: Command,
    pub folder: PathBuf,
    /// The folder that the generated file goes to, for the commands that
    /// write one.
    pub out: Option<PathBuf>,
    /// Whether the schema is read as a first-party one.
    pub first_party: bool,
}

/// The arguments after the name of the program. The error is what the
/// program prints.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut args = args.into_iter();
    let command = match args.next().as_deref() {
        Some("check") => Command::Check,
        Some("rust") => Command::Rust,
        Some(other) => return Err(format!("unknown command `{other}`")),
        None => return Err("no command".into()),
    };

    let mut folder = None;
    let mut out = None;
    let mut first_party = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => out = Some(args.next().ok_or("`--out` needs a folder")?.into()),
            "--first-party" => first_party = true,
            option if option.starts_with("--") => {
                return Err(format!("unknown option `{option}`"));
            }
            _ if folder.is_some() => return Err(format!("more than one folder: `{arg}`")),
            _ => folder = Some(PathBuf::from(arg)),
        }
    }

    let folder = folder.ok_or("no folder")?;
    match (command, &out) {
        (Command::Check, Some(_)) => Err("`check` writes nothing, so it takes no `--out`".into()),
        (Command::Rust, None) => Err("`rust` needs `--out`".into()),
        _ => Ok(Args {
            command,
            folder,
            out,
            first_party,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn a_command_has_a_folder_and_options() {
        let parsed = args(&["rust", "app", "--out", "gen", "--first-party"]).unwrap();
        assert_eq!(parsed.command, Command::Rust);
        assert_eq!(parsed.folder, PathBuf::from("app"));
        assert_eq!(parsed.out, Some(PathBuf::from("gen")));
        assert!(parsed.first_party);
        assert!(!args(&["check", "app"]).unwrap().first_party);
    }

    #[test]
    fn what_is_missing_or_unknown_is_refused() {
        assert!(args(&[]).is_err());
        assert!(args(&["build", "app"]).is_err());
        assert!(args(&["check"]).is_err());
        assert!(args(&["check", "a", "b"]).is_err());
        assert!(args(&["check", "a", "--fast"]).is_err());
        assert!(args(&["check", "a", "--out", "x"]).is_err());
        assert!(args(&["rust", "a"]).is_err());
        assert!(args(&["rust", "a", "--out"]).is_err());
    }
}
