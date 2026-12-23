//! The bookkeeping of a memory object's pages: its size, its options and
//! the frames allocated for it so far.

use crate::nodes::{self, Claim, Map};
use crate::status::Error;
use alloc::vec::Vec;

pub const PAGE_SIZE: u64 = 4096;

/// The topic of the memory information record.
pub const INFO_MEMORY: u32 = 4;
/// The size of the memory information record.
pub const INFO_MEMORY_SIZE: usize = 0x18;

/// The kind of anonymous memory objects.
pub const KIND_ANONYMOUS: u32 = 1;
/// The kind of memory objects of a fixed physical range.
pub const KIND_PHYSICAL: u32 = 2;
/// Physically contiguous RAM, allocated at creation.
pub const KIND_CONTIGUOUS: u32 = 3;
/// RAM allocated at creation and kept at the same physical addresses.
pub const KIND_PINNED: u32 = 4;
/// The kind of memory objects whose pages a pager supplies.
pub const KIND_PAGED: u32 = 5;
/// The creation option of paged objects that enables dirty tracking.
pub const TRACK_DIRTY: u32 = 1 << 1;
/// The creation option of paged objects whose writes to pages being
/// written back wait until the writeback ends. Needs `TRACK_DIRTY`.
pub const STABLE: u32 = 1 << 2;

/// The seals of `mem_seal`.
pub const SEAL_SEAL: u32 = 1 << 0;
pub const SEAL_SHRINK: u32 = 1 << 1;
pub const SEAL_GROW: u32 = 1 << 2;
pub const SEAL_WRITE: u32 = 1 << 3;
pub const SEALS: u32 = SEAL_SEAL | SEAL_SHRINK | SEAL_GROW | SEAL_WRITE;

/// The creation option that allows changing the size.
pub const RESIZABLE: u32 = 1 << 0;

/// The kernel memory charged for each allocated page: its entry in the
/// tree and that entry's share of the tree's nodes.
pub const PAGE_ENTRY_COST: u64 = 2 * size_of::<(u64, u64)>() as u64;

/// The pages of an anonymous memory object.
pub struct Pages {
    size: u64,
    options: u32,
    /// The frame of each page that has one, by page index.
    frames: Map<u64, u64>,
    /// How many retained writers or readers may still use frames that
    /// were taken from the pages.
    pins: u64,
    /// Frames taken from the pages while pinned, freed once unpinned.
    orphans: Vec<u64>,
    /// Whether the frames of a shrink are still being removed, during
    /// which the size does not change again.
    trimming: bool,
}

/// What changing the size leaves to the caller.
pub struct Resized {
    /// The frame whose bytes from this offset to its end must be zeroed,
    /// so that bytes past the smaller of the two sizes read as zero.
    pub zero: Option<(u64, usize)>,
    /// The frames of the pages past the new size, by page index, which
    /// left the pages. While the pages are pinned, the caller keeps them
    /// with `orphan`; otherwise it frees them.
    pub removed: Map<u64, u64>,
}

/// Fails with `OutOfRange` unless `size` is not zero and at most `max`.
fn check_size(size: u64, max: u64) -> Result<(), Error> {
    if size == 0 || size > max {
        return Err(Error::OutOfRange);
    }
    Ok(())
}

impl Pages {
    /// The pages of an object of `size` bytes created with `options`,
    /// where `max` is the largest size allowed.
    pub fn new(size: u64, options: u32, max: u64) -> Result<Pages, Error> {
        if options & !RESIZABLE != 0 {
            return Err(Error::InvalidArgs);
        }
        check_size(size, max)?;
        Ok(Pages {
            size,
            options,
            frames: nodes::map(),
            pins: 0,
            orphans: Vec::new(),
            trimming: false,
        })
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn options(&self) -> u32 {
        self.options
    }

    /// The number of pages the object covers.
    pub fn count(&self) -> u64 {
        self.size.div_ceil(PAGE_SIZE)
    }

    /// The number of pages that have a frame.
    pub fn allocated(&self) -> u64 {
        self.frames.len() as u64
    }

    /// Fails with `OutOfRange` unless the `len` bytes from `offset` lie
    /// inside the object.
    pub fn check_range(&self, offset: u64, len: u64) -> Result<(), Error> {
        match offset.checked_add(len) {
            Some(end) if end <= self.size => Ok(()),
            _ => Err(Error::OutOfRange),
        }
    }

    /// The frame of page `index`, if it has one.
    /// Whether `test` holds for the frame of some page.
    pub fn any_frame(&self, test: impl Fn(u64) -> bool) -> bool {
        self.frames.values().any(|&phys| test(phys))
    }

    pub fn frame(&self, index: u64) -> Option<u64> {
        self.frames.get(&index).copied()
    }

    /// Records `phys` as the frame of page `index`, which is inside the
    /// object and has none, using the room of `claim`.
    pub fn insert(&mut self, index: u64, phys: u64, claim: Claim) {
        debug_assert!(index < self.count());
        let old = self.frames.insert(index, phys);
        debug_assert!(old.is_none(), "page {index} already has a frame");
        drop(claim);
    }

    /// Takes every frame, by page index. Nothing may be pinned.
    pub fn take_all(&mut self) -> Map<u64, u64> {
        debug_assert!(self.pins == 0 && self.orphans.is_empty());
        core::mem::replace(&mut self.frames, nodes::map())
    }

    /// Whether the frames of a shrink are still being removed.
    pub fn trimming(&self) -> bool {
        self.trimming
    }

    /// Marks the frames of a shrink as being removed, or as removed.
    pub fn set_trimming(&mut self, trimming: bool) {
        self.trimming = trimming;
    }

    /// Keeps `phys`, a frame that left the pages, until the last `unpin`,
    /// or fails with `NoMemory` without room for it.
    pub fn orphan(&mut self, phys: u64) -> Result<(), Error> {
        debug_assert!(self.pins > 0);
        self.orphans.try_reserve(1).map_err(|_| Error::NoMemory)?;
        self.orphans.push(phys);
        Ok(())
    }

    /// Whether a `pin` is in effect.
    pub fn pinned(&self) -> bool {
        self.pins > 0
    }

    /// Keeps frames that later leave the pages from being returned until
    /// the matching `unpin`.
    pub fn pin(&mut self) {
        self.pins = self.pins.checked_add(1).expect("page pin count overflow");
    }

    /// Ends one `pin`, and returns the frames to free once none is left.
    pub fn unpin(&mut self) -> Vec<u64> {
        debug_assert!(self.pins > 0, "unpinned more than pinned");
        self.pins -= 1;
        if self.pins == 0 {
            core::mem::take(&mut self.orphans)
        } else {
            Vec::new()
        }
    }

    /// Changes the size to `size`, at most `max`. Fails with
    /// `NotSupported` unless the object was created `RESIZABLE`, and with
    /// `NoMemory`, changing nothing, without room to track the change.
    pub fn set_size(&mut self, size: u64, max: u64) -> Result<Resized, Error> {
        if self.options & RESIZABLE == 0 {
            return Err(Error::NotSupported);
        }
        check_size(size, max)?;
        // Splitting the map allocates at most one insertion's nodes.
        let _claim = nodes::claim_insert()?;
        let kept = self.size.min(size);
        let tail = (kept % PAGE_SIZE) as usize;
        let zero = if tail == 0 {
            None
        } else {
            self.frame(kept / PAGE_SIZE).map(|phys| (phys, tail))
        };
        self.size = size;
        let removed = self.frames.split_off(&self.count());
        Ok(Resized { zero, removed })
    }

    /// Takes the frames of pages `first` to `end`, exclusive, which then
    /// read as zero, and returns those to free now: while the pages are
    /// pinned they are kept until `unpin` instead. Fails with `NoMemory`,
    /// taking nothing, without room for the frames. The frames keep their
    /// charges until they are freed, so those cover the room.
    pub fn decommit(&mut self, first: u64, end: u64) -> Result<Vec<u64>, Error> {
        if first >= end {
            return Ok(Vec::new());
        }
        let count = self.frames.range(first..end).count();
        let mut taken = Vec::new();
        let list = if self.pins > 0 {
            &mut self.orphans
        } else {
            &mut taken
        };
        list.try_reserve(count).map_err(|_| Error::NoMemory)?;
        list.extend(
            self.frames
                .extract_if(first..end, |_, _| true)
                .map(|(_, phys)| phys),
        );
        Ok(taken)
    }

    /// The memory information record of an object of `kind` created with
    /// `options`, which include those of the pages, with `seals`.
    pub fn info(&self, kind: u32, options: u32, seals: u32) -> [u8; INFO_MEMORY_SIZE] {
        debug_assert_eq!(options & self.options, self.options);
        let mut record = [0u8; INFO_MEMORY_SIZE];
        record[0x00..0x08].copy_from_slice(&self.size.to_le_bytes());
        record[0x08..0x0C].copy_from_slice(&kind.to_le_bytes());
        record[0x0C..0x10].copy_from_slice(&options.to_le_bytes());
        record[0x10..0x14].copy_from_slice(&seals.to_le_bytes());
        record
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: u64 = 1 << 47;

    #[test]
    fn checks_size_and_options() {
        assert_eq!(Pages::new(0, 0, MAX).err(), Some(Error::OutOfRange));
        assert_eq!(Pages::new(MAX + 1, 0, MAX).err(), Some(Error::OutOfRange));
        assert_eq!(Pages::new(1, 2, MAX).err(), Some(Error::InvalidArgs));
        let pages = Pages::new(MAX, RESIZABLE, MAX).unwrap();
        assert_eq!(pages.count(), MAX / PAGE_SIZE);
        assert_eq!(Pages::new(4097, 0, MAX).unwrap().count(), 2);
    }

    #[test]
    fn checks_ranges() {
        let pages = Pages::new(100, 0, MAX).unwrap();
        assert!(pages.check_range(0, 100).is_ok());
        assert!(pages.check_range(100, 0).is_ok());
        assert_eq!(pages.check_range(99, 2), Err(Error::OutOfRange));
        assert_eq!(pages.check_range(1, u64::MAX), Err(Error::OutOfRange));
    }

    fn put(pages: &mut Pages, index: u64, phys: u64) {
        pages.insert(index, phys, nodes::claim_insert().unwrap());
    }

    #[test]
    fn decommits_ranges() {
        let mut pages = Pages::new(4 * PAGE_SIZE, 0, MAX).unwrap();
        for i in 0..4 {
            put(&mut pages, i, 0x1000 * (i + 1));
        }
        assert_eq!(pages.decommit(1, 3).unwrap(), [0x2000, 0x3000]);
        assert_eq!(
            (pages.frame(0), pages.frame(1), pages.frame(3)),
            (Some(0x1000), None, Some(0x4000))
        );
        pages.pin();
        assert!(pages.decommit(0, 4).unwrap().is_empty());
        assert_eq!(pages.allocated(), 0);
        assert_eq!(pages.unpin(), [0x1000, 0x4000]);
    }

    #[test]
    fn resizes_only_resizable_objects() {
        let mut pages = Pages::new(100, 0, MAX).unwrap();
        assert_eq!(pages.set_size(200, MAX).err(), Some(Error::NotSupported));
        let mut pages = Pages::new(100, RESIZABLE, MAX).unwrap();
        assert_eq!(pages.set_size(0, MAX).err(), Some(Error::OutOfRange));
        assert_eq!(pages.size(), 100);
    }

    #[test]
    fn frees_pages_past_a_smaller_size() {
        let mut pages = Pages::new(4 * PAGE_SIZE, RESIZABLE, MAX).unwrap();
        for i in 0..4 {
            put(&mut pages, i, 0x1000 * (i + 1));
        }
        let resized = pages.set_size(PAGE_SIZE + 10, MAX).unwrap();
        assert_eq!(resized.zero, Some((0x2000, 10)));
        assert_eq!(
            resized
                .removed
                .clone()
                .into_iter()
                .collect::<std::vec::Vec<_>>(),
            [(2, 0x3000), (3, 0x4000)]
        );
        assert_eq!((pages.count(), pages.allocated()), (2, 2));
    }

    #[test]
    fn keeps_frames_taken_while_pinned_until_the_last_unpin() {
        let mut pages = Pages::new(4 * PAGE_SIZE, RESIZABLE, MAX).unwrap();
        for i in 0..4 {
            put(&mut pages, i, 0x1000 * (i + 1));
        }
        pages.pin();
        pages.pin();
        let shrink = |pages: &mut Pages, size| {
            let removed = pages.set_size(size, MAX).unwrap().removed;
            let indices: Vec<u64> = removed.keys().copied().collect();
            // As the object does: frames leaving while pinned are kept.
            let freed: Vec<u64> = if pages.pinned() {
                for &phys in removed.values() {
                    pages.orphan(phys).unwrap();
                }
                Vec::new()
            } else {
                removed.into_values().collect()
            };
            (indices, freed)
        };
        // The pages that left are reported even while pinned.
        assert_eq!(shrink(&mut pages, 3 * PAGE_SIZE), (vec![3], vec![]));
        pages.set_size(4 * PAGE_SIZE, MAX).unwrap();
        put(&mut pages, 3, 0x9000);
        assert_eq!(shrink(&mut pages, PAGE_SIZE), (vec![1, 2, 3], vec![]));
        assert_eq!(pages.allocated(), 1);
        assert!(pages.unpin().is_empty());
        assert_eq!(pages.unpin(), [0x4000, 0x2000, 0x3000, 0x9000]);
        pages.set_size(2 * PAGE_SIZE, MAX).unwrap();
        put(&mut pages, 1, 0xa000);
        assert_eq!(shrink(&mut pages, PAGE_SIZE), (vec![1], vec![0xa000]));
        assert_eq!((pages.pins, pages.orphans.len()), (0, 0));
    }

    #[test]
    fn zeroes_the_old_tail_when_growing() {
        let mut pages = Pages::new(10, RESIZABLE, MAX).unwrap();
        let resized = pages.set_size(PAGE_SIZE * 3, MAX).unwrap();
        assert!(resized.zero.is_none() && resized.removed.is_empty());
        put(&mut pages, 0, 0x5000);
        pages.set_size(10, MAX).unwrap();
        let resized = pages.set_size(PAGE_SIZE, MAX).unwrap();
        assert_eq!(resized.zero, Some((0x5000, 10)));
        assert!(pages.set_size(PAGE_SIZE * 2, MAX).unwrap().zero.is_none());
    }

    #[test]
    fn writes_the_information_record() {
        let pages = Pages::new(0x1234, RESIZABLE, MAX).unwrap();
        let r = pages.info(KIND_ANONYMOUS, pages.options(), SEAL_GROW);
        assert_eq!(&r[0..8], &0x1234u64.to_le_bytes());
        assert_eq!(&r[8..24], &[1, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0]);
        let r = pages.info(KIND_PAGED, RESIZABLE | TRACK_DIRTY, 0);
        assert_eq!(&r[8..16], &[5, 0, 0, 0, 3, 0, 0, 0]);
    }
}
