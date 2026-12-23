//! The system call handlers, one per call in `kernel/syscalls.yaml`,
//! called by the generated dispatch after it has checked every handle
//! argument.

use super::{Checked, UserIn, UserOut, bytes_of, current_process};
use crate::aspace::Piece;
use crate::memory_object::{Held, MemoryObject};
use crate::paging::Policy;
use crate::process::{AddHandle, Process};
use crate::publish::{Outputs, Page, Work};
use crate::sched::Thread;

use crate::thread_arch::ThreadX86;
use crate::thread_state::{self, DEBUG_SIZE, GENERAL_SIZE, General};
use alloc::sync::Arc;
use alloc::vec::Vec;
use kernel_core::exception::{self, DEBUG_EVENTS};
use kernel_core::firmware;
use kernel_core::log::{MESSAGE_MAX, RECORD_SIZE, Severity};
use kernel_core::object::budget::{Budget, INFO_BUDGET, Scratch};

use kernel_core::object::channel::{BYTES_MAX, Endpoint, HANDLES_MAX, Message};
use kernel_core::object::handles::Handle;
use kernel_core::object::handles::{Entry, HANDLE_INVALID, HandleTable};
use kernel_core::object::memory::{INFO_MEMORY, PAGE_SIZE};
use kernel_core::object::resource::{
    INFO_RESOURCE, IOPORT_COUNT, KIND_BTI, KIND_DMA, KIND_FIRMWARE, KIND_IOPORT, KIND_IRQ,
    KIND_MMIO, KIND_MSI, KIND_POLICY, KIND_PRIORITY, KIND_ROOT, Request, Resource,
};

use kernel_core::object::stream::{QUEUE_BYTES as STREAM_QUEUE_BYTES, StreamEnd};
use kernel_core::object::{
    INFO_BASIC, NAME_MAX, Name, Object, ObjectType, PHYSICAL_MEMORY_DEFAULT_RIGHTS, basic_info,
    default_rights, downcast, rights,
};
use kernel_core::regions::{MapOptions, PERM_WRITE};
use kernel_core::signal::{self as sig, ACTION_SIZE, Action, Info, UNBLOCKABLE};
use kernel_core::status::Error;

/// Prepares the output `ranges` of `process` by obtaining writable
/// backing for every page, waiting for page requests as needed. Fails
/// with `InvalidArgs`, preparing nothing, when a range that is not empty
/// does not lie in the user address range. No lock may be held.
fn prepare(process: &Arc<Process>, ranges: &[(u64, u64)]) -> Result<Outputs<Held>, Error> {
    let fits = |&(addr, len): &(u64, u64)| len == 0 || crate::aspace::in_user_range(addr, len);

    if !ranges.iter().all(fits) {
        return Err(Error::InvalidArgs);
    }
    let aspace = process.aspace();
    let mut work = Work::new(crate::sched::preempt_point);
    Outputs::prepare(ranges, Some(process.budget()), &mut work, |page| {
        aspace.hold_for_write(page)
    })
}

/// Writes each of `values` from the start of the prepared output with
/// its index, then releases the outputs. Cannot fail.
fn publish(outputs: Outputs<Held>, values: &[&[u8]]) {
    let mut work = Work::new(crate::sched::preempt_point);
    for (output, bytes) in values.iter().enumerate() {
        outputs.write(output, 0, bytes, &mut work);
    }
    outputs.release(&mut work);
}

/// The object of a handle the dispatch has checked to be a `T`.
fn object<T: Object>(handle: Checked) -> Arc<T> {
    downcast(handle.object).expect("the dispatch checked the object type")
}

/// Adds a handle with `rights` for `object` to the calling process's
/// table, charged to its budget, and writes it to `out`, which is
/// prepared first.
fn give_with(object: Arc<dyn Object>, rights: u32, out: UserOut<Handle>) -> Result<(), Error> {
    let process = current_process()?;
    let outputs = prepare(&process, &[out.range(1)])?;

    let h = process
        .handles()
        .lock()
        .insert(object, rights, Some(process.budget()))?;
    publish(outputs, &[bytes_of(&[h])]);
    Ok(())
}

/// Like `give_with`, with the default rights for `kind`.
fn give(object: Arc<dyn Object>, kind: ObjectType, out: UserOut<Handle>) -> Result<(), Error> {
    give_with(object, default_rights(kind), out)
}

/// Adds handles for both `objects` with `rights` to the calling process's
/// table, charged to its budget, keeping neither unless both fit, and
/// writes them to `outs`, which are prepared first.
fn give_pair(
    objects: [Arc<dyn Object>; 2],
    rights: u32,
    outs: [UserOut<Handle>; 2],
) -> Result<(), Error> {
    let process = current_process()?;
    let outputs = prepare(&process, &[outs[0].range(1), outs[1].range(1)])?;
    let entries = objects.map(|object| kernel_core::object::handles::Entry::new(object, rights));

    let mut values = [0; 2];
    process.handles().lock().insert_many_then::<2>(
        &entries,
        Some(process.budget()),
        |handles| {
            values.copy_from_slice(handles);
            Ok(())
        },
    )?;
    publish(outputs, &[bytes_of(&values[..1]), bytes_of(&values[1..])]);
    Ok(())
}

pub fn handle_close(handle: Option<Checked>) -> Result<(), Error> {
    let Some(h) = handle else {
        return Ok(());
    };
    let process = current_process()?;
    let entry = process.handles().lock().remove(h.value)?;

    crate::wait::handle_closed(&process, h.value);
    // The object may go with the entry, and destroying it, as freeing the
    // frames of a large memory object, checks for reschedules only while
    // no lock is held.
    drop(entry);
    Ok(())
}

pub fn handle_duplicate(handle: Checked, rights: u32, out: UserOut<Handle>) -> Result<(), Error> {
    let process = current_process()?;
    let outputs = prepare(&process, &[out.range(1)])?;
    let new = process
        .handles()
        .lock()
        .duplicate(handle.value, rights, Some(process.budget()))?;
    publish(outputs, &[bytes_of(&[new])]);
    Ok(())
}

pub fn handle_replace(handle: Checked, rights: u32, out: UserOut<Handle>) -> Result<(), Error> {
    let process = current_process()?;
    let outputs = prepare(&process, &[out.range(1)])?;
    let new = process.handles().lock().replace(handle.value, rights)?;
    crate::wait::handle_closed(&process, handle.value);
    publish(outputs, &[bytes_of(&[new])]);
    Ok(())
}

/// The size of the largest information record.
const RECORD_MAX: usize = 0x40;

pub fn object_get_info(
    handle: Checked,
    topic: u32,
    buf: UserOut<u8>,
    len: u64,
    out_len: UserOut<u64>,
) -> Result<(), Error> {
    fn copy(record: &mut [u8; RECORD_MAX], from: &[u8]) -> usize {
        record[..from.len()].copy_from_slice(from);
        from.len()
    }

    let mut record = [0u8; RECORD_MAX];
    let mut list = Vec::new();
    let mut scratch = Scratch::new(Some(current_process()?.budget()));
    let kind = handle.object.header().kind();

    let size = match topic {
        INFO_BASIC => copy(&mut record, &basic_info(&*handle.object, handle.rights)),
        INFO_BUDGET if kind == ObjectType::Budget => {
            copy(&mut record, &object::<Budget>(handle).info())
        }
        INFO_MEMORY if kind == ObjectType::MemoryObject => {
            copy(&mut record, &object::<MemoryObject>(handle).info())
        }
        INFO_RESOURCE if kind == ObjectType::Resource => {
            copy(&mut record, &object::<Resource>(handle).info())
        }

        crate::process::INFO_PROCESS if kind == ObjectType::Process => {
            copy(&mut record, &object::<Process>(handle).info())
        }
        crate::sched::INFO_THREAD if kind == ObjectType::Thread => {
            copy(&mut record, &object::<Thread>(handle).info())
        }
        crate::process::INFO_THREADS if kind == ObjectType::Process => {
            list = object::<Process>(handle).thread_list(&mut scratch)?;
            list.len()
        }
        _ => return Err(Error::WrongType),
    };

    let record = match topic {
        crate::process::INFO_THREADS => &list[..],
        _ => &record[..size],
    };
    let size = record.len() as u64;
    // Both addresses are checked before anything is written.
    if !out_len.fits(1) || (len >= size && !buf.fits(size)) {
        return Err(Error::InvalidArgs);
    }
    let process = current_process()?;

    // A short buffer gets only the size.
    if len < size {
        let outputs = prepare(&process, &[out_len.range(1)])?;
        publish(outputs, &[bytes_of(&[size])]);
        return Err(Error::BufferTooSmall);
    }
    let outputs = prepare(&process, &[buf.range(size), out_len.range(1)])?;
    publish(outputs, &[record, bytes_of(&[size])]);
    Ok(())
}

pub fn budget_create(
    parent: Checked,
    kernel_limit: u64,
    page_limit: u64,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    let parent = object::<Budget>(parent);

    let budget = Budget::child(
        &parent,
        kernel_limit,
        page_limit,
        Some(current_process()?.budget()),
    )?;
    give(budget, ObjectType::Budget, out)
}

pub fn budget_set_limits(budget: Checked, kernel_limit: u64, page_limit: u64) -> Result<(), Error> {
    object::<Budget>(budget).set_limits(kernel_limit, page_limit);
    Ok(())
}

pub fn budget_set_thresholds(
    budget: Checked,
    kernel_threshold: u64,
    page_threshold: u64,
) -> Result<(), Error> {
    object::<Budget>(budget).set_thresholds(kernel_threshold, page_threshold);
    Ok(())
}

/// Reads an object name of `len` bytes from `name`.
fn read_name(name: UserIn<u8>, len: u64) -> Result<Name, Error> {
    let len = usize::try_from(len)
        .ok()
        .filter(|&l| l <= NAME_MAX)
        .ok_or(Error::InvalidArgs)?;
    let mut bytes = [0u8; NAME_MAX];
    name.read_bytes(&mut bytes[..len])?;
    Name::new(&bytes[..len])
}

pub fn process_create(
    budget: Checked,
    name: UserIn<u8>,
    name_len: u64,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    let name = read_name(name, name_len)?;
    let process = Process::new(&object(budget), name, true)?;
    give(process, ObjectType::Process, out)
}

pub fn thread_create(
    process: Checked,
    name: UserIn<u8>,
    name_len: u64,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    let name = read_name(name, name_len)?;
    let thread = Process::create_thread(&object(process), name, true)?;
    give(thread, ObjectType::Thread, out)
}

pub fn process_start(
    process: Checked,
    thread: Checked,
    entry: u64,
    stack: u64,
    arg: Option<Checked>,
    arg2: u64,
) -> Result<(), Error> {
    let caller = current_process()?;

    if let Some(arg) = &arg {
        caller
            .handles()
            .lock()
            .check(arg.value, &[], rights::TRANSFER)?;
    }
    let (process, thread) = (object::<Process>(process), object::<Thread>(thread));

    // The caller's table is locked until `arg` is closed in it, so the
    // handle cannot change in between. Process::start documents why it
    // may be locked within the new process's.
    let mut move_arg = |target: &mut HandleTable| {
        let arg = arg.as_ref().map_or(HANDLE_INVALID, |a| a.value);
        let mut table = caller.handles().lock_nested();

        let entry = table.check(arg, &[], rights::TRANSFER)?.clone();
        let handle = target.insert(entry.object.clone(), entry.rights, Some(caller.budget()))?;
        table.close(arg)?;
        drop(table);
        crate::wait::handle_closed(&caller, arg);
        Ok(handle)
    };

    let arg = arg.is_some().then_some(&mut move_arg as &mut AddHandle);
    Process::start(&process, &thread, entry, stack, arg, arg2)
}

pub fn thread_start(
    thread: Checked,
    entry: u64,
    stack: u64,
    arg1: u64,
    arg2: u64,
) -> Result<(), Error> {
    Process::start_thread(&object(thread), entry, stack, arg1, arg2)
}

pub fn thread_set_user_base(which: u32, value: u64) -> Result<(), Error> {
    let base = match which {
        0 => crate::thread_arch::UserBase::Fs,
        1 => crate::thread_arch::UserBase::Gs,
        _ => return Err(Error::InvalidArgs),
    };
    if value != 0 && !crate::aspace::in_user_range(value, 1) {
        return Err(Error::InvalidArgs);
    }
    crate::thread_arch::set_user_base(base, value);
    Ok(())
}

/// The calling thread. The return to user mode ends it once it is DEAD.
fn current_thread() -> Result<Arc<Thread>, Error> {
    crate::sched::current().ok_or(Error::BadHandle)
}

/// Ends `thread`, after a `THREAD_EXITING` report on its way back to
/// user mode when its process asks for thread events. A thread asked to
/// end is woken from a wait, a stop, a suspension or an exception so that
/// it gets there; a `NEW` one is made DEAD at once. A thread stopped in an
/// exception loses its report if it is still queued, and the exception is
/// not acted on. Nothing changes for one stopped in its exit report.
fn end_thread(thread: &Arc<Thread>) {
    use crate::sched::{EXCEPTION, NEW};

    let state = thread.state();
    if state == EXCEPTION {
        if thread.exception_kind() == exception::kind::THREAD_EXITING {
            return;
        }
        crate::exception::withdraw_report(thread);
    }

    match thread.process() {
        Some(process) if process.debug_events() && state != NEW => {
            thread.request_exit();
            crate::sched::wake_sleeper(thread);
            crate::sched::wake_suspended(thread);
            process.wake_stopped();
            crate::sched::resume_exception(thread, crate::sched::RESUMED);
        }
        _ => Process::kill_thread(thread),
    }
}

pub fn thread_exit() -> Result<(), Error> {
    end_thread(&current_thread()?);
    Ok(())
}

pub fn process_exit(code: i64) -> Result<(), Error> {
    current_process()?.terminate(code);
    Ok(())
}

pub fn task_kill(handle: Checked) -> Result<(), Error> {
    match handle.object.header().kind() {
        ObjectType::Process => object::<Process>(handle).terminate(-1),
        ObjectType::Budget => {
            let caller = current_process().ok();
            crate::process::kill_budget(&object::<Budget>(handle), caller.as_deref());
        }
        _ => end_thread(&object(handle)),
    }
    Ok(())
}

/// Fails with `InvalidArgs` unless every one of `values`, the addresses,
/// offsets and sizes of a memory call, is a multiple of the page size.
fn page_aligned(values: &[u64]) -> Result<(), Error> {
    match values.iter().all(|v| v.is_multiple_of(PAGE_SIZE)) {
        true => Ok(()),
        false => Err(Error::InvalidArgs),
    }
}

pub fn mem_create(size: u64, options: u32, out: UserOut<Handle>) -> Result<(), Error> {
    page_aligned(&[size])?;
    let mem = MemoryObject::new(Some(current_process()?.budget()), size, options)?;
    give(mem, ObjectType::MemoryObject, out)
}

/// Like `mem_create`, with the object, and the frames allocated for it,
/// charged to `budget` rather than to the caller's budget.
pub fn mem_create_charged(
    budget: Checked,
    size: u64,
    options: u32,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    page_aligned(&[size])?;

    let budget = object::<Budget>(budget);
    let mem = MemoryObject::new(Some(&budget), size, options)?;
    give(mem, ObjectType::MemoryObject, out)
}

/// `BELOW_4G` of `mem_create_contiguous` and `mem_create_pinned`.
const BELOW_4G: u32 = 1 << 0;

pub fn mem_create_physical(
    resource: Checked,
    base: u64,
    size: u64,
    cache: u32,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    if size == 0
        || base
            .checked_add(size)
            .is_none_or(|end| end > crate::cpu::max_phys_addr())
    {
        return Err(Error::OutOfRange);
    }

    if !object::<Resource>(resource).grants(KIND_MMIO, base, size) {
        return Err(Error::AccessDenied);
    }
    page_aligned(&[base, size])?;

    let policy = match cache {
        0 => Policy::Cached,
        1 => Policy::Uncached,
        2 => Policy::UncachedDevice,
        3 => Policy::WriteCombining,
        _ => return Err(Error::InvalidArgs),
    };
    if policy != Policy::Cached && crate::reserved::requires_cached(base, base + size) {
        return Err(Error::InvalidArgs);
    }
    if !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let budget = current_process()?.budget().clone();
    let mem = MemoryObject::new_physical(Some(&budget), base, size, policy)?;
    give_with(mem, PHYSICAL_MEMORY_DEFAULT_RIGHTS, out)
}

pub fn mem_create_contiguous(
    resource: Checked,
    size: u64,
    align_log2: u32,
    options: u32,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    if !object::<Resource>(resource).grants(KIND_DMA, 0, 0) {
        return Err(Error::AccessDenied);
    }

    page_aligned(&[size])?;
    if options & !BELOW_4G != 0 || !(12..=21).contains(&align_log2) || !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let budget = current_process()?.budget().clone();
    let mem = MemoryObject::new_contiguous(&budget, size, align_log2, options & BELOW_4G != 0)?;
    give_with(mem, PHYSICAL_MEMORY_DEFAULT_RIGHTS, out)
}

pub fn mem_create_pinned(
    resource: Checked,
    size: u64,
    options: u32,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    if !object::<Resource>(resource).grants(KIND_DMA, 0, 0) {
        return Err(Error::AccessDenied);
    }

    page_aligned(&[size])?;
    if options & !BELOW_4G != 0 || !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let budget = current_process()?.budget().clone();
    let mem = MemoryObject::new_pinned(&budget, size, options & BELOW_4G != 0)?;
    give_with(mem, PHYSICAL_MEMORY_DEFAULT_RIGHTS, out)
}

pub fn mem_get_physical(mem: Checked, out: UserOut<u64>) -> Result<(), Error> {
    let phys = object::<MemoryObject>(mem).physical_start()?;
    let outputs = prepare(&current_process()?, &[out.range(1)])?;
    publish(outputs, &[bytes_of(&[phys])]);
    Ok(())
}

/// The most page addresses `mem_get_physical_pages` stores at once.
const MAX_PHYSICAL_PAGES: u64 = 512;

pub fn mem_get_physical_pages(
    mem: Checked,
    first: u64,
    count: u64,
    out: UserOut<u64>,
) -> Result<(), Error> {
    if count > MAX_PHYSICAL_PAGES {
        return Err(Error::InvalidArgs);
    }

    let pages = object::<MemoryObject>(mem).physical_pages(first, count)?;
    let outputs = prepare(&current_process()?, &[out.range(count)])?;
    publish(outputs, &[bytes_of(&pages)]);
    Ok(())
}

pub fn mem_read(mem: Checked, offset: u64, buf: UserOut<u8>, len: u64) -> Result<(), Error> {
    let mem = object::<MemoryObject>(mem);
    if mem.is_physical() {
        return Err(Error::NotSupported);
    }
    mem.check_range(offset, len)?;
    if !buf.fits(len) {
        return Err(Error::InvalidArgs);
    }
    let process = current_process()?;
    let budget = Some(process.budget());
    let aspace = process.aspace();

    let mut work = Work::new(crate::sched::preempt_point);
    let mut source = mem.hold_for_read(offset, len, false, budget, &mut work)?;
    let outputs = Outputs::prepare(&[(buf.0, len)], budget, &mut work, |page| {
        aspace.hold_for_write(page)
    });
    let outputs = match outputs {
        Ok(outputs) => outputs,
        Err(e) => {
            source.release(&mut work);
            return Err(e);
        }
    };

    // Pages of the source that `buf` is backed by are copied first, so
    // that writing `buf` does not change what is still to be read.
    if let Err(e) = source.snapshot(outputs.frames(), budget, &mut work) {
        outputs.release(&mut work);
        source.release(&mut work);
        return Err(e);
    }
    // Bytes go through a kernel buffer, as `buf` may be backed by the
    // object itself.
    let mut chunk = [0u8; 256];
    let mut done = 0;

    while done < len {
        let at = offset + done;
        let n = ((PAGE_SIZE - at % PAGE_SIZE).min(len - done) as usize).min(chunk.len());
        source.read(at, &mut chunk[..n]);
        outputs.write(0, done, &chunk[..n], &mut work);
        done += n as u64;
    }
    outputs.release(&mut work);
    source.release(&mut work);
    Ok(())
}

pub fn mem_write(mem: Checked, offset: u64, buf: UserIn<u8>, len: u64) -> Result<(), Error> {
    let mem = object::<MemoryObject>(mem);
    if mem.is_physical() {
        return Err(Error::NotSupported);
    }
    mem.check_range(offset, len)?;
    if !buf.fits(len) {
        return Err(Error::InvalidArgs);
    }

    let mut done = 0;
    let mut work = Work::new(crate::sched::preempt_point);
    mem.write(offset, len, &mut work, |bytes| {
        buf.at(done).read_bytes(bytes)?;
        done += bytes.len() as u64;
        Ok(())
    })
}

pub fn mem_set_size(mem: Checked, size: u64) -> Result<(), Error> {
    page_aligned(&[size])?;
    object::<MemoryObject>(mem).set_size(size)
}

pub fn vm_map(
    process: Checked,
    options: u32,
    addr: u64,
    mem: Checked,
    offset: u64,
    len: u64,
    out_addr: UserOut<u64>,
) -> Result<(), Error> {
    let target = object::<Process>(process);

    let options = MapOptions::parse(options, addr, target.allows_write_execute())?;
    page_aligned(&[addr, offset])?;
    if len == 0 {
        return Err(Error::InvalidArgs);
    }
    let needed = options.rights();
    if mem.rights & needed != needed {
        return Err(Error::AccessDenied);
    }
    let handle_rights = mem.rights;
    let mem = object::<MemoryObject>(mem);

    mem.check_range(offset, len)?;
    mem.check_revoked()?;
    if options.perms & kernel_core::regions::PERM_WRITE != 0 {
        mem.check_writable()?;
    }

    if !out_addr.fits(1) {
        return Err(Error::InvalidArgs);
    }
    // The object's size is a whole number of pages, so the rounded length
    // fits it whenever `len` does.
    let size = len
        .checked_next_multiple_of(PAGE_SIZE)
        .ok_or(Error::InvalidArgs)?;

    let caller = current_process()?;
    let outputs = prepare(&caller, &[out_addr.range(1)])?;
    let aspace = target.aspace().clone();
    let max = MapOptions::allowed_by(handle_rights);
    let budget = Some(caller.budget());
    let start = aspace.add_region(options, addr, size, &mem, offset, max, budget)?;
    publish(outputs, &[bytes_of(&[start])]);
    Ok(())
}

/// The end of the `len` bytes from `addr`, rounded up to whole pages, or
/// `InvalidArgs` when `len` is zero, `addr` is not page-aligned, or the
/// rounded range overflows `u64`.
fn page_range_end(addr: u64, len: u64) -> Result<u64, Error> {
    if len == 0 || !addr.is_multiple_of(PAGE_SIZE) {
        return Err(Error::InvalidArgs);
    }
    let size = len
        .checked_next_multiple_of(PAGE_SIZE)
        .ok_or(Error::InvalidArgs)?;
    addr.checked_add(size).ok_or(Error::InvalidArgs)
}

pub fn vm_unmap(process: Checked, addr: u64, len: u64) -> Result<(), Error> {
    let end = page_range_end(addr, len)?;
    object::<Process>(process)
        .aspace()
        .remove_regions(addr, end, current_process()?.budget())
}

pub fn vm_set_inheritance(
    process: Checked,
    addr: u64,
    len: u64,
    inheritance: u32,
) -> Result<(), Error> {
    let end = page_range_end(addr, len)?;

    if inheritance > 2 {
        return Err(Error::InvalidArgs);
    }
    object::<Process>(process).aspace().set_inheritance(
        addr,
        end,
        inheritance,
        current_process()?.budget(),
    )
}

pub fn channel_create(
    options: u32,
    out0: UserOut<Handle>,
    out1: UserOut<Handle>,
) -> Result<(), Error> {
    if options != 0 {
        return Err(Error::InvalidArgs);
    }

    if !out0.fits(1) || !out1.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let process = current_process()?;
    let (a, b) = Endpoint::pair(Some(process.budget()))?;
    give_pair([a, b], default_rights(ObjectType::Channel), [out0, out1])
}

pub fn channel_write(
    channel: Checked,
    bytes: UserIn<u8>,
    len: u64,
    handles: UserIn<Handle>,
    count: u64,
) -> Result<(), Error> {
    let value = channel.value;
    let endpoint = object::<Endpoint>(channel);
    if len > BYTES_MAX as u64 {
        return Err(Error::OutOfRange);
    }
    let mut handle_buf = [0; HANDLES_MAX];
    let handle_count = read_send_handles(value, handles, count, &mut handle_buf)?;
    send_captured(
        &endpoint,
        bytes,
        len as usize,
        &handle_buf[..handle_count],
        None,
    )
}

/// Copies `count` handle values from `handles` into `out` once and checks
/// that none equals `value` or repeats an earlier entry.
fn read_send_handles(
    value: Handle,
    handles: UserIn<Handle>,
    count: u64,
    out: &mut [Handle; HANDLES_MAX],
) -> Result<usize, Error> {
    if count > HANDLES_MAX as u64 {
        return Err(Error::OutOfRange);
    }
    let count = count as usize;
    let values = &mut out[..count];
    handles.read_into(values)?;
    for (i, &h) in values.iter().enumerate() {
        if h == value || values[..i].contains(&h) {
            return Err(Error::InvalidArgs);
        }
    }
    Ok(count)
}

/// Fails with `InvalidArgs` when one of `entries` refers to `endpoint` or
/// to its peer, whatever handle value reached it.
fn reject_own_channel(endpoint: &Endpoint, entries: &[Entry]) -> Result<(), Error> {
    let own = [endpoint.header().koid(), endpoint.related_koid()];
    match entries
        .iter()
        .any(|e| own.contains(&e.object.header().koid()))
    {
        true => Err(Error::InvalidArgs),
        false => Ok(()),
    }
}

/// Writes the message of `len` bytes from `bytes` and the already-captured
/// `values` handles to `endpoint`, and moves the handles out of the
/// caller's table once it is written. With `id`, the message's transaction
/// ID is replaced by it first. No handle may refer to either end of the
/// channel. Wakes the caller of a call that the message replies to.
fn send_captured(
    endpoint: &Endpoint,
    bytes: UserIn<u8>,
    len: usize,
    values: &[Handle],
    id: Option<u32>,
) -> Result<(), Error> {
    let count = values.len();
    let process = current_process()?;
    // The message's charge covers its buffers from the start.
    let charge = process.budget().hold_kernel(Message::cost(len, count))?;
    let mut data = Vec::new();
    data.try_reserve_exact(len).map_err(|_| Error::NoMemory)?;

    fill_zeros(&mut data, len);
    bytes.read_bytes(&mut data)?;
    if let Some(id) = id {
        data[..4].copy_from_slice(&id.to_le_bytes());
    }
    #[cfg(feature = "fuzz")]
    crate::fuzz::pass(crate::fuzz::MESSAGE_HANDLES);

    let mut table = process.handles().lock();
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(count)
        .map_err(|_| Error::NoMemory)?;
    for &h in values.iter() {
        entries.push(table.check(h, &[], rights::TRANSFER)?.clone());
    }

    reject_own_channel(endpoint, &entries)?;
    let mut message = Message::charged(data, entries, Some(charge));
    message.charge_transit(process.budget())?;
    // A message that was not queued drops only its own references, as
    // the handles are still in the table.
    let delivered = endpoint.write(message).map_err(|(e, _)| e)?;

    for &h in values.iter() {
        table.remove(h).expect("checked above");
        crate::wait::handle_closed(&process, h);
    }
    if let Some((koid, id)) = delivered {
        crate::wait::reply_delivered(koid, id);
    }
    Ok(())
}

/// The size of the `channel_call` argument structure.
const CALL_ARGS_SIZE: usize = 0x40;

pub fn channel_call(
    channel: Checked,
    options: u32,
    deadline: i64,
    call_args: UserIn<u8>,
    out: UserOut<u8>,
) -> Result<(), Error> {
    if options != 0 || !out.fits(16) {
        return Err(Error::InvalidArgs);
    }

    let mut raw = [0u8; CALL_ARGS_SIZE];
    call_args.read_bytes(&mut raw)?;
    let field = |at: usize| u64::from_le_bytes(raw[at..at + 8].try_into().expect("8 bytes"));
    let (wr_len, wr_count) = (field(0x08), field(0x18));
    let (rd_cap, rd_handles_cap) = (field(0x28), field(0x38));
    if wr_len < 4 {
        return Err(Error::InvalidArgs);
    }
    let value = channel.value;
    let mut handle_buf = [0; HANDLES_MAX];
    let handle_count =
        read_send_handles(value, UserIn::new(field(0x10)), wr_count, &mut handle_buf)?;
    let handle_values = &handle_buf[..handle_count];
    let endpoint: Arc<Endpoint> = object(channel);
    let process = current_process()?;

    // The request's handles go on every failure before the request is
    // written but those about the handles themselves, so that the caller
    // never holds them after the call.
    let unwritten = |e: Error| {
        if !matches!(e, Error::InvalidArgs | Error::AccessDenied) {
            close_captured_handles(&process, handle_values);
        }
        e
    };
    if wr_len > BYTES_MAX as u64 {
        return Err(unwritten(Error::OutOfRange));
    }
    let id = endpoint
        .begin_call(Some(process.budget()))
        .map_err(unwritten)?;
    let request = send_captured(
        &endpoint,
        UserIn::new(field(0x00)),
        wr_len as usize,
        handle_values,
        Some(id),
    )
    .map_err(unwritten);

    let reply =
        request.and_then(|()| crate::wait::wait_call(&endpoint, &process, value, id, deadline));
    let reply = match reply {
        Ok(reply) => reply,
        Err(e) => {
            // A reply that came meanwhile is dropped with no lock held.
            drop(endpoint.abandon_call(id));
            return Err(e);
        }
    };

    let (rd_bytes, rd_handles) = (
        UserOut::<u8>::new(field(0x20)),
        UserOut::<Handle>::new(field(0x30)),
    );
    let sizes = [UserOut::new(out.0), UserOut::new(out.0 + 8)];
    let (len, count) = (reply.bytes.len() as u64, reply.handles.len() as u64);
    // The reply and its handles go when it is dropped on failure.
    if len > rd_cap || count > rd_handles_cap {
        publish_sizes(&process, &sizes, len, count)?;
        return Err(Error::BufferTooSmall);
    }

    if !rd_bytes.fits(len) || !rd_handles.fits(count) {
        return Err(Error::InvalidArgs);
    }
    let ranges = message_ranges(&rd_bytes, &rd_handles, &sizes, len, count);
    let outputs = prepare(&process, &ranges)?;
    let installed = crate::output::install(
        &reply.handles,
        &mut process.handles().lock(),
        Some(process.budget()),
    );
    let mut work = Work::new(crate::sched::preempt_point);

    match installed {
        Ok(values) => {
            let handles = &values[..count as usize];
            crate::output::deliver(outputs, &reply.bytes, handles, &mut work);
            Ok(())
        }
        Err(e) => {
            end_undelivered(outputs, e, len, count, &mut work);
            Err(e)
        }
    }
}

/// Closes those of the already-captured `values` handles that are still in
/// the caller's table.
fn close_captured_handles(process: &Arc<Process>, values: &[Handle]) {
    for &h in values {
        // One at a time, as `handle_close` does: an object that goes with
        // its entry is destroyed with no lock held.
        let Ok(entry) = process.handles().lock().remove(h) else {
            continue;
        };
        crate::wait::handle_closed(process, h);
        drop(entry);
    }
}

/// Ends a delivery that failed with `e` after its outputs were prepared:
/// writes only the two sizes when the table could not hold the handles,
/// and releases the outputs.
fn end_undelivered<F: FnMut()>(
    outputs: Outputs<Held>,
    e: Error,
    len: u64,
    count: u64,
    work: &mut Work<F>,
) {
    if e == Error::NoResources {
        crate::output::deliver_sizes(outputs, len, count, work);
    } else {
        outputs.release(work);
    }
}

/// The output ranges of a received message of `len` bytes and `count`
/// handles: its bytes, its handles and the two sizes.
fn message_ranges(
    bytes: &UserOut<u8>,
    handles: &UserOut<Handle>,
    sizes: &[UserOut<u64>; 2],
    len: u64,
    count: u64,
) -> [(u64, u64); 4] {
    [
        bytes.range(len),
        handles.range(count),
        sizes[0].range(1),
        sizes[1].range(1),
    ]
}

/// Prepares and writes only the two sizes of a received message.
fn publish_sizes(
    process: &Arc<Process>,
    sizes: &[UserOut<u64>; 2],
    len: u64,
    count: u64,
) -> Result<(), Error> {
    let outputs = prepare(process, &[sizes[0].range(1), sizes[1].range(1)])?;
    publish(outputs, &[bytes_of(&[len]), bytes_of(&[count])]);
    Ok(())
}

/// Why `channel_read` did not take the message it prepared for.
enum NotTaken {
    /// The oldest message is no longer one of the sizes prepared for.
    Changed,
    Failed(Error),
}

impl From<Error> for NotTaken {
    fn from(e: Error) -> NotTaken {
        NotTaken::Failed(e)
    }
}

pub fn channel_read(
    channel: Checked,
    bytes: UserOut<u8>,
    bytes_cap: u64,
    handles: UserOut<Handle>,
    handles_cap: u64,
    out_len: UserOut<u64>,
    out_count: UserOut<u64>,
) -> Result<(), Error> {
    if !out_len.fits(1) || !out_count.fits(1) {
        return Err(Error::InvalidArgs);
    }

    let process = current_process()?;
    let endpoint = object::<Endpoint>(channel);
    let sizes = [out_len, out_count];

    // The outputs are prepared for the oldest message's sizes with no lock
    // held; when another reader takes it meanwhile, this one starts again.
    loop {
        let (len, count) = endpoint.front_sizes()?;
        if len > bytes_cap || count > handles_cap {
            publish_sizes(&process, &sizes, len, count)?;
            return Err(Error::BufferTooSmall);
        }

        if !bytes.fits(len) || !handles.fits(count) {
            return Err(Error::InvalidArgs);
        }
        let outputs = prepare(
            &process,
            &message_ranges(&bytes, &handles, &sizes, len, count),
        )?;

        let mut table = process.handles().lock();
        let taken = endpoint.take(|data, entries| {
            if (data.len() as u64, entries.len() as u64) != (len, count) {
                return Err(NotTaken::Changed);
            }
            Ok(crate::output::install(
                entries,
                &mut table,
                Some(process.budget()),
            )?)
        });

        drop(table);
        let mut work = Work::new(crate::sched::preempt_point);
        match taken {
            Ok((values, message)) => {
                let handles = &values[..count as usize];
                crate::output::deliver(outputs, &message.bytes, handles, &mut work);
                return Ok(());
            }

            Err(NotTaken::Changed) => outputs.release(&mut work),
            Err(NotTaken::Failed(e)) => {
                // The message stays queued.
                end_undelivered(outputs, e, len, count, &mut work);
                return Err(e);
            }
        }
    }
}

pub fn exception_channel_create(
    process: Checked,
    options: u32,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    if options & !DEBUG_EVENTS != 0 || !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let caller = current_process()?;
    let end = Process::create_exception_channel(&object(process), options, caller.budget())?;
    give(end, ObjectType::Channel, out)
}

pub fn thread_resume_from_exception(
    thread: Checked,
    report_id: u64,
    action: u32,
) -> Result<(), Error> {
    let thread = object::<Thread>(thread);
    // A report that a later one replaced is stale.
    if thread.state() != crate::sched::EXCEPTION || thread.report_id() != report_id {
        return Err(Error::BadState);
    }

    match action {
        exception::RESUME => {
            crate::sched::resume_exception(&thread, crate::sched::RESUMED);
        }
        exception::TERMINATE => {
            if let Some(process) = thread.process() {
                process.terminate(exception::EXIT_CODE);
            }
        }

        exception::DELIVER_SIGNAL => {
            let event = thread.exception_kind();
            if event == exception::kind::THREAD_STARTING || event == exception::kind::THREAD_EXITING
            {
                return Err(Error::BadState);
            }
            crate::sched::resume_exception(&thread, crate::sched::DELIVER_SIGNAL);
        }
        _ => return Err(Error::InvalidArgs),
    }
    Ok(())
}

pub fn process_get_thread(process: Checked, koid: u64, out: UserOut<Handle>) -> Result<(), Error> {
    let process = object::<Process>(process);
    let mut scratch = Scratch::new(Some(current_process()?.budget()));
    let thread = process.thread(koid, &mut scratch)?.ok_or(Error::NotFound)?;
    give(thread, ObjectType::Thread, out)
}

/// The parts of the `len` bytes from `addr` in the address space of
/// `process` for a debug access, listed in room charged to `scratch`.
/// Fails with `AccessDenied` when a part is backed by a revoked paged
/// object, then with `NotFound` when a byte lies in no region or in one
/// without permissions, then with `NotSupported` when a part is backed by
/// a physical object.
fn debug_pieces(
    process: &Process,
    addr: u64,
    len: u64,
    scratch: &mut Scratch,
) -> Result<Vec<Piece>, Error> {
    let (pieces, gap) = process.aspace().pieces(addr, len, scratch)?;

    for piece in &pieces {
        piece.mem.check_revoked()?;
    }
    if gap || pieces.iter().any(|p| p.perms == 0) {
        return Err(Error::NotFound);
    }
    if pieces.iter().any(|p| p.mem.is_physical()) {
        return Err(Error::NotSupported);
    }
    Ok(pieces)
}

pub fn process_read_memory(
    process: Checked,
    addr: u64,
    buf: UserOut<u8>,
    len: u64,
) -> Result<(), Error> {
    let target = object::<Process>(process);

    let caller = current_process()?;
    let budget = Some(caller.budget());
    let mut scratch = Scratch::new(budget);
    let pieces = debug_pieces(&target, addr, len, &mut scratch)?;
    if !buf.fits(len) {
        return Err(Error::InvalidArgs);
    }

    // Every page is obtained and kept before any byte is written, so
    // that revocation either fails the call here or waits for it.
    let mut work = Work::new(crate::sched::preempt_point);
    let mut sources = Vec::new();
    scratch.reserve_exact(&mut sources, pieces.len())?;
    for piece in &pieces {
        match piece
            .mem
            .hold_for_read(piece.offset, piece.len, false, budget, &mut work)
        {
            Ok(source) => sources.push(source),
            Err(e) => {
                for source in sources {
                    source.release(&mut work);
                }
                return Err(e);
            }
        }
    }

    let aspace = caller.aspace();
    let outputs = match Outputs::prepare(&[(buf.0, len)], budget, &mut work, |page| {
        aspace.hold_for_write(page)
    }) {
        Ok(outputs) => outputs,
        Err(e) => {
            for source in sources {
                source.release(&mut work);
            }
            return Err(e);
        }
    };
    // Pages of a source that `buf` is backed by are copied first, so that
    // writing `buf` does not change what is still to be read.
    for source in &mut sources {
        if let Err(e) = source.snapshot(outputs.frames(), budget, &mut work) {
            outputs.release(&mut work);
            for source in sources {
                source.release(&mut work);
            }
            return Err(e);
        }
    }
    // Bytes go through a kernel buffer, as `buf` may be backed by a
    // source.
    let mut chunk = [0u8; 256];
    let mut done = 0;

    for (piece, source) in pieces.iter().zip(&sources) {
        let end = piece.offset + piece.len;
        let mut at = piece.offset;
        while at < end {
            let n = ((PAGE_SIZE - at % PAGE_SIZE).min(end - at) as usize).min(chunk.len());
            source.read(at, &mut chunk[..n]);
            outputs.write(0, done, &chunk[..n], &mut work);
            at += n as u64;
            done += n as u64;
        }
    }

    outputs.release(&mut work);
    for source in sources {
        source.release(&mut work);
    }
    Ok(())
}

pub fn process_write_memory(
    process: Checked,
    addr: u64,
    buf: UserIn<u8>,
    len: u64,
) -> Result<(), Error> {
    let target = object::<Process>(process);
    let caller = current_process()?;
    let mut scratch = Scratch::new(Some(caller.budget()));

    let pieces = debug_pieces(&target, addr, len, &mut scratch)?;
    let refused = |p: &Piece| p.max & PERM_WRITE == 0 || p.mem.check_writable().is_err();
    if pieces.iter().any(refused) {
        return Err(Error::AccessDenied);
    }
    if !buf.fits(len) {
        return Err(Error::InvalidArgs);
    }
    let mut work = Work::new(crate::sched::preempt_point);

    // The caller's buffer is held whole first, so that reading it cannot
    // fail once a byte has been written.
    let first_source = buf.0 / PAGE_SIZE * PAGE_SIZE;
    let source_count = match len {
        0 => 0,
        _ => (buf.0 + len).div_ceil(PAGE_SIZE) - buf.0 / PAGE_SIZE,
    };
    let mut sources = Vec::new();
    scratch.reserve_exact(&mut sources, source_count as usize)?;
    let aspace = caller.aspace();

    for page in 0..source_count {
        work.item();
        match aspace.hold_for_read(first_source + page * PAGE_SIZE) {
            Ok(held_page) => sources.push(held_page),
            Err(e) => {
                for page in sources {
                    page.release(&mut work);
                }
                return Err(e);
            }
        }
    }

    // Every page is held before any byte is written: holding checks the
    // seal and revocation again, marks the page written, and keeps both
    // off until the pages are let go.
    let page_range = |p: &Piece| p.offset / PAGE_SIZE..(p.offset + p.len).div_ceil(PAGE_SIZE);
    let count: u64 = pieces.iter().map(|p| page_range(p).count() as u64).sum();
    let mut held = Vec::new();
    if let Err(e) = scratch.reserve_exact(&mut held, count as usize) {
        for page in sources {
            page.release(&mut work);
        }
        return Err(e);
    }
    for piece in &pieces {
        for index in page_range(piece) {
            work.item();
            match piece.mem.hold_for_debug(index) {
                Ok(held_page) => held.push(held_page),
                Err(e) => {
                    for page in held.into_iter().chain(sources) {
                        page.release(&mut work);
                    }
                    return Err(e);
                }
            }
        }
    }

    // Snapshot any source page that shares a backing frame with a
    // destination page so forward chunked writes do not overwrite unread
    // bytes from `buf`.
    let budget = caller.budget();
    let mut target_frames = Vec::new();
    let mut copies: Vec<Option<u64>> = Vec::new();
    let snapshot_res = (|| -> Result<(), Error> {
        scratch.reserve_exact(&mut target_frames, held.len())?;
        for page in &held {
            if let Some(phys) = page.frame() {
                target_frames.push(phys);
            }
        }
        if target_frames.is_empty() {
            return Ok(());
        }
        target_frames.sort_unstable();
        for (i, source) in sources.iter().enumerate() {
            let Some(phys) = source.frame() else {
                continue;
            };

            work.item();
            if target_frames.binary_search(&phys).is_err() {
                continue;
            }
            if copies.is_empty() {
                scratch.reserve_exact(&mut copies, sources.len())?;
                copies.resize(sources.len(), None);
            }
            budget.charge_kernel(PAGE_SIZE)?;
            let Some(copy) = kernel_core::frames::alloc_frame() else {
                budget.release_kernel(PAGE_SIZE);
                return Err(Error::NoMemory);
            };
            work.copy(PAGE_SIZE as usize);
            // SAFETY: both frames are valid and disjoint; `source` is held
            // and `copy` was just allocated.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    source.base() as *const u8,
                    kernel_core::arch::frame_address(copy) as *mut u8,
                    PAGE_SIZE as usize,
                );
            }
            copies[i] = Some(copy);
        }

        Ok(())
    })();
    if let Err(e) = snapshot_res {
        for copy in copies.into_iter().flatten() {
            if let Some(frames) = kernel_core::frames::FRAMES.lock().as_mut() {
                frames.free(copy, 1);
            }
            budget.release_kernel(PAGE_SIZE);
        }
        for page in held.into_iter().chain(sources) {
            page.release(&mut work);
        }
        return Err(e);
    }
    // The bytes reach the frames through the direct map. The processor
    // invalidates cached instructions that a write changes by physical
    // address, so the target runs the new bytes once it returns to user
    // mode on this, the only, processor. Bytes go through a kernel buffer,
    // as a source page may be a destination page too.
    let mut pages = held.iter();
    let mut chunk = [0u8; 256];
    let mut done = 0;

    for piece in &pieces {
        let end = piece.offset + piece.len;
        let mut at = piece.offset;

        while at < end {
            let page = pages.next().expect("a held page for every page");
            let to = end.min((at / PAGE_SIZE + 1) * PAGE_SIZE);

            while at < to {
                let from = buf.0 + done;
                let source_index = ((from - first_source) / PAGE_SIZE) as usize;
                let source_base = match copies.get(source_index).copied().flatten() {
                    Some(copy) => kernel_core::arch::frame_address(copy) as *const u8,
                    None => sources[source_index].base() as *const u8,
                };
                let n = ((to - at).min(PAGE_SIZE - from % PAGE_SIZE) as usize).min(chunk.len());
                work.copy(n);

                // SAFETY: both pages are held, so their frames stay their
                // objects', and `n` bytes from each offset lie inside them.
                unsafe {
                    let out = source_base.add((from % PAGE_SIZE) as usize);
                    core::ptr::copy_nonoverlapping(out, chunk.as_mut_ptr(), n);
                    let into = page.base().add((at % PAGE_SIZE) as usize);
                    core::ptr::copy_nonoverlapping(chunk.as_ptr(), into, n);
                }

                at += n as u64;
                done += n as u64;
            }
        }
    }
    for copy in copies.into_iter().flatten() {
        if let Some(frames) = kernel_core::frames::FRAMES.lock().as_mut() {
            frames.free(copy, 1);
        }
        budget.release_kernel(PAGE_SIZE);
    }
    for page in held.into_iter().chain(sources) {
        page.release(&mut work);
    }
    Ok(())
}

pub fn thread_suspend(thread: Checked) -> Result<(), Error> {
    let thread = object::<Thread>(thread);
    thread.suspend()?;
    // A thread in a wait or a stop leaves it to be suspended.
    crate::sched::wake_sleeper(&thread);
    if let Some(process) = thread.process() {
        process.wake_stopped();
    }
    Ok(())
}

pub fn thread_resume(thread: Checked) -> Result<(), Error> {
    let thread = object::<Thread>(thread);
    if thread.resume()? {
        crate::sched::wake_suspended(&thread);
    }
    Ok(())
}

/// The kinds of thread state.
const STATE_GENERAL: u32 = 0;
const STATE_EXTENDED: u32 = 1;
const STATE_DEBUG: u32 = 2;

/// The size of the layout of state `kind`.
fn state_size(kind: u32) -> Result<u64, Error> {
    match kind {
        STATE_GENERAL => Ok(GENERAL_SIZE as u64),
        STATE_EXTENDED => Ok(8 + crate::context::extended_state_size() as u64),
        STATE_DEBUG => Ok(DEBUG_SIZE as u64),
        _ => Err(Error::InvalidArgs),
    }
}

pub fn thread_read_state(
    thread: Checked,
    kind: u32,
    buf: UserOut<u8>,
    len: u64,
) -> Result<(), Error> {
    let thread = object::<Thread>(thread);
    let size = state_size(kind)?;
    if len < size {
        return Err(Error::BufferTooSmall);
    }

    if !buf.fits(size) {
        return Err(Error::InvalidArgs);
    }
    let outputs = prepare(&current_process()?, &[buf.range(size)])?;
    if kind == STATE_DEBUG {
        let regs = thread.with_stopped_debug(|r| *r).ok_or(Error::BadState)?;
        publish(outputs, &[&thread_state::debug_bytes(&regs)]);
        return Ok(());
    }

    // The state is copied to kernel buffers while the thread is held and
    // published after it is let go.
    let mut general = [0u8; GENERAL_SIZE];
    let mut extended = Vec::new();
    let mut scratch = Scratch::new(Some(current_process()?.budget()));
    if kind == STATE_EXTENDED {
        scratch.reserve_exact(&mut extended, size as usize)?;
    }
    thread
        .with_stopped_state(|frame, bases, ext| match kind {
            STATE_GENERAL => general = General::from_frame(frame, bases[0], bases[1]).bytes(),
            _ => {
                extended.extend_from_slice(&(ext.bytes().len() as u64).to_le_bytes());
                extended.extend_from_slice(ext.bytes());
            }
        })
        .ok_or(Error::BadState)?;

    match kind {
        STATE_GENERAL => publish(outputs, &[&general]),
        _ => publish(outputs, &[&extended]),
    }
    Ok(())
}

pub fn thread_write_state(
    thread: Checked,
    kind: u32,
    buf: UserIn<u8>,
    len: u64,
) -> Result<(), Error> {
    let thread = object::<Thread>(thread);
    let size = state_size(kind)?;
    if len < size {
        return Err(Error::BufferTooSmall);
    }
    let mut bytes = Vec::new();

    let mut scratch = Scratch::new(Some(current_process()?.budget()));
    scratch.reserve_exact(&mut bytes, size as usize)?;
    fill_zeros(&mut bytes, size as usize);
    buf.read_bytes(&mut bytes)?;
    if kind == STATE_DEBUG {
        let state: &[u8; DEBUG_SIZE] = bytes[..].try_into().expect("the DEBUG size");
        let user = |a| crate::aspace::in_user_range(a, 1);
        let regs = thread_state::parse_debug(state, user).ok_or(Error::InvalidArgs)?;
        return thread
            .with_stopped_debug(|r| *r = regs)
            .ok_or(Error::BadState);
    }

    if kind == STATE_GENERAL {
        let state: &[u8; GENERAL_SIZE] = bytes[..].try_into().expect("the GENERAL size");
        let user = |a| crate::aspace::in_user_range(a, 1);
        let general = General::parse(state, user).ok_or(Error::InvalidArgs)?;

        return thread
            .with_stopped_state(|frame, bases, _| {
                general.apply(frame);
                *bases = [general.fs_base, general.gs_base];
            })
            .ok_or(Error::BadState);
    }
    let (count, area) = bytes.split_at(8);
    let count = u64::from_le_bytes(count.try_into().expect("8 bytes"));

    thread
        .with_stopped_state(|_, _, ext| {
            let mask = crate::context::mxcsr_mask();
            if count != area.len() as u64
                || !thread_state::xsave_loadable(area, crate::context::xcr0(), mask)
            {
                return Err(Error::InvalidArgs);
            }
            let target = ext.bytes_mut();
            target.copy_from_slice(area);
            thread_state::set_mxcsr_mask(target, mask);
            Ok(())
        })
        .ok_or(Error::BadState)?
}

pub fn signal_set_action(signo: u32, action: UserIn<u8>, old: UserOut<u8>) -> Result<(), Error> {
    if !sig::valid(signo) {
        return Err(Error::InvalidArgs);
    }

    let new = if action.is_null() {
        None
    } else {
        if signo == sig::KILL || signo == sig::STOP {
            return Err(Error::InvalidArgs);
        }
        let mut bytes = [0u8; ACTION_SIZE];
        action.read_bytes(&mut bytes)?;
        Some(Action::parse(&bytes, |a| {
            crate::aspace::in_user_range(a, 1)
        })?)
    };

    if !old.is_null() && !old.fits(ACTION_SIZE as u64) {
        return Err(Error::InvalidArgs);
    }
    let process = current_process()?;
    let threads = process.live_threads(&mut Scratch::new(Some(process.budget())))?;
    let outputs = prepare_optional(&process, &old, ACTION_SIZE as u64)?;
    let mut state = process.signals().lock();
    let slot = signo as usize - 1;
    let previous = state.actions[slot].bytes();

    if let Some(new) = new {
        state.actions[slot] = new;
        if new.ignores(signo) {
            crate::signal::discard(&mut state, &threads, sig::bit(signo));
        }
    }
    drop(state);
    publish_optional(outputs, &old, &previous);
    Ok(())
}

/// Prepares the output of `len` values at `out`, which has been checked
/// to fit, unless its address is zero, in which case nothing is prepared
/// and publishing writes nothing.
fn prepare_optional<T: super::Plain>(
    process: &Arc<Process>,
    out: &UserOut<T>,
    len: u64,
) -> Result<Outputs<Held>, Error> {
    match out.is_null() {
        true => prepare(process, &[(0, 0)]),

        false => prepare(process, &[out.range(len)]),
    }
}

pub fn signal_set_mask(how: u32, mask: u64, old: UserOut<u64>) -> Result<(), Error> {
    if how > 2 {
        return Err(Error::InvalidArgs);
    }
    if !old.is_null() && !old.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let outputs = prepare_optional(&current_process()?, &old, 1)?;
    let thread = current_thread()?;
    let mut state = thread.signals().lock();

    let previous = state.mask;
    let mask = mask & !UNBLOCKABLE;
    state.mask = match how {
        0 => state.mask | mask,
        1 => state.mask & !mask,
        _ => mask,
    };
    drop(state);
    publish_optional(outputs, &old, bytes_of(&[previous]));
    Ok(())
}

/// Gives the calling thread `mask`, without `KILL` and `STOP`, as the
/// temporary mask of its next system call, replacing any earlier one.
pub fn signal_set_wait_mask(mask: u64) -> Result<(), Error> {
    current_thread()?.signals().lock().wait_mask = Some(mask & !UNBLOCKABLE);
    Ok(())
}

/// Publishes `bytes` to an output `prepare_optional` prepared for `out`.
fn publish_optional<T: super::Plain>(outputs: Outputs<Held>, out: &UserOut<T>, bytes: &[u8]) {
    match out.is_null() {
        true => publish(outputs, &[]),
        false => publish(outputs, &[bytes]),
    }
}

/// The minimum size of an alternate signal stack.
const ALTSTACK_MIN: u64 = 16384;

pub fn signal_set_altstack(base: u64, size: u64, old: UserOut<u64>) -> Result<(), Error> {
    let remove = base == 0 && size == 0;
    if !remove && (size < ALTSTACK_MIN || !crate::aspace::in_user_range(base, size)) {
        return Err(Error::InvalidArgs);
    }
    if !old.is_null() && !old.fits(2) {
        return Err(Error::InvalidArgs);
    }
    let outputs = prepare_optional(&current_process()?, &old, 2)?;
    let user_rsp = super::current_user_rsp().ok_or(Error::BadState)?;
    let thread = current_thread()?;

    let mut state = thread.signals().lock();
    if state.on_altstack(user_rsp) {
        return Err(Error::BadState);
    }
    let (b, s) = state.altstack;
    state.altstack = (base, size);
    drop(state);
    publish_optional(outputs, &old, bytes_of(&[b, s]));
    Ok(())
}

pub fn process_signal(process: Checked, signo: u32, value: u64) -> Result<(), Error> {
    if signo == 0 {
        return Ok(());
    }
    if signo > sig::SIG_MAX {
        return Err(Error::InvalidArgs);
    }
    let process = object::<Process>(process);
    let state = process.state();
    if state != crate::process::RUNNING && state != crate::process::STOPPED {
        return Err(Error::BadState);
    }

    let sender = current_process()?;
    let info = Info {
        signo,
        code: sig::CODE_PROCESS,
        sender_koid: sender.header().koid(),
        value,
        ..Info::default()
    };
    crate::signal::send(&process, None, info, sender.budget())
}

pub fn thread_signal(thread: Checked, signo: u32, value: u64) -> Result<(), Error> {
    if !sig::valid(signo) {
        return Err(Error::InvalidArgs);
    }
    let thread = object::<Thread>(thread);
    let state = thread.state();

    let process = thread.process().cloned();
    let (Some(process), false) = (
        process,
        state == crate::sched::NEW || state == crate::sched::DEAD,
    ) else {
        return Err(Error::BadState);
    };

    let sender = current_process()?;
    let info = Info {
        signo,
        code: sig::CODE_THREAD,
        sender_koid: sender.header().koid(),
        value,
        ..Info::default()
    };
    crate::signal::send(&process, Some(&thread), info, sender.budget())
}

pub fn signal_get_pending(out: UserOut<u64>) -> Result<(), Error> {
    if !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let thread = current_thread()?;
    let process = current_process()?;

    let outputs = prepare(&process, &[out.range(1)])?;
    publish(
        outputs,
        &[bytes_of(&[crate::signal::pending_mask(&process, &thread)])],
    );
    Ok(())
}

pub fn signal_return(context: u64) -> Result<(), Error> {
    // The context replaces every register on the way back to user mode,
    // so the status this returns is never seen.
    current_thread()?.request_sigreturn(context.max(1));
    Ok(())
}

pub fn signal_wait(mask: u64, deadline: i64, out: UserOut<u8>) -> Result<(), Error> {
    if !out.fits(sig::INFO_SIZE as u64) {
        return Err(Error::InvalidArgs);
    }
    let process = current_process()?;

    // The signal stays pending until its output is prepared; when another
    // thread takes it meanwhile, this one waits again.
    loop {
        crate::signal::wait_pending(mask, deadline)?;
        let outputs = prepare(&process, &[out.range(sig::INFO_SIZE as u64)])?;
        if let Some(info) = crate::signal::take_pending(mask) {
            publish(outputs, &[&info.bytes()]);
            return Ok(());
        }
        drop(outputs);
    }
}

pub fn log_write(_log: Checked, severity: u32, message: UserIn<u8>, len: u64) -> Result<(), Error> {
    let severity = Severity::from_u32(severity).ok_or(Error::InvalidArgs)?;
    if len > MESSAGE_MAX as u64 {
        return Err(Error::InvalidArgs);
    }
    let mut bytes = [0u8; MESSAGE_MAX];
    let bytes = &mut bytes[..len as usize];

    message.read_bytes(bytes)?;
    if core::str::from_utf8(bytes).is_err() {
        return Err(Error::InvalidArgs);
    }
    crate::log::write_user(current_process()?.header().koid(), severity, bytes);
    Ok(())
}

pub fn log_read(_log: Checked, after: u64, out: UserOut<u8>) -> Result<(), Error> {
    if !out.fits(RECORD_SIZE as u64) {
        return Err(Error::InvalidArgs);
    }
    let outputs = prepare(&current_process()?, &[out.range(RECORD_SIZE as u64)])?;
    let record = crate::log::next_after(after).ok_or(Error::ShouldWait)?;
    publish(outputs, &[&record.bytes()]);
    Ok(())
}

pub fn log_console_release(_log: Checked) -> Result<(), Error> {
    crate::console::release();
    Ok(())
}

pub fn clock_get_monotonic(out: UserOut<i64>) -> Result<(), Error> {
    if !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let outputs = prepare(&current_process()?, &[out.range(1)])?;
    publish(outputs, &[bytes_of(&[kernel_core::arch::monotonic_now()])]);
    Ok(())
}

pub fn thread_sleep(deadline: i64) -> Result<(), Error> {
    crate::signal::sleep(deadline)
}

pub fn thread_yield() -> Result<(), Error> {
    crate::sched::yield_now();
    Ok(())
}

/// Checks that `resource` is a `FIRMWARE` resource, and reads the name of
/// a Mikros variable of `len` bytes from `name` in its UCS-2 form.
fn variable_name(
    resource: Checked,
    name: UserIn<u8>,
    len: u64,
) -> Result<[u16; firmware::NAME_MAX + 1], Error> {
    if object::<Resource>(resource).kind() != KIND_FIRMWARE {
        return Err(Error::WrongType);
    }

    let len = usize::try_from(len)
        .ok()
        .filter(|&l| l <= firmware::NAME_MAX)
        .ok_or(Error::InvalidArgs)?;
    let mut bytes = [0u8; firmware::NAME_MAX];
    name.read_bytes(&mut bytes[..len])?;
    firmware::name(&bytes[..len])
}

pub fn firmware_variable_get(
    resource: Checked,
    name: UserIn<u8>,
    name_len: u64,
    buffer: UserOut<u8>,
    size: u64,
    actual: UserOut<u64>,
    attributes: UserOut<u32>,
) -> Result<(), Error> {
    let name = variable_name(resource, name, name_len)?;

    if !actual.fits(1) || !attributes.fits(1) || !buffer.fits(size) {
        return Err(Error::InvalidArgs);
    }
    let room = usize::try_from(size).map_or(firmware::GET_MAX, |s| s.min(firmware::GET_MAX));
    let mut data = Vec::new();
    data.try_reserve_exact(room).map_err(|_| Error::NoMemory)?;
    data.resize(room, 0);
    let (status, len, attrs) = crate::uefi::get_variable(&name, &mut data)?;
    let process = current_process()?;

    if status == firmware::EFI_BUFFER_TOO_SMALL {
        let needed = len as u64;
        // A variable that fits `size` but not what the kernel reads at
        // once cannot be read.
        if needed <= size {
            return Err(Error::NoResources);
        }

        let outputs = prepare(&process, &[actual.range(1)])?;
        publish(outputs, &[bytes_of(&[needed])]);
        return Err(Error::BufferTooSmall);
    }
    firmware::result(status)?;
    let len = len.min(data.len());

    let outputs = prepare(
        &process,
        &[
            buffer.range(len as u64),
            actual.range(1),
            attributes.range(1),
        ],
    )?;

    publish(
        outputs,
        &[&data[..len], bytes_of(&[len as u64]), bytes_of(&[attrs])],
    );
    Ok(())
}

pub fn firmware_variable_set(
    resource: Checked,
    name: UserIn<u8>,
    name_len: u64,
    attributes: u32,
    data: UserIn<u8>,
    size: u64,
) -> Result<(), Error> {
    let name = variable_name(resource, name, name_len)?;

    firmware::check_set(attributes, size)?;
    let mut bytes = [0u8; firmware::SET_MAX as usize];
    let bytes = &mut bytes[..size as usize];
    data.read_bytes(bytes)?;
    let status = crate::uefi::set_variable(&name, attributes, bytes)?;
    firmware::result(status)
}

pub fn resource_create(
    parent: Checked,
    kind: u32,
    base: u64,
    size: u64,
    options: u32,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    if !out.fits(1) {
        return Err(Error::InvalidArgs);
    }

    let request = Request {
        kind,
        base,
        size,
        options,
    };
    let budget = current_process()?.budget().clone();

    let resource = Resource::create(
        &object(parent),
        request,
        &budget,
        true,
        crate::reserved::denied,
    )?;
    give(resource, ObjectType::Resource, out)
}

pub fn process_ioports_enable(
    process: Checked,
    resource: Checked,
    base: u64,
    size: u64,
) -> Result<(), Error> {
    if size == 0 {
        return Err(Error::InvalidArgs);
    }
    let Some(end) = base.checked_add(size).filter(|&end| end <= IOPORT_COUNT) else {
        return Err(Error::OutOfRange);
    };
    if !object::<Resource>(resource).grants(KIND_IOPORT, base, size) {
        return Err(Error::AccessDenied);
    }
    object::<Process>(process).enable_ioports(base, end, current_process()?.budget())
}

pub fn interrupt_create(
    resource: Checked,
    irq: u32,
    options: u32,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    if !object::<Resource>(resource).grants(KIND_IRQ, u64::from(irq), 1) {
        return Err(Error::AccessDenied);
    }

    if !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let interrupt = crate::interrupt::Interrupt::new(current_process()?.budget(), irq, options)?;
    give(interrupt, ObjectType::Interrupt, out)
}

pub fn interrupt_create_msi(
    resource: Checked,
    bti: Checked,
    count: u32,
    options: u32,
    out: UserOut<Handle>,
    messages: UserOut<u8>,
) -> Result<(), Error> {
    use crate::interrupt::{Interrupt, MSI_MAX};
    if !object::<Resource>(resource).grants(KIND_MSI, 0, 0) {
        return Err(Error::AccessDenied);
    }

    let n = count as usize;
    if options != 0 || !(1..=MSI_MAX).contains(&n) {
        return Err(Error::InvalidArgs);
    }
    let len = 16 * u64::from(count);

    if !out.fits(u64::from(count)) || !messages.fits(len) {
        return Err(Error::InvalidArgs);
    }
    let process = current_process()?;
    let outputs = prepare(
        &process,
        &[out.range(u64::from(count)), messages.range(len)],
    )?;

    let source = object::<crate::bti::Bti>(bti).requester_id();
    let made = Interrupt::new_msi(process.budget(), source, n)?;
    let mut entries = Vec::new();
    entries.try_reserve(n).map_err(|_| Error::NoMemory)?;
    let mut bytes = [0u8; 16 * MSI_MAX];

    for (i, (interrupt, message)) in made.iter().enumerate() {
        entries.push(Entry::new(
            interrupt.clone(),
            default_rights(ObjectType::Interrupt),
        ));
        bytes[16 * i..16 * i + 8].copy_from_slice(&message.address.to_le_bytes());
        bytes[16 * i + 8..16 * i + 12].copy_from_slice(&message.data.to_le_bytes());
    }

    let mut values = [0; MSI_MAX];
    process.handles().lock().insert_many_then::<MSI_MAX>(
        &entries,
        Some(process.budget()),
        |handles| {
            values[..n].copy_from_slice(handles);
            Ok(())
        },
    )?;
    publish(outputs, &[bytes_of(&values[..n]), &bytes[..16 * n]]);
    Ok(())
}

pub fn interrupt_ack(interrupt: Checked) -> Result<(), Error> {
    object::<crate::interrupt::Interrupt>(interrupt).ack();
    Ok(())
}

pub fn bti_create(
    resource: Checked,
    requester_id: u64,
    options: u32,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    if !object::<Resource>(resource).grants(KIND_BTI, requester_id, 1) {
        return Err(Error::AccessDenied);
    }

    if options != 0 || !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let bti = crate::bti::Bti::new(current_process()?.budget(), requester_id)?;
    give(bti, ObjectType::Bti, out)
}

pub fn bti_pin(
    bti: Checked,
    mem: Checked,
    offset: u64,
    size: u64,
    options: u32,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    if !out.fits(1) {
        return Err(Error::InvalidArgs);
    }

    let budget = current_process()?.budget().clone();
    let mem = object::<MemoryObject>(mem);
    let pmt = object::<crate::bti::Bti>(bti).pin(&budget, mem, offset, size, options)?;
    give(pmt, ObjectType::Pmt, out)
}

pub fn pmt_unpin(pmt: Checked) -> Result<(), Error> {
    downcast::<crate::bti::Pmt>(pmt.object.clone())
        .expect("the dispatch checked the object type")
        .unpin()?;
    handle_close(Some(pmt))
}

pub fn bti_release_quarantine(bti: Checked) -> Result<(), Error> {
    object::<crate::bti::Bti>(bti).release_quarantine()
}

#[cfg(feature = "fuzz")]
pub fn fuzz_cov_enable(mem: Checked) -> Result<(), Error> {
    let thread = crate::sched::current().ok_or(Error::BadState)?;
    crate::coverage::enable(&thread, object::<MemoryObject>(mem))
}

#[cfg(feature = "fuzz")]
pub fn fuzz_cov_disable() -> Result<(), Error> {
    let thread = crate::sched::current().ok_or(Error::BadState)?;
    crate::coverage::disable(&thread);
    Ok(())
}

pub fn object_wait_one(
    handle: Checked,
    signals: u32,
    deadline: i64,
    observed: UserOut<u32>,
) -> Result<(), Error> {
    if !observed.fits(1) {
        return Err(Error::InvalidArgs);
    }

    let process = current_process()?;
    let state = crate::wait::wait_one(&handle.object, &process, handle.value, signals, deadline);
    // The deadline passing also reports the state.
    let outputs = prepare(&process, &[observed.range(1)])?;
    let current = handle.object.header().signals();
    publish(outputs, &[bytes_of(&[state.unwrap_or(current)])]);
    state.map(drop)
}

pub fn object_signal(handle: Checked, clear: u32, set: u32) -> Result<(), Error> {
    kernel_core::object::signal_user(&*handle.object, clear, set)
}

pub fn event_create(options: u32, out: UserOut<Handle>) -> Result<(), Error> {
    if options != 0 {
        return Err(Error::InvalidArgs);
    }
    if !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let event = kernel_core::object::event::Event::new(current_process()?.budget())?;
    give(event, ObjectType::Event, out)
}

pub fn timer_create(options: u32, out: UserOut<Handle>) -> Result<(), Error> {
    if options != 0 || !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let timer = crate::ktimer::Timer::new(current_process()?.budget())?;
    give(timer, ObjectType::Timer, out)
}

pub fn timer_set(timer: Checked, deadline: i64) -> Result<(), Error> {
    object::<crate::ktimer::Timer>(timer).set(deadline)
}

pub fn timer_cancel(timer: Checked) -> Result<(), Error> {
    object::<crate::ktimer::Timer>(timer).cancel();
    Ok(())
}

pub fn thread_set_priority(
    thread: Checked,
    resource: Option<Checked>,
    priority: u32,
) -> Result<(), Error> {
    if priority > kernel_core::sched::MAX_PRIORITY {
        return Err(Error::InvalidArgs);
    }

    if priority > kernel_core::sched::DEFAULT_PRIORITY {
        let allowed = resource.is_some_and(|r| {
            let r = object::<Resource>(r);
            match r.kind() {
                KIND_ROOT => true,
                KIND_PRIORITY => r.covers(u64::from(priority), 1),
                _ => false,
            }
        });

        if !allowed {
            return Err(Error::AccessDenied);
        }
    }

    crate::sched::set_priority(&object::<Thread>(thread), priority);
    Ok(())
}

pub fn thread_set_affinity(thread: Checked, mask: UserIn<u8>, len: u64) -> Result<(), Error> {
    if !mask.fits(len) {
        return Err(Error::InvalidArgs);
    }
    // Bits past the last processor the kernel can use select nothing, so
    // only the bytes before them are read.
    let mut bytes = [0u8; kernel_core::smp::MAX_CPUS / 8];
    let used = len.min(bytes.len() as u64) as usize;
    mask.read_into(&mut bytes[..used])?;
    crate::sched::set_affinity(&object::<Thread>(thread), &bytes[..used])
}

pub fn thread_get_affinity(thread: Checked, mask: UserOut<u8>, len: u64) -> Result<(), Error> {
    if !mask.fits(len) {
        return Err(Error::InvalidArgs);
    }
    let (bytes, needed) = crate::sched::get_affinity(&object::<Thread>(thread));

    if len < needed as u64 {
        return Err(Error::BufferTooSmall);
    }
    // The bytes after the processors' are cleared, so the whole of `len`
    // is written, in pieces.
    let process = current_process()?;
    let outputs = prepare(&process, &[mask.range(len)])?;
    let mut work = Work::new(crate::sched::preempt_point);

    let mut written = 0u64;
    while written < len {
        let piece = (len - written).min(bytes.len() as u64) as usize;
        let mut chunk = [0u8; kernel_core::smp::MAX_CPUS / 8];
        if written == 0 {
            chunk[..needed].copy_from_slice(&bytes[..needed]);
        }
        outputs.write(0, written, &chunk[..piece], &mut work);
        written += piece as u64;
    }

    outputs.release(&mut work);
    Ok(())
}

pub fn port_create(options: u32, out: UserOut<Handle>) -> Result<(), Error> {
    if options != 0 || !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let port = crate::port::Port::new(current_process()?.budget())?;
    give(port, ObjectType::Port, out)
}

pub fn object_wait_async(
    object: Checked,
    port: Checked,
    key: u64,
    signals: u32,
    options: u32,
) -> Result<(), Error> {
    let process = current_process()?;
    let port = self::object::<crate::port::Port>(port);

    crate::port::wait_async(
        &object.object,
        &process,
        object.value,
        &port,
        key,
        signals,
        options,
    )
}

pub fn port_wait(port: Checked, deadline: i64, out: UserOut<u8>) -> Result<(), Error> {
    if !out.fits(crate::port::PACKET_SIZE as u64) {
        return Err(Error::InvalidArgs);
    }
    let process = current_process()?;
    let handle = port.value;
    let port = object::<crate::port::Port>(port);
    #[cfg(feature = "diag")]
    let _waiting = kernel_core::diag::Waiting::on(port.header().koid());
    // Closing the port's handle ends the wait with nothing taken
    // (MIKSPEC-0007.R23).
    let watch = crate::wait::CloseWatch::new(&process, handle)?;

    // The packet leaves the queue only once its output is prepared; when
    // another waiter takes it meanwhile, this one waits again.
    loop {
        port.wait_queued(deadline, || watch.closed())?;
        let outputs = prepare(&process, &[out.range(crate::port::PACKET_SIZE as u64)])?;
        if watch.closed() {
            return Err(Error::Canceled);
        }

        if let Some(packet) = port.take() {
            publish(outputs, &[&packet]);
            return Ok(());
        }
        drop(outputs);
    }
}

pub fn port_queue(port: Checked, packet: UserIn<u8>) -> Result<(), Error> {
    let mut bytes = [0u8; crate::port::PACKET_SIZE];
    packet.read_bytes(&mut bytes)?;
    let process = current_process()?;
    object::<crate::port::Port>(port).queue_user(&bytes, process.budget())
}

pub fn port_cancel(port: Checked, object: Checked, key: u64) -> Result<(), Error> {
    let process = current_process()?;
    let value = object.value;
    let port = self::object::<crate::port::Port>(port);
    crate::port::cancel(&port, Arc::as_ptr(&process) as usize, value, key);
    Ok(())
}

pub fn log_reader_create(_log: Checked, after: u64, out: UserOut<Handle>) -> Result<(), Error> {
    if !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let reader = crate::log::LogReader::new(current_process()?.budget(), after)?;
    give(reader, ObjectType::LogReader, out)
}

pub fn log_reader_read(reader: Checked, out: UserOut<u8>) -> Result<(), Error> {
    if !out.fits(RECORD_SIZE as u64) {
        return Err(Error::InvalidArgs);
    }
    let outputs = prepare(&current_process()?, &[out.range(RECORD_SIZE as u64)])?;
    let reader = object::<crate::log::LogReader>(reader);
    let record = reader.next()?;
    reader.advance(record.sequence);
    publish(outputs, &[&record.bytes()]);
    Ok(())
}

pub fn mem_op(mem: Checked, op: u32, offset: u64, len: u64) -> Result<(), Error> {
    page_aligned(&[offset, len])?;
    let mem = object::<MemoryObject>(mem);
    match op {
        1 => mem.commit(offset, len),
        2 => mem.decommit(offset, len),
        _ => Err(Error::InvalidArgs),
    }
}

pub fn system_get_cpu_count(out: UserOut<u32>) -> Result<(), Error> {
    if !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let outputs = prepare(&current_process()?, &[out.range(1)])?;
    let count = kernel_core::cpu::count() as u32;
    publish(outputs, &[bytes_of(&[count])]);
    Ok(())
}

pub fn system_get_memory_info(out: UserOut<u8>) -> Result<(), Error> {
    if !out.fits(16) {
        return Err(Error::InvalidArgs);
    }
    let outputs = prepare(&current_process()?, &[out.range(16)])?;
    let (total, free) = match crate::memory::FRAMES.lock().as_ref() {
        Some(frames) => (frames.total_count(), frames.free_count()),
        None => (0, 0),
    };

    let mut record = [0u8; 16];
    record[0..8].copy_from_slice(&total.to_le_bytes());
    record[8..16].copy_from_slice(&free.to_le_bytes());
    publish(outputs, &[&record]);
    Ok(())
}

pub fn process_set_policy(process: Checked, resource: Checked, policy: u32) -> Result<(), Error> {
    if !matches!(object::<Resource>(resource).kind(), KIND_ROOT | KIND_POLICY) {
        return Err(Error::WrongType);
    }
    object::<Process>(process).set_policy(policy)
}

pub fn process_set_syscall_gate(
    process: Checked,
    code_start: u64,
    code_len: u64,
) -> Result<(), Error> {
    object::<Process>(process).set_syscall_gate(code_start, code_len)
}

/// The most bytes one `system_get_random` call returns.
const RANDOM_MAX: u64 = 4096;

pub fn system_get_random(buf: UserOut<u8>, len: u64) -> Result<(), Error> {
    if len > RANDOM_MAX {
        return Err(Error::OutOfRange);
    }
    if !buf.fits(len) {
        return Err(Error::InvalidArgs);
    }

    let outputs = prepare(&current_process()?, &[buf.range(len)])?;
    let mut bytes = [0u8; RANDOM_MAX as usize];
    let bytes = &mut bytes[..len as usize];
    let res = crate::random::fill(bytes).map_err(|_| Error::Internal);
    if res.is_ok() {
        publish(outputs, &[bytes]);
    }
    for b in bytes.iter_mut() {
        // SAFETY: `b` points to an initialized byte on our stack.
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    res
}

pub fn vm_protect(process: Checked, options: u32, addr: u64, len: u64) -> Result<(), Error> {
    let target = object::<Process>(process);
    let perms = MapOptions::parse_protection(options, target.allows_write_execute())?;
    let end = page_range_end(addr, len)?;
    if !crate::aspace::in_user_range(addr, end - addr) {
        return Err(Error::NotFound);
    }
    let writes = perms & kernel_core::regions::PERM_WRITE != 0;

    let caller = current_process()?;
    let allowed = |r: &crate::aspace::RegionOf| {
        r.mem.check_revoked().is_ok() && (!writes || r.mem.check_writable().is_ok())
    };
    target
        .aspace()
        .protect(addr, end, perms, allowed, caller.budget())
}

pub fn mem_seal(mem: Checked, seals: u32) -> Result<(), Error> {
    object::<MemoryObject>(mem).seal(seals)
}

pub fn futex_wait(addr: UserIn<u32>, expected: u32, deadline: i64) -> Result<(), Error> {
    crate::wait::futex_wait(addr.0, expected, deadline)
}

pub fn futex_wake(addr: UserIn<u32>, count: u32, woken: UserOut<u32>) -> Result<(), Error> {
    if !woken.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let outputs = prepare(&current_process()?, &[woken.range(1)])?;
    let n = crate::wait::futex_wake(addr.0, count)?;
    publish(outputs, &[bytes_of(&[n])]);
    Ok(())
}

pub fn timeline_create(initial: u64, options: u32, out: UserOut<Handle>) -> Result<(), Error> {
    if options != 0 || !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let timeline = crate::timeline::Timeline::new(current_process()?.budget(), initial)?;
    give(timeline, ObjectType::Timeline, out)
}

pub fn timeline_signal(timeline: Checked, value: u64) -> Result<(), Error> {
    object::<crate::timeline::Timeline>(timeline).signal(value)
}

pub fn timeline_get(timeline: Checked, out: UserOut<u64>) -> Result<(), Error> {
    if !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let outputs = prepare(&current_process()?, &[out.range(1)])?;
    let value = object::<crate::timeline::Timeline>(timeline).value();
    publish(outputs, &[bytes_of(&[value])]);
    Ok(())
}

pub fn timeline_wait(timeline: Checked, value: u64, deadline: i64) -> Result<(), Error> {
    let process = current_process()?;
    let watch = crate::wait::CloseWatch::new(&process, timeline.value)?;
    object::<crate::timeline::Timeline>(timeline).wait(&process, value, deadline, || watch.closed())
}

pub fn timeline_wait_async(
    timeline: Checked,
    port: Checked,
    key: u64,
    value: u64,
) -> Result<(), Error> {
    let process = current_process()?;
    let current = downcast::<crate::timeline::Timeline>(timeline.object.clone())
        .expect("the dispatch checked the object type")
        .value();

    let port = object::<crate::port::Port>(port);
    crate::port::wait_timeline(
        &timeline.object,
        current,
        &process,
        timeline.value,
        &port,
        key,
        value,
    )
}

pub fn stream_create(
    options: u32,
    out0: UserOut<Handle>,
    out1: UserOut<Handle>,
) -> Result<(), Error> {
    if options != 0 || !out0.fits(1) || !out1.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let process = current_process()?;
    let (a, b) = StreamEnd::pair(Some(process.budget()))?;
    give_pair([a, b], default_rights(ObjectType::Stream), [out0, out1])
}

/// A kernel buffer for up to one queue's worth of the `len` bytes of a
/// stream call, charged to `scratch`.
fn stream_buffer(len: u64, scratch: &mut Scratch) -> Result<Vec<u8>, Error> {
    let n = len.min(STREAM_QUEUE_BYTES as u64) as usize;
    let mut buf = Vec::new();
    scratch.reserve_exact(&mut buf, n)?;
    fill_zeros(&mut buf, n);
    Ok(buf)
}

/// Makes the empty `buf`, which has room for `n` bytes, hold `n` zeros,
/// written at once: `Vec::resize` writes them one at a time where the
/// kernel is built without optimizations.
fn fill_zeros(buf: &mut Vec<u8>, n: usize) {
    assert!(buf.is_empty() && buf.capacity() >= n);
    // SAFETY: the buffer has room for `n` bytes, which are written
    // before its length covers them.
    unsafe {
        core::ptr::write_bytes(buf.as_mut_ptr(), 0, n);
        buf.set_len(n);
    }
}

pub fn stream_write(
    stream: Checked,
    bytes: UserIn<u8>,
    len: u64,
    actual: UserOut<u64>,
) -> Result<(), Error> {
    if !actual.fits(1) || !bytes.fits(len) {
        return Err(Error::InvalidArgs);
    }

    let process = current_process()?;
    let mut scratch = Scratch::new(Some(process.budget()));
    let mut buf = stream_buffer(len, &mut scratch)?;
    bytes.read_bytes(&mut buf)?;
    let outputs = prepare(&process, &[actual.range(1)])?;
    let written = object::<StreamEnd>(stream).write(&buf)? as u64;
    publish(outputs, &[bytes_of(&[written])]);
    Ok(())
}

pub fn stream_read(
    stream: Checked,
    bytes: UserOut<u8>,
    len: u64,
    actual: UserOut<u64>,
) -> Result<(), Error> {
    if !actual.fits(1) || !bytes.fits(len) {
        return Err(Error::InvalidArgs);
    }
    let process = current_process()?;

    let mut scratch = Scratch::new(Some(process.budget()));
    let mut buf = stream_buffer(len, &mut scratch)?;
    // Every byte the read could return has backing before any leaves the
    // queue.
    let ranges = [bytes.range(buf.len() as u64), actual.range(1)];
    let outputs = prepare(&process, &ranges)?;
    let n = object::<StreamEnd>(stream).read(&mut buf)?;
    publish(outputs, &[&buf[..n], bytes_of(&[n as u64])]);
    Ok(())
}

pub fn mem_clone(
    mem: Checked,
    options: u32,
    offset: u64,
    len: u64,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    use kernel_core::object::memory::{CLONE_WRITE, RESIZABLE};

    if options & !(RESIZABLE | CLONE_WRITE) != 0 || !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    page_aligned(&[offset, len])?;
    // The clone is a copy of its own, so it may be written even when the
    // source handle may not.
    let mut rights = mem.rights;
    if options & CLONE_WRITE != 0 {
        rights |= kernel_core::object::rights::WRITE;
    }

    let source = object::<MemoryObject>(mem);
    // A clone of a paged object is not one the pager can wait on or manage.
    if source.is_paged() {
        rights &= !(kernel_core::object::rights::MANAGE | kernel_core::object::rights::WAIT);
    }
    let process = current_process()?;
    let mut work = Work::new(crate::sched::preempt_point);

    let clone = source.clone_range(
        offset,
        len,
        options & RESIZABLE,
        process.budget(),
        &mut work,
    )?;
    give_with(clone, rights, out)
}

pub fn pager_create(options: u32, out: UserOut<Handle>) -> Result<(), Error> {
    if options != 0 || !out.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let pager = crate::pager::Pager::new(current_process()?.budget())?;
    give(pager, ObjectType::Pager, out)
}

pub fn pager_create_memory(
    pager: Checked,
    port: Checked,
    key: u64,
    size: u64,
    options: u32,
    out: UserOut<Handle>,
) -> Result<(), Error> {
    page_aligned(&[size])?;
    if !out.fits(1) {
        return Err(Error::InvalidArgs);
    }

    let pager = object::<crate::pager::Pager>(pager);
    let port = object::<crate::port::Port>(port);
    let budget = current_process()?.budget().clone();
    let mem = MemoryObject::new_paged(&budget, pager.header().koid(), &port, key, size, options)?;
    pager.add(&mem)?;
    // The handle can wait for the object to become unreferenced, and has
    // the right `MANAGE`, which allows nothing and keeps the object from
    // counting its own handle as a use.
    let rights = default_rights(ObjectType::MemoryObject) | rights::WAIT | rights::MANAGE;
    give_with(mem, rights, out)
}

/// The paged object `mem` of `pager`, or `AccessDenied` when `pager` is
/// not its pager and `NotSupported` when it is not paged.
fn paged_of(pager: Checked, mem: Checked) -> Result<Arc<MemoryObject>, Error> {
    let mem = object::<MemoryObject>(mem);
    if !mem.is_paged() {
        return Err(Error::NotSupported);
    }
    if !mem.paged_by(&*pager.object) {
        return Err(Error::AccessDenied);
    }
    Ok(mem)
}

pub fn pager_supply(
    pager: Checked,
    mem: Checked,
    offset: u64,
    len: u64,
    source: Checked,
    source_offset: u64,
) -> Result<(), Error> {
    let mem = paged_of(pager, mem)?;
    let source = object::<MemoryObject>(source);
    mem.supply(offset, len, &source, source_offset)
}

pub fn pager_lend(
    pager: Checked,
    mem: Checked,
    offset: u64,
    len: u64,
    source: Checked,
    source_offset: u64,
) -> Result<(), Error> {
    let mem = paged_of(pager, mem)?;
    let source = object::<MemoryObject>(source);
    mem.lend(offset, len, &source, source_offset)
}

pub fn pager_op(pager: Checked, mem: Checked, op: u32, offset: u64, len: u64) -> Result<(), Error> {
    page_aligned(&[offset, len])?;
    paged_of(pager, mem)?.pager_op(op, offset, len)
}

pub fn pager_query_dirty(
    pager: Checked,
    mem: Checked,
    offset: u64,
    len: u64,
    out: UserOut<u8>,
    cap: u64,
    count: UserOut<u64>,
) -> Result<(), Error> {
    page_aligned(&[offset, len])?;

    if !count.fits(1) {
        return Err(Error::InvalidArgs);
    }
    let process = current_process()?;
    let mut scratch = Scratch::new(Some(process.budget()));

    let ranges = paged_of(pager, mem)?.dirty_ranges(offset, len, cap, &mut scratch)?;
    let n = ranges.len() as u64;
    if !out.fits(n * 16) {
        return Err(Error::InvalidArgs);
    }
    let mut bytes = Vec::new();
    scratch.reserve_exact(&mut bytes, n as usize * 16)?;

    for &(at, length) in ranges.iter().take(n as usize) {
        bytes.extend_from_slice(&at.to_le_bytes());
        bytes.extend_from_slice(&length.to_le_bytes());
    }
    let outputs = prepare(&process, &[out.range(n * 16), count.range(1)])?;
    publish(outputs, &[&bytes, bytes_of(&[n])]);
    Ok(())
}

pub fn pager_revoke(pager: Checked, mem: Checked) -> Result<(), Error> {
    paged_of(pager, mem)?.revoke()
}

/// Writes the remaining count of the failure set for `kind` on `thread`
/// to `left`, and then sets the new one, so that the call's own
/// allocations count for neither.
#[cfg(feature = "fuzz")]
pub fn fuzz_fail_alloc(
    thread: Checked,
    kind: u32,
    after: u64,
    left: UserOut<u64>,
) -> Result<(), Error> {
    crate::fuzz::check_kind(kind)?;

    let thread = object::<Thread>(thread);
    let before = crate::fuzz::take_alloc_failure(&thread, kind);
    let outputs = prepare(&current_process()?, &[left.range(1)])?;
    publish(outputs, &[bytes_of(&[before])]);
    crate::fuzz::fail_alloc(&thread, kind, after);
    Ok(())
}

#[cfg(feature = "fuzz")]
pub fn fuzz_set_interval(which: u32, ns: i64, out: UserOut<i64>) -> Result<(), Error> {
    let outputs = prepare(&current_process()?, &[out.range(3)])?;
    let report = crate::fuzz::set_interval(which, ns)?;
    publish(outputs, &[bytes_of(&report)]);
    Ok(())
}

#[cfg(feature = "fuzz")]
pub fn fuzz_fail_random(sources: u32) -> Result<(), Error> {
    crate::fuzz::fail_random(sources)
}

#[cfg(feature = "fuzz")]
pub fn fuzz_preempt_at(
    point: u32,
    count: u64,
    event: Option<Checked>,
    deadline: i64,
) -> Result<(), Error> {
    let thread = crate::sched::current().ok_or(Error::BadState)?;
    let event = event.map(|e| (e.object, e.value));
    crate::fuzz::preempt_at(&thread, point, count, event, deadline)
}

/// In the diagnostic build, writes the account of the kernel's state of
/// `kernel_core::diag` and `crate::diag` into `buffer`, or only its size
/// into `actual` when it does not fit in `size` bytes.
#[cfg(feature = "diag")]
pub fn diag_snapshot(
    resource: Checked,
    buffer: UserOut<u8>,
    size: u64,
    actual: UserOut<u64>,
) -> Result<(), Error> {
    use kernel_core::object::resource::KIND_DIAG;

    if !object::<Resource>(resource).grants(KIND_DIAG, 0, 0) {
        return Err(Error::AccessDenied);
    }
    let mut text = kernel_core::diag::Text::default();
    let written = kernel_core::diag::summary(&mut text)
        .and_then(|()| crate::diag::records(&mut text, true))
        .and_then(|()| kernel_core::diag::tasks(&mut text));

    written.map_err(|_| Error::NoMemory)?;
    let text = &text.0[..];
    let needed = text.len() as u64;
    // Both addresses are checked before anything is written.
    if !actual.fits(1) || (size >= needed && !buffer.fits(needed)) {
        return Err(Error::InvalidArgs);
    }
    let process = current_process()?;

    if size < needed {
        let outputs = prepare(&process, &[actual.range(1)])?;
        publish(outputs, &[bytes_of(&[needed])]);
        return Err(Error::BufferTooSmall);
    }
    let outputs = prepare(&process, &[buffer.range(needed), actual.range(1)])?;
    publish(outputs, &[text, bytes_of(&[needed])]);
    Ok(())
}
