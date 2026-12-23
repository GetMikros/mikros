//! The system that msh's library runs on: files and folders through
//! std, programs started with `std::process::Command` and joined by
//! pipes, and, in an interactive shell, each pipeline in a process group
//! of its own, in the terminal's foreground unless it runs in the
//! background. What completion runs goes in a process group of its own
//! that never has the terminal, and is killed at its deadline. The names
//! of the system's things come from their services, through
//! `mikros-command`.

use crate::ast::{RedirectionKind, Thing};
use crate::eval::glob::Folders;
use crate::eval::{Input, Program, Ran, Run, Stream, System};
use crate::jobs::{Ended, Jobs, Lookup, State};
use crate::program::report;
use crate::program::sys::{self, Change};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Why a run of completion failed when it reached its deadline.
const TOO_LONG: &str = "took longer than completion allows";

/// How each process of a started pipeline ended, in order, once it did.
struct Started {
    pids: Vec<i32>,
    ended: Vec<Option<Ended>>,
}

pub struct Os {
    /// Whether pipelines run in process groups of their own, as an
    /// interactive shell's do.
    job_control: bool,
    /// The shell's process group, which takes the terminal back after a
    /// job in the foreground.
    group: i32,
    jobs: Jobs,
    started: BTreeMap<usize, Started>,
}

/// `e` as an error message, without the error number.
pub fn reason(e: &io::Error) -> String {
    let text = e.to_string();
    let text = match text.find(" (os error") {
        Some(at) => &text[..at],
        None => &text,
    };

    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn file_error(path: &str, e: io::Error) -> String {
    format!("{path}: {}", reason(&e))
}

/// A copy of standard stream `fd` of a program, the shell's own when
/// it has none of its own.
fn copy(own: &Option<OwnedFd>, fd: i32) -> Result<OwnedFd, String> {
    let copied = match own {
        Some(own) => own.try_clone(),
        None if fd == 1 => io::stdout().as_fd().try_clone_to_owned(),
        None => io::stderr().as_fd().try_clone_to_owned(),
    };
    copied.map_err(|e| reason(&e))
}

fn stdio(fd: Option<OwnedFd>) -> Stdio {
    fd.map_or_else(Stdio::inherit, Stdio::from)
}

fn pipe() -> Result<(OwnedFd, OwnedFd), String> {
    let (reader, writer) = io::pipe().map_err(|e| reason(&e))?;
    Ok((reader.into(), writer.into()))
}

impl Os {
    pub fn new(job_control: bool) -> Os {
        Os {
            job_control,
            group: sys::group(),
            jobs: Jobs::new(),
            started: BTreeMap::new(),
        }
    }

    /// Starts `program` with standard input `stdin`, output `stdout` and
    /// error `stderr`, the shell's for `None`, and its redirections, in
    /// process group `group`, or in a new one for 0, and gives its
    /// process ID.
    fn start(
        &self,
        program: &Program,
        stdin: Option<OwnedFd>,
        stdout: Option<OwnedFd>,
        stderr: Option<OwnedFd>,
        group: i32,
    ) -> Result<i32, String> {
        let mut ends = [stdin, stdout, stderr];

        for (kind, target) in &program.redirections {
            let opened = |file: io::Result<File>| match file {
                Ok(file) => Ok(Some(OwnedFd::from(file))),
                Err(e) => Err(file_error(target, e)),
            };

            match kind {
                RedirectionKind::Input => ends[0] = opened(File::open(target))?,
                RedirectionKind::Output => ends[1] = opened(File::create(target))?,
                RedirectionKind::Append => {
                    let file = OpenOptions::new().append(true).create(true).open(target);
                    ends[1] = opened(file)?;
                }
                RedirectionKind::Error => ends[2] = opened(File::create(target))?,

                RedirectionKind::ErrorAppend => {
                    let file = OpenOptions::new().append(true).create(true).open(target);
                    ends[2] = opened(file)?;
                }
                RedirectionKind::ErrorToOutput => ends[2] = Some(copy(&ends[1], 1)?),
                RedirectionKind::OutputToError => ends[1] = Some(copy(&ends[2], 2)?),
            }
        }

        let [stdin, stdout, stderr] = ends;
        let mut command = Command::new(&program.path);
        if let Some((name, args)) = program.args.split_first() {
            command.arg0(name).args(args);
        }
        command
            .env_clear()
            .envs(program.environment.iter().map(|(k, v)| (k, v)))
            .stdin(stdio(stdin))
            .stdout(stdio(stdout))
            .stderr(stdio(stderr));

        let child = command.spawn().map_err(|e| file_error(&program.path, e))?;
        let pid = child.id() as i32;
        if self.job_control {
            // The program may have ended already, which is no failure.
            let _ = sys::set_group(pid, if group == 0 { pid } else { group });
        }
        Ok(pid)
    }

    /// Runs `run` for completion until `deadline`: its programs read its
    /// input, or nothing, in a process group of their own that never has
    /// the terminal and in no job, and what they write to their error
    /// stream is dropped. Once the deadline passes they are killed, and
    /// the run fails.
    fn run_until(&mut self, run: Run, deadline: Instant) -> Result<Ran, String> {
        let bytes = match run.input {
            Input::Bytes(bytes) => bytes,
            Input::Inherit => Vec::new(),
        };
        let (reader, writer) = pipe()?;

        thread::spawn(move || {
            let _ = File::from(writer).write_all(&bytes);
        });
        let (errors, errors_writer) = pipe()?;
        thread::spawn(move || {
            let _ = io::copy(&mut File::from(errors), &mut io::sink());
        });
        let mut input = Some(reader);
        let mut output = None;
        let mut pids: Vec<i32> = Vec::new();
        let count = run.programs.len();

        for (i, program) in run.programs.iter().enumerate() {
            let stdin = input.take();
            let started = pipe().and_then(|(reader, writer)| {
                let stderr = errors_writer.try_clone().map_err(|e| reason(&e))?;
                match i + 1 < count {
                    true => input = Some(reader),
                    false => output = Some(reader),
                }
                let group = pids.first().copied().unwrap_or(0);
                self.start(program, stdin, Some(writer), Some(stderr), group)
            });

            match started {
                Ok(pid) => {
                    let group = pids.first().copied().unwrap_or(pid);
                    let _ = sys::set_group(pid, group);
                    pids.push(pid);
                }

                Err(e) => {
                    let ended = vec![None; pids.len()];
                    kill_all(&pids, &ended);
                    return Err(e);
                }
            }
        }

        drop(errors_writer);
        let (sender, receiver) = mpsc::channel();
        if let Some(fd) = output {
            thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = File::from(fd).read_to_end(&mut bytes);
                let _ = sender.send(bytes);
            });
        }
        let mut ended: Vec<Option<Ended>> = vec![None; pids.len()];

        while ended.iter().any(Option::is_none) {
            if Instant::now() >= deadline {
                kill_all(&pids, &ended);
                return Err(TOO_LONG.into());
            }

            for (at, &pid) in pids.iter().enumerate() {
                if ended[at].is_some() {
                    continue;
                }

                match sys::wait(pid, false) {
                    Ok(Some((_, Change::Exited(code)))) => ended[at] = Some(Ended::Exited(code)),
                    Ok(Some((_, Change::Signaled(signal)))) => {
                        ended[at] = Some(Ended::Signaled(signal))
                    }
                    Ok(Some((_, Change::Stopped(_)))) | Ok(None) => {}

                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    // It was waited for already: it cannot be followed.
                    Err(_) => ended[at] = Some(Ended::Signaled(sys::SIGKILL)),
                }
            }
            thread::sleep(Duration::from_millis(5));
        }

        let left = deadline.saturating_duration_since(Instant::now());
        let output = receiver.recv_timeout(left).map_err(|_| TOO_LONG)?;
        Ok(Ran {
            ended: ended.into_iter().flatten().collect(),
            output,
        })
    }

    /// Records that process `pid` changed as `change`.
    fn changed(&mut self, pid: i32, change: Change) {
        let ended = match change {
            Change::Stopped(signal) => {
                self.jobs.stopped(pid, signal);
                return;
            }
            Change::Exited(code) => Ended::Exited(code),
            Change::Signaled(signal) => Ended::Signaled(signal),
        };

        let Some(number) = self.jobs.of_process(pid) else {
            return;
        };
        let Some(started) = self.started.get_mut(&number) else {
            return;
        };

        let Some(at) = started.pids.iter().position(|&p| p == pid) else {
            return;
        };
        started.ended[at] = Some(ended);
        let last = at + 1 == started.pids.len();
        self.jobs.ended(pid, ended, last);
    }

    /// Waits until job `number` ended or stopped, and gives how each of
    /// its processes ended, or nothing when it stopped.
    fn wait_for(&mut self, number: usize) -> Vec<Ended> {
        loop {
            let Some(job) = self.jobs.get(number) else {
                return Vec::new();
            };
            match job.state {
                State::Running => {}
                State::Stopped(_) => return Vec::new(),
                State::Done(_) => break,
            }

            let Some(&pid) = job.running.first() else {
                break;
            };
            match sys::wait(pid, true) {
                Ok(Some((pid, change))) => self.changed(pid, change),
                Ok(None) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // It was waited for already: the job cannot be followed.
                Err(_) => self.changed(pid, Change::Signaled(sys::SIGKILL)),
            }
        }

        self.jobs.remove(number);
        let started = self.started.remove(&number);
        started.map_or_else(Vec::new, |s| s.ended.into_iter().flatten().collect())
    }

    /// Runs job `number` in the foreground, continued first when
    /// `resume` says so, until it ends or stops, then takes the terminal
    /// back, and reports the job when it stopped.
    fn foreground(&mut self, number: usize, resume: bool) -> Vec<Ended> {
        let group = self.jobs.get(number).map(|j| j.group);
        if let (true, Some(group)) = (self.job_control, group)
            && sys::set_foreground(group).is_ok()
        {
            report::foreground();
        }
        if resume {
            // Processes that ended meanwhile are waited for below.
            let _ = self.signal_job(number, sys::SIGCONT);
        }

        let ended = self.wait_for(number);
        if self.job_control {
            let _ = sys::set_foreground(self.group);
        }
        if let Some(job) = self.jobs.get(number) {
            let line = format!("\n{}\n", self.jobs.report(job));
            self.write(Stream::Error, line.as_bytes());
        }
        ended
    }

    /// Sends `signal` to every process of job `number` still running.
    fn signal_job(&self, number: usize, signal: i32) -> io::Result<()> {
        let Some(job) = self.jobs.get(number) else {
            return Ok(());
        };

        match self.job_control {
            true => sys::send(-job.group, signal),
            false => job
                .running
                .iter()
                .try_for_each(|&pid| sys::send(pid, signal)),
        }
    }

    fn find_job(&self, id: &str) -> Result<usize, String> {
        self.jobs.find(id).map_err(|e| match e {
            Lookup::Invalid => format!("{id}: not a job ID"),
            Lookup::NoSuchJob => format!("{id}: no such job"),
            Lookup::Ambiguous => format!("{id}: more than one job matches"),
        })
    }

    /// Notes the jobs that ended or stopped meanwhile, without waiting.
    fn poll(&mut self) {
        while let Ok(Some((pid, change))) = sys::wait(-1, false) {
            self.changed(pid, change);
        }
    }

    /// The lines that report the jobs that ended since the last report,
    /// which are then forgotten.
    pub fn finished(&mut self) -> Vec<String> {
        self.poll();
        let lines = self
            .jobs
            .all()
            .filter(|j| matches!(j.state, State::Done(_)))
            .map(|j| self.jobs.report(j).to_string())
            .collect();

        for job in self.jobs.remove_done() {
            self.started.remove(&job.number);
        }
        lines
    }
}

/// Kills the processes `pids` of a run of completion that have not
/// `ended`, with the rest of their group while its leader is not waited
/// for, and waits for them.
fn kill_all(pids: &[i32], ended: &[Option<Ended>]) {
    if let (Some(&leader), Some(None)) = (pids.first(), ended.first()) {
        let _ = sys::send(-leader, sys::SIGKILL);
    }

    for (&pid, ended) in pids.iter().zip(ended) {
        if ended.is_none() {
            let _ = sys::send(pid, sys::SIGKILL);
            let _ = sys::wait(pid, true);
        }
    }
}

/// The names in the folder at `path`, each with whether it is a folder.
fn read_entries(path: &str) -> Option<Vec<(String, bool)>> {
    let mut entries = Vec::new();

    for entry in fs::read_dir(path).ok()?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };

        let folder = match entry.file_type() {
            Ok(t) if t.is_symlink() => entry.path().is_dir(),
            Ok(t) => t.is_dir(),
            Err(_) => false,
        };
        entries.push((name, folder));
    }
    Some(entries)
}

impl Folders for Os {
    fn entries(&self, path: &str) -> Option<Vec<(String, bool)>> {
        read_entries(path)
    }
}

/// The file system, as the shell's thread that lists folders for
/// suggestions reads it.
pub struct Disk;

impl crate::eval::listings::Disk for Disk {
    fn modified(&self, path: &str) -> Option<std::time::SystemTime> {
        fs::metadata(path).ok()?.modified().ok()
    }

    fn entries(&self, path: &str) -> Option<Vec<(String, bool)>> {
        read_entries(path)
    }

    fn runnable(&self, path: &str) -> bool {
        fs::metadata(path).is_ok_and(|m| !m.is_dir()) && sys::may_run(path)
    }
}

impl System for Os {
    fn current_dir(&self) -> String {
        std::env::current_dir().map_or_else(|_| "/".into(), |p| p.to_string_lossy().into_owned())
    }

    fn set_current_dir(&mut self, path: &str) -> Result<(), String> {
        std::env::set_current_dir(path).map_err(|e| file_error(path, e))
    }

    fn read_file(&self, path: &str) -> Result<String, String> {
        fs::read_to_string(path).map_err(|e| file_error(path, e))
    }

    fn write_file(&mut self, path: &str, bytes: &[u8], append: bool) -> Result<(), String> {
        let mut options = OpenOptions::new();
        options.create(true);
        match append {
            true => options.append(true),
            false => options.write(true).truncate(true),
        };
        options
            .open(path)
            .and_then(|mut file| file.write_all(bytes))
            .map_err(|e| file_error(path, e))
    }

    fn executable(&self, path: &str) -> Option<bool> {
        let metadata = fs::metadata(path).ok()?;
        Some(!metadata.is_dir() && sys::may_run(path))
    }

    fn modified(&self, path: &str) -> Option<std::time::SystemTime> {
        fs::metadata(path).ok()?.modified().ok()
    }

    fn home_of(&self, name: &str) -> Option<String> {
        sys::home_of(name)
    }

    fn run(&mut self, run: Run) -> Result<Ran, String> {
        if let Some(deadline) = run.deadline {
            return self.run_until(run, deadline);
        }
        let mut input = None;
        let mut feeder = None;

        if let Input::Bytes(bytes) = run.input {
            let (reader, writer) = pipe()?;
            input = Some(reader);
            feeder = Some(thread::spawn(move || {
                let _ = File::from(writer).write_all(&bytes);
            }));
        }
        let mut output = None;
        let mut pids = Vec::new();
        let count = run.programs.len();

        for (i, program) in run.programs.iter().enumerate() {
            let stdin = input.take();
            let stdout = if i + 1 < count || run.capture {
                let (reader, writer) = pipe()?;
                match i + 1 < count {
                    true => input = Some(reader),
                    false => output = Some(reader),
                }
                Some(writer)
            } else {
                None
            };

            let group = pids.first().copied().unwrap_or(0);
            match self.start(program, stdin, stdout, None, group) {
                Ok(pid) => pids.push(pid),
                Err(e) => {
                    for &pid in &pids {
                        let _ = sys::send(pid, sys::SIGKILL);
                        let _ = sys::wait(pid, true);
                    }
                    return Err(e);
                }
            }
        }

        let reader = output.map(|fd| {
            thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = File::from(fd).read_to_end(&mut bytes);
                bytes
            })
        });

        let number = self.jobs.add(pids[0], pids.clone(), &run.text);
        let ended = vec![None; pids.len()];
        self.started.insert(number, Started { pids, ended });
        if run.background {
            return Ok(Ran::default());
        }

        let ended = self.foreground(number, false);
        // A job that stopped may still read its input and write its
        // output.
        let mut output = Vec::new();

        if !ended.is_empty() {
            if let Some(feeder) = feeder {
                let _ = feeder.join();
            }
            if let Some(reader) = reader {
                output = reader.join().unwrap_or_default();
            }
        }
        Ok(Ran { ended, output })
    }

    fn write(&mut self, stream: Stream, bytes: &[u8]) {
        let _ = match stream {
            Stream::Output => io::stdout()
                .lock()
                .write_all(bytes)
                .and(io::stdout().flush()),
            Stream::Error => io::stderr().lock().write_all(bytes),
        };
    }

    fn jobs(&mut self) -> Vec<String> {
        self.poll();
        let lines = self
            .jobs
            .all()
            .map(|j| self.jobs.report(j).to_string())
            .collect();
        for job in self.jobs.remove_done() {
            self.started.remove(&job.number);
        }
        lines
    }

    fn resume(&mut self, id: &str, foreground: bool) -> Result<Ran, String> {
        self.poll();
        let number = self.find_job(id)?;

        if matches!(self.jobs.get(number).map(|j| j.state), Some(State::Done(_))) {
            if !foreground {
                return Err(format!("{id}: the job has ended"));
            }
            // `fg` of a job that ended meanwhile gives how it ended.
            self.jobs.remove(number);
            let started = self.started.remove(&number);
            return Ok(Ran {
                ended: started.map_or_else(Vec::new, |s| s.ended.into_iter().flatten().collect()),
                output: Vec::new(),
            });
        }

        self.jobs.make_current(number);
        self.jobs.continued(number);
        let ended = match foreground {
            true => self.foreground(number, true),
            false => {
                self.signal_job(number, sys::SIGCONT)
                    .map_err(|e| reason(&e))?;
                Vec::new()
            }
        };

        Ok(Ran {
            ended,
            output: Vec::new(),
        })
    }

    fn kill(&mut self, target: &str, signal: i32) -> Result<(), String> {
        let sent = match target.starts_with('%') {
            true => self.signal_job(self.find_job(target)?, signal),
            false => match target.parse() {
                Ok(pid) => sys::send(pid, signal),
                Err(_) => return Err("not a job or process ID".into()),
            },
        };
        sent.map_err(|e| reason(&e))
    }

    fn variable(&mut self, name: &str, set: bool) {
        if name == report::VARIABLE {
            report::variable(set);
        }
    }

    fn sourcing(&mut self, entered: bool) {
        report::sourcing(entered);
    }

    fn things(&self, thing: Thing) -> Vec<String> {
        use mikros_command::{Directory, Thing as Kind};
        let kind = match thing {
            Thing::Service => Kind::Service,
            Thing::User => Kind::User,
            Thing::App => Kind::App,
            Thing::Permission => Kind::Permission,
            Thing::Volume => Kind::Volume,
            Thing::Device => Kind::Device,
        };

        match Directory::new(std::os::mikros::directory().as_raw_handle()) {
            Some(directory) => directory.names(kind),
            None => Vec::new(),
        }
    }

    fn exec(&mut self, program: Program) -> String {
        let mut command = Command::new(&program.path);
        if let Some((name, args)) = program.args.split_first() {
            command.arg0(name).args(args);
        }
        command
            .env_clear()
            .envs(program.environment.iter().map(|(k, v)| (k, v)));
        let e = command.exec();
        file_error(&program.path, e)
    }
}
