//! The program that turns the `settings.yaml` of an app into the typed
//! accessors that its code uses (MIKSPEC-0109.R8, MIKSPEC-0109.R12).
//!
//! It exits with 0 when the files hold no error, with 1 when they do, and
//! with 2 when it could not do what it was asked.

mod accessor;
mod cli;
mod folder;
mod literal;
mod names;
mod rust;

use accessor::NameProblem;
use cli::{Args, Command};
use mikros_schema::{Problem, Schema};
use std::path::Path;
use std::process::ExitCode;

/// The name of the generated Rust file.
const RUST_FILE: &str = "settings_accessors.rs";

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
    let loaded = folder::load(&args.folder, args.first_party)?;
    let file = args.folder.join(folder::FILE);
    let problems = &loaded.parsed.problems;
    problems
        .iter()
        .for_each(|p| eprintln!("{}", describe(&file, p)));

    let Some(schema) = loaded.parsed.schema.as_ref() else {
        return Ok(ExitCode::from(1));
    };
    if problems.iter().any(|p| !p.warning) {
        return Ok(ExitCode::from(1));
    }
    match args.command {
        Command::Check => Ok(ExitCode::SUCCESS),
        Command::Rust => generate(&args, schema),
    }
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

fn generate(args: &Args, schema: &Schema) -> Result<ExitCode, String> {
    let list = match accessor::accessors(schema) {
        Ok(list) => list,
        Err(found) => {
            found
                .iter()
                .for_each(|p| eprintln!("settingsgen: {}", name_line(p)));
            return Ok(ExitCode::from(1));
        }
    };
    let out = args.out.as_deref().ok_or("`rust` needs `--out`")?;
    write(&out.join(RUST_FILE), &rust::generate(&list))?;
    Ok(ExitCode::SUCCESS)
}

/// The code of a problem with names, the keys and the name.
fn name_line(problem: &NameProblem) -> String {
    let keys = problem.keys.join(", ");
    format!("{} {keys} {}", problem.code, problem.name)
        .trim_end()
        .to_string()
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
