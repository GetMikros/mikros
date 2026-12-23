//! The graphical login. A desktop counts as installed when the
//! compositor's program manifest exists and `/system/config/session.yaml`
//! does not set `desktop` to `false`. The compositor then runs in greeter
//! mode, as the greeter account, with a `Login` channel, which the session
//! manager serves, and a `Seat` channel, through which it gets the display
//! and the input devices. When it has exited three times within 60
//! seconds, the text console's login takes over until the next boot.

use crate::authorize::Requests;
use crate::seat::Seats;
use crate::spawn::block;
use crate::wait::{Either, Waiters, select};
use crate::{SECOND, now};
use alloc::collections::VecDeque;
use alloc::rc::Rc;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;
use mikros_rt::exec::{Reactor, Spawner};
use mikros_rt::files::{self, Failure};
use mikros_rt::interfaces::__midl::{ServerEnd, endpoints};
use mikros_rt::interfaces::mikros::base::Status;

use mikros_rt::interfaces::mikros::desktop::{Compositor, CompositorAsyncClient};
use mikros_rt::interfaces::mikros::fs::{Error, NodeAsyncClient};
use mikros_rt::interfaces::mikros::process::{
    HandleRole, LauncherAsyncClient, SpawnRequest, StartupHandle, StatusKind, WaitOptions,
};

use mikros_rt::interfaces::mikros::service::{
    Control, ControlAsyncClient, DirectoryAsyncClient, ShutdownKind,
};
use mikros_rt::interfaces::mikros::session::{
    AccountsAsyncClient, Login, LoginAsyncServer, LoginListUsersResponse, LoginLoginRequest,
    LoginLoginResponse, LoginMode, LoginRequest, LoginUser, LoginWelcomeShownResponse, Seat,
    SeatAsyncClient,
};

const COMPOSITOR: &str = "/system/bin/compositor";
const COMPOSITOR_APP: &str = "system.compositor";
/// The compositor's program manifest, below `/system`, and the session
/// settings, below `/system/config`.
const MANIFEST: &str = "programs/system.compositor.yaml";
const SETTINGS: &str = "session.yaml";
const CONTROL: &str = "mikros.service.Control";
/// The `USER` startup handle IDs of the compositor's channels.
const CONNECTIONS_ID: u32 = 1;

const LOGIN_ID: u32 = 3;
const SEAT_ID: u32 = 7;
/// How many exits within how long make the console take over.
const EXITS: usize = 3;
const EXIT_WINDOW: i64 = 60 * SECOND;
const FOREVER: i64 = i64::MAX;
/// The user ID of the greeter account, which the compositor in greeter
/// mode runs as.
pub const GREETER_USER: u32 = 1;

/// Whether a desktop is installed, from the files under `system` and
/// `config`, the directories of `/system` and `/system/config`.
pub async fn installed(
    system: &NodeAsyncClient,
    config: &NodeAsyncClient,
    reactor: &Reactor,
) -> bool {
    match files::read(system, reactor, MANIFEST, mikros_yaml::SIZE_MAX).await {
        Ok(_) => {}

        Err(Failure::Fs(Error::NotFound)) => return false,
        Err(e) => {
            mikros_rt::log!(Error, "sessionmgr: reading /system/{MANIFEST}: {e:?}");
            return false;
        }
    }

    match files::read(config, reactor, SETTINGS, mikros_yaml::SIZE_MAX).await {
        Ok(bytes) => desktop_setting(&bytes) != Some(false),
        Err(Failure::Fs(Error::NotFound)) => true,
        Err(e) => {
            mikros_rt::log!(
                Error,
                "sessionmgr: reading /system/config/{SETTINGS}: {e:?}"
            );
            true
        }
    }
}

/// The `desktop` key of the session settings in `bytes`, or None when the
/// file does not set it. An invalid file, which is logged, sets nothing.
fn desktop_setting(bytes: &[u8]) -> Option<bool> {
    let invalid = |line: usize, column: usize| {
        mikros_rt::log!(
            Error,
            "sessionmgr: /system/config/{SETTINGS} is invalid at line {line}, column {column}"
        );
    };

    let root = match mikros_yaml::parse(bytes) {
        Ok(root) => root,
        Err(e) => {
            invalid(e.line, e.column);
            return None;
        }
    };

    let map = match root.map() {
        Ok(map) => map,
        Err(e) => {
            invalid(e.line, e.column);
            return None;
        }
    };

    for entry in map.unknown(&["desktop"]) {
        let key = &entry.key;
        mikros_rt::log!(
            Info,
            "sessionmgr: /system/config/{SETTINGS}: ignored the key {key}"
        );
    }

    match map.get("desktop")?.boolean() {
        Ok(desktop) => Some(desktop),
        Err(e) => {
            invalid(e.line, e.column);
            None
        }
    }
}

/// Runs the compositor in greeter mode, serving its `Login` channel and
/// giving it the seat, and starts it again whenever it exits. Returns once
/// it has exited three times within 60 seconds. While a desktop started
/// from a text login runs, it does not run, and its ending then does not
/// count as an exit.
pub async fn run(
    directory: Rc<DirectoryAsyncClient>,
    launcher: Rc<LauncherAsyncClient>,
    accounts: Rc<AccountsAsyncClient>,
    requests: Rc<Requests>,
    seats: Rc<Seats>,
    reactor: Reactor,
    spawner: Spawner,
) {
    let mut exits = VecDeque::new();

    let desktops = &requests.desktops;
    desktops.wanted.set(true);

    loop {
        desktops
            .changed
            .until(|| desktops.wanted.get() && desktops.linked.borrow().is_none())
            .await;
        let (Ok((seat, seat_server)), Ok((login_client, login_server))) =
            (endpoints::<Seat>(), endpoints::<Login>())
        else {
            return;
        };

        let Ok((connections, connections_server)) = endpoints::<Compositor>() else {
            return;
        };
        let Some(arguments) = block(&[COMPOSITOR], &[]) else {
            return;
        };

        let request = SpawnRequest {
            path: COMPOSITOR.into(),
            arguments,

            handles: vec![
                StartupHandle {
                    role: HandleRole::User,
                    id: CONNECTIONS_ID,
                    handle: connections_server.into_handle(),
                },
                StartupHandle {
                    role: HandleRole::User,

                    id: LOGIN_ID,
                    handle: login_client.into_handle(),
                },
                StartupHandle {
                    role: HandleRole::User,
                    id: SEAT_ID,
                    handle: seat_server.into_handle(),
                },
            ],

            app_id: Some(COMPOSITOR_APP.into()),
            user: GREETER_USER,
            login_session: false,
            new_session: false,
            working_directory: None,
            umask: u32::MAX,
        };

        let pid = match launcher.spawn(request).await {
            Ok(Ok(spawned)) => spawned.pid,
            other => {
                mikros_rt::log!(
                    Error,
                    "sessionmgr: starting the compositor failed: {other:?}"
                );
                return;
            }
        };

        mikros_rt::log!(
            Info,
            "sessionmgr: started the compositor in greeter mode as pid {pid}"
        );

        desktops.greeter.set(Some(pid));
        *desktops.greeter_connections.borrow_mut() = Some(Rc::new(CompositorAsyncClient::new(
            connections,
            reactor.clone(),
        )));
        let seat = Rc::new(SeatAsyncClient::new(seat, reactor.clone()));
        spawner.spawn(seats.clone().switches(requests.clone(), seat.clone()));
        seats.set_greeter(seat.clone()).await;
        let login = Rc::new(LoginAsyncServer::new(
            ServerEnd::new(login_server.into_handle()),
            reactor.clone(),
        ));

        let (d, a) = (directory.clone(), accounts.clone());
        let (q, s, sp) = (requests.clone(), seats.clone(), spawner.clone());
        spawner.spawn(async move { serve(login, &d, &a, &q, &s, &sp).await });
        exited(&launcher, pid).await;
        *desktops.greeter_connections.borrow_mut() = None;
        desktops.greeter.set(None);
        desktops.changed.wake_all();
        seats.release_greeter(&seat).await;
        if desktops.ended.replace(false) {
            mikros_rt::log!(Info, "sessionmgr: ended the compositor in greeter mode");
            continue;
        }

        let at = now();
        exits.push_back(at);
        while exits.front().is_some_and(|&t| at - t > EXIT_WINDOW) {
            exits.pop_front();
        }
        mikros_rt::log!(Error, "sessionmgr: the compositor in greeter mode exited");

        if exits.len() >= EXITS {
            desktops.fallback.set(true);
            seats.switch(seats.console_screen(1)).await;
            return;
        }
    }
}

/// Which login session ended.
pub enum Ended {
    /// The session of a desktop, which has screen 1.
    Desktop,
    /// The session on text console `console`, whose login session has
    /// the process ID `pid`.
    Console(u8, u32),
}

/// Shows the login again after a login session ended (MIKSPEC-0057.R44):
/// when a desktop is installed and the text console's login has not taken
/// over, wants the compositor in greeter mode unless a compositor of a
/// user's session runs, and switches to screen 1 when the screen of the
/// session that ended is the one shown.
pub async fn returned(requests: &Rc<Requests>, ended: Ended) {
    let Some(seats) = requests.seats.borrow().clone() else {
        return;
    };
    let desktops = &requests.desktops;

    // The desktop that was started from the session ends with it, and is
    // no compositor of a user's session by now.
    if let Ended::Console(_, pid) = ended {
        desktops
            .changed
            .until(|| {
                !desktops
                    .linked
                    .borrow()
                    .is_some_and(|l| l.text_session == Some(pid))
            })
            .await;
    }

    if !seats.desktop_installed() || desktops.fallback.get() || desktops.linked.borrow().is_some() {
        return;
    }
    desktops.wanted.set(true);
    desktops.changed.wake_all();

    let screen = match ended {
        Ended::Desktop => 1,
        Ended::Console(console, _) => seats.console_screen(console),
    };
    if seats.shown() == screen {
        seats.switch(1).await;
    }
}

/// Waits until child `pid` has terminated, or cannot be waited for.
async fn exited(launcher: &LauncherAsyncClient, pid: u32) {
    loop {
        match launcher.wait(pid as i32, WaitOptions(0), FOREVER).await {
            Ok(Ok(w)) if w.status.kind != StatusKind::Exited => continue,
            _ => return,
        }
    }
}

/// How long after `OnAuthenticated` the session manager waits for
/// `WelcomeShown` before it goes on (MIKSPEC-0057.R55, MIKSPEC-0057.R56).
const WELCOME_WAIT: i64 = 2 * SECOND;

/// The welcome screen of the greeter, which `OnAuthenticated` asks for and
/// `WelcomeShown` reports (MIKSPEC-0075.R39).
pub struct Welcome {
    server: Rc<LoginAsyncServer>,
    reactor: Reactor,
    /// Whether `WelcomeShown` came since the last `OnAuthenticated`, and
    /// when that was sent.
    shown: Cell<bool>,
    sent: Cell<i64>,
    waiters: Waiters,
}

impl Welcome {
    fn new(server: Rc<LoginAsyncServer>, reactor: Reactor) -> Welcome {
        Welcome {
            server,
            reactor,
            shown: Cell::new(false),
            sent: Cell::new(0),
            waiters: Waiters::default(),
        }
    }

    /// Sends `OnAuthenticated` for the user `name`, `full_name`.
    pub fn announce(&self, name: &str, full_name: &str) {
        self.shown.set(false);
        self.sent.set(now());
        let _ = self
            .server
            .server()
            .send_on_authenticated(name.into(), full_name.into());
    }

    /// Records that the greeter shows the welcome screen.
    fn was_shown(&self) {
        self.shown.set(true);
        self.waiters.wake_all();
    }

    /// Waits until the greeter has called `WelcomeShown` since the last
    /// `OnAuthenticated`, or `WELCOME_WAIT` has passed since it.
    pub async fn wait(&self) {
        let shown = self.waiters.until(|| self.shown.get());
        let late = self.reactor.sleep_until(self.sent.get() + WELCOME_WAIT);
        let ended = select(shown, late).await;

        let by = match ended {
            Either::Left(()) => "WelcomeShown",
            Either::Right(_) => "the time limit",
        };
        let waited = (now() - self.sent.get()) / (SECOND / 1000);
        mikros_rt::log!(
            Info,
            "sessionmgr: the welcome wait ended after {waited} ms, by {by}"
        );
    }
}

/// Serves `Login` until the compositor closes it.
async fn serve(
    login: Rc<LoginAsyncServer>,
    directory: &Rc<DirectoryAsyncClient>,
    accounts: &Rc<AccountsAsyncClient>,
    requests: &Rc<Requests>,
    seats: &Rc<Seats>,
    spawner: &Spawner,
) {
    let welcome = Rc::new(Welcome::new(login.clone(), requests.reactor.clone()));
    let handling = Rc::new(Cell::new(false));

    while let Ok(request) = login.next().await {
        let s = login.server();

        let _ = match request {
            LoginRequest::ListUsers(q, r) => match accounts.list_users(q.after).await {
                Ok(listed) => r.reply(s, listing(listed.users)),

                Err(_) => {
                    // Not answered with an empty list while the accounts
                    // service does not answer, which the compositor takes
                    // for a first boot; the request is answered once it
                    // does (MIKSPEC-0075.R39).
                    mikros_rt::log!(
                        Error,
                        "sessionmgr: the accounts service gave no list of users"
                    );

                    let (directory, requests) = (directory.clone(), requests.clone());
                    let login = login.clone();
                    spawner.spawn(async move {
                        let users = list_users_again(&directory, &requests, q.after).await;
                        let _ = r.reply(login.server(), listing(users));
                    });
                    Ok(())
                }
            },

            LoginRequest::WelcomeShown(_, r) => {
                welcome.was_shown();
                r.reply(s, LoginWelcomeShownResponse {})
            }

            // Handled by a task of its own, so that `WelcomeShown` is read
            // while the login waits for it.
            LoginRequest::Login(q, r) => {
                let (login, accounts, requests) =
                    (login.clone(), accounts.clone(), requests.clone());
                let (directory, seats, welcome) =
                    (directory.clone(), seats.clone(), welcome.clone());
                let (handling, spawner) = (handling.clone(), spawner.clone());

                spawner.clone().spawn(async move {
                    let result = log_in_request(
                        &accounts, &requests, &directory, &seats, &spawner, &welcome, &handling, q,
                    )
                    .await;

                    let ends_greeter = matches!(result, Ok(true));
                    let _ = r.reply(login.server(), result.map(|_| LoginLoginResponse {}));
                    // The greeter's compositor ends after the reply to
                    // `Login` (MIKSPEC-0057.R55).
                    if ends_greeter {
                        crate::desktop::end_greeter(&requests).await;
                    }
                });

                Ok(())
            }
        };
    }
}

/// Handles `Login` with the request `q`: checks the credentials, then
/// starts the session, failing with `AlreadyExists` while another login is
/// handled (MIKSPEC-0057.R55).
#[allow(clippy::too_many_arguments)]
async fn log_in_request(
    accounts: &AccountsAsyncClient,
    requests: &Rc<Requests>,
    directory: &Rc<DirectoryAsyncClient>,
    seats: &Seats,
    spawner: &Spawner,
    welcome: &Welcome,
    handling: &Cell<bool>,
    q: LoginLoginRequest,
) -> Result<bool, Status> {
    let user = match accounts.authenticate(q.name.clone(), q.password).await {
        Ok(Ok(a)) => a.user,

        Ok(Err(_)) => return Err(Status::AccessDenied),
        Err(_) => return Err(Status::PeerClosed),
    };

    if handling.replace(true) {
        return Err(Status::AlreadyExists);
    }

    let full_name = full_name_of(accounts, user, &q.name).await;
    let result = log_in(
        accounts,
        requests,
        directory,
        seats,
        spawner,
        welcome,
        user,
        (&q.name, &full_name),
    )
    .await;

    handling.set(false);
    result
}

/// The full name of the user `user`, or `name` when the accounts service
/// does not tell it.
async fn full_name_of(accounts: &AccountsAsyncClient, user: u32, name: &str) -> String {
    let mut after = 0;

    while let Ok(listed) = accounts.list_users(after).await {
        let Some(last) = listed.users.last().map(|u| u.id) else {
            break;
        };
        if let Some(found) = listed.users.iter().find(|u| u.id == user) {
            return found.full_name.clone();
        }
        after = last;
    }
    String::from(name)
}

/// How long apart the accounts service is asked again for the list of
/// users, over a connection of its own.
const LIST_EVERY: i64 = SECOND;

/// The users that the accounts service lists after `after`, asked again,
/// until it answers.
async fn list_users_again(
    directory: &DirectoryAsyncClient,
    requests: &Requests,
    after: u32,
) -> Vec<mikros_rt::interfaces::mikros::session::User> {
    loop {
        let _ = requests.reactor.sleep_until(now() + LIST_EVERY).await;

        let Some(fresh) = crate::connect_accounts(directory, &requests.reactor).await else {
            continue;
        };
        if let Ok(listed) = fresh.list_users(after).await {
            return listed.users;
        }
    }
}

/// The answer to `ListUsers` for `users`.
fn listing(users: Vec<mikros_rt::interfaces::mikros::session::User>) -> LoginListUsersResponse {
    let last = users.last().map_or(0, |u| u.id);
    let users = users
        .into_iter()
        .map(|u| LoginUser {
            name: u.name,
            full_name: u.full_name,
        })
        .collect();
    LoginListUsersResponse { users, last }
}

/// Starts the session of `user`, named `name`, whom `Login`
/// authenticated: a user whose login mode is `CONSOLE` on the lowest text
/// console without a session, in the order of MIKSPEC-0057.R46: its screen
/// is switched to, the greeter's compositor is ended and the session is
/// started, and when that fails the login screen comes back and `Login`
/// fails with `IO`; and a user whose login mode is `DESKTOP` in a desktop
/// of its own, whose compositor has the seat when this returns
/// (MIKSPEC-0057.R42). It says whether the greeter's compositor has to be
/// ended once the reply has gone: after a desktop.
#[allow(clippy::too_many_arguments)]
async fn log_in(
    accounts: &AccountsAsyncClient,
    requests: &Rc<Requests>,
    directory: &Rc<DirectoryAsyncClient>,
    seats: &Seats,
    spawner: &Spawner,
    welcome: &Welcome,
    user: u32,
    (name, full_name): (&str, &str),
) -> Result<bool, Status> {
    match accounts.get_login_mode(user).await {
        Ok(Ok(r)) if r.mode == LoginMode::Console => {
            let reserved = crate::login::reserve_console(requests, user, name)?;

            // The welcome screen shows until the console does
            // (MIKSPEC-0057.R56).
            welcome.announce(name, full_name);
            welcome.wait().await;

            let console = reserved.console;
            seats.switch(seats.console_screen(console)).await;
            crate::desktop::end_greeter(requests).await;

            match crate::login::hand_over(requests, reserved).await {
                Ok(()) => Ok(false),
                Err(status) => {
                    mikros_rt::log!(
                        Error,
                        "sessionmgr: the session of {name} on console {console}: {status:?}"
                    );

                    let desktops = &requests.desktops;
                    desktops.wanted.set(true);
                    desktops.changed.wake_all();
                    seats.switch(1).await;
                    Err(Status::Io)
                }
            }
        }

        Ok(Ok(_)) => {
            let welcomed = (welcome, full_name);
            crate::desktop::start_from_greeter(requests, directory, spawner, user, name, welcomed)
                .await?;
            Ok(true)
        }
        Ok(Err(status)) => Err(status),
        Err(_) => Err(Status::PeerClosed),
    }
}

/// Asks the service manager to power off or restart the machine, for the
/// shutdown of a desktop session (MIKSPEC-0075.R11).
pub async fn shutdown(
    directory: &DirectoryAsyncClient,
    reactor: &Reactor,
    kind: ShutdownKind,
) -> Result<(), Status> {
    let (control, server) = endpoints::<Control>().map_err(|_| Status::NoResources)?;

    match directory
        .connect(CONTROL.into(), None, server.into_handle())
        .await
    {
        Ok(Ok(_)) => {}
        _ => return Err(Status::AccessDenied),
    }

    let control = ControlAsyncClient::new(control, reactor.clone());
    match control.shutdown(kind).await {
        Ok(result) => result.map(|_| ()),
        Err(_) => Err(Status::PeerClosed),
    }
}
