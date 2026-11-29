//! Starting processes: loading the program, which the spawner's
//! namespace names, and sending the startup transfer on its bootstrap
//! channel.

use crate::program::namespace::{self, Origin, Programs};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use mikros_bootfs::server::{Executable, Fs};
use mikros_manifest::path;
use mikros_rt::exec::Reactor;
use mikros_rt::interfaces::__midl::{ClientEnd, OwnedHandle, endpoints};

use mikros_rt::interfaces::mikros::base::Status;
use mikros_rt::interfaces::mikros::fs::{
    MemoryFlags, Node, NodeAsyncClient, NodeType, OpenFlags, Rights,
};
use mikros_rt::interfaces::mikros::process::{
    Bootstrap, BootstrapClient, Launcher, NamespaceEntry, StartupHandle, StartupHeader,
};
use mikros_rt::interfaces::mikros::service::Directory;
use mikros_rt::sys::{self, Handle};

const PAGE_SIZE: u64 = 4096;
/// The `object_get_info` topic of memory objects, whose record starts
/// with the size.
const INFO_MEMORY: u32 = 4;
/// The most bytes of an `arguments` object that are read.
const ARGUMENTS_MAX: u64 = 1 << 20;
/// The environment variable of the temporary folder.
const TMPDIR: [u8; 11] = *b"TMPDIR=/tmp";
const PERM_READ: u32 = 1 << 0;
/// The only version of the transfer.
const VERSION: u32 = 4;

/// The file creation mask of a program whose spawner asks for the
/// default, which it does with `DEFAULT_UMASK`.
pub const UMASK: u32 = 0o022;
pub const DEFAULT_UMASK: u32 = u32::MAX;
/// The most entries one `Handles` or `Namespace` batch carries.
const BATCH_MAX: usize = 32;
const SAME_RIGHTS: u32 = 1 << 31;

/// Handle rights of the clock page. `TRANSFER` lets it be sent and
/// `INSPECT` lets the receiver check its type; the receiver keeps
/// `READ` and `MAP`.
const TRANSFER: u32 = 1 << 1;
const READ: u32 = 1 << 2;
const MAP: u32 = 1 << 5;
const INSPECT: u32 = 1 << 9;

pub fn status(raw: sys::Status) -> Status {
    Status::from_raw(raw as i32)
}

fn check(raw: sys::Status) -> Result<(), Status> {
    match raw {
        mikros_rt::OK => Ok(()),
        raw => Err(status(raw)),
    }
}

/// A second handle to `handle`'s object with `rights`.
pub fn duplicate(handle: Handle, rights: u32) -> Result<OwnedHandle, Status> {
    let mut out = 0;
    // SAFETY: the out pointer is valid for the call.
    check(unsafe { sys::handle_duplicate(handle, rights, &mut out) })?;
    // SAFETY: the handle was just created for us.
    Ok(unsafe { OwnedHandle::from_raw(out) })
}

fn same(handle: &OwnedHandle) -> Result<OwnedHandle, Status> {
    duplicate(handle.raw(), SAME_RIGHTS)
}

/// A process that runs its program and waits for its startup transfer.
pub struct Started {
    pub process: OwnedHandle,
    pub thread: OwnedHandle,
    bootstrap: BootstrapClient,
    base: u64,
    phdr: u64,
    phnum: u32,
    /// Where the dynamic linker was loaded, or 0.
    interpreter_base: u64,
}

impl Started {
    /// Ends the process, for a start that failed half-way.
    pub fn kill(&self) {
        // SAFETY: the call takes no pointers.
        unsafe { sys::task_kill(self.process.raw()) };
    }
}

fn loading(e: mikros_loader::Error) -> Status {
    match e {
        mikros_loader::Error::Status(raw) => status(raw),
        // A file that is no executable at all.
        mikros_loader::Error::NotElf => Status::NotSupported,
        _ => Status::InvalidArgs,
    }
}

/// The most bytes of a script's first line, its line feed included.
const SCRIPT_LINE_MAX: usize = 256;

/// Whether `file` is a native executable's: an ELF file, which the loader
/// then checks.
fn native(file: &[u8]) -> bool {
    file.starts_with(b"\x7fELF")
}

/// The interpreter, and the argument when there is one, that the first
/// line of `file` names when it starts with `#!` (MIKSPEC-0034.R44): none
/// when it does not, and `NOT_SUPPORTED` when the line does not end
/// within `SCRIPT_LINE_MAX` bytes or names no absolute path.
fn script_line(file: &[u8]) -> Result<Option<(String, Option<String>)>, Status> {
    let Some(rest) = file.strip_prefix(b"#!") else {
        return Ok(None);
    };

    let head = &rest[..rest.len().min(SCRIPT_LINE_MAX - 2)];
    let end = head
        .iter()
        .position(|&b| b == b'\n')
        .ok_or(Status::NotSupported)?;

    let line = core::str::from_utf8(&head[..end]).map_err(|_| Status::NotSupported)?;
    let blank = [' ', '\t'];
    let line = line.trim_start_matches(blank).trim_end_matches(blank);
    let (interpreter, argument) = match line.find(blank) {
        Some(at) => (&line[..at], Some(line[at..].trim_start_matches(blank))),
        None => (line, None),
    };
    if !interpreter.starts_with('/') {
        return Err(Status::NotSupported);
    }
    Ok(Some((interpreter.into(), argument.map(String::from))))
}

/// Where an image was loaded, and whether it names the dynamic linker.
struct Image {
    base: u64,
    entry: u64,
    phdr: u64,
    phnum: u32,
    dynamic: bool,
    /// The start and length of the executable segment.
    code: Option<(u64, u64)>,
}

/// A file on a file system server, mapped read-only into the process
/// manager while it is loaded.
struct Mapped {
    memory: OwnedHandle,
    at: u64,
    size: u64,
    /// The mapping's length, a whole number of pages.
    len: u64,
    /// The process manager's own process.
    own: Handle,
}

impl Mapped {
    fn file(&self) -> &[u8] {
        // SAFETY: the file is mapped readable at `at` for `size` bytes
        // until `self` drops.
        unsafe { core::slice::from_raw_parts(self.at as *const u8, self.size as usize) }
    }

    /// A new memory object of `len` bytes, a whole number of pages,
    /// private to its holder, with the file's bytes from `from` and zeros
    /// after the end of the file.
    fn private_range(&self, from: u64, len: u64) -> Result<OwnedHandle, sys::Status> {
        let file = self.file();
        let start = usize::try_from(from).map_or(file.len(), |f| f.min(file.len()));
        let count = usize::try_from(len).map_or(file.len() - start, |l| l.min(file.len() - start));
        let mut mem = 0;
        // SAFETY: the out pointer is valid for the call.
        let status = unsafe { sys::mem_create(len, 0, &mut mem) };

        if status != mikros_rt::OK {
            return Err(status);
        }
        // SAFETY: the handle was just created for us.
        let mem = unsafe { OwnedHandle::from_raw(mem) };
        // SAFETY: the pointer describes `count` bytes of the file.
        let status = unsafe { sys::mem_write(mem.raw(), 0, file[start..].as_ptr(), count as u64) };

        if status != mikros_rt::OK {
            return Err(status);
        }
        Ok(mem)
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: the range is the mapping that `map_file` made, which
        // nothing uses once `self` drops.
        unsafe { sys::vm_unmap(self.own, self.at, self.len) };
    }
}

/// An executable as a path names it in a namespace (MIKSPEC-0034.R27): a
/// file of the boot file system, or one on a file system server, which
/// is a system component when it comes from the root's `/system`.
enum Program {
    Boot(Executable),
    File { file: Mapped, system: bool },
}

impl Program {
    fn file(&self) -> &[u8] {
        match self {
            Program::Boot(executable) => executable.file,
            Program::File { file, .. } => file.file(),
        }
    }

    fn system(&self) -> bool {
        match self {
            Program::Boot(executable) => executable.system,
            Program::File { system, .. } => *system,
        }
    }
}

/// The program that the absolute `path` names in `programs`. Fails with
/// `NOT_FOUND` when no entry holds it, and `ACCESS_DENIED` when its entry
/// lacks `EXECUTE`, it is not a regular file, or its mode has no execute
/// bit. `own` is the process manager's process, which a file on a server
/// is mapped into.
async fn resolve(
    fs: &Rc<Fs>,
    programs: &Programs,
    own: Handle,
    path: &str,
    reactor: &Reactor,
) -> Result<Program, Status> {
    let normal = path::normalize(path).ok_or(Status::InvalidArgs)?;

    let (origin, rest) = programs.find(&normal).ok_or(Status::NotFound)?;

    match origin {
        Origin::None | Origin::Folder { .. } => Err(Status::AccessDenied),
        Origin::Boot(dir) => {
            let at = match (dir.is_empty(), rest.is_empty()) {
                (true, _) => String::from(rest),
                (false, true) => dir.clone(),
                (false, false) => format!("{dir}/{rest}"),
            };
            fs.executable(&at).map(Program::Boot).map_err(status)
        }

        Origin::Dir { dir, system, .. } => {
            let name = if rest.is_empty() { "." } else { rest };
            let rights = Rights(Rights::READ.0 | Rights::EXECUTE.0);
            let file = match namespace::open(dir, name, OpenFlags(0), 0, rights, reactor).await {
                Ok(file) => file,
                Err(e) => {
                    let denied = namespace::status(e);
                    return Err(refused(dir, name, denied, reactor).await);
                }
            };
            let attributes = reply(file.get_attributes().await)?.attributes;

            if attributes.r#type != NodeType::File
                || attributes.mode & mikros_bootfs::server::EXECUTE_BITS == 0
            {
                return Err(refused(dir, name, Status::AccessDenied, reactor).await);
            }
            let memory = reply(file.get_memory_object(MemoryFlags::EXECUTE).await)?.memory;
            let file = map_file(own, memory, attributes.size)?;

            Ok(Program::File {
                file,
                system: *system,
            })
        }
    }
}

/// The status that a start of `name` in `dir` that may not run fails
/// with: `INVALID_ARGS` for a package, which starts only by a name ending
/// in `.mika` (MIKSPEC-0101.R46), and `denied` otherwise.
async fn refused(dir: &NodeAsyncClient, name: &str, denied: Status, reactor: &Reactor) -> Status {
    if denied != Status::AccessDenied {
        return denied;
    }

    let Ok(file) = namespace::open(dir, name, OpenFlags(0), 0, Rights::READ, reactor).await else {
        return denied;
    };
    let magic = mikros_mika::format::MAGIC;
    match file.read(0, magic.len() as u32).await {
        Ok(Ok(r)) if r.data == magic => Status::InvalidArgs,
        _ => denied,
    }
}

/// The response of a call to a file system server, or the status a
/// start fails with.
fn reply<T>(
    r: Result<
        Result<T, mikros_rt::interfaces::mikros::fs::Error>,
        mikros_rt::interfaces::__midl::Error,
    >,
) -> Result<T, Status> {
    match r {
        Ok(Ok(r)) => Ok(r),

        Ok(Err(e)) => Err(namespace::status(e)),
        Err(_) => Err(Status::Internal),
    }
}

/// Maps the first `size` bytes of the file's memory object `memory`
/// read-only into the process manager's process `own`.
fn map_file(own: Handle, memory: OwnedHandle, size: u64) -> Result<Mapped, Status> {
    let len = size.max(1).next_multiple_of(PAGE_SIZE);
    let mut at = 0;
    // SAFETY: the out pointer is valid; the kernel picks a free range.
    check(unsafe { sys::vm_map(own, PERM_READ, 0, memory.raw(), 0, len, &mut at) })?;

    Ok(Mapped {
        memory,
        at,
        size,
        len,
        own,
    })
}

/// Maps `program` into `process`.
fn load_image(fs: &Rc<Fs>, process: Handle, program: &Program) -> Result<Image, Status> {
    let private = |offset: u64, len: u64| {
        let range = match program {
            Program::Boot(executable) => fs.private_range(executable, offset, len),
            Program::File { file, .. } => file.private_range(offset, len),
        };
        range
            .map(OwnedHandle::into_raw)
            .map_err(mikros_loader::Error::Status)
    };

    let shared = match program {
        Program::Boot(executable) => executable.shared.raw(),
        Program::File { file, .. } => file.memory.raw(),
    };

    let image = mikros_loader::Image {
        file: program.file(),
        shared,
        private: &private,
    };
    let loaded = mikros_loader::load(process, &image).map_err(loading)?;

    Ok(Image {
        base: loaded.base,
        entry: loaded.entry,
        phdr: loaded.phdr,
        phnum: loaded.phnum,
        dynamic: loaded.interpreter.is_some(),
        code: loaded.code,
    })
}

/// Where a program is looked for: in `first`, when given, for a path
/// under `/system`, and then in `then`, the spawner's programs.
#[derive(Clone, Copy)]
pub struct Lookup<'a> {
    pub first: Option<&'a Programs>,
    pub then: &'a Programs,
    /// Whether `first` holds every path, not only those under `/system`:
    /// a portable app's program comes from its own namespace.
    pub everywhere: bool,
}

/// The program that the absolute `path` names: in `lookup.first`, when
/// given and `path` is under `/system`, and when it does not exist there, in
/// `lookup.then`, as `resolve` finds it.
async fn resolve_first(
    fs: &Rc<Fs>,
    lookup: Lookup<'_>,
    own: Handle,
    path: &str,
    reactor: &Reactor,
) -> Result<Program, Status> {
    let under_system = path::normalize(path).is_some_and(|p| p.starts_with("/system/"));

    if let Some(first) = lookup.first.filter(|_| lookup.everywhere || under_system) {
        match resolve(fs, first, own, path, reactor).await {
            Err(Status::NotFound) => {}
            found => return found,
        }
    }
    resolve(fs, lookup.then, own, path, reactor).await
}

/// Loads the program that the absolute `path` names where `lookup` says
/// (`resolve_first`), or for a script the interpreter that its first line
/// names, found the same way, into a new process
/// charged to `budget`, and starts it with
/// a new bootstrap channel: at the entry of the dynamic linker, which is
/// loaded from the same namespace, when the program names one, and at
/// its own entry otherwise. `own` is the process manager's process. For
/// a script, it also returns the arguments that come before the script's
/// path: the interpreter's path, and the line's argument when it has one.
/// A file that is neither fails with `NOT_SUPPORTED`, and so does an
/// interpreter that is not native; a missing one with `NOT_FOUND`.
pub async fn load(
    fs: &Rc<Fs>,
    lookup: Lookup<'_>,
    own: Handle,
    reactor: &Reactor,
    budget: Handle,
    path: &str,
    name: &str,
) -> Result<(Started, Option<Vec<String>>), Status> {
    let mut executable = resolve_first(fs, lookup, own, path, reactor).await?;

    // A package starts only as one, by a name ending in `.mika`
    // (MIKSPEC-0101.R46).
    if executable.file().starts_with(mikros_mika::format::MAGIC) {
        return Err(Status::InvalidArgs);
    }
    let mut interpreted = None;

    if !native(executable.file()) {
        let (interpreter, argument) =
            script_line(executable.file())?.ok_or(Status::NotSupported)?;
        let program = resolve_first(fs, lookup, own, &interpreter, reactor).await?;
        if !native(program.file()) {
            return Err(Status::NotSupported);
        }
        executable = program;
        interpreted = Some(core::iter::once(interpreter).chain(argument).collect());
    }

    // An application makes system calls only through the dynamic linker,
    // which is also the C library, so one that has none is refused.
    let application = !executable.system();
    if application && !mikros_loader::is_dynamic(executable.file()).map_err(loading)? {
        return Err(Status::NotSupported);
    }
    let mut process = 0;
    // SAFETY: the pointers describe `name` and `process`.
    check(unsafe { sys::process_create(budget, name.as_ptr(), name.len() as u64, &mut process) })?;

    // SAFETY: the handle was just created for us.
    let process = unsafe { OwnedHandle::from_raw(process) };
    let loaded = load_image(fs, process.raw(), &executable)?;

    // The loader accepts only the one dynamic linker.
    let (entry, interpreter_base) = if loaded.dynamic {
        let path = core::str::from_utf8(mikros_loader::INTERPRETER).expect("an ASCII path");
        let linker = resolve_first(fs, lookup, own, path, reactor).await?;
        let linked = load_image(fs, process.raw(), &linker)?;
        // The dynamic linker is not itself linked dynamically.
        if linked.dynamic {
            return Err(Status::InvalidArgs);
        }

        if application {
            let (start, len) = linked.code.ok_or(Status::InvalidArgs)?;
            // SAFETY: the call takes no pointers.
            check(unsafe { sys::process_set_syscall_gate(process.raw(), start, len) })?;
        }
        (linked.entry, linked.base)
    } else {
        (loaded.entry, 0)
    };
    let top = mikros_loader::stack(process.raw()).map_err(loading)?;
    let mut thread = 0;

    // SAFETY: the pointers describe `name` and `thread`.
    check(unsafe {
        sys::thread_create(process.raw(), name.as_ptr(), name.len() as u64, &mut thread)
    })?;
    // SAFETY: the handle was just created for us.
    let thread = unsafe { OwnedHandle::from_raw(thread) };
    let (ours, theirs) = endpoints::<Bootstrap>().map_err(|_| Status::NoResources)?;
    let theirs = theirs.into_handle();
    // SAFETY: the call takes no pointers.
    check(unsafe { sys::process_start(process.raw(), thread.raw(), entry, top, theirs.raw(), 0) })?;
    // The handle moved into the new process's table.
    let _ = theirs.into_raw();

    Ok((
        Started {
            process,
            thread,
            bootstrap: BootstrapClient::new(ours),
            base: loaded.base,

            phdr: loaded.phdr,
            phnum: loaded.phnum,
            interpreter_base,
        },
        interpreted,
    ))
}

/// The `arguments` memory object: the argument and environment counts,
/// then each argument NUL-terminated. There is no environment yet.
pub fn arguments(args: &[&str]) -> Result<OwnedHandle, Status> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(args.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    for arg in args {
        bytes.extend_from_slice(arg.as_bytes());
        bytes.push(0);
    }
    memory(&bytes)
}

/// A new memory object holding `bytes`.
fn memory(bytes: &[u8]) -> Result<OwnedHandle, Status> {
    let mut mem = 0;
    let size = (bytes.len() as u64).next_multiple_of(PAGE_SIZE);
    // SAFETY: the out pointer is valid for the call.
    check(unsafe { sys::mem_create(size, 0, &mut mem) })?;
    // SAFETY: the handle was just created for us.
    let mem = unsafe { OwnedHandle::from_raw(mem) };
    // SAFETY: the pointer describes `bytes`.
    check(unsafe { sys::mem_write(mem.raw(), 0, bytes.as_ptr(), bytes.len() as u64) })?;
    Ok(mem)
}

/// The `arguments` memory object `arguments` with `TMPDIR` set to `/tmp`
/// in its environment (MIKSPEC-0050.R43): a new object, in which the
/// variable replaces any `TMPDIR` the environment had. An object that
/// does not hold as many strings as it counts is given as it is.
pub fn with_tmpdir(arguments: OwnedHandle) -> Result<OwnedHandle, Status> {
    let bytes = read_arguments(&arguments)?;
    match set_tmpdir(&bytes) {
        Some(encoded) => memory(&encoded),
        None => Ok(arguments),
    }
}

/// The `arguments` memory object `arguments` with each of `variables` set
/// in its environment, replacing a variable of that name it had. An
/// object that does not hold as many strings as it counts is given as it
/// is.
pub fn with_variables(
    arguments: OwnedHandle,
    variables: &[(&str, &str)],
) -> Result<OwnedHandle, Status> {
    let bytes = read_arguments(&arguments)?;
    let Some((args, env)) = decode(&bytes) else {
        return Ok(arguments);
    };

    let set: Vec<Vec<u8>> = variables
        .iter()
        .map(|(name, value)| format!("{name}={value}").into_bytes())
        .collect();

    let env: Vec<&[u8]> = env
        .into_iter()
        .filter(|var| {
            !variables.iter().any(|(name, _)| {
                var.strip_prefix(name.as_bytes())
                    .is_some_and(|r| r.starts_with(b"="))
            })
        })
        .chain(set.iter().map(Vec::as_slice))
        .collect();
    memory(&encode(&args, &env))
}

/// The `arguments` memory object `arguments` for the interpreter of the
/// script `script`: `before`, the script's path, and the arguments after
/// the first (MIKSPEC-0034.R44). `INVALID_ARGS` when the object does not
/// hold as many strings as it counts.
pub fn with_interpreter(
    arguments: OwnedHandle,
    before: &[String],
    script: &str,
) -> Result<OwnedHandle, Status> {
    let bytes = read_arguments(&arguments)?;

    let (args, env) = decode(&bytes).ok_or(Status::InvalidArgs)?;
    let args: Vec<&[u8]> = before
        .iter()
        .map(|a| a.as_bytes())
        .chain([script.as_bytes()])
        .chain(args.into_iter().skip(1))
        .collect();
    memory(&encode(&args, &env))
}

/// The bytes of the `arguments` memory object `arguments`, at most
/// `ARGUMENTS_MAX` of them.
fn read_arguments(arguments: &OwnedHandle) -> Result<Vec<u8>, Status> {
    let mut record = [0u8; 0x18];
    let mut len = 0;

    // SAFETY: the pointers describe `record` and `len`.
    check(unsafe {
        sys::object_get_info(
            arguments.raw(),
            INFO_MEMORY,
            record.as_mut_ptr(),
            record.len() as u64,
            &mut len,
        )
    })?;

    let mut size = [0; 8];
    size.copy_from_slice(&record[..8]);
    let size = u64::from_le_bytes(size).min(ARGUMENTS_MAX);
    let mut bytes = alloc::vec![0u8; size as usize];
    // SAFETY: the pointer describes `bytes`.
    check(unsafe { sys::mem_read(arguments.raw(), 0, bytes.as_mut_ptr(), size) })?;
    Ok(bytes)
}

/// Strings of an `arguments` memory object.
type Strings<'a> = Vec<&'a [u8]>;

/// The arguments and the environment that the encoded `bytes` hold, or
/// `None` when they hold fewer strings than they count.
fn decode(bytes: &[u8]) -> Option<(Strings<'_>, Strings<'_>)> {
    let count = |at: usize| -> Option<usize> {
        let mut word = [0; 4];
        word.copy_from_slice(bytes.get(at..at + 4)?);
        Some(u32::from_le_bytes(word) as usize)
    };
    let (argc, envc) = (count(0)?, count(4)?);

    let mut rest = bytes.get(8..)?;
    let mut strings: Vec<&[u8]> = Vec::new();
    for _ in 0..argc + envc {
        let end = rest.iter().position(|&b| b == 0)?;
        strings.push(&rest[..end]);
        rest = &rest[end + 1..];
    }
    let env = strings.split_off(argc);
    Some((strings, env))
}

/// `args` and `env` encoded as the `arguments` memory object holds them.
fn encode(args: &[&[u8]], env: &[&[u8]]) -> Vec<u8> {
    let mut encoded = Vec::new();
    encoded.extend_from_slice(&(args.len() as u32).to_le_bytes());
    encoded.extend_from_slice(&(env.len() as u32).to_le_bytes());
    for string in args.iter().chain(env) {
        encoded.extend_from_slice(string);
        encoded.push(0);
    }
    encoded
}

/// The encoded arguments `bytes` with `TMPDIR=/tmp` as the last string of
/// the environment and no other `TMPDIR`, or `None` when they hold fewer
/// strings than they count.
fn set_tmpdir(bytes: &[u8]) -> Option<Vec<u8>> {
    let (args, env) = decode(bytes)?;
    let env: Vec<&[u8]> = env
        .into_iter()
        .filter(|var| !var.starts_with(b"TMPDIR="))
        .chain([&TMPDIR[..]])
        .collect();
    Some(encode(&args, &env))
}

/// What the startup transfer of a process carries besides its loaded
/// program.
pub struct Transfer {
    pub pid: u32,
    pub parent: u32,
    pub user: u32,

    pub app_id: String,
    /// The `arguments` memory object.
    pub arguments: OwnedHandle,
    pub handles: Vec<StartupHandle>,
    pub launcher: ClientEnd<Launcher>,
    pub directory: ClientEnd<Directory>,
    pub clock_page: Handle,

    /// The time page, when the time service gave it.
    pub time_page: Option<Handle>,
    /// The namespace's entries.
    pub namespace: Vec<NamespaceEntry>,
    /// The folder the program starts in.
    pub working_directory: String,

    /// The program's file creation mask.
    pub umask: u32,
    /// The path the executable was found at, and the folder of its
    /// package, in the process's namespace.
    pub program: String,
    pub bundle: Option<String>,
}

impl Started {
    /// Sends `Begin`, the `Handles` and `Namespace` batches of
    /// `transfer`, but not `Complete`.
    pub fn send(&self, transfer: Transfer) -> Result<(), Status> {
        let sent = |r: Result<(), _>| r.map_err(|_| Status::PeerClosed);
        let namespace = transfer.namespace;

        let header = StartupHeader {
            version: VERSION,
            pid: transfer.pid,
            parent: transfer.parent,
            user: transfer.user,
            app_id: transfer.app_id,

            bundle: transfer.bundle,
            arguments: transfer.arguments,
            handle_count: transfer.handles.len() as u32,
            namespace_count: namespace.len() as u32,
            process: same(&self.process)?,
            thread: same(&self.thread)?,
            launcher: transfer.launcher,

            directory: transfer.directory,
            time_page: transfer
                .time_page
                .map(|page| duplicate(page, TRANSFER | READ | MAP | INSPECT))
                .transpose()?,
            clock_page: duplicate(transfer.clock_page, TRANSFER | READ | MAP | INSPECT)?,
            program_base: self.base,

            program_phdr: self.phdr,
            program_phnum: self.phnum,
            interpreter_base: self.interpreter_base,
            working_directory: transfer.working_directory,
            umask: transfer.umask,
            program: transfer.program,
        };

        sent(self.bootstrap.begin(header))?;
        let mut handles = transfer.handles;
        let mut offset = 0;
        while !handles.is_empty() {
            let rest = handles.split_off(handles.len().min(BATCH_MAX));
            let batch = core::mem::replace(&mut handles, rest);
            let count = batch.len() as u32;
            sent(self.bootstrap.handles(offset, batch))?;
            offset += count;
        }
        sent(self.bootstrap.namespace(0, namespace))
    }

    /// Sends `Complete`, after which the process enters its program.
    pub fn complete(&self) -> Result<(), Status> {
        self.bootstrap.complete().map_err(|_| Status::PeerClosed)
    }
}

/// A connection to the root of `fs` with `READ` and `EXECUTE`.
pub fn root(fs: &Rc<Fs>) -> Result<ClientEnd<Node>, Status> {
    let (client, server) = endpoints::<Node>().map_err(|_| Status::NoResources)?;
    fs.serve_root(server, Rights::READ | Rights::EXECUTE);
    Ok(client)
}
