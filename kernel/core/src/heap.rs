//! The kernel heap: size classes carved from pages, and whole pages for
//! larger blocks.

use core::alloc::Layout;
use core::ptr::NonNull;

#[cfg(feature = "diag")]
mod check;
#[cfg(feature = "diag")]
pub use check::Fault;

pub const PAGE_SIZE: usize = 4096;
/// The smallest block size.
const MIN_CLASS: usize = 16;
/// The largest block size served from a size class.
pub const MAX_CLASS: usize = 2048;
pub const CLASSES: usize = (MAX_CLASS / MIN_CLASS).trailing_zeros() as usize + 1;

/// Where the heap gets its pages.
pub trait Pages {
    /// `count` contiguous, writable pages starting at a page boundary.
    fn alloc(&mut self, count: usize) -> Option<NonNull<u8>>;
    /// Returns `count` pages from `alloc`.
    fn free(&mut self, start: NonNull<u8>, count: usize);
    /// In the diagnostic build, the records of the heap check, one for
    /// each page from the returned address on. Pages past them go
    /// unchecked.
    #[cfg(feature = "diag")]
    fn records(&mut self) -> (usize, &mut [u32]);
}

/// A free block, which holds the next free block of its slab.
struct Free {
    next: Option<NonNull<Free>>,
}

const NONE: u32 = u32::MAX;
const INLINE_SLABS: usize = 16;
const META_DIRS: usize = 64;
const METAS_PER_DIR: usize = PAGE_SIZE / size_of::<Option<NonNull<MetaPage>>>();
const BUCKETS: usize = 256;

#[derive(Clone, Copy)]
struct Slab {
    page: usize,
    free_head: Option<NonNull<Free>>,
    used: u16,
    class: u8,
    next: u32,
    prev: u32,
    hnext: u32,
}

impl Slab {
    const EMPTY: Slab = Slab {
        page: 0,
        free_head: None,
        used: 0,
        class: 0,
        next: NONE,
        prev: NONE,
        hnext: NONE,
    };
}

// SAFETY: the heap owns the slab pages and blocks referenced by `free_head`;
// moving the heap moves that ownership with it.
unsafe impl Send for Slab {}

const PER_META: usize = (PAGE_SIZE - size_of::<usize>()) / size_of::<Slab>();

#[repr(C)]
struct MetaPage {
    len: usize,
    slabs: [Slab; PER_META],
}

const _: () = assert!(size_of::<MetaPage>() <= PAGE_SIZE);

#[repr(C)]
struct MetaDir {
    entries: [Option<NonNull<MetaPage>>; METAS_PER_DIR],
}

const _: () = assert!(size_of::<MetaDir>() <= PAGE_SIZE);

pub struct Heap<P: Pages> {
    pages: P,
    /// Partially used slabs of each class (have at least 1 free and 1 used block).
    partial: [u32; CLASSES],
    /// At most one cached empty slab per class for hysteresis.
    empty: [u32; CLASSES],
    /// Hash table mapping mixed page index to slab index chains.
    buckets: [u32; BUCKETS],
    /// Inline slab descriptors (indices `0..INLINE_SLABS`).
    inline: [Slab; INLINE_SLABS],
    inline_used: usize,
    /// Two-level directory of overflow metadata pages (~16 GiB slab capacity).
    meta_dirs: [Option<NonNull<MetaDir>>; META_DIRS],
    meta_count: usize,
    /// Free slab descriptor stack (chained through `Slab::next`).
    free_descs: u32,
    /// In the diagnostic build, the failed check that made the last
    /// `alloc` or `free` stop, for the caller to report once it no
    /// longer holds the heap's lock.
    #[cfg(feature = "diag")]
    pub fault: Option<Fault>,
    /// In the diagnostic build, the blocks in use of each class and the
    /// pages of whole-page blocks.
    #[cfg(feature = "diag")]
    in_use: [usize; CLASSES],
    #[cfg(feature = "diag")]
    pages_in_use: usize,
}

// SAFETY: the heap owns the blocks on its free lists and its metadata pages;
// moving it to another thread moves that ownership with it.
unsafe impl<P: Pages + Send> Send for Heap<P> {}

fn bucket_of(page: usize) -> usize {
    let p = page / PAGE_SIZE;
    (p ^ (p >> 1) ^ (p >> 7)) & (BUCKETS - 1)
}

/// The size class index for `layout`, or `None` when it needs whole pages.
fn class(layout: Layout) -> Option<usize> {
    let size = layout.size().max(layout.align()).max(MIN_CLASS);
    (size <= MAX_CLASS).then(|| (size.next_power_of_two() / MIN_CLASS).trailing_zeros() as usize)
}

fn pages_for(layout: Layout) -> usize {
    layout.size().max(1).div_ceil(PAGE_SIZE)
}

impl<P: Pages> Heap<P> {
    pub const fn new(pages: P) -> Self {
        Heap {
            pages,
            partial: [NONE; CLASSES],
            empty: [NONE; CLASSES],
            buckets: [NONE; BUCKETS],
            inline: [Slab::EMPTY; INLINE_SLABS],
            inline_used: 0,
            meta_dirs: [None; META_DIRS],
            meta_count: 0,
            free_descs: NONE,
            #[cfg(feature = "diag")]
            fault: None,
            #[cfg(feature = "diag")]
            in_use: [0; CLASSES],
            #[cfg(feature = "diag")]
            pages_in_use: 0,
        }
    }

    fn meta_page(&self, m: usize) -> Option<NonNull<MetaPage>> {
        let dir = self.meta_dirs[m / METAS_PER_DIR]?;
        // SAFETY: directory pages stay alive and initialized for the heap's lifetime.
        unsafe { dir.as_ref().entries[m % METAS_PER_DIR] }
    }

    fn slab(&self, id: u32) -> &Slab {
        let idx = id as usize;
        if idx < INLINE_SLABS {
            &self.inline[idx]
        } else {
            let off = idx - INLINE_SLABS;
            let meta = self.meta_page(off / PER_META).expect("valid meta page");
            // SAFETY: meta pages stay alive and fully initialized for the
            // lifetime of the heap and are exclusively accessed through `&self`.
            unsafe { &meta.as_ref().slabs[off % PER_META] }
        }
    }

    fn slab_mut(&mut self, id: u32) -> &mut Slab {
        let idx = id as usize;
        if idx < INLINE_SLABS {
            &mut self.inline[idx]
        } else {
            let off = idx - INLINE_SLABS;
            let mut meta = self.meta_page(off / PER_META).expect("valid meta page");
            // SAFETY: meta pages stay alive and fully initialized for the
            // lifetime of the heap and are exclusively accessed through `&mut self`.
            unsafe { &mut meta.as_mut().slabs[off % PER_META] }
        }
    }

    fn alloc_desc(&mut self) -> Option<u32> {
        if self.free_descs != NONE {
            let id = self.free_descs;
            self.free_descs = self.slab(id).next;
            *self.slab_mut(id) = Slab::EMPTY;
            return Some(id);
        }
        if self.inline_used < INLINE_SLABS {
            let id = self.inline_used as u32;
            self.inline_used += 1;
            self.inline[id as usize] = Slab::EMPTY;
            return Some(id);
        }
        if self.meta_count > 0 {
            let m = self.meta_count - 1;
            let mut meta = self.meta_page(m).expect("meta page present");
            // SAFETY: exclusively owned and fully initialized.
            let len = unsafe { meta.as_ref().len };

            if len < PER_META {
                // SAFETY: `len < PER_META` and exclusively owned.
                unsafe {
                    let page = meta.as_mut();
                    page.slabs[len] = Slab::EMPTY;
                    page.len = len + 1;
                }
                return Some((INLINE_SLABS + m * PER_META + len) as u32);
            }
        }
        let m = self.meta_count;
        let d = m / METAS_PER_DIR;
        let slot = m % METAS_PER_DIR;
        if d >= META_DIRS {
            return None;
        }

        let mut dir = match self.meta_dirs[d] {
            Some(dir) => dir,
            None => {
                let raw_dir = self.pages.alloc(1)?;
                let dir_ptr = raw_dir.cast::<MetaDir>();
                // SAFETY: `raw_dir` is a fresh page at least as large as `MetaDir`;
                // initialize every slot before creating any reference.
                unsafe {
                    dir_ptr.write(MetaDir {
                        entries: [None; METAS_PER_DIR],
                    });
                }
                self.meta_dirs[d] = Some(dir_ptr);
                dir_ptr
            }
        };

        let raw = self.pages.alloc(1)?;
        let meta = raw.cast::<MetaPage>();
        // SAFETY: `raw` is a fresh page at least as large as `MetaPage`;
        // initialize the entire struct before creating any reference.
        unsafe {
            meta.write(MetaPage {
                len: 1,
                slabs: [Slab::EMPTY; PER_META],
            });
            dir.as_mut().entries[slot] = Some(meta);
        }
        self.meta_count += 1;
        Some((INLINE_SLABS + m * PER_META) as u32)
    }

    fn free_desc(&mut self, id: u32) {
        let next = self.free_descs;
        let s = self.slab_mut(id);
        *s = Slab::EMPTY;
        s.next = next;
        self.free_descs = id;
    }

    fn link_hash(&mut self, id: u32, page: usize) {
        let b = bucket_of(page);
        let head = self.buckets[b];
        self.slab_mut(id).hnext = head;
        self.buckets[b] = id;
    }

    fn unlink_hash(&mut self, id: u32, page: usize) {
        let b = bucket_of(page);
        let mut cur = self.buckets[b];
        let mut prev = NONE;
        while cur != NONE {
            let next = self.slab(cur).hnext;
            if cur == id {
                if prev == NONE {
                    self.buckets[b] = next;
                } else {
                    self.slab_mut(prev).hnext = next;
                }
                self.slab_mut(id).hnext = NONE;
                return;
            }
            prev = cur;
            cur = next;
        }
    }

    fn find_slab(&self, page: usize) -> Option<u32> {
        let mut cur = self.buckets[bucket_of(page)];
        while cur != NONE {
            let s = self.slab(cur);
            if s.page == page {
                return Some(cur);
            }
            cur = s.hnext;
        }
        None
    }

    fn link_partial(&mut self, c: usize, id: u32) {
        let head = self.partial[c];
        let s = self.slab_mut(id);
        s.prev = NONE;
        s.next = head;
        if head != NONE {
            self.slab_mut(head).prev = id;
        }
        self.partial[c] = id;
    }

    fn unlink_partial(&mut self, c: usize, id: u32) {
        let (prev, next) = {
            let s = self.slab(id);
            (s.prev, s.next)
        };
        if prev != NONE {
            self.slab_mut(prev).next = next;
        } else {
            self.partial[c] = next;
        }
        if next != NONE {
            self.slab_mut(next).prev = prev;
        }
        let s = self.slab_mut(id);
        s.prev = NONE;
        s.next = NONE;
    }

    /// The source of the heap's pages.
    pub fn pages_mut(&mut self) -> &mut P {
        &mut self.pages
    }

    /// In the diagnostic build, the size and the blocks in use of each
    /// class, and the pages of whole-page blocks.
    #[cfg(feature = "diag")]
    pub fn usage(&self) -> ([(usize, usize); CLASSES], usize) {
        let classes = core::array::from_fn(|c| (MIN_CLASS << c, self.in_use[c]));
        (classes, self.pages_in_use)
    }

    /// A block for `layout`, or `None` when no memory is left. Blocks
    /// aligned to more than a page are not supported.
    pub fn alloc(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        let Some(c) = class(layout) else {
            if layout.align() > PAGE_SIZE {
                return None;
            }
            let start = self.pages.alloc(pages_for(layout))?;
            #[cfg(feature = "diag")]
            {
                check::pages_taken(&mut self.pages, start, pages_for(layout));
                self.pages_in_use += pages_for(layout);
            }
            return Some(start);
        };
        let id = if self.partial[c] != NONE {
            self.partial[c]
        } else if self.empty[c] != NONE {
            let id = self.empty[c];
            self.empty[c] = NONE;
            self.link_partial(c, id);
            id
        } else {
            self.refill(c)?
        };

        let block = self.slab(id).free_head?;
        // SAFETY: a block recorded with its class is the heap's.
        #[cfg(feature = "diag")]
        if let Err(fault) = unsafe { check::taking(&mut self.pages, block.cast(), c) } {
            self.fault = Some(fault);
            return None;
        }
        // SAFETY: blocks on a free list are unused, belong to the heap
        // and hold a `Free`.
        let next = unsafe { block.as_ref().next };
        let slab = self.slab_mut(id);
        slab.free_head = next;
        slab.used += 1;
        if next.is_none() {
            self.unlink_partial(c, id);
        }
        #[cfg(feature = "diag")]
        {
            // SAFETY: the block was checked and is now in use.
            unsafe { check::taken(block.cast()) };
            self.in_use[c] += 1;
        }
        Some(block.cast())
    }

    /// Splits a new page into blocks of class `c` and links it onto
    /// `partial[c]`.
    fn refill(&mut self, c: usize) -> Option<u32> {
        let id = self.alloc_desc()?;
        let Some(page) = self.pages.alloc(1) else {
            self.free_desc(id);
            return None;
        };
        let size = MIN_CLASS << c;
        let mut head = None;
        for offset in (0..PAGE_SIZE).step_by(size).rev() {
            // SAFETY: the block lies inside the new page, is aligned to
            // its size, which is at least that of `Free`, and is unused.
            unsafe {
                let block = page.add(offset).cast::<Free>();
                block.write(Free { next: head });
                head = Some(block);
            }
        }

        let page_addr = page.as_ptr() as usize;
        *self.slab_mut(id) = Slab {
            page: page_addr,
            free_head: head,
            used: 0,
            class: c as u8,
            next: NONE,
            prev: NONE,
            hnext: NONE,
        };
        self.link_hash(id, page_addr);
        self.link_partial(c, id);
        // SAFETY: the page is the heap's, split into free blocks of `c`.
        #[cfg(feature = "diag")]
        unsafe {
            check::refilled(&mut self.pages, page, c)
        };
        Some(id)
    }

    /// Returns a block from `alloc` with the same `layout`.
    ///
    /// # Safety
    ///
    /// `block` must come from `alloc` on this heap with `layout`, and must
    /// not be used afterwards.
    pub unsafe fn free(&mut self, block: NonNull<u8>, layout: Layout) {
        match class(layout) {
            Some(c) => {
                #[cfg(feature = "diag")]
                if let Err(fault) =
                    // SAFETY: a block recorded with its class is the heap's.
                    unsafe { check::freeing(&mut self.pages, block, c, layout.size()) }
                {
                    self.fault = Some(fault);
                    return;
                }
                let page_addr = block.as_ptr() as usize & !(PAGE_SIZE - 1);
                let Some(id) = self.find_slab(page_addr) else {
                    debug_assert!(false, "freeing block from unknown slab {page_addr:#x}");
                    return;
                };

                let block_free = block.cast::<Free>();
                let (was_full, now_empty) = {
                    let s = self.slab_mut(id);
                    debug_assert_eq!(usize::from(s.class), c);
                    let was_full = s.free_head.is_none();
                    // SAFETY: the caller gives the block back, so the heap
                    // may write to it; it is aligned for `Free`.
                    unsafe { block_free.write(Free { next: s.free_head }) };
                    s.free_head = Some(block_free);
                    s.used = s.used.saturating_sub(1);
                    (was_full, s.used == 0)
                };
                #[cfg(feature = "diag")]
                {
                    // SAFETY: the block was checked and is now free.
                    unsafe { check::freed(&mut self.pages, block, c) };
                    self.in_use[c] = self.in_use[c].saturating_sub(1);
                }

                if now_empty {
                    if !was_full {
                        self.unlink_partial(c, id);
                    }
                    if self.empty[c] == NONE {
                        self.empty[c] = id;
                    } else {
                        self.unlink_hash(id, page_addr);
                        self.free_desc(id);
                        // SAFETY: `page_addr` is a non-null page address from `pages.alloc(1)`.
                        let page_ptr = unsafe { NonNull::new_unchecked(page_addr as *mut u8) };
                        #[cfg(feature = "diag")]
                        check::slab_freed(&mut self.pages, page_ptr, c);
                        self.pages.free(page_ptr, 1);
                    }
                } else if was_full {
                    self.link_partial(c, id);
                }
            }

            None => {
                #[cfg(feature = "diag")]
                if let Err(fault) = check::pages_freed(&mut self.pages, block, pages_for(layout)) {
                    self.fault = Some(fault);
                    return;
                }
                #[cfg(feature = "diag")]
                {
                    self.pages_in_use = self.pages_in_use.saturating_sub(pages_for(layout));
                }
                self.pages.free(block, pages_for(layout));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::alloc;
    #[cfg(not(feature = "diag"))]
    use std::alloc::dealloc;
    use std::vec::Vec;

    /// Pages from the host allocator, counted.
    #[derive(Default)]
    struct HostPages {
        live: Vec<(usize, usize)>,
        limit: usize,
        /// The start of the pages the heap check's tests use, and their
        /// records.
        #[cfg(feature = "diag")]
        base: usize,
        #[cfg(feature = "diag")]
        records: Vec<u32>,
    }

    /// The pages that the heap check's tests take their pages from.
    #[cfg(feature = "diag")]
    const ARENA_PAGES: usize = 16;

    impl Pages for HostPages {
        fn alloc(&mut self, count: usize) -> Option<NonNull<u8>> {
            let used: usize = self.live.iter().map(|l| l.1).sum();
            if used + count > self.limit {
                return None;
            }
            #[cfg(feature = "diag")]
            {
                // Pages come from one range, which the records cover.
                let base = self.arena();
                let at = (0..=ARENA_PAGES - count).find(|&i| {
                    let (s, e) = (base + i * PAGE_SIZE, base + (i + count) * PAGE_SIZE);
                    self.live
                        .iter()
                        .all(|&(l, n)| l + n * PAGE_SIZE <= s || e <= l)
                })?;
                self.live.push((base + at * PAGE_SIZE, count));
                NonNull::new((base + at * PAGE_SIZE) as *mut u8)
            }

            #[cfg(not(feature = "diag"))]
            {
                let layout = Layout::from_size_align(count * PAGE_SIZE, PAGE_SIZE).unwrap();
                // SAFETY: the layout has a nonzero size.
                let p = NonNull::new(unsafe { alloc(layout) })?;
                self.live.push((p.as_ptr() as usize, count));
                Some(p)
            }
        }
        fn free(&mut self, start: NonNull<u8>, count: usize) {
            let i = self
                .live
                .iter()
                .position(|&l| l == (start.as_ptr() as usize, count))
                .expect("freeing pages that were not allocated");
            self.live.remove(i);
            #[cfg(not(feature = "diag"))]
            {
                let layout = Layout::from_size_align(count * PAGE_SIZE, PAGE_SIZE).unwrap();
                // SAFETY: the pages came from `alloc` with this layout.
                unsafe { dealloc(start.as_ptr(), layout) };
            }
        }

        #[cfg(feature = "diag")]
        fn records(&mut self) -> (usize, &mut [u32]) {
            let base = self.arena();
            (base, &mut self.records)
        }
    }

    #[cfg(feature = "diag")]
    impl HostPages {
        /// The start of the pages that this heap check's test takes its
        /// pages from, leaked.
        fn arena(&mut self) -> usize {
            if self.base == 0 {
                let layout = Layout::from_size_align(ARENA_PAGES * PAGE_SIZE, PAGE_SIZE).unwrap();
                // SAFETY: the layout has a nonzero size.
                self.base = unsafe { alloc(layout) } as usize;
                self.records = std::vec![0; ARENA_PAGES];
            }
            self.base
        }
    }

    fn heap(limit: usize) -> Heap<HostPages> {
        Heap::new(HostPages {
            limit,
            ..HostPages::default()
        })
    }

    #[test]
    fn picks_size_classes() {
        let l = |size, align| Layout::from_size_align(size, align).unwrap();
        assert_eq!(class(l(1, 1)), Some(0));
        assert_eq!(class(l(17, 8)), Some(1));
        assert_eq!(class(l(8, 512)), Some(5));
        assert_eq!(class(l(2048, 8)), Some(7));
        assert_eq!(class(l(2049, 8)), None);
        assert_eq!(pages_for(l(4097, 8)), 2);
    }

    #[test]
    fn reuses_blocks_and_keeps_them_apart() {
        let mut h = heap(4);
        let l = Layout::from_size_align(24, 8).unwrap();
        let blocks: Vec<_> = (0..PAGE_SIZE / 32).map(|_| h.alloc(l).unwrap()).collect();
        assert_eq!(h.pages.live.len(), 1);
        let mut addresses: Vec<usize> = blocks.iter().map(|b| b.as_ptr() as usize).collect();
        addresses.sort();
        assert!(addresses.windows(2).all(|w| w[1] - w[0] >= 32));
        assert!(addresses.iter().all(|a| a % 32 == 0));
        let first = blocks[0];
        // SAFETY: each block came from this heap with `l`.
        unsafe { h.free(first, l) };
        assert_eq!(h.alloc(l), Some(first));
        // The class is exhausted, so a new page is taken.
        h.alloc(l).unwrap();
        assert_eq!(h.pages.live.len(), 2);
    }

    #[test]
    fn serves_large_blocks_from_pages() {
        let mut h = heap(3);
        let big = Layout::from_size_align(5000, 4096).unwrap();
        let b = h.alloc(big).unwrap();
        assert_eq!(b.as_ptr() as usize % PAGE_SIZE, 0);
        assert_eq!(h.alloc(big), None);
        // SAFETY: the block came from this heap with `big`.
        unsafe { h.free(b, big) };
        assert!(h.pages.live.is_empty());
        assert_eq!(h.alloc(Layout::from_size_align(8, 8192).unwrap()), None);
    }

    #[test]
    fn reclaims_empty_slabs_keeping_one_cached() {
        let mut h = heap(10);
        let l = Layout::from_size_align(1024, 8).unwrap();
        let blocks: Vec<_> = (0..16).map(|_| h.alloc(l).unwrap()).collect();
        // 4 blocks per 4 KiB page -> 4 slab pages allocated.
        assert_eq!(h.pages.live.len(), 4);
        for b in blocks {
            // SAFETY: each block came from `h` with `l`.
            unsafe { h.free(b, l) };
        }
        // All excess empty slabs returned, at most 1 empty slab cached.
        assert_eq!(h.pages.live.len(), 1);
    }

    #[cfg(not(feature = "diag"))]
    #[test]
    fn overflows_inline_slab_descriptors_and_reclaims() {
        let mut h = heap(40);
        let l = Layout::from_size_align(2048, 8).unwrap();
        let blocks: Vec<_> = (0..48).map(|_| h.alloc(l).unwrap()).collect();
        // 24 slab pages + 1 metadata directory page + 1 metadata page.
        assert!(h.pages.live.len() >= 26);
        for b in blocks {
            // SAFETY: each block came from `h` with `l`.
            unsafe { h.free(b, l) };
        }
        // 1 cached empty slab + 1 retained directory page + 1 metadata page.
        assert_eq!(h.pages.live.len(), 3);
    }

    #[cfg(feature = "diag")]
    mod check {
        use super::*;

        fn small() -> Layout {
            Layout::from_size_align(40, 8).unwrap()
        }

        #[test]
        fn finds_a_double_free() {
            let mut h = heap(4);
            let b = h.alloc(small()).unwrap();
            // SAFETY: the block came from this heap with this layout; the
            // second free is the fault under test, which the check stops.
            unsafe {
                h.free(b, small());
                h.free(b, small());
            }
            let f = h.fault.take().unwrap();
            assert_eq!(
                (f.what, f.block),
                ("freeing a block twice", b.as_ptr() as usize)
            );
            assert_eq!(h.alloc(small()), Some(b));
            assert_eq!(h.fault, None);
        }

        #[test]
        fn finds_a_write_after_free() {
            let mut h = heap(4);
            let b = h.alloc(small()).unwrap();
            // SAFETY: as above; the write after the free is the fault
            // under test.
            unsafe {
                h.free(b, small());
                b.cast::<u64>().add(3).write(7);
            }
            assert_eq!(h.alloc(small()), None);
            let f = h.fault.take().unwrap();
            assert_eq!(f.what, "a freed block was written after its free");
            assert_eq!((f.block, f.offset, f.found), (b.as_ptr() as usize, 24, 7));
            assert!(f.to_string().contains("0x7 at offset 24"));
        }

        #[test]
        fn finds_frees_with_another_size() {
            let mut h = heap(4);
            let b = h.alloc(small()).unwrap();
            // SAFETY: the free with the wrong layout is the fault under
            // test, which the check stops.
            unsafe { h.free(b, Layout::from_size_align(100, 8).unwrap()) };
            assert!(
                h.fault
                    .take()
                    .unwrap()
                    .what
                    .starts_with("freeing a block that")
            );
            let big = Layout::from_size_align(2 * PAGE_SIZE, 8).unwrap();
            let p = h.alloc(big).unwrap();
            // SAFETY: as above.
            unsafe { h.free(p, Layout::from_size_align(PAGE_SIZE, 8).unwrap()) };

            assert!(
                h.fault
                    .take()
                    .unwrap()
                    .what
                    .starts_with("freeing whole pages")
            );
            // SAFETY: the block came from this heap with `big`.
            unsafe { h.free(p, big) };
            assert_eq!(h.fault, None);
        }

        #[test]
        fn finds_a_damaged_free_list() {
            let mut h = heap(4);
            let a = h.alloc(small()).unwrap();
            let big = h
                .alloc(Layout::from_size_align(PAGE_SIZE, 8).unwrap())
                .unwrap();
            // SAFETY: the block came from this heap with this layout; the
            // link written after its free is the fault under test.
            unsafe {
                h.free(a, small());
                a.cast::<usize>().write(big.as_ptr() as usize);
            }
            assert_eq!(h.alloc(small()), Some(a));
            assert_eq!(h.alloc(small()), None);
            let f = h.fault.take().unwrap();
            assert_eq!(f.what, "a free list leads to a block that is not free");
            assert_eq!(f.block, big.as_ptr() as usize);
        }
    }
}
