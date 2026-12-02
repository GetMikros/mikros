//! The schema files of a folder, and their problems (MIKSPEC-0109.R13).
//! The owner of a package is the one that the caller names; the owner of a
//! schema of the image is the name of its file.

use crate::cli::Form;
use mikros_schema::{Parsed, Source, parse};
use std::path::{Path, PathBuf};

/// The name of the file of the schema of a package.
pub const FILE: &str = "settings.yaml";
/// The file of the image that holds the pages, which is no schema.
const PAGES: &str = "pages.yaml";

/// One schema file, with what was found wrong in it.
pub struct Loaded {
    pub file: PathBuf,
    pub owner: String,
    pub parsed: Parsed,
}

/// Reads and checks the schema files of `folder`. The error is a failure to
/// read them, not a problem in them.
pub fn load(folder: &Path, form: &Form) -> Result<Vec<Loaded>, String> {
    match form {
        Form::Package { owner } => Ok(vec![read(&folder.join(FILE), owner, false)?]),
        Form::Image { .. } => image(folder),
    }
}

/// The schemas of the image, in the order of their file names.
fn image(folder: &Path) -> Result<Vec<Loaded>, String> {
    let fail = |e: std::io::Error| format!("{}: {e}", folder.display());
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(fail)? {
        let path = entry.map_err(fail)?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if name != PAGES && name.ends_with(".yaml") && path.is_file() {
            files.push(path);
        }
    }
    files.sort();

    let mut loaded = Vec::new();
    for path in files {
        let owner = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        loaded.push(read(&path, &owner.to_string(), true)?);
    }
    Ok(loaded)
}

fn read(path: &Path, owner: &String, first_party: bool) -> Result<Loaded, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let source = Source {
        owner,
        first_party,
        registered_version: None,
    };
    Ok(Loaded {
        file: path.to_path_buf(),
        owner: owner.clone(),
        parsed: parse(&bytes, &source),
    })
}
