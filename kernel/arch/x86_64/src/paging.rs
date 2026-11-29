//! x86_64 page tables.

use core::fmt;
use core::sync::atomic::{AtomicU64, Ordering};

pub const PAGE_SIZE: u64 = 4096;
const MIB_2: u64 = 2 << 20;
const GIB_1: u64 = 1 << 30;

const PRESENT: u64 = 1;
const WRITABLE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const PWT: u64 = 1 << 3;
const PCD: u64 = 1 << 4;
const HUGE: u64 = 1 << 7;
const PAT_4K: u64 = 1 << 7;
const GLOBAL: u64 = 1 << 8;
const PAT_HUGE: u64 = 1 << 12;
const NO_EXECUTE: u64 = 1 << 63;
const ADDR_MASK: u64 = 0x000f_ffff_ffff_f000;

/// The IA32_PAT value: entries 0 to 7 are write-back, write-combining,
/// uncached-minus, uncached, write-back, write-protected, uncached-minus
/// and write-through.
pub const PAT_VALUE: u64 = u64::from_le_bytes([6, 1, 7, 0, 6, 5, 7, 4]);

/// A cache policy, whose value is the PAT entry that gives it.
pub use kernel_core::arch::CachePolicy as Policy;

/// How a range is mapped. Every mapping is readable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flags {
    pub writable: bool,
    pub executable: bool,
    /// Set for mappings in the kernel half.
    pub global: bool,
    /// Set for mappings in the user address range.
    pub user: bool,
    pub policy: Policy,
}

impl Flags {
    /// The leaf entry bits, for a 4 KiB page unless `huge`.
    fn bits(self, huge: bool) -> u64 {
        let mut bits = PRESENT;
        if self.writable {
            bits |= WRITABLE;
        }

        if !self.executable {
            bits |= NO_EXECUTE;
        }
        if self.global {
            bits |= GLOBAL;
        }

        if self.user {
            bits |= USER;
        }
        let pat = self.policy as u64;
        if pat & 1 != 0 {
            bits |= PWT;
        }

        if pat & 2 != 0 {
            bits |= PCD;
        }
        if pat & 4 != 0 {
            bits |= if huge { PAT_HUGE } else { PAT_4K };
        }
        bits
    }
}

/// Page table frames, reached through their physical address.
pub trait Tables {
    /// A free frame, which need not be zeroed.
    fn alloc(&mut self) -> Option<u64>;
    /// Gives back a frame from `alloc` that no table uses.
    fn free(&mut self, phys: u64);
    /// The table in the frame at `phys`.
    fn table(&mut self, phys: u64) -> &mut [u64; 512];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    OutOfMemory,
    /// The page at this virtual address is already mapped.
    AlreadyMapped(u64),
    /// The page at this virtual address is not mapped.
    NotMapped(u64),
    /// The range ends inside the large page at this virtual address.
    PartOfLargePage(u64),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::OutOfMemory => write!(f, "no memory for page tables"),
            Error::AlreadyMapped(v) => write!(f, "the page at {v:#x} is already mapped"),
            Error::NotMapped(v) => write!(f, "the page at {v:#x} is not mapped"),
            Error::PartOfLargePage(v) => {
                write!(f, "the range covers only part of the large page at {v:#x}")
            }
        }
    }
}

fn index(virt: u64, level: u32) -> usize {
    ((virt >> (12 + 9 * level)) & 511) as usize
}

/// A four-level hierarchy.
pub struct Mapper<'t, T: Tables> {
    tables: &'t mut T,
    root: u64,
    gib_pages: bool,
}

impl<'t, T: Tables> Mapper<'t, T> {
    fn new_table(tables: &mut T) -> Result<u64, Error> {
        let phys = tables.alloc().ok_or(Error::OutOfMemory)?;
        tables.table(phys).fill(0);
        Ok(phys)
    }

    /// A hierarchy whose top-level entries 256 to 511 all point to tables
    /// of their own, so that those entries never change.
    pub fn new(tables: &'t mut T, gib_pages: bool) -> Result<Self, Error> {
        let root = Self::new_table(tables)?;
        for i in 256..512 {
            let next = Self::new_table(tables)?;
            tables.table(root)[i] = next | PRESENT | WRITABLE;
        }

        Ok(Mapper {
            tables,
            root,
            gib_pages,
        })
    }

    /// A hierarchy for a user address space: an empty lower half, and the
    /// top-level entries 256 to 511 of the hierarchy at `kernel_root`.
    pub fn user(tables: &'t mut T, kernel_root: u64) -> Result<Self, Error> {
        let root = Self::new_table(tables)?;
        // Entry by entry rather than through a copy of the whole table,
        // which takes a page of stack in unoptimized builds.
        for i in 256..512 {
            let entry = tables.table(kernel_root)[i];
            tables.table(root)[i] = entry;
        }

        Ok(Mapper {
            tables,
            root,
            gib_pages: false,
        })
    }

    /// The hierarchy whose top-level table is at `root`.
    pub fn existing(tables: &'t mut T, root: u64, gib_pages: bool) -> Self {
        Mapper {
            tables,
            root,
            gib_pages,
        }
    }

    pub fn root(&self) -> u64 {
        self.root
    }

    fn map_page(&mut self, virt: u64, phys: u64, level: u32, flags: Flags) -> Result<(), Error> {
        let mut table = self.root;
        for upper in (level + 1..=3).rev() {
            let i = index(virt, upper);
            let entry = self.tables.table(table)[i];

            table = if entry & PRESENT == 0 {
                let next = Self::new_table(self.tables)?;
                let user = if flags.user { USER } else { 0 };
                let slot = &mut self.tables.table(table)[i];
                // SAFETY: an `AtomicU64` has the size and alignment of the
                // entry, which only this slot's owner and the processors that
                // share the hierarchy's tables use.
                let atomic = unsafe { &*(slot as *mut u64).cast::<AtomicU64>() };

                // Another processor that maps into the same missing table
                // may install one first, in the kernel's tables, whose
                // mappings must not be lost with the table that this one
                // overwrote.
                match atomic.compare_exchange(
                    entry,
                    next | PRESENT | WRITABLE | user,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => next,

                    Err(other) => {
                        self.tables.free(next);
                        if other & HUGE != 0 {
                            return Err(Error::AlreadyMapped(virt));
                        }

                        other & ADDR_MASK
                    }
                }
            } else if entry & HUGE != 0 {
                return Err(Error::AlreadyMapped(virt));
            } else {
                entry & ADDR_MASK
            };
        }

        let entry = &mut self.tables.table(table)[index(virt, level)];
        if *entry & PRESENT != 0 {
            return Err(Error::AlreadyMapped(virt));
        }
        let huge = level > 0;
        *entry = phys | flags.bits(huge) | if huge { HUGE } else { 0 };
        Ok(())
    }

    /// The table holding the leaf entry for `virt`, the entry's index and
    /// its page size, or, when `virt` is not mapped, the size of the range
    /// that the missing entry would cover.
    fn walk(&mut self, virt: u64) -> Result<(u64, usize, u64), u64> {
        let mut table = self.root;

        for level in (0..=3).rev() {
            let i = index(virt, level);
            let entry = self.tables.table(table)[i];
            let span = 1 << (12 + 9 * level);
            if entry & PRESENT == 0 {
                return Err(span);
            }

            if level == 0 || (level < 3 && entry & HUGE != 0) {
                return Ok((table, i, span));
            }
            table = entry & ADDR_MASK;
        }
        unreachable!()
    }

    /// The deepest table on the way to `virt` and its level: the table
    /// whose entry for `virt` is missing, maps a page, or is at the last
    /// level.
    fn deepest_table(&mut self, virt: u64) -> (u64, u32) {
        let mut table = self.root;

        for level in (1..=3).rev() {
            let entry = self.tables.table(table)[index(virt, level)];
            if entry & PRESENT == 0 || (level < 3 && entry & HUGE != 0) {
                return (table, level);
            }
            table = entry & ADDR_MASK;
        }
        (table, 0)
    }

    /// The physical address that `virt` maps to, or `None` when it is
    /// not mapped.
    pub fn translate(&mut self, virt: u64) -> Option<u64> {
        let (table, i, span) = self.find_leaf(virt)?;
        let entry = self.tables.table(table)[i];
        Some((entry & ADDR_MASK & !(span - 1)) + (virt & (span - 1)))
    }

    /// The table holding the leaf entry for `virt`, the entry's index and
    /// its page size, or `None` when `virt` is not mapped.
    fn find_leaf(&mut self, virt: u64) -> Option<(u64, usize, u64)> {
        self.walk(virt).ok()
    }

    /// Removes the mappings of the `size` bytes from `virt` and calls
    /// `unmapped` with the virtual address, the physical address and the
    /// size of each page removed. Every page in the range must be mapped,
    /// and large pages must lie wholly inside it; otherwise nothing is
    /// changed. The caller invalidates the translations. Page tables that
    /// become empty are kept.
    pub fn unmap(
        &mut self,
        virt: u64,
        size: u64,
        mut unmapped: impl FnMut(u64, u64, u64),
    ) -> Result<(), Error> {
        for apply in [false, true] {
            let mut done = 0;

            while done < size {
                let v = virt.wrapping_add(done);
                let (table, i, page) = self.find_leaf(v).ok_or(Error::NotMapped(v))?;
                if v % page != 0 || size - done < page {
                    return Err(Error::PartOfLargePage(v));
                }

                if apply {
                    let entry = core::mem::take(&mut self.tables.table(table)[i]);
                    unmapped(v, entry & ADDR_MASK & !(page - 1), page);
                }
                done += page;
            }
        }
        Ok(())
    }

    /// Removes every mapping of the 512 GiB that the top-level entry for
    /// `virt`, in the kernel half, covers, by clearing the table that the
    /// entry leads to, so that every hierarchy that shares the kernel half
    /// loses them too. The tables below that one are kept, and become
    /// unreachable. The caller invalidates the translations.
    pub fn clear_kernel_slot(&mut self, virt: u64) {
        let entry = self.tables.table(self.root)[index(virt, 3)];
        if entry & PRESENT != 0 {
            self.tables.table(entry & ADDR_MASK).fill(0);
        }
    }

    /// Removes the mappings of the 4 KiB pages in the `size` bytes from
    /// `virt` that are mapped, skipping the others, and calls `unmapped`
    /// with the virtual and physical address of each page removed. The
    /// range must not contain large pages. The caller invalidates the
    /// translations.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the kernel removes pages in steps with `unmap_present_some`"
        )
    )]
    pub fn unmap_present(
        &mut self,
        virt: u64,
        size: u64,
        unmapped: impl FnMut(u64, u64),
    ) -> Result<(), Error> {
        self.unmap_present_some(virt, size, usize::MAX, unmapped)
            .map(drop)
    }

    /// Does what `unmap_present` does, but visits at most `limit` entries,
    /// each page removed or span skipped counting as one, and returns the
    /// address it stopped at when the range goes on.
    pub fn unmap_present_some(
        &mut self,
        virt: u64,
        size: u64,
        limit: usize,
        mut unmapped: impl FnMut(u64, u64),
    ) -> Result<Option<u64>, Error> {
        let end = virt.wrapping_add(size);

        let mut v = virt;
        let mut visited = 0;

        while v != end {
            // The entries of one table are visited in turn; the walk from
            // the top level is done again only where the table ends or an
            // entry leads to a lower table.
            let (table, level) = self.deepest_table(v);
            let span = 1u64 << (12 + 9 * level);

            loop {
                if visited == limit {
                    return Ok(Some(v));
                }
                let i = index(v, level);
                let entry = self.tables.table(table)[i];
                let leaf = level == 0 || (level < 3 && entry & HUGE != 0);
                if entry & PRESENT != 0 && !leaf {
                    break;
                }
                visited += 1;

                if entry & PRESENT != 0 {
                    if level != 0 {
                        return Err(Error::PartOfLargePage(v));
                    }
                    self.tables.table(table)[i] = 0;
                    unmapped(v, entry & ADDR_MASK);
                    v = v.wrapping_add(PAGE_SIZE);
                } else {
                    // Skip the rest of the range the missing entry covers.
                    let next = (v | (span - 1)).wrapping_add(1);

                    let left = end.wrapping_sub(v);
                    v = if next.wrapping_sub(v) >= left {
                        end
                    } else {
                        next
                    };
                }

                if v == end || index(v, level) == 0 {
                    break;
                }
            }
        }
        Ok(None)
    }

    /// Calls `free` with each table that top-level entries 0 to 255 lead
    /// to, lowest level first, and clears those entries. The lower half
    /// must map nothing, or only 4 KiB pages whose frames the caller
    /// otherwise keeps track of. The top-level table itself is kept.
    pub fn free_lower_half(&mut self, mut free: impl FnMut(u64)) {
        fn walk<T: Tables>(tables: &mut T, table: u64, level: u32, free: &mut impl FnMut(u64)) {
            if level > 0 {
                for i in 0..512 {
                    let entry = tables.table(table)[i];

                    if entry & PRESENT != 0 && entry & HUGE == 0 {
                        walk(tables, entry & ADDR_MASK, level - 1, free);
                    }
                }
            }
            free(table);
        }

        for i in 0..256 {
            let entry = core::mem::take(&mut self.tables.table(self.root)[i]);
            if entry & PRESENT != 0 {
                walk(self.tables, entry & ADDR_MASK, 2, &mut free);
            }
        }
    }

    /// Unlinks the tables below the top level that map nothing and that
    /// hold entries for addresses among the `size` bytes from `virt`, in
    /// the lower half, lowest level first: each that `take` accepts is
    /// unlinked, and stays linked otherwise. Returns the indices of the
    /// top-level entries it cleared as a mask of 256 bits. The caller
    /// frees the tables once no processor can use a translation through
    /// them.
    pub fn unlink_empty(
        &mut self,
        virt: u64,
        size: u64,
        mut take: impl FnMut(u64) -> bool,
    ) -> [u64; 4] {
        fn trim<T: Tables>(
            tables: &mut T,
            table: u64,
            level: u32,
            (from, to): (u64, u64),
            take: &mut impl FnMut(u64) -> bool,
        ) {
            let span = 1u64 << (12 + 9 * level);

            let base = from & !((span << 9) - 1);
            for i in index(from, level)..=index(to, level) {
                let entry = tables.table(table)[i];
                if entry & PRESENT == 0 || entry & HUGE != 0 {
                    continue;
                }
                let child = entry & ADDR_MASK;
                let start = base + i as u64 * span;

                let range = (from.max(start), to.min(start + span - 1));
                if level > 1 {
                    trim(tables, child, level - 1, range, take);
                }
                if tables.table(child).iter().all(|&e| e & PRESENT == 0) && take(child) {
                    tables.table(table)[i] = 0;
                }
            }
        }

        let mut cleared = [0u64; 4];
        if size == 0 {
            return cleared;
        }
        let last = virt.saturating_add(size - 1).min((1 << 47) - 1);
        if virt > last {
            return cleared;
        }

        for i in index(virt, 3)..=index(last, 3) {
            let entry = self.tables.table(self.root)[i];
            if entry & PRESENT == 0 {
                continue;
            }
            let child = entry & ADDR_MASK;
            let start = i as u64 * (1 << 39);
            let range = (virt.max(start), last.min(start + (1 << 39) - 1));

            trim(self.tables, child, 2, range, &mut take);
            if self.tables.table(child).iter().all(|&e| e & PRESENT == 0) && take(child) {
                self.tables.table(self.root)[i] = 0;
                cleared[i / 64] |= 1 << (i % 64);
            }
        }
        cleared
    }

    /// Maps `size` bytes from `virt` to `phys` with the largest pages their
    /// alignment allows. All three are multiples of the page size.
    pub fn map(&mut self, virt: u64, phys: u64, size: u64, flags: Flags) -> Result<(), Error> {
        let mut done = 0;

        while done < size {
            let (v, p, left) = (virt.wrapping_add(done), phys + done, size - done);
            let fits = |page: u64| v % page == 0 && p % page == 0 && left >= page;

            let (level, page) = if self.gib_pages && fits(GIB_1) {
                (2, GIB_1)
            } else if fits(MIB_2) {
                (1, MIB_2)
            } else {
                (0, PAGE_SIZE)
            };
            self.map_page(v, p, level, flags)?;
            done += page;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::boxed::Box;
    use std::vec::Vec;

    struct Pool(Vec<Box<[u64; 512]>>);

    const BASE: u64 = 0x100_0000;

    impl Tables for Pool {
        fn alloc(&mut self) -> Option<u64> {
            (self.0.len() < 400).then(|| {
                self.0.push(Box::new([0xdead; 512]));
                BASE + (self.0.len() as u64 - 1) * PAGE_SIZE
            })
        }
        fn free(&mut self, _phys: u64) {}
        fn table(&mut self, phys: u64) -> &mut [u64; 512] {
            &mut self.0[((phys - BASE) / PAGE_SIZE) as usize]
        }
    }

    /// The leaf entry and page size that map `virt`.
    /// What `unmap_present_some` does, walking from the top level for
    /// every entry it visits.
    fn unmap_by_walks(
        mapper: &mut Mapper<'_, Pool>,
        virt: u64,
        size: u64,
        limit: usize,
        seen: &mut Vec<(u64, u64)>,
    ) -> Result<Option<u64>, Error> {
        let end = virt.wrapping_add(size);
        let (mut v, mut visited) = (virt, 0);

        while v != end {
            if visited == limit {
                return Ok(Some(v));
            }
            visited += 1;

            match mapper.walk(v) {
                Ok((_, _, page)) if page != PAGE_SIZE => return Err(Error::PartOfLargePage(v)),
                Ok((table, i, _)) => {
                    let entry = core::mem::take(&mut mapper.tables.table(table)[i]);
                    seen.push((v, entry & ADDR_MASK));
                    v = v.wrapping_add(PAGE_SIZE);
                }

                Err(span) => {
                    let next = (v | (span - 1)).wrapping_add(1);
                    v = if next.wrapping_sub(v) >= end.wrapping_sub(v) {
                        end
                    } else {
                        next
                    };
                }
            }
        }
        Ok(None)
    }

    fn leaf(pool: &mut Pool, root: u64, virt: u64) -> Option<(u64, u64)> {
        let mut table = root;
        for level in (0..=3).rev() {
            let entry = pool.table(table)[index(virt, level)];
            if entry & PRESENT == 0 {
                return None;
            }

            if level == 0 || entry & HUGE != 0 {
                return Some((entry, 1 << (12 + 9 * level)));
            }
            assert_eq!(entry & (NO_EXECUTE | GLOBAL), 0);
            assert_eq!(entry & USER != 0, virt < 1 << 47);
            table = entry & ADDR_MASK;
        }
        unreachable!()
    }

    const KERNEL_DATA: Flags = Flags {
        writable: true,
        executable: false,
        global: true,
        user: false,
        policy: Policy::Cached,
    };

    const USER_DATA: Flags = Flags {
        writable: true,
        executable: false,
        global: false,
        user: true,
        policy: Policy::Cached,
    };

    #[test]
    fn translates_small_and_large_pages() {
        let mut pool = Pool(Vec::new());
        let mut m = Mapper::new(&mut pool, true).unwrap();
        let small = 0xffff_c000_0000_3000;
        m.map(small, 0x7000, PAGE_SIZE, KERNEL_DATA).unwrap();

        let large = 0xffff_8000_4000_0000;
        m.map(large, 0x8000_0000, GIB_1, KERNEL_DATA).unwrap();
        assert_eq!(m.translate(small + 0x12), Some(0x7012));
        assert_eq!(m.translate(large + 0x20_3456), Some(0x8020_3456));
        assert_eq!(m.translate(small + PAGE_SIZE), None);
        assert_eq!(m.translate(0x1000), None);
    }

    #[test]
    fn programs_the_pat_entries() {
        assert_eq!(PAT_VALUE, 0x0407_0506_0007_0106);
    }

    #[test]
    fn preallocates_the_kernel_half() {
        let mut pool = Pool(Vec::new());
        let mapper = Mapper::new(&mut pool, false).unwrap();
        let root = mapper.root();
        assert_eq!(pool.0.len(), 257);
        let top = pool.table(root);
        assert!(top[..256].iter().all(|&e| e == 0));
        assert!(top[256..].iter().all(|&e| e & PRESENT != 0));
    }

    #[test]
    fn selects_the_pat_entry_of_each_policy() {
        let mut pool = Pool(Vec::new());
        let mut mapper = Mapper::new(&mut pool, true).unwrap();
        let base = 0xffff_c000_0000_0000;
        let policies = [
            Policy::Cached,
            Policy::WriteCombining,
            Policy::Uncached,
            Policy::UncachedDevice,
        ];

        for (i, policy) in policies.into_iter().enumerate() {
            let flags = Flags {
                policy,
                ..KERNEL_DATA
            };
            let at = i as u64 * PAGE_SIZE;
            mapper
                .map(base + at, 0xfed0_0000 + at, PAGE_SIZE, flags)
                .unwrap();
        }

        let root = mapper.root();
        let bits: Vec<u64> = (0..4)
            .map(|i| leaf(&mut pool, root, base + i * PAGE_SIZE).unwrap().0 & (PWT | PCD | PAT_4K))
            .collect();
        assert_eq!(bits, [0, PWT, PCD, PWT | PCD]);
        let (entry, _) = leaf(&mut pool, root, base).unwrap();
        assert_eq!(
            entry & (GLOBAL | NO_EXECUTE | WRITABLE),
            GLOBAL | NO_EXECUTE | WRITABLE
        );
        assert_eq!(entry & ADDR_MASK, 0xfed0_0000);
    }

    #[test]
    fn uses_large_pages_and_refuses_overlaps() {
        let mut pool = Pool(Vec::new());
        let mut mapper = Mapper::new(&mut pool, true).unwrap();
        let dm = 0xffff_8000_0000_0000;
        mapper
            .map(dm, 0, GIB_1 + MIB_2 + PAGE_SIZE, KERNEL_DATA)
            .unwrap();

        assert_eq!(
            mapper.map(dm + GIB_1, 0, PAGE_SIZE, KERNEL_DATA),
            Err(Error::AlreadyMapped(dm + GIB_1))
        );
        let root = mapper.root();
        let mut size = |v| leaf(&mut pool, root, v).map(|l| l.1);
        assert_eq!(size(dm), Some(GIB_1));
        assert_eq!(size(dm + GIB_1), Some(MIB_2));
        assert_eq!(size(dm + GIB_1 + MIB_2), Some(PAGE_SIZE));
        assert_eq!(size(dm + GIB_1 + MIB_2 + PAGE_SIZE), None);

        // The same hierarchy, reopened, sees the earlier mappings.
        let mut again = Mapper::existing(&mut pool, root, true);
        assert_eq!(
            again.map(dm, 0, PAGE_SIZE, KERNEL_DATA),
            Err(Error::AlreadyMapped(dm))
        );
    }

    #[test]
    fn unlinks_only_tables_that_map_nothing() {
        let mut pool = Pool(Vec::new());
        let kernel = Mapper::new(&mut pool, false).unwrap().root();
        let mut m = Mapper::user(&mut pool, kernel).unwrap();

        let flags = Flags {
            writable: true,
            executable: false,
            global: false,
            user: true,
            policy: Policy::Cached,
        };
        let (a, b, c) = (0x1000_0000, 0x1000_1000, 0x7f00_0000_0000);

        for v in [a, b, c] {
            m.map(v, 0x5000, PAGE_SIZE, flags).unwrap();
        }
        let tables = pool_len(&m);
        // A table that still maps a page stays.
        m.unmap(a, PAGE_SIZE, |_, _, _| {}).unwrap();
        let mut freed = Vec::new();

        assert_eq!(
            m.unlink_empty(a, PAGE_SIZE, |t| {
                freed.push(t);
                true
            }),
            [0; 4]
        );

        assert!(freed.is_empty());
        assert!(m.translate(b).is_some());
        // Once nothing is mapped there, the PT, PD and PDPT go, and the
        // tables of other ranges stay.
        m.unmap(b, PAGE_SIZE, |_, _, _| {}).unwrap();
        let cleared = m.unlink_empty(a, 2 * PAGE_SIZE, |t| {
            freed.push(t);
            true
        });
        assert_eq!(freed.len(), 3);
        assert_eq!(cleared[0], 1);

        assert_eq!(m.translate(c), Some(0x5000));
        assert_eq!(tables, pool_len(&m));
        // The kernel half is never visited.
        assert_eq!(
            m.unlink_empty(1 << 47, 1 << 46, |t| {
                freed.push(t);
                true
            }),
            [0; 4]
        );
        assert_eq!(freed.len(), 3);
    }

    fn pool_len(m: &Mapper<'_, Pool>) -> usize {
        m.tables.0.len()
    }

    #[test]
    fn unmaps_whole_pages_only() {
        let mut pool = Pool(Vec::new());
        let mut mapper = Mapper::new(&mut pool, true).unwrap();
        let base = 0xffff_c000_0000_0000;
        mapper
            .map(base, 0x20_0000, MIB_2 + 2 * PAGE_SIZE, KERNEL_DATA)
            .unwrap();
        let mut seen = Vec::new();

        assert_eq!(
            mapper.unmap(base, PAGE_SIZE, |v, p, size| seen.push((v, p, size))),
            Err(Error::PartOfLargePage(base))
        );
        let end = base + MIB_2 + 2 * PAGE_SIZE;
        assert_eq!(
            mapper.unmap(base, MIB_2 + 3 * PAGE_SIZE, |v, p, size| seen
                .push((v, p, size))),
            Err(Error::NotMapped(end))
        );
        assert!(seen.is_empty());

        mapper
            .unmap(base, MIB_2 + PAGE_SIZE, |v, p, size| {
                seen.push((v, p, size))
            })
            .unwrap();
        assert_eq!(
            seen,
            [
                (base, 0x20_0000, MIB_2),
                (base + MIB_2, 0x40_0000, PAGE_SIZE)
            ]
        );

        let root = mapper.root();
        assert_eq!(leaf(&mut pool, root, base), None);
        assert_eq!(leaf(&mut pool, root, base + MIB_2), None);
        assert!(leaf(&mut pool, root, base + MIB_2 + PAGE_SIZE).is_some());
        // The range can be mapped again.
        let mut mapper = Mapper::existing(&mut pool, root, true);
        mapper.map(base, 0, PAGE_SIZE, KERNEL_DATA).unwrap();
    }

    #[test]
    fn shares_the_kernel_half_with_user_spaces() {
        let mut pool = Pool(Vec::new());
        let kernel = Mapper::new(&mut pool, false).unwrap().root();
        let user = Mapper::user(&mut pool, kernel).unwrap().root();
        let k = *pool.table(kernel);
        let u = *pool.table(user);
        assert_eq!(k[256..], u[256..]);
        assert!(u[..256].iter().all(|&e| e == 0));
    }

    #[test]
    fn clears_a_kernel_slot_in_every_space() {
        let mut pool = Pool(Vec::new());
        let kernel = Mapper::new(&mut pool, true).unwrap().root();
        let user = Mapper::user(&mut pool, kernel).unwrap().root();
        let slot = 0xffff_fe00_0000_0000;
        let next = slot + (512 << 30);
        let mut m = Mapper::existing(&mut pool, kernel, true);
        m.map(slot + 0x7e0_0000, 0x7e0_0000, 4 * PAGE_SIZE, KERNEL_DATA)
            .unwrap();
        m.map(slot + 0x4000_0000, 0x4000_0000, 2 << 20, KERNEL_DATA)
            .unwrap();

        m.map(next, 0x9000, PAGE_SIZE, KERNEL_DATA).unwrap();
        m.clear_kernel_slot(slot + 0x1234);
        for root in [kernel, user] {
            let mut m = Mapper::existing(&mut pool, root, true);
            assert_eq!(m.translate(slot + 0x7e0_0000), None);
            assert_eq!(m.translate(slot + 0x4000_0000), None);
            assert_eq!(m.translate(next), Some(0x9000));
        }
        let mut m = Mapper::existing(&mut pool, kernel, true);
        m.map(slot, 0x5000, PAGE_SIZE, KERNEL_DATA).unwrap();
        assert_eq!(m.translate(slot), Some(0x5000));
    }

    #[test]
    fn unmaps_in_the_steps_of_walks_from_the_top() {
        // Pages at the ends and in the middle of tables at every level,
        // and a 2 MiB page, which stops both walks with the same error.
        let pages = [
            0x40_0000,
            0x40_1000,
            0x5F_F000,
            0x60_0000,
            0x3FFF_F000,
            0x40_0000_0000,
            0x7F_FFFF_F000,
            0x7FFF_FFFF_E000,
        ];

        let range = (0x1_0000, 0x7FFF_FFFF_F000 - 0x1_0000);

        for limit in [1, 2, 3, 7, 64, 511, 512, 513, 5000, usize::MAX] {
            for huge in [false, true] {
                let mut results = Vec::new();

                for by_walks in [false, true] {
                    let mut pool = Pool(Vec::new());
                    let kernel = Mapper::new(&mut pool, false).unwrap().root();
                    let mut mapper = Mapper::user(&mut pool, kernel).unwrap();
                    for (n, &page) in pages.iter().enumerate() {
                        let phys = 0x1000_0000 + n as u64 * PAGE_SIZE;
                        mapper.map(page, phys, PAGE_SIZE, USER_DATA).unwrap();
                    }

                    if huge {
                        mapper
                            .map(0x20_0000_0000, 0x4000_0000, 2 << 20, USER_DATA)
                            .unwrap();
                    }

                    let (mut at, mut seen, mut steps) = (Some(range.0), Vec::new(), Vec::new());
                    while let Some(v) = at {
                        let size = range.0 + range.1 - v;
                        let step = if by_walks {
                            unmap_by_walks(&mut mapper, v, size, limit, &mut seen)
                        } else {
                            mapper.unmap_present_some(v, size, limit, |v, p| seen.push((v, p)))
                        };

                        steps.push(step);
                        at = step.ok().flatten();
                    }
                    results.push((seen, steps));
                }

                assert_eq!(results[0], results[1], "limit {limit}, huge {huge}");
            }
        }
    }

    #[test]
    fn maps_and_frees_user_pages() {
        let mut pool = Pool(Vec::new());
        let kernel = Mapper::new(&mut pool, false).unwrap().root();
        let mut mapper = Mapper::user(&mut pool, kernel).unwrap();
        let base = 0x40_0000;
        mapper.map(base, 0x9000, PAGE_SIZE, USER_DATA).unwrap();

        mapper
            .map(base + 2 * PAGE_SIZE, 0xA000, PAGE_SIZE, USER_DATA)
            .unwrap();
        mapper
            .map(0x7FFF_FFFF_E000, 0xB000, PAGE_SIZE, USER_DATA)
            .unwrap();
        let root = mapper.root();
        let (entry, size) = leaf(&mut pool, root, base).unwrap();
        assert_eq!((entry & (USER | GLOBAL), size), (USER, PAGE_SIZE));

        let mut mapper = Mapper::existing(&mut pool, root, false);
        let mut seen = Vec::new();
        // A limited walk stops after visiting that many entries, the
        // missing page counting as one.
        let next = mapper
            .unmap_present_some(base, 3 * PAGE_SIZE, 2, |v, p| seen.push((v, p)))
            .unwrap();
        assert_eq!(next, Some(base + 2 * PAGE_SIZE));
        let next = mapper
            .unmap_present_some(base + 2 * PAGE_SIZE, PAGE_SIZE, 2, |v, p| seen.push((v, p)))
            .unwrap();

        assert_eq!(next, None);
        assert_eq!(seen, [(base, 0x9000), (base + 2 * PAGE_SIZE, 0xA000)]);
        mapper.map(base, 0x9000, PAGE_SIZE, USER_DATA).unwrap();
        mapper
            .map(base + 2 * PAGE_SIZE, 0xA000, PAGE_SIZE, USER_DATA)
            .unwrap();
        seen.clear();
        mapper
            .unmap_present(base, 3 * PAGE_SIZE, |v, p| seen.push((v, p)))
            .unwrap();

        assert_eq!(seen, [(base, 0x9000), (base + 2 * PAGE_SIZE, 0xA000)]);
        // A range as large as the user half is walked by its tables.
        seen.clear();
        mapper
            .unmap_present(0x1_0000, 0x7FFF_FFFF_F000 - 0x1_0000, |v, p| {
                seen.push((v, p))
            })
            .unwrap();
        assert_eq!(seen, [(0x7FFF_FFFF_E000, 0xB000)]);

        let mut freed = Vec::new();
        mapper.free_lower_half(|t| freed.push(t));
        // Two hierarchies of a PDPT, a directory and a page table each.
        assert_eq!(freed.len(), 6);
        freed.sort();
        freed.dedup();
        assert_eq!(freed.len(), 6);
        assert!(!freed.contains(&root) && !freed.contains(&kernel));
        assert!(pool.table(root)[..256].iter().all(|&e| e == 0));
    }

    /// Tables whose next allocation is followed by another processor's
    /// installing a table of its own in the entry that the first is for.
    struct Racing {
        pool: Pool,
        /// The table and entry that the other processor fills, and what it
        /// installs, once the next table is allocated.
        rival: Option<(u64, usize, u64)>,
        freed: Vec<u64>,
    }

    impl Tables for Racing {
        fn alloc(&mut self) -> Option<u64> {
            let phys = self.pool.alloc()?;
            if let Some((table, i, rival)) = self.rival.take() {
                self.pool.table(table)[i] = rival | PRESENT | WRITABLE;
            }
            Some(phys)
        }

        fn free(&mut self, phys: u64) {
            self.freed.push(phys);
        }
        fn table(&mut self, phys: u64) -> &mut [u64; 512] {
            self.pool.table(phys)
        }
    }

    #[test]
    fn a_table_that_another_processor_installed_first_is_used_and_ours_given_back() {
        let mut pool = Pool(Vec::new());
        let mut m = Mapper::new(&mut pool, true).unwrap();
        let root = m.root();
        // The page before a 2 MiB boundary makes the tables down to the
        // page table below it; the one after it needs a table of its own.
        let virt = 0xFFFF_C000_0200_0000u64;

        m.map(virt - PAGE_SIZE, 0x5000, PAGE_SIZE, KERNEL_DATA)
            .unwrap();
        let (directory, level) = m.deepest_table(virt);
        assert_eq!(level, 1);
        // The other processor's table, with its own page in it.
        let rival = pool.alloc().unwrap();
        pool.table(rival).fill(0);

        pool.table(rival)[index(virt, 0)] = 0x9000 | PRESENT | WRITABLE;
        let mut racing = Racing {
            pool,
            rival: Some((directory, index(virt, 1), rival)),
            freed: Vec::new(),
        };
        let mut m = Mapper::existing(&mut racing, root, true);

        m.map(virt + PAGE_SIZE, 0x7000, PAGE_SIZE, KERNEL_DATA)
            .unwrap();
        // Both pages are reachable, and the table that lost is given back.
        assert_eq!(m.translate(virt), Some(0x9000));
        assert_eq!(m.translate(virt + PAGE_SIZE), Some(0x7000));
        assert_eq!(racing.freed.len(), 1);
    }
}
