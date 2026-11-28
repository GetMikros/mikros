//! The screens of the setup, drawn with Elegance: a page for each step
//! (MIKSPEC-0104.R2) with its way back, the line that tells why a step
//! failed, and the page that says the setup is complete (MIKSPEC-0104.R7).

use super::data::{self, Keyboard};
use super::services::{self, Action};
use crate::model::{self, HOST_SUGGESTED, STEPS, Step};
use elegance::prelude::*;
use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;

/// What the pages show and the person fills in, as states of the UI thread.
struct Ui {
    step: State<Step>,
    error: State<String>,
    busy: State<bool>,
    keyboards: Rc<Vec<Keyboard>>,
    keyboard_labels: Rc<Vec<String>>,
    keyboard_filter: State<String>,
    keyboard: State<usize>,
    zones: Rc<Vec<String>>,
    zone_filter: State<String>,
    zone: State<usize>,
    host: State<String>,
    name: State<String>,
    full_name: State<String>,
    password: State<String>,
    again: State<String>,
}

thread_local! {
    /// The state that the results of the calls change, on the UI thread.
    static UI: RefCell<Option<Rc<Ui>>> = const { RefCell::new(None) };
}

pub fn run() -> ExitCode {
    let result = App::new()
        .window(
            WindowDesc::new("Setup")
                .size(1280, 800)
                .fullscreen(true)
                .title_bar(TitleBar::Hidden),
            Setup,
        )
        .run();
    // The only way to exit with 0 is the button of the completion page
    // (MIKSPEC-0104.R7): a window that closes before ends the program with a
    // status that is not 0.
    let _ = result;
    ExitCode::FAILURE
}

impl Ui {
    fn new() -> Rc<Ui> {
        let keyboards = data::keyboards();
        let keyboard_labels: Vec<String> = keyboards.iter().map(|k| k.label.clone()).collect();
        let first_keyboard = keyboards
            .iter()
            .position(|k| k.code == "us" && k.variant.is_empty())
            .unwrap_or(0);
        let zones = data::zone_names();
        let current = services::zone().unwrap_or_default();
        let first_zone = zones
            .iter()
            .position(|z| *z == current)
            .or_else(|| zones.iter().position(|z| z == "UTC"))
            .unwrap_or(0);
        let ui = Rc::new(Ui {
            step: State::new(Step::Keyboard),
            error: State::new(String::new()),
            busy: State::new(false),
            keyboards: Rc::new(keyboards),
            keyboard_labels: Rc::new(keyboard_labels),
            keyboard_filter: State::new(String::new()),
            keyboard: State::new(first_keyboard),
            zones: Rc::new(zones),
            zone_filter: State::new(String::new()),
            zone: State::new(first_zone),
            host: State::new(HOST_SUGGESTED.to_owned()),
            name: State::new(String::new()),
            full_name: State::new(String::new()),
            password: State::new(String::new()),
            again: State::new(String::new()),
        });
        UI.with(|slot| *slot.borrow_mut() = Some(ui.clone()));
        ui
    }

    /// The call that the current step makes once confirmed, or why it cannot be
    /// made yet.
    fn action(&self) -> Result<Action, String> {
        match self.step.get() {
            Step::Keyboard => {
                let keyboard = &self.keyboards[self.keyboard.get().min(self.keyboards.len() - 1)];
                Ok(Action::Keyboard {
                    layout: keyboard.code.clone(),
                    variant: keyboard.variant.clone(),
                })
            }
            Step::Zone => Ok(Action::Zone(
                self.zones[self.zone.get().min(self.zones.len() - 1)].clone(),
            )),
            Step::Host => {
                let host = self.host.get().trim().to_owned();
                match model::valid_host(&host) {
                    true => Ok(Action::Host(host)),
                    false => Err(
                        "A name has 1 to 63 letters, digits and hyphens, and neither starts nor ends with a hyphen."
                            .to_owned(),
                    ),
                }
            }
            Step::User => {
                let (name, full_name) = (self.name.get(), self.full_name.get());
                let (password, again) = (self.password.get(), self.again.get());
                match model::user_problem(&name, &full_name, &password, &again) {
                    Some(problem) => Err(problem.to_owned()),
                    None => Ok(Action::User {
                        name,
                        full_name,
                        password,
                    }),
                }
            }
            Step::Done => Err(String::new()),
        }
    }

    /// Confirms the current step: makes its call on a thread of its own, and goes on
    /// when the call succeeded.
    fn confirm(&self) {
        if self.busy.get() {
            return;
        }
        let action = match self.action() {
            Ok(action) => action,
            Err(problem) => {
                self.error.set(problem);
                return;
            }
        };
        let step = self.step.get();
        if step == Step::User {
            // The password is not kept here once it is sent; the text
            // editor of the field is Elegance's.
            self.password.set(String::new());
            self.again.set(String::new());
        }
        self.error.set(String::new());
        self.busy.set(true);
        let started = std::thread::Builder::new()
            .name("call".to_owned())
            .spawn(move || {
                let result = services::perform(action);
                elegance::post_to_ui_thread(move || deliver(step, result));
            });
        if started.is_err() {
            self.busy.set(false);
            self.error
                .set("The setup could not start its call.".to_owned());
        }
    }

    fn back(&self) {
        if !self.busy.get() {
            self.error.set(String::new());
            self.step.set(self.step.get().back());
        }
    }
}

/// Shows what a step's call came to.
fn deliver(step: Step, result: Result<(), String>) {
    let Some(ui) = UI.with(|slot| slot.borrow().clone()) else {
        return;
    };
    ui.busy.set(false);
    match result {
        Ok(()) => {
            // The log line tells the first-boot run that a step is through.
            eprintln!("desktopsetup: confirmed {step:?}");
            ui.step.set(step.next());
        }
        Err(line) => ui.error.set(line),
    }
}

const WHITE: Color = Color::WHITE;

/// A row of a list of choices, the chosen one with the accent.
#[component]
fn Row(index: usize, label: String, selected: State<usize>) -> impl IntoView {
    elg! {
        HStack {
            Text(label).font(Font::system(16.0, .regular)).foreground_style(WHITE)
            Spacer()
        }
        .padding(horizontal: 14, vertical: 9)
        .frame(max_width: .infinity)
        .background_in(
            move || if selected.get() == index { Color::hex(0x0A84FF) } else { Color::rgba(255, 255, 255, 0.08) },
            RoundedRectangle(8)
        )
        .on_activate(move || selected.set(index))
    }
}

/// A list of choices that a filter narrows down. Enter in the search field
/// confirms the chosen row; a search chooses its first row when the chosen
/// one does not match.
#[component]
fn Choices(
    labels: Rc<Vec<String>>,
    filter: State<String>,
    selected: State<usize>,
    focus: State<bool>,
    confirm: Rc<dyn Fn()>,
) -> impl IntoView {
    let rows = {
        let labels = labels.clone();
        move || {
            let shown = model::filter_indices(&labels, &filter.get());
            if let Some(&first) = shown.first()
                && !shown.contains(&selected.peek())
            {
                selected.set(first);
            }
            shown
                .into_iter()
                .map(|i| (i, labels[i].clone()))
                .collect::<Vec<_>>()
        }
    };
    elg! {
        VStack(spacing: 10) {
            TextField("Search", filter, on_submit: move || confirm())
                .focused(focus)
                .frame(width: 520)
            ScrollView {
                LazyVStack(spacing: 2) {
                    ForEach(rows, id: |entry: &(usize, String)| entry.0) { entry in
                        Row(index: entry.0, label: entry.1.clone(), selected: selected)
                    }
                }
            }
            .frame(width: 520, height: 360)
        }
    }
}

fn title(text: &'static str, line: &'static str) -> View {
    elg! {
        VStack(spacing: 8) {
            Text(text).font(Font::system(34.0, .bold)).foreground_style(WHITE)
            Text(line).font(Font::system(17.0, .regular)).foreground_style(Color::rgba(255, 255, 255, 0.75))
        }
    }
    .into_view()
}

#[component]
fn Setup() -> impl IntoView {
    let ui = Ui::new();
    let step = ui.step;
    let error = ui.error;
    let busy = ui.busy;
    let (keyboard_labels, keyboard_filter, keyboard) =
        (ui.keyboard_labels.clone(), ui.keyboard_filter, ui.keyboard);
    let (zone_labels, zone_filter, zone) = (ui.zones.clone(), ui.zone_filter, ui.zone);
    let (host, name, full_name) = (ui.host, ui.name, ui.full_name);
    let (password, again) = (ui.password, ui.again);
    let next = ui.clone();
    let back = ui.clone();
    let submit: Rc<dyn Fn()> = {
        let ui = ui.clone();
        Rc::new(move || ui.confirm())
    };
    // Each page asks for the keyboard focus for its first field.
    let (focus_keyboard, focus_zone) = (State::new(true), State::new(true));
    let (focus_host, focus_name, focus_done) =
        (State::new(true), State::new(true), State::new(true));
    let (submit_keyboard, submit_zone, submit_host, submit_user) = (
        submit.clone(),
        submit.clone(),
        submit.clone(),
        submit.clone(),
    );
    elg! {
        VStack(spacing: 24) {
            Spacer()
            Text(move || match step.get().number() {
                Some(number) => format!("Step {number} of {STEPS}"),
                None => String::new(),
            })
            .font(Font::system(15.0, .medium))
            .foreground_style(Color::rgba(255, 255, 255, 0.6))
            match step.get() {
                Step::Keyboard => VStack(spacing: 20) {
                    { title("Keyboard layout", "Choose the layout of your keyboard.") }
                    Choices(labels: keyboard_labels.clone(), filter: keyboard_filter, selected: keyboard, focus: focus_keyboard, confirm: submit_keyboard.clone())
                }
                .on_appear(|| eprintln!("desktopsetup: showing Keyboard")),
                Step::Zone => VStack(spacing: 20) {
                    { title("Time zone", "Choose where you are.") }
                    Choices(labels: zone_labels.clone(), filter: zone_filter, selected: zone, focus: focus_zone, confirm: submit_zone.clone())
                }
                .on_appear(|| eprintln!("desktopsetup: showing Zone")),
                Step::Host => VStack(spacing: 20) {
                    { title("Name of the computer", "How this computer is called on a network.") }
                    TextField("Computer name", host, on_submit: { let again = submit_host.clone(); move || again() }).focused(focus_host).frame(width: 420)
                }
                .on_appear(|| eprintln!("desktopsetup: showing Host")),
                Step::User => VStack(spacing: 14) {
                    { title("Your account", "You administer this computer.") }
                    TextField("User name", name).focused(focus_name).frame(width: 420)
                    TextField("Full name", full_name).frame(width: 420)
                    TextField("Password", password, secure: true).frame(width: 420)
                    TextField("Repeat the password", again, secure: true, on_submit: { let again = submit_user.clone(); move || again() }).frame(width: 420)
                }
                .on_appear(|| eprintln!("desktopsetup: showing User")),
                Step::Done => VStack(spacing: 20) {
                    { title("The setup is complete", "Your computer is ready. Log in with your account next.") }
                }
                .on_appear(|| eprintln!("desktopsetup: showing Done")),
            }
            Text(move || error.get())
                .font(Font::system(15.0, .regular))
                .foreground_style(Color::hex(0xFF8A80))
                .frame(height: 24)
            HStack(spacing: 14) {
                if step.get() != Step::Done && step.get() != Step::Keyboard {
                    Button("Back", move || back.back())
                }
                if step.get() == Step::Done {
                    Button("Finish", || std::process::exit(0)).focused(focus_done)
                } else {
                    Button(action: move || next.confirm()) {
                        Text(move || if step.get() == Step::User { "Create the account" } else { "Continue" })
                    }
                    .disabled(move || busy.get())
                }
            }
            Spacer()
        }
        .frame(max_width: .infinity, max_height: .infinity)
        .background(Color::hex(0x1B2230))
    }
}
