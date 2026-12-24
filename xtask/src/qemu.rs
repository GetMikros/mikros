//! The QEMU virtual machines that `cargo xtask` starts.

use crate::firmware::Firmware;
use clap::ValueEnum;
use std::path::Path;

pub const QEMU: &str = "qemu-system-x86_64";

/// Whether this host's QEMU has the GTK display, which `-display help`
/// lists.
pub fn gtk_available() -> bool {
    static GTK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *GTK.get_or_init(|| {
        std::process::Command::new(QEMU)
            .args(["-display", "help"])
            .output()
            .is_ok_and(|out| {
                String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .any(|line| line.trim() == "gtk")
            })
    })
}

/// Whether this host's QEMU supports the `amd-iommu.dma-remap` property,
/// which `-device amd-iommu,help` lists.
fn amd_iommu_dma_remap() -> bool {
    static DMA_REMAP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DMA_REMAP.get_or_init(|| {
        std::process::Command::new(QEMU)
            .args(["-device", "amd-iommu,help"])
            .output()
            .is_ok_and(|out| {
                let has_prop = |bytes: &[u8]| {
                    String::from_utf8_lossy(bytes)
                        .lines()
                        .any(|line| line.trim_start().starts_with("dma-remap="))
                };
                has_prop(&out.stdout) || has_prop(&out.stderr)
            })
    })
}

/// The `-device` argument for QEMU's AMD IOMMU.
fn amd_iommu_device(dma_remap: bool) -> &'static str {
    if dma_remap {
        "amd-iommu,intremap=on,xtsup=on,dma-remap=on"
    } else {
        "amd-iommu,intremap=on,xtsup=on"
    }
}

/// What `cargo xtask run` and `cargo xtask debug` add to a machine
/// (MIKSPEC-0023.R61): a USB tablet on a USB controller, so that the
/// pointer has an absolute position, unless `ps2` leaves it out, and the
/// GTK display with the cursor shown, which QEMU hides by default, when
/// `gtk` says that the host has it and no display was asked for
/// (`display_given`). With Venus, whose `-display` is already in `args`,
/// the cursor is shown there too.
pub fn interactive_args(args: &mut Vec<String>, ps2: bool, display_given: bool, gtk: bool) {
    if !ps2 {
        args.extend(
            [
                "-device",
                "qemu-xhci,id=usb",
                "-device",
                "usb-tablet,bus=usb.0",
            ]
            .map(String::from),
        );
    }

    if let Some(at) = args.iter().position(|a| a == "-display") {
        if let Some(value) = args.get_mut(at + 1)
            && value.starts_with("gtk")
            && !value.contains("show-cursor")
        {
            value.push_str(",show-cursor=on");
        }
    } else if gtk && !display_given {
        args.extend(["-display", "gtk,show-cursor=on"].map(String::from));
    }
}

/// `arg` as a shell reads it back as one word.
pub fn shell_quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    match plain {
        true => arg.to_owned(),
        false => format!("'{}'", arg.replace('\'', "'\\''")),
    }
}

/// The graphics device of the virtual machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Gpu {
    /// QEMU's standard VGA device.
    Basic,
    /// A virtio-gpu-pci device.
    Virtio,
    /// A virtio-gpu-gl-pci device with Venus, blob resources and host
    /// memory.
    Venus,
}

/// The controller the disk image is attached to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Disk {
    Virtio,
    Nvme,
    Ahci,
}

/// The memory of a virtual machine, unless its command or options say
/// otherwise.
pub const DEFAULT_MEMORY: &str = "2G";

/// The memory of a virtual machine that boots the desktop edition, unless
/// its options say otherwise: the desktop and its graphics driver need more.
pub const DESKTOP_MEMORY: &str = "3G";

/// The options for a virtual machine, shared by the commands that start
/// one.
#[derive(clap::Args, Clone, Debug)]
pub struct MachineArgs {
    /// Memory size, in QEMU's notation such as 2G: 2G by default, and 3G
    /// for `cargo xtask test` and for the desktop edition of `cargo xtask
    /// run`.
    #[arg(long)]
    pub memory: Option<String>,
    /// Number of processors.
    #[arg(long, default_value_t = 2)]
    pub cpus: u32,

    /// The graphics device.
    #[arg(long, value_enum, default_value_t = Gpu::Virtio)]
    pub gpu: Gpu,
    /// The disk controller.
    #[arg(long, value_enum, default_value_t = Disk::Virtio)]
    pub disk: Disk,

    /// Leave out the IOMMU.
    #[arg(long)]
    pub no_iommu: bool,
    /// Give the machine QEMU's AMD IOMMU instead of its Intel one, as the
    /// AMD-Vi run of `cargo xtask test` does.
    #[arg(skip)]
    pub amd_iommu: bool,
}

/// Whether KVM can be used: `/dev/kvm` opens for reading and writing.
pub fn kvm_available() -> bool {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .is_ok()
}

/// The processor that a virtual machine has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Processor {
    /// The host's, under KVM.
    Host,
    /// QEMU's emulated `max` processor.
    Emulated,

    /// The emulated processor with the vendor `GenuineIntel` and without
    /// `RDCL_NO`, for which the kernel isolates its page tables.
    EmulatedIntel,
    /// The host's Intel processor, under KVM, with `RDCL_NO` hidden, for
    /// which the kernel isolates its page tables as for `EmulatedIntel`.
    HostWithoutRdclNo,
}

impl Processor {
    /// The host's processor when KVM can be used, and otherwise the
    /// emulated one.
    pub fn available() -> Processor {
        if kvm_available() {
            Processor::Host
        } else {
            Processor::Emulated
        }
    }

    /// A processor for which the kernel isolates its page tables: the
    /// host's with `RDCL_NO` hidden when KVM can be used and the host's
    /// vendor is Intel, and otherwise the emulated Intel one.
    pub fn isolating() -> Processor {
        if kvm_available() && host_is_intel() {
            Processor::HostWithoutRdclNo
        } else {
            Processor::EmulatedIntel
        }
    }
}

/// Whether `/proc/cpuinfo` names the host's processor vendor `GenuineIntel`.
fn host_is_intel() -> bool {
    std::fs::read_to_string("/proc/cpuinfo").is_ok_and(|info| {
        info.lines()
            .find(|line| line.starts_with("vendor_id"))
            .is_some_and(|line| line.ends_with("GenuineIntel"))
    })
}

/// The QEMU arguments for a virtual machine booting `image` with the
/// firmware code of `firmware` and the variable store `vars`.
pub fn args(
    machine: &MachineArgs,
    processor: Processor,
    firmware: &Firmware,
    vars: &Path,
    image: &Path,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut push = |items: &[&str]| args.extend(items.iter().map(|s| s.to_string()));

    let accel = match processor {
        Processor::Host | Processor::HostWithoutRdclNo => "kvm",
        Processor::Emulated | Processor::EmulatedIntel => "tcg",
    };
    // Interrupt remapping needs the I/O APIC to be emulated by QEMU.
    let irqchip = if machine.no_iommu {
        ""
    } else {
        ",kernel-irqchip=split"
    };
    let venus = machine.gpu == Gpu::Venus;

    let memory_backend = if venus { ",memory-backend=ram" } else { "" };
    // The Secure Boot firmware keeps its variables in System Management
    // Mode, where only it can write the flash.
    let smm = if firmware.secure_boot { ",smm=on" } else { "" };
    push(&[
        "-machine",
        &format!("q35,accel={accel}{irqchip}{memory_backend}{smm}"),
    ]);
    if firmware.secure_boot {
        push(&["-global", "driver=cfi.pflash01,property=secure,value=on"]);
    }

    push(&[
        "-cpu",
        match processor {
            Processor::Host => "host,migratable=no,+invtsc",
            Processor::Emulated => "max",
            Processor::EmulatedIntel => "max,vendor=GenuineIntel",
            Processor::HostWithoutRdclNo => "host,migratable=no,+invtsc,-rdctl-no",
        },
    ]);
    let memory = machine.memory.as_deref().unwrap_or(DEFAULT_MEMORY);
    push(&["-smp", &machine.cpus.to_string(), "-m", memory]);

    if venus {
        // Blob resources need guest memory that can be shared with the host.
        let backend = format!("memory-backend-memfd,id=ram,size={},share=on", memory);
        push(&["-object", &backend]);
    }
    if !machine.no_iommu {
        // The IOMMU must come before the devices it translates for.
        match machine.amd_iommu {
            true => push(&["-device", amd_iommu_device(amd_iommu_dma_remap())]),
            false => push(&["-device", "intel-iommu,intremap=on"]),
        }
    }

    let code = format!(
        "if=pflash,format=raw,readonly=on,file={}",
        firmware.code.display()
    );
    let vars = format!("if=pflash,format=raw,file={}", vars.display());
    push(&["-drive", &code, "-drive", &vars]);
    let disk = format!("if=none,id=disk,format=raw,file={}", image.display());
    push(&["-drive", &disk]);

    push(&[
        "-device",
        match machine.disk {
            Disk::Virtio => "virtio-blk-pci,drive=disk,disable-legacy=on,serial=mikros",
            Disk::Nvme => "nvme,drive=disk,serial=mikros",
            Disk::Ahci => "ide-hd,drive=disk,bus=ide.0",
        },
    ]);

    push(&["-vga", "none"]);
    match machine.gpu {
        Gpu::Basic => push(&["-device", "VGA"]),
        Gpu::Virtio => push(&["-device", "virtio-gpu-pci"]),
        Gpu::Venus => {
            let hostmem = format!("virtio-gpu-gl-pci,venus=on,blob=on,hostmem={}", memory);
            push(&["-device", &hostmem, "-display", "gtk,gl=on"]);
        }
    }
    push(&["-serial", "stdio"]);
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn words(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn run_gets_the_tablet_and_the_gtk_display_with_the_cursor() {
        let mut args = words(&["-m", "3G"]);
        interactive_args(&mut args, false, false, true);

        assert_eq!(
            args,
            words(&[
                "-m",
                "3G",
                "-device",
                "qemu-xhci,id=usb",
                "-device",
                "usb-tablet,bus=usb.0",
                "-display",
                "gtk,show-cursor=on"
            ])
        );
    }

    #[test]
    fn ps2_leaves_the_tablet_out() {
        let mut args = Vec::new();
        interactive_args(&mut args, true, false, true);
        assert_eq!(args, words(&["-display", "gtk,show-cursor=on"]));
    }

    #[test]
    fn another_display_or_a_host_without_gtk_adds_no_display() {
        let mut vnc = Vec::new();
        interactive_args(&mut vnc, true, true, true);
        assert!(vnc.is_empty());
        let mut headless = Vec::new();
        interactive_args(&mut headless, true, false, false);
        assert!(headless.is_empty());
    }

    #[test]
    fn venus_shows_the_cursor_on_its_own_display() {
        let mut args = words(&["-display", "gtk,gl=on"]);
        interactive_args(&mut args, true, false, true);
        assert_eq!(args, words(&["-display", "gtk,gl=on,show-cursor=on"]));
    }

    #[test]
    fn arguments_are_quoted_for_a_shell() {
        assert_eq!(shell_quote("q35,accel=kvm"), "q35,accel=kvm");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    fn machine() -> MachineArgs {
        MachineArgs {
            memory: Some("2G".into()),
            cpus: 4,
            gpu: Gpu::Virtio,
            disk: Disk::Virtio,
            no_iommu: false,
            amd_iommu: false,
        }
    }

    fn firmware() -> Firmware {
        Firmware {
            code: PathBuf::from("code.fd"),
            vars: PathBuf::from("vars.fd"),
            secure_boot: false,
        }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
        args.windows(2)
            .filter(|w| w[0] == flag)
            .map(|w| w[1].as_str())
            .collect()
    }

    #[test]
    fn uses_the_host_processor_with_kvm_and_max_otherwise() {
        let image = Path::new("disk.img");
        let with_kvm = args(
            &machine(),
            Processor::Host,
            &firmware(),
            Path::new("v.fd"),
            image,
        );
        assert_eq!(after(&with_kvm, "-cpu"), ["host,migratable=no,+invtsc"]);

        assert_eq!(
            after(&with_kvm, "-machine"),
            ["q35,accel=kvm,kernel-irqchip=split"]
        );
        let without = args(
            &machine(),
            Processor::Emulated,
            &firmware(),
            Path::new("v.fd"),
            image,
        );
        assert_eq!(after(&without, "-cpu"), ["max"]);

        let intel = args(
            &machine(),
            Processor::EmulatedIntel,
            &firmware(),
            Path::new("v.fd"),
            image,
        );
        assert_eq!(after(&intel, "-cpu"), ["max,vendor=GenuineIntel"]);
        assert_eq!(
            after(&intel, "-machine"),
            ["q35,accel=tcg,kernel-irqchip=split"]
        );

        let hidden = args(
            &machine(),
            Processor::HostWithoutRdclNo,
            &firmware(),
            Path::new("v.fd"),
            image,
        );

        assert_eq!(
            after(&hidden, "-cpu"),
            ["host,migratable=no,+invtsc,-rdctl-no"]
        );
        assert_eq!(
            after(&hidden, "-machine"),
            ["q35,accel=kvm,kernel-irqchip=split"]
        );
        assert_eq!(after(&without, "-smp"), ["4"]);
        assert_eq!(after(&without, "-serial"), ["stdio"]);
    }

    #[test]
    fn puts_the_iommu_before_other_devices_unless_disabled() {
        let image = Path::new("disk.img");
        let a = args(
            &machine(),
            Processor::Emulated,
            &firmware(),
            Path::new("v.fd"),
            image,
        );
        let devices = after(&a, "-device");

        assert_eq!(
            devices,
            [
                "intel-iommu,intremap=on",
                "virtio-blk-pci,drive=disk,disable-legacy=on,serial=mikros",
                "virtio-gpu-pci"
            ]
        );

        let mut m = machine();
        m.no_iommu = true;
        let a = args(
            &m,
            Processor::Emulated,
            &firmware(),
            Path::new("v.fd"),
            image,
        );

        assert!(
            !after(&a, "-device")
                .iter()
                .any(|d| d.starts_with("intel-iommu"))
        );
        assert_eq!(after(&a, "-machine"), ["q35,accel=tcg"]);
        m.no_iommu = false;

        m.amd_iommu = true;
        let a = args(
            &m,
            Processor::Emulated,
            &firmware(),
            Path::new("v.fd"),
            image,
        );

        assert_eq!(
            after(&a, "-device")[0],
            amd_iommu_device(amd_iommu_dma_remap())
        );
        assert_eq!(
            amd_iommu_device(true),
            "amd-iommu,intremap=on,xtsup=on,dma-remap=on"
        );
        assert_eq!(amd_iommu_device(false), "amd-iommu,intremap=on,xtsup=on");
        assert_eq!(
            after(&a, "-machine"),
            ["q35,accel=tcg,kernel-irqchip=split"]
        );
    }

    #[test]
    fn attaches_the_chosen_disk_and_gpu() {
        let image = Path::new("disk.img");
        let mut m = machine();
        m.disk = Disk::Nvme;
        m.gpu = Gpu::Basic;

        let a = args(
            &m,
            Processor::Emulated,
            &firmware(),
            Path::new("v.fd"),
            image,
        );

        assert_eq!(
            after(&a, "-device")[1..],
            ["nvme,drive=disk,serial=mikros", "VGA"]
        );
        m.disk = Disk::Ahci;
        m.gpu = Gpu::Venus;

        let a = args(
            &m,
            Processor::Emulated,
            &firmware(),
            Path::new("v.fd"),
            image,
        );

        assert_eq!(
            after(&a, "-device")[1..],
            [
                "ide-hd,drive=disk,bus=ide.0",
                "virtio-gpu-gl-pci,venus=on,blob=on,hostmem=2G"
            ]
        );

        assert_eq!(
            after(&a, "-machine"),
            ["q35,accel=tcg,kernel-irqchip=split,memory-backend=ram"]
        );
        assert!(after(&a, "-global").is_empty());
    }

    #[test]
    fn gives_secure_boot_firmware_smm_and_a_secure_flash() {
        let firmware = Firmware {
            secure_boot: true,
            ..firmware()
        };

        let a = args(
            &machine(),
            Processor::Host,
            &firmware,
            Path::new("v.fd"),
            Path::new("disk.img"),
        );

        assert_eq!(
            after(&a, "-machine"),
            ["q35,accel=kvm,kernel-irqchip=split,smm=on"]
        );
        assert_eq!(
            after(&a, "-global"),
            ["driver=cfi.pflash01,property=secure,value=on"]
        );
    }
}
