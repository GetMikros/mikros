//! What the taskbar knows and decides (MIKSPEC-0075.R42): the windows that the
//! compositor lists, one button for each window of its output that has no
//! parent and is in no tile group and one for each tile group, which button
//! has which state, what a click on it does, and the form that the taskbar
//! takes. It draws nothing itself.

/// The states of a window that `mikros_toplevel_handle_v1` reports
/// (MIKSPEC-0076.R27).
pub const FOCUSED: u32 = 1;
pub const MINIMIZED: u32 = 2;
pub const MAXIMIZED: u32 = 3;
pub const FULLSCREEN: u32 = 4;
pub const ATTENTION: u32 = 5;

/// A window as the taskbar knows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Window {
    pub handle: u32,
    pub title: String,
    pub app_id: String,
    pub focused: bool,
    pub minimized: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    pub attention: bool,
    /// The number of its tile group, 0 for none, and its slot in thousandths
    /// of the work area: x, y, width and height.
    pub group: u32,
    pub slot: [u32; 4],
    pub output: Option<u32>,
    pub parent: Option<u32>,
    /// When it was listed, and when it had the focus last, in counts.
    listed: u64,
    focused_at: u64,
}

impl Window {
    /// Takes the states of a `state` event.
    pub fn set_states(&mut self, states: &[u32]) {
        self.focused = states.contains(&FOCUSED);
        self.minimized = states.contains(&MINIMIZED);
        self.maximized = states.contains(&MAXIMIZED);
        self.fullscreen = states.contains(&FULLSCREEN);
        self.attention = states.contains(&ATTENTION);
    }
}

/// The form that the taskbar takes (MIKSPEC-0075.R42): `Gap` keeps a gap to
/// the edges of its output and `Filled` touches them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Gap,
    Filled,
}

/// A button: the windows that it stands for, which are one for a window of no
/// group and those of a tile group, in the arrangement of their slots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub windows: Vec<Window>,
}

/// What a click on a button asks the compositor for.
#[derive(Debug, PartialEq, Eq)]
pub enum Click {
    /// Minimize these windows.
    Minimize(Vec<u32>),
    /// Activate this window.
    Activate(u32),
}

impl Button {
    /// Whether any window of the button has the focus.
    pub fn focused(&self) -> bool {
        self.windows.iter().any(|w| w.focused)
    }

    /// What a click does: minimize every window of the button when one of
    /// them has the focus, and activate the window that had the focus last
    /// otherwise (MIKSPEC-0075.R42).
    pub fn click(&self) -> Option<Click> {
        if self.focused() {
            return Some(Click::Minimize(
                self.windows.iter().map(|w| w.handle).collect(),
            ));
        }
        let last = self.windows.iter().max_by_key(|w| w.focused_at)?;
        Some(Click::Activate(last.handle))
    }
}

/// The windows of the compositor's list.
#[derive(Default)]
pub struct Taskbar {
    windows: Vec<Window>,
    count: u64,
}

impl Taskbar {
    /// The window of `handle`, which a new one is made for when it is not
    /// listed yet.
    pub fn window(&mut self, handle: u32) -> &mut Window {
        if let Some(i) = self.windows.iter().position(|w| w.handle == handle) {
            return &mut self.windows[i];
        }
        self.count += 1;
        let listed = self.count;
        self.windows.push(Window {
            handle,
            listed,
            ..Window::default()
        });
        self.windows
            .last_mut()
            .expect("a window that was just made")
    }

    /// The compositor sent `done` for `handle`: what it reported is whole.
    pub fn done(&mut self, handle: u32) {
        self.count += 1;
        let at = self.count;
        let window = self.window(handle);
        if window.focused {
            window.focused_at = at;
        }
    }

    /// The window of `handle` is gone.
    pub fn closed(&mut self, handle: u32) {
        self.windows.retain(|w| w.handle != handle);
    }

    /// The windows that are on `output`, or all when the output is not told.
    fn on(&self, output: Option<u32>) -> impl Iterator<Item = &Window> {
        self.windows
            .iter()
            .filter(move |w| output.is_none() || w.output.is_none() || w.output == output)
    }

    /// The buttons of the taskbar of `output`, in the order the windows were
    /// listed, a tile group at the place of its window that was listed first.
    pub fn buttons(&self, output: Option<u32>) -> Vec<Button> {
        let mut buttons: Vec<Button> = Vec::new();
        let mut groups: Vec<u32> = Vec::new();

        for w in self.on(output) {
            if w.group != 0 {
                if groups.contains(&w.group) {
                    continue;
                }
                groups.push(w.group);
                let mut windows: Vec<Window> = self
                    .on(output)
                    .filter(|m| m.group == w.group)
                    .cloned()
                    .collect();
                // The arrangement of their slots: from the top, and from the left.
                windows.sort_by_key(|m| (m.slot[1], m.slot[0]));
                buttons.push(Button { windows });
            } else if w.parent.is_none() {
                buttons.push(Button {
                    windows: vec![w.clone()],
                });
            }
        }
        buttons
    }

    /// The form of the taskbar of `output` when the user chose `chosen`: the
    /// filled one when the user chose it, or while a window on the output that
    /// is not minimized is maximized.
    pub fn form(&self, output: Option<u32>, chosen: Form) -> Form {
        let maximized = self.on(output).any(|w| w.maximized && !w.minimized);
        if chosen == Form::Filled || maximized {
            Form::Filled
        } else {
            Form::Gap
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lists a window with `states`, in the group `group` at `slot`.
    fn list(bar: &mut Taskbar, handle: u32, states: &[u32], group: u32, slot: [u32; 4]) {
        let w = bar.window(handle);
        w.app_id = format!("app.{handle}");
        w.set_states(states);
        (w.group, w.slot) = (group, slot);
        bar.done(handle);
    }

    fn handles(buttons: &[Button]) -> Vec<Vec<u32>> {
        buttons
            .iter()
            .map(|b| b.windows.iter().map(|w| w.handle).collect())
            .collect()
    }

    #[test]
    fn has_a_button_for_each_window_without_a_parent_and_each_group() {
        let mut bar = Taskbar::default();
        list(&mut bar, 1, &[], 0, [0; 4]);
        list(&mut bar, 2, &[], 7, [500, 0, 500, 1000]);
        list(&mut bar, 3, &[], 0, [0; 4]);
        list(&mut bar, 4, &[], 7, [0, 0, 500, 1000]);
        bar.window(5).parent = Some(1);
        bar.done(5);

        // The group is at the place of its window that was listed first, and
        // its windows are in the arrangement of their slots.
        assert_eq!(handles(&bar.buttons(None)), [vec![1], vec![4, 2], vec![3]]);
        bar.closed(1);
        assert_eq!(handles(&bar.buttons(None)), [vec![4, 2], vec![3]]);
    }

    #[test]
    fn a_click_minimizes_a_focused_button_and_activates_the_one_that_had_the_focus_last() {
        let mut bar = Taskbar::default();
        list(&mut bar, 1, &[FOCUSED], 0, [0; 4]);
        list(&mut bar, 2, &[], 0, [0; 4]);
        let buttons = bar.buttons(None);
        assert_eq!(buttons[0].click(), Some(Click::Minimize(vec![1])));
        assert_eq!(buttons[1].click(), Some(Click::Activate(2)));

        // In a group, the focused window makes the click minimize all, and
        // without one the window that was focused last is activated.
        let mut bar = Taskbar::default();
        list(&mut bar, 1, &[FOCUSED], 3, [0, 0, 500, 1000]);
        list(&mut bar, 2, &[], 3, [500, 0, 500, 1000]);
        assert_eq!(
            bar.buttons(None)[0].click(),
            Some(Click::Minimize(vec![1, 2]))
        );
        list(&mut bar, 1, &[], 3, [0, 0, 500, 1000]);
        list(&mut bar, 2, &[FOCUSED], 3, [500, 0, 500, 1000]);
        list(&mut bar, 2, &[], 3, [500, 0, 500, 1000]);
        assert_eq!(bar.buttons(None)[0].click(), Some(Click::Activate(2)));
    }

    #[test]
    fn takes_the_filled_form_beside_a_maximized_window_or_when_the_user_chose_it() {
        let mut bar = Taskbar::default();
        list(&mut bar, 1, &[], 0, [0; 4]);
        assert_eq!(bar.form(None, Form::Gap), Form::Gap);
        assert_eq!(bar.form(None, Form::Filled), Form::Filled);

        list(&mut bar, 1, &[MAXIMIZED], 0, [0; 4]);
        assert_eq!(bar.form(None, Form::Gap), Form::Filled);
        // A minimized window does not count.
        list(&mut bar, 1, &[MAXIMIZED, MINIMIZED], 0, [0; 4]);
        assert_eq!(bar.form(None, Form::Gap), Form::Gap);
    }

    #[test]
    fn keeps_to_the_windows_of_its_output() {
        let mut bar = Taskbar::default();
        list(&mut bar, 1, &[], 0, [0; 4]);
        bar.window(1).output = Some(8);
        list(&mut bar, 2, &[MAXIMIZED], 0, [0; 4]);
        bar.window(2).output = Some(9);
        assert_eq!(handles(&bar.buttons(Some(8))), [vec![1]]);
        assert_eq!(bar.form(Some(8), Form::Gap), Form::Gap);
        assert_eq!(bar.form(Some(9), Form::Gap), Form::Filled);
    }

    #[test]
    fn shows_the_attention_a_window_demands() {
        let mut bar = Taskbar::default();
        list(&mut bar, 1, &[ATTENTION], 0, [0; 4]);
        assert!(bar.buttons(None)[0].windows[0].attention);
    }
}
