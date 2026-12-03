//! The Rust standard library for Mikros: the toolchain's `library/`
//! source with the Mikros patches in `user/runtime/std/patches/`, and the
//! programs of the `user` workspace that use it, built against it in
//! `user/target/std`.
//!
//! Cargo builds the standard library from source (`-Zbuild-std`) out
//! of the copy in `target/rust-std/library`. In that copy, the vendored
//! `libc` crate takes `mikros` for Linux with musl, whose C library and
//! headers Mikros has, and the workspace takes `libc` from there.

use crate::build::Kind;
use anyhow::{Context, Result, bail};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// The file in the copy that records the toolchain and patches it was
/// made from.
const STAMP: &str = ".mikros-patches";

fn dir() -> PathBuf {
    crate::workspace_root().join("target/rust-std")
}

/// The toolchain's standard library source.
fn toolchain_library() -> Result<PathBuf> {
    let output = Command::new("rustc")
        .current_dir(crate::workspace_root())
        .args(["--print", "sysroot"])
        .output()
        .context("running rustc")?;

    if !output.status.success() {
        bail!("rustc --print sysroot failed");
    }
    let sysroot = String::from_utf8(output.stdout)?;
    let library = Path::new(sysroot.trim()).join("lib/rustlib/src/rust/library");
    if !library.is_dir() {
        bail!("{} is missing: install rust-src", library.display());
    }
    Ok(library)
}

/// The patched copy of the standard library source, made again from
/// the toolchain's whenever the toolchain, the patches or the rewrites
/// of the libc crate changed. Cargo does not see changes in it, so the
/// target directory of everything built with it, the user workspace's
/// programs with std, is removed then as well.
pub fn source() -> Result<PathBuf> {
    let root = crate::workspace_root();
    let toolchain = toolchain_library()?;

    let patches = crate::port::patches(&root.join("user/runtime/std/patches"))?;
    // The rewrites of the libc crate count too, as patches do.
    let stamp = format!(
        "{}\n{}\n{:?}\n",
        toolchain.display(),
        crate::port::stamp(&patches)?,
        (LIBC_CFGS, LIBC_BUILD, LIBC_STAT)
    );

    let library = dir().join("library");
    if fs::read_to_string(dir().join(STAMP)).ok().as_deref() == Some(stamp.as_str()) {
        return Ok(library);
    }
    for stale in [dir(), target_dir()] {
        if stale.exists() {
            fs::remove_dir_all(&stale).with_context(|| format!("removing {}", stale.display()))?;
        }
    }

    fs::create_dir_all(dir())?;
    println!("copying  {}", toolchain.display());
    crate::port::run(Command::new("cp").arg("-r").arg(&toolchain).arg(&library))
        .context("copying the standard library source")?;
    let libc = vendored_libc(&library)?;

    port_libc(&libc)?;
    let manifest = library.join("Cargo.toml");
    let text = fs::read_to_string(&manifest)?;
    let anchor = "windows-sys = { path = 'windows-sys' }\n";
    if !text.contains(anchor) {
        bail!(
            "{} has no windows-sys patch to add libc after",
            manifest.display()
        );
    }

    let libc_path = libc.strip_prefix(&library)?.display().to_string();
    let text = text.replacen(
        anchor,
        &format!("{anchor}libc = {{ path = '{libc_path}' }}\n"),
        1,
    );

    fs::write(&manifest, text)?;
    for patch in &patches {
        crate::port::run(
            Command::new("patch")
                .args(["-p1", "-s", "-d"])
                .arg(&library)
                .arg("-i")
                .arg(patch),
        )
        .with_context(|| format!("applying {}", patch.display()))?;
    }

    fs::write(dir().join(STAMP), stamp)?;
    Ok(library)
}

/// The `libc` crate in `library/vendor`.
fn vendored_libc(library: &Path) -> Result<PathBuf> {
    let vendor = library.join("vendor");
    let mut found = Vec::new();

    for entry in fs::read_dir(&vendor).with_context(|| format!("reading {}", vendor.display()))? {
        let path = entry?.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("libc-0."))
        {
            found.push(path);
        }
    }

    match found.as_slice() {
        [one] => Ok(one.clone()),
        _ => bail!("expected one libc crate in {}", vendor.display()),
    }
}

/// The replacements that make the `libc` crate's Rust code take
/// `mikros` for Linux with musl.
const LIBC_CFGS: [(&str, &str); 2] = [
    (
        r#"target_os = "linux""#,
        r#"any(target_os = "linux", target_os = "mikros")"#,
    ),
    (
        r#"target_env = "musl""#,
        r#"any(target_env = "musl", target_os = "mikros")"#,
    ),
];

/// The replacements in the `libc` crate's build script, each of which
/// must apply: its Linux settings hold for `mikros` too.
const LIBC_BUILD: [(&str, &str); 2] = [
    (
        r#"if target_os == "linux" && target_ptr_width == "64" {"#,
        r#"if matches!(target_os.as_str(), "linux" | "mikros") && target_ptr_width == "64" {"#,
    ),
    (
        r#"assert_eq!(target_os, "linux", "{cfg:?} set on non-linux platform");"#,
        r#"assert!(matches!(target_os, "linux" | "mikros"), "{cfg:?} set on non-linux platform");"#,
    ),
];

/// The file of the `libc` crate with musl's `struct stat` on x86_64, and
/// the replacement that gives it the creation time that the Mikros C
/// library keeps in two of its unused words (MIKSPEC-0033.R41), by the
/// names the BSDs use, which std reads (MIKSPEC-0060.R14).
const LIBC_STAT_FILE: &str = "src/unix/linux_like/linux/musl/b64/x86_64/mod.rs";
const LIBC_STAT: (&str, &str) = (
    "        __unused: Padding<[c_long; 3]>,\n",
    "        pub st_birthtime: crate::time_t,\n        pub st_birthtime_nsec: c_long,\n        __unused: Padding<[c_long; 1]>,\n",
);

/// Ports the `libc` crate at `crate_dir` to `mikros`.
fn port_libc(crate_dir: &Path) -> Result<()> {
    for file in rust_files(&crate_dir.join("src"))? {
        let text = fs::read_to_string(&file)?;
        let ported = rewrite(&text, &LIBC_CFGS);
        if ported != text {
            fs::write(&file, ported)?;
        }
    }
    let stat = crate_dir.join(LIBC_STAT_FILE);
    let text = fs::read_to_string(&stat)?;
    let (from, to) = LIBC_STAT;

    if text.matches(from).count() != 1 {
        bail!(
            "{} has no single `struct stat` padding to replace",
            stat.display()
        );
    }
    fs::write(&stat, text.replace(from, to))?;
    let build = crate_dir.join("build.rs");
    let mut text = fs::read_to_string(&build)?;

    for (from, to) in LIBC_BUILD {
        if !text.contains(from) {
            bail!("{} has no `{from}`", build.display());
        }
        text = text.replace(from, to);
    }
    fs::write(&build, text)?;
    Ok(())
}

fn rewrite(text: &str, replacements: &[(&str, &str)]) -> String {
    let mut text = text.to_owned();
    for (from, to) in replacements {
        text = text.replace(from, to);
    }
    text
}

/// The `.rs` files under `dir`.
fn rust_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();

    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            files.extend(rust_files(&path)?);
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    Ok(files)
}

/// `cargo build` in the workspace `dir` for the Mikros target, with the
/// standard library built from the patched source, linked by the
/// sysroot's Clang with the C library and libunwind, and with
/// `rustflags` besides.
pub fn cargo(dir: &Path, rustflags: &[&str]) -> Result<Command> {
    command("build", dir, rustflags)
}

/// `cargo` with the subcommand `subcommand`, set up as `cargo` is.
fn command(subcommand: &str, dir: &Path, rustflags: &[&str]) -> Result<Command> {
    let root = crate::workspace_root();
    let sysroot = crate::sysroot::build()?;
    let library = source()?;
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());

    let linker = crate::llvm::tool("clang");
    let config = crate::sysroot::config(&sysroot);
    let mut flags = vec![
        format!("-Clinker={}", linker.display()),
        "-Clinker-flavor=gcc".to_owned(),
        format!("-Clink-arg=--config={}", config.display()),
        // Clang links every Mikros executable as position-independent,
        // and so has no use for the `-pie` that rustc passes.
        "-Clink-arg=-Wno-unused-command-line-argument".to_owned(),
    ];

    // The prebuilt libraries that the ports pin, which programs link.
    for dir in crate::prebuilt::library_dirs()? {
        flags.push(format!("-Lnative={}", dir.display()));
    }
    flags.extend(rustflags.iter().map(|f| f.to_string()));
    let mut command = Command::new(cargo);

    command
        .current_dir(dir)
        .env("__CARGO_TESTS_ONLY_SRC_ROOT", &library)
        .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"))
        .args([
            "-Zjson-target-spec",
            "-Zbuild-std=std,panic_unwind",
            "-Zbuild-std-features=panic-unwind",
        ])
        .args([subcommand, "--target"])
        .arg(root.join(crate::build::USER_TARGET));

    Ok(command)
}

/// The target directory of the user workspace's programs with std, apart
/// from that of its programs without, whose core library differs.
fn target_dir() -> PathBuf {
    crate::workspace_root().join("user/target/std")
}

/// `cargo build` in the `user` workspace for its programs with std.
fn user_cargo(kind: Kind) -> Result<Command> {
    let root = crate::workspace_root();
    let mut command = cargo(&root.join("user"), kind.user_rustflags())?;
    command.arg("--target-dir").arg(target_dir());
    Ok(command)
}

/// `cargo clippy` in the `user` workspace for its programs with std,
/// which needs the patched source of the standard library, but neither
/// the sysroot nor a linker.
pub fn clippy() -> Result<Command> {
    let root = crate::workspace_root();
    let library = source()?;
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let mut command = Command::new(cargo);

    // Clippy runs Cargo again, which takes the unstable settings from the
    // environment, not from flags given to it.
    command
        .current_dir(root.join("user"))
        .env("__CARGO_TESTS_ONLY_SRC_ROOT", &library)
        .env("CARGO_UNSTABLE_JSON_TARGET_SPEC", "true")
        .env("CARGO_UNSTABLE_BUILD_STD", "std,panic_unwind")
        .env("CARGO_UNSTABLE_BUILD_STD_FEATURES", "panic-unwind")
        .args(["clippy", "--target"])
        .arg(root.join(crate::build::USER_TARGET))
        .arg("--target-dir")
        .arg(target_dir());

    Ok(command)
}

/// The programs that `prebuild` built, by build kind and name.
static PREBUILT: Mutex<BTreeSet<(&str, String)>> = Mutex::new(BTreeSet::new());

/// Builds the programs `bins` with std, of the packages of the same
/// names in the `user` workspace, in one run of Cargo. `build` then
/// finds them built.
pub fn prebuild(bins: &[String], kind: Kind) -> Result<()> {
    let mut command = user_cargo(kind)?;
    for bin in bins {
        command.args(["--package", bin]);
    }

    let status = command
        .args(["--bins", "--profile", kind.profile()])
        .status()
        .context("failed to run cargo")?;
    if !status.success() {
        bail!("building the programs with the standard library failed");
    }
    let mut prebuilt = PREBUILT.lock().expect("not poisoned");
    prebuilt.extend(bins.iter().map(|b| (kind.name(), b.clone())));
    Ok(())
}

/// Builds the program `bin` with std, of the package of the same name in
/// the `user` workspace, unless `prebuild` did, and returns its path. It
/// is linked by the sysroot's Clang, with the C library and libunwind.
pub fn build(bin: &str, kind: Kind) -> Result<PathBuf> {
    let path = target_dir()
        .join("x86_64-unknown-mikros")
        .join(kind.profile_dir())
        .join(bin);

    if PREBUILT
        .lock()
        .expect("not poisoned")
        .contains(&(kind.name(), bin.to_owned()))
    {
        return Ok(path);
    }

    let status = user_cargo(kind)?
        .args(["--package", bin, "--bin", bin])
        .args(["--profile", kind.profile()])
        .status()
        .context("failed to run cargo")?;
    if !status.success() {
        bail!("building {bin} failed");
    }
    Ok(path)
}

/// Builds the library of the package `package` of the `user` workspace
/// with std as a shared library, which the crate itself does not declare,
/// so that its other users keep linking it as a library of Rust. The
/// soname is `soname`. The build is the one of production, which shares
/// the standard library with the programs of production. Returns the path
/// of the shared library.
pub fn cdylib(package: &str, soname: &str) -> Result<PathBuf> {
    let kind = Kind::Production;
    let root = crate::workspace_root();
    let mut command = command("rustc", &root.join("user"), kind.user_rustflags())?;
    command.arg("--target-dir").arg(target_dir());

    // The soname is given to this crate alone, after `--`: a flag in the
    // rustflags would change what every dependency and std are built with.
    let status = command
        .args(["--package", package, "--lib"])
        .args(["--profile", kind.profile(), "--crate-type", "cdylib"])
        .args(["--", &format!("-Clink-arg=-Wl,-soname,{soname}")])
        .status()
        .context("failed to run cargo")?;
    if !status.success() {
        bail!("building {package} as a shared library failed");
    }

    let path = target_dir()
        .join("x86_64-unknown-mikros")
        .join(kind.profile_dir())
        .join(cdylib_name(package));
    if !path.is_file() {
        bail!("{package} built no shared library at {}", path.display());
    }
    Ok(path)
}

/// The file that rustc writes for the shared library of `package`.
fn cdylib_name(package: &str) -> String {
    format!("lib{}.dlib", package.replace('-', "_"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_library_of_a_package_is_named_by_its_crate() {
        assert_eq!(cdylib_name("mikros-settings"), "libmikros_settings.dlib");
        assert_eq!(cdylib_name("one"), "libone.dlib");
    }

    #[test]
    fn rewrites_the_linux_cfgs() {
        let text = r#"#[cfg(all(target_os = "linux", not(target_env = "musl")))]"#;
        assert_eq!(
            rewrite(text, &LIBC_CFGS),
            r#"#[cfg(all(any(target_os = "linux", target_os = "mikros"), not(any(target_env = "musl", target_os = "mikros"))))]"#
        );
    }
}
