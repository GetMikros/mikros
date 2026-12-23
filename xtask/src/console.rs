//! The console runs: the test init serves `tests/console.img` with
//! `test=console`, or `tests/setup.img` with `test=setup`, on the test
//! machine. The session manager in that image starts the text console
//! and gives it the display and the keyboards, and the runner types
//! through the QEMU monitor. In the console run it types bob's login; in
//! the setup run, which starts with no user, it first answers the setup
//! program's questions to make the account ada, and then logs in as
//! ada. Before the login, at the prompt or in setup, the screen must
//! show the log above them; once the user is logged in, it must show the

//! session's text and no log, and while the runner holds Ctrl, Alt and
//! F12, the log on the whole screen. In the console run it then types a line that the session shell
//! reads; in the setup run, whose shell is msh, it first runs
//! global-check, which grants an app a folder and installs packages for
//! every user once ada allowed each with her password, then starts a job,
//! stops
//! it with Ctrl-Z, and has msh count its jobs, continue and kill the
//! job, check the host name that setup wrote and that it started in
//! ada's home, and exit with 7 when all of that worked. The test init stops
//! QEMU through `isa-debug-exit` once the run passed or failed.

use crate::build::{self, Kind};
use crate::markers::Marker;
use crate::qemu::MachineArgs;
use crate::{image, scenario};
use anyhow::{Context, Result, bail};
use std::fs;
use std::path::Path;
use std::process::ExitStatus;
use std::time::{Duration, Instant};

const SEAT: &str = "sessionmgr: gave the console the display";
const SETUP_DONE: &str = "sessionmgr: setup exited";
/// What the service manager logs once the console asked for setup's
/// terminal. Keys typed before it exists go to the login prompt that
/// follows setup, not to setup, and on a loaded host the terminal
/// service can start several seconds after the console got the display.
const SETUP_TERMINAL: &str = "started service termsvc";

/// What ada's msh runs first: global-check, which installs packages for
/// every user and exits with the number of the check that failed.
const GLOBAL_CHECK: &str = "g l o b a l minus c h e c k ret";
/// Then `if $status != 0 { exit (100 + $status) }`, which ends the
/// session with 100 more than that number.
const GLOBAL_STATUS: &str = "i f spc shift-4 s t a t u s spc shift-1 equal spc 0 spc \
     shift-bracket_left spc e x i t spc shift-9 1 0 0 spc shift-equal spc shift-4 s t a t u s \
     shift-0 spc shift-bracket_right ret";

/// What the service manager logs when the settings service ends by its own
/// exit after the stop, and not by the signal (MIKSPEC-0108.R19).
const SETTINGSVC_STOPPED: &str = "service settingsvc exited with code 0";

const GLOBAL_DONE: &str = "the service org.example.daemon.idle of a package was removed";
/// How many times the run's timeout the setup run may take. Its msh
/// session also pages with less, asks for authorization twelve times,
/// and runs global-check and files-c: in a debug
/// build under KVM the run takes about 600 s from boot to power-off,
/// which the test init allows 780 s, and a fuzz build is about 3.3 times
/// slower.
const SETUP_TIMES: u32 = 4;
const SETUP_TIMES_FUZZ: u32 = 6;

/// How many times longer than the pauses of the steps the runner waits in
/// a build of the kind `kind`: the pauses suit a debug build, and a fuzz
/// build, whose kernel checks every lock and calls the coverage hook in
/// every block, is about 3.3 times slower.
fn pace(kind: Kind) -> u32 {
    match kind {
        Kind::Fuzz => 4,
        _ => 1,
    }
}

/// How many times the run's timeout the setup run of a build of the kind
/// `kind` may take.
fn setup_times(kind: Kind) -> u32 {
    match kind {
        Kind::Fuzz => SETUP_TIMES_FUZZ,
        _ => SETUP_TIMES,
    }
}

/// How long the console has to open the devices it was given.
const SETTLE: Duration = Duration::from_secs(3);

/// How long the setup program has to ask its next question, and msh
/// to run a command.
const QUESTION: Duration = Duration::from_secs(1);

// What the runner types in ada's msh, each with what it then waits for:
// first, while msh keeps up with what is typed, `yes`, which writes
// without end, Ctrl-C, which must reach it while the console draws its
// output, and Ctrl-L, which clears the screen, so that what follows
// does not scroll the whole screen line by line, which is slow in a
// debug build; then `ls /system/bin | less`, Space, which
// shows its next screen, `/less` and Enter, which searches, `q` and
// `if $status != 0 { exit 10 }`.

// Then `power off`, Escape on the `[y/N]` question and
// `if $status != 1 { exit 11 }`, which records nothing, and
// `power restart`, `n` and `if $status != 1 { exit 12 }`, which refuse to
// power the machine off; then `sudo hostname` with ada's password and
// `if $status != 0 { exit 13 }`, and `sudo hostname` with a wrong one and
// `if $status != 1 { exit 14 }`.

// Then `if ((logs -n 3 | lines | len) != 3) { exit 15 }` with ada's
// password, which prints the last three records of the log; then
// `services stop idle-service`, `services start idle-service` and
// `services restart idle-service`, each with ada's password and
// `if $status != 0 { exit 16 }`, 17 and 18: the start succeeds only when
// the stopped service, which always restarts, stayed stopped; then
// `services restart settingsvc` with ada's password and
// `if $status != 0 { exit 21 }`, after which the runner waits for the
// service manager to log that the settings service exited with code 0, and
// not that it ended by a signal (MIKSPEC-0108.R19).

// Then `permissions allow system.example user.camera.use` with ada's
// password and `if $status != 0 { exit 19 }`; then `accounts add bob`,
// bob's password twice and ada's on the authorization screen, and
// `if $status != 0 { exit 20 }`.

// Then `spaw`, which Tab completes to `spawn-std `, and
// `sleep`, a job that runs until it is killed, Ctrl-Z, which stops it,
// `let n = (jobs | lines | len)`, `bg`, `kill %1`,
// `if (spawn-std hostname | lines).0 != 'box' { exit 1 }`,
// `if (pwd | lines).0 != '/users/ada' { exit 2 }`,
// `if ((history --folders | lines).0 !~ '/users/ada') { exit 3 }`,
// `cd /; cd ~ada; if ((pwd | lines).0 != '/users/ada') { exit 9 }`,
// which finds ada's home folder through the C library,
// `try { files-c . } catch e { exit 5 }`, which makes, changes and
// removes files in ada's home,

// `cd /; if ((print /*) !~ 'users') { exit 4 }` and
// `exit ($n + 6 + $status)`, which exits with 7 when msh listed the one
// job, the kill worked, the host name is the one setup wrote, msh
// started in ada's home, the history gives that home as the folder of
// its first entry, files-c's checks passed, and `/`, which no namespace
// entry covers, is a folder that lists `users`.

/// What the runner types in ada's msh, each with what it then waits for;
/// the comments above say what the keys do, in order.
#[rustfmt::skip]
const MSH_KEYS: [(&str, Then); 54] = [
    ("y e s ret", Then::Job),
    ("ctrl-c", Then::Prompt),
    ("ctrl-l", Then::Free),
    (
        "l s spc slash s y s t e m slash b i n spc shift-backslash spc l e s s ret",
        Then::Job,
    ),
    ("spc", Then::Typed),

    ("slash l e s s ret", Then::Typed),
    ("q", Then::Leave),
    (
        "i f spc shift-4 s t a t u s spc shift-1 equal spc 0 spc \
         shift-bracket_left spc e x i t spc 1 0 spc shift-bracket_right ret",
        Then::Line,
    ),
    ("p o w e r spc o f f ret", Then::Asks),
    ("esc", Then::Answer),

    (
        "i f spc shift-4 s t a t u s spc shift-1 equal spc 1 spc \
         shift-bracket_left spc e x i t spc 1 1 spc shift-bracket_right ret",
        Then::Line,
    ),
    ("p o w e r spc r e s t a r t ret", Then::Asks),
    ("n", Then::Answer),
    (
        "i f spc shift-4 s t a t u s spc shift-1 equal spc 1 spc \
         shift-bracket_left spc e x i t spc 1 2 spc shift-bracket_right ret",
        Then::Line,
    ),

    ("s u d o spc h o s t n a m e ret", Then::Asks),
    ("a d a minus p w ret", Then::Answer),
    (
        "i f spc shift-4 s t a t u s spc shift-1 equal spc 0 spc \
         shift-bracket_left spc e x i t spc 1 3 spc shift-bracket_right ret",
        Then::Line,
    ),
    ("s u d o spc h o s t n a m e ret", Then::Asks),
    ("w r o n g ret", Then::Answer),

    (
        "i f spc shift-4 s t a t u s spc shift-1 equal spc 1 spc \
         shift-bracket_left spc e x i t spc 1 4 spc shift-bracket_right ret",
        Then::Line,
    ),
    (
        "i f spc shift-9 shift-9 l o g s spc minus n spc 3 spc shift-backslash spc \
         l i n e s spc shift-backslash spc l e n shift-0 spc shift-1 equal spc 3 shift-0 spc \
         shift-bracket_left spc e x i t spc 1 5 spc shift-bracket_right ret",
        Then::Asks,
    ),
    ("a d a minus p w ret", Then::Answer),

    (
        "s e r v i c e s spc s t o p spc i d l e minus s e r v i c e ret",
        Then::Asks,
    ),
    ("a d a minus p w ret", Then::Answer),
    (
        "i f spc shift-4 s t a t u s spc shift-1 equal spc 0 spc \
         shift-bracket_left spc e x i t spc 1 6 spc shift-bracket_right ret",
        Then::Line,
    ),

    (
        "s e r v i c e s spc s t a r t spc i d l e minus s e r v i c e ret",
        Then::Asks,
    ),
    ("a d a minus p w ret", Then::Answer),
    (
        "i f spc shift-4 s t a t u s spc shift-1 equal spc 0 spc \
         shift-bracket_left spc e x i t spc 1 7 spc shift-bracket_right ret",
        Then::Line,
    ),

    (
        "s e r v i c e s spc r e s t a r t spc i d l e minus s e r v i c e ret",
        Then::Asks,
    ),
    ("a d a minus p w ret", Then::Answer),
    (
        "i f spc shift-4 s t a t u s spc shift-1 equal spc 0 spc \
         shift-bracket_left spc e x i t spc 1 8 spc shift-bracket_right ret",
        Then::Line,
    ),

    (
        "s e r v i c e s spc r e s t a r t spc s e t t i n g s v c ret",
        Then::Asks,
    ),
    ("a d a minus p w ret", Then::Answer),
    (
        "i f spc shift-4 s t a t u s spc shift-1 equal spc 0 spc \
         shift-bracket_left spc e x i t spc 2 1 spc shift-bracket_right ret",
        Then::Logs(SETTINGSVC_STOPPED),
    ),

    (
        "p e r m i s s i o n s spc a l l o w spc s y s t e m dot e x a m p l e spc \
         u s e r dot c a m e r a dot u s e ret",
        Then::Asks,
    ),
    ("a d a minus p w ret", Then::Answer),
    (
        "i f spc shift-4 s t a t u s spc shift-1 equal spc 0 spc \
         shift-bracket_left spc e x i t spc 1 9 spc shift-bracket_right ret",
        Then::Line,
    ),
    ("a c c o u n t s spc a d d spc b o b ret", Then::Job),

    ("b o b minus p w ret", Then::Typed),
    ("b o b minus p w ret", Then::Typed),
    ("a d a minus p w ret", Then::Late),
    (
        "i f spc shift-4 s t a t u s spc shift-1 equal spc 0 spc \
         shift-bracket_left spc e x i t spc 2 0 spc shift-bracket_right ret",
        Then::Line,
    ),
    ("s p a w tab s l e e p ret", Then::Job),
    ("ctrl-z", Then::Prompt),

    (
        "l e t spc n spc equal spc shift-9 j o b s spc shift-backslash spc \
         l i n e s spc shift-backslash spc l e n shift-0 ret",
        Then::Line,
    ),
    ("b g ret", Then::Line),
    ("k i l l spc shift-5 1 ret", Then::Line),

    (
        "i f spc shift-9 s p a w n minus s t d spc h o s t n a m e spc shift-backslash spc \
         l i n e s shift-0 dot 0 spc shift-1 equal spc apostrophe b o x apostrophe spc \
         shift-bracket_left spc e x i t spc 1 spc shift-bracket_right ret",
        Then::Line,
    ),
    (
        "i f spc shift-9 p w d spc shift-backslash spc l i n e s shift-0 dot 0 spc shift-1 equal spc \
         apostrophe slash u s e r s slash a d a apostrophe spc \
         shift-bracket_left spc e x i t spc 2 spc shift-bracket_right ret",
        Then::Line,
    ),

    (
        "i f spc shift-9 shift-9 h i s t o r y spc minus minus f o l d e r s spc \
         shift-backslash spc l i n e s shift-0 dot 0 spc shift-1 shift-grave_accent spc \
         apostrophe slash u s e r s slash a d a apostrophe shift-0 spc \
         shift-bracket_left spc e x i t spc 3 spc shift-bracket_right ret",
        Then::Line,
    ),

    (
        "c d spc slash semicolon spc c d spc shift-grave_accent a d a semicolon spc \
         i f spc shift-9 p w d spc shift-backslash spc l i n e s shift-0 dot 0 spc shift-1 equal spc \
         apostrophe slash u s e r s slash a d a apostrophe spc \
         shift-bracket_left spc e x i t spc 9 spc shift-bracket_right ret",
        Then::Line,
    ),
    (
        "t r y spc shift-bracket_left spc f i l e s minus c spc dot spc shift-bracket_right spc \
         c a t c h spc e spc shift-bracket_left spc e x i t spc 5 spc shift-bracket_right ret",
        Then::Line,
    ),

    (
        "c d spc slash semicolon spc i f spc shift-9 shift-9 p r i n t spc slash shift-8 shift-0 spc \
         shift-1 shift-grave_accent spc apostrophe u s e r s apostrophe shift-0 spc \
         shift-bracket_left spc e x i t spc 4 spc shift-bracket_right ret",
        Then::Line,
    ),
    (
        "e x i t spc shift-9 shift-4 n spc shift-equal spc 6 spc shift-equal spc \
         shift-4 s t a t u s shift-0 ret",
        Then::Last,
    ),
];

/// What an entry of what the runner types in ada's msh does, which says
/// what the runner waits for before it goes on, and with what: the records
/// of msh (MIKSPEC-0084.R73) and of the console (MIKSPEC-0067.R25), which
/// `markers` finds in the serial output (MIKSPEC-0023.R69).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    /// A line that runs to its end: msh reports it, and waits for the next.
    Line,
    /// Like `Line`, and then the runner waits for this record of the
    /// service manager in the serial output.
    Logs(&'static str),
    /// A line that starts a job that keeps the terminal.
    Job,
    /// A line that makes the console show the authorization screen.
    Asks,
    /// Keys that answer the screen that is shown, after which the line ends.
    Answer,
    /// Keys that answer a screen that is not shown yet: they wait for it.
    Late,
    /// A key to the job that makes msh wait for a line again.
    Prompt,
    /// A key to a pager, or text to a program that reads it, which need
    /// time to take what comes before.
    Typed,
    /// Like `Typed`, and then msh waits for a line again.
    Leave,
    /// Keys that msh takes in order and that nothing answers: Ctrl-L.
    Free,
    /// The last line, which ends the shell.
    Last,
}

/// How long a program or a pager has to take what was typed before.
const TAKE: Duration = Duration::from_secs(1);
/// How long the runner waits for a message that it needs, in a build that
/// is not slower (MIKSPEC-0023.R69).
const MARKER_BOUND: Duration = Duration::from_secs(60);

/// The line that sets `MSH_REPORT` in ada's msh, which msh does not
/// report, so that its next wait is `msh: ready 0`.
const REPORT_ON: &str = "e n v dot shift-m shift-s shift-h shift-minus shift-r shift-e shift-p \
     shift-o shift-r shift-t spc equal spc 1 ret";

/// What the runner does in a run, in order.
enum Step {
    /// Waits until the serial output holds the message that the marker
    /// describes.
    Expect(Marker),
    /// Waits until the serial output holds the line.
    Wait(&'static str),
    /// Waits as long.
    Sleep(Duration),
    /// Sends the monitor command `sendkey` for each key, each line ended
    /// by Enter.
    Keys(&'static str),

    /// Sends the monitor command `sendkey` for the keys with a hold time
    /// of as many milliseconds, and returns at once. QEMU waits that
    /// long after pressing each key, and after releasing each, the last
    /// first: of `n` keys, all are held from `n - 1` hold times on to `n`.
    Hold(&'static str, u32),
    /// Dumps the screen into the file of that name in the run's
    /// directory, which must show the log where it says.
    Log(&'static str, Shown),
}

/// Where a screen dump must show the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    /// Above the login prompt or setup's terminal.
    AbovePrompt,
    /// On the whole screen.
    Whole,
    /// Not at all: a session's terminal fills the screen.
    Session,
}

/// How many bytes of text a line of `keys` is, as msh takes it to run it:
/// one for each key but Enter, which ends it. None when Tab changes it.
fn line_bytes(keys: &str) -> Option<usize> {
    let keys: Vec<&str> = keys.split(' ').collect();
    if keys.contains(&"tab") || keys.last() != Some(&"ret") {
        return None;
    }
    Some(keys.len() - 1)
}

/// The steps that type into ada's msh, which has reported `lines` lines
/// and has shown `screens` authorization screens so far, each step waiting
/// for what the records of msh and of the console say.
#[derive(Default)]
struct Typing {
    steps: Vec<Step>,
    lines: u32,
    screens: u32,
}

impl Typing {
    fn expect(&mut self, marker: Marker) {
        self.steps.push(Step::Expect(marker));
    }

    /// Types `keys` as a line, which msh reports with its length.
    fn line(&mut self, keys: &'static str) {
        self.lines += 1;
        self.steps.push(Step::Keys(keys));
        self.expect(Marker::Line {
            k: self.lines,
            bytes: line_bytes(keys),
        });
    }

    /// Types `keys` to the screen that is shown, and waits for it to end.
    fn answer(&mut self, keys: &'static str) {
        self.steps.push(Step::Keys(keys));
        self.expect(Marker::ended(self.screens));
    }

    /// Waits for the next screen to be shown.
    fn screen(&mut self) {
        self.screens += 1;
        self.expect(Marker::shown(self.screens));
    }

    fn ready(&mut self) {
        self.expect(Marker::ready(self.lines));
    }

    /// Types `entry` and waits for what its `Then` says.
    fn entry(&mut self, keys: &'static str, then: Then) {
        match then {
            Then::Line => {
                self.line(keys);
                self.ready();
            }

            Then::Logs(record) => {
                self.line(keys);
                self.ready();
                self.steps.push(Step::Wait(record));
            }

            Then::Job => {
                self.line(keys);
                self.expect(Marker::foreground(self.lines));
            }

            Then::Asks => {
                self.line(keys);
                self.screen();
            }

            Then::Answer => {
                self.answer(keys);
                self.ready();
            }

            Then::Late => {
                self.screen();
                self.answer(keys);
                self.ready();
            }

            Then::Prompt => {
                self.steps.push(Step::Keys(keys));
                self.ready();
            }

            Then::Typed => self.steps.extend([Step::Sleep(TAKE), Step::Keys(keys)]),

            Then::Leave => {
                self.steps.extend([Step::Sleep(TAKE), Step::Keys(keys)]);
                self.ready();
            }

            Then::Free => self.steps.push(Step::Keys(keys)),
            Then::Last => self.line(keys),
        }
    }
}

/// What ada's msh is typed from the login on: the line that makes it
/// report, global-check, which installs packages for every user and asks
/// for authorization twice, its status line, and the entries of `MSH_KEYS`.
fn msh_steps() -> Vec<Step> {
    let mut typing = Typing::default();
    typing.steps.push(Step::Keys(REPORT_ON));
    typing.ready();

    // ada's password for its first install for every user, and then for
    // the grant that it sets once the app's process runs.
    typing.line(GLOBAL_CHECK);
    typing.expect(Marker::foreground(1));
    for _ in 0..2 {
        typing.screen();
        typing.answer("a d a minus p w ret");
    }
    typing.ready();

    // msh reads the status line once global-check exits, so that a failed
    // check ends the session at once.
    typing.line(GLOBAL_STATUS);
    typing.ready();
    typing.steps.push(Step::Wait(GLOBAL_DONE));

    for (keys, then) in MSH_KEYS {
        typing.entry(keys, then);
    }
    typing.steps
}

/// The keys of the setup program's questions: the computer's name, box,
/// then ada's name, full name and password twice, each ended by Enter.
const SETUP_KEYS: [&str; 5] = [
    "b o x ret",
    "a d a ret",
    "shift-a d a ret",
    "a d a minus p w ret",
    "a d a minus p w ret",
];

/// Sends the monitor command `sendkey` once for each of `keys`.
pub fn type_keys(socket: &Path, keys: &str) -> Result<()> {
    for key in keys.split(' ') {
        scenario::monitor(socket, &format!("sendkey {key}"))?;
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Why the screen `ppm` does not show the log above the prompt, if it
/// does not. The log's lines start on the top row, and it takes all but
/// the bottom eight rows, so its top quarter shows text.
fn log_problem(ppm: &[u8]) -> Option<&'static str> {
    let pixels = scenario::ppm_pixels(ppm)?;
    let top = &pixels[..pixels.len() / 4];
    top.iter()
        .all(|&p| p == top[0])
        .then_some("the screen shows no log above the prompt")
}

/// Why the screen `ppm`, of a session that has written a line or two,
/// shows the log, if it does: its bottom half has text.
fn session_problem(ppm: &[u8]) -> Option<&'static str> {
    let pixels = scenario::ppm_pixels(ppm)?;
    let bottom = &pixels[pixels.len() / 2..];
    (!bottom.iter().all(|&p| p == bottom[0]))
        .then_some("the session's screen shows more than its text")
}

/// Why the screen `ppm` does not show the log where `shown` says, if it
/// does not.
fn shown_problem(ppm: &[u8], shown: Shown) -> Option<&'static str> {
    if shown == Shown::Session {
        return scenario::console_problem(ppm).or_else(|| session_problem(ppm));
    }

    scenario::console_problem(ppm)
        .or_else(|| log_problem(ppm))
        .or_else(|| match shown {
            Shown::AbovePrompt | Shown::Session => None,
            Shown::Whole => session_problem(ppm)
                .is_none()
                .then_some("the log does not fill the screen"),
        })
}

/// Why the run of `scenario` did not pass, if it did not, given QEMU's
/// exit code, the serial output, the screen dump taken in the session,
/// and those that must show the log, by file name.
fn verdict(
    scenario: &str,
    code: Option<i32>,
    serial: &str,
    screen: &[u8],
    logs: &[(&str, Shown, Vec<u8>)],
) -> Result<(), String> {
    crate::test::verdict(code, serial)?;
    let passed = format!("SCENARIO {scenario} PASSED");

    if !serial.contains(&passed) {
        return Err(format!("{passed:?} is missing"));
    }
    if let Some(problem) = scenario::console_problem(screen).or_else(|| session_problem(screen)) {
        return Err(problem.into());
    }

    for (file, shown, ppm) in logs {
        if let Some(problem) = shown_problem(ppm, *shown) {
            return Err(format!("{file}: {problem}"));
        }
    }
    Ok(())
}

/// Boots the console run of the components `built` of the build kind
/// `kind` in `dir`.
pub fn run(
    machine: &MachineArgs,
    kind: Kind,
    built: &build::Built,
    dir: &Path,
    timeout: Duration,
) -> Result<()> {
    // The root partition holds the files of the image the test init
    // serves, the test users among them.
    let system = build::test_image_path(kind, "console.img");

    let steps = [
        Step::Wait(SEAT),
        Step::Sleep(SETTLE),
        Step::Log("login.ppm", Shown::AbovePrompt),
        Step::Keys("b o b ret"),
        Step::Keys("b o b minus p a s s w o r d ret"),
    ];

    // Ctrl, Alt and F12 are all held from 4 to 6 seconds on, and all
    // released by 10. Then console 2 shows its own login prompt below the
    // log, cy logs in there while bob's session goes on, and console 1
    // shows bob's session again, whose shell then gets its line.
    #[rustfmt::skip]
    let after = [
        Step::Hold("ctrl-alt-f12", 2000),
        Step::Sleep(Duration::from_secs(5)),
        Step::Log("logview.ppm", Shown::Whole),
        Step::Sleep(Duration::from_secs(6)),
        Step::Keys("ctrl-alt-f2"),
        Step::Sleep(SETTLE),

        Step::Log("console2.ppm", Shown::AbovePrompt),
        Step::Keys("c y ret"),
        Step::Keys("c y minus p a s s w o r d ret"),
        Step::Wait("sessionmgr: cy logged in on console 2"),
        Step::Keys("ctrl-alt-f1"),
        Step::Sleep(SETTLE),
        Step::Log("console1.ppm", Shown::Session),
        Step::Keys("l s ret"),
    ];

    session(
        machine,
        kind,
        built,
        dir,
        timeout,
        "console",
        &steps,
        "bob",
        &after,
        Some(&system),
    )
}

/// Boots the setup run of the components `built` of the build kind
/// `kind` in `dir`, which may take `timeout` times `SETUP_TIMES`, or
/// `SETUP_TIMES_FUZZ` in a fuzz build.
pub fn run_setup(
    machine: &MachineArgs,
    kind: Kind,
    built: &build::Built,
    dir: &Path,
    timeout: Duration,
) -> Result<()> {
    let timeout = timeout * setup_times(kind);

    let mut steps = vec![
        Step::Wait(SEAT),
        Step::Wait(SETUP_TERMINAL),
        Step::Sleep(SETTLE),
    ];
    for keys in SETUP_KEYS {
        steps.extend([Step::Keys(keys), Step::Sleep(QUESTION)]);
    }

    steps.extend([
        Step::Log("setup.ppm", Shown::AbovePrompt),
        Step::Wait(SETUP_DONE),
        Step::Sleep(QUESTION),
        Step::Keys("a d a ret"),
        Step::Keys("a d a minus p w ret"),
    ]);

    // What ada's msh is typed, each step once what it needs has been
    // logged.
    let after = msh_steps();

    // The root partition holds the services that need it, which start
    // once it is available.
    let system = built
        .first_boot_image
        .as_deref()
        .context("the test build has no first-boot archive")?;

    session(
        machine,
        kind,
        built,
        dir,
        timeout,
        "setup",
        &steps,
        "ada",
        &after,
        Some(system),
    )
}

/// Boots the run of `scenario` in `dir`, with the root partition made
/// from `system` when given, takes `steps`, and once `user` is logged in
/// takes a screen dump and then the steps `after`.
#[allow(clippy::too_many_arguments)]
fn session(
    machine: &MachineArgs,
    kind: Kind,
    built: &build::Built,
    dir: &Path,
    timeout: Duration,
    scenario: &str,
    steps: &[Step],
    user: &str,
    after: &[Step],
    system: Option<&Path>,
) -> Result<()> {
    fs::create_dir_all(dir)?;

    let command_line = format!("test={scenario}");
    let disk = dir.join("disk.img");
    match system {
        Some(system) => image::create_with_system(kind, built, system, &disk, &command_line)?,
        None => image::create_with(kind, built, &disk, &command_line, &[])?,
    }
    let log = dir.join("serial.log");
    let socket = scenario::monitor_socket(dir);
    let mut qemu = scenario::start(machine, dir, false)?;
    let deadline = Instant::now() + timeout;
    let logged_in = format!("sessionmgr: {user} logged in");
    let mut logs = Vec::new();

    let ended = (|| -> Result<(ExitStatus, Vec<u8>)> {
        let mut take = |step: &Step, qemu: &mut std::process::Child| -> Result<()> {
            match step {
                Step::Expect(marker) => {
                    let bound = MARKER_BOUND * pace(kind);
                    scenario::wait_for_marker(&log, marker, qemu, deadline, bound)?;
                }
                Step::Wait(line) => {
                    scenario::wait_for_line(&log, line, qemu, deadline)?;
                }
                Step::Sleep(time) => std::thread::sleep(*time * pace(kind)),
                Step::Keys(keys) => type_keys(&socket, keys)?,

                Step::Hold(keys, ms) => {
                    scenario::monitor(&socket, &format!("sendkey {keys} {ms}"))?;
                }
                Step::Log(file, shown) => {
                    let ppm = scenario::screen_dump(&socket, &dir.join(file))?;
                    logs.push((*file, *shown, ppm));
                }
            }
            Ok(())
        };

        for step in steps {
            take(step, &mut qemu)?;
        }
        scenario::wait_for_line(&log, &logged_in, &mut qemu, deadline)?;
        // The session shell writes its prompt, and the display driver
        // copies what changed after a frame's time.
        std::thread::sleep(Duration::from_secs(2));
        let screen = scenario::screen_dump(&socket, &dir.join("screen.ppm"))?;
        for step in after {
            take(step, &mut qemu)?;
        }

        loop {
            if let Some(status) = qemu.try_wait()? {
                return Ok((status, screen));
            }
            if Instant::now() > deadline {
                bail!("timed out waiting for the run to end");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    })();

    let _ = qemu.kill();
    let _ = qemu.wait();
    let (status, screen) = ended.with_context(|| {
        format!(
            "the {scenario} run failed; serial output in {}",
            log.display()
        )
    })?;

    let serial = String::from_utf8_lossy(&fs::read(&log).unwrap_or_default()).into_owned();
    if let Err(why) = verdict(scenario, status.code(), &serial, &screen, &logs) {
        bail!(
            "the {scenario} run failed: {why}; serial output in {}",
            log.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen of 1 by 8 pixels, top first.
    fn ppm(rows: [[u8; 3]; 8]) -> Vec<u8> {
        let mut ppm = b"P6\n1 8\n255\n".to_vec();
        ppm.extend(rows.iter().flatten());
        ppm
    }

    const DARK: [u8; 3] = [0, 0, 0];
    const LIGHT: [u8; 3] = [200, 200, 200];

    /// The markers that `steps` wait for, in order.
    fn expected(steps: &[Step]) -> Vec<&Marker> {
        let mut found = Vec::new();
        for step in steps {
            if let Step::Expect(marker) = step {
                found.push(marker);
            }
        }
        found
    }

    #[test]
    fn a_line_is_as_long_as_its_keys_without_enter() {
        assert_eq!(line_bytes("y e s ret"), Some(3));
        assert_eq!(line_bytes("s p a w tab s l e e p ret"), None);
        assert_eq!(line_bytes("a d a minus p w ret"), Some(6));
        assert_eq!(line_bytes("ctrl-c"), None);
    }

    #[test]
    fn every_line_is_waited_for_in_order_and_each_screen_is_shown_and_ended() {
        let steps = msh_steps();
        let markers = expected(&steps);

        let lines: Vec<u32> = markers
            .iter()
            .filter_map(|m| match m {
                Marker::Line { k, .. } => Some(*k),
                _ => None,
            })
            .collect();
        let numbers: Vec<u32> = (1..=lines.len() as u32).collect();
        assert_eq!(lines, numbers, "the lines are numbered one after the other");

        for n in 1..=13 {
            let shown = markers.iter().position(|m| **m == Marker::shown(n));
            let ended = markers.iter().position(|m| **m == Marker::ended(n));
            assert!(shown < ended && shown.is_some(), "screen {n}");
        }
        assert!(!markers.contains(&&Marker::shown(14)));
        assert_eq!(markers[0], &Marker::ready(0));
    }

    #[test]
    fn the_runner_waits_for_the_exit_of_the_settings_service_after_its_restart() {
        let steps = msh_steps();
        let at = steps
            .iter()
            .position(|s| matches!(s, Step::Wait(line) if *line == SETTINGSVC_STOPPED))
            .expect("a wait for the record");

        // It follows the line that restarts the service and its status.
        let restart = "s e r v i c e s spc r e s t a r t spc s e t t i n g s v c ret";
        let keyed = steps[..at]
            .iter()
            .rposition(|s| matches!(s, Step::Keys(k) if *k == restart))
            .expect("the restart line");
        assert!(keyed < at && at - keyed <= 12, "{keyed} {at}");
        assert!(SETTINGSVC_STOPPED.ends_with("exited with code 0"));
        assert!(!SETTINGSVC_STOPPED.contains("signal"));
    }

    #[test]
    fn the_entries_that_are_lines_end_with_enter_and_the_last_one_ends_the_run() {
        for (keys, then) in MSH_KEYS {
            let line = matches!(
                then,
                Then::Line | Then::Logs(_) | Then::Job | Then::Asks | Then::Last
            );
            assert!(!line || keys.ends_with(" ret"), "{keys}");
            assert!(!line || keys.contains("tab") || line_bytes(keys).is_some());
        }
        assert_eq!(MSH_KEYS.iter().filter(|(_, t)| *t == Then::Last).count(), 1);
        assert_eq!(MSH_KEYS.last().map(|e| e.1), Some(Then::Last));

        let steps = msh_steps();
        assert!(matches!(
            steps.last(),
            Some(Step::Expect(Marker::Line { .. }))
        ));
    }

    #[test]
    fn only_a_pager_and_a_program_that_reads_are_given_time() {
        let sleeps = msh_steps()
            .iter()
            .filter(|s| matches!(s, Step::Sleep(_)))
            .count();
        let timed = MSH_KEYS
            .iter()
            .filter(|(_, t)| matches!(t, Then::Typed | Then::Leave))
            .count();
        assert_eq!(sleeps, timed);
        assert_eq!(timed, 5);
    }

    #[test]
    fn the_log_shows_at_the_top_and_not_in_a_session() {
        let log_and_prompt = ppm([LIGHT, DARK, LIGHT, DARK, DARK, DARK, LIGHT, DARK]);
        let session = ppm([LIGHT, DARK, DARK, DARK, DARK, DARK, DARK, DARK]);
        assert_eq!(log_problem(&log_and_prompt), None);
        let prompt_only = ppm([DARK, DARK, DARK, DARK, DARK, DARK, LIGHT, DARK]);
        assert!(log_problem(&prompt_only).is_some());
        assert_eq!(session_problem(&session), None);
        assert!(session_problem(&log_and_prompt).is_some());
        let serial = "SCENARIO console PASSED";
        let code = Some(crate::test::PASSED);
        let whole = ppm([LIGHT, DARK, LIGHT, DARK, LIGHT, DARK, LIGHT, DARK]);

        let logs = [
            ("login.ppm", Shown::AbovePrompt, log_and_prompt.clone()),
            ("logview.ppm", Shown::Whole, whole),
        ];
        assert_eq!(verdict("console", code, serial, &session, &logs), Ok(()));
        assert!(verdict("console", code, serial, &log_and_prompt, &logs).is_err());

        let blank = [("login.ppm", Shown::AbovePrompt, ppm([DARK; 8]))];
        assert!(verdict("console", code, serial, &session, &blank).is_err());
        // The log above the prompt does not fill the screen.
        let above = [("logview.ppm", Shown::Whole, session.clone())];
        assert!(verdict("console", code, serial, &session, &above).is_err());
    }
}
