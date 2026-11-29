//! `cargo xtask setup`: checks the host tools and fetches the pinned
//! firmware and the archives of the prebuilt libraries.

use crate::firmware;
use crate::qemu::{self, Gpu};
use crate::tools::{Distro, Status, TOOLS, Tool, Version};
use anyhow::{Context, Result, bail};
use std::io::{self, BufRead, Write};
use std::process::Command;

#[derive(clap::Args)]
pub struct Args {
    /// Offer to install missing tools, asking before each command.
    #[arg(long)]
    install: bool,
    /// Also check that QEMU supports this graphics device.
    #[arg(long, value_enum)]
    gpu: Option<Gpu>,
}

/// Whether QEMU's virtio-gpu-gl-pci device has the `venus` property.
fn qemu_supports_venus() -> bool {
    Command::new(qemu::QEMU)
        .args(["-device", "virtio-gpu-gl-pci,help"])
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("venus="))
}

pub fn run(args: &Args) -> Result<()> {
    let mut missing: Vec<&Tool> = Vec::new();
    for tool in &TOOLS {
        match tool.check() {
            Status::Found(v) => println!("ok       {} {v}", tool.name),
            Status::TooOld(v) => {
                println!(
                    "too old  {} {v}, need {} or newer",
                    tool.name, tool.min_version
                );
                missing.push(tool);
            }

            Status::Missing if tool.min_version == Version(0, 0, 0) => {
                println!("missing  {} ({})", tool.name, tool.program);
                missing.push(tool);
            }

            Status::Missing => {
                println!(
                    "missing  {} ({}), need {} or newer",
                    tool.name, tool.program, tool.min_version
                );
                missing.push(tool);
            }
        }
    }

    firmware::fetch()?;
    // The archives of the prebuilt libraries that the ports pin, whose
    // SHA-256 is checked before any file of them is used
    // (MIKSPEC-0062.R18).
    for port in crate::ports::prebuilt_ports()? {
        crate::ports::fetch_prebuilt(&port)?;
    }

    if args.gpu == Some(Gpu::Venus) {
        if qemu_supports_venus() {
            println!("ok       QEMU supports Venus");
        } else {
            bail!(
                "QEMU does not support Venus: its virtio-gpu-gl-pci device has no venus                  property; build QEMU with virglrenderer 1.0 or newer"
            );
        }
    }

    if missing.is_empty() {
        return Ok(());
    }

    if args.install {
        install(&missing)?;
    } else {
        print_install_commands(&missing);
    }

    let still_missing: Vec<&str> = missing
        .iter()
        .filter(|tool| !matches!(tool.check(), Status::Found(_)))
        .map(|tool| tool.name)
        .collect();
    if !still_missing.is_empty() {
        bail!("missing host tools: {}", still_missing.join(", "));
    }
    Ok(())
}

fn print_install_commands(missing: &[&Tool]) {
    for tool in missing {
        println!();
        println!("To install {}:", tool.name);
        for distro in Distro::ALL {
            let command = tool.install_command(distro).join(" ");
            println!("  {:<11} {command}", distro.name());
        }
    }
    println!();
    println!("Run `cargo xtask setup --install` to run these commands after confirming each.");
}

fn install(missing: &[&Tool]) -> Result<()> {
    let Some(distro) = Distro::detect() else {
        print_install_commands(missing);
        bail!("could not detect a supported Linux distribution for --install");
    };

    for tool in missing {
        let command = tool.install_command(distro);
        if !confirm(&format!("Run `{}`?", command.join(" ")))? {
            continue;
        }
        let status = Command::new(&command[0])
            .args(&command[1..])
            .status()
            .with_context(|| format!("failed to start `{}`", command[0]))?;

        if !status.success() {
            bail!("`{}` failed with {status}", command.join(" "));
        }
    }
    Ok(())
}

fn confirm(question: &str) -> Result<bool> {
    print!("{question} [y/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}
