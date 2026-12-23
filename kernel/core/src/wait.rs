//! Threads waiting for object signals.

use crate::object::channel::{Endpoint, Message};
use crate::object::handles::Handle;
use crate::object::{Header, Object, signals};
use crate::process::Process;
use crate::sched::{self, Thread};
use crate::status::Error;
use crate::sync::SpinLock;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

const SHARDS: usize = 64;

fn shard(mut x: u64) -> usize {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((x ^ (x >> 31)) as usize) & (SHARDS - 1)
}

fn handle_shard(process: usize, handle: Handle) -> usize {
    shard((process as u64) ^ u64::from(handle).wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

fn caller_shard(koid: u64, id: u32) -> usize {
    shard(koid ^ u64::from(id).wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

fn futex_shard(key: (u64, u64)) -> usize {
    shard(key.0 ^ key.1.wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

/// A thread in `object_wait_one`.
struct Waiter {
    koid: u64,
    mask: u32,
    thread: Arc<Thread>,
    /// The process whose handle the thread waits through, by address,
    /// and the handle.
    process: usize,
    handle: Handle,
    canceled: AtomicBool,
}

/// The waiting threads, indexed by object koid and by `(process, handle)`.
/// The two tables are never locked at the same time. Only the waiters
/// themselves add and remove entries, so the hook never drops a thread.
static WAITERS_BY_KOID: [SpinLock<Vec<Arc<Waiter>>>; SHARDS] =
    [const { SpinLock::new(crate::lock_order::WAIT_WAITERS, Vec::new()) }; SHARDS];
static WAITERS_BY_HANDLE: [SpinLock<Vec<Arc<Waiter>>>; SHARDS] =
    [const { SpinLock::new(crate::lock_order::WAIT_WAITERS, Vec::new()) }; SHARDS];

/// The kernel memory charged for the length of a wait to the waiting
/// process: a shared record of `T` with its reference counts, and its
/// slots in the waiter tables with their share of the list storage.
const fn record_cost<T>() -> u64 {
    (2 * size_of::<usize>() + size_of::<T>() + 4 * size_of::<Arc<T>>()) as u64
}

/// The signal hook: wakes the threads waiting for a signal now set on
/// the object of `header`, and fires the asynchronous waits on it.
fn signals_changed(header: &Header, signals: u32) {
    wake_waiters(header, signals);
    crate::port::signals_changed(header, signals);
}

/// Wakes the threads waiting for a signal of `signals`, now set on the
/// object of `header`. The asynchronous waits are the caller's.
pub fn wake_waiters(header: &Header, signals: u32) {
    let koid = header.koid();
    for w in WAITERS_BY_KOID[shard(koid)].lock().iter() {
        if w.koid == koid && signals & w.mask != 0 {
            sched::wake_sleeper(&w.thread);
        }
    }
}

/// Installs the signal hook.
pub fn init() {
    crate::object::set_signal_hook(signals_changed);
}

/// Ends the waits through `handle` of `process`, which is leaving its
/// handle table, with `Canceled`.
pub fn handle_closed(process: &Process, handle: Handle) {
    let address = process as *const Process as usize;
    for w in WAITERS_BY_HANDLE[handle_shard(address, handle)]
        .lock()
        .iter()
    {
        if w.process == address && w.handle == handle {
            w.canceled.store(true, Ordering::Release);
            sched::wake_sleeper(&w.thread);
        }
    }
    crate::port::handle_closed(address, Some(handle));
}

/// A watch on a handle of a process, which a thread holds while it
/// blocks in a call that names the handle, so that closing the handle
/// ends the call with `Canceled` (MIKSPEC-0007.R23). Signals never wake
/// it; only `handle_closed` does.
pub struct CloseWatch {
    waiter: Arc<Waiter>,
    _charge: crate::object::budget::Held,
}

impl CloseWatch {
    /// Watches `handle` of `process` for the running thread.
    pub fn new(process: &Arc<Process>, handle: Handle) -> Result<CloseWatch, Error> {
        let thread = sched::current().ok_or(Error::BadState)?;
        let charge = process.budget().hold_kernel(record_cost::<Waiter>())?;
        let address = Arc::as_ptr(process) as usize;
        let waiter = crate::fallible::try_arc(Waiter {
            koid: 0,
            mask: 0,
            thread,
            process: address,
            handle,
            canceled: AtomicBool::new(false),
        })?;
        let mut waiters = WAITERS_BY_HANDLE[handle_shard(address, handle)].lock();
        waiters.try_reserve(1).map_err(|_| Error::NoMemory)?;
        waiters.push(waiter.clone());
        drop(waiters);
        Ok(CloseWatch {
            waiter,
            _charge: charge,
        })
    }

    /// Whether the handle has been closed.
    pub fn closed(&self) -> bool {
        self.waiter.canceled.load(Ordering::Acquire)
    }
}

impl Drop for CloseWatch {
    fn drop(&mut self) {
        WAITERS_BY_HANDLE[handle_shard(self.waiter.process, self.waiter.handle)]
            .lock()
            .retain(|w| !Arc::ptr_eq(w, &self.waiter));
    }
}

/// Removes the asynchronous waits made through the handles of `process`,
/// which has terminated.
pub fn process_ended(process: &Process) {
    crate::port::handle_closed(process as *const Process as usize, None);
}

/// Blocks the running thread, which waits through `handle` of `process`,
/// until a signal in `mask` is set on `object`, and returns the signal
/// state then. Fails with `TimedOut` at `deadline`, `Canceled` when the
/// handle leaves the table and `Interrupted` when a signal handler is to
/// run.
pub fn wait_one(
    object: &Arc<dyn Object>,
    process: &Arc<Process>,
    handle: Handle,
    mask: u32,
    deadline: i64,
) -> Result<u32, Error> {
    let thread = sched::current().ok_or(Error::BadState)?;
    let header = object.header();
    #[cfg(feature = "diag")]
    let _waiting = crate::diag::Waiting::on(header.koid());
    let _charge = process.budget().hold_kernel(record_cost::<Waiter>())?;
    let koid = header.koid();
    let address = Arc::as_ptr(process) as usize;
    let h_idx = handle_shard(address, handle);
    let k_idx = shard(koid);

    let waiter = crate::fallible::try_arc(Waiter {
        koid,
        mask,
        thread: thread.clone(),
        process: address,
        handle,
        canceled: AtomicBool::new(false),
    })?;
    {
        let mut by_handle = WAITERS_BY_HANDLE[h_idx].lock();
        by_handle.try_reserve(1).map_err(|_| Error::NoMemory)?;
        by_handle.push(waiter.clone());
    }

    {
        let mut by_koid = WAITERS_BY_KOID[k_idx].lock();
        if by_koid.try_reserve(1).is_err() {
            drop(by_koid);
            WAITERS_BY_HANDLE[h_idx]
                .lock()
                .retain(|w| !Arc::ptr_eq(w, &waiter));
            return Err(Error::NoMemory);
        }
        by_koid.push(waiter.clone());
    }
    header.watch();
    let result = loop {
        let signals = header.signals();
        if signals & mask != 0 {
            break Ok(signals);
        }

        if waiter.canceled.load(Ordering::Acquire) {
            break Err(Error::Canceled);
        }
        if crate::signal::interrupted(&thread, process) || thread.leave_wait_to_suspend() {
            break Err(Error::Interrupted);
        }
        if thread.state() == sched::DEAD || deadline <= crate::arch::monotonic_now() {
            break Err(Error::TimedOut);
        }
        if let Err(e) = sched::wait_for_signals(&thread, deadline) {
            break Err(e);
        }
    };
    header.unwatch();
    WAITERS_BY_KOID[k_idx]
        .lock()
        .retain(|w| !Arc::ptr_eq(w, &waiter));
    WAITERS_BY_HANDLE[h_idx]
        .lock()
        .retain(|w| !Arc::ptr_eq(w, &waiter));
    result
}

/// A thread in `channel_call`, woken when its reply arrives.
struct Caller {
    /// The object ID of the calling endpoint and the transaction ID.
    koid: u64,
    id: u32,
    thread: Arc<Thread>,
}

/// The threads waiting for replies, sharded by `(koid, id)`. The lock
/// comes after a handle table's and before the scheduler's.
static CALLERS: [SpinLock<Vec<Caller>>; SHARDS] =
    [const { SpinLock::new(crate::lock_order::WAIT_CALLERS, Vec::new()) }; SHARDS];

/// Wakes the caller of call `id` on the endpoint with object ID `koid`,
/// whose reply has been delivered.
pub fn reply_delivered(koid: u64, id: u32) {
    for c in CALLERS[caller_shard(koid, id)].lock().iter() {
        if c.koid == koid && c.id == id {
            sched::wake_sleeper(&c.thread);
        }
    }
}

/// Blocks the running thread until the reply of call `id` on `endpoint`,
/// which it names by `handle` of `process`, arrives, and returns it.
/// Fails with `TimedOut` at `deadline`, `PeerClosed` when the peer goes,
/// `Interrupted` when a signal ends the call, and `Canceled` when the
/// handle is closed; the call then stays outstanding for the caller to
/// abandon.
pub fn wait_call(
    endpoint: &Arc<Endpoint>,
    process: &Arc<Process>,
    handle: Handle,
    id: u32,
    deadline: i64,
) -> Result<Message, Error> {
    let thread = sched::current().ok_or(Error::BadState)?;
    let header = endpoint.header();
    #[cfg(feature = "diag")]
    let _waiting = crate::diag::Waiting::on(header.koid());
    let _charge = process
        .budget()
        .hold_kernel(record_cost::<Waiter>() + 2 * size_of::<Caller>() as u64)?;
    let koid = header.koid();
    let address = Arc::as_ptr(process) as usize;
    let h_idx = handle_shard(address, handle);
    let k_idx = shard(koid);

    let c_idx = caller_shard(koid, id);
    let waiter = crate::fallible::try_arc(Waiter {
        koid,
        mask: signals::PEER_CLOSED,
        thread: thread.clone(),
        process: address,
        handle,
        canceled: AtomicBool::new(false),
    })?;
    {
        let mut by_handle = WAITERS_BY_HANDLE[h_idx].lock();
        by_handle.try_reserve(1).map_err(|_| Error::NoMemory)?;
        by_handle.push(waiter.clone());
    }

    {
        let mut by_koid = WAITERS_BY_KOID[k_idx].lock();
        if by_koid.try_reserve(1).is_err() {
            drop(by_koid);
            WAITERS_BY_HANDLE[h_idx]
                .lock()
                .retain(|w| !Arc::ptr_eq(w, &waiter));
            return Err(Error::NoMemory);
        }
        by_koid.push(waiter.clone());
    }

    {
        let mut callers = CALLERS[c_idx].lock();
        if callers.try_reserve(1).is_err() {
            drop(callers);
            WAITERS_BY_KOID[k_idx]
                .lock()
                .retain(|w| !Arc::ptr_eq(w, &waiter));
            WAITERS_BY_HANDLE[h_idx]
                .lock()
                .retain(|w| !Arc::ptr_eq(w, &waiter));
            return Err(Error::NoMemory);
        }
        callers.push(Caller {
            koid,
            id,
            thread: thread.clone(),
        });
    }

    header.watch();
    let result = loop {
        match endpoint.take_reply(id) {
            Ok(Some(reply)) => break Ok(reply),
            Err(e) => break Err(e),
            Ok(None) => {}
        }
        if endpoint.peer_closed() {
            break Err(Error::PeerClosed);
        }
        if waiter.canceled.load(Ordering::Acquire) {
            break Err(Error::Canceled);
        }
        if crate::signal::call_interrupted(&thread, process) {
            break Err(Error::Interrupted);
        }

        // The call stays outstanding while the thread is suspended.
        if crate::arch::thread_stay_suspended(&thread) {
            continue;
        }
        if thread.state() == sched::DEAD || deadline <= crate::arch::monotonic_now() {
            break Err(Error::TimedOut);
        }
        if let Err(e) = sched::wait_for_signals(&thread, deadline) {
            break Err(e);
        }
    };
    header.unwatch();
    CALLERS[c_idx]
        .lock()
        .retain(|c| !(c.koid == koid && c.id == id));
    WAITERS_BY_KOID[k_idx]
        .lock()
        .retain(|w| !Arc::ptr_eq(w, &waiter));
    WAITERS_BY_HANDLE[h_idx]
        .lock()
        .retain(|w| !Arc::ptr_eq(w, &waiter));
    result
}

/// A thread in `futex_wait`.
struct FutexWaiter {
    /// The memory object's object ID and the offset in it.
    key: (u64, u64),
    thread: Arc<Thread>,
    woken: AtomicBool,
}

/// The threads waiting on futexes, sharded by key, oldest first within
/// each shard.
static FUTEXES: [SpinLock<Vec<Arc<FutexWaiter>>>; SHARDS] =
    [const { SpinLock::new(crate::lock_order::WAIT_FUTEXES, Vec::new()) }; SHARDS];

/// The futex key of `addr` in `process`: the object ID of the memory
/// object mapped readable there and the offset in it. Fails with
/// `InvalidArgs` when `addr` is not 4-byte aligned or not mapped
/// readable.
fn futex_key(process: &Process, addr: u64) -> Result<(u64, u64), Error> {
    if !addr.is_multiple_of(4) {
        return Err(Error::InvalidArgs);
    }
    process
        .aspace()
        .with_region(addr, |r| {
            r.filter(|r| r.perms & crate::regions::PERM_READ != 0)
                .map(|r| (r.mem.header().koid(), r.offset + (addr - r.start)))
        })
        .ok_or(Error::InvalidArgs)
}

/// Blocks the running thread on the futex at `addr` if the `u32` there
/// is `expected`, as `futex_wait` does. The thread is registered before
/// the value is read: a wake on another processor that stored a new
/// value before it took the lock of the waiters is seen by the read, and
/// one that took the lock after finds the thread registered.
pub fn futex_wait(addr: u64, expected: u32, deadline: i64) -> Result<(), Error> {
    let thread = sched::current().ok_or(Error::BadState)?;
    let process = thread.process().cloned().ok_or(Error::BadState)?;
    let key = futex_key(&process, addr)?;
    #[cfg(feature = "diag")]
    let _waiting = crate::diag::Waiting::on(crate::diag::FUTEX);
    let _charge = process.budget().hold_kernel(record_cost::<FutexWaiter>())?;
    let waiter = crate::fallible::try_arc(FutexWaiter {
        key,
        thread: thread.clone(),
        woken: AtomicBool::new(false),
    })?;
    let f_idx = futex_shard(key);
    {
        let mut futexes = FUTEXES[f_idx].lock();
        futexes.try_reserve(1).map_err(|_| Error::NoMemory)?;
        futexes.push(waiter.clone());
    }

    let value = crate::user::UserIn::<u32>::new(addr).read();
    if value != Ok(expected) {
        FUTEXES[f_idx].lock().retain(|w| !Arc::ptr_eq(w, &waiter));
        // A wake that took this thread already counts as one.
        if waiter.woken.load(Ordering::Acquire) {
            return Ok(());
        }
        return Err(match value {
            Ok(_) => Error::BadState,
            Err(_) => Error::InvalidArgs,
        });
    }
    let result = loop {
        if waiter.woken.load(Ordering::Acquire) {
            break Ok(());
        }

        if crate::signal::interrupted(&thread, &process) || thread.leave_wait_to_suspend() {
            break Err(Error::Interrupted);
        }
        if thread.state() == sched::DEAD || deadline <= crate::arch::monotonic_now() {
            break Err(Error::TimedOut);
        }
        if let Err(e) = sched::wait_for_signals(&thread, deadline) {
            break Err(e);
        }
    };
    FUTEXES[f_idx].lock().retain(|w| !Arc::ptr_eq(w, &waiter));
    // A wake that came together with the end of the wait counts.
    if waiter.woken.load(Ordering::Acquire) {
        return Ok(());
    }
    result
}

/// Wakes up to `count` threads waiting on the futex at `addr`, oldest
/// first, and returns how many, as `futex_wake` does.
pub fn futex_wake(addr: u64, count: u32) -> Result<u32, Error> {
    let process = sched::current()
        .and_then(|t| t.process().cloned())
        .ok_or(Error::BadState)?;
    let key = futex_key(&process, addr)?;
    let mut woken = 0;
    let mut futexes = FUTEXES[futex_shard(key)].lock();
    futexes.retain(|w| {
        if woken == count || w.key != key {
            return true;
        }
        w.woken.store(true, Ordering::Release);
        sched::wake_sleeper(&w.thread);
        woken += 1;
        false
    });
    Ok(woken)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shards_distribute_and_match_consistently() {
        let mut seen = [false; SHARDS];
        for i in 0..512u64 {
            seen[shard(i)] = true;
            assert_eq!(futex_shard((i, 8)), futex_shard((i, 8)));
            assert_eq!(caller_shard(i, 1), caller_shard(i, 1));
            assert_eq!(
                handle_shard(0x1000, i as Handle),
                handle_shard(0x1000, i as Handle)
            );
        }
        assert!(seen.iter().all(|&s| s));
    }
}
