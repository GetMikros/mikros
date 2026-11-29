//! The kernel's pagers, as a system test: paged objects that a pager
//! thread of the test answers, the pager's operations on them, frames
//! lent to them, writebacks and discards, operations on large objects,
//! paged buffers as the outputs of calls, the access flag, the
//! operations that wait for calls writing to paged objects or for a
//! supply, and the faults on pages that cannot be supplied.

#![no_std]
#![no_main]

extern crate alloc;

use core::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use mikros_rt::Managed;
use mikros_rt::sys::{self, Handle};
use mikros_test::*;

mikros_rt::managed_main!(main);

fn main(m: &Managed) -> i64 {
    mikros_test::run(
        m,
        &[
            ("pagers", pagers),
            ("pager_operations", pager_operations),
            ("lending_frames", lending_frames),
            ("cloning_paged_objects", cloning_paged_objects),
            ("cloning_absent_pages", cloning_absent_pages),
            ("cloning_mapped_origin", cloning_mapped_origin),
            (
                "writes_wait_for_recorded_lent_pages",
                writes_wait_for_recorded_lent_pages,
            ),
            (
                "cloning_lent_pages_under_writes",
                cloning_lent_pages_under_writes,
            ),
            ("unreferenced_objects", unreferenced_objects),
            ("writebacks_and_discards", writebacks_and_discards),
            ("large_pager_operations", large_pager_operations),
            ("paged_outputs", paged_outputs),
            ("access_flag_cleared_on_entry", access_flag_cleared_on_entry),
            (
                "seal_and_revoke_wait_for_supply",
                seal_and_revoke_wait_for_supply,
            ),
            (
                "faults_on_failed_revoked_and_cut_pages",
                faults_on_failed_revoked_and_cut_pages,
            ),
            ("seal_waits_for_outputs", seal_waits_for_outputs),
            ("evict_waits_for_outputs", evict_waits_for_outputs),
            ("supply_waits_for_outputs", supply_waits_for_outputs),
            ("lend_waits_for_outputs", lend_waits_for_outputs),
            ("clone_waits_for_outputs", clone_waits_for_outputs),
            (
                "map_checks_again_after_waiting",
                map_checks_again_after_waiting,
            ),
        ],
    )
}

const IO: i64 = -28;

fn pager_op(pager: Handle, mem: Handle, op: u32, offset: u64, len: u64) -> i64 {
    // SAFETY: the call takes no pointers.
    unsafe { sys::pager_op(pager, mem, op, offset, len) }
}

/// A paged object requests each absent page once, from mappings and
/// system calls, and gets the frames its pager supplies.
fn pagers(s: &Own) -> Result {
    let (mut pager, mut port, mut mem) = (0, 0, 0);
    // SAFETY: the pointers are valid for the calls.
    unsafe {
        check("creating a pager", sys::pager_create(0, &mut pager))?;
        check("creating a port", sys::port_create(0, &mut port))?;
        let status = sys::pager_create_memory(pager, port, 5, 2 * PAGE_SIZE, 0, &mut mem);
        check("creating a paged object", status)?;
    }
    ensure("reporting the kind", u32_at(&info::<0x18>(mem, 4)?, 8) == 5)?;
    PAGER.store(u64::from(pager), Ordering::Release);
    spawn2(s, pager_thread, u64::from(port), u64::from(mem))?;
    let at = map(s.process, mem, 2 * PAGE_SIZE)?;
    // SAFETY: the mapping covers both pages; reading them waits for the

    // pager.
    let (first, second) = unsafe {
        (
            (at as *const [u8; 6]).read_volatile(),
            ((at + PAGE_SIZE) as *const [u8; 6]).read_volatile(),
        )
    };
    ensure(
        "supplying through faults",
        first == *b"page 0" && second == *b"page 1",
    )?;
    ensure(
        "reading through mem_read",
        mem_read_at::<6>(mem, PAGE_SIZE)? == *b"page 1",
    )?;
    // SAFETY: the mapping is writable.
    unsafe { (at as *mut u8).write_volatile(b'P') };
    ensure("keeping writes", mem_read_at::<6>(mem, 0)? == *b"Page 0")?;
    ensure(
        "requesting each page once",
        REQUESTS.load(Ordering::Acquire) == 2,
    )?;

    let source = create_memory(PAGE_SIZE)?;
    mem_write_at(source, 0, b"left")?;
    let (mut other, plain) = (0, create_memory(PAGE_SIZE)?);
    // SAFETY: the pointer is valid for the call.
    check("creating another pager", unsafe {
        sys::pager_create(0, &mut other)
    })?;
    // SAFETY: the calls take no pointers.
    unsafe {
        ensure(
            "needing its pager",
            sys::pager_supply(other, mem, 0, PAGE_SIZE, source, 0) == -13,
        )?;
        ensure(
            "needing a paged object",
            sys::pager_supply(pager, plain, 0, PAGE_SIZE, source, 0) == -2,
        )?;
        check(
            "supplying present pages",
            sys::pager_supply(pager, mem, 0, PAGE_SIZE, source, 0),
        )?;
    }

    ensure(
        "leaving present pages alone",
        mem_read_at::<6>(mem, 0)? == *b"Page 0",
    )?;
    ensure(
        "decommitting the source",
        mem_read_at::<4>(source, 0)? == [0; 4],
    )?;
    check("sealing a source", seal(plain, 8))?;
    // SAFETY: the call takes no pointers.
    let sealed = unsafe { sys::pager_supply(pager, mem, 0, PAGE_SIZE, plain, 0) };
    ensure("refusing a sealed source", sealed == -13)
}

/// Dirty tracking, writeback, eviction, failing, a pager's end and
/// revocation of paged objects.
fn pager_operations(s: &Own) -> Result {
    let size = 3 * PAGE_SIZE;
    let (pager, mem) = paged_object(s, 3, 2)?;
    ensure(
        "reporting dirty tracking",
        u32_at(&info::<0x18>(mem, 4)?, 0x0C) == 2,
    )?;
    for page in 0..3 {
        mem_read_at::<1>(mem, page * PAGE_SIZE)?;
    }
    ensure("supplying clean pages", dirty(pager, mem, size)?.1 == 0)?;
    mem_write_at(mem, PAGE_SIZE, b"w")?;
    let at = map(s.process, mem, size)?;
    // SAFETY: the mapping is writable.
    unsafe { ((at + 2 * PAGE_SIZE) as *mut u8).write_volatile(b'm') };
    let (ranges, count) = dirty(pager, mem, size)?;
    ensure(
        "tracking writes",
        count == 1 && ranges[..2] == [PAGE_SIZE, 2 * PAGE_SIZE],
    )?;

    check("beginning writeback", pager_op(pager, mem, 3, 0, size))?;
    ensure(
        "refusing an overlapping writeback",
        pager_op(pager, mem, 3, 0, size) == BAD_STATE,
    )?;
    ensure(
        "naming the range",
        pager_op(pager, mem, 4, 0, PAGE_SIZE) == BAD_STATE,
    )?;
    // SAFETY: the mapping is writable.
    unsafe { ((at + PAGE_SIZE) as *mut u8).write_volatile(b'n') };
    check("ending writeback", pager_op(pager, mem, 4, 0, size))?;
    let (ranges, count) = dirty(pager, mem, size)?;
    ensure(
        "keeping pages written meanwhile",
        count == 1 && ranges[..2] == [PAGE_SIZE, PAGE_SIZE],
    )?;
    check("beginning again", pager_op(pager, mem, 3, 0, size))?;
    check("aborting", pager_op(pager, mem, 5, 0, size))?;
    ensure("staying dirty", dirty(pager, mem, size)?.1 == 1)?;

    let before = REQUESTS.load(Ordering::Acquire);
    check("evicting", pager_op(pager, mem, 2, 0, size))?;
    ensure(
        "keeping dirty pages",
        mem_read_at::<1>(mem, PAGE_SIZE)? == *b"n",
    )?;
    ensure(
        "requesting evicted pages again",
        mem_read_at::<6>(mem, 0)? == *b"page 0",
    )?;
    ensure(
        "counting the request",
        REQUESTS.load(Ordering::Acquire) == before + 1,
    )?;
    ensure(
        "refusing other ops",
        pager_op(pager, mem, 7, 0, size) == -10,
    )?;

    // SAFETY: the call takes no pointers.
    check("revoking", unsafe { sys::pager_revoke(pager, mem) })?;
    // SAFETY: the call takes no pointers.
    check("revoking again", unsafe { sys::pager_revoke(pager, mem) })?;
    let mut byte = [0u8; 1];
    // SAFETY: the pointers describe `byte`.
    unsafe {
        ensure(
            "refusing reads",
            sys::mem_read(mem, 0, byte.as_mut_ptr(), 1) == -13,
        )?;
        ensure(
            "refusing writes",
            sys::mem_write(mem, 0, byte.as_ptr(), 1) == -13,
        )?;
        let mut out = 0;
        let status = sys::vm_map(s.process, PERM_READ, 0, mem, 0, PAGE_SIZE, &mut out);
        ensure("refusing mappings", status == -13)?;
    }

    let (pager, mem) = paged_object(s, 2, 0)?;
    check("failing a page", pager_op(pager, mem, 1, 0, PAGE_SIZE))?;
    // SAFETY: the pointers describe `byte`.
    ensure(
        "failing reads",
        unsafe { sys::mem_read(mem, 0, byte.as_mut_ptr(), 1) } == IO,
    )?;
    ensure(
        "needing dirty tracking",
        unsafe { sys::pager_query_dirty(pager, mem, 0, PAGE_SIZE, byte.as_mut_ptr(), 0, &mut 0) }
            == -2,
    )?;
    // SAFETY: the call takes no pointers.
    check("closing the pager", unsafe { sys::handle_close(pager) })?;
    // SAFETY: the pointers describe `byte`.
    ensure(
        "failing without a pager",
        unsafe { sys::mem_read(mem, PAGE_SIZE, byte.as_mut_ptr(), 1) } == IO,
    )
}

/// A paged object is unreferenced while only handles with `MANAGE` refer
/// to it: a handle without it, in the table, and a mapping, each end that.
fn unreferenced_objects(s: &Own) -> Result {
    const UNREFERENCED: u32 = 1 << 8;
    const READ: u32 = 1 << 2;
    const MAP: u32 = 1 << 5;
    let (mut pager, mut port, mut mem) = (0, 0, 0);
    // SAFETY: the pointers are valid for the calls.
    unsafe {
        check("creating a pager", sys::pager_create(0, &mut pager))?;
        check("creating a port", sys::port_create(0, &mut port))?;
        let status = sys::pager_create_memory(pager, port, 1, PAGE_SIZE, 0, &mut mem);
        check("creating a paged object", status)?;
    }

    ensure(
        "starting unreferenced",
        wait(mem, UNREFERENCED, 0).0 == mikros_rt::OK,
    )?;
    let mut view = 0;
    // SAFETY: the pointer is valid for the call.
    check("duplicating without MANAGE", unsafe {
        sys::handle_duplicate(mem, READ | MAP, &mut view)
    })?;
    ensure(
        "referenced by a handle",
        wait(mem, UNREFERENCED, 0).0 == TIMED_OUT,
    )?;
    let mut at = 0;
    // SAFETY: the pointer is valid for the call.
    check("mapping", unsafe {
        sys::vm_map(s.process, PERM_READ, 0, view, 0, PAGE_SIZE, &mut at)
    })?;

    // SAFETY: closing takes no pointers.
    check("closing the handle", unsafe { sys::handle_close(view) })?;
    ensure(
        "referenced by a mapping",
        wait(mem, UNREFERENCED, 0).0 == TIMED_OUT,
    )?;
    // SAFETY: unmapping takes no pointers.
    check("unmapping", unsafe {
        sys::vm_unmap(s.process, at, PAGE_SIZE)
    })?;
    ensure(
        "unreferenced again",
        wait(mem, UNREFERENCED, 0).0 == mikros_rt::OK,
    )?;

    // A wait for the signal that starts before the last use ends is woken
    // by it.
    // SAFETY: the pointer is valid for the call.
    check("duplicating again", unsafe {
        sys::handle_duplicate(mem, READ | MAP, &mut view)
    })?;
    // SAFETY: closing takes no pointers.
    check("closing the duplicate", unsafe { sys::handle_close(view) })?;
    ensure(
        "unreferenced after the last handle",
        wait(mem, UNREFERENCED, 0).0 == mikros_rt::OK,
    )?;
    // SAFETY: closing takes no pointers.
    check("closing the object", unsafe { sys::handle_close(mem) })
}

/// `pager_lend` makes absent pages of a paged object use the frames of an
/// anonymous object, which keeps them: writes through either show in
/// both, lent pages are clean, a clone copies them, the source takes no
/// write seal while they are lent, the frames stay while lent even when
/// the source goes, eviction ends the lend so that the
/// page is requested again, and a sealed source or a revoked object is
/// refused.
fn lending_frames(s: &Own) -> Result {
    let (pager, mem) = paged_object(s, 2, 2)?;
    let source = create_memory(2 * PAGE_SIZE)?;
    mem_write_at(source, 0, b"lent 0")?;
    mem_write_at(source, PAGE_SIZE, b"lent 1")?;
    let before = REQUESTS.load(Ordering::Acquire);
    // SAFETY: the call takes no pointers.
    check("lending", unsafe {
        sys::pager_lend(pager, mem, 0, 2 * PAGE_SIZE, source, 0)
    })?;
    ensure(
        "reading the source's frames",
        mem_read_at::<6>(mem, 0)? == *b"lent 0" && mem_read_at::<6>(mem, PAGE_SIZE)? == *b"lent 1",
    )?;

    ensure(
        "requesting no page",
        REQUESTS.load(Ordering::Acquire) == before,
    )?;
    ensure(
        "lending clean pages",
        dirty(pager, mem, 2 * PAGE_SIZE)?.1 == 0,
    )?;
    mem_write_at(mem, 0, b"L")?;
    ensure(
        "showing writes to the paged object in the source",
        mem_read_at::<6>(source, 0)? == *b"Lent 0",
    )?;

    let at = map(s.process, source, PAGE_SIZE)?;
    // SAFETY: the mapping is writable.
    unsafe { ((at + 1) as *mut u8).write_volatile(b'E') };
    ensure(
        "showing writes to the source in the paged object",
        mem_read_at::<6>(mem, 0)? == *b"LEnt 0",
    )?;
    let (ranges, count) = dirty(pager, mem, 2 * PAGE_SIZE)?;
    ensure(
        "tracking writes to the paged object",
        count == 1 && ranges[..2] == [0, PAGE_SIZE],
    )?;

    let mut clone = 0;
    // SAFETY: the out pointer is valid for the call.
    check("cloning", unsafe {
        sys::mem_clone(mem, 0, 0, 2 * PAGE_SIZE, &mut clone)
    })?;
    // SAFETY: the mapping is writable.
    unsafe { (at as *mut u8).write_volatile(b'X') };
    ensure(
        "copying lent pages into the clone",
        mem_read_at::<6>(clone, 0)? == *b"LEnt 0",
    )?;
    // SAFETY: the call takes no pointers.
    unsafe { sys::vm_unmap(s.process, at, PAGE_SIZE) };
    // Unmapped, but writes through the lent pages would still change it

    // (MIKSPEC-0006.R53).
    ensure(
        "refusing a write seal while frames are lent",
        seal(source, 8) == -20,
    )?;
    // SAFETY: the call takes no pointers.
    unsafe { check("closing the source", sys::handle_close(source))? };
    ensure(
        "keeping lent frames once the source is gone",
        mem_read_at::<6>(mem, 0)? == *b"XEnt 0" && mem_read_at::<6>(mem, PAGE_SIZE)? == *b"lent 1",
    )?;
    check("evicting", pager_op(pager, mem, 2, PAGE_SIZE, PAGE_SIZE))?;
    ensure(
        "requesting a page whose lend ended",
        mem_read_at::<6>(mem, PAGE_SIZE)? == *b"page 1",
    )?;

    let sealed = create_memory(PAGE_SIZE)?;
    check("sealing a source", seal(sealed, 8))?;
    check("discarding", pager_op(pager, mem, 6, 0, 2 * PAGE_SIZE))?;
    // SAFETY: the calls take no pointers.
    unsafe {
        ensure(
            "refusing a sealed source",
            sys::pager_lend(pager, mem, 0, PAGE_SIZE, sealed, 0) == -13,
        )?;
        check("revoking", sys::pager_revoke(pager, mem))?;
        ensure(
            "refusing a revoked object",
            sys::pager_lend(pager, mem, 0, PAGE_SIZE, create_memory(PAGE_SIZE)?, 0) == -13,
        )
    }
}

/// A clone of a paged object uses the frames that its pages have, with no
/// request to the pager: a write through the object, through a mapping of
/// it, or through the clone gives the one written a frame of its own,
/// and the other keeps what it had, also when the object evicts the page.
fn cloning_paged_objects(s: &Own) -> Result {
    let (pager, mem) = paged_object(s, 2, 2)?;
    ensure(
        "reading the pages",
        mem_read_at::<6>(mem, 0)? == *b"page 0" && mem_read_at::<6>(mem, PAGE_SIZE)? == *b"page 1",
    )?;
    let before = REQUESTS.load(Ordering::Acquire);
    let clone_of = |what: &'static str| -> Result<Handle> {
        let mut clone = 0;
        // SAFETY: the out pointer is valid for the call.
        check(what, unsafe {
            sys::mem_clone(mem, 0, 0, 2 * PAGE_SIZE, &mut clone)
        })?;
        Ok(clone)
    };
    let clone = clone_of("cloning")?;

    ensure(
        "requesting no page for a clone",
        REQUESTS.load(Ordering::Acquire) == before,
    )?;
    ensure(
        "reading the object's pages through the clone",
        mem_read_at::<6>(clone, 0)? == *b"page 0"
            && mem_read_at::<6>(clone, PAGE_SIZE)? == *b"page 1",
    )?;
    // A write through the object stays out of the clone.
    mem_write_at(mem, 0, b"P")?;
    ensure(
        "keeping the clone's page against a write to the object",
        mem_read_at::<6>(clone, 0)? == *b"page 0" && mem_read_at::<6>(mem, 0)? == *b"Page 0",
    )?;
    // A write through the clone stays out of the object.
    mem_write_at(clone, PAGE_SIZE, b"C")?;
    ensure(
        "keeping the object's page against a write to the clone",
        mem_read_at::<6>(mem, PAGE_SIZE)? == *b"page 1"
            && mem_read_at::<6>(clone, PAGE_SIZE)? == *b"Cage 1",
    )?;

    ensure(
        "marking the written page dirty",
        dirty(pager, mem, 2 * PAGE_SIZE)?.1 >= 1,
    )?;
    // A store through a mapping of the object gets the page a frame of its
    // own, as a read through the mapping saw the shared one.
    let second = clone_of("cloning again")?;
    let at = map(s.process, mem, PAGE_SIZE)?;
    // SAFETY: the mapping is readable and writable.
    let first = unsafe { (at as *const u8).read_volatile() };
    ensure("reading through a mapping", first == b'P')?;
    // SAFETY: the mapping is writable.
    unsafe { ((at + 1) as *mut u8).write_volatile(b'A') };
    ensure(
        "keeping the clone's page against a store through a mapping",
        mem_read_at::<6>(second, 0)? == *b"Page 0" && mem_read_at::<6>(mem, 0)? == *b"PAge 0",
    )?;
    // SAFETY: the call takes no pointers.
    unsafe { sys::vm_unmap(s.process, at, PAGE_SIZE) };
    // A page that the object discards stays with the clone, and is

    // requested again for the object.
    let third = clone_of("cloning a third time")?;
    // The page is dirty, which only a discard drops.
    check("discarding", pager_op(pager, mem, 6, 0, PAGE_SIZE))?;
    ensure(
        "keeping a page that was discarded for the clone",
        mem_read_at::<6>(third, 0)? == *b"PAge 0",
    )?;
    let requested = REQUESTS.load(Ordering::Acquire);
    ensure(
        "requesting the discarded page again for the object",
        mem_read_at::<6>(mem, 0)? == *b"page 0" && REQUESTS.load(Ordering::Acquire) > requested,
    )?;
    // SAFETY: the calls take no pointers.
    unsafe {
        for handle in [clone, second, third] {
            check("closing a clone", sys::handle_close(handle))?;
        }
    }
    Ok(())
}

/// A clone leaves the pages that its paged origin has not got absent, with
/// no request to the pager: the first use of one asks the pager for it and
/// shows what the origin has then, committing one asks for it, and
/// decommitting one makes it read as zero without a request.
fn cloning_absent_pages(s: &Own) -> Result {
    const WRITE: u32 = 1 << 1;
    let (pager, mem) = paged_object(s, 4, 2)?;
    let before = REQUESTS.load(Ordering::Acquire);
    let clone_with = |what: &'static str| -> Result<Handle> {
        let mut clone = 0;
        // SAFETY: the out pointer is valid for the call.
        check(what, unsafe {
            sys::mem_clone(mem, WRITE, 0, 4 * PAGE_SIZE, &mut clone)
        })?;
        Ok(clone)
    };
    let clone = clone_with("cloning")?;
    let other = clone_with("cloning again")?;
    ensure(
        "requesting no page for a clone",
        REQUESTS.load(Ordering::Acquire) == before,
    )?;

    // The first use asks for the page.
    ensure(
        "taking a page from the origin on first use",
        mem_read_at::<6>(clone, PAGE_SIZE)? == *b"page 1",
    )?;
    let after = REQUESTS.load(Ordering::Acquire);
    ensure("requesting that page once", after == before + 1)?;
    ensure(
        "sharing the page with the origin",
        mem_read_at::<6>(mem, PAGE_SIZE)? == *b"page 1"
            && REQUESTS.load(Ordering::Acquire) == after,
    )?;
    // The page that the origin gets before the first use is the one the
    // clone shows.
    mem_write_at(mem, 2 * PAGE_SIZE, b"Z")?;
    ensure(
        "showing what the origin has at the first use",
        mem_read_at::<6>(clone, 2 * PAGE_SIZE)? == *b"Zage 2",
    )?;
    // A write to the clone stays out of the origin.
    mem_write_at(clone, PAGE_SIZE, b"C")?;

    ensure(
        "keeping the origin's page against a write to the clone",
        mem_read_at::<6>(mem, PAGE_SIZE)? == *b"page 1"
            && mem_read_at::<6>(clone, PAGE_SIZE)? == *b"Cage 1",
    )?;
    // Decommitting a page that was never used makes it read as zero and
    // asks for nothing.
    let before_decommit = REQUESTS.load(Ordering::Acquire);
    // SAFETY: the call takes no pointers.
    check("decommitting", unsafe {
        sys::mem_op(other, 2, 3 * PAGE_SIZE, PAGE_SIZE)
    })?;
    ensure(
        "reading a decommitted pending page as zero",
        mem_read_at::<6>(other, 3 * PAGE_SIZE)? == [0; 6]
            && REQUESTS.load(Ordering::Acquire) == before_decommit,
    )?;
    // Committing a page that was never used asks for it.
    // SAFETY: the call takes no pointers.
    check("committing", unsafe { sys::mem_op(other, 1, 0, PAGE_SIZE) })?;
    ensure(
        "committing a pending page takes it from the origin",
        mem_read_at::<6>(other, 0)? == *b"page 0",
    )?;

    // A revoked origin gives the clone no page that it has not taken:
    // the page that the clone used before keeps reading, and one that it
    // did not fails.
    // SAFETY: the call takes no pointers.
    check("revoking", unsafe { sys::pager_revoke(pager, mem) })?;
    ensure(
        "keeping a page that was taken before the revocation",
        mem_read_at::<6>(clone, PAGE_SIZE)? == *b"Cage 1",
    )?;
    let mut lost = [0u8; 6];
    // SAFETY: the pointer describes `lost`.
    let status = unsafe { sys::mem_read(other, 2 * PAGE_SIZE, lost.as_mut_ptr(), 6) };
    ensure("refusing a pending page of a revoked origin", status == -13)?;
    // SAFETY: the calls take no pointers.
    unsafe {
        for handle in [clone, other] {
            check("closing a clone", sys::handle_close(handle))?;
        }
    }
    Ok(())
}

/// A page that a clone takes from its origin while a mapping of the origin
/// can write it: the clone keeps the bytes it took, and later stores
/// through the mapping reach only the origin.
fn cloning_mapped_origin(s: &Own) -> Result {
    let (_pager, mem) = paged_object(s, 2, 2)?;
    let mut clone = 0;
    // SAFETY: the out pointer is valid for the call.
    check("cloning", unsafe {
        sys::mem_clone(mem, 0, 0, 2 * PAGE_SIZE, &mut clone)
    })?;
    let at = map(s.process, mem, PAGE_SIZE)?;
    // SAFETY: the mapping is writable.
    unsafe { ((at + 1) as *mut u8).write_volatile(b'Q') };
    ensure(
        "taking the page that the mapping brought in",
        mem_read_at::<6>(clone, 0)? == *b"pQge 0",
    )?;

    // The mapping's writable translation went when the clone took the
    // page, so this store faults and the origin gets a frame of its own.
    // SAFETY: the mapping is writable.
    unsafe { ((at + 1) as *mut u8).write_volatile(b'R') };
    ensure(
        "keeping the clone's page against a store through the origin's mapping",
        mem_read_at::<6>(clone, 0)? == *b"pQge 0" && mem_read_at::<6>(mem, 0)? == *b"pRge 0",
    )?;
    // SAFETY: the calls take no pointers.
    unsafe {
        check("unmapping", sys::vm_unmap(s.process, at, PAGE_SIZE))?;
        check("closing the clone", sys::handle_close(clone))
    }
}

/// How many writer threads of `cloning_lent_pages_under_writes` are done.
static WRITERS_DONE: AtomicU64 = AtomicU64::new(0);
/// How many writes through the paged object failed.
static WRITES_FAILED: AtomicU64 = AtomicU64::new(0);
const WRITES: u64 = 2000;

/// Stores bytes through a mapping of the source of a lent page.
extern "sysv64" fn store_through_source(at: u64, _unused: u64) -> ! {
    for i in 0..WRITES {
        // SAFETY: the mapping is writable and covers a page.
        unsafe { ((at + 16 + i % 16) as *mut u8).write_volatile(i as u8) };
    }
    WRITERS_DONE.fetch_add(1, Ordering::AcqRel);
    // SAFETY: the call takes no pointers.
    unsafe { sys::thread_exit() };
    unreachable!("thread_exit returned");
}

/// Writes bytes through the paged object that the page is lent to.
extern "sysv64" fn write_through_lender(mem: u64, _unused: u64) -> ! {
    for i in 0..WRITES {
        if mem_write_at(mem as Handle, 32 + i % 16, &[i as u8]).is_err() {
            WRITES_FAILED.fetch_add(1, Ordering::AcqRel);
        }
    }
    WRITERS_DONE.fetch_add(1, Ordering::AcqRel);
    // SAFETY: the call takes no pointers.
    unsafe { sys::thread_exit() };
    unreachable!("thread_exit returned");
}

/// A lent page that a thread stores to through a mapping of the source
/// and another writes through the paged object, while this one clones
/// both: every clone keeps the bytes it was made with, and in the end the
/// source and the paged object show the same page.
fn cloning_lent_pages_under_writes(s: &Own) -> Result {
    let (pager, mem) = paged_object(s, 1, 2)?;
    let source = create_memory(PAGE_SIZE)?;
    mem_write_at(source, 0, &[0xa5; 64])?;
    // SAFETY: the call takes no pointers.
    check("lending", unsafe {
        sys::pager_lend(pager, mem, 0, PAGE_SIZE, source, 0)
    })?;
    let at = map(s.process, source, PAGE_SIZE)?;
    WRITERS_DONE.store(0, Ordering::Release);
    WRITES_FAILED.store(0, Ordering::Release);
    spawn2(s, store_through_source, at, 0)?;
    spawn2(s, write_through_lender, u64::from(mem), 0)?;

    let mut clones = 0;
    while WRITERS_DONE.load(Ordering::Acquire) < 2 || clones < 20 {
        let from = if clones % 2 == 0 { source } else { mem };
        let mut clone = 0;
        // SAFETY: the out pointer is valid for the call.
        check("cloning", unsafe {
            sys::mem_clone(from, 0, 0, PAGE_SIZE, &mut clone)
        })?;
        let first = mem_read_at::<64>(clone, 0)?;
        sleep_ms(1);
        ensure(
            "keeping the bytes a clone was made with",
            mem_read_at::<64>(clone, 0)? == first,
        )?;
        // SAFETY: the call takes no pointers.
        check("closing the clone", unsafe { sys::handle_close(clone) })?;
        clones += 1;
    }

    ensure(
        "writing through the lender",
        WRITES_FAILED.load(Ordering::Acquire) == 0,
    )?;
    // The last write to each byte is the one that shows, through both.
    let seen = mem_read_at::<64>(mem, 0)?;
    ensure(
        "showing the same page through the source and the lender",
        mem_read_at::<64>(source, 0)? == seen,
    )?;
    for k in 0..16u64 {
        let last = (WRITES - 16 + k) as u8;
        ensure(
            "keeping the last write of each byte",
            seen[16 + k as usize] == last && seen[32 + k as usize] == last,
        )?;
    }
    Ok(())
}

/// Set once the write of `write_to_a_recorded_lent_page` is done.
static RECORDED_WRITTEN: AtomicU64 = AtomicU64::new(0);

/// Writes a byte into the source of a lent page.
extern "sysv64" fn write_to_a_recorded_lent_page(source: u64, byte: u64) -> ! {
    let _ = mem_write_at(source as Handle, 0, &[byte as u8]);
    RECORDED_WRITTEN.store(1, Ordering::Release);
    // SAFETY: the call takes no pointers.
    unsafe { sys::thread_exit() };
    unreachable!("thread_exit returned");
}

/// A write through the source of a page lent to a `STABLE` paged object
/// waits for the writeback of that object that recorded the page, and goes
/// through once it ends, which writes the page dirty again.
fn writes_wait_for_recorded_lent_pages(s: &Own) -> Result {
    let (pager, mem) = paged_object(s, 1, 2 | 4)?;
    let source = create_memory(PAGE_SIZE)?;
    mem_write_at(source, 0, b"lent")?;
    // SAFETY: the call takes no pointers.
    check("lending", unsafe {
        sys::pager_lend(pager, mem, 0, PAGE_SIZE, source, 0)
    })?;
    mem_write_at(mem, 0, b"L")?;
    check(
        "beginning a writeback of the page",
        pager_op(pager, mem, 3, 0, PAGE_SIZE),
    )?;
    RECORDED_WRITTEN.store(0, Ordering::Release);
    spawn2(
        s,
        write_to_a_recorded_lent_page,
        u64::from(source),
        u64::from(b'z'),
    )?;
    sleep_ms(50);

    ensure(
        "making the write through the source wait",
        RECORDED_WRITTEN.load(Ordering::Acquire) == 0,
    )?;
    ensure(
        "keeping what the writeback recorded",
        mem_read_at::<4>(mem, 0)? == *b"Lent",
    )?;
    check(
        "ending the writeback",
        pager_op(pager, mem, 4, 0, PAGE_SIZE),
    )?;
    let deadline = now() + 5_000_000_000;

    while RECORDED_WRITTEN.load(Ordering::Acquire) == 0 {
        ensure("writing then", now() < deadline)?;
        sleep_ms(1);
    }
    ensure(
        "showing the write through the paged object",
        mem_read_at::<4>(mem, 0)? == *b"zent",
    )?;
    let (ranges, count) = dirty(pager, mem, PAGE_SIZE)?;
    ensure(
        "writing the page dirty again",
        count == 1 && ranges[..2] == [0, PAGE_SIZE],
    )
}

/// Supplying, writing back and evicting a paged object of more pages
/// than the kernel handles in one piece reaches every page.
fn large_pager_operations(s: &Own) -> Result {
    let pages = 1300;
    let size = pages * PAGE_SIZE;
    let (mut pager, mut port, mut mem) = (0, 0, 0);
    // SAFETY: the pointers are valid for the calls.
    unsafe {
        check("creating a pager", sys::pager_create(0, &mut pager))?;
        check("creating a port", sys::port_create(0, &mut port))?;
        let status = sys::pager_create_memory(pager, port, 10, size, 2, &mut mem);
        check("creating a paged object", status)?;
    }
    // Every page of the source holds its number.
    let source = create_memory(size)?;
    let at = map(s.process, source, size)?;
    for page in 0..pages {
        // SAFETY: the mapping is writable.
        unsafe { ((at + page * PAGE_SIZE) as *mut u64).write_volatile(page) };
    }
    // SAFETY: the call takes no pointers.
    check("unmapping the source", unsafe {
        sys::vm_unmap(s.process, at, size)
    })?;

    // SAFETY: the call takes no pointers.
    check("supplying", unsafe {
        sys::pager_supply(pager, mem, 0, size, source, 0)
    })?;
    let at = map(s.process, mem, size)?;
    for page in 0..pages {
        let page_at = (at + page * PAGE_SIZE) as *const u64;
        // SAFETY: the mapping is readable.
        ensure(
            "supplying every page",
            unsafe { page_at.read_volatile() } == page,
        )?;
        let left = u64::from_le_bytes(mem_read_at::<8>(source, page * PAGE_SIZE)?);
        ensure("taking every page from the source", left == 0)?;
    }

    ensure("supplying clean pages", dirty(pager, mem, size)?.1 == 0)?;
    for page in 0..pages {
        // SAFETY: the mapping is writable.
        unsafe { ((at + page * PAGE_SIZE + 8) as *mut u8).write_volatile(1) };
    }
    let (ranges, count) = dirty(pager, mem, size)?;
    ensure(
        "tracking every write",
        count == 1 && ranges[..2] == [0, size],
    )?;

    check("beginning writeback", pager_op(pager, mem, 3, 0, size))?;
    let written = [0, 700, pages - 1];
    for page in written {
        // SAFETY: the mapping is writable.
        unsafe { ((at + page * PAGE_SIZE + 8) as *mut u8).write_volatile(2) };
    }
    check("ending writeback", pager_op(pager, mem, 4, 0, size))?;
    let (ranges, count) = dirty(pager, mem, size)?;
    let want = written.map(|p| [p * PAGE_SIZE, PAGE_SIZE]);
    ensure(
        "keeping only pages written meanwhile",
        count == 3 && ranges[..6] == *want.as_flattened(),
    )?;

    // Every clean page is gone after the eviction, so reading it asks
    // the pager for it; the dirty pages stay.
    check("evicting", pager_op(pager, mem, 2, 0, size))?;
    PAGER.store(u64::from(pager), Ordering::Release);
    spawn2(s, pager_thread, u64::from(port), u64::from(mem))?;
    let before = REQUESTS.load(Ordering::Acquire);
    for page in written {
        let page_at = (at + page * PAGE_SIZE) as *const u64;
        // SAFETY: the mapping is readable.
        ensure(
            "keeping dirty pages",
            unsafe { page_at.read_volatile() } == page,
        )?;
    }

    for page in 0..pages {
        mem_read_at::<1>(mem, page * PAGE_SIZE)?;
    }
    ensure(
        "evicting every clean page",
        REQUESTS.load(Ordering::Acquire) == before + pages - 3,
    )?;
    // SAFETY: the calls take no pointers. Closing the port ends the
    // pager thread.
    unsafe {
        check("unmapping", sys::vm_unmap(s.process, at, size))?;
        for handle in [mem, source, port, pager] {
            check("closing", sys::handle_close(handle))?;
        }
    }
    Ok(())
}

/// Whether the write of a writer thread of `writebacks_and_discards` is
/// done, and the status of a system call that wrote.
static STABLE_WRITTEN: AtomicU64 = AtomicU64::new(0);

static STABLE_STATUS: AtomicI64 = AtomicI64::new(0);

/// Writes `value` to the byte at `addr`, through a mapping, and records
/// that it did.
extern "sysv64" fn stable_writer(addr: u64, value: u64) -> ! {
    // SAFETY: the address lies in a writable mapping.
    unsafe { (addr as *mut u8).write_volatile(value as u8) };
    STABLE_WRITTEN.store(1, Ordering::Release);
    // SAFETY: the call takes no pointers.
    unsafe { sys::thread_exit() };
    unreachable!("thread_exit returned");
}

/// Writes a byte at `offset` of `mem` with `mem_write`, and records the
/// call's status.
extern "sysv64" fn stable_mem_writer(mem: u64, offset: u64) -> ! {
    let byte = b"y";
    // SAFETY: the pointer describes `byte`.
    let status = unsafe { sys::mem_write(mem as Handle, offset, byte.as_ptr(), 1) };
    STABLE_STATUS.store(status, Ordering::Release);
    STABLE_WRITTEN.store(1, Ordering::Release);
    // SAFETY: the call takes no pointers.
    unsafe { sys::thread_exit() };
    unreachable!("thread_exit returned");
}

/// Waits until the writer thread of `writebacks_and_discards` is done.
fn stable_write_done() -> Result {
    let deadline = in_time();
    while STABLE_WRITTEN.load(Ordering::Acquire) == 0 {
        ensure("letting the write go on", now() < deadline)?;
        sleep_ms(1);
    }
    Ok(())
}

/// Several writebacks of one paged object are outstanding at once, but
/// not over the same pages, and each ends by its own range; `DISCARD`
/// removes dirty pages too, which are requested again, but not a page
/// that a writeback records; and with `STABLE`, which needs dirty
/// tracking, a write to a page being written back waits until the
/// writeback ends, and fails once the pager goes.
fn writebacks_and_discards(s: &Own) -> Result {
    let size = 4 * PAGE_SIZE;
    let (mut pager, mut port, mut mem) = (0, 0, 0);
    // SAFETY: the pointers are valid for the calls.
    unsafe {
        check("creating a pager", sys::pager_create(0, &mut pager))?;
        check("creating a port", sys::port_create(0, &mut port))?;
        let status = sys::pager_create_memory(pager, port, 6, size, 4, &mut mem);
        ensure("needing dirty tracking for STABLE", status == -10)?;
        sys::handle_close(port);
        sys::handle_close(pager);
    }

    let (pager, mem) = paged_object(s, 4, 2 | 4)?;
    ensure(
        "reporting STABLE",
        u32_at(&info::<0x18>(mem, 4)?, 0x0C) == 6,
    )?;
    let at = map(s.process, mem, size)?;
    for page in 0..4 {
        // SAFETY: the mapping is writable.
        unsafe { ((at + page * PAGE_SIZE) as *mut u8).write_volatile(b'a' + page as u8) };
    }

    check(
        "beginning a writeback of page 0",
        pager_op(pager, mem, 3, 0, PAGE_SIZE),
    )?;
    check(
        "beginning a writeback of page 2",
        pager_op(pager, mem, 3, 2 * PAGE_SIZE, PAGE_SIZE),
    )?;
    ensure(
        "refusing an overlapping writeback",
        pager_op(pager, mem, 3, 0, 2 * PAGE_SIZE) == BAD_STATE,
    )?;
    ensure(
        "refusing to discard pages being written back",
        pager_op(pager, mem, 6, 0, size) == BAD_STATE,
    )?;
    let (ranges, count) = dirty(pager, mem, size)?;
    ensure("keeping them", count == 1 && ranges[..2] == [0, size])?;

    STABLE_WRITTEN.store(0, Ordering::Release);
    spawn2(s, stable_writer, at, u64::from(b'z'))?;
    sleep_ms(50);
    ensure(
        "making the write wait",
        STABLE_WRITTEN.load(Ordering::Acquire) == 0,
    )?;
    check(
        "ending the writeback of page 0",
        pager_op(pager, mem, 4, 0, PAGE_SIZE),
    )?;
    stable_write_done()?;
    ensure("writing then", mem_read_at::<1>(mem, 0)? == *b"z")?;
    check(
        "ending the writeback of page 2",
        pager_op(pager, mem, 4, 2 * PAGE_SIZE, PAGE_SIZE),
    )?;
    // Page 0 was written again, and pages 1 and 3 were not written back.
    let (ranges, count) = dirty(pager, mem, size)?;
    ensure(
        "cleaning only the pages written back",
        count == 2 && ranges[..4] == [0, 2 * PAGE_SIZE, 3 * PAGE_SIZE, PAGE_SIZE],
    )?;

    let before = REQUESTS.load(Ordering::Acquire);
    check("discarding", pager_op(pager, mem, 6, 0, size))?;
    ensure(
        "requesting discarded pages again",
        mem_read_at::<6>(mem, PAGE_SIZE)? == *b"page 1",
    )?;
    ensure(
        "counting the request",
        REQUESTS.load(Ordering::Acquire) == before + 1,
    )?;
    ensure("forgetting their writes", dirty(pager, mem, size)?.1 == 0)?;

    // A write that waits fails once the pager goes.
    mem_write_at(mem, PAGE_SIZE, b"x")?;
    check(
        "beginning a writeback of page 1",
        pager_op(pager, mem, 3, PAGE_SIZE, PAGE_SIZE),
    )?;
    STABLE_WRITTEN.store(0, Ordering::Release);
    spawn2(s, stable_mem_writer, u64::from(mem), PAGE_SIZE)?;
    sleep_ms(50);
    ensure(
        "making the system call wait",
        STABLE_WRITTEN.load(Ordering::Acquire) == 0,
    )?;
    // SAFETY: the call takes no pointers.
    check("closing the pager", unsafe { sys::handle_close(pager) })?;
    stable_write_done()?;
    ensure(
        "failing the write",
        STABLE_STATUS.load(Ordering::Acquire) == IO,
    )
}

/// Outputs on absent pages of a paged object wait for the pager instead
/// of failing.
fn paged_outputs(s: &Own) -> Result {
    let before = REQUESTS.load(Ordering::Acquire);
    let (_pager, mem) = paged_object(s, 5, 0)?;
    let at = map(s.process, mem, 5 * PAGE_SIZE)?;
    let len = (at + PAGE_SIZE) as *mut u64;
    // SAFETY: the record and its size lie in the writable mapping.
    let status = unsafe { sys::object_get_info(mem, 1, at as *mut u8, 64, len) };
    check("reading information into absent pages", status)?;
    // SAFETY: the mapping is readable.
    let size = unsafe { len.read_volatile() };
    ensure("writing the size", size == 24)?;
    let ends = (at + 2 * PAGE_SIZE) as *mut Handle;
    // SAFETY: both handle outputs lie in the writable mapping.
    let status = unsafe { sys::channel_create(0, ends, ends.add(1)) };
    check("creating a channel into an absent page", status)?;
    // SAFETY: the mapping is readable.
    let (a, b) = unsafe { (ends.read_volatile(), ends.add(1).read_volatile()) };
    ensure("writing both handles", a != 0 && b != 0 && a != b)?;
    // SAFETY: the pointer and length describe the message.
    check("writing a message", unsafe {
        sys::channel_write(a, b"paged".as_ptr(), 5, core::ptr::null(), 0)
    })?;

    let (got, sizes) = (
        (at + 3 * PAGE_SIZE) as *mut u8,
        (at + 4 * PAGE_SIZE) as *mut u64,
    );
    // SAFETY: the bytes and both sizes lie in the writable mapping.
    let status =
        unsafe { sys::channel_read(b, got, 16, core::ptr::null_mut(), 0, sizes, sizes.add(1)) };
    check("reading a message into absent pages", status)?;
    // SAFETY: the mapping is readable.
    let (bytes, len, count) = unsafe {
        (
            (got as *const [u8; 5]).read_volatile(),
            sizes.read_volatile(),
            sizes.add(1).read_volatile(),
        )
    };

    ensure(
        "delivering the message",
        &bytes == b"paged" && len == 5 && count == 0,
    )?;
    ensure(
        "requesting each page",
        REQUESTS.load(Ordering::Acquire) == before + 5,
    )
}

/// Faults that wait for a pager, in the copy routine of a system call
/// and in user code that set RFLAGS.AC, leave AC clear in the kernel,
/// which the debug kernel checks whenever it switches threads.
fn access_flag_cleared_on_entry(s: &Own) -> Result {
    let (_pager, mem) = paged_object(s, 2, 0)?;
    let at = map(s.process, mem, 2 * PAGE_SIZE)?;
    let copy = create_memory(PAGE_SIZE)?;
    // SAFETY: the source lies in the mapping; reading it waits for the
    // pager.
    check("writing from an absent page", unsafe {
        sys::mem_write(copy, 0, at as *const u8, 6)
    })?;
    ensure(
        "copying the supplied page",
        mem_read_at::<6>(copy, 0)? == *b"page 0",
    )?;
    let byte: u8;

    // SAFETY: the second page is mapped readable. With AC set, only the
    // aligned stack words and one byte are accessed, so alignment checks
    // cannot fault.
    unsafe {
        core::arch::asm!(
            "pushfq",
            "bts qword ptr [rsp], 18",
            "popfq",
            "mov {byte}, byte ptr [{addr}]",
            "pushfq",
            "btr qword ptr [rsp], 18",
            "popfq",
            addr = in(reg) at + PAGE_SIZE,
            byte = out(reg_byte) byte,
        );
    }
    ensure("reading with AC set", byte == b'p')
}

/// The pages of the source of `supply_beside`: more than the kernel
/// supplies in one piece, so that other threads run in between.
const SUPPLIED_PAGES: u64 = 4 * 512 + 1;

/// Set when the supply of `supply_beside` is about to begin, and the
/// first 8 bytes of the last page of its source as `sealer` or
/// `revoker` read them right after their call returned.
static SUPPLY_BEGUN: AtomicU64 = AtomicU64::new(0);

static SEEN_AFTER: AtomicU64 = AtomicU64::new(0);

/// Records the start of the last page of the supply's `source`.
fn see_last_page(source: Handle) {
    let seen = mem_read_at::<8>(source, (SUPPLIED_PAGES - 1) * PAGE_SIZE);
    SEEN_AFTER.store(seen.map_or(u64::MAX, u64::from_le_bytes), Ordering::Release);
}

/// Seals `source` with `WRITE` once the supply has begun, then records
/// its last page.
extern "sysv64" fn sealer(source: u64, _: u64) -> ! {
    while SUPPLY_BEGUN.load(Ordering::Acquire) == 0 {
        core::hint::spin_loop();
    }
    if seal(source as Handle, 1 << 3) == 0 {
        see_last_page(source as Handle);
    }
    // SAFETY: the call takes no pointers.
    unsafe { sys::thread_exit() };
    unreachable!("thread_exit returned");
}

/// Revokes `paged` of the pager in `PAGER` once the supply has begun,
/// then records the last page of `source`.
extern "sysv64" fn revoker(paged: u64, source: u64) -> ! {
    while SUPPLY_BEGUN.load(Ordering::Acquire) == 0 {
        core::hint::spin_loop();
    }
    let pager = PAGER.load(Ordering::Acquire) as Handle;
    // SAFETY: the call takes no pointers.
    if unsafe { sys::pager_revoke(pager, paged as Handle) } == 0 {
        see_last_page(source as Handle);
    }
    // SAFETY: the call takes no pointers.
    unsafe { sys::thread_exit() };
    unreachable!("thread_exit returned");
}

/// Supplies a new paged object from a source of `SUPPLIED_PAGES` pages
/// while another thread seals the source, when `sealing`, or revokes the
/// object, and checks that the supply did not change the source after
/// that call returned: it ended first, or it was refused.
fn supply_beside(s: &Own, sealing: bool) -> Result {
    let len = SUPPLIED_PAGES * PAGE_SIZE;
    let source = create_memory(len)?;
    mem_write_at(source, len - PAGE_SIZE, b"lastpage")?;
    let (mut pager, mut port, mut paged) = (0, 0, 0);
    // SAFETY: the pointers are valid for the calls.
    unsafe {
        check("creating a pager", sys::pager_create(0, &mut pager))?;
        check("creating a port", sys::port_create(0, &mut port))?;
        let status = sys::pager_create_memory(pager, port, 13, len, 0, &mut paged);
        check("creating a paged object", status)?;
    }
    PAGER.store(u64::from(pager), Ordering::Release);
    SUPPLY_BEGUN.store(0, Ordering::Release);
    SEEN_AFTER.store(u64::MAX - 1, Ordering::Release);
    let helper = match sealing {
        true => spawn2(s, sealer, u64::from(source), 0)?,
        false => spawn2(s, revoker, u64::from(paged), u64::from(source))?,
    };

    SUPPLY_BEGUN.store(1, Ordering::Release);
    // SAFETY: the call takes no pointers.
    let status = unsafe { sys::pager_supply(pager, paged, 0, len, source, 0) };
    ensure(
        "supplying or refusing the whole call",
        status == 0 || status == ACCESS_DENIED,
    )?;
    ensure(
        "ending the helper",
        wait(helper, TERMINATED, in_time()).0 == 0,
    )?;
    let last = u64::from_le_bytes(mem_read_at::<8>(source, len - PAGE_SIZE)?);
    ensure(
        "leaving the source as it was when the call returned",
        SEEN_AFTER.load(Ordering::Acquire) == last,
    )?;
    for handle in [source, paged, port, pager] {
        // SAFETY: the call takes no pointers.
        check("closing", unsafe { sys::handle_close(handle) })?;
    }
    Ok(())
}

/// A `WRITE` seal of a source and a revocation of the paged object wait
/// for a supply that is under way.
fn seal_and_revoke_wait_for_supply(s: &Own) -> Result {
    supply_beside(s, true)?;
    supply_beside(s, false)
}

/// Reads the byte at `addr`, which the test expects to fault, and exits.
extern "sysv64" fn fault_reader(addr: u64, _: u64) -> ! {
    // SAFETY: `addr` lies in a mapping; a fault is reported, and the test
    // kills the thread.
    unsafe { (addr as *const u8).read_volatile() };
    // SAFETY: the call takes no pointers.
    unsafe { sys::thread_exit() };
    unreachable!("thread_exit returned");
}

/// Starts a thread reading `addr` and checks that it reports a
/// `PAGE_FAULT` at that address on `channel`; then kills the thread.
fn expect_page_fault(s: &Own, channel: Handle, addr: u64) -> Result {
    let thread = spawn2(s, fault_reader, addr, 0)?;
    let (r, reported) = report_bytes(channel)?;
    ensure(
        "reporting a page fault at the address",
        u32_at(&r, 0) == PAGE_FAULT
            && u64_at(&r, 0x18) == addr
            && u64_at(&r, 0x10) == koid(thread)?,
    )?;
    // SAFETY: the calls take no pointers.
    unsafe {
        check("killing the thread", sys::task_kill(thread))?;
        check("closing the reported thread", sys::handle_close(reported))?;
    }
    ensure(
        "ending the thread",
        wait(thread, TERMINATED, in_time()).0 == 0,
    )
}

/// A user access faults with a `PAGE_FAULT` report on a page its pager
/// failed, on a page that was present when its object was revoked, and on
/// a page that a shrink cut off. The test gives this process an exception
/// channel, so that the faults are reported instead of ending it.
fn faults_on_failed_revoked_and_cut_pages(s: &Own) -> Result {
    const FAIL: u32 = 1;
    let mut channel = 0;
    // SAFETY: the out pointer is valid for the call.
    check("creating an exception channel", unsafe {
        sys::exception_channel_create(s.process, 0, &mut channel)
    })?;
    let paged_object = || -> Result<(Handle, Handle)> {
        let (mut pager, mut port, mut mem) = (0, 0, 0);
        // SAFETY: the pointers are valid for the calls.
        unsafe {
            check("creating a pager", sys::pager_create(0, &mut pager))?;
            check("creating a port", sys::port_create(0, &mut port))?;
            let status = sys::pager_create_memory(pager, port, 14, PAGE_SIZE, 0, &mut mem);
            check("creating a paged object", status)?;
        }
        Ok((pager, mem))
    };

    let (pager, failed) = paged_object()?;
    check(
        "failing the page",
        pager_op(pager, failed, FAIL, 0, PAGE_SIZE),
    )?;
    expect_page_fault(s, channel, map(s.process, failed, PAGE_SIZE)?)?;

    let (pager, revoked) = paged_object()?;
    // SAFETY: the call takes no pointers.
    check("supplying the page", unsafe {
        sys::pager_supply(pager, revoked, 0, PAGE_SIZE, create_memory(PAGE_SIZE)?, 0)
    })?;
    let at = map(s.process, revoked, PAGE_SIZE)?;
    // SAFETY: the page is mapped and present.
    unsafe { (at as *const u8).read_volatile() };
    // SAFETY: the call takes no pointers.
    check("revoking", unsafe { sys::pager_revoke(pager, revoked) })?;
    expect_page_fault(s, channel, at)?;

    let mut cut = 0;
    // SAFETY: the out pointer is valid for the call.
    check("creating a resizable object", unsafe {
        sys::mem_create(2 * PAGE_SIZE, 1, &mut cut)
    })?;
    let at = map(s.process, cut, 2 * PAGE_SIZE)?;
    // SAFETY: both pages are mapped writable.
    unsafe { ((at + PAGE_SIZE) as *mut u8).write_volatile(1) };
    // SAFETY: the call takes no pointers.
    check("shrinking", unsafe { sys::mem_set_size(cut, PAGE_SIZE) })?;
    expect_page_fault(s, channel, at + PAGE_SIZE)?;
    // SAFETY: the call takes no pointers.
    check("closing the exception channel", unsafe {
        sys::handle_close(channel)
    })
}

/// The handle of the last `straddling_reader`.
static READER: AtomicU64 = AtomicU64::new(0);

/// Whether the last `straddling_reader` is past its read, which blocks
/// until the pager answers. Its own report of that would come only once
/// it is back in user mode, which a woken thread may run before.
fn read_done() -> bool {
    let reader = READER.load(Ordering::Acquire) as Handle;
    thread_state(reader).is_ok_and(|state| state != STATE_BLOCKED)
}

/// Answers one page request on `port` for `mem` after 50 ms.
extern "sysv64" fn slow_pager_thread(port: u64, mem: u64) -> ! {
    let pager = PAGER.load(Ordering::Acquire) as Handle;
    let (status, p) = take_packet(port as Handle, now() + 1_000_000_000);
    if status == 0 {
        sleep_ms(50);
        if let Ok(source) = create_memory(PAGE_SIZE) {
            // SAFETY: the call takes no pointers.
            unsafe {
                sys::pager_supply(pager, mem as Handle, u64_at(&p, 24), PAGE_SIZE, source, 0)
            };
        }
    }
    // SAFETY: the call takes no pointers.
    unsafe { sys::thread_exit() };
    unreachable!("thread_exit returned");
}

/// Reads 16 bytes of `source` to `at`, then exits.
extern "sysv64" fn straddling_reader(source: u64, at: u64) -> ! {
    // SAFETY: the destination lies in two writable mappings.
    unsafe { sys::mem_read(source as Handle, 0, at as *mut u8, 16) };
    // SAFETY: the call takes no pointers.
    unsafe { sys::thread_exit() };
    unreachable!("thread_exit returned");
}

/// Maps `first` and, right after it, a page of a paged object whose
/// pager answers after 50 ms, and starts a thread reading 16 bytes into
/// the last 8 bytes of `first` and the first 8 of the paged page, which
/// then holds `first` while it waits for the pager. Returns where
/// `first` is mapped once the thread waits.
fn start_straddling_read(s: &Own, first: Handle) -> Result<u64> {
    let (mut pager, mut port, mut paged) = (0, 0, 0);
    // SAFETY: the pointers are valid for the calls.
    unsafe {
        check("creating a pager", sys::pager_create(0, &mut pager))?;
        check("creating a port", sys::port_create(0, &mut port))?;
        let status = sys::pager_create_memory(pager, port, 7, PAGE_SIZE, 0, &mut paged);
        check("creating a paged object", status)?;
    }
    PAGER.store(u64::from(pager), Ordering::Release);
    spawn2(s, slow_pager_thread, u64::from(port), u64::from(paged))?;
    // Find two free pages, then map `first` and the paged object there.
    let at = map(s.process, create_memory(2 * PAGE_SIZE)?, 2 * PAGE_SIZE)?;
    // SAFETY: the call takes no pointers.
    check("freeing the two pages", unsafe {
        sys::vm_unmap(s.process, at, 2 * PAGE_SIZE)
    })?;
    let mut mapped = 0;

    // SAFETY: the out pointer is valid for the call.
    let status = unsafe {
        sys::vm_map(
            s.process,
            PERM_READ | PERM_WRITE | mikros_test::SPECIFIC,
            at,
            first,
            0,
            PAGE_SIZE,
            &mut mapped,
        )
    };
    check("mapping the object", status)?;

    // SAFETY: the out pointer is valid for the call.
    let status = unsafe {
        sys::vm_map(
            s.process,
            PERM_READ | PERM_WRITE | mikros_test::SPECIFIC,
            at + PAGE_SIZE,
            paged,
            0,
            PAGE_SIZE,
            &mut mapped,
        )
    };
    check("mapping the paged object next to it", status)?;
    let source = create_memory(PAGE_SIZE)?;
    mem_write_at(source, 0, b"0123456789abcdef")?;
    let reader = spawn2(s, straddling_reader, u64::from(source), at + PAGE_SIZE - 8)?;
    READER.store(u64::from(reader), Ordering::Release);
    wait_until_blocked(reader)?;
    Ok(at)
}

/// A write seal waits for a kernel write into the object that is under
/// way, even after the object's mapping is gone.
fn seal_waits_for_outputs(s: &Own) -> Result {
    let plain = create_memory(PAGE_SIZE)?;
    let at = start_straddling_read(s, plain)?;
    // SAFETY: the call takes no pointers.
    check("unmapping", unsafe {
        sys::vm_unmap(s.process, at, PAGE_SIZE)
    })?;
    check("sealing", seal(plain, 1 << 3))?;
    ensure("waiting for the write", read_done())?;
    ensure(
        "keeping the written bytes",
        mem_read_at::<8>(plain, PAGE_SIZE - 8)? == *b"01234567",
    )
}

/// Eviction waits for a kernel write into the object that is under way,
/// also without dirty tracking.
fn evict_waits_for_outputs(s: &Own) -> Result {
    let (mut pager, mut port, mut mem) = (0, 0, 0);
    // SAFETY: the pointers are valid for the calls.
    unsafe {
        check("creating a pager", sys::pager_create(0, &mut pager))?;
        check("creating a port", sys::port_create(0, &mut port))?;
        let status = sys::pager_create_memory(pager, port, 8, PAGE_SIZE, 0, &mut mem);
        check("creating a paged object", status)?;
    }
    let source = create_memory(PAGE_SIZE)?;
    // SAFETY: the call takes no pointers.
    check("supplying its page", unsafe {
        sys::pager_supply(pager, mem, 0, PAGE_SIZE, source, 0)
    })?;
    start_straddling_read(s, mem)?;
    check("evicting", pager_op(pager, mem, 2, 0, PAGE_SIZE))?;
    ensure("waiting for the write", read_done())
}

/// Supplying pages from an object waits for a kernel write into it that
/// is under way, and moves the pages with the written bytes.
fn supply_waits_for_outputs(s: &Own) -> Result {
    let plain = create_memory(PAGE_SIZE)?;
    let at = start_straddling_read(s, plain)?;
    // SAFETY: the call takes no pointers.
    check("unmapping", unsafe {
        sys::vm_unmap(s.process, at, PAGE_SIZE)
    })?;
    let (mut pager, mut port, mut mem) = (0, 0, 0);

    // SAFETY: the pointers are valid for the calls.
    unsafe {
        check("creating a pager", sys::pager_create(0, &mut pager))?;
        check("creating a port", sys::port_create(0, &mut port))?;
        let status = sys::pager_create_memory(pager, port, 9, PAGE_SIZE, 0, &mut mem);
        check("creating a paged object", status)?;
    }
    // SAFETY: the call takes no pointers.
    check("supplying", unsafe {
        sys::pager_supply(pager, mem, 0, PAGE_SIZE, plain, 0)
    })?;
    ensure("waiting for the write", read_done())?;
    ensure(
        "moving the written bytes",
        mem_read_at::<8>(mem, PAGE_SIZE - 8)? == *b"01234567",
    )
}

/// Lending pages of an object waits for a kernel write into it that is
/// under way, and lends the pages with the written bytes.
fn lend_waits_for_outputs(s: &Own) -> Result {
    let plain = create_memory(PAGE_SIZE)?;
    let at = start_straddling_read(s, plain)?;
    // SAFETY: the call takes no pointers.
    check("unmapping", unsafe {
        sys::vm_unmap(s.process, at, PAGE_SIZE)
    })?;
    let (mut pager, mut port, mut mem) = (0, 0, 0);

    // SAFETY: the pointers are valid for the calls.
    unsafe {
        check("creating a pager", sys::pager_create(0, &mut pager))?;
        check("creating a port", sys::port_create(0, &mut port))?;
        let status = sys::pager_create_memory(pager, port, 9, PAGE_SIZE, 0, &mut mem);
        check("creating a paged object", status)?;
    }
    // SAFETY: the call takes no pointers.
    check("lending", unsafe {
        sys::pager_lend(pager, mem, 0, PAGE_SIZE, plain, 0)
    })?;
    ensure("waiting for the write", read_done())?;
    ensure(
        "lending the written bytes",
        mem_read_at::<8>(mem, PAGE_SIZE - 8)? == *b"01234567",
    )
}

/// A clone of an object waits for a kernel write into it that is under
/// way, and holds the written bytes.
fn clone_waits_for_outputs(s: &Own) -> Result {
    let plain = create_memory(PAGE_SIZE)?;
    start_straddling_read(s, plain)?;
    let mut clone = 0;
    // SAFETY: the out pointer is valid for the call.
    check("cloning", unsafe {
        sys::mem_clone(plain, 0, 0, PAGE_SIZE, &mut clone)
    })?;
    ensure("waiting for the write", read_done())?;
    ensure(
        "cloning the written bytes",
        mem_read_at::<8>(clone, PAGE_SIZE - 8)? == *b"01234567",
    )
}

/// The process and the permissions `waiting_mapper` maps with, and the
/// status its `vm_map` returned.
static MAPPER: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// Maps a page of `mem` as `MAPPER` says, with its output at `out`,
/// stores the status in `MAPPER` and exits.
extern "sysv64" fn waiting_mapper(mem: u64, out: u64) -> ! {
    let process = MAPPER[0].load(Ordering::Acquire) as Handle;
    let perms = MAPPER[1].load(Ordering::Acquire) as u32;
    // SAFETY: `out` lies in a writable mapping.
    let status = unsafe {
        sys::vm_map(
            process,
            perms,
            0,
            mem as Handle,
            0,
            PAGE_SIZE,
            out as *mut u64,
        )
    };
    MAPPER[2].store(status as u64, Ordering::Release);
    // SAFETY: the call takes no pointers.
    unsafe { sys::thread_exit() };
    unreachable!("thread_exit returned");
}

/// Starts a thread mapping a page of `mem` with `perms`, whose output
/// lies on a page of a paged object that its pager supplies after 50 ms,
/// and returns the thread once it waits for that page.
fn start_waiting_map(s: &Own, mem: Handle, perms: u32, key: u64) -> Result<Handle> {
    let (mut pager, mut port, mut paged) = (0, 0, 0);
    // SAFETY: the pointers are valid for the calls.
    unsafe {
        check("creating a pager", sys::pager_create(0, &mut pager))?;
        check("creating a port", sys::port_create(0, &mut port))?;
        let status = sys::pager_create_memory(pager, port, key, PAGE_SIZE, 0, &mut paged);
        check("creating a paged object", status)?;
    }
    PAGER.store(u64::from(pager), Ordering::Release);
    spawn2(s, slow_pager_thread, u64::from(port), u64::from(paged))?;
    let out = map(s.process, paged, PAGE_SIZE)?;
    MAPPER[0].store(u64::from(s.process), Ordering::Release);
    MAPPER[1].store(u64::from(perms), Ordering::Release);
    let mapper = spawn2(s, waiting_mapper, u64::from(mem), out)?;
    wait_until_blocked(mapper)?;
    Ok(mapper)
}

/// A seal or a revocation that comes while `vm_map` waits to prepare its
/// output makes the call fail when it goes on.
fn map_checks_again_after_waiting(s: &Own) -> Result {
    let plain = create_memory(PAGE_SIZE)?;
    let mapper = start_waiting_map(s, plain, PERM_READ | PERM_WRITE, 10)?;
    check("sealing meanwhile", seal(plain, 1 << 3))?;
    ensure(
        "ending the mapping",
        wait(mapper, TERMINATED, in_time()).0 == 0,
    )?;
    ensure(
        "refusing a writable mapping of a sealed object",
        MAPPER[2].load(Ordering::Acquire) as i64 == ACCESS_DENIED,
    )?;

    let (mut pager, mut port, mut paged) = (0, 0, 0);
    // SAFETY: the pointers are valid for the calls.
    unsafe {
        check("creating a pager", sys::pager_create(0, &mut pager))?;
        check("creating a port", sys::port_create(0, &mut port))?;
        let status = sys::pager_create_memory(pager, port, 11, PAGE_SIZE, 0, &mut paged);
        check("creating a paged object", status)?;
    }
    let mapper = start_waiting_map(s, paged, PERM_READ, 12)?;
    // SAFETY: the call takes no pointers.
    check("revoking meanwhile", unsafe {
        sys::pager_revoke(pager, paged)
    })?;
    ensure(
        "ending the mapping",
        wait(mapper, TERMINATED, in_time()).0 == 0,
    )?;
    ensure(
        "refusing a mapping of a revoked object",
        MAPPER[2].load(Ordering::Acquire) as i64 == ACCESS_DENIED,
    )
}
