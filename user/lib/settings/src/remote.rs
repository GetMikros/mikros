//! The connection to the settings service on Mikros (MIKSPEC-0109.R1,
//! MIKSPEC-0109.R2, MIKSPEC-0109.R5): one connection for the app, driven by
//! a thread of the library that runs an executor, so that the app needs
//! none, and that connects again when the connection closes.

use crate::core::Action;
use crate::defaults::Defaults;
use crate::error::{Error, Origin, Source, Value};
use crate::reply::{Reply, ReplyTx};
use crate::shared::{Backend, Settings, WeakSettings};
use mikros_prefs::engine::Entry;
use mikros_rt::exec::{Executor, Reactor, Spawner};
use mikros_rt::interfaces::__midl::{ClientEnd, OwnedHandle, endpoints};
use mikros_rt::interfaces::mikros::service::DirectoryAsyncClient;
use mikros_rt::interfaces::mikros::settings as wire;
use mikros_rt::sys;
use std::collections::{BTreeMap, VecDeque};
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};
use std::time::Duration;

const PROTOCOL: &str = "mikros.settings.Preferences";
/// How long `open` waits for the first try to connect.
const FIRST_TRY: Duration = Duration::from_secs(5);
/// The stack of the thread of the connection.
const STACK: usize = 256 << 10;
const SAME_RIGHTS: u32 = 1 << 31;

/// What a handle asks of the driver.
enum Command {
    Set(Vec<(String, Value)>, ReplyTx),
    Reset(Vec<String>, ReplyTx),
    /// The transient changes or the connection changed.
    Wake,
}

/// The commands that wait for the driver, which any thread adds to and the
/// driver's executor waits on.
#[derive(Default)]
struct Commands {
    queue: Mutex<VecDeque<Command>>,
    waker: Mutex<Option<Waker>>,
    closed: AtomicBool,
}

impl Commands {
    fn push(&self, command: Command) {
        self.queue.lock().expect("the commands").push_back(command);
        self.wake();
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.wake();
    }

    fn wake(&self) {
        if let Some(waker) = self.waker.lock().expect("the waker").take() {
            waker.wake();
        }
    }

    /// The next command, or none once the handles are gone.
    async fn next(&self) -> Option<Command> {
        poll_fn(|cx| {
            if let Some(command) = self.queue.lock().expect("the commands").pop_front() {
                return Poll::Ready(Some(command));
            }
            if self.closed.load(Ordering::Acquire) {
                return Poll::Ready(None);
            }
            *self.waker.lock().expect("the waker") = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}

/// The backend of the handles of an app.
struct Remote {
    commands: Arc<Commands>,
}

impl Backend for Remote {
    fn set(&self, changes: Vec<(String, Value)>, reply: ReplyTx) {
        self.commands.push(Command::Set(changes, reply));
    }

    fn reset(&self, keys: Vec<String>, reply: ReplyTx) {
        self.commands.push(Command::Reset(keys, reply));
    }

    fn wake(&self) {
        self.commands.push(Command::Wake);
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.commands.close();
    }
}

/// The handles that are open, by app ID, so that one process has one
/// connection for an app (MIKSPEC-0109.R2).
static OPEN: Mutex<BTreeMap<String, WeakSettings>> = Mutex::new(BTreeMap::new());

/// Opens the preferences of the app `app_id`, whose schema `defaults` is
/// (MIKSPEC-0109.R2). It does not fail because the service is not running:
/// the handle serves the defaults and connects when it can. It fails with
/// `NOT_ALLOWED` when the service refuses the app ID, and with
/// `UNAVAILABLE` when no thread can be started.
pub fn open(app_id: &str, defaults: Defaults) -> Result<Settings, Error> {
    let mut open = OPEN.lock().expect("the open handles");
    if let Some(settings) = open.get(app_id).and_then(WeakSettings::upgrade) {
        return Ok(settings);
    }

    let commands = Arc::new(Commands::default());
    let settings = Settings::new(
        defaults,
        Arc::new(Remote {
            commands: commands.clone(),
        }),
    );
    let (first, first_try) = Reply::pending();

    let weak = settings.downgrade();
    std::thread::Builder::new()
        .name("settings".into())
        .stack_size(STACK)
        .spawn(move || run(weak, commands, first))
        .map_err(|_| Error::Unavailable)?;

    // The first try tells whether the service refuses the app ID.
    first_try.wait_timeout(FIRST_TRY).or_else(|e| match e {
        Error::NotAllowed => Err(e),
        _ => Ok(()),
    })?;
    open.insert(app_id.to_string(), settings.downgrade());
    Ok(settings)
}

fn duplicate(handle: sys::Handle) -> Option<OwnedHandle> {
    let mut raw = 0;
    // SAFETY: the out pointer is valid for the call.
    let status = unsafe { sys::handle_duplicate(handle, SAME_RIGHTS, &mut raw) };
    // SAFETY: the kernel just made the handle for us.
    (status == mikros_rt::OK).then(|| unsafe { OwnedHandle::from_raw(raw) })
}

/// The body of the thread of the connection.
fn run(settings: WeakSettings, commands: Arc<Commands>, first: ReplyTx) {
    let Ok(mut executor) = Executor::new() else {
        return;
    };
    let Some(directory) = duplicate(std::os::mikros::directory().as_raw_handle()) else {
        return;
    };
    let reactor = executor.reactor().clone();
    let spawner = executor.spawner().clone();
    let directory = DirectoryAsyncClient::new(ClientEnd::new(directory), reactor.clone());

    executor.block_on(drive(
        settings, commands, first, directory, reactor, spawner,
    ));
}

/// Why a try to connect failed.
enum Failed {
    /// The service refuses the app ID.
    NotAllowed,
    Other,
}

/// Connects and opens the watch of every key of the app. The first events
/// follow the reply.
async fn connect(
    directory: &DirectoryAsyncClient,
    reactor: &Reactor,
) -> Result<wire::PreferencesAsyncClient, Failed> {
    let (client, server) = endpoints::<wire::Preferences>().map_err(|_| Failed::Other)?;
    let connected = directory
        .connect(PROTOCOL.into(), None, server.into_handle())
        .await;
    if !matches!(connected, Ok(Ok(_))) {
        return Err(Failed::Other);
    }

    let client = wire::PreferencesAsyncClient::new(client, reactor.clone());
    match client.watch(String::new()).await {
        Ok(Ok(_)) => Ok(client),
        Ok(Err(wire::SettingsError::NotAllowed)) => Err(Failed::NotAllowed),
        _ => Err(Failed::Other),
    }
}

/// What woke the driver.
enum Woke {
    Command(Option<Command>),
    Event(Result<wire::PreferencesEvent, mikros_rt::interfaces::__midl::Error>),
    Timer,
}

async fn drive(
    settings: WeakSettings,
    commands: Arc<Commands>,
    first: ReplyTx,
    directory: DirectoryAsyncClient,
    reactor: Reactor,
    spawner: Spawner,
) {
    let mut first = Some(first);
    let mut client: Option<Rc<wire::PreferencesAsyncClient>> = None;

    loop {
        let wake = {
            let Some(handle) = settings.upgrade() else {
                return;
            };
            let poll = handle.poll(mikros_rt::objects::now());
            for action in poll.actions {
                match action {
                    Action::Connect => {
                        client = attempt(&handle, &directory, &reactor, &mut first).await;
                    }
                    Action::SendTransient(batch) => {
                        send_transient(&handle, client.clone(), batch, &spawner)
                    }
                }
            }
            poll.wake
        };

        let command = pin!(commands.next());
        let event = client.clone().map(|c| async move { c.next_event().await });
        let mut event = event.map(Box::pin);
        let mut timer = wake.map(|at| Box::pin(reactor.sleep_until(at)));
        let mut command = command;

        let woke = poll_fn(|cx| {
            if let Poll::Ready(c) = command.as_mut().poll(cx) {
                return Poll::Ready(Woke::Command(c));
            }
            if let Some(e) = event.as_mut()
                && let Poll::Ready(e) = e.as_mut().poll(cx)
            {
                return Poll::Ready(Woke::Event(e));
            }
            if let Some(t) = timer.as_mut()
                && t.as_mut().poll(cx).is_ready()
            {
                return Poll::Ready(Woke::Timer);
            }
            Poll::Pending
        })
        .await;

        match woke {
            Woke::Command(None) => return,
            Woke::Command(Some(command)) => run_command(command, client.clone(), &spawner),
            Woke::Timer => {}
            Woke::Event(Ok(wire::PreferencesEvent::OnChanged(changed))) => {
                if let Some(handle) = settings.upgrade() {
                    let origin = origin_in(&changed.origin);
                    handle.on_event(entries_in(&changed.entries), origin);
                }
            }
            Woke::Event(Err(_)) => {
                client = None;
                if let Some(handle) = settings.upgrade() {
                    handle.down(mikros_rt::objects::now());
                }
            }
        }
    }
}

/// Tries to connect, tells the handle and the first try how it went, and
/// returns the connection when it is up.
async fn attempt(
    handle: &Settings,
    directory: &DirectoryAsyncClient,
    reactor: &Reactor,
    first: &mut Option<ReplyTx>,
) -> Option<Rc<wire::PreferencesAsyncClient>> {
    let tried = connect(directory, reactor).await;
    let now = mikros_rt::objects::now();

    match tried {
        Ok(opened) => {
            handle.up_now();
            answer(first, Ok(()));
            Some(Rc::new(opened))
        }
        Err(Failed::NotAllowed) => {
            handle.connect_failed(now);
            answer(first, Err(Error::NotAllowed));
            None
        }
        Err(Failed::Other) => {
            handle.connect_failed(now);
            answer(first, Ok(()));
            None
        }
    }
}

/// Answers the first try, once.
fn answer(first: &mut Option<ReplyTx>, result: Result<(), Error>) {
    if let Some(first) = first.take() {
        first.send(result);
    }
}

/// Sends a change or a reset on its own task, so that events go on being
/// read while the service answers.
fn run_command(
    command: Command,
    client: Option<Rc<wire::PreferencesAsyncClient>>,
    spawner: &Spawner,
) {
    let Some(client) = client else {
        match command {
            Command::Set(_, reply) | Command::Reset(_, reply) => {
                reply.send(Err(Error::Unavailable))
            }
            Command::Wake => {}
        }
        return;
    };

    match command {
        Command::Set(changes, reply) => spawner.spawn(async move {
            reply.send(call_set(&client, changes, false).await);
        }),
        Command::Reset(keys, reply) => spawner.spawn(async move {
            let sent = client.reset(keys).await;
            reply.send(result_of(sent.map(|r| r.map(|_| ()))));
        }),
        Command::Wake => {}
    }
}

/// Sends the transient changes of a batch with `Set`; the keys that the
/// service refuses are dropped.
fn send_transient(
    handle: &Settings,
    client: Option<Rc<wire::PreferencesAsyncClient>>,
    batch: Vec<(String, Value)>,
    spawner: &Spawner,
) {
    let keys: Vec<String> = batch.iter().map(|(k, _)| k.clone()).collect();
    let handle = handle.downgrade();

    let Some(client) = client else {
        if let Some(handle) = handle.upgrade() {
            handle.transient_failed(&keys, Error::Unavailable);
        }
        return;
    };
    spawner.spawn(async move {
        if let Err(error) = call_set(&client, batch, true).await
            && let Some(handle) = handle.upgrade()
        {
            handle.transient_failed(&keys, error);
        }
    });
}

async fn call_set(
    client: &wire::PreferencesAsyncClient,
    changes: Vec<(String, Value)>,
    transient: bool,
) -> Result<(), Error> {
    let changes: Vec<wire::Change> = changes
        .into_iter()
        .map(|(key, value)| wire::Change {
            key,
            value: value_out(&value),
        })
        .collect();
    let sent = client.set(changes, transient).await;
    result_of(sent.map(|r| r.map(|_| ())))
}

/// The result of a call as the library reports it: the error of the
/// service, and `UNAVAILABLE` for a channel that failed (MIKSPEC-0109.R6).
fn result_of(
    sent: Result<Result<(), wire::SettingsError>, mikros_rt::interfaces::__midl::Error>,
) -> Result<(), Error> {
    match sent {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(error_in(&e)),
        Err(_) => Err(Error::Unavailable),
    }
}

fn error_in(error: &wire::SettingsError) -> Error {
    match error {
        wire::SettingsError::UnknownKey => Error::UnknownKey,
        wire::SettingsError::InvalidValue => Error::InvalidValue,
        wire::SettingsError::NotAllowed => Error::NotAllowed,
        wire::SettingsError::Denied => Error::Denied,
        wire::SettingsError::NoSpace => Error::NoSpace,
        wire::SettingsError::NoResources => Error::NoResources,
        _ => Error::Unavailable,
    }
}

fn origin_in(origin: &wire::Origin) -> Origin {
    match origin {
        wire::Origin::Initial => Origin::Initial,
        wire::Origin::Self_ => Origin::SelfMade,
        _ => Origin::Other,
    }
}

fn source_in(source: &wire::Source) -> Source {
    match source {
        wire::Source::System => Source::System,
        wire::Source::User => Source::User,
        _ => Source::Default,
    }
}

fn value_in(value: &wire::Value) -> Option<Value> {
    Some(match value {
        wire::Value::Boolean(b) => Value::Bool(*b),
        wire::Value::Integer(i) => Value::Int(*i),
        wire::Value::Number(n) => Value::Number(*n),
        wire::Value::Text(t) => Value::Text(t.clone()),
        wire::Value::List(l) => Value::List(l.clone()),
        wire::Value::Unknown(_) => return None,
    })
}

fn value_out(value: &Value) -> wire::Value {
    match value {
        Value::Bool(b) => wire::Value::Boolean(*b),
        Value::Int(i) => wire::Value::Integer(*i),
        Value::Number(n) => wire::Value::Number(*n),
        Value::Text(t) => wire::Value::Text(t.clone()),
        Value::List(l) => wire::Value::List(l.clone()),
    }
}

/// The entries of an event; one with a value that this version does not
/// know is left out.
fn entries_in(entries: &[wire::Entry]) -> Vec<Entry> {
    entries
        .iter()
        .filter_map(|e| {
            Some(Entry {
                key: e.key.clone(),
                value: value_in(&e.value)?,
                source: source_in(&e.source),
            })
        })
        .collect()
}
