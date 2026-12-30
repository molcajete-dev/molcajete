//! Keyboard and mouse state tracking. DOM listeners live in `client.rs`;
//! this module only turns browser events into Guacamole key/mouse updates.

pub mod keysym;

use std::collections::HashMap;

use molcajete_protocol::MouseButtons;
use molcajete_protocol::wheel::{MAX_UNITS, NOTCH};

/// Who composes text typed with an input method (Hangul, …).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Composition {
    /// The browser's IME composes; finished text is typed as Unicode keysyms.
    #[default]
    Local,
    /// Keys are sent by their physical position (US layout) as they are
    /// pressed and the remote host's IME composes, as native RDP and VNC
    /// clients do.
    Remote {
        /// Caps Lock switches the remote input mode (Hangul/English) instead
        /// of locking capitals: the key macOS uses to switch input sources.
        caps_lock_toggles: bool,
    },
}

/// Tracks pressed keys by physical key (`KeyboardEvent.code`) so that each
/// release reports the same keysym as its press, even if modifiers changed
/// in between (press Shift, press "a" → "A", release Shift, release "a").
#[derive(Default)]
pub struct Keyboard {
    pressed: HashMap<String, u32>,
    composition: Composition,
    /// Whether capitals are locked, as last reported by the browser.
    caps_locked: bool,
    /// A Caps Lock `keydown` was taken as a toggle; its `keyup` is not one.
    caps_toggle_down: bool,
    /// `ControlLeft` is down as part of AltGr on Windows, and its Ctrl was
    /// let go on the remote side (see [`Keyboard::take_ctrl_for_alt_graph`]).
    alt_graph_ctrl: bool,
}

/// A key press (`true`) or release (`false`).
pub type KeyEvent = (u32, bool);

/// The modifier flags of a key event (`ctrlKey`, `altKey`, `shiftKey`,
/// `metaKey`, `getModifierState("AltGraph")`) as a bit set.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Modifiers(u32);

impl Modifiers {
    pub const CTRL: u32 = 1;
    pub const ALT: u32 = 2;
    pub const SHIFT: u32 = 4;
    pub const META: u32 = 8;
    pub const ALT_GRAPH: u32 = 16;

    pub fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    fn has(self, bit: u32) -> bool {
        self.0 & bit != 0
    }
}

/// The modifiers kept in step with the event flags: the flag, the code a
/// press that only the flags reported is filed under, and the keysyms of
/// the left and the right key.
const SYNCED_MODIFIERS: [(u32, &str, [u32; 2]); 4] = [
    (
        Modifiers::CTRL,
        "ControlLeft",
        [keysym::CONTROL_L, keysym::CONTROL_R],
    ),
    (Modifiers::ALT, "AltLeft", [keysym::ALT_L, keysym::ALT_R]),
    (
        Modifiers::SHIFT,
        "ShiftLeft",
        [keysym::SHIFT_L, keysym::SHIFT_R],
    ),
    (
        Modifiers::META,
        "MetaLeft",
        [keysym::SUPER_L, keysym::SUPER_R],
    ),
];

fn tap(keysym: u32) -> Vec<KeyEvent> {
    vec![(keysym, true), (keysym, false)]
}

impl Keyboard {
    pub fn set_composition(&mut self, composition: Composition) {
        self.composition = composition;
        self.caps_toggle_down = false;
    }

    pub fn composition(&self) -> Composition {
        self.composition
    }

    fn caps_lock_toggles(&self) -> bool {
        matches!(
            self.composition,
            Composition::Remote {
                caps_lock_toggles: true
            }
        )
    }

    fn shift_held(&self) -> bool {
        self.pressed
            .values()
            .any(|&k| k == keysym::SHIFT_L || k == keysym::SHIFT_R)
    }

    /// Caps Lock while it toggles the remote input mode. A press that
    /// changes the lock state (a long press on macOS) is still Caps Lock;
    /// any other press is the toggle. Browsers on macOS report only
    /// `keydown` or only `keyup` for some presses, so either counts once.
    fn caps_lock_event(&mut self, down: bool, locked: bool) -> Vec<KeyEvent> {
        if locked != self.caps_locked {
            self.caps_locked = locked;
            self.caps_toggle_down = false;
            return tap(keysym::CAPS_LOCK);
        }
        if down {
            // Auto-repeat must not toggle again.
            let first = !self.caps_toggle_down;
            self.caps_toggle_down = true;
            return if first {
                tap(keysym::HANGUL)
            } else {
                Vec::new()
            };
        }
        if std::mem::take(&mut self.caps_toggle_down) {
            Vec::new()
        } else {
            tap(keysym::HANGUL)
        }
    }

    /// The keysym to send for a key the local input method claimed, when the
    /// remote host composes: the key's US-layout character.
    fn physical_keysym(&self, key: &str, code: &str, composing: bool) -> Option<u32> {
        if self.composition == Composition::Local {
            return None;
        }
        if !(composing || key == "Process" || keysym::is_hangul_key(key)) {
            return None;
        }
        keysym::us_layout_char(code, self.shift_held())
            .map(|c| c as u32)
            .or_else(|| keysym::editing_key_by_code(code))
    }

    /// Brings Ctrl, Alt, Shift and Meta in line with the flags of a key
    /// event, as `Guacamole.Keyboard` does: a modifier the flags report but
    /// no `keydown` pressed is pressed, one pressed that the flags no
    /// longer report is released. A browser sends a modifier's `keydown`
    /// once, so a stray `keyup` (iPadOS Safari sends one now and then while
    /// the key is held) or a lost one would otherwise last until the key is
    /// pressed again. `own` is the keysym of the event's key, whose flag
    /// describes the key itself and is left alone. So are Ctrl and Alt
    /// while AltGr is down, by the flags or by its keys (its own and the
    /// `ControlLeft` Windows sends with it): Windows reports AltGr as Ctrl
    /// and Alt, and as only one of the two once one of its keys is up.
    /// `None` (a caller that does not pass the flags) changes nothing.
    fn sync_modifiers(&mut self, flags: Option<Modifiers>, own: Option<u32>) -> Vec<KeyEvent> {
        let Some(flags) = flags else {
            return Vec::new();
        };
        let alt_graph = flags.has(Modifiers::ALT_GRAPH)
            || own == Some(keysym::ALT_GRAPH)
            || self.alt_graph_ctrl
            || self.is_down(&[keysym::ALT_GRAPH]);
        let mut events = Vec::new();
        for (bit, code, keysyms) in SYNCED_MODIFIERS {
            if own.is_some_and(|k| keysyms.contains(&k))
                || (alt_graph && bit & (Modifiers::CTRL | Modifiers::ALT) != 0)
            {
                continue;
            }
            let held: Vec<String> = self
                .pressed
                .iter()
                .filter(|(_, k)| keysyms.contains(k))
                .map(|(id, _)| id.clone())
                .collect();
            if flags.has(bit) && held.is_empty() {
                self.pressed.insert(code.to_owned(), keysyms[0]);
                events.push((keysyms[0], true));
            } else if !flags.has(bit) {
                for id in held {
                    if let Some(k) = self.pressed.remove(&id) {
                        events.push((k, false));
                    }
                }
            }
        }
        events
    }

    /// Windows sends AltGr as a `ControlLeft` press followed by AltGr
    /// itself (`AltRight`, `key` "AltGraph"), and repeats both while AltGr
    /// is held. The characters AltGr types are sent as they are, so a Ctrl
    /// held with them would only make shortcuts of them on the remote side
    /// (Ctrl+2 for `@`, or a NUL in a terminal). The Ctrl is therefore let
    /// go as AltGr goes down, and the `ControlLeft` key sends nothing more
    /// until its `keyup`.
    fn take_ctrl_for_alt_graph(&mut self) -> Option<KeyEvent> {
        if self.pressed.get("ControlLeft") != Some(&keysym::CONTROL_L) {
            return None;
        }
        self.pressed.remove("ControlLeft");
        self.alt_graph_ctrl = true;
        Some((keysym::CONTROL_L, false))
    }

    /// Handles `keydown`. Returns the events to send, or `None` when the
    /// event should be left to the browser (IME composition, dead keys).
    /// `caps_lock` is the lock state the event reports, `modifiers` its
    /// modifier flags (see [`Keyboard::sync_modifiers`]).
    pub fn key_down(
        &mut self,
        key: &str,
        code: &str,
        location: u32,
        composing: bool,
        caps_lock: bool,
        modifiers: Option<Modifiers>,
    ) -> Option<Vec<KeyEvent>> {
        if code == "CapsLock" && self.caps_lock_toggles() {
            let mut events = self.sync_modifiers(modifiers, None);
            events.extend(self.caps_lock_event(true, caps_lock));
            return Some(events);
        }
        self.caps_locked = caps_lock;
        let keysym = match self.physical_keysym(key, code, composing) {
            Some(keysym) => keysym,
            None if composing || key == "Process" || key == "Dead" => return None,
            None => keysym::keysym_for_event(key, code, location)?,
        };
        let id = if code.is_empty() { key } else { code };
        if id == "ControlLeft" && self.alt_graph_ctrl {
            // Windows repeats it while AltGr is held. With AltGr up, its
            // `keyup` was lost and this is a press of its own.
            if self.is_down(&[keysym::ALT_GRAPH]) {
                return Some(self.sync_modifiers(modifiers, Some(keysym)));
            }
            self.alt_graph_ctrl = false;
        }
        let mut events = self.sync_modifiers(modifiers, Some(keysym));
        if keysym == keysym::ALT_GRAPH {
            events.extend(self.take_ctrl_for_alt_graph());
        }
        if let Some(previous) = self.pressed.insert(id.to_owned(), keysym)
            && previous != keysym
        {
            events.push((previous, false));
        }
        events.push((keysym, true));
        Some(events)
    }

    /// Handles `keyup`, with the event's lock state and modifier flags as
    /// for [`Keyboard::key_down`].
    pub fn key_up(
        &mut self,
        key: &str,
        code: &str,
        location: u32,
        caps_lock: bool,
        modifiers: Option<Modifiers>,
    ) -> Vec<KeyEvent> {
        if code == "CapsLock" && self.caps_lock_toggles() {
            let mut events = self.sync_modifiers(modifiers, None);
            events.extend(self.caps_lock_event(false, caps_lock));
            return events;
        }
        let id = if code.is_empty() { key } else { code };
        if id == "ControlLeft" && std::mem::take(&mut self.alt_graph_ctrl) {
            // Its Ctrl was let go when AltGr went down.
            return self.sync_modifiers(modifiers, Some(keysym::CONTROL_L));
        }
        // Release without a matching press (e.g. focus moved in while the
        // key was held). Releasing an unpressed key is harmless.
        let release = self
            .pressed
            .remove(id)
            .or_else(|| keysym::keysym_for_event(key, code, location));
        let mut events = self.sync_modifiers(modifiers, release);
        events.extend(release.map(|k| (k, false)));
        events
    }

    /// Releases everything (on blur or disconnect).
    pub fn release_all(&mut self) -> Vec<KeyEvent> {
        self.caps_toggle_down = false;
        self.alt_graph_ctrl = false;
        self.pressed
            .drain()
            .map(|(_, keysym)| (keysym, false))
            .collect()
    }

    pub fn any_pressed(&self) -> bool {
        !self.pressed.is_empty()
    }

    /// Whether a key with one of these keysyms is held.
    pub fn is_down(&self, keysyms: &[u32]) -> bool {
        self.pressed.values().any(|k| keysyms.contains(k))
    }
}

/// How long a modifier pressed from the page stays down.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// Not held.
    #[default]
    Off,
    /// Held for the next key, then released.
    Once,
    /// Held until it is turned off.
    Locked,
}

impl Hold {
    pub fn parse(hold: &str) -> Option<Self> {
        Some(match hold {
            "off" => Self::Off,
            "once" => Self::Once,
            "locked" => Self::Locked,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Once => "once",
            Self::Locked => "locked",
        }
    }
}

/// Modifiers held with a button of the page instead of a key: an
/// on-screen keyboard or browser-reserved shortcut lacks them, so the page
/// holds them for the next key typed, or until turned off.
#[derive(Default)]
pub struct HeldModifiers {
    ctrl: Hold,
    alt: Hold,
    shift: Hold,
    meta: Hold,
}

impl HeldModifiers {
    fn slot(&mut self, name: &str) -> Option<(&mut Hold, u32)> {
        match name {
            "ctrl" => Some((&mut self.ctrl, keysym::CONTROL_L)),
            "alt" => Some((&mut self.alt, keysym::ALT_L)),
            "shift" => Some((&mut self.shift, keysym::SHIFT_L)),
            "meta" => Some((&mut self.meta, keysym::SUPER_L)),
            _ => None,
        }
    }

    fn slots(&mut self) -> [(&mut Hold, u32); 4] {
        [
            (&mut self.ctrl, keysym::CONTROL_L),
            (&mut self.alt, keysym::ALT_L),
            (&mut self.shift, keysym::SHIFT_L),
            (&mut self.meta, keysym::SUPER_L),
        ]
    }

    /// Sets how the modifier `name` (`ctrl`, `alt`, `shift` or `meta`) is
    /// held. Returns the press or release that makes the remote side
    /// follow, or `None` for an unknown name.
    pub fn set(&mut self, name: &str, hold: Hold) -> Option<Vec<KeyEvent>> {
        let (slot, keysym) = self.slot(name)?;
        let was_held = std::mem::replace(slot, hold) != Hold::Off;
        let is_held = hold != Hold::Off;
        Some(if was_held == is_held {
            Vec::new()
        } else {
            vec![(keysym, is_held)]
        })
    }

    pub fn ctrl(&self) -> Hold {
        self.ctrl
    }

    pub fn alt(&self) -> Hold {
        self.alt
    }

    pub fn shift(&self) -> Hold {
        self.shift
    }

    pub fn meta(&self) -> Hold {
        self.meta
    }

    pub fn state(&self) -> (Hold, Hold, Hold, Hold) {
        (self.ctrl, self.alt, self.shift, self.meta)
    }

    /// Whether the modifier with this keysym is held.
    pub fn is_held(&self, keysym: u32) -> bool {
        match keysym {
            keysym::CONTROL_L => self.ctrl != Hold::Off,
            keysym::ALT_L => self.alt != Hold::Off,
            keysym::SHIFT_L => self.shift != Hold::Off,
            keysym::SUPER_L => self.meta != Hold::Off,
            _ => false,
        }
    }

    /// A key went out with the held modifiers: returns the releases of
    /// those that were held for one key.
    pub fn after_key(&mut self) -> Vec<KeyEvent> {
        let mut events = Vec::new();
        for (slot, keysym) in self.slots() {
            if *slot == Hold::Once {
                *slot = Hold::Off;
                events.push((keysym, false));
            }
        }
        events
    }

    /// Releases all held modifiers (on disconnect).
    pub fn release_all(&mut self) -> Vec<KeyEvent> {
        let mut events = Vec::new();
        for (slot, keysym) in self.slots() {
            if std::mem::take(slot) != Hold::Off {
                events.push((keysym, false));
            }
        }
        events
    }
}

/// Events needed to type text (from IME composition) on the remote side.
pub fn type_text(text: &str) -> Vec<KeyEvent> {
    let mut events = Vec::with_capacity(text.len() * 2);
    for c in text.chars() {
        let keysym = match c {
            '\n' | '\r' => Some(0xFF0D),
            '\t' => Some(0xFF09),
            other => keysym::keysym_from_codepoint(other as u32),
        };
        if let Some(k) = keysym {
            events.push((k, true));
            events.push((k, false));
        }
    }
    events
}

/// `WheelEvent.deltaMode` of deltas in lines.
const DOM_DELTA_LINE: u32 = 1;
/// `WheelEvent.deltaMode` of deltas in pages.
const DOM_DELTA_PAGE: u32 = 2;

/// Turns wheel events into clicks of the scroll buttons, the only
/// scrolling a `mouse` instruction has. A mouse wheel turns in notches;
/// a trackpad, a high-resolution wheel or a finger moves in many small
/// events. Browsers report both alike, so the size of an event tells
/// them apart:
///
/// - An event of at least a line, a page or 53 px is a notch, or several
///   turned at once: it makes one click per notch, and at least one.
///   Chrome and Edge report a notch as 100 px on Windows and 120 px on
///   Linux, Firefox as 3 lines.
/// - Smaller events add up as a distance: one click per 53 px or 3 lines.
///
/// What smooth movement leaves over is dropped when a notch comes or the
/// direction changes, so it never makes a notch take two clicks.
#[derive(Default)]
pub struct WheelAccumulator {
    /// Smooth movement short of a click, in clicks.
    pending: f64,
}

impl WheelAccumulator {
    /// Smooth movement per click in pixels, and the smallest notch: the
    /// threshold of `Guacamole.Mouse`, about the three lines of text one
    /// click scrolls on most remote hosts.
    const STEP_PIXELS: f64 = 53.0;
    /// Pixels per notch to count the notches of one event by: between the
    /// 100 px of a notch in Chrome and Edge on Windows and the 120 px on
    /// Linux, so that a few notches at once count right on both, and one
    /// notch still counts once at 150 px (a page zoomed out to 67%, as
    /// Chrome divides by the page zoom).
    const NOTCH_PIXELS: f64 = 110.0;
    /// One notch at the usual system setting, and smooth movement per
    /// click.
    const NOTCH_LINES: f64 = 3.0;

    /// Takes a wheel event's `deltaY` and `deltaMode` and returns the
    /// clicks to send: negative = up, positive = down.
    pub fn push(&mut self, delta_y: f64, delta_mode: u32) -> i32 {
        if delta_y == 0.0 || !delta_y.is_finite() {
            return 0;
        }
        // The smallest notch, the size of a notch and the smooth movement
        // per click, in the unit of the event.
        let (smallest_notch, notch, step) = match delta_mode {
            DOM_DELTA_LINE => (1.0, Self::NOTCH_LINES, Self::NOTCH_LINES),
            DOM_DELTA_PAGE => (1.0, 1.0, 1.0),
            _ => (Self::STEP_PIXELS, Self::NOTCH_PIXELS, Self::STEP_PIXELS),
        };
        if delta_y.abs() >= smallest_notch {
            self.pending = 0.0;
            let notches = (delta_y.abs() / notch).round().max(1.0);
            return notches.copysign(delta_y) as i32;
        }
        // Movement the other way reacts at once.
        if self.pending.signum() != delta_y.signum() {
            self.pending = 0.0;
        }
        self.pending += delta_y / step;
        let clicks = self.pending.trunc();
        self.pending -= clicks;
        clicks as i32
    }

    /// Discards any accumulated sub-step movement.
    pub fn reset(&mut self) {
        self.pending = 0.0;
    }

    /// Converts a wheel event delta on one axis into signed `WHEEL_DELTA`
    /// units ([`NOTCH`] = 120 per standard notch, clamped to
    /// `[-MAX_UNITS, MAX_UNITS]`). Preserves sub-notch movement for smooth
    /// scrolling when the server supports `molcajete_protocol::wheel`.
    pub fn push_units(&mut self, delta: f64, delta_mode: u32) -> i32 {
        if delta == 0.0 || !delta.is_finite() {
            return 0;
        }
        if self.pending.signum() != delta.signum() {
            self.pending = 0.0;
        }
        let notch = f64::from(NOTCH);
        match delta_mode {
            DOM_DELTA_PAGE => {
                self.pending = 0.0;
                let notches = delta.abs().round().max(1.0);
                ((notches * notch).copysign(delta) as i32).clamp(-MAX_UNITS, MAX_UNITS)
            }
            DOM_DELTA_LINE => {
                if delta.fract() == 0.0 {
                    self.pending = 0.0;
                }
                self.pending += delta * (notch / Self::NOTCH_LINES);
                let units = (self.pending.trunc() as i32).clamp(-MAX_UNITS, MAX_UNITS);
                if units.abs() == MAX_UNITS {
                    self.pending = 0.0;
                } else {
                    self.pending -= f64::from(units);
                }
                units
            }
            _ => {
                if delta.abs() >= Self::STEP_PIXELS {
                    self.pending = 0.0;
                    let notches = (delta.abs() / Self::NOTCH_PIXELS).round().max(1.0);
                    ((notches * notch).copysign(delta) as i32).clamp(-MAX_UNITS, MAX_UNITS)
                } else {
                    self.pending += delta * (notch / Self::STEP_PIXELS);
                    let units = (self.pending.trunc() as i32).clamp(-MAX_UNITS, MAX_UNITS);
                    self.pending -= f64::from(units);
                    units
                }
            }
        }
    }
}

/// Converts DOM `PointerEvent.buttons` to a Guacamole button mask.
pub fn buttons_from_dom(buttons: u16) -> MouseButtons {
    let mut mask = MouseButtons::default();
    mask.set(MouseButtons::LEFT, buttons & 1 != 0);
    mask.set(MouseButtons::RIGHT, buttons & 2 != 0);
    mask.set(MouseButtons::MIDDLE, buttons & 4 != 0);
    mask.set(MouseButtons::BACK, buttons & 8 != 0);
    mask.set(MouseButtons::FORWARD, buttons & 16 != 0);
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_uses_pressed_keysym() {
        let mut kb = Keyboard::default();
        assert_eq!(
            kb.key_down("Shift", "ShiftLeft", 1, false, false, None),
            Some(vec![(keysym::SHIFT_L, true)])
        );
        assert_eq!(
            kb.key_down("A", "KeyA", 0, false, false, None),
            Some(vec![('A' as u32, true)])
        );
        assert_eq!(
            kb.key_up("Shift", "ShiftLeft", 1, false, None),
            vec![(keysym::SHIFT_L, false)]
        );
        // Shift is up now, but the release must still be "A".
        assert_eq!(
            kb.key_up("a", "KeyA", 0, false, None),
            vec![('A' as u32, false)]
        );
        assert!(!kb.any_pressed());
    }

    const CTRL: Option<Modifiers> = Some(Modifiers(Modifiers::CTRL));
    const NONE: Option<Modifiers> = Some(Modifiers(0));

    #[test]
    fn stray_modifier_release_is_undone_by_the_next_key() {
        // The keys of a recorded iPad session: Ctrl went up while held.
        let mut kb = Keyboard::default();
        assert_eq!(
            kb.key_down("Control", "ControlLeft", 1, false, false, CTRL),
            Some(vec![(keysym::CONTROL_L, true)])
        );
        assert_eq!(
            kb.key_down("d", "KeyD", 0, false, false, CTRL),
            Some(vec![('d' as u32, true)])
        );
        assert_eq!(
            kb.key_up("d", "KeyD", 0, false, CTRL),
            vec![('d' as u32, false)]
        );
        assert_eq!(
            kb.key_up("Control", "ControlLeft", 1, false, NONE),
            vec![(keysym::CONTROL_L, false)]
        );
        // The next key still reports Ctrl, so Ctrl goes down again first.
        assert_eq!(
            kb.key_down("d", "KeyD", 0, false, false, CTRL),
            Some(vec![(keysym::CONTROL_L, true), ('d' as u32, true)])
        );
        assert_eq!(
            kb.key_up("d", "KeyD", 0, false, CTRL),
            vec![('d' as u32, false)]
        );
        // The real release lets it go.
        assert_eq!(
            kb.key_up("Control", "ControlLeft", 1, false, NONE),
            vec![(keysym::CONTROL_L, false)]
        );
        assert!(!kb.any_pressed());
    }

    #[test]
    fn lost_modifier_release_is_made_up_by_the_next_key() {
        let mut kb = Keyboard::default();
        kb.key_down("Control", "ControlRight", 2, false, false, CTRL);
        kb.key_down(
            "Shift",
            "ShiftLeft",
            1,
            false,
            false,
            Some(Modifiers(Modifiers::CTRL | Modifiers::SHIFT)),
        );
        // Neither `keyup` came (the page lost focus meanwhile, say).
        assert_eq!(
            kb.key_down("a", "KeyA", 0, false, false, NONE),
            Some(vec![
                (keysym::CONTROL_R, false),
                (keysym::SHIFT_L, false),
                ('a' as u32, true)
            ])
        );
        assert_eq!(
            kb.key_up("a", "KeyA", 0, false, NONE),
            vec![('a' as u32, false)]
        );
        assert!(!kb.any_pressed());
    }

    #[test]
    fn a_modifier_key_is_not_synced_against_its_own_flag() {
        let mut kb = Keyboard::default();
        // `keydown` of Shift reports Shift, its `keyup` does not.
        let shift = Some(Modifiers(Modifiers::SHIFT));
        assert_eq!(
            kb.key_down("Shift", "ShiftLeft", 1, false, false, shift),
            Some(vec![(keysym::SHIFT_L, true)])
        );
        assert_eq!(
            kb.key_up("Shift", "ShiftLeft", 1, false, NONE),
            vec![(keysym::SHIFT_L, false)]
        );
        // A Meta press reported only by the flags is pressed once.
        let meta = Some(Modifiers(Modifiers::META));
        assert_eq!(
            kb.key_down("c", "KeyC", 0, false, false, meta),
            Some(vec![(keysym::SUPER_L, true), ('c' as u32, true)])
        );
        assert_eq!(
            kb.key_up("c", "KeyC", 0, false, meta),
            vec![('c' as u32, false)]
        );
        assert_eq!(
            kb.key_up("Meta", "MetaLeft", 1, false, NONE),
            vec![(keysym::SUPER_L, false)]
        );
        assert!(!kb.any_pressed());
    }

    #[test]
    fn alt_graph_lets_go_of_the_windows_ctrl() {
        // Windows reports AltGr as Ctrl and Alt down, after a ControlLeft
        // press whose Ctrl is let go as AltGr goes down.
        let mut kb = Keyboard::default();
        let alt_gr = Some(Modifiers(
            Modifiers::CTRL | Modifiers::ALT | Modifiers::ALT_GRAPH,
        ));
        kb.key_down("Control", "ControlLeft", 1, false, false, alt_gr);
        assert_eq!(
            kb.key_down("AltGraph", "AltRight", 2, false, false, alt_gr),
            Some(vec![(keysym::CONTROL_L, false), (keysym::ALT_GRAPH, true)])
        );
        assert_eq!(
            kb.key_down("@", "KeyQ", 0, false, false, alt_gr),
            Some(vec![('@' as u32, true)])
        );
    }

    const ALT_GR: Option<Modifiers> = Some(Modifiers(Modifiers::ALT_GRAPH));

    /// Types `~`, `@` and `€` with AltGr on a German keyboard, the event
    /// flags being `flags`, and checks that each goes out on its own.
    fn type_with_alt_graph(kb: &mut Keyboard, flags: Option<Modifiers>) {
        for (key, code, keysym) in [
            ("~", "BracketRight", 0x7E),
            ("@", "KeyQ", 0x40),
            ("€", "KeyE", 0x0100_20AC),
        ] {
            assert_eq!(
                kb.key_down(key, code, 0, false, false, flags),
                Some(vec![(keysym, true)]),
                "{key}"
            );
            assert_eq!(
                kb.key_up(key, code, 0, false, flags),
                vec![(keysym, false)],
                "{key}"
            );
        }
    }

    #[test]
    fn windows_alt_graph_types_without_ctrl() {
        // The keys typed with AltGr report Ctrl and Alt, with AltGraph or
        // (CDP-driven events) without it. ControlLeft goes up first, while
        // AltRight still reports Alt.
        for flags in [
            Modifiers::CTRL | Modifiers::ALT | Modifiers::ALT_GRAPH,
            Modifiers::CTRL | Modifiers::ALT,
        ] {
            let alt_gr = Some(Modifiers(flags));
            let mut kb = Keyboard::default();
            assert_eq!(
                kb.key_down("Control", "ControlLeft", 1, false, false, CTRL),
                Some(vec![(keysym::CONTROL_L, true)])
            );
            assert_eq!(
                kb.key_down("AltGraph", "AltRight", 2, false, false, alt_gr),
                Some(vec![(keysym::CONTROL_L, false), (keysym::ALT_GRAPH, true)]),
                "{flags:#b}"
            );
            type_with_alt_graph(&mut kb, alt_gr);
            let alt = Some(Modifiers(Modifiers::ALT));
            assert_eq!(kb.key_up("Control", "ControlLeft", 1, false, alt), vec![]);
            assert_eq!(
                kb.key_up("AltGraph", "AltRight", 2, false, NONE),
                vec![(keysym::ALT_GRAPH, false)]
            );
            assert!(!kb.any_pressed());
            // ControlLeft is Ctrl again.
            assert_eq!(
                kb.key_down("Control", "ControlLeft", 1, false, false, CTRL),
                Some(vec![(keysym::CONTROL_L, true)])
            );
            assert_eq!(
                kb.key_up("Control", "ControlLeft", 1, false, NONE),
                vec![(keysym::CONTROL_L, false)]
            );
        }
    }

    #[test]
    fn windows_alt_graph_held_down_repeats_its_ctrl() {
        // Chrome reports AltGraph without Ctrl and Alt while AltGr is held,
        // and repeats ControlLeft (GUACAMOLE-2167). AltRight goes up first,
        // while ControlLeft still reports Ctrl.
        let mut kb = Keyboard::default();
        kb.key_down("Control", "ControlLeft", 1, false, false, CTRL);
        assert_eq!(
            kb.key_down("AltGraph", "AltRight", 2, false, false, ALT_GR),
            Some(vec![(keysym::CONTROL_L, false), (keysym::ALT_GRAPH, true)])
        );
        for _ in 0..2 {
            assert_eq!(
                kb.key_down("Control", "ControlLeft", 1, false, false, ALT_GR),
                Some(vec![])
            );
            assert_eq!(
                kb.key_down("AltGraph", "AltRight", 2, false, false, ALT_GR),
                Some(vec![(keysym::ALT_GRAPH, true)])
            );
        }
        type_with_alt_graph(&mut kb, ALT_GR);
        assert_eq!(
            kb.key_up("AltGraph", "AltRight", 2, false, CTRL),
            vec![(keysym::ALT_GRAPH, false)]
        );
        assert_eq!(kb.key_up("Control", "ControlLeft", 1, false, NONE), vec![]);
        assert!(!kb.any_pressed());
    }

    #[test]
    fn a_lost_release_of_the_windows_ctrl_is_forgotten() {
        let mut kb = Keyboard::default();
        kb.key_down("Control", "ControlLeft", 1, false, false, CTRL);
        kb.key_down("AltGraph", "AltRight", 2, false, false, ALT_GR);
        kb.key_up("AltGraph", "AltRight", 2, false, NONE);
        // No `keyup` came for ControlLeft: this is a Ctrl of its own.
        assert_eq!(
            kb.key_down("Control", "ControlLeft", 1, false, false, CTRL),
            Some(vec![(keysym::CONTROL_L, true)])
        );
        kb.key_up("Control", "ControlLeft", 1, false, NONE);
        // The page lost focus with AltGr down.
        kb.key_down("Control", "ControlLeft", 1, false, false, CTRL);
        kb.key_down("AltGraph", "AltRight", 2, false, false, ALT_GR);
        assert_eq!(kb.release_all(), vec![(keysym::ALT_GRAPH, false)]);
        assert_eq!(
            kb.key_down("Control", "ControlLeft", 1, false, false, CTRL),
            Some(vec![(keysym::CONTROL_L, true)])
        );
    }

    #[test]
    fn alt_graph_keeps_other_ctrl_presses() {
        // AltGr on Linux comes without ControlLeft.
        let mut kb = Keyboard::default();
        assert_eq!(
            kb.key_down("AltGraph", "AltRight", 2, false, false, ALT_GR),
            Some(vec![(keysym::ALT_GRAPH, true)])
        );
        type_with_alt_graph(&mut kb, ALT_GR);
        kb.key_up("AltGraph", "AltRight", 2, false, NONE);
        // A right Ctrl held with AltGr is the user's own.
        kb.key_down("Control", "ControlRight", 2, false, false, CTRL);
        let ctrl_alt_gr = Some(Modifiers(Modifiers::CTRL | Modifiers::ALT_GRAPH));
        assert_eq!(
            kb.key_down("AltGraph", "AltRight", 2, false, false, ctrl_alt_gr),
            Some(vec![(keysym::ALT_GRAPH, true)])
        );
        assert!(kb.is_down(&[keysym::CONTROL_R]));
    }

    #[test]
    fn caps_lock_toggle_syncs_modifiers_too() {
        let mut kb = remote(true);
        kb.key_down("Control", "ControlLeft", 1, false, false, CTRL);
        assert_eq!(
            kb.key_down("CapsLock", "CapsLock", 0, false, false, NONE),
            Some(vec![
                (keysym::CONTROL_L, false),
                (keysym::HANGUL, true),
                (keysym::HANGUL, false)
            ])
        );
    }

    #[test]
    fn held_modifier_is_released_after_one_key() {
        let mut held = HeldModifiers::default();
        assert_eq!(
            held.set("ctrl", Hold::Once),
            Some(vec![(keysym::CONTROL_L, true)])
        );
        assert!(held.is_held(keysym::CONTROL_L));
        assert_eq!(held.after_key(), vec![(keysym::CONTROL_L, false)]);
        assert_eq!(held.ctrl(), Hold::Off);
        // Nothing is held any more, so the next key releases nothing.
        assert_eq!(held.after_key(), Vec::new());
    }

    #[test]
    fn locked_modifier_stays_until_turned_off() {
        let mut held = HeldModifiers::default();
        assert_eq!(
            held.set("alt", Hold::Once),
            Some(vec![(keysym::ALT_L, true)])
        );
        // Locking a modifier that is already down sends nothing.
        assert_eq!(held.set("alt", Hold::Locked), Some(Vec::new()));
        assert_eq!(held.after_key(), Vec::new());
        assert_eq!(held.alt(), Hold::Locked);
        assert_eq!(
            held.set("alt", Hold::Off),
            Some(vec![(keysym::ALT_L, false)])
        );
        assert_eq!(held.set("hyper", Hold::Once), None);
    }

    #[test]
    fn held_shift_and_meta_work_like_ctrl_and_alt() {
        let mut held = HeldModifiers::default();
        assert_eq!(
            held.set("meta", Hold::Once),
            Some(vec![(keysym::SUPER_L, true)])
        );
        assert_eq!(
            held.set("shift", Hold::Locked),
            Some(vec![(keysym::SHIFT_L, true)])
        );
        assert!(held.is_held(keysym::SUPER_L));
        assert!(held.is_held(keysym::SHIFT_L));
        assert_eq!(held.after_key(), vec![(keysym::SUPER_L, false)]);
        assert_eq!(held.meta(), Hold::Off);
        assert_eq!(held.shift(), Hold::Locked);
        assert_eq!(
            held.set("shift", Hold::Off),
            Some(vec![(keysym::SHIFT_L, false)])
        );
        assert!(!held.is_held(keysym::SHIFT_L));
    }

    #[test]
    fn held_modifiers_are_released_together() {
        let mut held = HeldModifiers::default();
        held.set("ctrl", Hold::Locked);
        held.set("alt", Hold::Once);
        held.set("shift", Hold::Once);
        held.set("meta", Hold::Locked);
        assert_eq!(
            held.release_all(),
            vec![
                (keysym::CONTROL_L, false),
                (keysym::ALT_L, false),
                (keysym::SHIFT_L, false),
                (keysym::SUPER_L, false),
            ]
        );
        assert_eq!(held.state(), (Hold::Off, Hold::Off, Hold::Off, Hold::Off));
        assert_eq!(Hold::parse("locked"), Some(Hold::Locked));
        assert_eq!(Hold::parse("held"), None);
        assert_eq!(Hold::Once.as_str(), "once");
    }

    #[test]
    fn tells_held_keys() {
        let mut kb = Keyboard::default();
        kb.key_down("Control", "ControlRight", 2, false, false, None);
        assert!(kb.is_down(&[keysym::CONTROL_L, keysym::CONTROL_R]));
        assert!(!kb.is_down(&[keysym::SHIFT_L, keysym::SHIFT_R]));
        kb.key_up("Control", "ControlRight", 2, false, None);
        assert!(!kb.is_down(&[keysym::CONTROL_L, keysym::CONTROL_R]));
    }

    #[test]
    fn composition_is_left_to_the_browser() {
        let mut kb = Keyboard::default();
        assert_eq!(kb.key_down("Process", "KeyG", 0, true, false, None), None);
        assert_eq!(kb.key_down("ㅎ", "KeyG", 0, true, false, None), None);
    }

    fn remote(caps_lock_toggles: bool) -> Keyboard {
        let mut kb = Keyboard::default();
        kb.set_composition(Composition::Remote { caps_lock_toggles });
        kb
    }

    #[test]
    fn remote_composition_sends_physical_keys() {
        let mut kb = remote(false);
        // A composing IME reports "Process"; an inactive one the jamo.
        assert_eq!(
            kb.key_down("Process", "KeyG", 0, true, false, None),
            Some(vec![('g' as u32, true)])
        );
        assert_eq!(
            kb.key_up("Process", "KeyG", 0, false, None),
            vec![('g' as u32, false)]
        );
        assert_eq!(
            kb.key_down("ㅏ", "KeyK", 0, false, false, None),
            Some(vec![('k' as u32, true)])
        );
        assert_eq!(
            kb.key_up("ㅏ", "KeyK", 0, false, None),
            vec![('k' as u32, false)]
        );
        // Shift selects the double consonants on the remote side.
        kb.key_down("Shift", "ShiftLeft", 1, false, false, None);
        assert_eq!(
            kb.key_down("ㅃ", "KeyQ", 0, false, false, None),
            Some(vec![('Q' as u32, true)])
        );
        kb.key_up("ㅃ", "KeyQ", 0, false, None);
        kb.key_up("Shift", "ShiftLeft", 1, false, None);
        // Editing keys claimed by the IME are forwarded too.
        assert_eq!(
            kb.key_down("Process", "Backspace", 0, true, false, None),
            Some(vec![(0xFF08, true)])
        );
        // Latin text and named keys are unchanged.
        assert_eq!(
            kb.key_down("é", "KeyE", 0, false, false, None),
            Some(vec![(0xE9, true)])
        );
        assert_eq!(
            kb.key_down("HangulMode", "Lang1", 0, false, false, None),
            Some(vec![(keysym::HANGUL, true)])
        );
        // Dead keys still compose locally.
        assert_eq!(kb.key_down("Dead", "Quote", 0, false, false, None), None);
    }

    #[test]
    fn caps_lock_toggles_the_remote_input_mode() {
        let toggle = tap(keysym::HANGUL);
        let caps = tap(keysym::CAPS_LOCK);

        // Press and release both reported: one toggle.
        let mut kb = remote(true);
        assert_eq!(
            kb.key_down("CapsLock", "CapsLock", 0, false, false, None),
            Some(toggle.clone())
        );
        assert_eq!(
            kb.key_down("CapsLock", "CapsLock", 0, false, false, None),
            Some(vec![])
        );
        assert_eq!(kb.key_up("CapsLock", "CapsLock", 0, false, None), vec![]);
        // Only the release reported.
        assert_eq!(kb.key_up("CapsLock", "CapsLock", 0, false, None), toggle);
        // A press that locks capitals is Caps Lock, and so is its unlock.
        assert_eq!(
            kb.key_down("CapsLock", "CapsLock", 0, false, true, None),
            Some(caps.clone())
        );
        assert_eq!(kb.key_up("CapsLock", "CapsLock", 0, false, None), caps);
        assert!(!kb.any_pressed());

        // Capitals already locked when the session started.
        let mut kb = remote(true);
        kb.key_down("A", "KeyA", 0, false, true, None);
        kb.key_up("A", "KeyA", 0, true, None);
        assert_eq!(kb.key_up("CapsLock", "CapsLock", 0, false, None), caps);

        // Without the option, and when composing locally, it stays Caps Lock.
        for mut kb in [remote(false), Keyboard::default()] {
            assert_eq!(
                kb.key_down("CapsLock", "CapsLock", 0, false, true, None),
                Some(vec![(keysym::CAPS_LOCK, true)])
            );
        }
    }

    #[test]
    fn typing_text_presses_and_releases() {
        assert_eq!(
            type_text("한a"),
            vec![
                (0x0100_D55C, true),
                (0x0100_D55C, false),
                (0x61, true),
                (0x61, false)
            ]
        );
    }

    /// The clicks each event (`deltaY`, `deltaMode`) makes.
    fn wheel(w: &mut WheelAccumulator, events: &[(f64, u32)]) -> Vec<i32> {
        events
            .iter()
            .map(|&(delta, mode)| w.push(delta, mode))
            .collect()
    }

    const PIXELS: u32 = 0;
    const LINES: u32 = DOM_DELTA_LINE;
    const PAGES: u32 = DOM_DELTA_PAGE;

    #[test]
    fn a_notch_in_pixels_is_one_click() {
        // Chrome and Edge: 100 px a notch on Windows, 120 px on Linux. What
        // a notch has beyond one click is not carried over to the next.
        let mut w = WheelAccumulator::default();
        assert_eq!(wheel(&mut w, &[(100.0, PIXELS); 3]), [1, 1, 1]);
        assert_eq!(wheel(&mut w, &[(120.0, PIXELS); 3]), [1, 1, 1]);
        assert_eq!(
            wheel(&mut w, &[(-100.0, PIXELS), (-120.0, PIXELS)]),
            [-1, -1]
        );
        assert_eq!(WheelAccumulator::default().push(120.0, PIXELS), 1);
        // Chrome divides by the page zoom: 175%, 150% and 67%.
        let notches = [(57.1, PIXELS), (66.7, PIXELS), (150.0, PIXELS)];
        assert_eq!(wheel(&mut w, &notches), [1, 1, 1]);
    }

    #[test]
    fn a_notch_in_lines_is_one_click() {
        // Firefox: 3 lines a notch, or 1 with the system set to one line.
        let mut w = WheelAccumulator::default();
        assert_eq!(wheel(&mut w, &[(1.0, LINES); 3]), [1, 1, 1]);
        assert_eq!(wheel(&mut w, &[(3.0, LINES); 3]), [1, 1, 1]);
        assert_eq!(wheel(&mut w, &[(-1.0, LINES), (-3.0, LINES)]), [-1, -1]);
    }

    #[test]
    fn a_notch_in_pages_is_one_click() {
        // Windows set to scroll one screen at a time.
        let mut w = WheelAccumulator::default();
        let notches = [(1.0, PAGES), (1.0, PAGES), (-1.0, PAGES)];
        assert_eq!(wheel(&mut w, &notches), [1, 1, -1]);
    }

    #[test]
    fn notches_turned_at_once_click_once_each() {
        let mut w = WheelAccumulator::default();
        let windows = [(200.0, PIXELS), (300.0, PIXELS), (-400.0, PIXELS)];
        assert_eq!(wheel(&mut w, &windows), [2, 3, -4]);
        let linux = [(240.0, PIXELS), (360.0, PIXELS), (-480.0, PIXELS)];
        assert_eq!(wheel(&mut w, &linux), [2, 3, -4]);
        let others = [(-6.0, LINES), (9.0, LINES), (-2.0, PAGES)];
        assert_eq!(wheel(&mut w, &others), [-2, 3, -2]);
    }

    #[test]
    fn smooth_movement_adds_up() {
        // A trackpad: 4 events of 15 px are a click (53 px), 7 px left over.
        let mut w = WheelAccumulator::default();
        assert_eq!(wheel(&mut w, &[(15.0, PIXELS); 4]), [0, 0, 0, 1]);
        // 13 events of 4 px are 52 px: no click until the 14th.
        let mut w = WheelAccumulator::default();
        assert_eq!(wheel(&mut w, &[(4.0, PIXELS); 13]), [0; 13]);
        assert_eq!(w.push(4.0, PIXELS), 1);
        // A high-resolution wheel in Firefox: eighths of a notch of 3 lines.
        let mut w = WheelAccumulator::default();
        let eighths = wheel(&mut w, &[(0.375, LINES); 8]);
        assert_eq!(eighths, [0, 0, 0, 0, 0, 0, 0, 1]);
    }

    #[test]
    fn a_notch_drops_what_smooth_movement_left_over() {
        let mut w = WheelAccumulator::default();
        let events = [(50.0, PIXELS), (100.0, PIXELS), (50.0, PIXELS)];
        assert_eq!(wheel(&mut w, &events), [0, 1, 0]);
    }

    #[test]
    fn movement_the_other_way_reacts_at_once() {
        let mut w = WheelAccumulator::default();
        let events = [(50.0, PIXELS), (-50.0, PIXELS), (-10.0, PIXELS)];
        assert_eq!(wheel(&mut w, &events), [0, 0, -1]);
    }

    #[test]
    fn events_without_vertical_movement_change_nothing() {
        // Scrolling sideways reports a `deltaY` of 0.
        let mut w = WheelAccumulator::default();
        let events = [(-50.0, PIXELS), (0.0, PIXELS), (f64::NAN, PIXELS)];
        assert_eq!(wheel(&mut w, &events), [0, 0, 0]);
        assert_eq!(w.push(-10.0, PIXELS), -1);
    }

    fn wheel_units(w: &mut WheelAccumulator, events: &[(f64, u32)]) -> Vec<i32> {
        events.iter().map(|&(d, m)| w.push_units(d, m)).collect()
    }

    #[test]
    fn push_units_maps_discrete_notches_and_pages() {
        let mut w = WheelAccumulator::default();
        assert_eq!(
            wheel_units(
                &mut w,
                &[
                    (100.0, PIXELS),
                    (120.0, PIXELS),
                    (150.0, PIXELS),
                    (200.0, PIXELS),
                    (300.0, PIXELS),
                    (-120.0, PIXELS),
                ]
            ),
            [120, 120, 120, 240, 360, -120]
        );
        assert_eq!(
            wheel_units(&mut w, &[(1.0, PAGES), (-1.0, PAGES), (2.0, PAGES)]),
            [120, -120, 240]
        );
    }

    #[test]
    fn push_units_preserves_smooth_deltas_and_lines() {
        let mut w = WheelAccumulator::default();
        assert_eq!(w.push_units(4.0, PIXELS), 9);

        let mut w = WheelAccumulator::default();
        assert_eq!(wheel_units(&mut w, &[(15.0, PIXELS); 4]), [33, 34, 34, 34]);

        // Sub-unit pixel deltas accumulate until they reach 1 unit.
        let mut w = WheelAccumulator::default();
        assert_eq!(wheel_units(&mut w, &[(0.3, PIXELS), (0.3, PIXELS)]), [0, 1]);

        // Line mode converts 3 lines to 120 units (40 per line).
        let mut w = WheelAccumulator::default();
        assert_eq!(
            wheel_units(&mut w, &[(1.0, LINES), (3.0, LINES), (-1.0, LINES)]),
            [40, 120, -40]
        );
        // Firefox high-resolution line fractions (eighths of a 3-line notch).
        let mut w = WheelAccumulator::default();
        assert_eq!(wheel_units(&mut w, &[(0.375, LINES); 8]), [15; 8]);
    }

    #[test]
    fn push_units_drops_remainder_on_notch_reversal_and_clamps() {
        let mut w = WheelAccumulator::default();
        // A discrete notch clears any prior smooth remainder.
        assert_eq!(
            wheel_units(&mut w, &[(0.3, PIXELS), (100.0, PIXELS), (0.3, PIXELS)]),
            [0, 120, 0]
        );
        // Reversing direction clears the previous remainder immediately.
        let mut w = WheelAccumulator::default();
        assert_eq!(
            wheel_units(&mut w, &[(0.3, PIXELS), (-0.3, PIXELS), (-0.3, PIXELS)]),
            [0, 0, -1]
        );
        // Zero and non-finite inputs leave pending state untouched.
        let mut w = WheelAccumulator::default();
        assert_eq!(
            wheel_units(
                &mut w,
                &[
                    (0.3, PIXELS),
                    (0.0, PIXELS),
                    (f64::NAN, PIXELS),
                    (0.3, PIXELS)
                ]
            ),
            [0, 0, 0, 1]
        );
        // Large deltas clamp to MAX_UNITS.
        assert_eq!(w.push_units(5000.0, PIXELS), MAX_UNITS);
        assert_eq!(w.push_units(-5000.0, PIXELS), -MAX_UNITS);
        assert_eq!(w.push_units(50.0, LINES), MAX_UNITS);
        assert_eq!(w.push_units(-50.0, PAGES), -MAX_UNITS);
    }

    #[test]
    fn dom_buttons() {
        assert_eq!(buttons_from_dom(1).0, MouseButtons::LEFT);
        assert_eq!(buttons_from_dom(2).0, MouseButtons::RIGHT);
        assert_eq!(buttons_from_dom(4).0, MouseButtons::MIDDLE);
    }
}
