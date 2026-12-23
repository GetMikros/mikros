//! The schema files of a folder, and their problems (MIKSPEC-0109.R13).
//! The owner of a package is the one that the caller names; the owner of a
//! schema of the image is the name of its file.

use crate::cli::Form;
use mikros_schema::{Against, Code, Page, Parsed, Problem, Source, check_l10n, check_pages, parse};
use std::path::{Path, PathBuf};

/// The name of the file of the schema of a package.
pub const FILE: &str = "settings.yaml";
/// The file of the image that holds the pages, which is no schema.
const PAGES: &str = "pages.yaml";
/// The folder of the translations, beside the schemas.
const L10N: &str = "l10n";

/// One schema file, with what was found wrong in it.
pub struct Loaded {
    pub file: PathBuf,
    pub owner: String,
    pub parsed: Parsed,
}

/// One translation file, with what was found wrong in it.
pub struct Translation {
    pub file: PathBuf,
    pub problems: Vec<Problem>,
}

/// The files of a folder.
pub struct Folder {
    pub schemas: Vec<Loaded>,
    pub translations: Vec<Translation>,
    /// The file `pages.yaml` of an image, which is an error when it is
    /// missing (MIKSPEC-0107.R20).
    pub pages: Option<Translation>,
}

/// Reads and checks the files of `folder`. The error is a failure to read
/// them, not a problem in them.
pub fn load(folder: &Path, form: &Form) -> Result<Folder, String> {
    match form {
        Form::Package { owner } => package(folder, owner),
        Form::Image { .. } => image(folder),
    }
}

/// The schema of a package and its translations, which are checked against
/// the schema when it has no error.
fn package(folder: &Path, owner: &String) -> Result<Folder, String> {
    let schema = read(&folder.join(FILE), owner, false, None)?;
    let valid = schema.parsed.problems.iter().all(|p| p.warning);
    let against = schema.parsed.schema.as_ref().filter(|_| valid);
    let translations = translations(folder, owner, against)?;
    Ok(Folder {
        schemas: vec![schema],
        translations,
        pages: None,
    })
}

/// The schemas of the image, in the order of their file names, and the
/// translations, which hold the strings of every owner and so are only
/// checked for their form.
fn image(folder: &Path) -> Result<Folder, String> {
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

    // The pages that the `place` of a file names (MIKSPEC-0107.R20). A
    // file that is missing, or has an error, is reported by itself, so the
    // places are not checked against it as well.
    let known = match std::fs::read(folder.join(PAGES)) {
        Ok(bytes) => {
            let found = check_pages(&bytes);
            (!found.failed()).then_some(found.pages)
        }
        Err(_) => None,
    };

    let mut schemas = Vec::new();
    for path in files {
        let owner = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        schemas.push(read(&path, &owner.to_string(), true, known.as_deref())?);
    }
    Ok(Folder {
        schemas,
        translations: translations(folder, "", None)?,
        pages: pages(folder)?,
    })
}

/// What is wrong with the file `pages.yaml` of `folder`, which is the one
/// error `file_missing` when it has none.
fn pages(folder: &Path) -> Result<Option<Translation>, String> {
    let file = folder.join(PAGES);
    if !file.is_file() {
        let missing = Problem {
            code: Code::FileMissing,
            line: 0,
            key: None,
            warning: false,
        };
        return Ok(Some(Translation {
            problems: vec![missing],
            file,
        }));
    }
    let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(Some(Translation {
        problems: check_pages(&bytes).problems,
        file,
    }))
}

/// The files `l10n/<tag>.yaml` of `folder`, in the order of their names,
/// checked against `schema` when there is one.
fn translations(
    folder: &Path,
    owner: &str,
    schema: Option<&mikros_schema::Schema>,
) -> Result<Vec<Translation>, String> {
    let dir = folder.join(L10N);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let fail = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(fail)? {
        let path = entry.map_err(fail)?.path();
        if path.extension().is_some_and(|e| e == "yaml") && path.is_file() {
            files.push(path);
        }
    }
    files.sort();

    let mut found = Vec::new();
    for file in files {
        let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let against = schema.map(|schema| Against {
            schema,
            first_party: false,
        });
        found.push(Translation {
            problems: check_l10n(&bytes, owner, against),
            file,
        });
    }
    Ok(found)
}

fn read(
    path: &Path,
    owner: &String,
    first_party: bool,
    pages: Option<&[Page]>,
) -> Result<Loaded, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let source = Source {
        owner,
        first_party,
        registered_version: None,
        pages,
    };
    Ok(Loaded {
        file: path.to_path_buf(),
        owner: owner.clone(),
        parsed: parse(&bytes, &source),
    })
}
