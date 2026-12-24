//! A mock of the architecture interface for the development host.
//!
//! It models one processor. Its state is global to the process, so tests
//! that depend on it must not run at the same time; in host tests `lock`
//! serializes them. Only the per-processor data pointer is kept per test
//! thread in host tests. Operations that only make sense on real hardware, such as
//! switching stacks or entering user mode, panic.

use super::Arch;
use crate::sync::SpinLock;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicPtr, AtomicU64, Ordering};

/// The value of `TIMER` while the timer is not armed.
const DISARMED: i64 = i64::MIN;

static INTERRUPTS: AtomicBool = AtomicBool::new(false);
/// How many times interrupts were enabled for pending ones to be taken.
static WINDOWS: AtomicU64 = AtomicU64::new(0);
// In host tests each test thread is a processor of its own, so that a
// test that sets the per-processor data does not change it for others.
#[cfg(test)]
std::thread_local! {
    static CPU_DATA: AtomicPtr<()> = const { AtomicPtr::new(core::ptr::null_mut()) };
}
#[cfg(not(test))]
static CPU_DATA: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

/// Runs `f` on this processor's data pointer.
fn with_cpu_data<R>(f: impl FnOnce(&AtomicPtr<()>) -> R) -> R {
    #[cfg(test)]
    return CPU_DATA.with(f);
    #[cfg(not(test))]
    f(&CPU_DATA)
}

/// Added to a physical address to get the host address of its frame, 0
/// unless a test has an arena.
static FRAME_BASE: AtomicU64 = AtomicU64::new(0);
static NOW: AtomicI64 = AtomicI64::new(0);
static TIMER: AtomicI64 = AtomicI64::new(DISARMED);
static OUTPUT: SpinLock<Vec<u8>> = SpinLock::new(crate::lock_order::MOCK_OUTPUT, Vec::new());

/// The mock architecture.
pub struct Mock;

/// Serializes the tests that use the mock's state, and resets that state.
/// The state stays reset until the guard is dropped, apart from what the
/// test itself changes. A standard mutex, so that holding it does not
/// count as holding a kernel lock.
#[cfg(test)]
pub fn lock() -> std::sync::MutexGuard<'static, ()> {
    static TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    let guard = TESTS.lock().unwrap_or_else(|e| e.into_inner());
    INTERRUPTS.store(false, Ordering::Relaxed);
    with_cpu_data(|d| d.store(core::ptr::null_mut(), Ordering::Relaxed));
    NOW.store(0, Ordering::Relaxed);
    TIMER.store(DISARMED, Ordering::Relaxed);
    OUTPUT.lock().clear();
    guard
}

/// Sets the monotonic clock.
pub fn set_now(now: i64) {
    NOW.store(now, Ordering::Relaxed);
}

/// How many times interrupts were enabled for pending ones to be taken.
pub fn interrupt_windows() -> u64 {
    WINDOWS.load(Ordering::Relaxed)
}

/// The deadline the timer is armed for, if any.
pub fn timer_deadline() -> Option<i64> {
    Some(TIMER.load(Ordering::Relaxed)).filter(|&t| t != DISARMED)
}

/// Takes what has been written to the debug output.
pub fn take_output() -> Vec<u8> {
    core::mem::take(&mut *OUTPUT.lock())
}

impl Arch for Mock {
    fn halt() -> ! {
        panic!("the mock architecture cannot halt");
    }

    fn wait_for_interrupt() {
        assert!(
            !INTERRUPTS.load(Ordering::Relaxed),
            "waited for an interrupt with interrupts enabled"
        );
    }

    fn interrupts_enabled() -> bool {
        INTERRUPTS.load(Ordering::Relaxed)
    }

    fn interrupts_disable() -> bool {
        INTERRUPTS.swap(false, Ordering::Relaxed)
    }

    unsafe fn interrupts_restore(enabled: bool) {
        if enabled {
            INTERRUPTS.store(true, Ordering::Relaxed);
        }
    }

    unsafe fn take_pending_interrupts() {
        INTERRUPTS.store(false, Ordering::Relaxed);
        WINDOWS.fetch_add(1, Ordering::Relaxed);
    }

    fn handling_interrupt() -> bool {
        false
    }

    fn cpu_index() -> u32 {
        0
    }

    fn cpu_data() -> *const () {
        with_cpu_data(|d| d.load(Ordering::Acquire))
    }

    unsafe fn set_cpu_data(data: *const ()) {
        with_cpu_data(|d| d.store(data.cast_mut(), Ordering::Release));
    }

    fn monotonic_now() -> i64 {
        NOW.load(Ordering::Relaxed)
    }

    fn clock_maintenance_interval() -> Option<i64> {
        None
    }

    fn clock_maintain() {}

    fn cycle_counter() -> u64 {
        NOW.load(Ordering::Relaxed) as u64
    }

    fn random_source_present() -> bool {
        false
    }

    fn random_seed(_out: &mut [u8]) -> usize {
        0
    }

    fn timer_arm(deadline: i64) {
        TIMER.store(deadline.max(DISARMED + 1), Ordering::Relaxed);
    }

    fn timer_disarm() {
        TIMER.store(DISARMED, Ordering::Relaxed);
    }

    fn console_write(_line: &[u8]) {}

    fn frame_address(phys: u64) -> u64 {
        phys + FRAME_BASE.load(Ordering::Relaxed)
    }

    fn physical_page_map(_phys: u64, _policy: super::CachePolicy) -> Option<u64> {
        None
    }

    unsafe fn physical_page_unmap(_virt: u64) {}

    fn kernel_frames_map(_frames: &[u64]) -> Option<u64> {
        None
    }

    unsafe fn kernel_frames_unmap(_virt: u64, _len: u64) {}

    fn coverage_point(_area: u64, _capacity: u64) {}

    fn spin_wait() {}

    fn reschedule_send(_cpu: usize) {}

    fn kernel_pages_alloc(size: u64) -> Option<u64> {
        if size == 0 {
            return None;
        }
        let layout =
            core::alloc::Layout::from_size_align(usize::try_from(size).ok()?, 4096).ok()?;
        // SAFETY: the layout has a nonzero size.
        let start = unsafe { alloc::alloc::alloc_zeroed(layout) };
        (!start.is_null()).then_some(start as u64)
    }

    unsafe fn kernel_pages_free(start: u64, size: u64) {
        let layout = core::alloc::Layout::from_size_align(size as usize, 4096)
            .expect("the layout of an allocation");
        // SAFETY: the caller passes an allocation of this layout.
        unsafe { alloc::alloc::dealloc(start as *mut u8, layout) };
    }

    fn debug_write(bytes: &[u8]) {
        let mut output = OUTPUT.lock();
        if output.try_reserve(bytes.len()).is_ok() {
            output.extend_from_slice(bytes);
        }
    }

    unsafe fn context_prepare(_stack_top: u64, _entry: u64, _arg: u64) -> u64 {
        panic!("the mock architecture cannot prepare kernel stacks");
    }

    unsafe fn context_switch(_save: *mut u64, _load: u64) {
        panic!("the mock architecture cannot switch kernel stacks");
    }

    fn thread_new() -> *mut () {
        // The saved context, then the user start.
        alloc::boxed::Box::into_raw(alloc::boxed::Box::new([0u64; 5])).cast()
    }

    unsafe fn thread_free(thread: *mut ()) {
        // SAFETY: the caller passes a state from `thread_new`.
        drop(unsafe { alloc::boxed::Box::from_raw(thread.cast::<[u64; 5]>()) });
    }

    unsafe fn thread_saved_context(thread: *mut ()) -> *mut u64 {
        thread.cast()
    }

    unsafe fn thread_set_user_start(thread: *mut (), entry: u64, stack: u64, arg1: u64, arg2: u64) {
        // SAFETY: the caller passes a live state from `thread_new`.
        let state = unsafe { &mut *thread.cast::<[u64; 5]>() };
        state[1..].copy_from_slice(&[entry, stack, arg1, arg2]);
    }

    unsafe fn thread_switch_out(_thread: *mut (), _user: bool) {}

    unsafe fn thread_switch_in(_thread: *mut (), _stack_top: u64, _user: bool) {}

    fn io_ports_switch(_ranges: &[(u64, u64)]) {}

    fn io_ports_reserve(_count: usize) -> bool {
        true
    }

    unsafe fn early_setup(_info: &mut boot_protocol::BootInfo) {}

    unsafe fn platform_setup(_info: &boot_protocol::BootInfo) {}

    unsafe fn boot_memory_reclaim(_info: &boot_protocol::BootInfo) -> u64 {
        0
    }

    fn elf_machine() -> u16 {
        crate::elf::EM_X86_64
    }

    fn clock_page_header(_out: &mut [u8]) -> usize {
        0
    }

    fn dma_isolated() -> bool {
        false
    }

    fn thread_stay_suspended(_thread: &alloc::sync::Arc<crate::sched::Thread>) -> bool {
        false
    }

    fn user_thread_entry() -> u64 {
        0
    }

    fn extended_state_layout() -> (usize, usize) {
        (64, 64)
    }

    unsafe fn extended_state_init(_area: *mut u8) {}

    unsafe fn extended_state_save(_area: *mut u8) {}

    unsafe fn extended_state_restore(_area: *const u8) {}

    fn user_range() -> (u64, u64) {
        (0x1_0000, 0x7FFF_FFFF_F000)
    }

    fn page_table_new(
        _alloc: &mut dyn FnMut() -> Option<u64>,
    ) -> Result<*mut (), super::PageError> {
        Ok(alloc::boxed::Box::into_raw(alloc::boxed::Box::new(0u8)).cast())
    }

    unsafe fn page_table_map(
        _table: *mut (),
        _virt: u64,
        _phys: u64,
        _flags: super::PageFlags,
        _alloc: &mut dyn FnMut() -> Option<u64>,
        _free: &mut dyn FnMut(u64),
    ) -> Result<(), super::PageError> {
        Ok(())
    }

    unsafe fn page_table_unmap(
        _table: *mut (),
        _virt: u64,
        _size: u64,
        _limit: usize,
        _unmapped: &mut dyn FnMut(u64),
    ) -> Result<Option<u64>, super::PageError> {
        Ok(None)
    }

    unsafe fn page_table_trim(_table: *mut (), _virt: u64, _size: u64, _free: &mut dyn FnMut(u64)) {
    }

    unsafe fn page_table_activate(_table: *mut ()) {}

    fn page_table_activate_kernel() {}

    unsafe fn page_table_free(table: *mut (), _free: &mut dyn FnMut(u64)) {
        // SAFETY: the caller passes a state from `page_table_new`.
        drop(unsafe { alloc::boxed::Box::from_raw(table.cast::<u8>()) });
    }

    fn user_copy_in(_dst: &mut [u8], _src: u64) -> Result<(), crate::status::Error> {
        Err(crate::status::Error::InvalidArgs)
    }

    unsafe fn enter_user(_entry: u64, _stack: u64, _arg1: u64, _arg2: u64) -> ! {
        panic!("the mock architecture cannot enter user mode");
    }
}

/// Frames of host memory that `FRAMES` hands out for the length of a test,
/// at the physical addresses from one page up. The test must hold `lock`
/// for as long as it has the arena, and drop everything that uses frames
/// before the arena.
#[cfg(test)]
pub struct Arena {
    memory: *mut u8,
    bits: *mut [u64],
    layout: std::alloc::Layout,
}

#[cfg(test)]
impl Arena {
    /// An arena of `pages` frames, of which the first, at physical address
    /// 0, is never handed out.
    pub fn new(pages: usize) -> Arena {
        use crate::frames::{FRAMES, Frames};

        const PAGE: usize = 4096;
        let layout = std::alloc::Layout::from_size_align(pages * PAGE, PAGE).unwrap();
        // SAFETY: the layout is not empty.
        let memory = unsafe { std::alloc::alloc_zeroed(layout) };
        assert!(!memory.is_null());
        let bits: *mut [u64] =
            std::boxed::Box::leak(std::vec![0u64; pages.div_ceil(64)].into_boxed_slice());

        // SAFETY: the bitmap lives until the arena is dropped.
        let mut frames = Frames::new(unsafe { &mut *bits });
        frames.add(1, pages as u64 - 1);
        frames.adopt(pages as u64 - 1);
        let mut slot = FRAMES.lock();
        assert!(slot.is_none(), "an arena is already in use");
        *slot = Some(frames);

        drop(slot);
        FRAME_BASE.store(memory as u64, Ordering::Relaxed);
        Arena {
            memory,
            bits,
            layout,
        }
    }

    /// The number of frames that are free.
    pub fn free(&self) -> u64 {
        crate::frames::FRAMES.lock().as_ref().unwrap().free_count()
    }
}

#[cfg(test)]
impl Drop for Arena {
    fn drop(&mut self) {
        *crate::frames::FRAMES.lock() = None;
        FRAME_BASE.store(0, Ordering::Relaxed);

        // SAFETY: the memory and the bitmap came from the calls that
        // made them and nothing uses them any more.
        unsafe {
            std::alloc::dealloc(self.memory, self.layout);
            drop(std::boxed::Box::from_raw(self.bits));
        }
    }
}
