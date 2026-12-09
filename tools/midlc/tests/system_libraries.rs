//! The system libraries in `midl/` at the repository root compile.

use std::fs;
use std::path::Path;

#[test]
fn system_libraries_compile() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../midl");
    let mut sources = Vec::new();

    for library in fs::read_dir(&root).unwrap() {
        for file in fs::read_dir(library.unwrap().path()).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|e| e == "midl") {
                let text = fs::read_to_string(&path).unwrap();
                sources.push((path.display().to_string(), text));
            }
        }
    }
    sources.sort();

    let sources: Vec<_> = sources
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let model = midlc::compile(&sources, None).unwrap_or_else(|e| panic!("{e}"));
    let names: Vec<_> = model.libraries.iter().map(|l| l.name.as_str()).collect();

    for name in [
        "mikros.base",
        "mikros.fs",
        "mikros.service",
        "mikros.process",
    ] {
        assert!(names.contains(&name), "{name} is missing from {names:?}");
    }
}

/// The definitions in `midl-next/` replace the files of `midl/` of the
/// same path, and the files listed in `midl-next/remove.txt` (one path
/// below `midl/` per line) go; the result compiles as one.
#[test]
fn staged_libraries_compile() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let next = repository.join("midl-next");
    if !next.is_dir() {
        return;
    }

    let removed: Vec<String> = fs::read_to_string(next.join("remove.txt"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect();
    let mut files = std::collections::BTreeMap::new();

    for (folder, is_next) in [("midl", false), ("midl-next", true)] {
        let root = repository.join(folder);
        for library in fs::read_dir(&root).unwrap() {
            let library = library.unwrap().path();
            if !library.is_dir() {
                continue;
            }
            for file in fs::read_dir(&library).unwrap() {
                let path = file.unwrap().path();
                if path.extension().is_none_or(|e| e != "midl") {
                    continue;
                }
                let relative = path.strip_prefix(&root).unwrap().display().to_string();
                if !is_next && removed.contains(&relative) {
                    continue;
                }
                files.insert(relative, path);
            }
        }
    }

    for name in &removed {
        assert!(
            repository.join("midl").join(name).is_file(),
            "remove.txt names {name}, which is not in midl/"
        );
    }

    let sources: Vec<(String, String)> = files
        .into_values()
        .map(|p| (p.display().to_string(), fs::read_to_string(&p).unwrap()))
        .collect();
    let sources: Vec<_> = sources
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    midlc::compile(&sources, None).unwrap_or_else(|e| panic!("{e}"));
}
