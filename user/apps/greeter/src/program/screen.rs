//! The screen, drawn with Elegance: the users, the password of the
//! selected one, what went wrong, and the buttons for restart and shutdown.

use super::clock;
use super::login::{Event, Request, Service};
use crate::model::{self, Failure, Power, User};
use elegance::prelude::*;
use std::cell::{Cell, RefCell};
use std::process::ExitCode;
use std::rc::Rc;

/// The ticks, a second each, between two readings of the time zone.
const ZONE_EVERY: u32 = 30;

/// What the screen shows, as states of the UI thread.
struct Ui {
    users: State<Vec<User>>,
    selected: State<usize>,
    password: State<String>,
    message: State<String>,

    busy: State<bool>,
    /// The line of the welcome screen once the credentials are right, and
    /// empty while the form shows.
    welcome: State<String>,
    /// Whether a restart or a shutdown is under way, which a second click
    /// does not start again.
    powering: Cell<bool>,

    /// The date and the time of day, as the lines that the screen shows.
    date: State<String>,
    time: State<String>,
    /// How many times `tick` ran, to read the time zone again from time
    /// to time.
    ticks: Cell<u32>,
    service: Option<Service>,
    /// The window, which the welcome screen asks whether its frame was
    /// presented.
    window: RefCell<Option<WindowHandle>>,
}

thread_local! {
    /// The state that events from the login thread change, on the UI
    /// thread.
    static UI: RefCell<Option<Rc<Ui>>> = const { RefCell::new(None) };
}

pub fn run() -> ExitCode {
    let app = App::new();
    // F12 is an ordinary key here, not the key of the inspector
    // (ELGSPEC-0044.R2, ELGSPEC-0044.R3).
    app.inspector(false);

    let result = app
        .window(
            WindowDesc::new("Greeter")
                .size(1280, 800)
                .fullscreen(true)
                .title_bar(TitleBar::Hidden),
            Screen,
        )
        .run();
    result.unwrap_or(ExitCode::FAILURE)
}

impl Ui {
    fn new() -> Rc<Ui> {
        let service = Service::start(|event| {
            elegance::post_to_ui_thread(move || deliver(event));
        });

        let ui = Rc::new(Ui {
            users: State::new(Vec::new()),
            selected: State::new(0),
            password: State::new(String::new()),
            message: State::new(String::new()),
            busy: State::new(false),

            welcome: State::new(String::new()),
            powering: Cell::new(false),
            date: State::new(String::new()),
            time: State::new(String::new()),
            ticks: Cell::new(0),
            service,
            window: RefCell::new(None),
        });

        ui.tick();
        UI.with(|slot| *slot.borrow_mut() = Some(ui.clone()));
        ui
    }

    /// Shows the local time now, or nothing when it cannot be told.
    fn tick(&self) {
        let ticks = self.ticks.get();
        self.ticks.set(ticks.wrapping_add(1));
        if ticks % ZONE_EVERY == 1 {
            clock::refresh();
        }

        let (date, time) = clock::now().map_or_else(Default::default, |moment| {
            (moment.date_line(), moment.time_line())
        });
        if self.time.get() != time {
            self.time.set(time);
        }
        if self.date.get() != date {
            self.date.set(date);
        }
    }

    /// Asks the service for `request`, or says that there is none.
    fn ask(&self, request: Request) -> bool {
        let sent = self.service.as_ref().is_some_and(|s| s.send(request));
        if !sent {
            self.message.set(Failure::Unavailable.message().to_owned());
        }
        sent
    }

    /// Sends the password of the selected user and empties the field, so
    /// that this thread keeps none. The field's own text editor still holds
    /// what was typed, which only Elegance can wipe (MIKSPEC-0075.R34).
    fn log_in(&self) {
        let users = self.users.get();
        let index = self.selected.get();
        let password = self.password.get();
        if !model::may_log_in(users.len(), index, &password, self.busy.get()) {
            return;
        }

        // The state's own copy is overwritten; the copy that goes to the
        // service is consumed by the call, which this program cannot wipe.
        self.password.update(model::wipe);
        self.message.set(String::new());
        self.busy.set(true);

        let sent = self.ask(Request::Login {
            name: users[index].name.clone(),
            password,
        });
        if !sent {
            self.busy.set(false);
        }
    }

    fn power(&self, power: Power) {
        if self.powering.replace(true) {
            return;
        }
        self.message.set(String::new());
        if !self.service.as_ref().is_some_and(|s| s.power(power)) {
            self.powering.set(false);
            self.message.set(Failure::Power.message().to_owned());
        }
    }
}

/// Shows what the login thread found.
fn deliver(event: Event) {
    let Some(ui) = UI.with(|slot| slot.borrow().clone()) else {
        return;
    };
    let failed = |result: Result<(), Failure>| match result {
        Ok(()) => String::new(),
        Err(failure) => failure.message().to_owned(),
    };

    match event {
        Event::Authenticated(full_name) => {
            ui.welcome.set(format!("Welcome back, {full_name}"));

            // Asked in the turn that changed the screen, so that it is
            // about the frame that shows the welcome (ELGSPEC-0045.R6).
            if let Some(window) = ui.window.borrow().as_ref() {
                window.on_presented(|_| {
                    let ui = UI.with(|slot| slot.borrow().clone());
                    if let Some(service) = ui.as_ref().and_then(|ui| ui.service.as_ref()) {
                        service.welcome_presented();
                    }
                });
            }
        }

        Event::Users(Ok(users)) => {
            ui.selected.set(0);
            let none = users.is_empty();
            ui.users.set(users);
            ui.message.set(if none {
                Failure::NoUsers.message().to_owned()
            } else {
                String::new()
            });
        }

        Event::Users(Err(failure)) => ui.message.set(failure.message().to_owned()),
        Event::Login(result) => {
            ui.busy.set(false);
            // A login that failed after the welcome shows the form again
            // with the failure; one that worked keeps the welcome until
            // the compositor ends.
            if result.is_err() {
                ui.welcome.set(String::new());
            }
            ui.message.set(failed(result));
        }

        Event::Power(result) => {
            ui.powering.set(false);
            ui.message.set(failed(result));
        }
    }
}

/// The avatar of a user and the name under it; the selected one has a ring.
#[component]
fn Chip(index: usize, user: User, selected: State<usize>) -> impl IntoView {
    let name = user.label().to_owned();
    let initial = user.initial();

    elg! {
        VStack(spacing: 10) {
            ZStack {
                Circle().fill(Color::rgb(66, 74, 92))
                Text(initial).font(Font::system(34.0, .semibold)).foreground_style(Color::WHITE)
                Circle()
                    .stroke(Color::WHITE, 3)
                    .opacity(move || if selected.get() == index { 1.0 } else { 0.0 })
            }
            .frame(84, 84)

            Text(name).font(Font::system(15.0, .medium)).foreground_style(Color::rgba(255, 255, 255, 0.9))
        }
        .padding(8)
        .on_activate(move || selected.set(index))
    }
}

#[component]
fn Screen() -> impl IntoView {
    let ui = Ui::new();
    *ui.window.borrow_mut() = Some(EnvironmentValues::current().window());
    let (users, selected, message) = (ui.users, ui.selected, ui.message);
    // The field's edits go through a setter that overwrites the value that
    // they replace; the value that the field hands over is kept as it is.
    let state = ui.password;

    let password = Binding::new(
        move || state.get(),
        move |text: String| {
            state.update(|old| {
                model::wipe(old);
                *old = text;
            });
        },
    );

    let (date, time) = (ui.date, ui.time);
    let welcome = ui.welcome;
    let focus = State::new(true);
    let submit = ui.clone();
    let restart = ui.clone();
    let shut_down = ui.clone();
    let start = ui.clone();
    let tick = ui.clone();

    elg! {
        ZStack(alignment: .center) {
            VStack(spacing: 0) {
                Spacer().frame(height: 72)
                Text(move || date.get()).font(Font::system(24.0, .medium)).foreground_style(Color::rgba(255, 255, 255, 0.85))
                Text(move || time.get()).font(Font::system(128.0, .bold)).foreground_style(Color::WHITE)
                Spacer()
                HStack(spacing: 16) {
                    ForEach(move || users.get().into_iter().enumerate().collect::<Vec<_>>(), id: |entry: &(usize, User)| entry.0) { entry in
                        Chip(index: entry.0, user: entry.1.clone(), selected: selected)
                    }
                }

                TextField("Password", password, secure: true, on_submit: move || submit.log_in())
                    .focused(focus)
                    .on_key_press_capture(.up, move || selected.set(model::step(selected.get(), users.get().len(), false)))
                    .on_key_press_capture(.down, move || selected.set(model::step(selected.get(), users.get().len(), true)))
                    .frame(width: 280)
                    .padding(top: 12)

                Text(move || message.get())
                    .font(Font::system(15.0, .regular))
                    .foreground_style(Color::hex(0xFF8A80))
                    .frame(height: 28)
                    .padding(top: 8)
                Spacer().frame(height: 72)
            }

            VStack {
                Spacer()
                HStack(spacing: 12) {
                    Spacer()
                    Button("Restart", move || restart.power(Power::Restart))

                    Button("Shut down", move || shut_down.power(Power::ShutDown))
                }
                .padding(24)
            }

            VStack(spacing: 28) {
                Spacer()
                Text(move || welcome.get()).font(Font::system(44.0, .semibold)).foreground_style(Color::WHITE)
                Progress().frame(width: 240)

                Spacer()
            }
            .frame(max_width: .infinity, max_height: .infinity)
            .background(Color::hex(0x1B2230))
            .opacity(move || if welcome.get().is_empty() { 0.0 } else { 1.0 })
            .allows_hit_testing(false)
        }
        .frame(max_width: .infinity, max_height: .infinity)
        .background(Color::hex(0x1B2230))
        .on_appear(move || {
            start.ask(Request::Users);

            // The timer ends with the view, so the handle is not kept.
            let again = tick.clone();
            let _ = every(1.0, move || again.tick());
        })
    }
}
