//! The program that turns the `settings.yaml` of an app into the typed
//! accessors that its code uses (MIKSPEC-0109.R13, MIKSPEC-0109.R14).
//!
//! It exits with 0 when the files hold no error, with 1 when they do, and
//! with 2 when it could not do what it was asked.

mod accessor;
mod c;
mod cli;
mod folder;
mod literal;
mod names;
mod rust;

use accessor::{Accessor, NameProblem};
use cli::{Args, Command, Form};
use folder::{Loaded, Translation};
use mikros_schema::Problem;
use std::path::Path;
use std::process::ExitCode;

/// The name of the generated Rust file.
const RUST_FILE: &str = "settings_accessors.rs";
/// The name of the generated C file.
const C_FILE: &str = "settings_accessors.h";

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("settingsgen: {message}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<ExitCode, String> {
    let args = cli::parse(std::env::args().skip(1))?;
    let folder = folder::load(&args.folder, &args.form)?;
    let mut failed = false;
    for one in &folder.schemas {
        failed |= !report(one);
    }
    for one in &folder.translations {
        failed |= !report_translation(one);
    }
    if let Some(pages) = &folder.pages {
        failed |= !report_translation(pages);
    }
    if failed {
        return Ok(ExitCode::from(1));
    }
    match args.command {
        Command::Check => Ok(ExitCode::SUCCESS),
        Command::Rust | Command::C => generate(&args, &folder.schemas),
    }
}

/// Prints the problems of a translation file. Whether it is without an
/// error.
fn report_translation(one: &Translation) -> bool {
    for problem in &one.problems {
        eprintln!("{}", describe(&one.file, problem));
    }
    one.problems.iter().all(|p| p.warning)
}

/// Prints the problems of a file, and the problems of its names when the
/// file has no error. Whether the file is without an error.
fn report(one: &Loaded) -> bool {
    let file = one.file.display();
    for problem in &one.parsed.problems {
        eprintln!("{}", describe(&one.file, problem));
    }
    let mut valid = !one.parsed.problems.iter().any(|p| !p.warning);
    if valid
        && let Some(schema) = &one.parsed.schema
        && let Err(found) = accessor::accessors(schema)
    {
        let lines = found.iter().map(name_line);
        lines.for_each(|line| eprintln!("{file}: error: {line}"));
        valid = false;
    }
    valid && one.parsed.schema.is_some()
}

/// One line for a problem: the file, the line, whether it is an error, its
/// code and the key.
fn describe(file: &Path, problem: &Problem) -> String {
    let kind = if problem.warning { "warning" } else { "error" };
    let key = problem.key.as_deref().unwrap_or("");
    let (code, line) = (problem.code.name(), problem.line);
    format!("{}:{line}: {kind}: {code} {key}", file.display())
        .trim_end()
        .to_string()
}

/// The code of a problem with names, the keys and the name.
fn name_line(problem: &NameProblem) -> String {
    let keys = problem.keys.join(", ");
    format!("{} {keys} {}", problem.code, problem.name)
        .trim_end()
        .to_string()
}

fn generate(args: &Args, loaded: &[Loaded]) -> Result<ExitCode, String> {
    let wanted = match &args.form {
        Form::Package { owner } => owner,
        Form::Image { owner } => owner.as_ref().ok_or("`--image` needs `--owner`")?,
    };

    let one = loaded
        .iter()
        .find(|one| &one.owner == wanted)
        .ok_or_else(|| format!("no schema of the owner `{wanted}`"))?;

    let schema = one
        .parsed
        .schema
        .as_ref()
        .ok_or("the schema was not read")?;

    let list: Vec<Accessor> = accessor::accessors(schema).map_err(|_| "names")?;
    let out = args
        .out
        .as_deref()
        .ok_or("a command that writes needs `--out`")?;

    let (file, text) = match args.command {
        Command::C => (C_FILE, c::generate(&list)),
        _ => (RUST_FILE, rust::generate(&list)),
    };
    write(&out.join(file), &text)?;
    Ok(ExitCode::SUCCESS)
}

/// Writes `text` to `path`, in a folder that it creates, and leaves a file
/// that already holds it alone.
fn write(path: &Path, text: &str) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if std::fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(fail)?;
    }
    std::fs::write(path, text).map_err(fail)
}
