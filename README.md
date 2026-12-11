# Mikros

The Mikros operating system: boot manager, bootloader, kernel and user space
in one repository. Mikros is a microkernel-based OS. Services and drivers
are separate programs under `user/` that talk through interfaces defined in
MIDL under `midl/`, and the system is built and tested from this repository
with `cargo xtask`.

What runs today: the kernel, the process, service and session managers, drivers
for storage, USB, PS/2 and graphics, btrfs, exFAT and FAT file systems, a text
console with login, a shell and dozens of command-line programs, and,
in the desktop edition, a Wayland compositor with a prototype greeter and
shell. It is under heavy development; nothing here is stable.

[![CI](https://github.com/GetMikros/mikros/actions/workflows/ci.yml/badge.svg)](https://github.com/GetMikros/mikros/actions/workflows/ci.yml)

## Getting the source

    git clone https://github.com/GetMikros/mikros.git

The old specifications are retired. A technical manual and technical
proposals replace them; they do not exist yet.

## Layout

| Path | Contents |
|---|---|
| `xtask/` | Development tasks, run with `cargo xtask` |
| `targets/` | Target specification for Rust |
| `midl/` | Interface definitions in MIDL, one folder per library |
| `tools/` | Host tools and patches: `midlc` (the MIDL compiler), `midl-tests`, `fuzz`, and the patches of the LLVM, CMake and Meson that build for Mikros |
| `boot/bootmenu/` | Boot manager |
| `boot/mikrosboot/` | Bootloader |
| `boot/protocol/` | Data passed from the bootloader to the kernel |
| `kernel/core/` | Architecture-independent kernel |
| `kernel/arch/x86_64/` | x86_64 support |
| `kernel/syscalls/`, `kernel/syscalls.yaml` | The system call interface |
| `kernel/fuzz/` | Host fuzz targets |
| `kernel/gdb/` | GDB commands for inspecting the kernel |
| `user/bin/` | Programs: the shell `msh`, the text console, the compositor, setup and the command-line utilities |
| `user/core/` | `init`, the initial process, and the process and service managers |
| `user/apps/` | System apps, each a package with `kind = "app"`, installed as `/system/apps/system.mikros.<name>/` |
| `user/services/` | System services, each with its manifest |
| `user/drivers/` | Device and file system drivers, each with its `driver.yaml` |
| `user/lib/` | Libraries that two or more packages, or xtask, use |
| `user/runtime/` | C library, Rust runtime, and the patches of the standard library port |
| `user/ports/` | Third-party projects: each one's `port.toml` pin and Mikros patches |
| `user/data/` | Data files that `cargo xtask build` installs in the image, now the font configuration |
| `user/tests/` | The test init and the programs the integration tests run |

## Development environment

> [!IMPORTANT]
> Mikros can only be built on a Linux computer on x86_64 as of right now.

All development tasks are subcommands of `cargo xtask`. The Rust toolchain is
pinned in `rust-toolchain.toml` and installed by rustup on first use.

The host needs these tools, which `cargo xtask setup` checks:

| Tool | Minimum version |
|---|---|
| QEMU (`qemu-system-x86_64`) | 8.2.0 |
| GDB | 12.1.0 |
| `mkfs.btrfs` (btrfs-progs) | 6.12.0 |
| `mkfs.exfat` (exfatprogs) | 1.2.0 |
| `cargo-fuzz`, for the fuzz targets | 0.13.0 |
| Python `mako`, `packaging` and `yaml` (PyYAML), for Mesa | mako 0.8.0 |
| `flex` and `bison`, for Mesa | any |
| `pkg-config` and expat, for Wayland's `wayland-scanner` | any |

All of user space is one Cargo workspace, `user/`, which `cargo xtask`
builds for Mikros. Most of its packages test the code that does not need Mikros
on the host: `cargo test` and `cargo clippy` in `user/` run them.

### Editor

Open `user/` as a project of its own in Zed, after one `cargo xtask check`.
That first run builds the pinned LLVM and the sysroot from source (several GB
and a long wait; run `cargo xtask setup` before it), and stages the patched
standard library in `target/rust-std`, which the editor needs.
`user/.zed/settings.json` makes rust-analyzer analyze for Mikros, so the code
that only Mikros builds is active. In another editor, set
`rust-analyzer.cargo.target` to `targets/x86_64-unknown-mikros.json`,
`rust-analyzer.cargo.sysrootSrc` to `target/rust-std/library` (without it
`std::os::mikros` does not resolve) and `rust-analyzer.cargo.extraEnv` to
`CARGO_UNSTABLE_BUILD_STD=core,alloc,compiler_builtins`,
`CARGO_UNSTABLE_BUILD_STD_FEATURES=compiler-builtins-mem`,
`CARGO_UNSTABLE_JSON_TARGET_SPEC=true` and `CARGO_PROFILE_DEV_PANIC=abort`.
Turn `checkOnSave` off, as the std programs only check through `cargo xtask check`.
The root workspace (kernel, boot, xtask, tools) is opened as it is, for the host:
what only builds for `x86_64-unknown-none` or `x86_64-unknown-uefi` stays inactive
there, which is the UEFI-only part of the boot menu (`boot/bootmenu/src/efi`) and a
few items of the kernel; most of the kernel is active on the host.

## Building, running and testing

Run `cargo xtask --help` for every subcommand and `cargo xtask <command>
--help` for its options. The ones you use most:

| Command | What it does |
|---|---|
| `cargo xtask setup` | Checks the host tools and fetches the pinned firmware; `--install` offers to install missing tools |
| `cargo xtask build` | Builds the system components |
| `cargo xtask image` | Creates a bootable disk image |
| `cargo xtask run` | Boots that image in QEMU |
| `cargo xtask test` | Runs the host unit tests and the integration tests in QEMU |
| `cargo xtask check` | Checks formatting, lints and the commits since the base branch |
| `cargo xtask sysroot` | Builds the sysroot that C and C++ programs are built against |

Build kinds (`--kind`): `debug` (the default), `production`, `diag` (the
production optimization with checks and diagnostic records), `staging`
(production's build with the stand-ins of its edition, for development) and
`fuzz`.

Editions (`--edition`, for `image` and `run`):

- `desktop` (the default) has the compositor. Every kind except `production`
  also has a stand-in greeter and shell and the accounts `dee`, an
  administrator, and `eve`, which the greeter logs in to the desktop; the
  password of each of these accounts is its name and `-password`, such as
  `dee-password`, so no image of such a kind may be published. Switch with
  Ctrl-Alt-F1 (desktop) and Ctrl-Alt-F2 (console). Only the test images
  log `dee` in on text console 1. The `production` kind has no stand-ins and keeps the
  desktop off. A desktop run gets 3 GiB of memory by default.
- `server` has no compositor; users log in on the text console.

To try a program or library that is built outside this repository, give
`cargo xtask image --demos DIRECTORY` a folder laid out as `/system`: `bin/`,
`libraries/*.dlib` and `share/`.

A full `cargo xtask test` boots many test images and takes tens of minutes. `--host`
runs only the unit tests without QEMU, `--jobs N` sets how many QEMU lanes run
at once (4 by default), and `--kind` tests another build kind. CI runs
`cargo xtask check --ci`, which checks formatting, lints and the commit
trailers; builds the `production`, `debug`, `fuzz` and `diag` kinds with
`cargo xtask build --kind`; and runs `cargo xtask test --host`.

Some libraries are built from source into static libraries first, with their
own subcommands: `cargo xtask dawn` (WebGPU), `cargo xtask acpica` and
`cargo xtask btrfs`. The first sysroot build also builds LLVM and a Mikros
toolchain, which takes a long time and a lot of disk space.

## Rust programs for Mikros without this repository

Each release `sysroot-<commit>` (and `sysroot-latest`) has three archives:
`mikros-sysroot-<commit>.tar.zst`, `mikros-toolchain-<commit>.tar.zst` and
`mikros-rust-<commit>.tar.zst`, each with its `.sha256`. Unpack the three of
one commit into one directory, so that `sysroot/`, `llvm/` and `rust/` lie
side by side, install the nightly that `rust/rust-toolchain.toml` names
(`rustup toolchain install <nightly> --profile minimal`), and run
`rust/cargo-mikros build` in a Cargo project. It builds the standard library
from the patched source in `rust/library`, takes crates.io's `libc` from the
copy in it that knows Mikros, and links with the Clang of the toolchain
archive. `cargo xtask rust-package` collects the files of the Rust archive.
The toolchain archive's programs need glibc 2.38 or later on the host.
Use a specific commit's archives, not `sysroot-latest`, where a build must
not change.

`cargo xtask debug` boots the disk image in QEMU halted and starts GDB
attached to the kernel, with the `mikros` commands of `kernel/gdb/mikros.py`
loaded; `help mikros` lists them.
`cargo xtask symbolize LOG` prints a serial log with the backtrace addresses
of its kernel panic reports replaced by functions, files and lines.

## License

The root [LICENSE](LICENSE) contains the Mozilla Public License 2.0 text
for Mikros code designated MPL-2.0, including the kernel.
Component and file notices identify exceptions. The Linux-based userspace
btrfs driver is GPL-2.0-only; see [LICENSES.md](LICENSES.md) for the license
boundaries, third-party provenance, and corresponding-source requirements.

## Contributing

> [!NOTE]
> This will later be changed for broader contributions being allowed. It's currently only for internal development purposes.

- Only what a maintainer has decided is implemented.
- Commits carry no `Spec` or `Spec-search` trailer.
- The head commit of a push carries the trailer `Tested: cargo xtask test`;
  `cargo xtask check --ci` checks for it.
- AI agents keep each commit to one logical change, aiming for at most 1000
  changed lines and never more than 1400, excluding generated files and lock
  files; `cargo xtask check --agent` checks this. People do not need to follow
  the size limit, and continuous integration does not check it.
- AI agents follow [AGENTS.md](AGENTS.md).
