//! The files of a folder that holds a `settings.yaml`, and their problems
//! (MIKSPEC-0109.R12). The owner is read from the file itself, since the
//! program is not told it, so that the file is not compared with another
//! owner.

use mikros_schema::{Parsed, Source, parse};
use mikros_yaml::Map;
use std::path::Path;

/// The name of the file of the schema.
pub const FILE: &str = "settings.yaml";

/// The schema of a folder, with what was found wrong in it.
pub struct Loaded {
    pub parsed: Parsed,
}

/// Reads and checks the schema of `folder`. The error is a failure to read
/// it, not a problem in it.
pub fn load(folder: &Path, first_party: bool) -> Result<Loaded, String> {
    let path = folder.join(FILE);
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let owner = owner(&bytes);
    let source = Source {
        owner: &owner,
        first_party,
        registered_version: None,
    };
    Ok(Loaded {
        parsed: parse(&bytes, &source),
    })
}

/// The owner that the file names, or none that the checks accept when it
/// names none, so that they report it.
fn owner(bytes: &[u8]) -> String {
    let name = || {
        let root = mikros_yaml::parse(bytes).ok()?;
        let map: Map = root.map().ok()?;
        Some(map.get("owner")?.string().ok()?.to_string())
    };
    name().unwrap_or_default()
}
