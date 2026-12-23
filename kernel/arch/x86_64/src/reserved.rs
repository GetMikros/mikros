//! The hardware the kernel keeps for itself and the memory that is not
//! device memory, which resources may not grant.

use crate::memory;
use alloc::vec::Vec;
use boot_protocol::{BootInfo, Kind, PAGE_SIZE};
use kernel_core::object::resource::{KIND_IOPORT, KIND_MMIO};
use kernel_core::sync::SpinLock;

/// The I/O ports of the PICs, the PIT and the PIT gate, and of the
/// legacy PCI configuration mechanism: its address register and its data
/// register, but not the reset register 0xCF9 between them, which the
/// ACPI server may need (MIKSPEC-0014.R28). A word or doubleword access
/// at 0xCF8 covers the reserved port, so it is refused as a whole.
const PORTS: [(u64, u64); 6] = [
    (0x20, 0x22),
    (0xA0, 0xA2),
    (0x40, 0x44),
    (0x61, 0x62),
    (0xCF8, 0xCF9),
    (0xCFC, 0xD00),
];
/// The ports of the debug serial port.
const SERIAL_PORTS: (u64, u64) = (0x3F8, 0x400);

/// The memory map kinds that may be device memory, I/O memory that the
/// runtime services also use among them; every other kind, one that a
/// later version of the boot protocol adds included, is not
/// (MIKSPEC-0011.R34).
const DEVICE: [Kind; 6] = [
    Kind::Mmio,
    Kind::FirmwareRuntimeMmio,
    Kind::Framebuffer,
    Kind::Reserved,
    Kind::AcpiReclaimable,
    Kind::AcpiNvs,
];

/// Ranges by resource kind, start and exclusive end.
static RANGES: SpinLock<Vec<(u32, u64, u64)>> =
    SpinLock::new(kernel_core::lock_order::RESERVED_RANGES, Vec::new());

/// Keeps the range from `start` to `end`, exclusive, of resource kind
/// `kind` from being granted.
pub fn reserve(kind: u32, start: u64, end: u64) {
    RANGES.lock().push((kind, start, end));
}

/// Keeps the pages holding the `size` bytes at `phys` from being granted.
pub fn reserve_mmio(phys: u64, size: u64) {
    let start = phys / PAGE_SIZE * PAGE_SIZE;
    reserve(KIND_MMIO, start, (phys + size).next_multiple_of(PAGE_SIZE));
}

/// Reserves the fixed I/O ports, the serial port when it is present and
/// the memory that is not device memory. Must run while the memory map
/// is still in place.
pub fn init(info: &BootInfo) {
    for (start, end) in PORTS {
        reserve(KIND_IOPORT, start, end);
    }
    if crate::serial::present() {
        reserve(KIND_IOPORT, SERIAL_PORTS.0, SERIAL_PORTS.1);
    }

    let mut ranges = RANGES.lock();
    for e in memory::memory_map(info) {
        let Some(end) = e
            .phys_start
            .checked_add(e.page_count.saturating_mul(PAGE_SIZE))
        else {
            continue;
        };
        if !DEVICE.iter().any(|&k| k as u32 == e.kind) {
            ranges.push((KIND_MMIO, e.phys_start, end));
        }
    }
}

/// Whether a range of `kind` from `start` to `end`, exclusive, overlaps a
/// reserved one.
pub fn denied(kind: u32, start: u64, end: u64) -> bool {
    RANGES
        .lock()
        .iter()
        .any(|&(k, s, e)| k == kind && s < end && start < e)
}
