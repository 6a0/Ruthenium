//! `--input`: keys and mouse buttons pressed in the window as if by hand, once the world
//! shows with no screen over it (without `--join`, once the menus show), through the
//! same path as the window's own events
//! (development: checks of the key bindings in the running game). The window losing
//! focus meanwhile neither lets go of keys nor pauses.
//!
//! Steps are separated by spaces: `<key name><+|->@<ms>` presses (+) or lets go of (-)
//! a key or button by its name as `options.txt` has it (`key.keyboard.i+@500`,
//! `key.mouse.5-@50`), `hold=<key|mod>@<ms>` and `up=<key|mod>@<ms>` hold and release
//! modifier or key names (`hold=ctrl@0`, `up=ctrl@50`), chord steps like `ctrl+a@50`,
//! `ctrl+f@50`, `ctrl+shift+z@50`, `shift+tab@50` (or with trailing `+`/`-` for explicit
//! down/up) carry modifier flags directly, `shot@<ms>` takes the `--screenshot` then,
//! `type=<text>@<ms>` types text (`_` for a space, `%XX` for any byte),
//! `move=<x>,<y>@<ms>` moves the pointer there (window coordinates; the left button
//! presses where it is), `size=<w>x<h>@<ms>` asks for the window to be that large (as a
//! resize by hand), `wheel=<notches>@<ms>` turns the wheel (up if above 0); each waits so many milliseconds after the step before it.

use std::time::{Duration, Instant};

use ruthenium_sim::keybinds::{Key, Parsed};

const SCANCODE_LEFT_CTRL: u32 = 224;
const SCANCODE_LEFT_SHIFT: u32 = 225;
const SCANCODE_LEFT_ALT: u32 = 226;
const SCANCODE_LEFT_GUI: u32 = 227;
const SCANCODE_RIGHT_CTRL: u32 = 228;
const SCANCODE_RIGHT_SHIFT: u32 = 229;
const SCANCODE_RIGHT_ALT: u32 = 230;
const SCANCODE_RIGHT_GUI: u32 = 231;

/// Modifier flags explicitly attached to a scripted key or mouse step (chord syntax).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Modifiers {
    pub const NONE: Modifiers = Modifiers {
        shift: false,
        ctrl: false,
        alt: false,
    };
}

/// Tracks which modifier keys a running [`InputScript`] currently holds down so every
/// subsequent key and click carries accurate `shift`, `shortcut`, and `alt` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScriptModifiers {
    left_shift: bool,
    right_shift: bool,
    left_ctrl: bool,
    right_ctrl: bool,
    left_alt: bool,
    right_alt: bool,
    left_gui: bool,
    right_gui: bool,
}

impl ScriptModifiers {
    pub fn shift(&self) -> bool {
        self.left_shift || self.right_shift
    }

    pub fn ctrl(&self) -> bool {
        self.left_ctrl || self.right_ctrl
    }

    #[cfg(test)]
    pub fn alt(&self) -> bool {
        self.left_alt || self.right_alt
    }

    /// Whether the shortcut modifier is held (Control anywhere, or Command/Super on macOS).
    pub fn shortcut(&self) -> bool {
        self.ctrl() || (cfg!(target_os = "macos") && (self.left_gui || self.right_gui))
    }

    /// Updates held modifier state for `scancode` (`down`) and returns `(shift, shortcut)`
    /// for [`crate::menu::Menu::key`], combining held modifiers with explicit chord `mods`.
    pub fn key(&mut self, scancode: u32, down: bool, mods: Modifiers) -> (bool, bool) {
        match scancode {
            SCANCODE_LEFT_CTRL => self.left_ctrl = down,
            SCANCODE_LEFT_SHIFT => self.left_shift = down,
            SCANCODE_LEFT_ALT => self.left_alt = down,
            SCANCODE_LEFT_GUI => self.left_gui = down,
            SCANCODE_RIGHT_CTRL => self.right_ctrl = down,
            SCANCODE_RIGHT_SHIFT => self.right_shift = down,
            SCANCODE_RIGHT_ALT => self.right_alt = down,
            SCANCODE_RIGHT_GUI => self.right_gui = down,
            _ => {}
        }
        (self.shift() || mods.shift, self.shortcut() || mods.ctrl)
    }

    /// The `shift` flag for a scripted mouse click.
    pub fn click_shift(&self, mods: Modifiers) -> bool {
        self.shift() || mods.shift
    }
}

/// One step.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// A key (SDL scancode) down or up, with any explicit chord modifiers.
    Key {
        scancode: u32,
        down: bool,
        mods: Modifiers,
    },
    /// A mouse button (SDL's numbering) down or up, with any explicit chord modifiers.
    Button {
        button: u8,
        down: bool,
        mods: Modifiers,
    },
    /// The screenshot.
    Shot,
    /// Typed text.
    Text(String),
    /// The pointer moves to a place in the window.
    Move(f32, f32),
    /// The window is asked to be this large (points), as when it is resized by hand.
    Size(u32, u32),
    /// The wheel turns by so many notches, up if above 0.
    Wheel(f32),
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct InputScript {
    steps: Vec<(Duration, Step)>,
    next: usize,
    /// When the last step was taken (or the world showed).
    last: Option<Instant>,
}

/// Parses a modifier alias (`ctrl`, `shift`, `alt`, `cmd`, ...) to its left SDL scancode.
fn modifier_scancode(name: &str) -> Option<u32> {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(SCANCODE_LEFT_CTRL),
        "shift" => Some(SCANCODE_LEFT_SHIFT),
        "alt" | "option" => Some(SCANCODE_LEFT_ALT),
        "cmd" | "super" | "win" | "meta" => Some(SCANCODE_LEFT_GUI),
        _ => None,
    }
}

/// Peels one or more `<mod>+` prefixes (`ctrl+`, `shift+`, `alt+`, `cmd+`, ...), returning
/// the collected modifiers and the remaining key token.
fn strip_chord_modifiers(mut s: &str) -> Option<(Modifiers, &str)> {
    let mut mods = Modifiers::NONE;
    let mut any = false;
    while let Some((head, tail)) = s.split_once('+') {
        match head.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "cmd" | "super" | "win" | "meta" => mods.ctrl = true,
            "shift" => mods.shift = true,
            "alt" | "option" => mods.alt = true,
            _ => break,
        }
        any = true;
        s = tail;
    }
    (any && !s.is_empty()).then_some((mods, s))
}

/// Parses a key name for a chord or `hold=`/`up=` step: modifier alias, full `options.txt`
/// key name (`key.keyboard.a`, `key.mouse.left`), or short keyboard name (`a`, `tab`, `f10`).
fn parse_key_target(s: &str, allow_short: bool) -> Option<Key> {
    if allow_short && let Some(code) = modifier_scancode(s) {
        return Some(Key::Keyboard(code as i32));
    }
    match Key::parse(s) {
        Parsed::Key(Key::Keyboard(v)) if v > 0 => return Some(Key::Keyboard(v)),
        Parsed::Key(Key::Mouse(v)) => return Some(Key::Mouse(v)),
        _ => {}
    }
    if allow_short {
        let lower = s.to_ascii_lowercase();
        let full = format!("key.keyboard.{lower}");
        if let Parsed::Key(Key::Keyboard(v)) = Key::parse(&full)
            && v > 0
        {
            return Some(Key::Keyboard(v));
        }
    }
    None
}

fn step_of_key(key: Key, down: bool, mods: Modifiers) -> Option<Step> {
    match key {
        Key::Keyboard(v) if v > 0 => Some(Step::Key {
            scancode: u32::try_from(v).ok()?,
            down,
            mods,
        }),
        Key::Mouse(v) => Some(Step::Button {
            button: u8::try_from(v).ok()?,
            down,
            mods,
        }),
        _ => None,
    }
}

impl InputScript {
    pub fn parse(text: &str) -> Result<InputScript, String> {
        let mut steps = Vec::new();
        for s in text.split_whitespace() {
            let bad = || format!("--input: can't read the step {s:?}");
            let (what, ms) = s.rsplit_once('@').ok_or_else(bad)?;
            let wait = Duration::from_millis(ms.parse().map_err(|_| bad())?);
            if what == "shot" {
                steps.push((wait, Step::Shot));
            } else if let Some(text) = what.strip_prefix("type=") {
                steps.push((wait, Step::Text(typed(text).ok_or_else(bad)?)));
            } else if let Some(at) = what.strip_prefix("move=") {
                let (x, y) = at.split_once(',').ok_or_else(bad)?;
                steps.push((
                    wait,
                    Step::Move(x.parse().map_err(|_| bad())?, y.parse().map_err(|_| bad())?),
                ));
            } else if let Some(size) = what.strip_prefix("size=") {
                let (w, h) = size.split_once('x').ok_or_else(bad)?;
                steps.push((
                    wait,
                    Step::Size(w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?),
                ));
            } else if let Some(notches) = what.strip_prefix("wheel=") {
                steps.push((wait, Step::Wheel(notches.parse().map_err(|_| bad())?)));
            } else if let Some(target) = what.strip_prefix("hold=") {
                let key = parse_key_target(target, true).ok_or_else(bad)?;
                steps.push((
                    wait,
                    step_of_key(key, true, Modifiers::NONE).ok_or_else(bad)?,
                ));
            } else if let Some(target) = what.strip_prefix("up=") {
                let key = parse_key_target(target, true).ok_or_else(bad)?;
                steps.push((
                    wait,
                    step_of_key(key, false, Modifiers::NONE).ok_or_else(bad)?,
                ));
            } else if let Some((mods, rest)) = strip_chord_modifiers(what) {
                let (key_str, edge) = if let Some(k) = rest.strip_suffix('+') {
                    (k, Some(true))
                } else if let Some(k) = rest.strip_suffix('-') {
                    (k, Some(false))
                } else {
                    (rest, None)
                };
                if key_str.is_empty() {
                    return Err(bad());
                }
                let key = parse_key_target(key_str, true).ok_or_else(bad)?;
                match edge {
                    Some(down) => steps.push((wait, step_of_key(key, down, mods).ok_or_else(bad)?)),
                    None => {
                        steps.push((wait, step_of_key(key, true, mods).ok_or_else(bad)?));
                        steps.push((
                            Duration::ZERO,
                            step_of_key(key, false, mods).ok_or_else(bad)?,
                        ));
                    }
                }
            } else {
                let down = match what.chars().last() {
                    Some('+') => true,
                    Some('-') => false,
                    _ => return Err(bad()),
                };
                let key = parse_key_target(&what[..what.len() - 1], false).ok_or_else(bad)?;
                steps.push((
                    wait,
                    step_of_key(key, down, Modifiers::NONE).ok_or_else(bad)?,
                ));
            }
        }
        Ok(InputScript {
            steps,
            next: 0,
            last: None,
        })
    }

    /// Whether the world has shown and the steps are under way.
    pub fn started(&self) -> bool {
        self.last.is_some()
    }

    /// The steps due at `now`; none until the world shows (`in_world`).
    pub fn due(&mut self, now: Instant, in_world: bool) -> Vec<Step> {
        let mut out = Vec::new();
        let Some(mut last) = self.last.or(in_world.then_some(now)) else {
            return out;
        };
        while let Some((wait, step)) = self.steps.get(self.next).cloned() {
            if now < last + wait {
                break;
            }
            last += wait;
            self.next += 1;
            out.push(step);
        }
        self.last = Some(last);
        out
    }
}

/// A `type=` step's text: `_` a space, `%XX` a byte, the rest as it is.
fn typed(s: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(s.len());
    let mut it = s.bytes();
    while let Some(b) = it.next() {
        match b {
            b'_' => bytes.push(b' '),
            b'%' => {
                let hex = [it.next()?, it.next()?];
                bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
            }
            b => bytes.push(b),
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(scancode: u32, down: bool, mods: Modifiers) -> Step {
        Step::Key {
            scancode,
            down,
            mods,
        }
    }

    fn btn(button: u8, down: bool, mods: Modifiers) -> Step {
        Step::Button { button, down, mods }
    }

    #[test]
    fn steps_wait_for_the_world_and_then_each_other() {
        let mut s =
            InputScript::parse("key.keyboard.i+@100 key.mouse.5+@0 key.keyboard.i-@50 shot@10")
                .unwrap();
        let t = Instant::now();
        assert_eq!(s.due(t + Duration::from_secs(9), false), []);
        assert_eq!(s.due(t, true), []);
        assert_eq!(
            s.due(t + Duration::from_millis(120), true),
            [
                key(12, true, Modifiers::NONE),
                btn(5, true, Modifiers::NONE)
            ]
        );
        assert_eq!(s.due(t + Duration::from_millis(140), true), []);
        assert_eq!(
            s.due(t + Duration::from_millis(200), true),
            [key(12, false, Modifiers::NONE), Step::Shot]
        );
        let mut t = InputScript::parse("type=/msg_@a_%C3%A9@0").unwrap();
        assert_eq!(
            t.due(Instant::now(), true),
            [Step::Text("/msg @a é".into())]
        );
        let mut r = InputScript::parse("size=1600x900@0").unwrap();
        assert_eq!(r.due(Instant::now(), true), [Step::Size(1600, 900)]);
        let mut r = InputScript::parse("wheel=-1@0").unwrap();
        assert_eq!(r.due(Instant::now(), true), [Step::Wheel(-1.0)]);
        assert!(InputScript::parse("wheel=up@5").is_err());
        assert!(InputScript::parse("size=1600@5").is_err());
        assert!(InputScript::parse("type=%Z@5").is_err());
        assert!(InputScript::parse("key.keyboard.i@5").is_err());
        assert!(InputScript::parse("w+@5").is_err());
        assert!(InputScript::parse("key.keyboard.unknown+@5").is_err());
        assert!(InputScript::parse("key.mouse.4+").is_err());
    }

    #[test]
    fn chords_and_hold_up_steps_parse_and_carry_modifiers() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            alt: false,
        };
        let shift = Modifiers {
            shift: true,
            ..Modifiers::NONE
        };
        let mut s = InputScript::parse(
            "ctrl+a@10 ctrl+f@0 ctrl+shift+z@20 shift+tab@0 ctrl+key.keyboard.a+@5 ctrl+key.keyboard.a-@5 shift+key.mouse.left+@0",
        )
        .unwrap();
        let t = Instant::now();
        assert_eq!(s.due(t, true), []);
        assert_eq!(
            s.due(t + Duration::from_millis(15), true),
            [
                key(4, true, ctrl),
                key(4, false, ctrl),
                key(9, true, ctrl),
                key(9, false, ctrl),
            ]
        );
        assert_eq!(
            s.due(t + Duration::from_millis(45), true),
            [
                key(29, true, ctrl_shift),
                key(29, false, ctrl_shift),
                key(43, true, shift),
                key(43, false, shift),
                key(4, true, ctrl),
                key(4, false, ctrl),
                btn(1, true, shift),
            ]
        );

        // hold= and up= accept modifier aliases and full key names.
        let mut h = InputScript::parse(
            "hold=ctrl@0 hold=shift@0 hold=alt@0 key.keyboard.z+@10 key.keyboard.z-@5 up=alt@0 up=shift@0 up=ctrl@0",
        )
        .unwrap();
        let t = Instant::now();
        let mut steps = h.due(t, true);
        steps.extend(h.due(t + Duration::from_millis(100), true));
        let mut state = ScriptModifiers::default();
        let mut flags = Vec::new();
        for step in steps {
            if let Step::Key {
                scancode,
                down,
                mods,
            } = step
            {
                let (sh, sc) = state.key(scancode, down, mods);
                flags.push((scancode, down, sh, sc, state.alt()));
            }
        }
        assert_eq!(
            flags,
            [
                (SCANCODE_LEFT_CTRL, true, false, true, false),
                (SCANCODE_LEFT_SHIFT, true, true, true, false),
                (SCANCODE_LEFT_ALT, true, true, true, true),
                (29, true, true, true, true),
                (29, false, true, true, true),
                (SCANCODE_LEFT_ALT, false, true, true, false),
                (SCANCODE_LEFT_SHIFT, false, false, true, false),
                (SCANCODE_LEFT_CTRL, false, false, false, false),
            ]
        );

        // Left and right modifier keys are tracked independently.
        let mut m = ScriptModifiers::default();
        assert_eq!(
            m.key(SCANCODE_LEFT_SHIFT, true, Modifiers::NONE),
            (true, false)
        );
        assert_eq!(
            m.key(SCANCODE_RIGHT_SHIFT, true, Modifiers::NONE),
            (true, false)
        );
        assert_eq!(
            m.key(SCANCODE_LEFT_SHIFT, false, Modifiers::NONE),
            (true, false)
        );
        assert_eq!(
            m.key(SCANCODE_RIGHT_SHIFT, false, Modifiers::NONE),
            (false, false)
        );

        // Invalid chord / hold / up steps fail cleanly.
        assert!(InputScript::parse("ctrl+@0").is_err());
        assert!(InputScript::parse("ctrl+unknown@0").is_err());
        assert!(InputScript::parse("ctrl+notakey@0").is_err());
        assert!(InputScript::parse("hold=notakey@0").is_err());
        assert!(InputScript::parse("up=@0").is_err());
    }
}
