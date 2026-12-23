//! `__mikros_syscall`, which musl's system call layer calls with Linux
//! system call numbers and arguments. Each operation is performed with
//! Mikros system calls, and the result is returned as musl expects: a
//! value, or a negated error number. Operations that the C library does
//! not perform yet fail with `ENOSYS`.

use crate::errno::{self, EACCES, EBADF, EINVAL, ENODEV, ENOSYS, ENOTTY};
use crate::fd::Description;
use crate::privmap;
use crate::{
    clock, dir, epoll, fd, files, fs, futex, io, poll, process, signal, spawn, stat, thread,
    timerfd, uname,
};
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU32, Ordering};
use mikros_rt::interfaces::__midl::OwnedHandle;
use mikros_rt::interfaces::mikros::fs::{Error as FsError, MemoryFlags};
use mikros_rt::sys::{self, Handle};

const SYS_READ: i64 = 0;
const SYS_WRITE: i64 = 1;
const SYS_OPEN: i64 = 2;
const SYS_CLOSE: i64 = 3;
const SYS_STAT: i64 = 4;
const SYS_FSTAT: i64 = 5;
const SYS_LSTAT: i64 = 6;

const SYS_POLL: i64 = 7;
const SYS_SELECT: i64 = 23;
const SYS_LSEEK: i64 = 8;
const SYS_MMAP: i64 = 9;
const SYS_MPROTECT: i64 = 10;
const SYS_MUNMAP: i64 = 11;
const SYS_BRK: i64 = 12;

const SYS_RT_SIGACTION: i64 = 13;
const SYS_RT_SIGPROCMASK: i64 = 14;
const SYS_IOCTL: i64 = 16;
const SYS_PREAD64: i64 = 17;
const SYS_PWRITE64: i64 = 18;
const SYS_READV: i64 = 19;
const SYS_WRITEV: i64 = 20;

const SYS_ACCESS: i64 = 21;
const SYS_PIPE: i64 = 22;
const SYS_DUP: i64 = 32;
const SYS_GETPID: i64 = 39;
const SYS_GETUID: i64 = 102;
const SYS_GETGID: i64 = 104;
const SYS_GETEUID: i64 = 107;

const SYS_GETEGID: i64 = 108;
const SYS_GETGROUPS: i64 = 115;
const SYS_DUP2: i64 = 33;
const SYS_SCHED_YIELD: i64 = 24;
const SYS_NANOSLEEP: i64 = 35;
const SYS_EXECVE: i64 = 59;
const SYS_EXIT: i64 = 60;

const SYS_WAIT4: i64 = 61;
const SYS_KILL: i64 = 62;
const SYS_FCNTL: i64 = 72;
const SYS_GETCWD: i64 = 79;
const SYS_CHDIR: i64 = 80;
const SYS_FCHDIR: i64 = 81;
const SYS_READLINK: i64 = 89;

const SYS_SETPGID: i64 = 109;
const SYS_GETPPID: i64 = 110;
const SYS_SETSID: i64 = 112;
const SYS_GETPGID: i64 = 121;
const SYS_GETSID: i64 = 124;
const SYS_PAUSE: i64 = 34;
const SYS_RT_SIGPENDING: i64 = 127;

const SYS_RT_SIGTIMEDWAIT: i64 = 128;
const SYS_RT_SIGSUSPEND: i64 = 130;
const SYS_SIGALTSTACK: i64 = 131;
const SYS_GETTID: i64 = 186;
const SYS_TKILL: i64 = 200;
const SYS_FUTEX: i64 = 202;
const SYS_SET_THREAD_AREA: i64 = 205;
const SYS_GETDENTS64: i64 = 217;

const SYS_SET_TID_ADDRESS: i64 = 218;
const SYS_CLOCK_GETTIME: i64 = 228;
const SYS_CLOCK_NANOSLEEP: i64 = 230;
const SYS_EXIT_GROUP: i64 = 231;
const SYS_TGKILL: i64 = 234;
const SYS_OPENAT: i64 = 257;
const SYS_NEWFSTATAT: i64 = 262;

const SYS_PSELECT6: i64 = 270;
const SYS_PPOLL: i64 = 271;
const SYS_EPOLL_CREATE: i64 = 213;
const SYS_EPOLL_WAIT: i64 = 232;
const SYS_EPOLL_CTL: i64 = 233;
const SYS_EPOLL_PWAIT: i64 = 281;
const SYS_EPOLL_CREATE1: i64 = 291;

const SYS_TIMERFD_CREATE: i64 = 283;
const SYS_TIMERFD_SETTIME: i64 = 286;
const SYS_TIMERFD_GETTIME: i64 = 287;
const SYS_READLINKAT: i64 = 267;
const SYS_FACCESSAT: i64 = 269;
const SYS_DUP3: i64 = 292;
const SYS_PIPE2: i64 = 293;

const SYS_GETRANDOM: i64 = 318;
const SYS_TRUNCATE: i64 = 76;
const SYS_FTRUNCATE: i64 = 77;
const SYS_RENAME: i64 = 82;
const SYS_MKDIR: i64 = 83;
const SYS_RMDIR: i64 = 84;
const SYS_LINK: i64 = 86;
const SYS_UNLINK: i64 = 87;

const SYS_SYMLINK: i64 = 88;
const SYS_CHMOD: i64 = 90;
const SYS_FCHMOD: i64 = 91;
const SYS_UMASK: i64 = 95;
const SYS_FSYNC: i64 = 74;
const SYS_FDATASYNC: i64 = 75;
const SYS_GETPRIORITY: i64 = 140;

const SYS_SETPRIORITY: i64 = 141;
const SYS_CHOWN: i64 = 92;
const SYS_FCHOWN: i64 = 93;
const SYS_LCHOWN: i64 = 94;
const SYS_STATFS: i64 = 137;
const SYS_FSTATFS: i64 = 138;
const SYS_MKDIRAT: i64 = 258;

const SYS_FCHOWNAT: i64 = 260;
const SYS_UNLINKAT: i64 = 263;
const SYS_RENAMEAT: i64 = 264;
const SYS_LINKAT: i64 = 265;
const SYS_SYMLINKAT: i64 = 266;
const SYS_FCHMODAT: i64 = 268;
const SYS_UTIMENSAT: i64 = 280;

const SYS_RENAMEAT2: i64 = 316;
const SYS_FCHMODAT2: i64 = 452;
const SYS_UNAME: i64 = 63;
const SYS_SYSINFO: i64 = 99;
const SYS_SETHOSTNAME: i64 = 170;
const SYS_FACCESSAT2: i64 = 439;
const SYS_STATX: i64 = 332;
const SYS_MEMFD_CREATE: i64 = 319;

const PROT_READ: i64 = 1;
const PROT_WRITE: i64 = 2;
const PROT_EXEC: i64 = 4;
const MAP_SHARED: i64 = 0x01;
const MAP_PRIVATE: i64 = 0x02;
const MAP_SHARED_VALIDATE: i64 = 0x03;
const MAP_TYPE: i64 = 0x0f;
const MAP_FIXED: i64 = 0x10;
const MAP_ANONYMOUS: i64 = 0x20;

const PERM_READ: u32 = 1 << 0;
const PERM_WRITE: u32 = 1 << 1;
const PERM_EXECUTE: u32 = 1 << 2;
const SPECIFIC: u32 = 1 << 8;
const PAGE_SIZE: u64 = 4096;
/// The option of `mem_clone` that gives the clone the right to write.
const CLONE_WRITE: u32 = 1 << 1;
/// The `object_get_info` topic of a memory object's size and kind.
const INFO_MEMORY: u32 = 4;
const INFO_MEMORY_SIZE: usize = 24;
const FOREVER: i64 = i64::MAX;

const F_DUPFD: i64 = 0;
const F_GETFD: i64 = 1;
const F_SETFD: i64 = 2;
const F_GETFL: i64 = 3;
/// `F_ADD_SEALS` and `F_GET_SEALS`.
const F_ADD_SEALS: i64 = 1033;
const F_GET_SEALS: i64 = 1034;
const F_SETFL: i64 = 4;
const F_DUPFD_CLOEXEC: i64 = 1030;
const FD_CLOEXEC: i64 = 1;

/// The process handle, for the mappings of `mmap`.
static PROCESS: AtomicU32 = AtomicU32::new(0);
/// The object ID of the first thread, which `set_tid_address` returns.
static TID: AtomicU32 = AtomicU32::new(0);

/// Records the handles that the system calls work on.
pub fn set_process(process: Handle, tid: u32) {
    PROCESS.store(process, Ordering::Relaxed);
    TID.store(tid, Ordering::Relaxed);
}

#[unsafe(no_mangle)]
extern "C" fn __mikros_syscall(
    n: i64,
    a1: i64,
    a2: i64,
    a3: i64,
    a4: i64,
    a5: i64,
    a6: i64,
) -> i64 {
    match n {
        SYS_READ => io::read(a1, a2 as *mut u8, a3 as u64),

        SYS_WRITE => io::write(a1, a2 as *const u8, a3 as u64),
        SYS_READV => io::vectored(a1, a2 as *const io::Iovec, a3, false),
        SYS_WRITEV => io::vectored(a1, a2 as *const io::Iovec, a3, true),
        SYS_PREAD64 => io::pread(a1, a2 as *mut u8, a3 as u64, a4),
        SYS_PWRITE64 => io::pwrite(a1, a2 as *const u8, a3 as u64, a4),
        SYS_LSEEK => io::lseek(a1, a2, a3),
        SYS_OPEN => fs::open(fs::AT_FDCWD, a1 as *const u8, a2 as u32, created(a2, a3)),
        SYS_OPENAT => fs::open(a1, a2 as *const u8, a3 as u32, created(a3, a4)),
        SYS_CLOSE => fd::close(a1),
        SYS_STAT => stat::fstatat(fs::AT_FDCWD, a1 as *const u8, a2 as *mut stat::Kstat, 0),

        SYS_LSTAT => {
            let out = a2 as *mut stat::Kstat;
            stat::fstatat(
                fs::AT_FDCWD,
                a1 as *const u8,
                out,
                stat::AT_SYMLINK_NOFOLLOW,
            )
        }

        SYS_FSTAT => stat::fstat(a1, a2 as *mut stat::Kstat),
        SYS_MKDIR => files::mkdirat(fs::AT_FDCWD, a1 as *const u8, files::masked(a2 as u32)),
        SYS_MKDIRAT => files::mkdirat(a1, a2 as *const u8, files::masked(a3 as u32)),
        SYS_UMASK => files::umask(a1 as u32),
        SYS_FSYNC | SYS_FDATASYNC => files::fsync(a1),

        // Every process has the priority 0, which none may change. The
        // system call gives 20 minus the priority, as Linux's does.
        SYS_GETPRIORITY => 20,
        SYS_SETPRIORITY => -errno::EPERM,
        SYS_RMDIR => files::unlinkat(fs::AT_FDCWD, a1 as *const u8, files::AT_REMOVEDIR),
        SYS_UNLINK => files::unlinkat(fs::AT_FDCWD, a1 as *const u8, 0),
        SYS_UNLINKAT => files::unlinkat(a1, a2 as *const u8, a3),

        SYS_RENAME => files::renameat(
            fs::AT_FDCWD,
            a1 as *const u8,
            fs::AT_FDCWD,
            a2 as *const u8,
            0,
        ),
        SYS_RENAMEAT => files::renameat(a1, a2 as *const u8, a3, a4 as *const u8, 0),
        SYS_RENAMEAT2 => files::renameat(a1, a2 as *const u8, a3, a4 as *const u8, a5),

        SYS_LINK => files::linkat(
            fs::AT_FDCWD,
            a1 as *const u8,
            fs::AT_FDCWD,
            a2 as *const u8,
            0,
        ),

        SYS_LINKAT => files::linkat(a1, a2 as *const u8, a3, a4 as *const u8, a5),
        SYS_SYMLINK => files::symlinkat(a1 as *const u8, fs::AT_FDCWD, a2 as *const u8),
        SYS_SYMLINKAT => files::symlinkat(a1 as *const u8, a2, a3 as *const u8),
        SYS_CHMOD => files::fchmodat(fs::AT_FDCWD, a1 as *const u8, a2 as u32, 0),
        SYS_FCHMOD => files::fchmod(a1, a2 as u32),
        SYS_FCHMODAT => files::fchmodat(a1, a2 as *const u8, a3 as u32, 0),

        SYS_FCHMODAT2 => files::fchmodat(a1, a2 as *const u8, a3 as u32, a4),
        SYS_TRUNCATE => files::truncate(a1 as *const u8, a2),
        SYS_FTRUNCATE => files::ftruncate(a1, a2),
        SYS_UTIMENSAT => files::utimensat(a1, a2 as *const u8, a3 as *const files::Timespec, a4),
        SYS_STATFS => files::statfs(a1 as *const u8, a2 as *mut files::Statfs),
        SYS_FSTATFS => files::fstatfs(a1, a2 as *mut files::Statfs),
        SYS_CHOWN => files::fchownat(fs::AT_FDCWD, a1 as *const u8, a2 as u32, a3 as u32, 0),

        SYS_LCHOWN => files::fchownat(
            fs::AT_FDCWD,
            a1 as *const u8,
            a2 as u32,
            a3 as u32,
            files::AT_SYMLINK_NOFOLLOW,
        ),

        SYS_FCHOWN => files::fchown(a1, a2 as u32, a3 as u32),
        SYS_FCHOWNAT => files::fchownat(a1, a2 as *const u8, a3 as u32, a4 as u32, a5),
        SYS_NEWFSTATAT => stat::fstatat(a1, a2 as *const u8, a3 as *mut stat::Kstat, a4),
        SYS_STATX => stat::statx(a1, a2 as *const u8, a3, a4 as u32, a5 as *mut stat::Statx),
        SYS_GETDENTS64 => dir::getdents(a1, a2 as *mut u8, a3 as u64),
        SYS_GETCWD => fs::getcwd(a1 as *mut u8, a2 as u64),

        SYS_CHDIR => fs::chdir(a1 as *const u8),
        SYS_FCHDIR => fs::fchdir(a1),
        SYS_READLINK => fs::readlink(fs::AT_FDCWD, a1 as *const u8, a2 as *mut u8, a3 as u64),
        SYS_READLINKAT => fs::readlink(a1, a2 as *const u8, a3 as *mut u8, a4 as u64),
        SYS_ACCESS => fs::access(fs::AT_FDCWD, a1 as *const u8, a2, 0),
        SYS_FACCESSAT => fs::access(a1, a2 as *const u8, a3, 0),
        SYS_FACCESSAT2 => fs::access(a1, a2 as *const u8, a3, a4),

        SYS_PIPE => fd::pipe(a1 as *mut [i32; 2], 0),
        SYS_PIPE2 => fd::pipe(a1 as *mut [i32; 2], a2 as u32),
        SYS_MEMFD_CREATE => crate::memfd::create(a1 as *const u8, a2 as u32),
        SYS_DUP => fd::duplicate_from(a1, 0, false),
        SYS_DUP2 => dup2(a1, a2),
        SYS_DUP3 => dup3(a1, a2, a3 as u32),
        SYS_FCNTL => fcntl(a1, a2, a3),

        // Only terminals take requests.
        SYS_IOCTL => match fd::get(a1).as_deref() {
            Some(fd::Description::Terminal(t)) => t.ioctl(a2 as u64, a3 as u64),
            Some(_) => -ENOTTY,
            None => -EBADF,
        },
        SYS_MMAP => mmap(a1 as u64, a2 as u64, a3, a4, a5, a6),

        SYS_MPROTECT => mprotect(a1 as u64, a2 as u64, a3),
        // SAFETY: unmapping takes no pointers.
        SYS_MUNMAP => munmap(a1 as u64, a2 as u64),
        // There is no program break; malloc maps memory instead.
        SYS_BRK => 0,
        SYS_SET_THREAD_AREA => {
            // SAFETY: setting the FS base takes no pointers.
            errno::result(unsafe { sys::thread_set_user_base(0, a1 as u64) }, 0)
        }
        SYS_SET_TID_ADDRESS => thread::set_tid_address(a1 as usize, TID.load(Ordering::Relaxed)),
        SYS_GETTID => thread::gettid(),
        SYS_FUTEX => futex::futex(a1 as *const u32, a2, a3, a4 as *const futex::Timeout, a6),

        SYS_RT_SIGACTION => signal::sigaction(
            a1,
            a2 as *const signal::KSigaction,
            a3 as *mut signal::KSigaction,
            a4 as u64,
        ),
        SYS_RT_SIGPROCMASK => signal::sigprocmask(a1, a2 as *const u64, a3 as *mut u64, a4 as u64),
        SYS_RT_SIGPENDING => signal::sigpending(a1 as *mut u64, a2 as u64),

        SYS_RT_SIGSUSPEND => signal::sigsuspend(a1 as *const u64, a2 as u64),
        SYS_PAUSE => signal::pause(),
        SYS_RT_SIGTIMEDWAIT => signal::sigtimedwait(
            a1 as *const u64,
            a2 as *mut u8,
            a3 as *const [i64; 2],
            a4 as u64,
        ),

        SYS_SIGALTSTACK => {
            signal::sigaltstack(a1 as *const signal::Stack, a2 as *mut signal::Stack)
        }
        SYS_GETPID => process::getpid(),
        SYS_GETUID | SYS_GETEUID | SYS_GETGID | SYS_GETEGID => crate::users::user(),
        SYS_GETGROUPS => crate::users::getgroups(a1, a2 as *mut u32),
        SYS_GETPPID => process::getppid(),
        SYS_SETPGID => process::setpgid(a1, a2),
        SYS_GETPGID => process::getpgid(a1),
        SYS_SETSID => process::setsid(),
        SYS_GETSID => process::getsid(a1),

        // SAFETY: musl passes what `execve` takes.
        SYS_EXECVE => unsafe {
            spawn::execve(a1 as *const _, a2 as *const *const _, a3 as *const *const _)
        },
        SYS_WAIT4 => spawn::wait4(a1, a2 as *mut i32, a3, a4 as *mut u8),
        SYS_KILL => process::kill(a1, a2),
        SYS_TKILL => signal::tkill(a1, a2),

        SYS_TGKILL => signal::tkill(a2, a3),
        SYS_POLL => poll::poll(a1 as *mut poll::Pollfd, a2 as u64, a3),
        SYS_PPOLL => poll::ppoll(
            a1 as *mut poll::Pollfd,
            a2 as u64,
            a3 as *const clock::Timespec,
            a4 as *const u64,
        ),

        SYS_SELECT => poll::select(a1, a2 as *mut _, a3 as *mut _, a4 as *mut _, a5 as *const _),
        SYS_EPOLL_CREATE => epoll::create_sized(a1),
        SYS_EPOLL_CREATE1 => epoll::create(a1),
        SYS_TIMERFD_CREATE => timerfd::create(a1, a2),

        SYS_TIMERFD_SETTIME => timerfd::settime(
            a1,
            a2,
            a3 as *const timerfd::Itimerspec,
            a4 as *mut timerfd::Itimerspec,
        ),
        SYS_TIMERFD_GETTIME => timerfd::gettime(a1, a2 as *mut timerfd::Itimerspec),
        SYS_EPOLL_CTL => epoll::ctl(a1, a2, a3, a4 as *const epoll::Event),
        SYS_EPOLL_WAIT => epoll::pwait(a1, a2 as *mut epoll::Event, a3, a4, core::ptr::null(), 8),

        SYS_EPOLL_PWAIT => epoll::pwait(
            a1,
            a2 as *mut epoll::Event,
            a3,
            a4,
            a5 as *const u64,
            a6 as u64,
        ),

        SYS_PSELECT6 => poll::pselect6(
            a1,
            a2 as *mut _,
            a3 as *mut _,
            a4 as *mut _,
            a5 as *const clock::Timespec,
            a6 as *const [u64; 2],
        ),

        SYS_GETRANDOM => getrandom(a1 as *mut u8, a2 as u64),
        SYS_UNAME => uname::uname(a1 as *mut u8),
        SYS_SYSINFO => crate::sysinfo::sysinfo(a1 as *mut u8),
        SYS_SETHOSTNAME => uname::sethostname(),
        SYS_CLOCK_GETTIME => clock::gettime(a1, a2 as *mut clock::Timespec),
        SYS_NANOSLEEP => clock::nanosleep(
            clock::CLOCK_REALTIME,
            0,
            a1 as *const clock::Timespec,
            a2 as *mut clock::Timespec,
        ),

        SYS_CLOCK_NANOSLEEP => clock::nanosleep(
            a1,
            a2,
            a3 as *const clock::Timespec,
            a4 as *mut clock::Timespec,
        ),
        SYS_EXIT_GROUP => exit(a1),
        SYS_EXIT => thread::exit(),
        SYS_SCHED_YIELD => yield_now(),
        _ => -ENOSYS,
    }
}

pub(crate) fn process() -> Handle {
    PROCESS.load(Ordering::Relaxed)
}

/// The mode of `open` with `flags`: for a file it may make, `mode`
/// without the bits of the file creation mask.
fn created(flags: i64, mode: i64) -> u32 {
    match flags as u32 & fs::O_CREAT {
        0 => mode as u32,
        _ => files::masked(mode as u32),
    }
}

fn exit(code: i64) -> ! {
    // SAFETY: ending the process takes no pointers.
    unsafe { sys::process_exit(code) };
    unreachable!("process_exit returned");
}

/// The Mikros permissions of `prot`, or `EACCES` when it asks for
/// writable and executable memory.
fn perms(prot: i64) -> Result<u32, i64> {
    if prot & PROT_WRITE != 0 && prot & PROT_EXEC != 0 {
        return Err(EACCES);
    }
    let mut perms = 0;
    if prot & (PROT_READ | PROT_WRITE | PROT_EXEC) != 0 {
        perms |= PERM_READ;
    }

    if prot & PROT_WRITE != 0 {
        perms |= PERM_WRITE;
    }
    if prot & PROT_EXEC != 0 {
        perms |= PERM_EXECUTE;
    }
    Ok(perms)
}

/// `mmap`: maps `len` bytes of a new anonymous memory object, or of the
/// file of descriptor `fd` from `offset`. A fixed mapping replaces
/// whatever was mapped in its range.
fn mmap(addr: u64, len: u64, prot: i64, flags: i64, fd: i64, offset: i64) -> i64 {
    if len == 0 {
        return -EINVAL;
    }

    let perms = match perms(prot) {
        Ok(perms) => perms,
        Err(e) => return -e,
    };
    let Some(size) = len.checked_next_multiple_of(PAGE_SIZE) else {
        return -errno::ENOMEM;
    };

    // Only the file is mapped from the object; anonymous memory needs a
    // new one.
    let file = if flags & MAP_ANONYMOUS == 0 {
        if offset < 0 || !(offset as u64).is_multiple_of(PAGE_SIZE) {
            return -EINVAL;
        }

        match file_memory(fd, prot, flags) {
            Ok(file) => Some((file, offset)),
            Err(e) => return -e,
        }
    } else {
        None
    };
    let fixed = flags & MAP_FIXED != 0;
    let mut options = 0;

    if fixed {
        options |= SPECIFIC;
        // SAFETY: unmapping takes no pointers. Nothing may be mapped
        // there, which is no error.
        unsafe { sys::vm_unmap(process(), addr, size) };
        privmap::forget(addr, size);
    }

    let at = if fixed { addr } else { 0 };
    let Some((file, offset)) = file else {
        return match map_anonymous(options | perms, at, size) {
            Ok(mapped) => mapped as i64,
            Err(e) => -e,
        };
    };

    let offset = offset as u64;
    let in_file = memory_size(file.memory.raw())
        .saturating_sub(offset)
        .min(len);

    // A private writable mapping gets a clone of the pages it maps, at
    // offset 0 of the clone, and nothing of the rest of the file.
    let (memory, offset) = if file.clone && in_file > 0 {
        match clone_range(&file.memory, offset, in_file) {
            Ok(clone) => (clone, 0),
            Err(e) => return -e,
        }
    } else {
        (file.memory, offset)
    };
    let track = file.track;

    if in_file == len {
        let mut mapped = 0;

        // SAFETY: the out pointer is valid for the call.
        let status = unsafe {
            sys::vm_map(
                process(),
                options | perms,
                at,
                memory.raw(),
                offset,
                len,
                &mut mapped,
            )
        };

        if status == mikros_rt::OK && track {
            privmap::track(
                mapped,
                len.next_multiple_of(PAGE_SIZE),
                Arc::new(memory),
                offset,
            );
        }
        return errno::result(status, mapped as i64);
    }

    // The range runs past the end of the file. It is reserved without
    // access, and the part in the file then mapped over the reservation.
    let base = match map_anonymous(options, at, size) {
        Ok(base) => base,
        Err(e) => return -e,
    };

    if in_file > 0 {
        let pages = in_file.next_multiple_of(PAGE_SIZE);
        let mut mapped = 0;

        // SAFETY: unmapping and mapping take no pointers but the out
        // pointer, which is valid for the call.
        let status = unsafe {
            sys::vm_unmap(process(), base, pages);
            let options = perms | SPECIFIC;

            sys::vm_map(
                process(),
                options,
                base,
                memory.raw(),
                offset,
                in_file,
                &mut mapped,
            )
        };

        if status != mikros_rt::OK {
            // SAFETY: unmapping takes no pointers.
            unsafe { sys::vm_unmap(process(), base, size) };
            return -errno::from_status(status);
        }
        if track {
            privmap::track(base, pages, Arc::new(memory), offset);
        }
    }
    base as i64
}

/// Maps a new anonymous memory object of `size` bytes with `options` at
/// `at`, and returns its address. Without permissions, the mapping only
/// reserves its range.
fn map_anonymous(options: u32, at: u64, size: u64) -> Result<u64, i64> {
    let mut mem = 0;
    // SAFETY: the out pointer is valid for the call.
    let status = unsafe { sys::mem_create(size, 0, &mut mem) };
    if status != mikros_rt::OK {
        return Err(errno::from_status(status));
    }

    let mut mapped = 0;
    // SAFETY: the out pointer is valid for the call.
    let status = unsafe { sys::vm_map(process(), options, at, mem, 0, size, &mut mapped) };
    // The mapping keeps the memory object alive.
    // SAFETY: closing takes no pointers.
    unsafe { sys::handle_close(mem) };
    match status {
        mikros_rt::OK => Ok(mapped),
        status => Err(errno::from_status(status)),
    }
}

/// The memory object for a mapping of a file, and whether `mmap` maps a
/// clone of the pages it needs instead of the object itself.
struct FileMemory {
    memory: OwnedHandle,
    clone: bool,
    /// Whether the mapping maps the file's object itself and can be given
    /// the right to write later, which `privmap` remembers.
    track: bool,
}

/// The memory object of the file of descriptor `fd` for a mapping with
/// `prot` and `flags`. A private mapping that can be written asks the
/// file for its object as shared and without `WRITE`, so that only the
/// mapped pages are copied, and a private mapping that can run asks for a
/// private copy.
fn file_memory(fd: i64, prot: i64, flags: i64) -> Result<FileMemory, i64> {
    let private = match flags & MAP_TYPE {
        MAP_PRIVATE => true,
        MAP_SHARED | MAP_SHARED_VALIDATE => false,
        _ => return Err(EINVAL),
    };

    let write = prot & PROT_WRITE != 0;
    let execute = prot & PROT_EXEC != 0;
    let description = fd::get(fd).ok_or(EBADF)?;

    // A memory descriptor maps its object, or a copy-on-write clone of
    // all of it, so that the mapping's offset stays the same.
    if let Description::Memory(m) = &*description {
        let memory = m.mapped(private, 0, memory_size(m.object.raw()))?;
        return Ok(FileMemory {
            memory,
            clone: false,
            track: false,
        });
    }

    let node = match &*description {
        Description::File(node) => node,
        Description::Handle(_) => return Err(EINVAL),
        _ => return Err(ENODEV),
    };

    let ask = |wanted: u32| match node
        .node
        .lock()
        .get_memory_object(MemoryFlags(wanted), FOREVER)
    {
        Ok(Ok(r)) => Ok(r.memory),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(FsError::Io),
    };

    let execute_flag = if execute { MemoryFlags::EXECUTE.0 } else { 0 };
    let write_flag = if write { MemoryFlags::WRITE.0 } else { 0 };
    let (wanted, clone) = match (private, write, execute) {
        (false, ..) => (execute_flag | write_flag, false),
        (true, true, _) => (execute_flag, true),
        // A mapping that can run maps the object that the file's server
        // knows is run from, so that it keeps the file from changing.
        (true, false, true) => (execute_flag, false),
        (true, false, false) => (0, false),
    };

    // Only the file's object for a private mapping that can neither be
    // written nor run is remembered, as it can still be made writable: a
    // private copy is the mapping's own, and one that runs cannot be
    // written.
    let track = private && !write && !execute && wanted & MemoryFlags::PRIVATE.0 == 0;

    match ask(wanted) {
        Ok(memory) => Ok(FileMemory {
            memory,
            clone,
            track,
        }),

        // A view that cannot give the file's object, which only a private
        // copy of the whole file then replaces.
        Err(FsError::NotSupported) if wanted & MemoryFlags::PRIVATE.0 == 0 && private => {
            // The copy is asked for without `WRITE`, which only a
            // connection that may write has: a mapping that can be written
            // clones the pages it maps of the copy.
            ask(MemoryFlags::PRIVATE.0 | execute_flag)
                .map(|memory| FileMemory {
                    memory,

                    clone: write,
                    track: false,
                })
                .map_err(errno::from_fs)
        }

        Err(e) => Err(errno::from_fs(e)),
    }
}

/// A clone with the right to write of the `len` bytes of `memory` from
/// `offset`, rounded up to whole pages.
fn clone_range(memory: &OwnedHandle, offset: u64, len: u64) -> Result<OwnedHandle, i64> {
    let len = len.checked_next_multiple_of(PAGE_SIZE).ok_or(EINVAL)?;
    let mut out = 0;
    // SAFETY: the out pointer is valid for the call.
    let status = unsafe { sys::mem_clone(memory.raw(), CLONE_WRITE, offset, len, &mut out) };

    if status != mikros_rt::OK {
        return Err(errno::from_status(status));
    }
    // SAFETY: the kernel just created the handle for us.
    Ok(unsafe { OwnedHandle::from_raw(out) })
}

/// The size of memory object `mem`, or 0 when it cannot be inspected.
fn memory_size(mem: Handle) -> u64 {
    let mut record = [0u8; INFO_MEMORY_SIZE];
    let mut len = 0;

    // SAFETY: the pointers describe `record` and `len`.
    let status = unsafe {
        sys::object_get_info(
            mem,
            INFO_MEMORY,
            record.as_mut_ptr(),
            INFO_MEMORY_SIZE as u64,
            &mut len,
        )
    };

    if status != mikros_rt::OK || len < 8 {
        return 0;
    }
    u64::from_le_bytes(record[..8].try_into().expect("8 bytes"))
}

/// `mprotect`: when it adds the right to write, the pages of the range
/// that still map a file's object are first replaced by a clone of those
/// pages, as `mmap` of a writable private file maps one.
fn mprotect(addr: u64, len: u64, prot: i64) -> i64 {
    let perms = match perms(prot) {
        Ok(perms) => perms,
        Err(e) => return -e,
    };
    if perms & (PERM_WRITE | PERM_EXECUTE) != 0 && !addr.is_multiple_of(PAGE_SIZE) {
        return -EINVAL;
    }

    // A mapping of a file's object that was not asked for to run from
    // cannot be made to run, as the file could change under it.
    if perms & PERM_EXECUTE != 0 {
        let Some(size) = len.checked_next_multiple_of(PAGE_SIZE) else {
            return -errno::ENOMEM;
        };
        if !privmap::within(addr, size).is_empty() {
            return -EACCES;
        }
    }

    if perms & PERM_WRITE != 0 {
        let Some(size) = len.checked_next_multiple_of(PAGE_SIZE) else {
            return -errno::ENOMEM;
        };

        // A run that was replaced is forgotten, and one that was not stays
        // for the next call.
        for run in privmap::within(addr, size) {
            if let Err(e) = replace_by_clone(&run, perms) {
                return -e;
            }
            privmap::forget(run.start, run.len);
        }
    }

    // SAFETY: changing permissions takes no pointers.
    errno::result(unsafe { sys::vm_protect(process(), perms, addr, len) }, 0)
}

/// Maps a clone of the pages of `run` over them, with `perms`. When that
/// fails, the pages map the file's object again, for reading.
fn replace_by_clone(run: &privmap::Run, perms: u32) -> Result<(), i64> {
    let clone = clone_range(&run.source, run.offset, run.len)?;
    let mut mapped = 0;

    // SAFETY: unmapping and mapping take no pointers but the out
    // pointer, which is valid for the call.
    let status = unsafe {
        sys::vm_unmap(process(), run.start, run.len);

        sys::vm_map(
            process(),
            perms | SPECIFIC,
            run.start,
            clone.raw(),
            0,
            run.len,
            &mut mapped,
        )
    };

    if status == mikros_rt::OK {
        return Ok(());
    }

    // SAFETY: as above.
    unsafe {
        sys::vm_map(
            process(),
            PERM_READ | SPECIFIC,
            run.start,
            run.source.raw(),
            run.offset,
            run.len,
            &mut mapped,
        )
    };

    Err(errno::from_status(status))
}

/// `munmap`.
fn munmap(addr: u64, len: u64) -> i64 {
    // SAFETY: unmapping takes no pointers.
    let status = unsafe { sys::vm_unmap(process(), addr, len) };
    if status == mikros_rt::OK {
        privmap::forget(
            addr,
            len.saturating_add(PAGE_SIZE - 1) / PAGE_SIZE * PAGE_SIZE,
        );
    }
    errno::result(status, 0)
}

fn getrandom(buf: *mut u8, len: u64) -> i64 {
    // SAFETY: musl passes a buffer of `len` bytes.
    errno::result(unsafe { sys::system_get_random(buf, len) }, len as i64)
}

fn dup2(from: i64, to: i64) -> i64 {
    if from == to {
        return if fd::get(from).is_some() { to } else { -EBADF };
    }
    fd::duplicate_to(from, to, false)
}

fn dup3(from: i64, to: i64, flags: u32) -> i64 {
    if from == to || flags & !fs::O_CLOEXEC != 0 {
        return -EINVAL;
    }
    fd::duplicate_to(from, to, flags & fs::O_CLOEXEC != 0)
}

/// The status flags that `F_SETFL` changes.
const SETFL_MASK: u32 = fs::O_APPEND | fs::O_NONBLOCK;

fn fcntl(fd: i64, cmd: i64, arg: i64) -> i64 {
    match cmd {
        F_DUPFD => fd::duplicate_from(fd, arg, false),
        F_DUPFD_CLOEXEC => fd::duplicate_from(fd, arg, true),
        F_GETFD => match fd::close_on_exec(fd) {
            Some(cloexec) => i64::from(cloexec) * FD_CLOEXEC,
            None => -EBADF,
        },
        F_SETFD => fd::set_close_on_exec(fd, arg & FD_CLOEXEC != 0),
        F_ADD_SEALS => crate::memfd::fcntl_seals(fd, true, arg),
        F_GET_SEALS => crate::memfd::fcntl_seals(fd, false, 0),

        F_GETFL | F_SETFL => {
            let Some(description) = fd::get(fd) else {
                return -EBADF;
            };

            let flags = match &*description {
                Description::File(node) | Description::Directory(node, _) => &node.flags,
                Description::Timer(timer) => &timer.flags,
                Description::Terminal(t) => &t.flags,

                // Streams are read and written, and have no other flags,
                // nor has an epoll instance, a folder above entries or a
                // memory object.
                Description::Stream(_)
                | Description::Epoll(_)
                | Description::Folder(_)
                | Description::Memory(_)
                | Description::Channel(_)
                | Description::Handle(_) => {
                    return if cmd == F_GETFL {
                        i64::from(fs::O_RDWR)
                    } else {
                        0
                    };
                }
            };

            if cmd == F_GETFL {
                return i64::from(flags.load(Ordering::Relaxed));
            }
            let old = flags.load(Ordering::Relaxed);
            flags.store(
                old & !SETFL_MASK | arg as u32 & SETFL_MASK,
                Ordering::Relaxed,
            );
            0
        }

        _ => -EINVAL,
    }
}

/// `sched_yield`: ends the calling thread's time slice through the
/// kernel's `thread_yield`, so that other threads that can run may run
/// first. It always succeeds.
fn yield_now() -> i64 {
    // SAFETY: the call takes no arguments.
    unsafe { sys::thread_yield() };
    0
}

/// `pthread_yield`, which musl does not have, as `sched_yield`.
#[unsafe(no_mangle)]
extern "C" fn pthread_yield() -> i32 {
    yield_now() as i32
}
