//! Collecting what the kernel is given while boot services run.

use super::Failure;
use super::partition::{self, System};
use alloc::string::String;
use alloc::vec::Vec;
use boot_protocol::Framebuffer;
use mikrosboot::bootlist::Module;
use mikrosboot::display::{self, ModeInfo, Output, PciLocation, Pixels};
use mikrosboot::elf::{self, Kernel};
use mikrosboot::firmware::{self, RSDP_SIZE};

use mikrosboot::{cmdline, load, placement};
use uefi::boot::{self, OpenProtocolAttributes, OpenProtocolParams, ScopedProtocol};
use uefi::fs::FileSystem;
use uefi::proto::console::gop::{GraphicsOutput, Mode, PixelFormat};
use uefi::proto::device_path::DevicePath;
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::rng::Rng;
use uefi::table::cfg::ConfigTableEntry;
use uefi::{CString16, Handle, runtime, system, table};

const BOOT_CONF_PATH: &str = "\\EFI\\Mikros\\boot.conf";

/// The largest RSDP length that is read.
const RSDP_MAX: usize = 4096;

/// Everything collected before memory is allocated for the kernel.
pub struct Gathered {
    pub kernel_file: Vec<u8>,
    pub kernel: Kernel,
    pub layout: load::Layout,
    /// The system partition, from which `modules` are read.
    pub system: System,
    pub modules: Vec<Module>,
    pub cmdline: String,

    pub framebuffer: Option<Framebuffer>,
    /// The PCI function that provides the framebuffer, when one was found.
    pub framebuffer_pci: Option<PciLocation>,
    pub rsdp: u64,
    pub rng_seed: Option<[u8; 32]>,
    pub boot_time: Option<u64>,
    /// Random words for placing the kernel and the direct map, none when
    /// their placement is not randomized.
    pub random: Vec<u64>,
}

fn read(fs: &mut FileSystem, path: &str, step: &'static str) -> Result<Vec<u8>, Failure> {
    let name = CString16::try_from(path).map_err(|_| Failure::new(step, "bad path"))?;
    fs.read(name.as_ref())
        .map_err(|e| Failure::new(step, alloc::format!("{e}")))
}

fn exists(fs: &mut FileSystem, path: &str) -> Result<bool, Failure> {
    let step = "reading \\EFI\\Mikros\\boot.conf";
    let name = CString16::try_from(path).map_err(|_| Failure::new(step, "bad path"))?;
    fs.try_exists(name.as_ref())
        .map_err(|e| Failure::new(step, alloc::format!("{e}")))
}

/// The command line of `boot.conf` and the load options, with the boot
/// partition, and the bootloader's device. When `boot.conf` asks for it,
/// the boot disk's partition GUIDs are renewed first, and `boot.conf` is
/// written again without the request and the old GUIDs (MIKSPEC-0004.R41).
fn command_line(fs: &mut FileSystem) -> Result<(String, Handle), Failure> {
    let step = "finding the command line";
    let image = boot::open_protocol_exclusive::<LoadedImage>(boot::image_handle())
        .map_err(|e| Failure::new(step, alloc::format!("{e}")))?;

    let device = image
        .device()
        .ok_or_else(|| Failure::new(step, "the bootloader has no device"))?;
    let mut conf = match exists(fs, BOOT_CONF_PATH)? {
        true => {
            let contents = read(fs, BOOT_CONF_PATH, "reading \\EFI\\Mikros\\boot.conf")?;
            Some(cmdline::from_boot_conf(&contents).map_err(|e| Failure::new(step, e))?)
        }
        false => None,
    };
    let mut renamed = Vec::new();

    if let Some(text) = conf.take_if(|text| cmdline::renews_guids(text)) {
        let (kept, renewal) = renew_guids(fs, device, &text);
        if let Some(found) = renewal {
            renamed = found;
        }
        conf = Some(kept);
    }
    let options = image
        .load_options_as_bytes()
        .and_then(cmdline::from_load_options);

    let line = cmdline::compose(conf, options);
    cmdline::check_len(&line).map_err(|e| Failure::new(step, e))?;
    // The firmware's device path still names the partition's old GUID.
    let esp = boot_partition(&image).map(|guid| {
        let new = renamed.iter().find(|(old, _)| *old == guid);
        new.map_or(guid, |&(_, new)| new)
    });
    // The limit applies before the boot partition is named.
    Ok((cmdline::with_esp(line, esp), device))
}

/// Renews the partition GUIDs of the boot disk of `device` and writes
/// `boot.conf`, whose text is `conf`, again: the text to boot with and
/// the GUIDs before and after. When that fails, the disk stays as it was,
/// a warning says why, and the system boots as if `conf` did not ask.
fn renew_guids(
    fs: &mut FileSystem,
    device: Handle,
    conf: &str,
) -> (String, Option<Vec<mikrosboot::gpt::renew::Renamed>>) {
    let renewed = cmdline::renewed(conf);

    let rng = boot::get_handle_for_protocol::<Rng>()
        .ok()
        .and_then(|handle| boot::open_protocol_exclusive::<Rng>(handle).ok());

    let result = match rng {
        None => Err(String::from("there is no EFI_RNG_PROTOCOL")),
        Some(mut rng) => {
            let mut random = |bytes: &mut [u8]| rng.get_rng(None, bytes).is_ok();

            let write_conf = || {
                let name = CString16::try_from(BOOT_CONF_PATH).map_err(|_| "bad path")?;
                let text = alloc::format!("{renewed}\n");
                fs.write(name.as_ref(), text.as_bytes())
                    .map_err(|e| alloc::format!("writing boot.conf: {e}"))
            };
            super::partition::renew_guids(device, &mut random, write_conf)
        }
    };

    match result {
        Ok(renamed) => (renewed, Some(renamed)),
        Err(why) => {
            super::warn(format_args!(
                "renewing the partition GUIDs failed, so they stay: {why}"
            ));
            (cmdline::without_renewal(conf), None)
        }
    }
}

/// The partition GUID of the GPT partition the bootloader was loaded
/// from, when the device path of its device ends in such a partition.
fn boot_partition(image: &LoadedImage) -> Option<[u8; 16]> {
    let device = image.device()?;
    let params = boot::OpenProtocolParams {
        handle: device,
        agent: boot::image_handle(),
        controller: None,
    };

    // SAFETY: GetProtocol takes the protocol from no driver, and the
    // path is dropped before boot services end.
    let path = unsafe {
        boot::open_protocol::<DevicePath>(params, boot::OpenProtocolAttributes::GetProtocol)
    }
    .ok()?;
    let last = path.node_iter().last()?;
    cmdline::gpt_partition_guid(last.device_type().0, last.sub_type().0, last.data())
}

fn open_gop() -> Option<(Handle, ScopedProtocol<GraphicsOutput>)> {
    let console = table::system_table_raw().and_then(|st| {
        // SAFETY: the system table pointer is valid while boot services run,
        // and its console output handle is either null or a valid handle.
        unsafe { Handle::from_ptr(st.as_ref().stdout_handle) }
    });

    let open = |handle: Handle| {
        let params = OpenProtocolParams {
            handle,
            agent: boot::image_handle(),
            controller: None,
        };

        // SAFETY: GetProtocol does not take ownership, so the console driver
        // keeps using the protocol until boot services end.
        unsafe {
            boot::open_protocol::<GraphicsOutput>(params, OpenProtocolAttributes::GetProtocol)
        }
        .ok()
        .map(|gop| (handle, gop))
    };

    display::find(console, open, || {
        boot::get_handle_for_protocol::<GraphicsOutput>().ok()
    })
}

fn pixels(info: &uefi::proto::console::gop::ModeInfo) -> Option<Pixels> {
    match info.pixel_format() {
        PixelFormat::Rgb => Some(Pixels::Rgb),
        PixelFormat::Bgr => Some(Pixels::Bgr),
        PixelFormat::Bitmask => info
            .pixel_bitmask()
            .filter(|m| display::bitmask_is_32bit(m.red, m.green, m.blue, m.reserved))
            .map(|m| Pixels::Bitmask([m.red, m.green, m.blue, m.reserved])),
        PixelFormat::BltOnly => None,
    }
}

fn mode_info(index: u32, info: &uefi::proto::console::gop::ModeInfo) -> ModeInfo {
    let (width, height) = info.resolution();
    ModeInfo {
        index,
        width,
        height,
        stride: info.stride(),
        size: None,
        linear_32bit: pixels(info).is_some(),
    }
}

/// A graphics output protocol and its modes.
struct Gop {
    gop: ScopedProtocol<GraphicsOutput>,
    modes: Vec<Mode>,
}

impl Output for Gop {
    type Error = uefi::Error;

    fn current_mode(&mut self) -> ModeInfo {
        mode_info(u32::MAX, &self.gop.current_mode_info())
    }

    fn modes(&mut self) -> Vec<ModeInfo> {
        (0..)
            .zip(&self.modes)
            .map(|(i, m)| mode_info(i, m.info()))
            .collect()
    }

    fn set_mode(&mut self, index: u32) -> uefi::Result {
        self.gop.set_mode(&self.modes[index as usize])
    }

    fn framebuffer_size(&mut self) -> u64 {
        self.gop.frame_buffer().size() as u64
    }

    fn framebuffer(&mut self) -> Option<display::Mode> {
        let info = self.gop.current_mode_info();
        let pixels = pixels(&info)?;
        let (width, height) = info.resolution();
        let mut buffer = self.gop.frame_buffer();
        let as_u32 = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);

        Some(display::Mode {
            phys_base: buffer.as_mut_ptr() as u64,
            size: buffer.size() as u64,
            width: as_u32(width),
            height: as_u32(height),
            stride: as_u32(info.stride()),
            pixels,
        })
    }
}

/// Picks the display mode and describes its framebuffer, or gives `None`
/// when there is no usable one, with the PCI function that provides it,
/// when one is found.
fn framebuffer(cmdline: &str) -> Result<(Option<Framebuffer>, Option<PciLocation>), Failure> {
    let Some((handle, gop)) = open_gop() else {
        return Ok((None, None));
    };

    let modes = gop.modes().collect();
    let framebuffer =
        display::framebuffer(&mut Gop { gop, modes }, cmdline::video_mode(cmdline))
            .map_err(|e| Failure::new("switching the display mode", alloc::format!("{e}")))?;
    let pci = framebuffer.and_then(|fb| super::pci::framebuffer_function(handle, fb.phys_base));
    Ok((framebuffer, pci))
}

fn rsdp() -> Result<u64, Failure> {
    let step = "finding the ACPI RSDP";
    let address = system::with_config_table(|entries| {
        entries
            .iter()
            .find(|e| e.guid == ConfigTableEntry::ACPI2_GUID)
            .map(|e| e.address as u64)
    })
    .filter(|&a| a != 0)
    .ok_or_else(|| Failure::new(step, "the firmware has no ACPI 2.0 table"))?;

    // SAFETY: boot services identity-map memory, and the configuration table
    // entry points at the RSDP, which is at least RSDP_SIZE bytes long.
    let head = unsafe { core::slice::from_raw_parts(address as *const u8, RSDP_SIZE) };

    let length = u32::from_le_bytes([head[20], head[21], head[22], head[23]]) as usize;
    let len = if length > RSDP_SIZE && length <= RSDP_MAX {
        length
    } else {
        RSDP_SIZE
    };
    // SAFETY: as above; a longer length is only trusted up to RSDP_MAX.
    let bytes = unsafe { core::slice::from_raw_parts(address as *const u8, len) };
    firmware::check_rsdp(bytes).map_err(|e| Failure::new(step, e))?;
    Ok(address)
}

/// The firmware's random number generator.
struct UefiRng(ScopedProtocol<Rng>);

impl firmware::Rng for UefiRng {
    fn fill(&mut self, bytes: &mut [u8]) -> bool {
        self.0.get_rng(None, bytes).is_ok()
    }
}

fn rng_seed() -> Option<[u8; 32]> {
    let rng = boot::get_handle_for_protocol::<Rng>()
        .ok()
        .and_then(|handle| boot::open_protocol_exclusive::<Rng>(handle).ok());
    firmware::rng_seed(rng.map(UefiRng).as_mut())
}

/// Random words from `EFI_RNG_PROTOCOL`, or else from `RDRAND` when CPUID
/// reports it, or none.
fn random_words() -> Vec<u64> {
    let mut bytes = [0u8; 8 * placement::WORDS];
    let rng = boot::get_handle_for_protocol::<Rng>()
        .ok()
        .and_then(|handle| boot::open_protocol_exclusive::<Rng>(handle).ok());

    if rng.is_some_and(|mut rng| rng.get_rng(None, &mut bytes).is_ok()) {
        return bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| u64::from_le_bytes(*c))
            .collect();
    }

    if core::arch::x86_64::__cpuid(1).ecx & (1 << 30) == 0 {
        return Vec::new();
    }
    // SAFETY: CPUID reports RDRAND.
    unsafe { rdrand_words() }
}

/// `placement::WORDS` words from `RDRAND`, retrying a failed one ten times,
/// or the words it gave until one failed.
///
/// # Safety
///
/// The processor must have `RDRAND`.
#[target_feature(enable = "rdrand")]
unsafe fn rdrand_words() -> Vec<u64> {
    let mut words = Vec::new();

    for _ in 0..placement::WORDS {
        let mut word = 0;
        if !(0..10).any(|_| core::arch::x86_64::_rdrand64_step(&mut word) == 1) {
            break;
        }
        words.push(word);
    }
    words
}

fn boot_time() -> Option<u64> {
    let t = runtime::get_time().ok()?;
    firmware::unix_seconds(firmware::Time {
        year: t.year(),
        month: t.month(),
        day: t.day(),
        hour: t.hour(),
        minute: t.minute(),
        second: t.second(),
        time_zone: t.time_zone().unwrap_or(firmware::UNSPECIFIED_TIMEZONE),
    })
}

pub fn gather() -> Result<Gathered, Failure> {
    let volume = boot::get_image_file_system(boot::image_handle())
        .map_err(|e| Failure::new("opening the boot volume", alloc::format!("{e}")))?;
    let mut fs = FileSystem::new(volume);
    let (cmdline, device) = command_line(&mut fs)?;
    drop(fs);
    let found = partition::find(device, cmdline)?;
    let kernel_file = found.kernel;
    let range_start = boot_protocol::x86_64::KERNEL_RANGE_START;

    let kernel = elf::check(&kernel_file, range_start)
        .map_err(|e| Failure::new("checking the kernel", e))?;
    let layout = load::layout(&kernel);
    let cmdline = found.cmdline;
    let (framebuffer, framebuffer_pci) = framebuffer(&cmdline)?;
    let random = match kernel.relocatable && !placement::kaslr_off(cmdline.as_bytes()) {
        true => random_words(),
        false => Vec::new(),
    };

    Ok(Gathered {
        kernel_file,
        kernel,
        layout,
        system: found.volume,
        modules: found.modules,
        cmdline,

        framebuffer,
        framebuffer_pci,
        rsdp: rsdp()?,
        rng_seed: rng_seed(),
        boot_time: boot_time(),
        random,
    })
}
