//! Allocating ranges of an address space.

use core::fmt;
use core::ptr::NonNull;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The range overlaps a range that is already free, or lies outside
    /// the managed space.
    NotAllocated { start: u64, size: u64 },
    /// Freeing the range needs room for another free range, and there is
    /// no memory for more.
    NoMemory,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotAllocated { start, size } => {
                write!(
                    f,
                    "the range of {size:#x} bytes at {start:#x} is not allocated"
                )
            }

            Error::NoMemory => write!(f, "no memory for more free ranges"),
        }
    }
}

/// Room for free ranges, each its start and end.
pub type Slots = NonNull<(u64, u64)>;

/// Where a [`Ranges`] keeps its free ranges once they are more than fit
/// in it: room that it takes, twice as large each time, as it needs.
pub trait Room {
    /// What gives room back.
    type Handle: Copy;
    /// Room for `count` free ranges, or `None` without memory.
    fn take(count: usize) -> Option<(Slots, Self::Handle)>;

    /// Gives back the room for `count` free ranges that `take` gave with
    /// `handle`.
    ///
    /// # Safety
    ///
    /// Nothing may use the room any more.
    unsafe fn give(handle: Self::Handle, count: usize);
}

/// How many free ranges fit in a [`Ranges`] itself.
pub const INLINE: usize = 64;

/// The free ranges of the space `[start, end)`, kept sorted and merged
/// with their neighbours: in the ranges themselves while they fit, and
/// then in room from `R`, so that there can be as many as the space has
/// holes while there is memory.
pub struct Ranges<R: Room> {
    start: u64,

    end: u64,
    /// Start and end of each free range, while they fit.
    inline: [(u64, u64); INLINE],
    /// The room taken once they no longer fit.
    room: Option<Taken<R::Handle>>,
    len: usize,
}

/// Room that a [`Ranges`] took, its handle and how many ranges fit in it.
struct Taken<H> {
    slots: Slots,
    handle: H,
    count: usize,
}

// SAFETY: the room belongs to the ranges alone.
unsafe impl<R: Room> Send for Ranges<R> where R::Handle: Send {}

impl<R: Room> Ranges<R> {
    /// A space whose addresses are all free.
    pub const fn new(start: u64, end: u64) -> Self {
        let mut inline = [(0, 0); INLINE];
        let len = if start < end {
            inline[0] = (start, end);
            1
        } else {
            0
        };

        Ranges {
            start,
            end,
            inline,
            room: None,
            len,
        }
    }

    /// A space whose addresses are all free but those from `hole_start` to
    /// `hole_end`, which are never allocated.
    pub const fn with_hole(start: u64, end: u64, hole_start: u64, hole_end: u64) -> Self {
        let mut inline = [(0, 0); INLINE];
        let mut len = 0;
        if start < hole_start && hole_start <= end {
            inline[len] = (start, hole_start);
            len += 1;
        }

        if start <= hole_end && hole_end < end {
            inline[len] = (hole_end, end);
            len += 1;
        }
        Ranges {
            start,
            end,
            inline,
            room: None,
            len,
        }
    }

    /// Where the free ranges are, with room for as many as fit.
    fn slots(&self) -> &[(u64, u64)] {
        let Some(taken) = &self.room else {
            return &self.inline;
        };
        // SAFETY: the room holds `count` ranges, and only these ranges use
        // it.
        unsafe { core::slice::from_raw_parts(taken.slots.as_ptr(), taken.count) }
    }

    fn slots_mut(&mut self) -> &mut [(u64, u64)] {
        let Some(taken) = &self.room else {
            return &mut self.inline;
        };
        // SAFETY: as in `slots`.
        unsafe { core::slice::from_raw_parts_mut(taken.slots.as_ptr(), taken.count) }
    }

    /// Makes room for one more free range if none is left: false when
    /// there is no memory for it.
    fn make_room(&mut self) -> bool {
        let count = self.slots().len();
        if self.len < count {
            return true;
        }

        let Some((room, handle)) = R::take(2 * count) else {
            return false;
        };
        // SAFETY: the new room holds twice as many ranges as the old, and
        // nothing else uses it.
        unsafe { core::ptr::copy_nonoverlapping(self.slots().as_ptr(), room.as_ptr(), self.len) };

        let taken = Taken {
            slots: room,
            handle,
            count: 2 * count,
        };
        if let Some(old) = self.room.replace(taken) {
            // SAFETY: the ranges moved out of the old room.
            unsafe { R::give(old.handle, old.count) };
        }
        true
    }

    /// Allocates `size` bytes starting at a multiple of `align`, a power of
    /// two, from the lowest free range that has room.
    pub fn alloc(&mut self, size: u64, align: u64) -> Option<u64> {
        if size == 0 || !align.is_power_of_two() {
            return None;
        }

        for i in 0..self.len {
            let (start, end) = self.slots()[i];
            let Some(at) = start.checked_next_multiple_of(align) else {
                continue;
            };
            if at.checked_add(size).is_none_or(|e| e > end) {
                continue;
            }
            let after = (at + size, end);

            match (at > start, after.0 < end) {
                (false, false) => self.remove(i),
                (false, true) => self.slots_mut()[i] = after,
                (true, false) => self.slots_mut()[i].1 = at,

                (true, true) => {
                    if !self.make_room() {
                        // No room to split; try another range.
                        continue;
                    }
                    self.slots_mut()[i].1 = at;
                    self.insert(i + 1, after);
                }
            }

            return Some(at);
        }
        None
    }

    /// Returns `size` bytes at `start` to the free ranges.
    pub fn free(&mut self, start: u64, size: u64) -> Result<(), Error> {
        let bad = Error::NotAllocated { start, size };
        let end = start.checked_add(size).ok_or(bad)?;
        if size == 0 || start < self.start || end > self.end {
            return Err(bad);
        }

        let free = &self.slots()[..self.len];
        // The first free range that starts at or after `end`.
        let i = free.partition_point(|&(s, _)| s < end);
        if i > 0 && free[i - 1].1 > start {
            return Err(bad);
        }
        let joins_left = i > 0 && free[i - 1].1 == start;
        let joins_right = i < self.len && free[i].0 == end;

        match (joins_left, joins_right) {
            (true, true) => {
                let right = self.slots()[i].1;
                self.slots_mut()[i - 1].1 = right;
                self.remove(i);
            }
            (true, false) => self.slots_mut()[i - 1].1 = end,
            (false, true) => self.slots_mut()[i].0 = start,

            (false, false) => {
                if !self.make_room() {
                    return Err(Error::NoMemory);
                }
                self.insert(i, (start, end));
            }
        }
        Ok(())
    }

    /// The number of free ranges.
    pub fn count(&self) -> usize {
        self.len
    }

    /// In the diagnostic build, the bytes of the free ranges.
    #[cfg(feature = "diag")]
    pub fn free_bytes(&self) -> u64 {
        self.slots()[..self.len].iter().map(|(s, e)| e - s).sum()
    }

    fn remove(&mut self, i: usize) {
        let len = self.len;
        self.slots_mut().copy_within(i + 1..len, i);
        self.len -= 1;
    }

    /// Inserts `range` at `i`, where `make_room` made room.
    fn insert(&mut self, i: usize, range: (u64, u64)) {
        let len = self.len;
        let slots = self.slots_mut();
        slots.copy_within(i..len, i + 1);
        slots[i] = range;
        self.len += 1;
    }
}

impl<R: Room> Drop for Ranges<R> {
    fn drop(&mut self) {
        if let Some(taken) = self.room.take() {
            // SAFETY: the ranges go, and nothing else uses their room.
            unsafe { R::give(taken.handle, taken.count) };
        }
    }
}

/// Room for free ranges in runs of frames from the frame allocator, which
/// the kernel reaches without mapping them: for the ranges of the kernel's
/// dynamic region, where the heap maps its pages.
pub struct FrameRoom;

impl FrameRoom {
    /// The frames of room for `count` free ranges.
    fn frames(count: usize) -> u64 {
        (count * size_of::<(u64, u64)>()).div_ceil(crate::heap::PAGE_SIZE) as u64
    }
}

impl Room for FrameRoom {
    /// The run's physical address.
    type Handle = u64;

    fn take(count: usize) -> Option<(Slots, u64)> {
        let frames = FrameRoom::frames(count);
        let phys = crate::frames::FRAMES
            .lock()
            .as_mut()?
            .alloc_contiguous(frames, 1, u64::MAX)?;
        let room = NonNull::new(crate::arch::frame_address(phys) as *mut (u64, u64))?;
        Some((room, phys))
    }

    unsafe fn give(phys: u64, count: usize) {
        if let Some(frames) = crate::frames::FRAMES.lock().as_mut() {
            frames.free(phys, FrameRoom::frames(count));
        }
    }
}

/// A source of single 4 KiB pages for [`PagedRanges`].
pub trait FrameSource {
    /// Allocates one page, returning its writable virtual pointer and handle.
    fn alloc() -> Option<(NonNull<u8>, u64)>;
    /// Releases a page returned by `alloc`.
    ///
    /// # Safety
    ///
    /// Nothing may access the page afterwards.
    unsafe fn free(phys: u64);
}

impl FrameSource for FrameRoom {
    fn alloc() -> Option<(NonNull<u8>, u64)> {
        let phys = crate::frames::alloc_frame()?;
        let ptr = NonNull::new(crate::arch::frame_address(phys) as *mut u8)?;
        Some((ptr, phys))
    }

    unsafe fn free(phys: u64) {
        if let Some(frames) = crate::frames::FRAMES.lock().as_mut() {
            frames.free(phys, 1);
        }
    }
}

const CHUNK_CAP: usize = (crate::heap::PAGE_SIZE - 32) / size_of::<(u64, u64)>();

#[repr(C)]
struct Chunk {
    next: Option<NonNull<Chunk>>,
    prev: Option<NonNull<Chunk>>,
    phys: u64,
    len: usize,
    slots: [(u64, u64); CHUNK_CAP],
}

const _: () = assert!(size_of::<Chunk>() <= crate::heap::PAGE_SIZE);

/// Free ranges stored inline while small, spilling into a doubly-linked chain
/// of single 4 KiB frames (never requiring contiguous physical frames).
pub struct PagedRanges<F: FrameSource> {
    start: u64,
    end: u64,
    inline: [(u64, u64); INLINE],
    head: Option<NonNull<Chunk>>,
    len: usize,
    _source: core::marker::PhantomData<F>,
}

// SAFETY: chunks belong exclusively to this `PagedRanges`.
unsafe impl<F: FrameSource> Send for PagedRanges<F> {}

impl<F: FrameSource> PagedRanges<F> {
    pub const fn new(start: u64, end: u64) -> Self {
        let mut inline = [(0, 0); INLINE];
        let len = if start < end {
            inline[0] = (start, end);
            1
        } else {
            0
        };
        PagedRanges {
            start,
            end,
            inline,
            head: None,
            len,
            _source: core::marker::PhantomData,
        }
    }

    pub const fn with_hole(start: u64, end: u64, hole_start: u64, hole_end: u64) -> Self {
        let mut inline = [(0, 0); INLINE];
        let mut len = 0;
        if start < hole_start && hole_start <= end {
            inline[len] = (start, hole_start);
            len += 1;
        }
        if start <= hole_end && hole_end < end {
            inline[len] = (hole_end, end);
            len += 1;
        }
        PagedRanges {
            start,
            end,
            inline,
            head: None,
            len,
            _source: core::marker::PhantomData,
        }
    }

    pub fn count(&self) -> usize {
        self.len
    }

    #[cfg(feature = "diag")]
    pub fn free_bytes(&self) -> u64 {
        let mut total = 0u64;
        let Some(mut cur) = self.head else {
            for &(s, e) in &self.inline[..self.len] {
                total += e - s;
            }
            return total;
        };
        loop {
            // SAFETY: owned chunk chain.
            let c = unsafe { cur.as_ref() };
            for &(s, e) in &c.slots[..c.len] {
                total += e - s;
            }
            match c.next {
                Some(n) => cur = n,
                None => return total,
            }
        }
    }

    fn alloc_chunk() -> Option<NonNull<Chunk>> {
        let (ptr, phys) = F::alloc()?;
        let chunk = ptr.cast::<Chunk>();
        // SAFETY: `ptr` is a fresh page at least `size_of::<Chunk>()`.
        unsafe {
            chunk.write(Chunk {
                next: None,
                prev: None,
                phys,
                len: 0,
                slots: [(0, 0); CHUNK_CAP],
            });
        }
        Some(chunk)
    }

    fn spill(&mut self) -> bool {
        if self.head.is_some() {
            return true;
        }
        let Some(mut chunk) = Self::alloc_chunk() else {
            return false;
        };
        // SAFETY: freshly allocated chunk.
        unsafe {
            let c = chunk.as_mut();
            c.slots[..self.len].copy_from_slice(&self.inline[..self.len]);
            c.len = self.len;
        }
        self.head = Some(chunk);
        true
    }

    fn split_chunk(mut chunk: NonNull<Chunk>) -> bool {
        let Some(mut right) = Self::alloc_chunk() else {
            return false;
        };
        // SAFETY: `chunk` and `right` are distinct valid chunks.
        unsafe {
            let c = chunk.as_mut();
            let r = right.as_mut();
            let mid = c.len / 2;
            let moved = c.len - mid;
            r.slots[..moved].copy_from_slice(&c.slots[mid..c.len]);
            r.len = moved;
            c.len = mid;
            r.next = c.next;
            r.prev = Some(chunk);
            if let Some(mut next) = c.next {
                next.as_mut().prev = Some(right);
            }
            c.next = Some(right);
        }
        true
    }

    fn unlink_if_empty(&mut self, chunk: NonNull<Chunk>) {
        // SAFETY: `chunk` belongs to `self.head`.
        let (len, prev, next, phys) = unsafe {
            let c = chunk.as_ref();
            (c.len, c.prev, c.next, c.phys)
        };
        if len != 0 {
            return;
        }
        // SAFETY: updating adjacent links inside our exclusive chain.
        unsafe {
            if let Some(mut p) = prev {
                p.as_mut().next = next;
            } else {
                self.head = next;
            }
            if let Some(mut n) = next {
                n.as_mut().prev = prev;
            }
            F::free(phys);
        }
    }

    fn remove_in_chunk(&mut self, mut chunk: NonNull<Chunk>, idx: usize) {
        // SAFETY: exclusive ownership.
        unsafe {
            let c = chunk.as_mut();
            c.slots.copy_within(idx + 1..c.len, idx);
            c.len -= 1;
        }
        self.len -= 1;
        self.unlink_if_empty(chunk);
    }

    fn insert_in_chunk(&mut self, chunk: NonNull<Chunk>, idx: usize, range: (u64, u64)) -> bool {
        // SAFETY: exclusive ownership.
        let (target, at) = unsafe {
            if chunk.as_ref().len == CHUNK_CAP {
                if !Self::split_chunk(chunk) {
                    return false;
                }
                let left_len = chunk.as_ref().len;
                if idx > left_len {
                    (chunk.as_ref().next.expect("just split"), idx - left_len)
                } else {
                    (chunk, idx)
                }
            } else {
                (chunk, idx)
            }
        };

        // SAFETY: `target` now has `len < CHUNK_CAP`.
        unsafe {
            let mut t = target;
            let c = t.as_mut();
            c.slots.copy_within(at..c.len, at + 1);
            c.slots[at] = range;
            c.len += 1;
        }
        self.len += 1;
        true
    }

    pub fn alloc(&mut self, size: u64, align: u64) -> Option<u64> {
        if size == 0 || !align.is_power_of_two() {
            return None;
        }
        if self.head.is_none() {
            for i in 0..self.len {
                let (start, end) = self.inline[i];
                let Some(at) = start.checked_next_multiple_of(align) else {
                    continue;
                };
                if at.checked_add(size).is_none_or(|e| e > end) {
                    continue;
                }
                let after = (at + size, end);
                match (at > start, after.0 < end) {
                    (false, false) => {
                        self.inline.copy_within(i + 1..self.len, i);
                        self.len -= 1;
                    }

                    (false, true) => self.inline[i] = after,
                    (true, false) => self.inline[i].1 = at,
                    (true, true) => {
                        if self.len < INLINE {
                            self.inline[i].1 = at;
                            self.inline.copy_within(i + 1..self.len, i + 2);
                            self.inline[i + 1] = after;
                            self.len += 1;
                        } else if self.spill() {
                            let head = self.head.expect("just spilled");
                            // SAFETY: `head` holds the exact inline entries.
                            unsafe { (*head.as_ptr()).slots[i].1 = at };
                            if !self.insert_in_chunk(head, i + 1, after) {
                                // SAFETY: `head` is owned and `i < len`; rollback the split end.
                                unsafe { (*head.as_ptr()).slots[i].1 = end };
                                continue;
                            }
                        } else {
                            continue;
                        }
                    }
                }
                return Some(at);
            }
            return None;
        }

        let mut cur = self.head;
        while let Some(mut chunk) = cur {
            // SAFETY: owned chunk.
            let (len, next) = unsafe {
                let c = chunk.as_ref();
                (c.len, c.next)
            };
            for i in 0..len {
                // SAFETY: `i < len`.
                let (start, end) = unsafe { chunk.as_ref().slots[i] };
                let Some(at) = start.checked_next_multiple_of(align) else {
                    continue;
                };
                if at.checked_add(size).is_none_or(|e| e > end) {
                    continue;
                }

                let after = (at + size, end);
                match (at > start, after.0 < end) {
                    (false, false) => self.remove_in_chunk(chunk, i),
                    (false, true) => {
                        // SAFETY: `i < len`.
                        unsafe { chunk.as_mut().slots[i] = after };
                    }
                    (true, false) => {
                        // SAFETY: `i < len`.
                        unsafe { chunk.as_mut().slots[i].1 = at };
                    }
                    (true, true) => {
                        // SAFETY: `i < len`.
                        unsafe { chunk.as_mut().slots[i].1 = at };
                        if !self.insert_in_chunk(chunk, i + 1, after) {
                            // SAFETY: `chunk` is owned and `i < len`; rollback the split end.
                            unsafe { chunk.as_mut().slots[i].1 = end };
                            continue;
                        }
                    }
                }
                return Some(at);
            }
            cur = next;
        }
        None
    }

    pub fn free(&mut self, start: u64, size: u64) -> Result<(), Error> {
        let bad = Error::NotAllocated { start, size };
        let end = start.checked_add(size).ok_or(bad)?;
        if size == 0 || start < self.start || end > self.end {
            return Err(bad);
        }
        if self.head.is_none() {
            let i = self.inline[..self.len].partition_point(|&(s, _)| s < end);
            if i > 0 && self.inline[i - 1].1 > start {
                return Err(bad);
            }
            let joins_left = i > 0 && self.inline[i - 1].1 == start;
            let joins_right = i < self.len && self.inline[i].0 == end;
            match (joins_left, joins_right) {
                (true, true) => {
                    let right = self.inline[i].1;
                    self.inline[i - 1].1 = right;
                    self.inline.copy_within(i + 1..self.len, i);
                    self.len -= 1;
                }

                (true, false) => self.inline[i - 1].1 = end,
                (false, true) => self.inline[i].0 = start,
                (false, false) => {
                    if self.len < INLINE {
                        self.inline.copy_within(i..self.len, i + 1);
                        self.inline[i] = (start, end);
                        self.len += 1;
                    } else if self.spill() {
                        let head = self.head.expect("just spilled");
                        if !self.insert_in_chunk(head, i, (start, end)) {
                            return Err(Error::NoMemory);
                        }
                    } else {
                        return Err(Error::NoMemory);
                    }
                }
            }
            return Ok(());
        }

        // Find the chunk containing the insertion point (first range with s >= end).
        let mut target = self.head.expect("head present");
        let pos;
        let mut prev_ref: Option<(NonNull<Chunk>, usize)> = None;
        loop {
            // SAFETY: owned chunk.
            let (len, next) = unsafe {
                let c = target.as_ref();
                (c.len, c.next)
            };

            // SAFETY: `target` is an owned chunk and `len == target.len`.
            let idx = unsafe { target.as_ref().slots[..len].partition_point(|&(s, _)| s < end) };
            if idx < len {
                pos = idx;
                if idx > 0 {
                    prev_ref = Some((target, idx - 1));
                }
                break;
            }
            if len > 0 {
                prev_ref = Some((target, len - 1));
            }
            match next {
                Some(n) => target = n,
                None => {
                    pos = len;
                    break;
                }
            }
        }

        // SAFETY: `target` is an owned chunk.
        let right_ref = unsafe { (pos < target.as_ref().len).then_some((target, pos)) };
        if let Some((pc, pi)) = prev_ref {
            // SAFETY: valid chunk and index.
            if unsafe { pc.as_ref().slots[pi].1 } > start {
                return Err(bad);
            }
        }
        // SAFETY: `prev_ref` and `right_ref` hold owned chunks and valid slot indices.
        let joins_left =
            prev_ref.is_some_and(|(pc, pi)| unsafe { pc.as_ref().slots[pi].1 == start });
        // SAFETY: `right_ref` holds an owned chunk and a valid slot index.
        let joins_right =
            right_ref.is_some_and(|(rc, ri)| unsafe { rc.as_ref().slots[ri].0 == end });
        match (joins_left, joins_right) {
            (true, true) => {
                let (mut pc, pi) = prev_ref.expect("left");
                let (rc, ri) = right_ref.expect("right");
                // SAFETY: valid chunks and indices.
                let right_end = unsafe { rc.as_ref().slots[ri].1 };

                // SAFETY: `pc` is an owned chunk with valid index `pi`, and `right_end` was copied.
                unsafe { pc.as_mut().slots[pi].1 = right_end };
                self.remove_in_chunk(rc, ri);
            }
            (true, false) => {
                let (mut pc, pi) = prev_ref.expect("left");
                // SAFETY: valid chunk and index.
                unsafe { pc.as_mut().slots[pi].1 = end };
            }
            (false, true) => {
                let (mut rc, ri) = right_ref.expect("right");
                // SAFETY: valid chunk and index.
                unsafe { rc.as_mut().slots[ri].0 = start };
            }
            (false, false) => {
                if !self.insert_in_chunk(target, pos, (start, end)) {
                    return Err(Error::NoMemory);
                }
            }
        }
        Ok(())
    }
}

impl<F: FrameSource> Drop for PagedRanges<F> {
    fn drop(&mut self) {
        let mut cur = self.head.take();
        while let Some(chunk) = cur {
            // SAFETY: exclusive ownership during drop.
            let (next, phys) = unsafe {
                let c = chunk.as_ref();
                (c.next, c.phys)
            };
            // SAFETY: freeing owned chunk page.
            unsafe { F::free(phys) };
            cur = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::Layout;
    use std::cell::Cell;

    std::thread_local! {
        static NO_MEMORY: Cell<bool> = const { Cell::new(false) };
    }

    /// Room on the heap, which this thread can make run out.
    struct HeapRoom;

    impl Room for HeapRoom {
        type Handle = Slots;

        fn take(count: usize) -> Option<(Slots, Self::Handle)> {
            if NO_MEMORY.get() {
                return None;
            }
            let layout = Layout::array::<(u64, u64)>(count).ok()?;
            // SAFETY: the layout is not empty.
            let room = NonNull::new(unsafe { std::alloc::alloc(layout) }.cast())?;
            Some((room, room))
        }

        unsafe fn give(room: Self::Handle, count: usize) {
            let layout = Layout::array::<(u64, u64)>(count).unwrap();
            // SAFETY: the room came from the heap with this layout.
            unsafe { std::alloc::dealloc(room.as_ptr().cast(), layout) };
        }
    }

    type Ranges = super::Ranges<HeapRoom>;

    #[test]
    fn allocates_aligned_ranges_and_merges_on_free() {
        let mut r = Ranges::new(0x1000, 0x10_0000);
        assert_eq!(r.alloc(0x2000, 0x1000), Some(0x1000));
        assert_eq!(r.alloc(0x1000, 0x1_0000), Some(0x1_0000));
        // The gap below the aligned range stays free and is used first.
        assert_eq!(r.count(), 2);

        assert_eq!(r.alloc(0x1000, 0x1000), Some(0x3000));
        r.free(0x1000, 0x2000).unwrap();
        r.free(0x1_0000, 0x1000).unwrap();
        r.free(0x3000, 0x1000).unwrap();
        assert_eq!(r.count(), 1);
        assert_eq!(r.alloc(0xF_F000, 0x1000), Some(0x1000));
        assert_eq!(r.alloc(0x1000, 0x1000), None);
    }

    #[test]
    fn never_allocates_the_hole() {
        let mut r = Ranges::with_hole(0x1000, 0x10_0000, 0x4000, 0x8000);
        assert_eq!(r.count(), 2);
        assert_eq!(r.alloc(0x4000, 0x1000), Some(0x8000));
        assert_eq!(r.alloc(0x3000, 0x1000), Some(0x1000));
        assert_eq!(r.alloc(0x1000, 0x1000), Some(0xC000));
        r.free(0x8000, 0x4000).unwrap();
        r.free(0x1000, 0x3000).unwrap();

        r.free(0xC000, 0x1000).unwrap();
        assert_eq!(r.count(), 2);
        // Room only across the hole.
        assert_eq!(r.alloc(0xF_9000, 0x1000), None);
        assert_eq!(r.alloc(0xF_8000, 0x1000), Some(0x8000));
        // A hole at either end leaves one range.
        assert_eq!(Ranges::with_hole(0, 0x10, 0, 0x8).count(), 1);
        assert_eq!(Ranges::with_hole(0, 0x10, 0x8, 0x10).count(), 1);
    }

    #[test]
    fn refuses_bad_frees() {
        let mut r = Ranges::new(0x1000, 0x10_0000);
        let a = r.alloc(0x4000, 0x1000).unwrap();
        let bad = |start, size| Err(Error::NotAllocated { start, size });
        assert_eq!(r.free(a + 0x3000, 0x2000), bad(a + 0x3000, 0x2000));
        assert_eq!(r.free(0, 0x1000), bad(0, 0x1000));
        assert_eq!(r.free(a, 0), bad(a, 0));
        assert_eq!(r.free(u64::MAX, 2), bad(u64::MAX, 2));
        r.free(a, 0x4000).unwrap();
        assert_eq!(r.free(a, 0x1000), bad(a, 0x1000));
    }

    /// Far more holes than the ranges have room for in themselves: every
    /// free is kept, and they all merge again.
    #[test]
    fn keeps_as_many_free_ranges_as_there_are_holes() {
        const PAGES: u64 = 4096;
        let mut r = Ranges::new(0, PAGES * 0x1000);
        let pages: Vec<u64> = (0..PAGES)
            .map(|_| r.alloc(0x1000, 0x1000).unwrap())
            .collect();
        for &page in pages.iter().step_by(2) {
            r.free(page, 0x1000).unwrap();
        }

        assert_eq!(r.count(), PAGES as usize / 2);
        // The lowest hole is used first.
        assert_eq!(r.alloc(0x1000, 0x1000), Some(0));
        r.free(0, 0x1000).unwrap();
        for &page in pages.iter().skip(1).step_by(2) {
            r.free(page, 0x1000).unwrap();
        }
        assert_eq!(r.count(), 1);
        assert_eq!(r.alloc(PAGES * 0x1000, 0x1000), Some(0));
    }

    /// Without memory for more room, a free that needs another range
    /// fails and a split is skipped, as when there was no more room.
    #[test]
    fn needs_memory_only_for_more_room() {
        let mut r = Ranges::new(0, 0x100_0000);
        assert_eq!(r.alloc(0x100_0000, 1), Some(0));

        // Free ranges of three pages, each after a page in use.
        for i in 0..INLINE as u64 {
            r.free(i * 0x4000 + 0x1000, 0x3000).unwrap();
        }
        NO_MEMORY.set(true);
        let next = INLINE as u64 * 0x4000;
        assert_eq!(r.free(next + 0x2000, 0x1000), Err(Error::NoMemory));

        // Freeing next to a free range needs no more room.
        r.free(next, 0x1000).unwrap();
        assert_eq!(r.count(), INLINE);
        // Each range has an aligned page only in its middle, which splits
        // it.
        assert_eq!(r.alloc(0x1000, 0x2000), None);

        NO_MEMORY.set(false);
        assert_eq!(r.alloc(0x1000, 0x2000), Some(0x2000));
        assert_eq!(r.count(), INLINE + 1);
        r.free(next + 0x2000, 0x1000).unwrap();
        assert_eq!(r.count(), INLINE + 2);
    }

    struct HostFrameSource;
    std::thread_local! {
        static LIVE_FRAMES: Cell<usize> = const { Cell::new(0) };
    }
    impl FrameSource for HostFrameSource {
        fn alloc() -> Option<(NonNull<u8>, u64)> {
            if NO_MEMORY.get() {
                return None;
            }
            let layout =
                Layout::from_size_align(crate::heap::PAGE_SIZE, crate::heap::PAGE_SIZE).ok()?;
            // SAFETY: non-zero aligned layout.
            let ptr = NonNull::new(unsafe { std::alloc::alloc(layout) })?;
            LIVE_FRAMES.with(|n| n.set(n.get() + 1));
            Some((ptr, ptr.as_ptr() as u64))
        }
        unsafe fn free(phys: u64) {
            let layout =
                Layout::from_size_align(crate::heap::PAGE_SIZE, crate::heap::PAGE_SIZE).unwrap();
            // SAFETY: allocated by `alloc` with this layout.
            unsafe { std::alloc::dealloc(phys as *mut u8, layout) };
            LIVE_FRAMES.with(|n| n.set(n.get() - 1));
        }
    }

    #[test]
    fn paged_ranges_spill_split_merge_and_reclaim_chunks() {
        const PAGES: u64 = 4096;
        let before = LIVE_FRAMES.with(Cell::get);
        let mut r: PagedRanges<HostFrameSource> = PagedRanges::new(0, PAGES * 0x1000);
        let pages: Vec<u64> = (0..PAGES)
            .map(|_| r.alloc(0x1000, 0x1000).unwrap())
            .collect();
        for &page in pages.iter().step_by(2) {
            r.free(page, 0x1000).unwrap();
        }
        assert_eq!(r.count(), PAGES as usize / 2);
        assert!(LIVE_FRAMES.with(Cell::get) > before);
        assert_eq!(r.alloc(0x1000, 0x1000), Some(0));
        r.free(0, 0x1000).unwrap();
        for &page in pages.iter().skip(1).step_by(2) {
            r.free(page, 0x1000).unwrap();
        }
        assert_eq!(r.count(), 1);
        assert_eq!(r.alloc(PAGES * 0x1000, 0x1000), Some(0));
        assert_eq!(r.count(), 0);
        assert_eq!(LIVE_FRAMES.with(Cell::get), before);
    }

    #[test]
    fn paged_ranges_handles_hole_and_oom_cleanly() {
        let mut r: PagedRanges<HostFrameSource> =
            PagedRanges::with_hole(0x1000, 0x100_0000, 0x4000, 0x8000);
        assert_eq!(r.alloc(0x100_0000 - 0x8000, 0x1000), Some(0x8000));
        assert_eq!(r.alloc(0x3000, 0x1000), Some(0x1000));
        for i in 0..INLINE as u64 {
            r.free(0x8000 + i * 0x4000 + 0x1000, 0x3000).unwrap();
        }
        NO_MEMORY.set(true);
        let next = 0x8000 + INLINE as u64 * 0x4000;
        assert_eq!(r.free(next + 0x2000, 0x1000), Err(Error::NoMemory));
        assert_eq!(r.alloc(0x1000, 0x2000), None);
        NO_MEMORY.set(false);
        assert_eq!(r.alloc(0x1000, 0x2000), Some(0x8000 + 0x2000));
        assert_eq!(r.count(), INLINE + 1);
    }
}
