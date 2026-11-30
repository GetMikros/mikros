//! The `Login` channel (MIKSPEC-0075.R33): a thread of its own makes the
//! calls, which may take seconds, as a login waits for the user's desktop
//! to start, and hands what comes back to the screen. Restart and shut
//! down call the service manager's `Control` (MIKSPEC-0075.R34) on a
//! thread of their own, so that a login that waits does not hold them back.

use crate::model::{Failure, Power, User, collect_users};
use mikros_command::Directory;
use mikros_rt::interfaces::__midl::{ClientEnd, OwnedHandle};
use mikros_rt::interfaces::mikros::base::Status;
use mikros_rt::interfaces::mikros::service::{ControlClient, ShutdownKind};
use mikros_rt::interfaces::mikros::session::{Login, LoginClient, LoginEvent};
use mikros_rt::objects;
use std::os::mikros::startup;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

/// The `USER` startup handles of a part in greeter mode: the `Login`
/// channel.
const USER: u32 = 16;
const LOGIN: u32 = 3;
/// The rights of a copy of a handle: those of the handle.
const SAME_RIGHTS: u32 = 1 << 31;
/// Calls wait for their reply without a deadline.
const NO_DEADLINE: i64 = i64::MAX;
/// The service that restarts and shuts the machine down, which the greeter
/// may connect to with the permission that its grant list names.
const CONTROL: &str = "mikros.service.Control";

/// What the screen asks the service.
pub enum Request {
    /// The list of the users.
    Users,
    /// A login of the user `name`, with the password `password`, which the
    /// request takes and the call drops.
    Login { name: String, password: String },
}

/// What comes back.
pub enum Event {
    /// The credentials are right, and the session starts: the user's full
    /// name, for the welcome screen.
    Authenticated(String),
    Users(Result<Vec<User>, Failure>),
    Login(Result<(), Failure>),
    Power(Result<(), Failure>),
}

/// The thread that serves the requests.
pub struct Service {
    requests: mpsc::Sender<Request>,
    deliver: Arc<dyn Fn(Event) + Send + Sync>,
    presented: mpsc::Sender<()>,
}

impl Service {
    /// Starts the thread, which gives each event to `deliver` on that
    /// thread. `None` if the part has no `Login` channel.
    pub fn start(deliver: impl Fn(Event) + Send + Sync + 'static) -> Option<Service> {
        let deliver: Arc<dyn Fn(Event) + Send + Sync> = Arc::new(deliver);
        let handle = startup::take_handle(USER, LOGIN)?;

        // SAFETY: the handle is ours, and is handed over once.
        let handle = unsafe { OwnedHandle::from_raw(handle.into_raw_handle()) };
        // The thread that reads the events has a client of its own on a copy
        // of the handle: a client is not shared between threads.
        let copy = objects::duplicate(handle.raw(), SAME_RIGHTS).ok()?;
        let events = LoginClient::new(ClientEnd::<Login>::new(copy));
        let client = LoginClient::new(ClientEnd::<Login>::new(handle));
        let (requests, queue) = mpsc::channel();

        let worker = deliver.clone();
        thread::Builder::new()
            .name("login".to_owned())
            .spawn(move || {
                for request in queue {
                    worker(serve(&client, request));
                }
            })
            .ok()?;

        // The events of the channel are read on a thread of their own,
        // since a login call that waits for the desktop is outstanding
        // when the welcome screen is asked for.
        let announced = deliver.clone();
        let (presented, presentations) = mpsc::channel();
        thread::Builder::new()
            .name("welcome".to_owned())
            .spawn(move || welcome(&events, &*announced, &presentations))
            .ok()?;

        Some(Service {
            requests,
            deliver,
            presented,
        })
    }

    /// Starts the restart or the shutdown that `power` is, on a thread of
    /// its own; false when the thread does not start.
    pub fn power(&self, power: Power) -> bool {
        let deliver = self.deliver.clone();
        thread::Builder::new()
            .name("power".to_owned())
            .spawn(move || deliver(Event::Power(shut_down(power))))
            .is_ok()
    }

    /// Tells the thread that reads the events that the welcome screen was
    /// presented, so that the service manager is told.
    pub fn welcome_presented(&self) {
        let _ = self.presented.send(());
    }

    /// Queues `request`; false when the thread is gone.
    pub fn send(&self, request: Request) -> bool {
        self.requests.send(request).is_ok()
    }
}

/// How long the service manager is kept waiting for the welcome screen to
/// be presented before it is told anyway, less than the wait that it gives
/// the greeter.
const SHOWN_WITHIN: Duration = Duration::from_millis(1500);

/// Reads the events of the channel: when the credentials are right, the
/// screen is asked to show the welcome, and when it was presented the
/// service manager is told with `WelcomeShown` (MIKSPEC-0075.R40).
fn welcome(
    client: &LoginClient,
    deliver: &(dyn Fn(Event) + Send + Sync),
    presentations: &mpsc::Receiver<()>,
) {
    while let Ok(event) = client.next_event(NO_DEADLINE) {
        let LoginEvent::OnAuthenticated(authenticated) = event;

        // A presentation of an earlier screen does not count.
        while presentations.try_recv().is_ok() {}
        deliver(Event::Authenticated(authenticated.full_name));
        let _ = presentations.recv_timeout(SHOWN_WITHIN);
        let _ = client.welcome_shown(NO_DEADLINE);
    }
}

/// The failure that a status of the service stands for.
fn failure(status: &Status) -> Failure {
    match status {
        Status::AccessDenied => Failure::Denied,
        Status::AlreadyExists => Failure::Running,
        Status::Io | Status::BadState | Status::NotFound => Failure::Start,
        _ => Failure::Unavailable,
    }
}

/// Makes the call that `request` is, and returns what came of it.
fn serve(client: &LoginClient, request: Request) -> Event {
    match request {
        Request::Users => Event::Users(collect_users(|after| {
            let page = client.list_users(after, NO_DEADLINE).ok()?;

            let users = page
                .users
                .into_iter()
                .map(|u| User {
                    name: u.name,
                    full_name: u.full_name,
                })
                .collect();
            Some((users, page.last))
        })),

        Request::Login { name, password } => {
            Event::Login(match client.login(name, password, NO_DEADLINE) {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(status)) => Err(failure(&status)),
                Err(_) => Err(Failure::Unavailable),
            })
        }
    }
}

/// Calls `Shutdown` of the service manager's `Control`: the machine goes
/// down before a reply comes, and anything else is a failure.
fn shut_down(power: Power) -> Result<(), Failure> {
    let kind = match power {
        Power::Restart => ShutdownKind::Restart,
        Power::ShutDown => ShutdownKind::PowerOff,
    };
    let directory =
        Directory::new(std::os::mikros::directory().as_raw_handle()).ok_or(Failure::Power)?;

    let client = match directory.connect_unless_denied(CONTROL) {
        Ok(Some(client)) => client,
        _ => return Err(Failure::Power),
    };
    match ControlClient::new(client).shutdown(kind, NO_DEADLINE) {
        Ok(Ok(_)) => Ok(()),
        _ => Err(Failure::Power),
    }
}
