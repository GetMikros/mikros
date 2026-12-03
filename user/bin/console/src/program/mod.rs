//! The text console: the full-screen terminal that runs when no desktop
//! does. The session manager starts it with the `Seat` channel, through
//! which it gets the displays and input devices, and the `TextLogin`
//! channel, through which it runs setup and logs users in. It draws a
//! screen on the first display with the monospaced font, turns key
//! presses into the terminal's input with the system keyboard layout and
//! key repeat, and shows either its own login prompt or the terminal of
//! setup or of the user's session. It runs six such text consoles, each
//! with its own login prompt, setup or session, and shows one at a time:

//! Ctrl, Alt and F1 to F6 show the others, which keep their contents
//! meanwhile. With a desktop installed, which the session manager says
//! with the argument `--desktop`, screen 1 is the desktop's and the text
//! consoles are screens 2 to 7: Ctrl, Alt and F1 ask the session manager
//! to switch to the desktop, and F2 to F7 show the consoles. While no session runs on the console shown, the system log
//! fills the rows above the login prompt or setup's terminal, and while
//! Ctrl, Alt and F12 are held, the whole screen. In the diagnostic build,
//! the system overview fills the screen while Ctrl, Alt and F11 are
//! held.

mod authorizing;
mod font;
mod keyboard;
mod login;
mod logpane;
mod notify;

#[cfg(mikros_diag)]
mod overview;
mod palette;
mod process;
mod render;
mod term;
mod vt;

use crate::emulator::screen::{Modes, Screen};
use crate::input::{Owner, Route, Router, TerminalInput};
use keyboard::{Keyboard, Pressed};
use logpane::LogPane;
use mikros_evdev::codes::{EV_KEY, KEY_A};
use mikros_rt::exec::{Executor, Reactor, Spawner};
use mikros_rt::interfaces::__midl::{ClientEnd, OwnedHandle, ServerEnd};
use mikros_rt::interfaces::mikros::gpu::DisplayAsyncClient;
use mikros_rt::interfaces::mikros::input::{DeviceAsyncClient, DeviceEvent};
use mikros_rt::interfaces::mikros::service::DirectoryAsyncClient;

use mikros_rt::interfaces::mikros::session::{
    SeatAddDisplayRequest, SeatAddInputRequest, SeatAsyncServer, SeatRequest, TextLoginAsyncClient,
};
use mikros_rt::sys;
use notify::Notify;
use render::Renderer;
use std::cell::{Cell, RefCell};
use std::os::mikros::startup;
use std::rc::Rc;
use vt::{View, Vt};

/// The `USER` role, and the `id`s of the `TextLogin` and `Seat` channels.
const USER: u32 = 16;
const TEXT_LOGIN_ID: u32 = 3;
const SEAT_ID: u32 = 7;
const SAME_RIGHTS: u32 = 1 << 31;
/// The keyboard layout until `/system/config/keyboard.yaml` names one.
const LAYOUT: &str = "us";
/// The rows of the login prompt and of setup's terminal, below the log.
const PROMPT_ROWS: usize = 8;
/// The number of text consoles.
const CONSOLES: u8 = 6;

/// How the screen's rows are shared: the log's rows at the top, and
/// those of the view below them.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Layout {
    log: usize,
    view: usize,
}

pub struct Console {
    /// Whether a desktop is installed, whose screen is 1.
    desktop: bool,
    /// The `Seat` channel, for requests to switch to the desktop.
    seat: RefCell<Option<Rc<SeatAsyncServer>>>,
    /// The instance of the display drawn on, which is drawn on again when
    /// the session manager gives it again.
    display_instance: RefCell<Option<String>>,

    reactor: Reactor,
    spawner: Spawner,
    directory: DirectoryAsyncClient,
    renderer: RefCell<Option<Renderer>>,
    keyboard: RefCell<Option<Keyboard>>,
    /// The text consoles, 1 to 6, and the index of the one shown.
    vts: Vec<Rc<Vt>>,
    shown: Cell<usize>,

    /// Whether the session manager closed `TextLogin`.
    closed: Cell<bool>,
    log: LogPane,
    /// Whether Ctrl, Alt and F12 are held.
    log_held: Cell<bool>,
    /// In the diagnostic build, the system overview.
    #[cfg(mikros_diag)]
    overview: overview::Overview,

    /// The size of the grid of cells, once a display came.
    grid: Cell<(usize, usize)>,
    /// Woken when the screen changed, and when the held key changed.
    changed: Rc<Notify>,
    keys: Notify,
    /// The authorization screen and the requests waiting for it.
    auth: authorizing::Authorizing,
    /// Who gets the keys, and the key that repeats.
    router: RefCell<Router>,
}

pub(crate) fn now() -> i64 {
    let mut now = 0;
    // SAFETY: the out pointer is valid for the call.
    unsafe { sys::clock_get_monotonic(&mut now) };
    now
}

/// A copy of `raw`, which the console then owns.
fn duplicate(raw: sys::Handle) -> Option<OwnedHandle> {
    let mut out = 0;
    // SAFETY: the out pointer is valid for the call.
    let status = unsafe { sys::handle_duplicate(raw, SAME_RIGHTS, &mut out) };
    // SAFETY: the kernel just created the handle for us.
    (status == mikros_rt::OK).then(|| unsafe { OwnedHandle::from_raw(out) })
}

/// The startup handle `id` of the `USER` role, as mikros-rt's handle.
fn take(id: u32) -> Option<OwnedHandle> {
    let handle = startup::take_handle(USER, id)?;
    // SAFETY: the handle is ours, and is handed over once.
    Some(unsafe { OwnedHandle::from_raw(handle.into_raw_handle()) })
}

impl Console {
    /// The screen shown now, for `f`.
    fn with_screen<T>(&self, f: impl FnOnce(&mut Screen) -> T) -> T {
        self.vt().with_screen(f)
    }

    /// The text console shown.
    fn vt(&self) -> &Rc<Vt> {
        &self.vts[self.shown.get()]
    }

    /// Shows `screen`: asks the session manager for the desktop's, and
    /// shows a text console's itself.
    fn switch_to_screen(&self, screen: u8) {
        match (self.desktop, screen) {
            (false, number) => self.switch_to(number),

            (true, 1) => {
                if let Some(seat) = self.seat.borrow().as_ref() {
                    let _ = seat.server().send_on_switch_requested(1);
                }
            }
            (true, number) => self.switch_to(number - 1),
        }
    }

    /// Tells the session manager which screen shows when the console
    /// switched among its own since `before`, the index of the console
    /// that was shown, by its own doing (MIKSPEC-0066.R45).
    fn report_shown(&self, before: usize) {
        let now = self.shown.get();

        if now == before {
            return;
        }
        let screen = now as u8 + 1 + u8::from(self.desktop);
        if let Some(seat) = self.seat.borrow().as_ref() {
            let _ = seat.server().send_on_screen_shown(screen);
        }
    }

    /// Shows text console `number`, 1 to 6, as it was left, unless the
    /// authorization screen shows.
    fn switch_to(&self, number: u8) {
        // Not while an authorization request has the keyboard.
        if self.router.borrow().owner() != Owner::Terminal {
            return;
        }

        let Some(index) = usize::from(number)
            .checked_sub(1)
            .filter(|&i| i < self.vts.len())
        else {
            return;
        };
        if self.shown.replace(index) != index {
            self.with_screen(|s| s.touch());
            self.changed.notify();
        }
    }

    fn modes(&self) -> Modes {
        self.with_screen(|s| s.modes)
    }

    /// The rows of the log and of the view: the whole screen is the log
    /// while Ctrl, Alt and F12 are held, and the session's terminal
    /// while a session runs; otherwise the log fills the rows above the
    /// bottom `PROMPT_ROWS`.
    fn layout(&self) -> Layout {
        let rows = self.grid.get().1;
        let whole = self.log_held.get() || self.overview_shown() || self.vt().log_only.get();
        if self.authorizing() || whole {
            return Layout { log: rows, view: 0 };
        }

        match self.vt().session.get() {
            true => Layout { log: 0, view: rows },
            false => {
                let view = PROMPT_ROWS.min(rows);
                Layout {
                    log: rows - view,
                    view,
                }
            }
        }
    }

    /// Whether the system overview of the diagnostic build fills the
    /// screen, in the place of the log.
    fn overview_shown(&self) -> bool {
        #[cfg(mikros_diag)]
        return self.overview.shown();
        #[cfg(not(mikros_diag))]
        false
    }

    /// The screen of the log's rows, `cols` by `rows`, when it changed
    /// or `whole` is set: the system overview's while it shows.
    fn top_screen(&self, cols: usize, rows: usize, whole: bool) -> Option<Screen> {
        if let Some(prompt) = self.auth.shown.borrow_mut().as_mut() {
            return (prompt.take_stale() || whole).then(|| prompt.screen());
        }
        #[cfg(mikros_diag)]
        if self.overview.shown() {
            return (self.overview.take_stale() || whole).then(|| self.overview.screen(cols, rows));
        }
        (rows > 0 && (self.log.take_stale() || whole)).then(|| self.log.screen(cols, rows))
    }

    /// The columns and rows of the login prompt and of setup's terminal.
    fn prompt_size(&self) -> (usize, usize) {
        let (cols, rows) = self.grid.get();
        (cols, PROMPT_ROWS.min(rows))
    }

    /// Makes `view` what text console `vt` shows, whole, which is the
    /// terminal of a session when `session` is set.
    fn show(&self, vt: &Vt, view: View, session: bool) {
        *vt.view.borrow_mut() = view;
        vt.session.set(session);
        vt.with_screen(|s| s.touch());
        self.changed.notify();
    }

    /// Hands the bytes of a key to where the router sent them.
    fn deliver(self: &Rc<Self>, route: Route) {
        match route {
            Route::Terminal(input) => self.input(input),
            Route::Secure(request, key) => self.authorize_key(request, key),
            Route::Dropped => {}
        }
    }

    /// Takes in a key's bytes for the console shown: its terminal gets
    /// them, or its login prompt.
    fn input(self: &Rc<Self>, input: TerminalInput) {
        let bytes = input.into_bytes();
        let vt = self.vt().clone();

        match vt.term() {
            Some(term) => {
                let reactor = self.reactor.clone();
                self.spawner
                    .spawn(async move { term.type_in(&reactor, &bytes).await });
            }
            None => {
                vt.typed.borrow_mut().extend(bytes);
                vt.typed_in.notify();
            }
        }
    }

    /// Redraws the rows that changed, for as long as the console runs:
    /// those of the log when lines came, and those of the view.
    async fn redraw(self: Rc<Self>) {
        // The view's row the cursor was drawn on, which is drawn again
        // when the cursor has left it, so that it shows the cursor no
        // more.
        let mut drawn_cursor: Option<usize> = None;
        // The layout and grid drawn, which, when they change, make the
        // whole screen be drawn again.
        let mut drawn: Option<(Layout, (usize, usize))> = None;

        loop {
            self.changed.changed().await;
            let (layout, grid) = (self.layout(), self.grid.get());
            let whole = drawn != Some((layout, grid));
            drawn = Some((layout, grid));
            let log = self.top_screen(grid.0, layout.log, whole);
            let log_rows: Vec<usize> = match log {
                Some(_) => (0..layout.log).collect(),
                None => Vec::new(),
            };

            let (mut rows, cursor) = self.with_screen(|s| {
                if whole {
                    s.touch();
                }
                (s.take_dirty(), s.cursor())
            });
            let cursor_row = cursor.map(|(row, _)| row);
            rows.extend(drawn_cursor.into_iter().chain(cursor_row));
            rows.retain(|&row| row < layout.view);
            rows.sort_unstable();

            rows.dedup();
            drawn_cursor = cursor_row;
            let damaged: Vec<usize> = log_rows
                .iter()
                .copied()
                .chain(rows.iter().map(|row| row + layout.log))
                .collect();
            let mut renderer = self.renderer.borrow_mut().take();

            if let Some(r) = renderer.as_mut() {
                if let Some(log) = &log {
                    r.draw(log, &log_rows, 0);
                }
                self.with_screen(|s| r.draw(s, &rows, layout.log));
                let _ = r.present(&damaged).await;
            }
            if self.renderer.borrow().is_none() {
                *self.renderer.borrow_mut() = renderer;
            }
        }
    }

    /// Repeats the held key, for as long as the console runs.
    async fn repeat(self: Rc<Self>) {
        loop {
            let next = self.router.borrow().next_repeat();
            match next {
                Some(at) => {
                    let sleep = self.reactor.sleep_until(at);
                    first(self.keys.changed(), sleep).await;
                }
                None => self.keys.changed().await,
            }

            let modes = self.modes();
            let keyboard = self.keyboard.borrow();
            let route = self.router.borrow_mut().repeat(now(), |code| {
                keyboard.as_ref().and_then(|k| k.bytes_of(code, &modes))
            });
            drop(keyboard);
            self.deliver(route);
        }
    }

    /// Draws on the display `display` of `instance`: the first one
    /// given, or the same one given again after it was taken away.
    async fn add_display(
        self: Rc<Self>,
        instance: String,
        display: ClientEnd<mikros_rt::interfaces::mikros::gpu::Display>,
    ) {
        let drawn_on = self.display_instance.borrow().clone();

        if drawn_on.is_some_and(|drawn_on| drawn_on != instance) {
            return;
        }
        *self.display_instance.borrow_mut() = Some(instance);
        *self.renderer.borrow_mut() = None;
        let display = DisplayAsyncClient::new(display, self.reactor.clone());

        let renderer = match Renderer::new(display, process::current()).await {
            Ok(renderer) => renderer,
            Err(why) => {
                eprintln!("console: the display cannot be used: {why}");
                return;
            }
        };

        let (cols, rows) = renderer.grid();
        self.grid.set((cols, rows));
        *self.renderer.borrow_mut() = Some(renderer);

        // Every console gets the grid: a session's terminal all its rows,
        // the login prompt and setup's terminal those below the log.
        for vt in self.vts.clone() {
            let vt_rows = match vt.session.get() {
                true => rows,
                false => PROMPT_ROWS.min(rows),
            };
            match vt.term() {
                Some(term) => term.resize(cols, vt_rows).await,
                None => vt.with_screen(|s| s.resize(cols, vt_rows)),
            }
        }

        self.with_screen(|s| s.touch());
        self.changed.notify();
    }

    /// Reads key events of the input device `device` while it is open.
    async fn add_input(
        self: Rc<Self>,
        instance: String,
        device: ClientEnd<mikros_rt::interfaces::mikros::input::Device>,
        accepted: bool,
    ) {
        let device = DeviceAsyncClient::new(device, self.reactor.clone());

        let Ok(info) = device.get_info().await else {
            return;
        };
        let keyboard = info.info.keys[usize::from(KEY_A / 8)] & (1 << (KEY_A % 8)) != 0;
        if !keyboard {
            return;
        }

        // Key events of a keyboard that is not accepted are not acted on.
        if !accepted {
            eprintln!(
                "console: the keyboard {} ({instance}) is not accepted",
                info.info.name
            );
            return;
        }

        // A keyboard given again starts without held keys, whose releases
        // went to the other owner.
        {
            let names = mikros_xkb::Names {
                layout: LAYOUT.into(),
                ..Default::default()
            };

            match mikros_xkb::Keymap::new(&names) {
                Some(keymap) => *self.keyboard.borrow_mut() = Some(Keyboard::new(keymap)),
                None => {
                    eprintln!("console: the keymap cannot be compiled");
                    return;
                }
            }
        }

        while let Ok(DeviceEvent::OnEvents(batch)) = device.next_event().await {
            for event in batch
                .events
                .iter()
                .filter(|e| e.r#type == EV_KEY && e.value != 2)
            {
                let modes = self.modes();
                let pressed = self
                    .keyboard
                    .borrow_mut()
                    .as_mut()
                    .map(|k| k.key(event.code, event.value, &modes));

                let repeats = self
                    .keyboard
                    .borrow()
                    .as_ref()
                    .is_some_and(|k| k.repeats(event.code));
                if event.value == 0 {
                    self.router.borrow_mut().release(event.code);
                }

                self.keys.notify();
                let held = self
                    .keyboard
                    .borrow()
                    .as_ref()
                    .is_some_and(Keyboard::log_view);
                if self.log_held.replace(held) != held {
                    self.changed.notify();
                }

                #[cfg(mikros_diag)]
                {
                    let shown = self
                        .keyboard
                        .borrow()
                        .as_ref()
                        .is_some_and(Keyboard::overview);
                    if self.overview.set_shown(shown) {
                        self.changed.notify();
                    }
                }

                match pressed {
                    Some(Pressed::Bytes(bytes)) => {
                        // The key goes to the owner of the keyboard when
                        // it was pressed, which the device's time says.
                        let route = self.router.borrow_mut().press(
                            event.code,
                            event.timestamp,
                            Some(bytes),
                            repeats,
                            now(),
                        );

                        self.deliver(route);
                    }

                    Some(Pressed::Switch(screen)) => {
                        let before = self.shown.get();
                        self.switch_to_screen(screen);
                        self.report_shown(before);
                    }
                    Some(Pressed::LogView) | Some(Pressed::Nothing) | None => {}
                    #[cfg(mikros_diag)]
                    Some(Pressed::Overview) => {}
                }
            }
        }

        // The device is gone, as when the desktop takes the keyboard: the
        // release of a key held meanwhile goes to its new reader, so the
        // key must not go on repeating here.
        self.router.borrow_mut().stop_repeat();
        self.keys.notify();
    }

    async fn serve_seat(self: Rc<Self>, seat: OwnedHandle) {
        let server = Rc::new(SeatAsyncServer::new(
            ServerEnd::new(seat),
            self.reactor.clone(),
        ));
        *self.seat.borrow_mut() = Some(server.clone());

        while let Ok(request) = server.next().await {
            match request {
                SeatRequest::AddDisplay(SeatAddDisplayRequest { instance, display }) => {
                    self.spawner
                        .spawn(self.clone().add_display(instance, display));
                }

                SeatRequest::AddInput(SeatAddInputRequest {
                    instance,
                    device,
                    accepted,
                }) => {
                    self.spawner
                        .spawn(self.clone().add_input(instance, device, accepted));
                }

                // The desktop's screen is not the console's to show.
                SeatRequest::SetScreen(screen) => match (self.desktop, screen.screen) {
                    (true, 1) => {}
                    (_, screen) => self.switch_to_screen(screen),
                },
            }
        }
    }
}

/// Completes when the first of `a` and `b` completes.
pub(crate) async fn first<A: std::future::Future, B: std::future::Future>(a: A, b: B) {
    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);

    std::future::poll_fn(|cx| {
        if a.as_mut().poll(cx).is_ready() || b.as_mut().poll(cx).is_ready() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await
}

pub fn main() {
    let (Some(text_login), Some(seat)) = (take(TEXT_LOGIN_ID), take(SEAT_ID)) else {
        eprintln!("console: the TextLogin and Seat channels are missing");
        std::process::exit(1);
    };

    let Some(directory) = duplicate(std::os::mikros::directory().as_raw_handle()) else {
        std::process::exit(1);
    };

    // The records about the authorization screen go to the log service
    // (MIKSPEC-0067.R25), through a handle of the directory of its own,
    // since connecting calls on the channel before anything else uses it.
    if let Some(second) = duplicate(std::os::mikros::directory().as_raw_handle()) {
        mikros_rt::log::connect(&ClientEnd::new(second));
    }
    let Ok(mut executor) = Executor::new() else {
        std::process::exit(1);
    };
    let reactor = executor.reactor().clone();
    let spawner = executor.spawner().clone();

    let console = Rc::new(Console {
        desktop: std::env::args().skip(1).any(|a| a == "--desktop"),
        seat: RefCell::new(None),
        display_instance: RefCell::new(None),
        reactor: reactor.clone(),
        spawner: spawner.clone(),
        directory: DirectoryAsyncClient::new(ClientEnd::new(directory), reactor.clone()),
        renderer: RefCell::new(None),
        keyboard: RefCell::new(None),
        vts: (1..=CONSOLES)
            .map(|n| Vt::new(n, render::MIN_COLS, PROMPT_ROWS))
            .collect(),

        shown: Cell::new(0),
        closed: Cell::new(false),
        log: LogPane::new(),
        log_held: Cell::new(false),
        #[cfg(mikros_diag)]
        overview: overview::Overview::default(),
        grid: Cell::new((render::MIN_COLS, render::MIN_ROWS)),
        changed: Rc::new(Notify::default()),
        keys: Notify::default(),
        auth: authorizing::Authorizing::default(),
        router: RefCell::new(Router::default()),
    });

    let text_login = Rc::new(TextLoginAsyncClient::new(
        ClientEnd::new(text_login),
        reactor.clone(),
    ));
    *console.auth.text_login.borrow_mut() = Some(text_login.clone());
    spawner.spawn(console.clone().serve_seat(seat));
    spawner.spawn(console.clone().redraw());
    spawner.spawn(logpane::follow(console.clone()));

    #[cfg(mikros_diag)]
    spawner.spawn(overview::follow(console.clone()));
    spawner.spawn(console.clone().repeat());
    for vt in console.vts.clone() {
        spawner.spawn(login::run(console.clone(), vt, text_login.clone()));
    }
    executor.block_on(login::events(console, text_login));
}
