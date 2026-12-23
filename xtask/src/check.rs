//! `cargo xtask check`: formatting, lints, the length of blocks of code and
//! the commit rules.

use anyhow::{Context, Result, bail};
use std::io::Write;
use std::process::Command;

/// Commits may change at most this many lines (checked with `--agent`).
const MAX_LINES: u64 = 1400;
/// Commits should change at most this many lines (checked with `--agent`).
const SOFT_MAX_LINES: u64 = 1000;

#[derive(clap::Args)]
pub struct Args {
    /// The branch the commits to check are based on.
    #[arg(long, default_value = "origin/main")]
    pub base: String,
    /// Also check that the last commit since the base branch has the
    /// `Tested` trailer, as continuous integration does.
    #[arg(long)]
    pub ci: bool,
    /// Also check the size of each commit. The limit is for AI agents; people
    /// do not need to follow it, and continuous integration does not check it.
    #[arg(long)]
    pub agent: bool,
}

pub(crate) fn cargo() -> Command {
    let mut command = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned()));
    command.current_dir(crate::workspace_root());
    command
}

/// Cargo in the user workspace.
fn user_cargo() -> Command {
    let mut command = cargo();
    command.current_dir(crate::workspace_root().join("user"));
    command
}

/// The packages of the user workspace, with the paths of their manifests.
fn user_manifests() -> Result<Vec<(String, std::path::PathBuf)>> {
    let output = user_cargo()
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()
        .context("failed to run cargo metadata")?;
    if !output.status.success() {
        bail!("cargo metadata failed in the user workspace");
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)?;

    let mut found = Vec::new();
    for package in metadata["packages"].as_array().context("no packages")? {
        let name = package["name"].as_str().unwrap_or("?").to_owned();
        let manifest = package["manifest_path"]
            .as_str()
            .context("no manifest path")?;
        found.push((name, manifest.into()));
    }
    Ok(found)
}

/// The members of the user workspace whose sources have tests but which
/// are not among its default members, so that `cargo test` in the
/// workspace would leave their tests out.
fn untested_members() -> Result<Vec<String>> {
    let output = user_cargo()
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()
        .context("failed to run cargo metadata")?;

    if !output.status.success() {
        bail!("cargo metadata failed in the user workspace");
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let default = metadata["workspace_default_members"]
        .as_array()
        .context("no default members")?;
    let mut problems = Vec::new();

    for package in metadata["packages"].as_array().context("no packages")? {
        if default.contains(&package["id"]) {
            continue;
        }
        let manifest = package["manifest_path"]
            .as_str()
            .context("no manifest path")?;
        let dir = std::path::Path::new(manifest)
            .parent()
            .context("no directory")?;

        if has_tests(&dir.join("src"))? {
            let name = package["name"].as_str().unwrap_or("?");
            problems.push(format!(
                "{name} has tests but is not a default member of the user workspace"
            ));
        }
    }
    Ok(problems)
}

/// Whether a Rust file under `dir` has a `#[test]`.
fn has_tests(dir: &std::path::Path) -> Result<bool> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(false);
    };

    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            if has_tests(&path)? {
                return Ok(true);
            }
        } else if path.extension().is_some_and(|e| e == "rs")
            && std::fs::read_to_string(&path)?.contains("#[test]")
        {
            return Ok(true);
        }
    }

    Ok(false)
}

/// Runs `command` and returns whether it succeeded.
fn passes(mut command: Command) -> Result<bool> {
    Ok(command.status().context("failed to run cargo")?.success())
}

/// Runs git with `args` in the workspace and returns its output.
fn git(args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .current_dir(crate::workspace_root())
        .args(args)
        .output()
        .context("failed to run git")?;

    if !output.status.success() {
        bail!(
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?)
}

/// Runs git with `args` in the workspace, giving it `input` on its standard
/// input, and returns its output.
fn git_with_input(args: &[&str], input: &str) -> Result<String> {
    let mut child = Command::new("git")
        .current_dir(crate::workspace_root())
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .context("failed to run git")?;

    child
        .stdin
        .take()
        .context("git has no standard input")?
        .write_all(input.as_bytes())?;
    let output = child.wait_with_output().context("failed to run git")?;
    if !output.status.success() {
        bail!("`git {}` failed", args.join(" "));
    }
    Ok(String::from_utf8(output.stdout)?)
}

/// The trailers of the message of `commit` as `git interpret-trailers
/// --parse` reads them, as pairs of key and value, in order.
fn commit_trailers(commit: &str) -> Result<Vec<(String, String)>> {
    let message = git(&["log", "-1", "--format=%B", commit])?;
    let parsed = git_with_input(&["interpret-trailers", "--parse", "--unfold"], &message)?;

    Ok(parsed
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        .collect())
}

/// The values of the trailers of `key`, which must match it exactly.
fn values_of<'a>(trailers: &'a [(String, String)], key: &str) -> Vec<&'a str> {
    trailers
        .iter()
        .filter(|(k, _)| k == key)
        .map(|(_, value)| value.as_str())
        .collect()
}

/// Whether `date` is a calendar date written `YYYY-MM-DD`.
fn is_date(date: &str) -> bool {
    let parts: Vec<&str> = date.split('-').collect();
    let [year, month, day] = parts[..] else {
        return false;
    };
    let digits = |s: &str, len: usize| s.len() == len && s.bytes().all(|b| b.is_ascii_digit());
    if !(digits(year, 4) && digits(month, 2) && digits(day, 2)) {
        return false;
    }

    let (year, month, day): (u32, u32, u32) = (
        year.parse().unwrap_or(0),
        month.parse().unwrap_or(0),
        day.parse().unwrap_or(0),
    );
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}

/// Checks the `Reviewed-on` trailers of a commit that changes only files
/// under `reviews/`.
fn check_review(values: &[&str]) -> Result<(), String> {
    match values {
        [] => Err("has no Reviewed-on: trailer".to_owned()),
        [date] if is_date(date) => Ok(()),
        [date] => Err(format!(
            "has `{date}` in its Reviewed-on: trailer, not YYYY-MM-DD"
        )),
        _ => Err("has more than one Reviewed-on: trailer".to_owned()),
    }
}

/// Whether a commit that changes `paths` changes only files under
/// `reviews/`.
fn reviews_only(paths: &[&str]) -> bool {
    !paths.is_empty() && paths.iter().all(|p| p.starts_with("reviews/"))
}

/// The value of the `Tested` trailer, which the last commit of a range
/// carries once the whole of `cargo xtask test`, with its QEMU runs, passed
/// on its tree.
const TESTED: &str = "cargo xtask test";

/// Whether a commit that changes `paths` makes its range need the `Tested`
/// trailer on its last commit: every commit does unless it changes only
/// Markdown files.
fn needs_tested(paths: &[&str]) -> bool {
    paths.iter().any(|path| !path.ends_with(".md"))
}

/// Checks the values of a commit's `Tested` trailers.
fn check_tested(values: &[&str]) -> Result<(), String> {
    if values.iter().any(|value| value.trim() == TESTED) {
        Ok(())
    } else if values.is_empty() {
        Err(format!("has no `Tested: {TESTED}` trailer"))
    } else {
        Err(format!("has a Tested: trailer other than `{TESTED}`"))
    }
}

/// Whether a path holds a lock file, which does not count towards the size
/// of a commit.
fn is_lock_file(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.ends_with(".lock"))
}

/// The lines changed by a commit, from `git show --numstat` output, leaving
/// out lock files and the paths for which `generated` is true. Binary files
/// count as no lines.
fn changed_lines(numstat: &str, generated: &dyn Fn(&str) -> bool) -> u64 {
    numstat
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');

            let added = fields.next()?.parse::<u64>().ok()?;
            let deleted = fields.next()?.parse::<u64>().ok()?;
            let path = fields.next()?;
            (!is_lock_file(path) && !generated(path)).then_some(added + deleted)
        })
        .sum()
}

/// The paths of a commit marked as generated with the `linguist-generated`
/// attribute.
fn generated_paths(commit: &str) -> Result<Vec<String>> {
    let paths = git(&["diff-tree", "--no-commit-id", "-r", "--name-only", commit])?;
    if paths.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["check-attr", "linguist-generated", "--"];
    args.extend(paths.lines());
    let attrs = git(&args)?;

    Ok(attrs
        .lines()
        .filter_map(|line| line.strip_suffix(": linguist-generated: set"))
        .chain(
            attrs
                .lines()
                .filter_map(|l| l.strip_suffix(": linguist-generated: true")),
        )
        .map(str::to_owned)
        .collect())
}

/// Checks the commits since `base`, returning a description of each problem:
/// the `Reviewed-on` trailer of a commit that changes only reviews, with
/// `agent` each commit's size, and, with `ci`, the `Tested` trailer of the
/// last commit, unless every commit of the range changes only Markdown files.
fn check_commits(base: &str, ci: bool, agent: bool) -> Result<Vec<String>> {
    let range = format!("{base}..HEAD");
    let commits = git(&["rev-list", "--no-merges", "--reverse", &range])?;

    let mut problems = Vec::new();
    let mut range_needs_tested = false;
    for commit in commits.lines() {
        let subject = git(&["log", "-1", "--format=%h %s", commit])?;
        let subject = subject.trim();
        let paths = git(&["diff-tree", "--no-commit-id", "-r", "--name-only", commit])?;

        let changed: Vec<&str> = paths.lines().collect();
        if reviews_only(&changed) {
            let trailers = commit_trailers(commit)?;
            if let Err(problem) = check_review(&values_of(&trailers, "Reviewed-on")) {
                problems.push(format!("{subject}: {problem}"));
            }
        }

        range_needs_tested |= needs_tested(&changed);

        if !agent {
            continue;
        }
        let generated = generated_paths(commit)?;
        let numstat = git(&["show", "--numstat", "--format=", commit])?;
        let lines = changed_lines(&numstat, &|path| generated.iter().any(|g| g == path));
        if lines > MAX_LINES {
            problems.push(format!(
                "{subject}: changes {lines} lines, more than {MAX_LINES}"
            ));
        } else if lines > SOFT_MAX_LINES {
            println!("warning  {subject}: changes {lines} lines, more than {SOFT_MAX_LINES}");
        }
    }

    if let Some(last) = commits.lines().last()
        && range_needs_tested
        && ci
    {
        let subject = git(&["log", "-1", "--format=%h %s", last])?;
        let tested = git(&[
            "log",
            "-1",
            "--format=%(trailers:key=Tested,valueonly,unfold)",
            last,
        ])?;

        let values: Vec<&str> = tested.lines().filter(|l| !l.trim().is_empty()).collect();
        if let Err(problem) = check_tested(&values) {
            problems.push(format!("{}: {problem}", subject.trim()));
        }
    }
    Ok(problems)
}

pub fn run(args: &Args) -> Result<()> {
    let mut problems = Vec::new();

    if let Err(problem) = crate::apps::check_all() {
        problems.push(format!("{problem:#}"));
    }

    // Crates from git repositories are pinned by commit (MIKSPEC-0062.R21).
    match user_manifests()
        .and_then(|m| crate::git_deps::check(&crate::workspace_root().join("user"), &m))
    {
        Ok(found) => problems.extend(found),
        Err(problem) => problems.push(format!("{problem:#}")),
    }

    // The settings schemas of the packages are valid (MIKSPEC-0109.R12).
    match user_manifests().and_then(|m| crate::settings::problems(&m)) {
        Ok(found) => problems.extend(found),
        Err(problem) => problems.push(format!("{problem:#}")),
    }

    let mut fmt = cargo();
    fmt.args(["fmt", "--all", "--check"]);
    if !passes(fmt)? {
        problems.push("the code is not formatted with rustfmt".to_owned());
    }

    // A module with a folder of its own must be `mod.rs` in that folder,
    // never a file of the same name beside it.
    const MODULE_LAYOUT: [&str; 2] = ["-D", "clippy::self_named_module_files"];

    // The UEFI code of the boot manager and the bootloader is only compiled
    // for the UEFI target, and the kernel's for its own target.
    #[rustfmt::skip]
    let clippy_runs: [&[&str]; 3] = [
        &["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"],

        &[
            "clippy", "--package", "bootmenu", "--package", "mikrosboot",
            "--target", "x86_64-unknown-uefi", "--", "-D", "warnings",
        ],

        &[
            "clippy", "--package", "kernel-x86_64",
            "--target", crate::build::KERNEL_TARGET, "--", "-D", "warnings",
        ],
    ];

    for clippy_args in clippy_runs {
        let mut clippy = cargo();
        clippy.args(clippy_args).args(MODULE_LAYOUT);
        if !passes(clippy)? {
            problems.push(format!(
                "`cargo {}` reported warnings",
                clippy_args.join(" ")
            ));
        }
    }

    let mut fmt = user_cargo();
    fmt.args(["fmt", "--all", "--check"]);
    if !passes(fmt)? {
        problems.push("the user workspace is not formatted with rustfmt".to_owned());
    }

    // The user workspace's packages with tests that run on the host, its
    // default members, are checked on the host with their tests. The
    // compositor's build script reads the protocol files.
    crate::wayland::protocols()?;
    let mut clippy = user_cargo();
    clippy
        .args(["clippy", "--all-targets", "--", "-D", "warnings"])
        .args(MODULE_LAYOUT);

    if !passes(clippy)? {
        problems.push(
            "`cargo clippy --all-targets` in the user workspace reported warnings".to_owned(),
        );
    }
    problems.extend(untested_members()?);

    // User programs are only compiled for the user target, those with std
    // and the libraries that need it apart from those without. The test
    // init has code that only fuzz builds compile.
    let mut with_std: Vec<String> = crate::components::programs()?
        .into_iter()
        .filter(|(_, runtime)| *runtime == crate::components::Runtime::Std)
        .map(|(name, _)| name)
        .collect();

    with_std.extend(crate::components::std_libraries()?);
    let target = crate::workspace_root().join(crate::build::USER_TARGET);
    let target = target.to_str().context("the workspace path is not UTF-8")?;
    let mut without_std = vec!["clippy", "--workspace"];
    for name in &with_std {
        without_std.extend(["--exclude", name.as_str()]);
    }
    without_std.extend(["--target", target]);

    let user_clippy_runs: [&[&str]; 2] = [
        &without_std,
        &[
            "clippy",
            "--package",
            "test-init",
            "--features",
            "fuzz",
            "--target",
            target,
        ],
    ];

    for clippy_args in user_clippy_runs {
        let mut clippy = user_cargo();
        crate::build::without_std(&mut clippy)
            .args(clippy_args)
            .args(["--", "-D", "warnings"])
            .args(MODULE_LAYOUT);

        if !passes(clippy)? {
            problems.push(format!(
                "`cargo {}` in the user workspace reported warnings",
                clippy_args.join(" ")
            ));
        }
    }

    let mut clippy = crate::rust_std::clippy()?;
    for name in &with_std {
        clippy.args(["--package", name]);
    }
    clippy.args(["--", "-D", "warnings"]).args(MODULE_LAYOUT);
    if !passes(clippy)? {
        problems.push("`cargo clippy` of the programs with std reported warnings".to_owned());
    }

    // Every method of every protocol has an access policy
    // (MIKSPEC-0023.R47).
    problems.extend(crate::policy::problems()?);

    // No block of code is longer than 24 lines (MIKSPEC-0023.R65).
    problems.extend(crate::blocks::problems()?);

    problems.extend(check_commits(&args.base, args.ci, args.agent)?);

    if problems.is_empty() {
        println!("ok       all checks passed");
        return Ok(());
    }
    for problem in &problems {
        println!("failed   {problem}");
    }
    bail!("{} check(s) failed", problems.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_of_reviews_alone_has_a_review_date() {
        assert!(reviews_only(&["reviews/a.md", "reviews/x/b.md"]));
        assert!(!reviews_only(&["reviews/a.md", "README.md"]));
        assert!(!reviews_only(&[]));

        assert_eq!(check_review(&["2026-12-07"]), Ok(()));
        assert_eq!(check_review(&["2024-02-29"]), Ok(()));
        assert!(check_review(&[]).unwrap_err().contains("no Reviewed-on"));
        assert!(check_review(&["2026-12-07", "2026-12-08"]).is_err());

        for bad in [
            "2026-12-7",
            "26-12-07",
            "2026/12/07",
            "2026-13-01",
            "2026-00-10",
            "2026-02-29",
            "2026-04-31",
            "2026-12-00",
            "yesterday",
            "",
        ] {
            assert!(check_review(&[bad]).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_the_trailers_by_exact_key() {
        let trailers = [
            ("Tested".to_owned(), "cargo xtask test".to_owned()),
            ("Tested-by".to_owned(), "someone".to_owned()),
            ("tested".to_owned(), "other".to_owned()),
        ];
        assert_eq!(values_of(&trailers, "Tested"), ["cargo xtask test"]);
        assert_eq!(values_of(&trailers, "Tested-by").len(), 1);
    }

    #[test]
    fn needs_the_tested_trailer_unless_only_markdown_changes() {
        assert!(!needs_tested(&["README.md", "docs/build.md"]));
        assert!(!needs_tested(&[]));
        assert!(needs_tested(&["README.md", "xtask/src/check.rs"]));
        assert!(needs_tested(&[".github/workflows/ci.yml"]));
    }

    #[test]
    fn checks_tested_trailer_values() {
        assert_eq!(check_tested(&["cargo xtask test"]), Ok(()));
        assert_eq!(check_tested(&[" cargo xtask test "]), Ok(()));
        assert!(check_tested(&[]).unwrap_err().contains("no `Tested"));
        assert!(check_tested(&["cargo xtask test --host"]).is_err());
        assert!(check_tested(&["yes"]).is_err());
    }

    #[test]
    fn counts_lines_without_lock_binary_and_generated_files() {
        let numstat =
            "10\t5\tsrc/a.rs\n300\t200\tCargo.lock\n-\t-\tfonts/x.ttf\n7\t0\tgen/out.rs\n";
        assert_eq!(changed_lines(numstat, &|p| p == "gen/out.rs"), 15);
        assert_eq!(changed_lines(numstat, &|_| false), 22);
    }
}
