//! The debug keys (`KeyboardHandler.keyPress` and `handleDebugKeys`): the debug
//! modifier held (F3) and another key pressed. Each binding of `handleDebugKeys` that
//! is here has an arm in [`DEBUG_KEYS`], in vanilla's order, with whether a press is a
//! debug action as the game stands ([`DebugState`]); a press can be several at once
//! (every binding on the key acts). A press that is one is the debug keys' alone: the
//! game's bindings on the key don't see it, and the first in a hold of the modifier takes
//! back what the modifier's own press did when it is the debug screen's key too
//! (vanilla's `usedDebugKeyAsModifier`: the screen toggles as F3 is let go, unless it
//! was used for a debug key).
//!
//! Holding the crash key with the modifier (F3 + C) for ten seconds crashes the game
//! (`debugCrashKeyTime`, `KeyboardHandler.tick`): a second in, the chat says so, then
//! counts down each second; while it is held, other debug keys do nothing.
//!
//! Adding a debug key: a [`DebugKey`], its arm in [`DEBUG_KEYS`] at its place in
//! `handleDebugKeys`, and its arm in `Menu::debug_key` (`menu/debug_keys.rs`).

use std::time::{Duration, Instant};

use ruthenium_sim::keybinds::{Action, Key, KeyBinds};

/// A debug key's action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DebugKey {
    #[default]
    AdvancedTooltips,
    ReloadResourcePacks,
    /// F3 + G.
    ShowChunkBorders,
    /// F3 + F4.
    SwitchGameMode,
    /// F3 + A: every section meshed again (`levelExtractor.allChanged`).
    ReloadChunks,
    /// F3 + B: entities' hitboxes shown or hidden.
    ShowHitboxes,
    /// F3 + D: the chat cleared.
    ClearChat,
    /// F3 + I: a command that makes again what the crosshair is on, copied.
    CopyRecreateCommand,
    /// F3 + N: spectator, and back.
    Spectate,
    /// F3 + P: Pause on Lost Focus flipped.
    FocusPause,
    /// F3 + S: the atlases written out as pictures.
    DumpDynamicTextures,
    /// F3 + L: ten seconds' profiling started, or stopped early.
    Profiling,
    /// F3 + C: a teleport to where the player is, copied.
    CopyLocation,
    /// F3 + V: the client's version in the chat.
    DumpVersion,
    /// F3 + F6: the screen that says what the debug screen shows, and back.
    DebugOptions,
    /// F3 + 2, 3 and 4: the debug screen's charts and the light map's picture.
    FpsCharts,
    NetworkCharts,
    Lightmap,
    /// F3 + Escape over the world: the game paused (`pauseGame(true)`; on a server the
    /// game can't really pause, so the Game Menu shows as for Escape alone).
    Pause,
}

/// What the game is in, for the keys that are debug actions only then.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DebugState {
    /// There is a player in a level (`minecraft.player != null`).
    pub player: bool,
    /// The server reduces the debug info (`isReducedDebugInfo`).
    pub reduced_debug_info: bool,
    /// The world shows with no screen over it (`handlesGlobalInput`).
    pub in_world: bool,
}

/// Always a debug action.
fn always(_: &DebugState) -> bool {
    true
}

/// A debug action with a player whose debug info is not reduced.
fn player_with_debug_info(s: &DebugState) -> bool {
    s.player && !s.reduced_debug_info
}

/// A debug action in a level with no screen over it (`level != null`,
/// `gui.screen() == null`).
fn level_without_screen(s: &DebugState) -> bool {
    s.player && s.in_world
}

/// Whether a press is a debug action in the state the game is in.
pub type Acts = fn(&DebugState) -> bool;

/// `handleDebugKeys`' arms in its order: the binding, its action, and whether it acts.
pub const DEBUG_KEYS: &[(Action, DebugKey, Acts)] = &[
    (Action::DebugReloadChunk, DebugKey::ReloadChunks, always),
    (
        Action::DebugShowHitboxes,
        DebugKey::ShowHitboxes,
        player_with_debug_info,
    ),
    (Action::DebugClearChat, DebugKey::ClearChat, always),
    (
        Action::DebugShowChunkBorders,
        DebugKey::ShowChunkBorders,
        player_with_debug_info,
    ),
    (
        Action::DebugShowAdvancedTooltips,
        DebugKey::AdvancedTooltips,
        always,
    ),
    // (A debug action whoever presses it: without a player, or with reduced debug info,
    // it copies nothing.)
    (
        Action::DebugCopyRecreateCommand,
        DebugKey::CopyRecreateCommand,
        always,
    ),
    (Action::DebugSpectate, DebugKey::Spectate, always),
    // (Over the switcher itself its F4 is the screen's: it picks the next.)
    (
        Action::DebugSwitchGameMode,
        DebugKey::SwitchGameMode,
        level_without_screen,
    ),
    (Action::DebugDebugOptions, DebugKey::DebugOptions, always),
    (Action::DebugFocusPause, DebugKey::FocusPause, always),
    (
        Action::DebugDumpDynamicTextures,
        DebugKey::DumpDynamicTextures,
        always,
    ),
    (
        Action::DebugReloadResourcePacks,
        DebugKey::ReloadResourcePacks,
        always,
    ),
    (Action::DebugProfiling, DebugKey::Profiling, always),
    (
        Action::DebugCopyLocation,
        DebugKey::CopyLocation,
        player_with_debug_info,
    ),
    (Action::DebugDumpVersion, DebugKey::DumpVersion, always),
    (Action::DebugFpsCharts, DebugKey::FpsCharts, always),
    (Action::DebugNetworkCharts, DebugKey::NetworkCharts, always),
    (Action::DebugLightmapTexture, DebugKey::Lightmap, always),
];

/// `KeyboardHandler.DEBUG_CRASH_TIME`: how long the crash keys are held.
pub const CRASH_AFTER: Duration = Duration::from_secs(10);
/// The crash keys held longer than this take every debug key.
const CRASH_TAKES_KEYS: Duration = Duration::from_millis(100);
/// How often the countdown speaks.
const CRASH_REPORT_EVERY: Duration = Duration::from_secs(1);

/// SDL's Escape, Shift and Control scancodes.
const SCANCODE_ESCAPE: u32 = 41;
const SCANCODES_SHIFT: [u32; 2] = [225, 229];
const SCANCODES_CONTROL: [u32; 2] = [224, 228];

/// What the crash countdown has to say (`KeyboardHandler.tick`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashStep {
    /// A second in: `debug.crash.message`.
    Held,
    /// Each second after: `debug.crash.warning` with the seconds left, rounded up.
    Warning(u32),
    /// Ten seconds in: the crash, with whether Control was held (vanilla's native
    /// crash, `Blaze3D.youJustLostTheGame`).
    Crash { control: bool },
}

/// The crash keys' countdown: since when, when it last spoke, and how often.
#[derive(Debug, Clone, Copy)]
struct Crash {
    since: Instant,
    reported: Instant,
    count: u32,
}

/// The debug keys' state: the modifier, Shift and Control held, the debug actions of
/// the last press, and the crash countdown.
#[derive(Debug, Default)]
pub struct TooltipKeys {
    modifier: bool,
    pressed: Vec<DebugKey>,
    /// The modifier's hold has been used for a debug key (`usedDebugKeyAsModifier`).
    used: bool,
    /// The last key toggles the debug screen.
    overlay: bool,
    shift: [bool; 2],
    control: [bool; 2],
    crash_key: bool,
    crash: Option<Crash>,
}

impl TooltipKeys {
    /// A key went down or up (`keyPress`). Whether it was a debug key, the press the
    /// debug keys' alone ([`Self::pressed`] says what it does): a key pressed while the
    /// debug modifier is held (and no key is being bound) whose binding is a debug action
    /// in `state`. [`Self::overlay`] says whether it toggles the debug screen.
    pub fn key(
        &mut self,
        binds: &KeyBinds,
        capturing: bool,
        key: Key,
        down: bool,
        state: &DebugState,
    ) -> bool {
        self.key_at(binds, capturing, key, down, state, Instant::now())
    }

    fn key_at(
        &mut self,
        binds: &KeyBinds,
        capturing: bool,
        key: Key,
        down: bool,
        state: &DebugState,
        now: Instant,
    ) -> bool {
        self.pressed.clear();
        // `KeyboardHandler.keyPress`: with the modifier's key the debug screen's too, it
        // toggles as the key is let go, unless the hold was used for a debug key; else
        // as its own key is pressed. Over screens too.
        let is_overlay = !capturing && binds.matches(Action::DebugOverlay, key);
        self.overlay = is_overlay
            && if binds.get(Action::DebugOverlay) == binds.get(Action::DebugModifier) {
                !down && self.modifier && !self.used
            } else {
                down
            };
        for (i, code) in SCANCODES_SHIFT.into_iter().enumerate() {
            if key == Key::scancode(code) {
                self.shift[i] = down;
            }
        }
        for (i, code) in SCANCODES_CONTROL.into_iter().enumerate() {
            if key == Key::scancode(code) {
                self.control[i] = down;
            }
        }
        if binds.matches(Action::DebugCrash, key) {
            self.crash_key = down;
        }
        let is_modifier = binds.matches(Action::DebugModifier, key);
        if is_modifier {
            self.modifier = down;
            if down {
                self.used = false;
            }
        }
        // The crash keys: held together, the countdown starts (and the modifier's hold
        // counts as used); either let go, it stops.
        let crash_started = match self.crash {
            Some(_) if !self.crash_key || !self.modifier => {
                self.crash = None;
                false
            }
            None if self.crash_key && self.modifier => {
                self.crash = Some(Crash {
                    since: now,
                    reported: now,
                    count: 0,
                });
                true
            }
            _ => false,
        };
        // (The countdown's start uses the hold, but leaves the key to what else it is.)
        if crash_started {
            self.used_now(true);
        }
        if is_modifier || !down || !self.modifier || capturing {
            return false;
        }
        // `handleDebugKeys`: the crash keys held a while take every debug key.
        if self
            .crash
            .is_some_and(|c| now.saturating_duration_since(c.since) > CRASH_TAKES_KEYS)
        {
            return self.used_now(true);
        }
        if key == Key::scancode(SCANCODE_ESCAPE) {
            if state.in_world {
                self.pressed.push(DebugKey::Pause);
            }
        } else {
            self.pressed.extend(
                DEBUG_KEYS
                    .iter()
                    .filter(|(action, _, acts)| binds.matches(*action, key) && acts(state))
                    .map(|(_, debug_key, _)| *debug_key),
            );
        }
        let action = !self.pressed.is_empty();
        self.used_now(action)
    }

    /// The hold is used now if `used`: `used` back.
    fn used_now(&mut self, used: bool) -> bool {
        self.used |= used;
        used
    }

    /// What the debug key [`Self::key`] last said was pressed does, in
    /// `handleDebugKeys`' order (none for a press the crash keys took).
    pub fn pressed(&self) -> &[DebugKey] {
        &self.pressed
    }

    /// Whether the last key toggles the debug screen (`toggleDebugOverlay`).
    pub fn overlay(&self) -> bool {
        self.overlay
    }

    /// Whether a Shift key is held (`hasShiftDown`).
    pub fn shift(&self) -> bool {
        self.shift.iter().any(|&s| s)
    }

    /// The crash countdown at `now` (`KeyboardHandler.tick`): what it has to say.
    pub fn crash_tick(&mut self, now: Instant) -> Option<CrashStep> {
        let c = self.crash.as_mut()?;
        let held = now.saturating_duration_since(c.since);
        if held > CRASH_AFTER {
            return Some(CrashStep::Crash {
                control: self.control.iter().any(|&c| c),
            });
        }
        if now.saturating_duration_since(c.reported) < CRASH_REPORT_EVERY {
            return None;
        }
        let step = if c.count == 0 {
            CrashStep::Held
        } else {
            // `Mth.ceil(remainingTime / 1000.0F)`.
            let left = (CRASH_AFTER - held).as_millis() as u32;
            CrashStep::Warning(left.div_ceil(1000))
        };
        c.reported = now;
        c.count += 1;
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANYWHERE: DebugState = DebugState {
        player: true,
        reduced_debug_info: false,
        in_world: true,
    };

    #[test]
    fn the_key_counts_only_with_the_modifier_held() {
        let binds = KeyBinds::DEFAULT;
        let modifier = binds.get(Action::DebugModifier);
        let key = binds.get(Action::DebugShowAdvancedTooltips);
        let mut keys = TooltipKeys::default();
        let s = &ANYWHERE;
        // Alone, it is any key.
        assert!(!keys.key(&binds, false, key, true, s));
        assert!(!keys.key(&binds, false, key, false, s));
        // With the modifier held: on its press, not its release, and not while a key
        // is being bound.
        assert!(!keys.key(&binds, false, modifier, true, s));
        assert!(keys.key(&binds, false, key, true, s));
        assert!(!keys.key(&binds, false, key, false, s));
        assert!(!keys.key(&binds, true, key, true, s));
        assert!(keys.key(&binds, false, key, true, s));
        // Another key does nothing, and the modifier let go ends it.
        assert!(!keys.key(&binds, false, binds.get(Action::Jump), true, s));
        assert!(!keys.key(&binds, false, modifier, false, s));
        assert!(!keys.key(&binds, false, key, true, s));
        // An unbound key is never pressed.
        let mut unbound = KeyBinds::DEFAULT;
        unbound.set(Action::DebugShowAdvancedTooltips, Key::UNBOUND);
        assert!(!keys.key(&unbound, false, modifier, true, s));
        assert!(!keys.key(&unbound, false, Key::UNBOUND, true, s));
    }

    #[test]
    fn the_reload_key_counts_with_the_modifier_held() {
        let binds = KeyBinds::DEFAULT;
        let modifier = binds.get(Action::DebugModifier);
        let reload = binds.get(Action::DebugReloadResourcePacks);
        let tooltips = binds.get(Action::DebugShowAdvancedTooltips);
        let mut keys = TooltipKeys::default();
        let s = &ANYWHERE;
        assert!(!keys.key(&binds, false, reload, true, s));
        assert!(!keys.key(&binds, false, modifier, true, s));
        assert!(keys.key(&binds, false, reload, true, s));
        assert_eq!(keys.pressed(), [DebugKey::ReloadResourcePacks]);
        assert!(keys.key(&binds, false, tooltips, true, s));
        assert_eq!(keys.pressed(), [DebugKey::AdvancedTooltips]);
        assert!(!keys.key(&binds, true, reload, true, s));
    }

    /// Which key does what, with F3 held, on the default bindings.
    #[test]
    fn each_key_is_its_action() {
        let binds = KeyBinds::DEFAULT;
        let modifier = binds.get(Action::DebugModifier);
        let letter = |c: char| Key::scancode(4 + (c as u32 - 'a' as u32));
        let cases = [
            ('a', DebugKey::ReloadChunks),
            ('b', DebugKey::ShowHitboxes),
            ('c', DebugKey::CopyLocation),
            ('d', DebugKey::ClearChat),
            ('h', DebugKey::AdvancedTooltips),
            ('i', DebugKey::CopyRecreateCommand),
            ('l', DebugKey::Profiling),
            ('n', DebugKey::Spectate),
            ('p', DebugKey::FocusPause),
            ('s', DebugKey::DumpDynamicTextures),
            ('t', DebugKey::ReloadResourcePacks),
            ('v', DebugKey::DumpVersion),
        ];
        for (c, want) in cases {
            let mut keys = TooltipKeys::default();
            keys.key(&binds, false, modifier, true, &ANYWHERE);
            assert!(
                keys.key(&binds, false, letter(c), true, &ANYWHERE),
                "F3 + {c}"
            );
            assert_eq!(keys.pressed(), [want], "F3 + {c}");
            // Let go of C, or it starts the crash countdown's hold.
            keys.key(&binds, false, letter(c), false, &ANYWHERE);
        }
        // Q is no debug key in 26.3 (the help went): it drops the item as ever.
        let mut keys = TooltipKeys::default();
        keys.key(&binds, false, modifier, true, &ANYWHERE);
        assert!(!keys.key(&binds, false, letter('q'), true, &ANYWHERE));
        // Escape pauses, over the world only.
        let escape = Key::scancode(SCANCODE_ESCAPE);
        assert!(keys.key(&binds, false, escape, true, &ANYWHERE));
        assert_eq!(keys.pressed(), [DebugKey::Pause]);
        let screen = DebugState {
            in_world: false,
            ..ANYWHERE
        };
        assert!(!keys.key(&binds, false, escape, true, &screen));
        // Two bindings on one key both act, in `handleDebugKeys`' order.
        let mut both = KeyBinds::DEFAULT;
        both.set(Action::DebugDumpVersion, letter('a'));
        let mut keys = TooltipKeys::default();
        keys.key(&both, false, modifier, true, &ANYWHERE);
        assert!(keys.key(&both, false, letter('a'), true, &ANYWHERE));
        assert_eq!(
            keys.pressed(),
            [DebugKey::ReloadChunks, DebugKey::DumpVersion]
        );
    }

    /// B and C act only for a player whose debug info is not reduced; I, N and the rest
    /// whatever the state. A key that does not act is the game's.
    #[test]
    fn some_keys_act_only_with_the_debug_info() {
        let binds = KeyBinds::DEFAULT;
        let modifier = binds.get(Action::DebugModifier);
        let press = |state: &DebugState, action: Action| {
            let mut keys = TooltipKeys::default();
            keys.key(&binds, false, modifier, true, state);
            keys.key(&binds, false, binds.get(action), true, state)
        };
        let reduced = DebugState {
            reduced_debug_info: true,
            ..ANYWHERE
        };
        let none = DebugState::default();
        for state in [&reduced, &none] {
            assert!(!press(state, Action::DebugShowHitboxes));
            assert!(!press(state, Action::DebugCopyLocation));
            assert!(press(state, Action::DebugCopyRecreateCommand));
            assert!(press(state, Action::DebugSpectate));
            assert!(press(state, Action::DebugClearChat));
        }
        assert!(press(&ANYWHERE, Action::DebugShowHitboxes));
        // C without the debug info is the game's, but starts the crash countdown, which
        // uses the hold.
        let mut keys = TooltipKeys::default();
        keys.key(&binds, false, modifier, true, &reduced);
        assert!(!keys.key(&binds, false, binds.get(Action::DebugCrash), true, &reduced));
        keys.key(&binds, false, modifier, false, &reduced);
        assert!(!keys.overlay());
    }

    /// F3 alone toggles the debug screen as it is let go, over screens too; used for a
    /// debug key, it does not. On a key of its own, the debug screen toggles as that is
    /// pressed.
    #[test]
    fn the_debug_screen_toggles_as_its_key_is_let_go() {
        let binds = KeyBinds::DEFAULT;
        let f3 = binds.get(Action::DebugModifier);
        let d = binds.get(Action::DebugClearChat);
        let mut keys = TooltipKeys::default();
        let mut press = |binds: &KeyBinds, key, down, state: &DebugState| {
            keys.key(binds, false, key, down, state);
            keys.overlay()
        };
        let s = &ANYWHERE;
        assert!(!press(&binds, f3, true, s));
        assert!(press(&binds, f3, false, s));
        assert!(!press(&binds, f3, true, s));
        assert!(!press(&binds, d, true, s));
        assert!(!press(&binds, d, false, s));
        assert!(!press(&binds, f3, false, s), "it was held for another");
        assert!(!press(&binds, f3, true, s));
        assert!(press(&binds, f3, false, s), "a new hold");
        let screen = DebugState {
            in_world: false,
            ..ANYWHERE
        };
        assert!(!press(&binds, f3, true, &screen));
        assert!(press(&binds, f3, false, &screen));
        // Two keys.
        let mut apart = KeyBinds::DEFAULT;
        let f7 = Key::scancode(64);
        apart.set(Action::DebugOverlay, f7);
        assert!(!press(&apart, f3, true, s));
        assert!(!press(&apart, f3, false, s));
        assert!(press(&apart, f7, true, s));
        assert!(!press(&apart, f7, false, s));
    }

    /// F3 + C held: a second in the chat says so, then counts down; ten seconds in, the
    /// crash. Either key let go stops it; while it runs, other debug keys do nothing.
    #[test]
    fn holding_the_crash_keys_counts_down_to_a_crash() {
        let binds = KeyBinds::DEFAULT;
        let modifier = binds.get(Action::DebugModifier);
        let c = binds.get(Action::DebugCrash);
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let s = &ANYWHERE;
        let mut keys = TooltipKeys::default();
        keys.key_at(&binds, false, modifier, true, s, t0);
        // C is also Copy Location: that press copies, and starts the countdown.
        assert!(keys.key_at(&binds, false, c, true, s, t0));
        assert_eq!(keys.pressed(), [DebugKey::CopyLocation]);
        assert_eq!(keys.crash_tick(at(999)), None);
        assert_eq!(keys.crash_tick(at(1000)), Some(CrashStep::Held));
        assert_eq!(keys.crash_tick(at(1500)), None);
        assert_eq!(keys.crash_tick(at(2000)), Some(CrashStep::Warning(8)));
        assert_eq!(keys.crash_tick(at(3001)), Some(CrashStep::Warning(7)));
        // Meanwhile another debug key is taken, and does nothing.
        let h = binds.get(Action::DebugShowAdvancedTooltips);
        assert!(keys.key_at(&binds, false, h, true, s, at(3100)));
        assert!(keys.pressed().is_empty());
        assert_eq!(
            keys.crash_tick(at(10_001)),
            Some(CrashStep::Crash { control: false })
        );
        // Let go of C: over.
        keys.key_at(&binds, false, c, false, s, at(10_002));
        assert_eq!(keys.crash_tick(at(20_000)), None);
        // Again, with Control held at the end; letting go of F3 stops it too.
        let control = Key::scancode(224);
        keys.key_at(&binds, false, c, true, s, at(30_000));
        keys.key_at(&binds, false, control, true, s, at(30_100));
        assert_eq!(
            keys.crash_tick(at(40_001)),
            Some(CrashStep::Crash { control: true })
        );
        keys.key_at(&binds, false, modifier, false, s, at(40_002));
        assert_eq!(keys.crash_tick(at(50_000)), None);
    }

    /// Shift is followed for F3 + I's client-side copy.
    #[test]
    fn shift_is_followed() {
        let binds = KeyBinds::DEFAULT;
        let mut keys = TooltipKeys::default();
        assert!(!keys.shift());
        keys.key(&binds, false, Key::scancode(229), true, &ANYWHERE);
        assert!(keys.shift());
        keys.key(&binds, false, Key::scancode(229), false, &ANYWHERE);
        assert!(!keys.shift());
    }

    #[test]
    fn the_chunk_borders_and_game_mode_switcher_keys_count_with_the_modifier_held() {
        let binds = KeyBinds::DEFAULT;
        let modifier = binds.get(Action::DebugModifier);
        let borders = binds.get(Action::DebugShowChunkBorders);
        let switcher = binds.get(Action::DebugSwitchGameMode);
        let mut keys = TooltipKeys::default();
        let s = &ANYWHERE;
        assert!(!keys.key(&binds, false, borders, true, s));
        assert!(!keys.key(&binds, false, switcher, true, s));
        assert!(!keys.key(&binds, false, modifier, true, s));
        assert!(keys.key(&binds, false, borders, true, s));
        assert_eq!(keys.pressed(), [DebugKey::ShowChunkBorders]);
        assert!(keys.key(&binds, false, switcher, true, s));
        assert_eq!(keys.pressed(), [DebugKey::SwitchGameMode]);
        assert!(!keys.key(&binds, false, switcher, false, s));
        assert!(!keys.key(&binds, true, switcher, true, s));
        // F3 + G needs the debug info; F3 + F4 a level with no screen over it (over the
        // switcher, its F4 is the screen's).
        let reduced = DebugState {
            reduced_debug_info: true,
            ..ANYWHERE
        };
        assert!(!keys.key(&binds, false, borders, true, &reduced));
        assert!(keys.key(&binds, false, switcher, true, &reduced));
        let screen = DebugState {
            in_world: false,
            ..ANYWHERE
        };
        assert!(keys.key(&binds, false, borders, true, &screen));
        assert!(!keys.key(&binds, false, switcher, true, &screen));
    }
}
