//! Setup and logins through `TextLogin`, on each text console with its
//! number: while no user account exists, the setup program runs on a
//! terminal of its own on console 1, and the other consoles show only the
//! log; otherwise a console asks for a name and a password, without
//! echoing the password, and shows the terminal of the session that
//! `Login` starts until the session ends. A session that the session
//! manager hands to a console with `OnHandover` starts there with
//! `LoginHandover` instead, in place of its login prompt. Each terminal is
//! closed after its use, and the login prompt shows again. The prompt and setup's terminal take the rows
//! below the log, and a session's terminal the whole screen.

use crate::authorize::Request;
use crate::emulator::screen::Screen;
use crate::program::Console;
use crate::program::authorizing::Event;
use crate::program::term::Term;
use crate::program::vt::{View, Vt};
use mikros_rt::interfaces::mikros::base::Status;
use mikros_rt::interfaces::mikros::session::{TextLoginAsyncClient, TextLoginEvent};
use std::rc::Rc;

/// The longest name and password that `Login` takes.
const NAME_MAX: usize = 32;
const PASSWORD_MAX: usize = 1024;
const GREETING: &str = "\x1b[2J\x1b[HMikros";
/// The console that setup runs on, and how often the others look
/// whether it has finished.
const SETUP_CONSOLE: u8 = 1;
const SETUP_POLL: i64 = 1_000_000_000;

/// Shows the login prompt's screen of `vt` with `text` written to it.
fn prompt(console: &Console, vt: &Vt, text: &str) {
    let (cols, rows) = console.prompt_size();
    let mut screen = Screen::new(cols, rows);
    screen.write(text.as_bytes());
    console.show(vt, View::Login(Box::new(screen)), false);
}

/// Writes `text` to the login prompt's screen of `vt`.
fn write(console: &Console, vt: &Vt, text: &[u8]) {
    if let View::Login(screen) = &mut *vt.view.borrow_mut() {
        screen.write(text);
    }
    console.changed.notify();
}

/// What a line read at the login prompt shows of what is typed.
#[derive(Clone, Copy)]
enum Echo {
    Text,
    Stars,
}

/// The length in bytes of the UTF-8 character that starts with `lead`,
/// or None when `lead` starts none.
fn char_len(lead: u8) -> Option<usize> {
    match lead {
        0x00..=0x7F => Some(1),
        0xC2..=0xDF => Some(2),
        0xE0..=0xEF => Some(3),
        0xF0..=0xF4 => Some(4),
        _ => None,
    }
}

/// Reads a line typed at the login prompt of `vt`, of at most `max`
/// bytes, showing it as `echo` says; None once a session was handed
/// to `vt`. A character that would pass `max` is ignored as a whole, and
/// Enter does nothing while the line is empty unless `allow_empty` is set.
async fn read_line(
    console: &Console,
    vt: &Vt,
    echo: Echo,
    max: usize,
    allow_empty: bool,
) -> Option<String> {
    let mut line: Vec<u8> = Vec::new();
    // The bytes received of the character being typed, and its length.
    let mut pending: Vec<u8> = Vec::new();
    let mut want = 0;

    loop {
        let b = loop {
            if vt.handover.borrow().is_some() {
                return None;
            }
            if let Some(b) = vt.typed.borrow_mut().pop_front() {
                break b;
            }
            vt.typed_in.changed().await;
        };

        match b {
            b'\r' | b'\n' => {
                pending.clear();
                want = 0;
                if line.is_empty() && !allow_empty {
                    continue;
                }
                write(console, vt, b"\r\n");
                return Some(String::from_utf8_lossy(&line).into_owned());
            }

            0x7F | 0x08 => {
                pending.clear();
                want = 0;
                // A whole character is erased, and only what was typed is
                // erased from the screen.
                let mut removed = false;
                while let Some(last) = line.pop() {
                    removed = true;
                    if last & 0xC0 != 0x80 {
                        break;
                    }
                }
                if removed {
                    write(console, vt, b"\x08 \x08");
                }
            }

            0x15 => {
                pending.clear();
                want = 0;
                for _ in String::from_utf8_lossy(&line).chars() {
                    write(console, vt, b"\x08 \x08");
                }
                line.clear();
            }
            b if b < 0x20 => {}

            b => {
                if want > 0 && b & 0xC0 == 0x80 {
                    pending.push(b);
                } else {
                    // A new character; what was pending was cut short.
                    pending.clear();
                    let Some(len) = char_len(b) else {
                        want = 0;
                        continue;
                    };
                    want = len;
                    pending.push(b);
                }

                if pending.len() == want {
                    if line.len() + pending.len() <= max {
                        line.extend_from_slice(&pending);
                        match echo {
                            Echo::Text => write(console, vt, &pending),
                            // One star for each character, not for each byte.
                            Echo::Stars => write(console, vt, b"*"),
                        }
                    }
                    pending.clear();
                    want = 0;
                }
            }
        }
    }
}

/// Opens setup's terminal, below the log, and shows it on `vt`, its
/// output read into its screen.
async fn show_terminal(console: &Rc<Console>, vt: &Vt) -> Option<Rc<Term>> {
    let (cols, rows) = console.prompt_size();
    let term = Term::open(
        &console.directory,
        &console.reactor,
        cols,
        rows,
        console.changed.clone(),
    )
    .await?;

    console
        .spawner
        .spawn(term.clone().pump(console.reactor.clone()));
    console.show(vt, View::Terminal(term.clone()), false);
    Some(term)
}

/// Reads the session manager's events: wakes the console that
/// `OnSessionEnded` names, and shows and ends authorization requests,
/// until it closes `TextLogin`; then wakes every console.
pub async fn events(console: Rc<Console>, text_login: Rc<TextLoginAsyncClient>) {
    while let Ok(event) = text_login.next_event().await {
        match event {
            TextLoginEvent::OnSessionEnded(e) => {
                let index = usize::from(e.console).wrapping_sub(1);
                if let Some(vt) = console.vts.get(index) {
                    vt.ended.notify();
                }
            }

            TextLoginEvent::OnAuthorize(e) => console.apply(Event::Asked(Request {
                request: e.request,
                console: e.console,
                app_id: e.app_id,
                via: e.via,
                action: e.action,
                reason: e.reason,
                name: e.name,
                ask: false,
            })),

            TextLoginEvent::OnAsk(e) => console.apply(Event::Asked(Request {
                request: e.request,
                console: e.console,
                app_id: e.app_id,
                via: e.via,
                action: e.permission,
                reason: e.reason,
                name: String::new(),
                ask: true,
            })),

            TextLoginEvent::OnAuthorizeEnded(e) => console.apply(Event::Ended(e.request)),
            TextLoginEvent::OnHandover(e) => {
                let index = usize::from(e.console).wrapping_sub(1);
                if let Some(vt) = console.vts.get(index) {
                    *vt.handover.borrow_mut() = Some((e.handover, e.name));
                    vt.typed_in.notify();
                }
            }
        }
    }

    console.closed.set(true);
    for vt in &console.vts {
        vt.ended.notify();
    }
}

/// Waits until the session on `vt` ends: false when the session manager
/// closed `TextLogin` instead.
async fn session_ended(console: &Console, vt: &Vt) -> bool {
    vt.ended.changed().await;
    !console.closed.get()
}

/// A terminal of the whole screen for a session on `vt`, or None after
/// saying that there is none.
async fn session_terminal(console: &Console, vt: &Vt) -> Option<Rc<Term>> {
    let (cols, rows) = console.grid.get();
    let term = Term::open(
        &console.directory,
        &console.reactor,
        cols,
        rows,
        console.changed.clone(),
    )
    .await;

    if term.is_none() {
        write(console, vt, b"No terminal for the session.\r\n");
    }
    term
}

/// Shows the terminal `term` of the session that started on `vt` until
/// the session ends, then closes it: false when the session manager
/// closed `TextLogin` instead.
async fn show_session(console: &Console, vt: &Vt, term: Rc<Term>) -> bool {
    console
        .spawner
        .spawn(term.clone().pump(console.reactor.clone()));

    console.show(vt, View::Terminal(term.clone()), true);
    if !session_ended(console, vt).await {
        return false;
    }
    term.close();
    true
}

/// Starts the session that the session manager handed to `vt`, and shows
/// it until it ends: false when the session manager closed `TextLogin`.
async fn handed_over(console: &Console, vt: &Vt, text_login: &TextLoginAsyncClient) -> bool {
    let Some((handover, name)) = vt.handover.borrow_mut().take() else {
        return true;
    };
    let Some(term) = session_terminal(console, vt).await else {
        return true;
    };
    let Some(token) = term.token() else {
        return true;
    };

    match text_login.login_handover(vt.number, handover, token).await {
        Ok(Ok(_)) => show_session(console, vt, term).await,
        Ok(Err(status)) => {
            let failed = format!("\r\nThe session of {name} failed: {status:?}\r\n");
            write(console, vt, failed.as_bytes());
            true
        }
        Err(_) => false,
    }
}

/// Runs setup and logins on `vt` for as long as the session manager
/// serves `TextLogin`.
pub async fn run(console: Rc<Console>, vt: Rc<Vt>, text_login: Rc<TextLoginAsyncClient>) {
    let vt = &*vt;

    loop {
        let Ok(setup) = text_login.needs_setup().await else {
            eprintln!("console: the session manager does not answer");
            return;
        };

        if setup.needed && vt.number != SETUP_CONSOLE {
            // Only the log shows until setup on console 1 has finished.
            vt.log_only.set(true);
            console.changed.notify();
            let _ = console
                .reactor
                .sleep_until(crate::program::now().saturating_add(SETUP_POLL))
                .await;
            continue;
        }

        if vt.log_only.replace(false) {
            vt.with_screen(|s| s.touch());
            console.changed.notify();
        }

        if setup.needed {
            let Some(term) = show_terminal(&console, vt).await else {
                eprintln!("console: no terminal for setup");
                return;
            };
            let Some(token) = term.token() else { return };
            if let Ok(Err(status)) = text_login.run_setup(vt.number, token).await {
                eprintln!("console: RunSetup failed: {status:?}");
            }
            term.close();
            continue;
        }

        let greeting = format!("{GREETING} (console {})\r\n\r\nlogin: ", vt.number);
        prompt(&console, vt, &greeting);
        let typed = match read_line(&console, vt, Echo::Text, NAME_MAX, false).await {
            Some(name) => {
                write(&console, vt, b"Password: ");
                read_line(&console, vt, Echo::Stars, PASSWORD_MAX, true)
                    .await
                    .map(|password| (name, password))
            }
            None => None,
        };

        let Some((name, password)) = typed else {
            if !handed_over(&console, vt, &text_login).await {
                return;
            }
            continue;
        };

        if name.is_empty() {
            continue;
        }
        let Some(term) = session_terminal(&console, vt).await else {
            continue;
        };
        let Some(token) = term.token() else { continue };

        match text_login.login(vt.number, name, password, token).await {
            Ok(Ok(_)) => {
                if !show_session(&console, vt, term).await {
                    return;
                }
            }

            Ok(Err(Status::AccessDenied)) => {
                write(&console, vt, b"\r\nLogin incorrect\r\n");
                console
                    .reactor
                    .sleep_until(crate::program::now() + 1_000_000_000)
                    .await
                    .ok();
            }

            Ok(Err(status)) => {
                write(
                    &console,
                    vt,
                    format!("\r\nLogin failed: {status:?}\r\n").as_bytes(),
                );
                console
                    .reactor
                    .sleep_until(crate::program::now() + 1_000_000_000)
                    .await
                    .ok();
            }

            Err(_) => return,
        }
    }
}
