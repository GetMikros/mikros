//! What the kernel is given: the memory map and `BootInfo`, from where the
//! bootloader placed things.

use crate::attributes;
use crate::display::PciLocation;
use crate::elf::Kernel;
use crate::load::{self, Layout};
use crate::memmap::{self, Map, Region};
use crate::paging::BOOT_STACK_SIZE;

use alloc::vec;
use alloc::vec::Vec;
use boot_protocol::x86_64::DIRECT_MAP_LIMIT;
use boot_protocol::{
    BOOT_INFO_SIZE, BootInfo, BootModule, Framebuffer, Kind, MAGIC, MemoryMapEntry, PAGE_SIZE,
    VERSION_MAJOR, VERSION_MINOR, arch, flags,
};

/// The pages allocated for `BootInfo` and the command line.
pub const INFO_PAGES: u64 = 2;
/// Where the command line is placed in the `BootInfo` allocation.
pub const CMDLINE_OFFSET: u64 = 0x200;

/// Memory allocated for the kernel, and what is passed to it. All
/// addresses are physical.
pub struct Prepared {
    pub kernel: Kernel,
    pub layout: Layout,
    pub kernel_phys: u64,
    /// The pages that hold the contents of the boot modules, as start and
    /// count; no pages when every module is empty.
    pub modules_area: (u64, u64),
    /// The boot module array, and its number of entries.
    pub modules_phys: u64,

    pub modules_count: u64,
    pub stack_phys: u64,
    pub trampoline: Option<u64>,
    /// The `INFO_PAGES` pages for `BootInfo` and the command line.
    pub info_phys: u64,
    pub cmdline_len: u64,
    /// The kernel memory map's entries.
    pub entries_phys: u64,
    pub entries_capacity: usize,
    /// The buffer for the final firmware memory map.
    pub firmware_map_phys: u64,

    pub firmware_map_size: usize,
    /// A copy of the firmware's Memory Attributes Table, as start and
    /// size, when it has one whose header `attributes::size` accepts;
    /// size zero otherwise.
    pub attributes: (u64, usize),
    pub tables_phys: u64,
    /// The number of pages for page tables.
    pub tables: u64,
    pub framebuffer: Option<Framebuffer>,
    /// The PCI function that provides the framebuffer, when one was found.
    pub framebuffer_pci: Option<PciLocation>,

    pub rsdp: u64,
    pub system_table: u64,
    pub rng_seed: Option<[u8; 32]>,
    pub boot_time: Option<u64>,
    /// Where the direct map starts.
    pub direct_map_base: u64,
    /// Whether the firmware's runtime services were moved into the
    /// runtime window.
    pub runtime_services_mapped: bool,
}

impl Prepared {
    /// The allocated ranges that get a kind of their own, and the
    /// framebuffer. The others keep the kind of the firmware's type.
    pub fn overlays(&self) -> [Option<Region>; 6] {
        [
            Some(Region {
                start: self.kernel_phys,
                pages: load::pages(self.layout.size),

                kind: Kind::KernelImage,
            }),
            (self.modules_area.1 > 0).then_some(Region {
                start: self.modules_area.0,
                pages: self.modules_area.1,
                kind: Kind::BootImage,
            }),
            Some(Region {
                start: self.stack_phys,

                pages: BOOT_STACK_SIZE / PAGE_SIZE,
                kind: Kind::KernelStack,
            }),
            self.trampoline.map(|start| Region {
                start,
                pages: 1,
                kind: Kind::ApTrampoline,
            }),
            Some(Region {
                start: self.tables_phys,

                pages: self.tables,
                kind: Kind::PageTables,
            }),
            self.framebuffer
                .map(|fb| Region::covering(fb.phys_base, fb.size, Kind::Framebuffer)),
        ]
    }

    /// Builds the kernel memory map in `map` from the firmware's ranges, as
    /// start, page count, UEFI type and attributes, the Memory Attributes
    /// Table `table` when its entries fit those ranges, and `overlays`, and
    /// checks that the direct map can cover it.
    pub fn memory_map(
        &self,
        map: &mut Map,
        firmware: impl Iterator<Item = (u64, u64, u32, u64)> + Clone,
        table: &[u8],
    ) -> Result<(), memmap::Error> {
        for (start, pages, uefi_type, attribute) in firmware.clone() {
            map.push_firmware(start, pages, uefi_type, attribute)?;
        }

        map.sort()?;
        let ranges = firmware.map(|(start, pages, uefi_type, _)| (start, pages, uefi_type));
        let entries = attributes::entries(table);
        if attributes::usable(entries.clone(), ranges.clone()) {
            for region in attributes::regions(entries, ranges) {
                map.overlay(region)?;
            }
        }

        for region in self.overlays().into_iter().flatten() {
            map.overlay(region)?;
        }
        map.merge();
        map.check_direct_map_limit(DIRECT_MAP_LIMIT)
    }

    /// `BootInfo` for the memory map `entries`. An address of something
    /// absent is zero.
    pub fn boot_info(&self, entries: &[MemoryMapEntry]) -> BootInfo {
        let optional = crate::info::optional(self.framebuffer, self.rng_seed, self.boot_time);
        // Only a framebuffer that is reported has a PCI function.
        let pci = self.framebuffer.and(self.framebuffer_pci);
        let runtime = if self.runtime_services_mapped {
            flags::RUNTIME_SERVICES_MAPPED
        } else {
            0
        };

        BootInfo {
            magic: MAGIC,
            version_major: VERSION_MAJOR,
            version_minor: VERSION_MINOR,
            size: BOOT_INFO_SIZE,
            arch: arch::X86_64,
            flags: optional.flags | runtime,
            memory_map_phys: entries.as_ptr() as u64,
            memory_map_count: entries.len() as u64,
            memory_map_entry_size: size_of::<MemoryMapEntry>() as u64,

            kernel_phys_base: self.kernel_phys,
            kernel_virt_base: self.layout.virt_base,
            kernel_size: self.layout.size,
            direct_map_base: self.direct_map_base,
            boot_image_phys: 0,
            boot_image_size: 0,
            cmdline_phys: if self.cmdline_len == 0 {
                0
            } else {
                self.info_phys + CMDLINE_OFFSET
            },

            cmdline_len: self.cmdline_len,
            firmware_table_phys: self.rsdp,
            uefi_system_table_phys: self.system_table,
            framebuffer: optional.framebuffer,
            rng_seed: optional.rng_seed,
            boot_time: optional.boot_time,
            arch_data0: self.trampoline.unwrap_or(0),
            arch_data1: 0,
            boot_time_ns: optional.boot_time_ns,

            framebuffer_pci_segment: pci.map_or(0, |p| p.segment),
            framebuffer_pci_bus: pci.map_or(0, |p| p.bus),
            framebuffer_pci_devfn: pci.map_or(0, |p| p.devfn),
            framebuffer_pci_valid: u8::from(pci.is_some()),
            reserved: [0; 3],
            modules_phys: self.modules_phys,
            modules_count: self.modules_count,
        }
    }
}

/// The boot module array for modules whose contents are at `phys` and
/// `size` bytes long, and whose paths are `paths`, placed at `array_phys`:
/// the entries, followed by the paths.
pub fn module_array(modules: &[(u64, u64)], paths: &[&str], array_phys: u64) -> Vec<u8> {
    let entry = size_of::<BootModule>();
    let mut bytes = vec![0u8; entry * modules.len()];

    for (i, (&(phys, size), path)) in modules.iter().zip(paths).enumerate() {
        let path_phys = array_phys + bytes.len() as u64;
        bytes.extend_from_slice(path.as_bytes());
        let at = i * entry;
        bytes[at..at + 8].copy_from_slice(&phys.to_le_bytes());
        bytes[at + 8..at + 16].copy_from_slice(&size.to_le_bytes());
        bytes[at + 16..at + 24].copy_from_slice(&path_phys.to_le_bytes());
        bytes[at + 24..at + 28].copy_from_slice(&(path.len() as u32).to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests;
