//! `wl_seat` and `wl_pointer` of the core protocol (MIKSPEC-0066.R16): the
//! one seat, with a pointer and, once it has a keymap, a keyboard
//! (`keyboard`), and the pointer's focus. The program moves
//! the pointer and presses its buttons; the surface under it, the topmost
//! window or panel whose input region holds it, gets `enter`, `motion`,
//! `button` and `axis` events in its own coordinates, and `leave` when
//! the pointer leaves it. While a button is held, the surface that got
//! the press keeps the pointer. A client chooses the cursor of its
//! surfaces with `set_cursor` or a shape of `wp_cursor_shape_device_v1`
//! (MIKSPEC-0066.R28), for the serial of the last `enter` it got.

use super::area::Area;
use super::{ClientId, Imports, ProtocolError, Request, Resource, Role, Server, SurfaceId};
use crate::wayland::protocols::{wl_keyboard, wl_pointer, wl_seat, wl_surface};
use crate::wayland::wire::{Arg, Fixed, ObjectId};

/// The version of `wl_seat` that the compositor offers, and the first
/// versions of `wl_pointer` with `frame` and `axis_source`, and with
/// `axis_value120` in place of `axis_discrete`.
pub const SEAT_VERSION: u32 = 8;
const FRAMES: u32 = 5;
const VALUE120: u32 = 8;

/// The shape `default` of cursor-shape.
pub const DEFAULT_SHAPE: u32 = 1;

/// The distance that one notch of a wheel scrolls, in surface units.
const NOTCH: f64 = 15.0;

/// The cursor that a client chose for its surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    /// A shape of cursor-shape.
    Shape(u32),
    /// Its surface, whose hotspot lies at the pointer.
    Surface {
        surface: SurfaceId,
        hotspot: (i32, i32),
    },
    Hidden,
}

impl Default for Cursor {
    fn default() -> Cursor {
        Cursor::Shape(DEFAULT_SHAPE)
    }
}

/// The surface that has the pointer, its client and object, and where its
/// corner lies on the output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Focus {
    pub(super) surface: SurfaceId,
    client: ClientId,

    object: ObjectId,
    origin: (i32, i32),
    /// The size that its buffer is drawn at, and the buffer's, which differ
    /// for a window that is stretched (MIKSPEC-0074.R15).
    drawn: (i32, i32),
    buffer: (i32, i32),
}

/// The pointer: its position on the output, the surface that has it, the
/// buttons held, and the serial of the last `enter` each client got.
#[derive(Default)]
pub struct Pointer {
    pub x: f64,
    pub y: f64,

    focus: Option<Focus>,
    pub(super) pressed: Vec<u32>,
    /// The pointer devices that are connected, with the buttons that each
    /// holds, and for each button that is held the one client that got
    /// the press, or none when the compositor used the press itself
    /// (MIKSPEC-0066.R39).
    devices: std::collections::BTreeMap<String, Vec<u32>>,

    press_client: std::collections::BTreeMap<u32, Option<ClientId>>,
    entered: std::collections::BTreeMap<ClientId, u32>,
    /// The clients that got events since the last frame.
    framed: Vec<ClientId>,
    /// The button of a window over its content that the primary button holds
    /// down, as the window and the index of the button.
    pub(super) button_down: Option<(SurfaceId, u32)>,
    /// The button whose press over the layout picker the compositor took,
    /// until its release, which is the compositor's too.
    picker_button: Option<u32>,
    /// What the pointer holds: a window that it moves, a window that it
    /// resizes or the handle of a tile group that it drags. It holds at most
    /// one of them, and it ends in `Server::finish_grab`.
    pub(super) grab: Option<Grab>,
}

/// What the pointer holds, with the button whose release ends it.
#[derive(Clone, Debug)]
pub(super) enum Grab {
    Move(super::grabs::Move),
    Resize(super::resize::Resize),
    Handle(super::handles::Handle),
}

impl Grab {
    /// The button whose release ends the grab.
    pub(super) fn button(&self) -> u32 {
        match self {
            Grab::Move(m) => m.button,
            Grab::Resize(r) => r.button,
            Grab::Handle(h) => h.button,
        }
    }
}

impl Pointer {
    /// The move that the pointer holds, if it holds one.
    pub(super) fn moving(&self) -> Option<super::grabs::Move> {
        match self.grab {
            Some(Grab::Move(m)) => Some(m),
            _ => None,
        }
    }

    /// The resize that the pointer holds, if it holds one.
    pub(super) fn resizing(&self) -> Option<super::resize::Resize> {
        match self.grab {
            Some(Grab::Resize(r)) => Some(r),
            _ => None,
        }
    }

    /// The handle that the pointer drags, if it drags one.
    pub(super) fn handle(&self) -> Option<&super::handles::Handle> {
        match &self.grab {
            Some(Grab::Handle(h)) => Some(h),
            _ => None,
        }
    }

    /// The surface of the window that the pointer resizes.
    pub(super) fn resizing_surface(&self) -> Option<SurfaceId> {
        self.resizing().map(|r| r.surface)
    }
}

impl Server {
    pub(super) fn seat_request(
        &mut self,
        imports: &mut dyn Imports,
        request: Request,
        resource: Resource,
        args: Vec<Arg>,
    ) -> Result<(), ProtocolError> {
        let invalid = |e| ProtocolError::invalid_method(request.object, format!("{e:?}"));

        match resource {
            Resource::Seat => match wl_seat::Request::decode(request.opcode, args)
                .map_err(invalid)?
            {
                wl_seat::Request::GetPointer { id } => {
                    let c = self.client_mut(request);
                    c.create(
                        id,
                        &wl_pointer::INTERFACE,
                        request.version,
                        Resource::Pointer,
                    )?;

                    // A pointer made while the client's surface has the
                    // pointer learns so at once.
                    if let Some(focus) = self.pointer.focus.filter(|f| f.client == request.client) {
                        let serial = self.pointer.entered.get(&request.client).copied();
                        if let Some(serial) = serial {
                            self.enter_one(request.client, id.0, serial, focus);
                        }
                    }
                    Ok(())
                }

                wl_seat::Request::GetKeyboard { id } => self.get_keyboard(imports, request, id),
                wl_seat::Request::GetTouch { .. } => Err(ProtocolError::new(
                    request.object,
                    wl_seat::error::MISSING_CAPABILITY,
                    "the seat has no touch screen",
                )),
                wl_seat::Request::Release => {
                    self.client_mut(request).destroy(request.object);
                    Ok(())
                }
            },

            Resource::Pointer => {
                match wl_pointer::Request::decode(request.opcode, args).map_err(invalid)? {
                    wl_pointer::Request::SetCursor {
                        serial,
                        surface,
                        hotspot_x,
                        hotspot_y,
                    } => self.set_cursor(request, serial, surface, (hotspot_x, hotspot_y)),

                    wl_pointer::Request::Release => {
                        self.client_mut(request).destroy(request.object);
                        Ok(())
                    }
                }
            }

            Resource::Keyboard => {
                match wl_keyboard::Request::decode(request.opcode, args).map_err(invalid)? {
                    wl_keyboard::Request::Release => {
                        self.client_mut(request).destroy(request.object);
                        Ok(())
                    }
                }
            }
            _ => unreachable!("seat_request handles the seat, pointers and keyboards"),
        }
    }

    /// Sends a new seat object `seat` of `version` its capabilities and
    /// name.
    pub(super) fn describe_seat(&mut self, client: ClientId, seat: ObjectId, version: u32) {
        let capabilities = self.capabilities();
        let Some(c) = self.clients.get_mut(&client) else {
            return;
        };
        wl_seat::send_capabilities(&mut c.out, seat, capabilities);
        if version >= 2 {
            wl_seat::send_name(&mut c.out, seat, "seat0");
        }
    }

    fn set_cursor(
        &mut self,
        request: Request,
        serial: u32,
        surface: Option<ObjectId>,
        hotspot: (i32, i32),
    ) -> Result<(), ProtocolError> {
        // A request for an older enter is ignored.
        if self.pointer.entered.get(&request.client) != Some(&serial) {
            return Ok(());
        }

        let Some(surface) = surface else {
            self.client_mut(request).cursor = Cursor::Hidden;
            return Ok(());
        };
        let c = self.client_mut(request);

        let Resource::Surface(id) = c.resource(request.object, surface, &wl_surface::INTERFACE)?
        else {
            unreachable!("surfaces are wl_surface objects");
        };
        let s = self.surface_mut(id)?;
        if !matches!(s.role, Role::None | Role::Cursor) || s.xdg.is_some() {
            return Err(ProtocolError::new(
                request.object,
                wl_pointer::error::ROLE,
                "a cursor surface that has another role",
            ));
        }

        s.role = Role::Cursor;
        self.client_mut(request).cursor = Cursor::Surface {
            surface: id,
            hotspot,
        };
        Ok(())
    }

    /// The cursor to draw: that which the client of the surface under the
    /// pointer chose, or the default shape over no surface.
    pub fn cursor(&self) -> Cursor {
        let chosen = self
            .pointer
            .focus
            .and_then(|f| self.clients.get(&f.client))
            .map(|c| c.cursor);

        match chosen {
            // A cursor surface that is gone shows the default.
            Some(Cursor::Surface { surface, .. }) if !self.surfaces.contains_key(&surface) => {
                Cursor::default()
            }
            Some(cursor) => cursor,
            None => Cursor::default(),
        }
    }

    /// Makes the shape `shape` of cursor-shape the cursor of `client`,
    /// for the serial `serial`.
    pub(super) fn set_cursor_shape(&mut self, client: ClientId, serial: u32, shape: u32) {
        if self.pointer.entered.get(&client) == Some(&serial)
            && let Some(c) = self.clients.get_mut(&client)
        {
            c.cursor = Cursor::Shape(shape);
        }
    }

    /// The topmost window or panel whose input region holds `(x, y)`, and
    /// its corner.
    pub(super) fn surface_at(&self, x: i32, y: i32) -> Option<Focus> {
        // The buttons of a window over its content take the pointer, and
        // its client does not get it there (MIKSPEC-0074.R57).
        if self.window_button_at(x, y).is_some() {
            return None;
        }
        self.surface_at_raw(x, y)
    }

    /// As `surface_at`, with the buttons of the windows not counted.
    pub(super) fn surface_at_raw(&self, x: i32, y: i32) -> Option<Focus> {
        // What the shape of a window clips does not take input, except
        // for its popups (MIKSPEC-0074.R56).
        let shapes: std::collections::BTreeMap<SurfaceId, super::shape::Shape> = self
            .windows()
            .iter()
            .map(|w| (w.surface, self.shape_of(w)))
            .collect();
        let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);

        self.shown().into_iter().rev().find_map(|shown| {
            let clipped = shapes.get(&shown.root).is_some_and(|shape| {
                !shape.takes_input_at(px, py)
                    && self.surfaces.get(&shown.surface).map(|s| s.role) != Some(Role::Popup)
            });
            if clipped {
                return None;
            }
            let buffer = shown.extent;
            let (lx, ly) = (x - shown.x, y - shown.y);

            if lx < 0 || ly < 0 || lx >= shown.width || ly >= shown.height {
                return None;
            }
            // Where it lies in the surface, which a stretched window maps.
            let (lx, ly) = (
                (i64::from(lx) * i64::from(buffer.0) / i64::from(shown.width.max(1))) as i32,
                (i64::from(ly) * i64::from(buffer.1) / i64::from(shown.height.max(1))) as i32,
            );
            let s = self.surfaces.get(&shown.surface)?;

            if let Some(input) = &s.current.input
                && !Area::of(input).contains(lx, ly)
            {
                return None;
            }

            Some(Focus {
                surface: shown.surface,
                client: s.client,
                object: s.object,
                origin: (shown.x, shown.y),
                drawn: (shown.width, shown.height),
                buffer,
            })
        })
    }

    /// The objects of `client`'s pointers, with their versions.
    fn pointers_of(&self, client: ClientId) -> Vec<(ObjectId, u32)> {
        self.objects_of(client, Resource::Pointer)
    }

    /// The client whose surface is under the pointer.
    pub(super) fn pointer_client(&self) -> Option<ClientId> {
        self.pointer.focus.map(|f| f.client)
    }

    /// The objects of `client` that are `resource`, with their versions.
    pub(super) fn objects_of(&self, client: ClientId, resource: Resource) -> Vec<(ObjectId, u32)> {
        self.clients.get(&client).map_or_else(Vec::new, |c| {
            c.objects
                .iter()
                .filter(|(_, o)| o.resource == resource)
                .map(|(&id, o)| (id, o.version))
                .collect()
        })
    }

    fn enter_one(&mut self, client: ClientId, pointer: ObjectId, serial: u32, focus: Focus) {
        let (x, y) = self.local(focus);
        if let Some(c) = self.clients.get_mut(&client) {
            wl_pointer::send_enter(&mut c.out, pointer, serial, focus.object, x, y);
            self.pointer.framed.push(client);
        }
    }

    /// The pointer's position in the surface of `focus`.
    fn local(&self, focus: Focus) -> (Fixed, Fixed) {
        let x = self.pointer.x - f64::from(focus.origin.0);
        let y = self.pointer.y - f64::from(focus.origin.1);
        let scale = |size: i32, drawn: i32| f64::from(size) / f64::from(drawn.max(1));
        let (x, y) = (
            x * scale(focus.buffer.0, focus.drawn.0),
            y * scale(focus.buffer.1, focus.drawn.1),
        );
        (Fixed::from_f64(x), Fixed::from_f64(y))
    }

    /// Gives the pointer to the surface under it, sending `leave` to the
    /// one that had it and `enter` to the new one, unless a button is held
    /// or the surface under it has it already. A surface that is gone
    /// loses it without `leave`.
    pub fn refocus(&mut self) {
        self.focus_new_windows();
        self.keep_keyboard_focus();
        self.update_toplevel_lists();

        if let Some(focus) = self.pointer.focus
            && !self.surfaces.contains_key(&focus.surface)
        {
            self.pointer.focus = None;
            self.pointer.pressed.clear();
        }
        if !self.pointer.pressed.is_empty() {
            return;
        }
        let under = self.surface_at(self.pointer.x as i32, self.pointer.y as i32);
        let old = self.pointer.focus;

        if under.map(|f| f.surface) == old.map(|f| f.surface) {
            self.pointer.focus = under;
            return;
        }

        if let Some(old) = old {
            let serial = self.next_serial();
            for (pointer, _) in self.pointers_of(old.client) {
                if let Some(c) = self.clients.get_mut(&old.client) {
                    wl_pointer::send_leave(&mut c.out, pointer, serial, old.object);
                }
            }
            self.pointer.framed.push(old.client);
        }

        self.pointer.focus = under;
        if let Some(new) = under {
            let serial = self.next_serial();
            self.pointer.entered.insert(new.client, serial);
            for (pointer, _) in self.pointers_of(new.client) {
                self.enter_one(new.client, pointer, serial, new);
            }
        }
    }

    /// The button that was pressed last and is held, if one is.
    pub(super) fn button_held(&self) -> Option<u32> {
        self.pointer.pressed.last().copied()
    }

    /// The surface that has the pointer.
    #[cfg(test)]
    pub(super) fn pointer_surface(&self) -> Option<SurfaceId> {
        self.pointer.focus.map(|f| f.surface)
    }

    /// Whether any surface has the pointer.
    pub(super) fn pointer_has_surface(&self) -> bool {
        self.pointer.focus.is_some()
    }

    /// Whether a surface that lies over the windows has the pointer: a
    /// layer surface below the windows, such as the desktop's background,
    /// does not count, so that the band around a window starts a resize
    /// over it (MIKSPEC-0074.R41).
    pub(super) fn pointer_is_over_the_windows(&self) -> bool {
        let Some(focus) = self.pointer.focus else {
            return false;
        };
        let root = self.subsurfaces.root_of(focus.surface);

        !self
            .layers
            .surfaces
            .get(&root)
            .is_some_and(|layer| super::resize::is_below_the_windows(layer.current.layer))
    }

    /// The window or panel whose tree has the pointer, if one does.
    pub(super) fn pointer_root(&self) -> Option<SurfaceId> {
        Some(self.subsurfaces.root_of(self.pointer.focus?.surface))
    }

    /// The toplevel that has the pointer, if one has it.
    pub(super) fn toplevel_under_pointer(&self) -> Option<SurfaceId> {
        let root = self.subsurfaces.root_of(self.pointer.focus?.surface);
        (self.surfaces.get(&root)?.role == Role::Toplevel).then_some(root)
    }

    /// Whether the window `surface` has the pointer, with a surface of its
    /// own or one of its subsurfaces.
    pub(super) fn pointer_in(&self, surface: SurfaceId) -> bool {
        let root = |s| self.subsurfaces.root_of(s);
        self.pointer
            .focus
            .is_some_and(|f| root(f.surface) == surface)
    }

    /// Takes the pointer from the surface that has it, with `leave`.
    pub(super) fn leave_pointer_focus(&mut self) {
        let Some(old) = self.pointer.focus.take() else {
            return;
        };
        let serial = self.next_serial();

        for (pointer, _) in self.pointers_of(old.client) {
            if let Some(c) = self.clients.get_mut(&old.client) {
                wl_pointer::send_leave(&mut c.out, pointer, serial, old.object);
            }
        }
        self.pointer.framed.push(old.client);
    }

    /// Moves the pointer to `(x, y)` on the output, kept on it, at the
    /// time `time` in milliseconds.
    pub fn pointer_motion(&mut self, x: f64, y: f64, time: u32) {
        let (width, height) = self.screen.unwrap_or((1, 1));
        self.pointer.x = x.clamp(0.0, f64::from(width.max(1) - 1));
        self.pointer.y = y.clamp(0.0, f64::from(height.max(1) - 1));
        // A window that is moved follows the pointer, which no client sees.
        if self.move_with_pointer() || self.resize_with_pointer() || self.handle_with_pointer() {
            return;
        }
        self.refocus();

        let Some(focus) = self.pointer.focus else {
            return;
        };
        let (lx, ly) = self.local(focus);
        for (pointer, _) in self.pointers_of(focus.client) {
            if let Some(c) = self.clients.get_mut(&focus.client) {
                wl_pointer::send_motion(&mut c.out, pointer, time, lx, ly);
            }
        }
        self.pointer.framed.push(focus.client);
    }

    /// A pointer device `device` is connected (MIKSPEC-0066.R39).
    pub fn pointer_device_added(&mut self, device: &str) {
        self.pointer.devices.entry(device.to_owned()).or_default();
    }

    /// Presses or releases the button `button`, an evdev code, at `time`,
    /// as the pointer device `device` does.
    pub fn pointer_button_of(&mut self, device: &str, button: u32, pressed: bool, time: u32) {
        let holds = self.pointer.devices.entry(device.to_owned()).or_default();
        holds.retain(|&b| b != button);

        if pressed {
            holds.push(button);
        } else {
            // The release is the client's at once, so no device holds the
            // button for the seat any more: the end of another device's
            // connection releases nothing of it again.
            for holds in self.pointer.devices.values_mut() {
                holds.retain(|&b| b != button);
            }
        }
        self.pointer_button(button, pressed, time);
    }

    /// The connection of the pointer device `device` ended: each button
    /// that it held, and no other device holds, is released, and when no
    /// pointer device is left the pointer leaves its surface
    /// (MIKSPEC-0066.R39).
    pub fn pointer_device_gone(&mut self, device: &str, time: u32) {
        let held = self.pointer.devices.remove(device).unwrap_or_default();
        for button in held {
            if !self.pointer.devices.values().any(|b| b.contains(&button)) {
                self.release_gone(button, time);
            }
        }

        if self.pointer.devices.is_empty() {
            self.leave_pointer_focus();
        } else if self.pointer.pressed.is_empty() {
            self.refocus();
        }
        self.pointer_frame();
    }

    /// The compositor lost its display or its input devices: every button
    /// of every pointer device is released, and the pointer leaves its
    /// surface (MIKSPEC-0066.R39).
    pub fn pointer_seat_lost(&mut self, time: u32) {
        let devices: Vec<String> = self.pointer.devices.keys().cloned().collect();
        for device in devices {
            let held = std::mem::take(self.pointer.devices.get_mut(&device).unwrap());
            for button in held {
                self.release_gone(button, time);
            }
        }

        let rest = self.pointer.pressed.clone();
        for button in rest {
            self.release_gone(button, time);
        }
        self.leave_pointer_focus();
        self.pointer_frame();
    }

    /// Treats the button `button` as released because the pointer that held
    /// it is gone: the move or the resize that it holds ends, a move
    /// without a snap and a resize with its final size (MIKSPEC-0074.R31),
    /// and the client that got the press gets the release, if it is still
    /// there, and nobody when the compositor used the press itself.
    fn release_gone(&mut self, button: u32, time: u32) {
        if !self.pointer.pressed.contains(&button) {
            return;
        }

        self.pointer.pressed.retain(|&b| b != button);
        if self.pointer.picker_button == Some(button) {
            self.pointer.picker_button = None;
        }
        let to = self.pointer.press_client.remove(&button).flatten();
        if self
            .pointer
            .grab
            .as_ref()
            .is_some_and(|g| g.button() == button)
        {
            self.finish_grab();
        }
        if let Some(client) = to.filter(|c| self.clients.contains_key(c)) {
            let serial = self.next_serial();
            for (pointer, _) in self.pointers_of(client) {
                if let Some(c) = self.clients.get_mut(&client) {
                    let state = wl_pointer::button_state::RELEASED;
                    wl_pointer::send_button(&mut c.out, pointer, serial, time, button, state);
                }
            }
            self.pointer.framed.push(client);
        }
    }

    /// Presses or releases the button `button`, an evdev code, at `time`.
    pub fn pointer_button(&mut self, button: u32, pressed: bool, time: u32) {
        let held = self.pointer.pressed.contains(&button);

        match (pressed, held) {
            (true, false) => {
                self.pointer.pressed.push(button);
                self.pointer.press_client.insert(button, None);
            }
            (false, true) => {
                self.pointer.pressed.retain(|&b| b != button);
                self.pointer.press_client.remove(&button);
            }
            _ => return,
        }

        // A Super key before a button was not alone.
        if pressed {
            self.other_key_pressed();
        }

        // A press elsewhere than on the part's surface ends the offer of the
        // empty slots, and goes on (MIKSPEC-0110.R26).
        if pressed {
            self.press_ends_offer();
        }

        // A press over the layout picker is the compositor's, and so is the
        // release that ends it.
        if pressed && self.press_picker(button) {
            self.pointer.picker_button = Some(button);
            return;
        }
        if !pressed && self.pointer.picker_button == Some(button) {
            self.pointer.picker_button = None;
            return;
        }
        // A press on a button over the content of a window is the compositor's
        // and does its work when released over the same button.
        if self.press_window_button(button, pressed) {
            return;
        }

        // The release of the button that moves a window ends the move.
        if !pressed && (self.end_move(button) || self.end_resize(button) || self.end_handle(button))
        {
            self.refocus();
            return;
        }
        // A press that starts a resize is not the client's.
        if pressed && (self.press_handle(button) || self.press_resizes(button)) {
            return;
        }

        // A press outside the client of a popup that grabbed ends the grab.
        if pressed {
            let under = self.pointer.focus.map(|f| f.client);
            self.dismiss_grabs_outside(under);
        }
        let Some(focus) = self.pointer.focus else {
            return;
        };
        // A press on a window, or on a subsurface of one, gives the window
        // the keyboard.
        let top = self.subsurfaces.root_of(focus.surface);

        let window = self.surfaces.get(&top).map(|s| s.role) == Some(Role::Toplevel);
        if pressed && window {
            self.raise(top);
            self.focus_keyboard(Some(top));

            // Super and the primary button move the window, whose client
            // does not get the press.
            if button == super::grabs::BTN_LEFT && self.super_held() && self.pointer.grab.is_none()
            {
                self.start_move(top, button);
                return;
            }
        }

        // A press on a layer surface that takes the keyboard gives it.
        if pressed && self.layer_takes_focus(top) {
            self.focus_keyboard(Some(top));
        }

        let serial = self.next_serial();
        if pressed {
            self.record_press(focus.client, serial);
            self.pointer.press_client.insert(button, Some(focus.client));
        }
        let state = match pressed {
            true => wl_pointer::button_state::PRESSED,
            false => wl_pointer::button_state::RELEASED,
        };

        for (pointer, _) in self.pointers_of(focus.client) {
            if let Some(c) = self.clients.get_mut(&focus.client) {
                wl_pointer::send_button(&mut c.out, pointer, serial, time, button, state);
            }
        }
        self.pointer.framed.push(focus.client);
        // The last release ends the press's hold on the surface.
        if self.pointer.pressed.is_empty() {
            self.refocus();
        }
    }

    /// Scrolls by `vertical` and `horizontal` notches of a wheel, positive
    /// down and right, at `time`.
    pub fn pointer_axis(&mut self, vertical: i32, horizontal: i32, time: u32) {
        let Some(focus) = self.pointer.focus else {
            return;
        };
        let axes = [
            (wl_pointer::axis::VERTICAL_SCROLL, vertical),
            (wl_pointer::axis::HORIZONTAL_SCROLL, horizontal),
        ];

        for (pointer, version) in self.pointers_of(focus.client) {
            let Some(c) = self.clients.get_mut(&focus.client) else {
                continue;
            };

            for (axis, notches) in axes.into_iter().filter(|&(_, n)| n != 0) {
                if version >= FRAMES {
                    let source = wl_pointer::axis_source::WHEEL;
                    wl_pointer::send_axis_source(&mut c.out, pointer, source);
                }
                if version >= VALUE120 {
                    wl_pointer::send_axis_value120(&mut c.out, pointer, axis, notches * 120);
                } else if version >= FRAMES {
                    wl_pointer::send_axis_discrete(&mut c.out, pointer, axis, notches);
                }

                let value = Fixed::from_f64(f64::from(notches) * NOTCH);
                wl_pointer::send_axis(&mut c.out, pointer, time, axis, value);
            }
        }
        self.pointer.framed.push(focus.client);
    }

    /// Ends the group of pointer events since the last, with `frame` to
    /// each client that got some.
    pub fn pointer_frame(&mut self) {
        let mut clients = std::mem::take(&mut self.pointer.framed);
        clients.sort_unstable();
        clients.dedup();

        for client in clients {
            for (pointer, version) in self.pointers_of(client) {
                if version >= FRAMES
                    && let Some(c) = self.clients.get_mut(&client)
                {
                    wl_pointer::send_frame(&mut c.out, pointer);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Rect;
    use super::super::tests::TestClient;
    use super::*;
    use crate::wayland::protocols::{wl_compositor, wl_registry};
    use crate::wayland::wire::NewId;

    /// A client with registry 2, compositor 3, seat 4, pointer 5 and the
    /// surface 6, a toplevel of 100 by 50 at the output's corner.
    fn with_window(server: &mut Server) -> TestClient {
        server.set_screen((1280, 800));
        let client = TestClient::new(server);
        client.send(server, 1, 1, vec![Arg::NewId(NewId(2))]);
        client.bind(server, 2, &wl_compositor::INTERFACE, 3);
        client.bind(server, 2, &wl_seat::INTERFACE, 4);

        client.send(server, 4, 0, vec![Arg::NewId(NewId(5))]);
        client.send(server, 3, 0, vec![Arg::NewId(NewId(6))]);
        let (&id, surface) = server.surfaces.iter_mut().next().unwrap();
        surface.role = Role::Toplevel;
        surface.current.buffer = Some(99);
        server.buffer_sizes.insert(99, (100, 50));
        server.move_window(id, 0, 0);
        client
    }

    fn pointer_events(server: &mut Server, client: &TestClient) -> Vec<(u32, u16, Vec<Arg>)> {
        client
            .events(server, &|id| match id {
                4 => &wl_seat::EVENTS,
                5 => &wl_pointer::EVENTS,
                _ => &wl_registry::EVENTS,
            })
            .into_iter()
            .filter(|e| e.0 == 5)
            .collect()
    }

    const ENTER: u16 = 0;
    const LEAVE: u16 = 1;
    const MOTION: u16 = 2;
    const BUTTON: u16 = 3;
    const AXIS: u16 = 4;
    const FRAME: u16 = 5;

    #[test]
    fn tells_clients_the_seat_has_a_pointer() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        let events = client.events(&mut server, &|id| match id {
            4 => &wl_seat::EVENTS,
            _ => &wl_registry::EVENTS,
        });

        let capabilities = events.iter().find(|e| (e.0, e.1) == (4, 0)).unwrap();
        assert_eq!(capabilities.2, [Arg::Uint(wl_seat::capability::POINTER)]);
        assert!(events.iter().any(|e| (e.0, e.1) == (4, 1)));
        client.send(&mut server, 4, 1, vec![Arg::NewId(NewId(7))]);
        let missing = wl_seat::error::MISSING_CAPABILITY;
        assert_eq!(client.error(&mut server), Some(missing));
    }

    #[test]
    fn enters_moves_and_leaves_the_surface_under_the_pointer() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        pointer_events(&mut server, &client);
        server.pointer_motion(10.0, 20.0, 7);
        server.pointer_frame();
        let events = pointer_events(&mut server, &client);
        let kinds: Vec<u16> = events.iter().map(|e| e.1).collect();

        assert_eq!(kinds, [ENTER, MOTION, FRAME]);
        assert_eq!(
            events[0].2[1..],
            [
                Arg::Object(Some(6)),
                Arg::Fixed(Fixed(2560)),
                Arg::Fixed(Fixed(5120))
            ]
        );

        server.pointer_motion(500.0, 20.0, 8);
        server.pointer_frame();
        let kinds: Vec<u16> = pointer_events(&mut server, &client)
            .iter()
            .map(|e| e.1)
            .collect();
        assert_eq!(kinds, [LEAVE, FRAME]);
        // Off the output's edge, the pointer stays on it.
        server.pointer_motion(-50.0, 900.0, 9);
        assert_eq!((server.pointer.x, server.pointer.y), (0.0, 799.0));
    }

    #[test]
    fn a_click_raises_the_window_under_the_pointer() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        let below = *server.surfaces.keys().next().unwrap();
        client.send(&mut server, 3, 0, vec![Arg::NewId(NewId(8))]);
        let above = *server.surfaces.keys().last().unwrap();
        let surface = server.surfaces.get_mut(&above).unwrap();
        surface.role = Role::Toplevel;
        surface.current.buffer = Some(98);

        server.buffer_sizes.insert(98, (100, 50));
        server.windows();
        server.move_window(above, 50, 0);
        // The second window lies over the right half of the first.
        let top = |server: &Server| server.surface_at(75, 10).map(|f| f.surface);
        assert_eq!(top(&server), Some(above));
        server.pointer_motion(10.0, 10.0, 1);
        server.pointer_button(0x110, true, 2);
        server.pointer_button(0x110, false, 3);
        assert_eq!(top(&server), Some(below));
    }

    /// The surface of the window that `with_window` made, its frame's corner.
    fn corner(server: &Server) -> (i32, i32) {
        let window = server.windows().into_iter().next().unwrap();
        (window.frame.x, window.frame.y)
    }

    fn button_events(server: &mut Server, client: &TestClient) -> usize {
        pointer_events(server, client)
            .iter()
            .filter(|e| e.1 == BUTTON)
            .count()
    }

    #[test]
    fn a_stretched_window_is_hit_by_its_frame_and_tells_where_in_its_buffer() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        let surface = *server.surfaces.keys().next().unwrap();
        pointer_events(&mut server, &client);

        // The 100 by 50 buffer is stretched to 200 by 100.
        server.set_frame(
            surface,
            Rect {
                x: 0,
                y: 0,
                width: 200,
                height: 100,
            },
        );

        server.pointer_motion(150.0, 80.0, 1);
        server.pointer_frame();
        let events = pointer_events(&mut server, &client);
        assert_eq!(
            events[0].2[1..],
            [
                Arg::Object(Some(6)),
                Arg::Fixed(Fixed(75 * 256)),
                Arg::Fixed(Fixed(40 * 256))
            ]
        );

        // Beyond the buffer, inside the frame, it is still the window, but not
        // where the rounded corner clips it.
        assert!(server.surface_at(199, 50).is_some());
        assert!(server.surface_at(199, 99).is_none());
        assert!(server.surface_at(200, 50).is_none());
    }

    fn frame(server: &Server) -> (i32, i32, i32, i32) {
        let f = server.windows().into_iter().next().unwrap().frame;
        (f.x, f.y, f.width, f.height)
    }

    #[test]
    fn the_band_around_a_window_resizes_it_with_the_primary_button() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        let surface = *server.surfaces.keys().next().unwrap();
        server.move_window(surface, 100, 100);
        pointer_events(&mut server, &client);
        // The window is 100 by 50 at (100, 100); the left band is 8 wide.
        server.pointer_motion(95.0, 125.0, 1);
        server.pointer_button(0x110, true, 2);
        assert_eq!(button_events(&mut server, &client), 0);
        server.pointer_motion(75.0, 125.0, 3);

        assert_eq!(frame(&server), (80, 100, 120, 50));
        server.pointer_motion(60.0, 200.0, 4);
        assert_eq!(frame(&server), (65, 100, 135, 50));
        server.pointer_button(0x110, false, 5);
        // The pointer is the client's again afterwards.
        server.pointer_motion(500.0, 500.0, 6);

        assert_eq!(frame(&server), (65, 100, 135, 50));
        // Outside the band nothing resizes.
        server.pointer_motion(40.0, 125.0, 7);
        server.pointer_button(0x110, true, 8);
        server.pointer_motion(10.0, 125.0, 9);
        assert_eq!(frame(&server), (65, 100, 135, 50));
    }

    #[test]
    fn a_resize_from_the_top_edge_is_not_limited_by_the_work_area() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        // A panel of 40 pixels at the top leaves the work area below it.
        super::super::windows::tests::panel(
            &mut server,
            900,
            super::super::panel::Edge::Top,
            40,
            true,
        );

        let surface = *server.surfaces.keys().next().unwrap();
        server.move_window(surface, 100, 100);
        pointer_events(&mut server, &client);
        server.pointer_motion(150.0, 95.0, 1);
        server.pointer_button(0x110, true, 2);
        // The top edge follows the pointer, 85 pixels up, above the work area
        // (MIKSPEC-0110.R28).
        server.pointer_motion(150.0, 10.0, 3);
        assert_eq!(frame(&server), (100, 15, 100, 135));
    }

    /// A client with a window that has an xdg state and the keyboard focus,
    /// on a screen of 1280 by 800.
    fn with_focused_window(server: &mut Server) -> (TestClient, SurfaceId) {
        let client = with_window(server);
        let surface = *server.surfaces.keys().next().unwrap();
        let xdg = super::super::xdg::XdgState::windowed(None, false);
        server.surfaces.get_mut(&surface).unwrap().xdg = Some(xdg);
        server.focus_keyboard(Some(surface));
        (client, surface)
    }

    fn chord(server: &mut Server, keys: &[u32]) {
        for &key in keys {
            server.keyboard_key(key, true, 0, Default::default());
        }
        for &key in keys.iter().rev() {
            server.keyboard_key(key, false, 0, Default::default());
        }
    }

    #[test]
    fn super_and_f_maximize_the_focused_window_and_restore_it() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.move_window(surface, 200, 100);
        chord(&mut server, &[125, 33]);

        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
        assert_eq!(frame(&server).0, 6);
        assert_eq!(frame(&server).1, 6);
        chord(&mut server, &[125, 33]);
        assert!(!server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
        assert_eq!(frame(&server), (200, 100, 100, 50));
    }

    #[test]
    fn super_and_an_arrow_snap_and_super_and_r_restore() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.move_window(surface, 200, 100);
        chord(&mut server, &[125, 105]);
        assert_eq!(frame(&server), (6, 6, 631, 788));
        chord(&mut server, &[125, 106]);

        assert_eq!(frame(&server), (643, 6, 631, 788));
        // Down on a half gives the lower quarter, and Down on that the
        // bottom half, which the window holds alone; Super and R put the
        // window back where it was before the first snap.
        chord(&mut server, &[125, 108]);
        assert_eq!(frame(&server), (643, 403, 631, 391));
        chord(&mut server, &[125, 108]);
        assert_eq!(frame(&server), (6, 403, 1268, 391));
        chord(&mut server, &[125, 19]);
        assert_eq!(frame(&server), (200, 100, 100, 50));
        // And Super and M minimize it.
        chord(&mut server, &[125, 50]);
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().minimized);
    }

    #[test]
    fn super_and_up_or_down_give_a_free_window_the_top_or_the_bottom_half() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.move_window(surface, 200, 100);
        chord(&mut server, &[125, 103]);
        assert_eq!(frame(&server), (6, 6, 1268, 391));

        // Down on the top half gives the bottom half, and Down on that
        // changes nothing; Up on it gives the top half again.
        chord(&mut server, &[125, 108]);
        assert_eq!(frame(&server), (6, 403, 1268, 391));
        chord(&mut server, &[125, 108]);
        assert_eq!(frame(&server), (6, 403, 1268, 391));
        chord(&mut server, &[125, 103]);
        assert_eq!(frame(&server), (6, 6, 1268, 391));
        assert_eq!(server.windows.tiles.count(), 1);
    }

    #[test]
    fn super_and_m_minimize_and_bring_back_the_window_minimized_last() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        chord(&mut server, &[125, 50]);
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().minimized);
        assert_eq!(server.keyboard_focus(), None);

        // No window has the keyboard: the same key brings it back.
        chord(&mut server, &[125, 50]);
        assert!(!server.surfaces[&surface].xdg.as_ref().unwrap().minimized);
        assert_eq!(server.keyboard_focus(), Some(surface));
    }

    #[test]
    fn maximizing_a_snapped_window_restores_to_what_it_had_before_the_snap() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.move_window(surface, 200, 100);
        chord(&mut server, &[125, 105]);
        // Up on a half gives its upper quarter, and Up on that the top half.
        chord(&mut server, &[125, 103]);
        assert_eq!(frame(&server), (6, 6, 631, 391));
        chord(&mut server, &[125, 103]);
        assert_eq!(frame(&server), (6, 6, 1268, 391));
        chord(&mut server, &[125, 33]);
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
        chord(&mut server, &[125, 19]);
        assert_eq!(frame(&server), (200, 100, 100, 50));
    }

    #[test]
    fn a_window_dragged_to_an_edge_is_snapped_or_maximized() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.move_window(surface, 200, 100);
        server.pointer_motion(250.0, 120.0, 1);
        server.keyboard_key(125, true, 2, Default::default());
        server.pointer_button(0x110, true, 3);
        server.pointer_motion(0.0, 300.0, 4);

        server.pointer_button(0x110, false, 5);
        assert_eq!(frame(&server), (6, 6, 631, 788));
        // Dragged again to the middle of the top edge: maximized.
        server.pointer_motion(100.0, 300.0, 6);
        server.pointer_button(0x110, true, 7);
        server.pointer_motion(640.0, 0.0, 8);
        server.pointer_button(0x110, false, 9);
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
    }

    #[test]
    fn a_window_dragged_to_the_outer_part_of_the_top_edge_takes_a_quarter() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.move_window(surface, 200, 100);
        server.pointer_motion(250.0, 120.0, 1);
        server.keyboard_key(125, true, 2, Default::default());
        server.pointer_button(0x110, true, 3);
        // The first quarter of the top edge is the corner's, the maximization
        // starts at 320 of 1280 (MIKSPEC-0110.R21).
        server.pointer_motion(100.0, 0.0, 4);
        server.pointer_button(0x110, false, 5);

        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert!(!xdg.maximized);
        assert_eq!(
            server.cells_of(surface),
            Some(super::super::solve::cell::UL)
        );
    }

    #[test]
    fn a_window_dragged_to_a_corner_takes_a_quarter() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.move_window(surface, 200, 100);
        server.pointer_motion(250.0, 120.0, 1);
        server.keyboard_key(125, true, 2, Default::default());
        server.pointer_button(0x110, true, 3);
        server.pointer_motion(1279.0, 799.0, 4);

        server.pointer_button(0x110, false, 5);
        assert_eq!(frame(&server), (643, 403, 631, 391));
        assert_eq!(
            server.cells_of(surface),
            Some(super::super::solve::cell::LR)
        );
    }

    #[test]
    fn super_and_an_arrow_change_nothing_for_a_fullscreen_window() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server
            .surfaces
            .get_mut(&surface)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .fullscreen = true;
        let before = frame(&server);

        // The four arrows, alone and with Shift (MIKSPEC-0110.R7).
        for arrow in [103, 108, 105, 106] {
            chord(&mut server, &[125, arrow]);
            chord(&mut server, &[125, 42, arrow]);
        }
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert!(xdg.fullscreen && !xdg.maximized);
        assert_eq!(
            server.with_window(surface, |w| w.place.slot()).flatten(),
            None
        );
        assert_eq!(server.windows.tiles.count(), 0);
        assert_eq!(frame(&server), before);
    }

    #[test]
    fn left_on_the_left_half_of_a_window_alone_in_its_group_gives_the_first_third() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        chord(&mut server, &[125, 105]);
        let slot = server.with_window(surface, |w| w.place.slot()).flatten();
        assert!(slot.is_some());

        chord(&mut server, &[125, 105]);
        let thirds = server.with_window(surface, |w| w.place.slot()).flatten();
        assert_eq!(thirds.map(|s| s.cells), Some(1));
        assert_eq!(thirds.map(|s| s.group), slot.map(|s| s.group));
        assert_eq!(server.windows.tiles.count(), 1);
        assert_eq!(frame(&server), (6, 6, 418, 788));
    }

    #[test]
    fn a_maximized_window_keeps_its_slot_and_is_in_it_again_when_it_is_restored() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        chord(&mut server, &[125, 105]);
        assert_eq!(server.windows.tiles.count(), 1);

        // Another snap gives the empty slot of the group, which stays.
        chord(&mut server, &[125, 106]);
        assert_eq!(server.windows.tiles.count(), 1);
        chord(&mut server, &[125, 103]);
        assert_eq!(frame(&server), (643, 6, 631, 391));

        // Maximizing keeps the slot and the group, and the same key puts the
        // window back in its slot (MIKSPEC-0110.R7).
        chord(&mut server, &[125, 33]);
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
        assert_eq!(server.windows.tiles.count(), 1);
        assert!(
            server
                .with_window(surface, |w| w.place.slot())
                .flatten()
                .is_some()
        );
        assert_eq!(frame(&server).0, 6);
        chord(&mut server, &[125, 33]);
        assert!(!server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
        assert_eq!(frame(&server), (643, 6, 631, 391));
        assert_eq!(server.windows.tiles.count(), 1);
    }

    #[test]
    fn moving_a_snapped_window_keeps_its_frame_and_its_size() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.move_window(surface, 200, 100);
        chord(&mut server, &[125, 106]);
        assert_eq!(frame(&server), (643, 6, 631, 788));
        server.pointer_motion(960.0, 400.0, 1);
        server.keyboard_key(125, true, 2, Default::default());

        server.pointer_button(0x110, true, 3);
        // The window keeps its frame and its size when the move starts, and
        // goes with the pointer (MIKSPEC-0074.R58).
        assert_eq!(frame(&server), (643, 6, 631, 788));
        // It is torn by a move of 96 pixels and more: it takes the size of
        // its free frame, the pointer keeping its relative place in it, and
        // is released in the gap between the slots, so that it leaves its
        // group and is a free window with the frame that it has
        // (MIKSPEC-0110.R25).
        server.pointer_motion(640.0, 300.0, 4);
        assert_eq!(frame(&server), (590, 275, 100, 50));
        server.pointer_button(0x110, false, 5);
        assert_eq!(frame(&server), (590, 275, 100, 50));
        // It is no longer snapped: Super and M minimize it.
        chord(&mut server, &[125, 50]);
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().minimized);
    }

    #[test]
    fn a_window_released_at_the_left_edge_takes_the_empty_left_slot_of_its_group() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        chord(&mut server, &[125, 106]);
        assert_eq!(frame(&server), (643, 6, 631, 788));
        // The left slot of its group is empty: the target of the left edge
        // gives it that slot (MIKSPEC-0110.R21).
        server.pointer_motion(900.0, 400.0, 1);
        server.keyboard_key(125, true, 2, Default::default());
        server.pointer_button(0x110, true, 3);
        server.pointer_motion(0.0, 400.0, 4);
        server.pointer_button(0x110, false, 5);

        assert_eq!(frame(&server), (6, 6, 631, 788));
        assert_eq!(
            server.cells_of(surface),
            Some(super::super::solve::cell::LEFT)
        );
        assert_eq!(server.windows.tiles.count(), 1);
    }

    #[test]
    fn a_window_released_over_the_empty_slot_of_its_group_away_from_the_edges_floats() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        chord(&mut server, &[125, 106]);
        // No snap target lies over the empty slot, and the move is long
        // enough to tear the window: it floats where it is released
        // (MIKSPEC-0110.R25).
        server.pointer_motion(900.0, 400.0, 1);
        server.keyboard_key(125, true, 2, Default::default());
        server.pointer_button(0x110, true, 3);
        server.pointer_motion(300.0, 400.0, 4);
        server.pointer_button(0x110, false, 5);

        assert_eq!(server.cells_of(surface), None);
        assert_eq!(
            server.with_window(surface, |w| w.place.slot()).flatten(),
            None
        );
        assert_ne!(frame(&server), (6, 6, 631, 788));
    }

    #[test]
    fn a_press_at_the_arc_of_a_rounded_corner_resizes_from_that_corner() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.set_frame(
            surface,
            Rect {
                x: 100,
                y: 100,
                width: 200,
                height: 100,
            },
        );
        // The corner of the frame is clipped, and so is the pointer's place
        // there beyond the band along the arc, which reaches 12 pixels
        // outside it: what lies beneath has it, and no resize starts.
        server.pointer_motion(88.0, 88.0, 1);
        server.pointer_button(0x110, true, 2);
        assert!(server.pointer.resizing().is_none());
        server.pointer_button(0x110, false, 3);

        // The arc is at about 3 pixels from the corner on the diagonal.
        server.pointer_motion(105.0, 105.0, 4);
        server.pointer_button(0x110, true, 5);
        assert!(server.pointer.resizing().is_some());
        server.pointer_motion(95.0, 95.0, 6);
        server.pointer_button(0x110, false, 7);
        assert_eq!(frame(&server), (90, 90, 210, 110));
    }

    #[test]
    fn the_arc_of_the_bottom_right_corner_of_a_200_by_150_window_resizes_it() {
        // The geometry that the desktop run uses: the pointer 6 pixels in
        // from both edges of the corner.
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.set_frame(
            surface,
            Rect {
                x: 300,
                y: 200,
                width: 200,
                height: 150,
            },
        );
        server.pointer_motion(494.0, 344.0, 1);
        server.pointer_button(0x110, true, 2);
        assert!(server.pointer.resizing().is_some());
        server.pointer_motion(594.0, 404.0, 3);
        server.pointer_button(0x110, false, 4);
        assert_eq!(frame(&server), (300, 200, 300, 210));
    }

    #[test]
    fn a_resize_that_moves_no_line_is_rejected_and_the_window_keeps_its_slot() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.move_window(surface, 200, 100);
        chord(&mut server, &[125, 105]);
        // The snapped frame is (6, 6, 631, 788): its bottom band is at 794,
        // and the bottom edge of the half is an edge of the bounds.
        server.pointer_motion(300.0, 796.0, 1);

        server.pointer_button(0x110, true, 2);
        assert!(server.pointer.resizing().is_none());
        server.pointer_motion(300.0, 700.0, 3);
        server.pointer_button(0x110, false, 4);
        assert_eq!(frame(&server), (6, 6, 631, 788));
        assert_eq!(server.windows.tiles.count(), 1);
        assert!(
            server
                .with_window(surface, |w| w.place.slot())
                .flatten()
                .is_some()
        );
        chord(&mut server, &[125, 50]);
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().minimized);
    }

    #[test]
    fn alt_and_f4_close_the_window_but_ctrl_alt_f4_does_not() {
        let mut server = Server::new();
        let (_, _) = with_focused_window(&mut server);
        server.keyboard_key(56, true, 0, Default::default());
        server.keyboard_key(29, true, 0, Default::default());
        assert!(!server.shortcut(62, true));
        server.keyboard_key(29, false, 0, Default::default());
        assert!(server.shortcut(62, true));
    }

    #[test]
    fn shortcut_keys_do_not_reach_clients_and_other_keys_do() {
        let mut server = Server::new();
        let (_, _) = with_focused_window(&mut server);
        server.keyboard_key(125, true, 0, Default::default());
        assert!(server.shortcut(103, true));
        // Its release is swallowed once, then keys are the client's again.
        assert!(server.shortcut(103, false));
        assert!(!server.shortcut(103, false));
        assert!(!server.shortcut(30, true));
    }

    #[test]
    fn a_move_request_during_a_grab_changes_nothing() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        let surface = *server.surfaces.keys().next().unwrap();
        server.move_window(surface, 100, 100);
        pointer_events(&mut server, &client);
        server.pointer_motion(95.0, 125.0, 1);
        server.pointer_button(0x110, true, 2);
        assert!(server.pointer.resizing().is_some());

        server.record_press(client.id, 7);
        server.request_move(client.id, surface, 7);
        server.request_resize(client.id, surface, 7, 8);
        assert!(server.pointer.moving().is_none());
        // The release ends the resize, and nothing resizes afterwards.
        server.pointer_button(0x110, false, 3);
        assert!(server.pointer.resizing().is_none());
        server.pointer_motion(10.0, 125.0, 4);
        assert_eq!(frame(&server), (100, 100, 100, 50));
    }

    #[test]
    fn moving_a_maximized_window_restores_it_under_the_pointer() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        let surface = *server.surfaces.keys().next().unwrap();
        server.move_window(surface, 200, 100);
        server.windows();
        // It is maximized: as large as the screen, at its corner.
        server.buffer_sizes.insert(99, (1280, 800));
        let xdg = super::super::xdg::XdgState::windowed(None, false);
        server.surfaces.get_mut(&surface).unwrap().xdg = Some(xdg);

        server
            .surfaces
            .get_mut(&surface)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .maximized = true;
        assert_eq!(frame(&server), (6, 6, 1280, 800));

        pointer_events(&mut server, &client);
        // Not within 6 pixels of an edge, which a resize takes.
        server.pointer_motion(640.0, 20.0, 1);
        server.keyboard_key(125, true, 2, Default::default());
        server.pointer_button(0x110, true, 3);
        // The window is restored, 100 by 50 again, with the pointer at the
        // same fraction of its width and of its height as in the maximized
        // frame (MIKSPEC-0074.R58, MIKSPEC-0110.R28): 14 of 800 pixels down
        // is the first row.
        assert!(!server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
        assert_eq!(frame(&server), (591, 20, 100, 50));
        server.pointer_motion(700.0, 60.0, 4);
        assert_eq!(frame(&server), (651, 60, 100, 50));
    }

    /// The states, in the order of the button events in `events`.
    fn button_states(events: &[(u32, u16, Vec<Arg>)]) -> Vec<Arg> {
        events
            .iter()
            .filter(|e| e.1 == BUTTON)
            .map(|e| match e.2[3] {
                Arg::Uint(state) => Arg::Uint(state),
                _ => panic!("a state"),
            })
            .collect()
    }

    #[test]
    fn a_pointer_that_goes_releases_its_button_to_the_client_that_got_the_press() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        server.pointer_device_added("a");
        server.pointer_motion(10.0, 10.0, 1);
        server.pointer_button_of("a", 0x110, true, 2);
        server.pointer_frame();
        let pressed = button_states(&pointer_events(&mut server, &client));
        assert_eq!(pressed, [Arg::Uint(wl_pointer::button_state::PRESSED)]);
        server.pointer_device_gone("a", 3);
        let events = pointer_events(&mut server, &client);

        // One release, and, as no pointer is left, the pointer leaves,
        // and the group of events ends with a frame.
        let released = button_states(&events);
        assert_eq!(released, [Arg::Uint(wl_pointer::button_state::RELEASED)]);
        assert!(events.iter().any(|e| e.1 == LEAVE));
        assert_eq!(events.last().map(|e| e.1), Some(FRAME));
        assert!(server.pointer.pressed.is_empty());

        // The button is new for the next pointer.
        server.pointer_device_added("b");
        server.pointer_motion(11.0, 10.0, 4);
        pointer_events(&mut server, &client);
        server.pointer_button_of("b", 0x110, true, 5);
        assert_eq!(button_events(&mut server, &client), 1);
    }

    #[test]
    fn a_button_that_another_pointer_holds_is_not_released() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        server.pointer_device_added("a");
        server.pointer_device_added("b");
        server.pointer_motion(10.0, 10.0, 1);
        server.pointer_button_of("a", 0x110, true, 2);

        server.pointer_button_of("b", 0x110, true, 3);
        pointer_events(&mut server, &client);
        server.pointer_device_gone("a", 4);
        assert_eq!(button_events(&mut server, &client), 0);
        assert!(server.pointer.pressed.contains(&0x110));
        server.pointer_device_gone("b", 5);
        let released = button_states(&pointer_events(&mut server, &client));
        assert_eq!(released, [Arg::Uint(wl_pointer::button_state::RELEASED)]);
    }

    #[test]
    fn a_release_on_one_pointer_is_not_released_again_when_another_goes() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        server.pointer_device_added("a");
        server.pointer_device_added("b");
        server.pointer_motion(10.0, 10.0, 1);

        server.pointer_button_of("a", 0x110, true, 2);
        server.pointer_button_of("b", 0x110, true, 3);
        server.pointer_button_of("a", 0x110, false, 4);
        let events = pointer_events(&mut server, &client);
        assert_eq!(button_states(&events).len(), 2);
        server.pointer_device_gone("b", 5);
        assert_eq!(button_events(&mut server, &client), 0);
    }

    #[test]
    fn a_resize_that_the_compositor_started_ends_with_its_pointer_and_tells_no_client() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        let surface = *server.surfaces.keys().next().unwrap();
        server.move_window(surface, 100, 100);
        server.pointer_device_added("a");
        pointer_events(&mut server, &client);

        server.pointer_motion(95.0, 125.0, 1);
        server.pointer_button_of("a", 0x110, true, 2);
        assert!(server.pointer.resizing().is_some());
        server.pointer_device_gone("a", 3);
        assert!(server.pointer.resizing().is_none());
        assert!(server.pointer.pressed.is_empty());
        assert_eq!(button_events(&mut server, &client), 0);
    }

    #[test]
    fn losing_the_seat_releases_every_button_and_the_pointer_leaves() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        server.pointer_device_added("a");
        server.pointer_device_added("b");
        server.pointer_motion(10.0, 10.0, 1);
        server.pointer_button_of("a", 0x110, true, 2);
        server.pointer_button_of("b", 0x111, true, 3);

        pointer_events(&mut server, &client);
        server.pointer_seat_lost(4);
        let events = pointer_events(&mut server, &client);
        assert_eq!(button_states(&events).len(), 2);
        assert!(events.iter().any(|e| e.1 == LEAVE));
        assert_eq!(events.last().map(|e| e.1), Some(FRAME));
        assert!(server.pointer.pressed.is_empty());
        assert!(server.pointer.focus.is_none());
    }

    #[test]
    fn a_resize_ends_when_the_window_is_gone() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        let surface = *server.surfaces.keys().next().unwrap();
        server.move_window(surface, 100, 100);
        pointer_events(&mut server, &client);

        server.pointer_motion(95.0, 125.0, 1);
        server.pointer_button(0x110, true, 2);
        assert!(server.pointer.resizing().is_some());
        server.surfaces.get_mut(&surface).unwrap().current.buffer = None;
        server.pointer_motion(60.0, 125.0, 3);
        assert!(server.pointer.resizing().is_none());
    }

    #[test]
    fn resizing_a_maximized_window_restores_it_and_goes_on_from_its_old_frame() {
        let mut server = Server::new();
        let (_, surface) = with_focused_window(&mut server);
        server.move_window(surface, 200, 100);
        chord(&mut server, &[125, 33]);
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().maximized);

        server.start_resize(surface, super::super::grabs::RIGHT, 0x110);
        assert!(!server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
        assert_eq!(frame(&server), (200, 100, 100, 50));
        assert_eq!(
            server
                .pointer
                .resizing()
                .map(|r| (r.surface, r.frame.x, r.frame.width)),
            Some((surface, 200, 100))
        );
    }

    #[test]
    fn one_grab_at_a_time() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        let surface = *server.surfaces.keys().next().unwrap();
        server.move_window(surface, 100, 100);
        pointer_events(&mut server, &client);

        server.pointer_motion(150.0, 120.0, 1);
        server.keyboard_key(125, true, 2, Default::default());
        server.pointer_button(0x110, true, 3);
        // The secondary button during the move starts no resize.
        server.pointer_button(0x111, true, 4);
        server.pointer_motion(250.0, 220.0, 5);
        assert_eq!(frame(&server), (200, 200, 100, 50));
    }

    #[test]
    fn super_and_the_secondary_button_resize_from_the_nearest_corner() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        let surface = *server.surfaces.keys().next().unwrap();
        server.move_window(surface, 100, 100);
        pointer_events(&mut server, &client);

        // Near the bottom right corner of the window.
        server.pointer_motion(190.0, 145.0, 1);
        server.keyboard_key(125, true, 2, Default::default());
        server.pointer_button(0x111, true, 3);
        server.pointer_motion(230.0, 175.0, 4);
        assert_eq!(frame(&server), (100, 100, 140, 80));
        server.pointer_button(0x111, false, 5);
        assert_eq!(button_events(&mut server, &client), 0);
    }

    #[test]
    fn super_and_the_primary_button_move_the_window_without_its_client() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        pointer_events(&mut server, &client);
        server.pointer_motion(10.0, 10.0, 1);
        server.keyboard_key(125, true, 2, Default::default());
        server.pointer_button(0x110, true, 3);
        assert_eq!(button_events(&mut server, &client), 0);
        server.pointer_motion(110.0, 60.0, 4);

        assert_eq!(corner(&server), (100, 50));
        server.pointer_button(0x110, false, 5);
        assert_eq!(button_events(&mut server, &client), 0);
        // After the move the pointer is a pointer again: the window is
        // where it was put, and clicks reach its client.
        server.keyboard_key(125, false, 6, Default::default());
        server.pointer_motion(120.0, 70.0, 7);
        server.pointer_button(0x110, true, 8);
        assert_eq!(button_events(&mut server, &client), 1);
        assert_eq!(corner(&server), (100, 50));
    }

    #[test]
    fn the_primary_button_without_super_does_not_move_the_window() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        pointer_events(&mut server, &client);
        server.pointer_motion(10.0, 10.0, 1);
        server.pointer_button(0x110, true, 3);
        server.pointer_motion(110.0, 60.0, 4);
        assert_eq!(corner(&server), (0, 0));
        assert_eq!(button_events(&mut server, &client), 1);
    }

    #[test]
    fn xdg_toplevel_move_follows_the_press_that_it_names() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        let surface = *server.surfaces.keys().next().unwrap();
        pointer_events(&mut server, &client);
        server.pointer_motion(10.0, 10.0, 1);
        server.pointer_button(0x110, true, 2);
        let serial = server.activation.last_press().unwrap();
        // A serial that is not of a press that it got does nothing.
        server.request_move(client.id, surface, serial + 100);

        server.pointer_motion(60.0, 40.0, 3);
        assert_eq!(corner(&server), (0, 0));
        // The pointer holds the window where it is, at (60, 40).
        server.request_move(client.id, surface, serial);
        server.pointer_motion(110.0, 60.0, 4);
        assert_eq!(corner(&server), (50, 20));
        server.pointer_button(0x110, false, 5);
        server.pointer_motion(0.0, 0.0, 6);
        assert_eq!(corner(&server), (50, 20));
    }

    #[test]
    fn keeps_the_surface_of_a_press_until_the_release() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        server.pointer_motion(10.0, 10.0, 1);
        server.pointer_button(0x110, true, 2);
        server.pointer_motion(300.0, 300.0, 3);
        server.pointer_frame();
        let kinds: Vec<u16> = pointer_events(&mut server, &client)
            .iter()
            .map(|e| e.1)
            .collect();

        assert_eq!(kinds, [ENTER, MOTION, BUTTON, MOTION, FRAME]);
        server.pointer_button(0x110, false, 4);
        server.pointer_frame();
        let kinds: Vec<u16> = pointer_events(&mut server, &client)
            .iter()
            .map(|e| e.1)
            .collect();
        assert_eq!(kinds, [BUTTON, LEAVE, FRAME]);
    }

    #[test]
    fn scrolls_in_notches() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        server.pointer_motion(10.0, 10.0, 1);
        pointer_events(&mut server, &client);
        server.pointer_axis(2, 0, 5);
        server.pointer_frame();

        let events = pointer_events(&mut server, &client);
        let axis = events.iter().find(|e| e.1 == AXIS).unwrap();
        let vertical = wl_pointer::axis::VERTICAL_SCROLL;
        assert_eq!(
            axis.2[1..],
            [Arg::Uint(vertical), Arg::Fixed(Fixed(30 * 256))]
        );
    }

    #[test]
    fn takes_the_cursor_of_the_client_under_the_pointer() {
        let mut server = Server::new();
        let client = with_window(&mut server);
        assert_eq!(server.cursor(), Cursor::Shape(DEFAULT_SHAPE));
        server.pointer_motion(10.0, 10.0, 1);
        let serial = match &pointer_events(&mut server, &client)[0].2[0] {
            Arg::Uint(serial) => *serial,
            other => panic!("{other:?}"),
        };

        // An older serial is ignored, the last one hides the cursor.
        client.send(
            &mut server,
            5,
            0,
            vec![
                Arg::Uint(serial - 1),
                Arg::Object(None),
                Arg::Int(0),
                Arg::Int(0),
            ],
        );

        assert_eq!(server.cursor(), Cursor::Shape(DEFAULT_SHAPE));
        client.send(
            &mut server,
            5,
            0,
            vec![
                Arg::Uint(serial),
                Arg::Object(None),
                Arg::Int(0),
                Arg::Int(0),
            ],
        );

        assert_eq!(server.cursor(), Cursor::Hidden);
        // A surface of its own as the cursor; the window cannot be one.
        client.send(&mut server, 3, 0, vec![Arg::NewId(NewId(7))]);

        client.send(
            &mut server,
            5,
            0,
            vec![
                Arg::Uint(serial),
                Arg::Object(Some(7)),
                Arg::Int(3),
                Arg::Int(4),
            ],
        );

        let Cursor::Surface { hotspot, .. } = server.cursor() else {
            panic!("a cursor surface");
        };

        assert_eq!(hotspot, (3, 4));
        client.send(
            &mut server,
            5,
            0,
            vec![
                Arg::Uint(serial),
                Arg::Object(Some(6)),
                Arg::Int(0),
                Arg::Int(0),
            ],
        );

        assert_eq!(client.error(&mut server), Some(wl_pointer::error::ROLE));
        // Away from the window, the default shape.
        server.pointer_motion(600.0, 600.0, 2);
        assert_eq!(server.cursor(), Cursor::Shape(DEFAULT_SHAPE));
    }
}
