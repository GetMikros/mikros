//! `cargo xtask rust-package`: the files of the Rust archive of a
//! release, in `target/rust-package/rust/`. With the sysroot and the
//! toolchain archives of the same release unpacked beside it, they build
//! Rust programs for Mikros without this repository: the target
//! specification, the standard library source with the patches of
//! `user/runtime/std/patches/` and the `libc` rewrites applied, the
//! pinned nightly, and `cargo-mikros`, which runs Cargo with them.

use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(clap::Args)]
pub struct Args {}

pub fn run(_args: &Args) -> Result<()> {
    let root = crate::workspace_root();
    let library = crate::rust_std::source()?;
    let out = dir();

    if out.exists() {
        fs::remove_dir_all(&out).with_context(|| format!("removing {}", out.display()))?;
    }
    let rust = out.join("rust");
    fs::create_dir_all(&rust)?;
    crate::port::run(
        Command::new("cp")
            .arg("-r")
            .arg(&library)
            .arg(rust.join("library")),
    )
    .context("copying the standard library source")?;

    for (from, to) in [
        (crate::build::USER_TARGET, "x86_64-unknown-mikros.json"),
        ("tools/rust/cargo-mikros", "cargo-mikros"),
    ] {
        fs::copy(root.join(from), rust.join(to)).with_context(|| format!("copying {from}"))?;
    }

    let channel = channel(&root.join("rust-toolchain.toml"))?;
    fs::write(
        rust.join("rust-toolchain.toml"),
        format!("[toolchain]\nchannel = \"{channel}\"\nprofile = \"minimal\"\n"),
    )?;
    fs::write(rust.join("rust-manifest.yaml"), manifest(&root, &channel)?)?;
    println!("packed   {}", rust.display());
    Ok(())
}

/// Where the files are collected.
pub fn dir() -> PathBuf {
    crate::workspace_root().join("target/rust-package")
}

/// The toolchain channel that the file `path` pins.
fn channel(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    match parse_channel(&text) {
        Some(channel) => Ok(channel),
        None => bail!("{} has no channel", path.display()),
    }
}

fn parse_channel(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let value = line
            .strip_prefix("channel")?
            .trim_start()
            .strip_prefix('=')?;
        Some(value.trim().trim_matches('"').to_owned())
    })
}

/// What the archive was made from: the commit of this repository, the
/// nightly and the commit of its rustc, which the patched library source
/// builds with only.
fn manifest(root: &Path, channel: &str) -> Result<String> {
    let commit = output(
        Command::new("git")
            .current_dir(root)
            .args(["rev-parse", "HEAD"]),
    )?;
    let version = output(Command::new("rustc").current_dir(root).arg("-vV"))?;
    let rustc = version
        .lines()
        .find_map(|l| l.strip_prefix("commit-hash: "))
        .context("rustc -vV has no commit-hash")?;

    Ok(format!(
        "commit: {}\nnightly: {channel}\nrustc-commit: {rustc}\n",
        commit.trim()
    ))
}

fn output(command: &mut Command) -> Result<String> {
    let output = command.output().context("running a command")?;
    if !output.status.success() {
        bail!("a command failed: {:?}", command);
    }
    Ok(String::from_utf8(output.stdout)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_channel() {
        let text = "[toolchain]\nchannel = \"nightly-2026-10-30\"\nprofile = \"minimal\"\n";
        assert_eq!(parse_channel(text).as_deref(), Some("nightly-2026-10-30"));
        assert_eq!(parse_channel("[toolchain]\n"), None);
    }
}
