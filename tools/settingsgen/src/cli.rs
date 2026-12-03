//! The command line (MIKSPEC-0109.R13).

use std::path::PathBuf;

/// What the program is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Check,
    Rust,
    C,
}

/// How the folder is laid out, and whose schema it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Form {
    /// The folder of a package: a `settings.yaml` and its `l10n/` folder,
    /// of the owner that is named.
    Package { owner: String },
    /// A folder laid out as `/system/share/settings`, with the file of
    /// each owner. The commands that write name the owner whose file they
    /// write the accessors of.
    Image { owner: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub command: Command,
    pub folder: PathBuf,
    pub form: Form,
    /// The folder that the generated file goes to, for the commands that
    /// write one.
    pub out: Option<PathBuf>,
}

/// The arguments after the name of the program. The error is what the
/// program prints.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut args = args.into_iter();
    let command = match args.next().as_deref() {
        Some("check") => Command::Check,
        Some("rust") => Command::Rust,
        Some("c") => Command::C,
        Some(other) => return Err(format!("unknown command `{other}`")),
        None => return Err("no command".into()),
    };

    let (mut folder, mut out, mut owner, mut image) = (None, None, None, false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => out = Some(args.next().ok_or("`--out` needs a folder")?.into()),
            "--owner" => owner = Some(args.next().ok_or("`--owner` needs an ID")?),
            "--image" => image = true,
            option if option.starts_with("--") => {
                return Err(format!("unknown option `{option}`"));
            }
            _ if folder.is_some() => return Err(format!("more than one folder: `{arg}`")),
            _ => folder = Some(PathBuf::from(arg)),
        }
    }

    let folder = folder.ok_or("no folder")?;
    let form = form(command, image, owner)?;
    match (command, &out) {
        (Command::Check, Some(_)) => Err("`check` writes nothing, so it takes no `--out`".into()),
        (Command::Rust | Command::C, None) => Err("a command that writes needs `--out`".into()),
        _ => Ok(Args {
            command,
            folder,
            form,
            out,
        }),
    }
}

fn form(command: Command, image: bool, owner: Option<String>) -> Result<Form, String> {
    match (image, command, owner) {
        (false, _, Some(owner)) => Ok(Form::Package { owner }),
        (false, _, None) => Err("a package needs `--owner`".into()),
        (true, Command::Check, Some(_)) => Err("`check --image` takes no `--owner`".into()),
        (true, Command::Rust | Command::C, None) => {
            Err("an image form that writes needs `--owner`".into())
        }
        (true, _, owner) => Ok(Form::Image { owner }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn a_package_has_a_folder_an_owner_and_options() {
        let parsed = args(&["rust", "app", "--owner", "app.test", "--out", "gen"]).unwrap();
        assert_eq!(parsed.command, Command::Rust);
        assert_eq!(parsed.folder, PathBuf::from("app"));
        assert_eq!(parsed.out, Some(PathBuf::from("gen")));
        let owner = "app.test".to_string();
        assert_eq!(parsed.form, Form::Package { owner });
    }

    #[test]
    fn the_image_form_names_an_owner_only_for_the_command_that_writes() {
        let check = args(&["check", "share", "--image"]).unwrap();
        assert_eq!(check.form, Form::Image { owner: None });
        let rust = args(&["rust", "share", "--image", "--owner", "a", "--out", "x"]).unwrap();
        assert_eq!(
            rust.form,
            Form::Image {
                owner: Some("a".into())
            }
        );
        assert!(args(&["check", "share", "--image", "--owner", "a"]).is_err());
        assert!(args(&["rust", "share", "--image", "--out", "x"]).is_err());
    }

    #[test]
    fn what_is_missing_or_unknown_is_refused() {
        assert!(args(&[]).is_err());
        assert!(args(&["build", "app"]).is_err());
        assert!(args(&["check"]).is_err());
        assert!(args(&["check", "app"]).is_err());
        assert!(args(&["check", "a", "b", "--owner", "x"]).is_err());
        assert!(args(&["check", "a", "--owner", "x", "--first-party"]).is_err());
        assert!(args(&["check", "a", "--owner", "x", "--out", "y"]).is_err());
        assert!(args(&["rust", "a", "--owner", "x"]).is_err());
        assert!(args(&["rust", "a", "--owner"]).is_err());
    }
}
