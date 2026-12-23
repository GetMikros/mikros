//! The Mikros layer of the C library: the program start that musl's
//! start runs after, and the operations behind musl's system call
//! layer. It is linked into libc.slib with musl.

#![no_std]

extern crate alloc;

mod abi;
mod affinity;
mod clock;
mod dir;
mod epoll;
mod errno;
mod fd;

mod files;
mod fs;
mod futex;
mod io;
mod library;
mod lock;
mod memfd;
mod poll;

mod privmap;
mod process;
mod services;
mod signal;
mod spawn;
mod start;
mod startup;

mod stat;
mod syscall;
mod sysinfo;
mod terminal;
mod thread;
mod timerfd;
mod uname;
mod users;

/// The `mikros_<name>` function of every system call of production
/// builds, which `<mikros/syscalls.h>` declares.
mod syscalls {
    use mikros_rt::sys;

    include!(concat!(env!("OUT_DIR"), "/syscalls.rs"));
}
