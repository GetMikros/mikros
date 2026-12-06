//! The system libraries in the sysroot (MIKSPEC-0062.R13): what
//! applications may link besides the C and C++ libraries, which
//! `crate::sysroot` builds, with their headers and pkg-config files, and
//! the protocol files of the Wayland extensions of Mikros. libwayland,
//! with its cursor and EGL window libraries, and the protocol files of
//! wayland-protocols come from `crate::wayland`; xkbcommon and the Vulkan
//! headers and loader, with `vulkan_mikros.h`, from their ports.

//! Libraries lie in `libraries/`, their pkg-config files in
//! `libraries/pkgconfig/` with an empty prefix, and the Mikros protocol
//! files in `share/wayland-protocols/mikros/`. The CMake packages that
//! these projects install go to the same places as in their installs
//! (MIKSPEC-0062.R14): `libraries/cmake/<Package>/` for a library's, such
//! as `VulkanLoader`, and `share/cmake/<Package>/` for headers alone, such
//! as `VulkanHeaders`. Their files find what they describe relative to
//! their own folder, which the sysroot keeps.

use anyhow::{Context, Result};
use std::fs;
use std::path::Path;

/// Writes `contents` to `path`, creating its directory, unless it holds
/// them already.
pub(crate) fn write_if_changed(path: &Path, contents: &[u8]) -> Result<()> {
    if fs::read(path).is_ok_and(|old| old == contents) {
        return Ok(());
    }
    let dir = path.parent().context("a path without a directory")?;
    fs::create_dir_all(dir)?;

    // Written beside the file and renamed, so that a run that stops half
    // way leaves no partial file. The name of the file written is the
    // process's and the count's, so that two writers of the same path do
    // not share it.
    let part = part_name(path);
    let written = fs::write(&part, contents)
        .with_context(|| format!("writing {}", part.display()))
        .and_then(|()| {
            fs::rename(&part, path).with_context(|| format!("writing {}", path.display()))
        });
    if written.is_err() {
        // A failed write leaves no file of this name behind.
        let _ = fs::remove_file(&part);
    }
    written
}

/// The name of the file that is written beside `path` before it is renamed
/// to `path`, which differs between calls and processes.
fn part_name(path: &Path) -> std::path::PathBuf {
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

    let mut part = path.as_os_str().to_owned();
    part.push(format!(".{}.{count}.part", std::process::id()));
    std::path::PathBuf::from(part)
}

/// Copies the files below `from` to `to`, keeping their layout.
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    let entries = fs::read_dir(from).with_context(|| format!("reading {}", from.display()))?;

    for entry in entries {
        let path = entry?.path();
        let name = path.file_name().context("a file without a name")?;
        match path.is_dir() {
            true => copy_tree(&path, &to.join(name))?,
            false => write_if_changed(&to.join(name), &fs::read(&path)?)?,
        }
    }
    Ok(())
}

/// The pkg-config file `pc` of a port's install, whose prefix is
/// `/system`, for the sysroot, whose prefix is empty.
fn sysroot_pc(pc: &Path) -> Result<String> {
    let text = fs::read_to_string(pc).with_context(|| format!("reading {}", pc.display()))?;
    Ok(text.replace("prefix=/system", "prefix="))
}

/// Copies the CMake packages that the install `install`, a port's
/// `/system`, holds into the same folders of the sysroot, if it holds
/// any.
fn cmake_packages(install: &Path) -> Result<()> {
    let sysroot = crate::sysroot::dir();

    for dir in ["libraries/cmake", "share/cmake"] {
        let packages = install.join(dir);
        if packages.is_dir() {
            copy_tree(&packages, &sysroot.join(dir))?;
        }
    }
    Ok(())
}

/// Builds every system library and installs it in the sysroot, which
/// `crate::sysroot::build` made.
pub fn install() -> Result<()> {
    cmake_packages(&crate::wayland::build()?.install)?;
    crate::wayland::install_protocols()?;
    mikros_protocols()?;
    xkbcommon()?;
    vulkan()?;
    sdk_libraries()?;
    // The prebuilt libraries that the ports pin (MIKSPEC-0062.R19).
    crate::prebuilt::install_all()
}

/// Builds the libraries of the SDK that packages declare with `sdk`, with
/// std, as shared libraries, checks them, and installs them and their
/// headers in the sysroot (MIKSPEC-0109.R13). The soname of a library is
/// `lib<name>.<major>.dlib`, which is its name in the system image, and the
/// file in the sysroot, which `-l` finds, is `lib<name>.dlib` with that
/// soname (MIKSPEC-0109.R16).
pub fn sdk_libraries() -> Result<()> {
    let sysroot = crate::sysroot::dir();

    for library in crate::components::sdk_libraries()? {
        let (file, soname) = (library.file(), library.soname());
        let built = crate::rust_std::cdylib(&library.package, &soname)?;
        let data = fs::read(&built).with_context(|| format!("reading {}", built.display()))?;

        // The headers are read, and the library is checked against them,
        // before anything is written to the sysroot.
        let mut headers = Vec::new();
        let mut declared = Vec::new();
        for header in &library.headers {
            let path = library.dir.join(header);
            let text =
                fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
            declared.extend(declared_functions(&text));
            headers.push((header, text));
        }
        check_shared_library(&soname, &data, &declared)
            .with_context(|| format!("the shared library {soname} of {}", library.package))?;

        for (header, text) in headers {
            write_if_changed(&sysroot.join(header), text.as_bytes())?;
        }
        write_if_changed(&sysroot.join("libraries").join(&file), &data)?;
    }
    Ok(())
}

/// The names of the functions that the header `text` declares: the
/// identifiers that begin with `mikros_` and are followed by `(`, with
/// white space between them at most, outside comments.
fn declared_functions(text: &str) -> Vec<String> {
    let mut code = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        code.push_str(&rest[..start]);
        rest = rest[start..]
            .split_once("*/")
            .map_or("", |(_, after)| after);
    }
    code.push_str(rest);
    let code: Vec<&str> = code
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .collect();
    let code = code.join("\n");

    let mut found = Vec::new();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    for (at, _) in code.match_indices('(') {
        let before = code[..at].trim_end();
        let name: String = before.chars().rev().take_while(|c| word(*c)).collect();
        let name: String = name.chars().rev().collect();
        if name.starts_with("mikros_") && !found.contains(&name) {
            found.push(name);
        }
    }
    found.sort();
    found
}

/// Checks the shared library `data` whose soname is to be `soname`: it has
/// that soname, it needs the C library, it defines every function that its
/// header declares, and it defines nothing else, which would take the place
/// of a symbol of the C library or of another library in every process that
/// loads it.
fn check_shared_library(soname: &str, data: &[u8], declared: &[String]) -> Result<()> {
    let dynamic = crate::elf::dynamic(data)?;
    if dynamic.soname.as_deref() != Some(soname) {
        anyhow::bail!("has the soname {:?}, not {soname}", dynamic.soname);
    }
    if !dynamic.needed.iter().any(|n| n == crate::musl::SONAME) {
        anyhow::bail!(
            "does not need {}: {:?}",
            crate::musl::SONAME,
            dynamic.needed
        );
    }

    let defined = crate::elf::dynamic_symbols(data)?.defined;
    if let Some(missing) = declared.iter().find(|d| !defined.contains(d)) {
        anyhow::bail!("does not define {missing}, which its header declares");
    }
    let others: Vec<&String> = defined.iter().filter(|d| !declared.contains(d)).collect();
    if !others.is_empty() {
        anyhow::bail!("defines {others:?}, which its header does not declare");
    }
    Ok(())
}

/// Installs the protocol files of the Mikros Wayland extensions, which
/// the compositor's package holds.
fn mikros_protocols() -> Result<()> {
    let from = crate::workspace_root().join("user/bin/compositor/protocols");
    let to = crate::sysroot::dir().join("share/wayland-protocols/mikros");
    let entries = fs::read_dir(&from).with_context(|| format!("reading {}", from.display()))?;

    for entry in entries {
        let path = entry?.path();
        let name = path.file_name().context("a file without a name")?;
        if name.to_string_lossy().starts_with("mikros-") && path.extension() == Some("xml".as_ref())
        {
            write_if_changed(&to.join(name), &fs::read(&path)?)?;
        }
    }
    Ok(())
}

/// Installs the xkbcommon library, its headers and its pkg-config file.
pub fn xkbcommon() -> Result<()> {
    let port = crate::ports::load("xkbcommon")?;
    let built = crate::ports::build(&port)?;
    let sysroot = crate::sysroot::dir();
    let library = built.install.join("libraries/libxkbcommon.dlib");
    write_if_changed(
        &sysroot.join("libraries/libxkbcommon.dlib"),
        &fs::read(&library).with_context(|| format!("reading {}", library.display()))?,
    )?;

    copy_tree(
        &built.install.join("include/xkbcommon"),
        &sysroot.join("include/xkbcommon"),
    )?;
    let pc = sysroot_pc(&built.install.join("libraries/pkgconfig/xkbcommon.pc"))?;
    write_if_changed(
        &sysroot.join("libraries/pkgconfig/xkbcommon.pc"),
        pc.as_bytes(),
    )?;
    cmake_packages(&built.install)
}

/// Installs the Vulkan headers, with those of the Mikros extensions, the
/// loader and its pkg-config file.
fn vulkan() -> Result<()> {
    let sysroot = crate::sysroot::dir();
    let install = crate::vulkan::headers()?;
    cmake_packages(&install)?;
    let headers = install.join("include");
    for dir in ["vulkan", "vk_video"] {
        copy_tree(&headers.join(dir), &sysroot.join("include").join(dir))?;
    }
    let install = crate::vulkan::loader()?;
    cmake_packages(&install)?;

    let loader = install.join("libraries");
    let library = loader.join(crate::vulkan::LOADER);
    write_if_changed(
        &sysroot.join("libraries").join(crate::vulkan::LOADER),
        &fs::read(&library).with_context(|| format!("reading {}", library.display()))?,
    )?;
    let pc = sysroot_pc(&loader.join("pkgconfig/vulkan.pc"))?;
    write_if_changed(
        &sysroot.join("libraries/pkgconfig/vulkan.pc"),
        pc.as_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "/* mikros_settings_in_a_comment(void) is none. */
// mikros_settings_in_a_line_comment(void) is none.
typedef void (*mikros_settings_callback_t)(int);
bool mikros_settings_get_bool(const char *key, bool fallback);
size_t mikros_settings_get_text(const char *key,
                                char *buffer, size_t size);
mikros_settings_status_t mikros_settings_reset (const char *key);
int
mikros_settings_next
    (void);
";

    #[test]
    fn the_functions_of_a_header_are_the_names_before_a_parenthesis() {
        assert_eq!(
            declared_functions(HEADER),
            [
                "mikros_settings_get_bool",
                "mikros_settings_get_text",
                "mikros_settings_next",
                "mikros_settings_reset"
            ]
        );
    }

    fn library(soname: Option<&str>, needed: &[&str], defined: &[&'static str]) -> Vec<u8> {
        use crate::elf::fixtures::{Symbol, dynamic_elf};
        let symbols: Vec<Symbol> = defined.iter().map(|n| Symbol(n, true, false)).collect();
        dynamic_elf(soname, needed, &symbols, None)
    }

    #[test]
    fn a_shared_library_is_checked_against_its_header() {
        let declared = declared_functions(HEADER);
        let all = [
            "mikros_settings_get_bool",
            "mikros_settings_get_text",
            "mikros_settings_next",
            "mikros_settings_reset",
        ];
        let name = "libsettings_client.1.dlib";
        let fine = library(Some(name), &["libc.dlib"], &all);
        assert!(check_shared_library(name, &fine, &declared).is_ok());

        // The soname has the major, not the name of the file in the sysroot.
        let bare = library(Some("libsettings_client.dlib"), &["libc.dlib"], &all);
        let error = check_shared_library(name, &bare, &declared).unwrap_err();
        assert!(error.to_string().contains(name), "{error}");
        let major = library(Some("libsettings_client.2.dlib"), &["libc.dlib"], &all);
        assert!(check_shared_library(name, &major, &declared).is_err());

        let other = library(Some("libx.dlib"), &["libc.dlib"], &all);
        assert!(check_shared_library(name, &other, &declared).is_err());
        let none = library(None, &["libc.dlib"], &all);
        assert!(check_shared_library(name, &none, &declared).is_err());
        let alone = library(Some(name), &[], &all);
        assert!(check_shared_library(name, &alone, &declared).is_err());

        let missing = library(Some(name), &["libc.dlib"], &all[..3]);
        let error = check_shared_library(name, &missing, &declared).unwrap_err();
        assert!(
            error.to_string().contains("mikros_settings_reset"),
            "{error}"
        );

        let mut more = all.to_vec();
        more.push("mikros_exported_by_mistake");
        let extra = library(Some(name), &["libc.dlib"], &more);
        let error = check_shared_library(name, &extra, &declared).unwrap_err();
        assert!(
            error.to_string().contains("mikros_exported_by_mistake"),
            "{error}"
        );

        // Nothing else may be exported, whatever it is named.
        more.pop();
        more.push("memcpy");
        let other = library(Some(name), &["libc.dlib"], &more);
        assert!(check_shared_library(name, &other, &declared).is_err());
    }

    #[test]
    fn two_writers_of_one_file_do_not_share_the_file_they_write_first() {
        let path = Path::new("/x/libs/lib.dlib");
        let (one, two) = (part_name(path), part_name(path));

        assert_ne!(one, two);
        for part in [&one, &two] {
            assert_eq!(part.parent(), path.parent());
            let name = part.file_name().unwrap().to_str().unwrap();
            assert!(name.starts_with("lib.dlib."), "{name}");
            assert!(name.ends_with(".part"), "{name}");
        }
    }

    #[test]
    fn writes_a_file_once_and_leaves_no_part_behind() {
        let dir = std::env::temp_dir().join(format!("write-if-changed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("a/b/file.txt");

        write_if_changed(&file, b"one").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"one");
        write_if_changed(&file, b"two").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two");
        let names: Vec<_> = fs::read_dir(file.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["file.txt"]);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn moves_pkg_config_files_to_the_sysroot() {
        let dir = std::env::temp_dir().join(format!("system-libraries-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let pc = dir.join("vulkan.pc");
        let text = "prefix=/system\nexec_prefix=${prefix}\nlibdir=${exec_prefix}/libraries\n\
                    includedir=${prefix}/include\nLibs: -L${libdir} -lvulkan\n";
        fs::write(&pc, text).unwrap();
        let moved = sysroot_pc(&pc).unwrap();

        fs::remove_dir_all(&dir).unwrap();
        assert!(moved.starts_with("prefix=\n"), "{moved}");
        assert!(
            moved.contains("libdir=${exec_prefix}/libraries\n"),
            "{moved}"
        );
        assert!(moved.contains("includedir=${prefix}/include\n"), "{moved}");
    }
}
