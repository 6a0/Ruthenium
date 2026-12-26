//! In the world: the mouse grabbed and turning the camera, the keys and buttons pressing
//! the bindings they are bound to (movement, hotbar, swap hands, drop, attack, use, pick
//! block, player list), Ctrl held, and the scroll wheel, handed to the game thread; where
//! the world is seen from; and a readout of where the player is and what the terrain is
//! doing (always while the world can't be drawn, else with the frame statistics).
//!
//! Vanilla's rules: keys count only while no screen is open (`KeyMapping.releaseAll`
//! when one opens, `setAll` reading the keyboard's held keys again when the last one
//! closes, except on macOS); a key or button presses every binding on it, and each press
//! (a held key's repeats too) clicks them; sneak and sprint may toggle
//! (`ToggleKeyMapping`); the mouse's motion is summed over a frame and turns the camera
//! once per frame, after the frame's events (`handleAccumulatedMovement`), the first
//! motion after a grab dropped; the game pauses (opens the Game Menu) once the window has been
//! out of focus for half a second (`pauseIfInactive`, `pauseOnLostFocus` on).

use std::time::{Duration, Instant};

use std::sync::Arc;

use ruthenium_data::v26_3::registries::MobEffect;
use ruthenium_protocol::packets::ClientInformation;
use ruthenium_render::{CameraPose, WorldStats};
use ruthenium_sim::input::{
    self, HeldKeys, Key, KeyBinds, MouseMotion, MouseOptions, ScrollWheel, SmoothDouble, ToggleKey,
};
use ruthenium_sim::keybinds::Action;
use ruthenium_sim::player::Pose;
use ruthenium_sim::scene::{EntityRecord, Frame, OthersTick, Scene};
use ruthenium_sim::session::{PlayerView, Session};
use ruthenium_ui::modern::{Rect, ShapeList, UiScale};
use ruthenium_ui::text::{Fonts, GlyphAtlas, TextList, TextStyle, Weight};

/// How long the window may be out of focus before the game pauses.
const PAUSE_AFTER: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
pub struct InGame {
    motion: MouseMotion,
    held: HeldKeys,
    wheel: ScrollWheel,
    binds: KeyBinds,
    focused: bool,
    /// Since when the window has been out of focus.
    unfocused_since: Option<Instant>,
    /// A route plays ([`crate::route`]): the keyboard and the mouse reach nothing in the
    /// world, and losing the focus neither lets go of keys nor pauses.
    scripted: bool,
    /// The player list shows whether or not its key is held.
    player_list: bool,
    /// Sneak and sprint, and whether each toggles (the Controls page's Sneak and Sprint).
    sneak: ToggleKey,
    sprint: ToggleKey,
    toggle_sneak: bool,
    toggle_sprint: bool,
    /// Attack and Use, and whether each toggles (`toggleAttack`, `toggleUse`): read from
    /// these whether they toggle or are held, so a respawn lets go of a held one too
    /// (`resetToggleKeys`) until its key is pressed again.
    attack: ToggleKey,
    use_key: ToggleKey,
    toggle_attack: bool,
    toggle_use: bool,
    /// The Zoom module: what the mouse's turn is scaled by (1: the game's), and whether
    /// the game's smooth camera turns the view, with its two axes' easing and when the
    /// last frame turned.
    zoom_scale: f64,
    zoom_cinematic: bool,
    zoom_smooth: [SmoothDouble; 2],
    zoom_turned: Option<Instant>,
    /// The motion that turned the camera since Mouse Movement's pad last took it.
    trackpad_motion: [f64; 2],
    /// The player looks through a spyglass with the camera in its eyes, as of the last
    /// tick: the mouse turns the view slower (`MouseHandler.turnPlayer`).
    scope_turn: bool,
}

/// The longest frame the smooth camera eases over (a frame after a screen closed is
/// longer).
const ZOOM_SMOOTH_MAX_SECONDS: f64 = 0.1;

impl Default for InGame {
    fn default() -> InGame {
        InGame {
            motion: MouseMotion::new(),
            held: HeldKeys::default(),
            wheel: ScrollWheel::default(),
            binds: KeyBinds::DEFAULT,
            focused: true,
            unfocused_since: None,
            scripted: false,
            player_list: false,
            sneak: ToggleKey::default(),
            sprint: ToggleKey::default(),
            toggle_sneak: false,
            toggle_sprint: false,
            attack: ToggleKey::default(),
            use_key: ToggleKey::default(),
            toggle_attack: false,
            toggle_use: false,
            zoom_scale: 1.0,
            zoom_cinematic: false,
            zoom_smooth: [SmoothDouble::default(); 2],
            zoom_turned: None,
            trackpad_motion: [0.0; 2],
            scope_turn: false,
        }
    }
}

impl InGame {
    /// Hands the input in the world to a route, for good.
    pub fn set_scripted(&mut self) {
        self.scripted = true;
    }

    /// Shows the player list without its key.
    pub fn set_player_list(&mut self, on: bool) {
        self.player_list = on;
    }

    /// The player's bindings from now on.
    pub fn set_binds(&mut self, binds: &KeyBinds) {
        self.binds = binds.clone();
    }

    /// Whether sneak and sprint toggle from now on.
    pub fn set_toggles(&mut self, sneak: bool, sprint: bool) {
        self.toggle_sneak = sneak;
        self.toggle_sprint = sprint;
    }

    /// Whether sprint and sneak are configured to toggle (in that order).
    pub fn toggle_modes(&self) -> (bool, bool) {
        (self.toggle_sprint, self.toggle_sneak)
    }

    /// Whether Attack and Use toggle from now on.
    pub fn options_set_toggles(&mut self, attack: bool, use_key: bool) {
        self.toggle_attack = attack;
        self.toggle_use = use_key;
    }

    /// The player respawned (`LocalPlayer.respawn`): toggled bindings are off
    /// (`KeyMapping.resetToggleKeys`).
    pub fn respawned(&mut self, session: Option<&Session>) {
        self.sneak.reset();
        self.sprint.reset();
        self.attack.reset();
        self.use_key.reset();
        self.send_held(session);
    }

    /// The bindings in use.
    #[cfg(test)]
    pub fn binds(&self) -> &KeyBinds {
        &self.binds
    }

    /// Whether `key` is held in the world.
    #[cfg(test)]
    pub fn holds(&self, key: Key) -> bool {
        self.held.is_down(key)
    }

    /// The screen closed and the mouse is grabbed again (`grabMouse`): the bindings on
    /// keyboard keys held now (`physical`) are held from now on (`KeyMapping.setAll`,
    /// not on macOS; buttons are not read again).
    pub fn enter(&mut self, session: Option<&Session>, physical: impl Iterator<Item = Key>) {
        self.motion = MouseMotion::new();
        self.release(session);
        let read_again = !cfg!(target_os = "macos");
        if read_again {
            for k in physical.filter(|k| matches!(k, Key::Keyboard(_)) && !k.is_unbound()) {
                self.held.set(k, true);
            }
        }
        // Toggled ones come back on; held ones are held as their keys are.
        for (state, action, toggle) in [
            (&mut self.sneak, Action::Sneak, self.toggle_sneak),
            (&mut self.sprint, Action::Sprint, self.toggle_sprint),
        ] {
            let key = self.binds.get(action);
            let keyboard = matches!(key, Key::Keyboard(_)) && !key.is_unbound();
            let held = read_again.then(|| self.held.is_down(key));
            state.screen_closed(toggle, keyboard, held);
        }
        // A toggled attack comes back (`shouldRestore`), a toggled use does not; held,
        // either is held as its key is.
        for (state, action, toggle, restores) in [
            (&mut self.attack, Action::Attack, self.toggle_attack, true),
            (&mut self.use_key, Action::Use, self.toggle_use, false),
        ] {
            let key = self.binds.get(action);
            let keyboard = matches!(key, Key::Keyboard(_)) && !key.is_unbound();
            state.screen_closed(toggle, keyboard && restores, None);
            // `setAll`, for a held one on a keyboard key.
            if read_again && keyboard && !toggle {
                state.set(self.held.is_down(key), toggle);
            }
        }
        self.send_held(session);
    }

    /// The movement keys the game would read if the screen closed now and the mouse were
    /// grabbed again ([`InGame::enter`] with what the keyboard holds, `physical`), as the
    /// game thread's tick that closes the bed screen reads them
    /// (`InBedChatScreen.onPlayerWokeUp`, `Gui.java:106`: `setScreen(null)`, then
    /// `grabMouse`'s `KeyMapping.setAll`, all before the tick's `handleKeybinds` and the
    /// player's tick, `Minecraft.java:1782-1800`). Nothing changes here.
    pub fn keys_on_entering(
        &self,
        physical: impl Iterator<Item = Key>,
    ) -> ruthenium_sim::player::Keys {
        let mut entered = self.clone();
        entered.enter(None, physical);
        entered.keys()
    }

    /// A screen opened (`KeyMapping.releaseAll`).
    pub fn release(&mut self, session: Option<&Session>) {
        self.held.release_all();
        self.sneak.release(self.toggle_sneak);
        self.sprint.release(self.toggle_sprint);
        self.attack.release(self.toggle_attack);
        self.use_key.release(self.toggle_use);
        self.let_go(session);
    }

    /// Hands nothing held to the game thread.
    fn let_go(&self, session: Option<&Session>) {
        if let Some(s) = session.filter(|_| !self.scripted) {
            s.set_keys(Default::default());
            s.set_player_list(false);
            s.set_spectator_outlines(false);
            s.set_control_down(false);
            s.set_use(false);
            s.set_attack(false);
            s.set_hotbar_activators(false, false);
        }
    }

    /// A mouse button went down or up in the world (SDL's numbering).
    pub fn mouse_button(&mut self, button: u8, down: bool, session: Option<&Session>) {
        self.press(Key::button(button), down, session);
    }

    pub fn focused(&self) -> bool {
        self.focused
    }

    pub fn set_focus(&mut self, on: bool, session: Option<&Session>) {
        self.focused = on;
        self.unfocused_since = if on { None } else { Some(Instant::now()) };
        if !on {
            // Every key goes up: held bindings are let go, toggled ones stay.
            self.held.release_all();
            self.sneak.set(false, self.toggle_sneak);
            self.sprint.set(false, self.toggle_sprint);
            self.attack.set(false, self.toggle_attack);
            self.use_key.set(false, self.toggle_use);
            self.let_go(session);
            if self.sneak.is_down()
                || self.sprint.is_down()
                || self.attack.is_down()
                || self.use_key.is_down()
            {
                self.send_held(session);
            }
        }
    }

    /// Whether the game should pause: out of focus long enough.
    pub fn should_pause(&self) -> bool {
        !self.scripted
            && self
                .unfocused_since
                .is_some_and(|t| t.elapsed() > PAUSE_AFTER)
    }

    /// A key went down or up while in the world (not Escape).
    pub fn key(&mut self, scancode: u32, down: bool, session: Option<&Session>) {
        self.press(Key::scancode(scancode), down, session);
    }

    /// A key or button went down (a held key's repeats too) or up: the bindings on it
    /// are held or let go, and a press clicks each (`KeyMapping.set`, `click`).
    fn press(&mut self, key: Key, down: bool, session: Option<&Session>) {
        self.held.set(key, down);
        for a in self.binds.on(key) {
            match a {
                Action::Sneak => self.sneak.set(down, self.toggle_sneak),
                Action::Sprint => self.sprint.set(down, self.toggle_sprint),
                Action::Attack => self.attack.set(down, self.toggle_attack),
                Action::Use => self.use_key.set(down, self.toggle_use),
                _ => {}
            }
        }
        let Some(s) = session.filter(|_| !self.scripted) else {
            return;
        };
        if down {
            for click in clicks(&self.binds, key) {
                match click {
                    // A click while the binding is already held, as a repeat gives.
                    Click::Attack => {
                        s.set_attack(false);
                        s.set_attack(true);
                    }
                    Click::Use => {
                        s.set_use(false);
                        s.set_use(true);
                    }
                    Click::SwapHands => s.swap_hands_key(),
                    Click::Drop => s.drop_key(),
                    Click::PickItem => s.pick_key(),
                    Click::SpectatorHotbar => s.spectator_hotbar_key(),
                    Click::Inventory => s.inventory_key(),
                    Click::Hotbar(slot) => s.hotbar_key(slot),
                    Click::SpectatorEffect => s.toggle_spectator_effect(),
                    Click::Perspective => s.perspective_toggle(),
                }
            }
        }
        self.send_held(Some(s));
    }

    /// Hands what is held to the game thread.
    fn send_held(&self, session: Option<&Session>) {
        let Some(s) = session.filter(|_| !self.scripted) else {
            return;
        };
        let (held, binds) = (&self.held, &self.binds);
        s.set_keys(self.keys());
        s.set_attack(self.attack_down());
        s.set_use(self.use_down());
        s.set_player_list(held.action_down(binds, Action::PlayerList));
        s.set_spectator_outlines(held.action_down(binds, Action::SpectatorOutlines));
        // `hasControlDown`: Left Ctrl or Right Ctrl, whatever they are bound to.
        s.set_control_down(held.is_down(Key::Keyboard(224)) || held.is_down(Key::Keyboard(228)));
        s.set_hotbar_activators(
            held.action_down(binds, Action::SaveToolbarActivator),
            held.action_down(binds, Action::LoadToolbarActivator),
        );
    }

    /// Attack as the game reads it (`keyAttack.isDown`): toggled, or held.
    fn attack_down(&self) -> bool {
        self.attack.is_down()
    }

    /// Use as the game reads it (`keyUse.isDown`): toggled, or held.
    fn use_down(&self) -> bool {
        self.use_key.is_down()
    }

    /// The movement keys as the game reads them: sneak and sprint as toggled or held.
    fn keys(&self) -> ruthenium_sim::player::Keys {
        ruthenium_sim::player::Keys {
            shift: self.sneak.is_down(),
            sprint: self.sprint.is_down(),
            ..self.held.keys(&self.binds)
        }
    }

    /// What the HUD's modules show of the keys: the movement and action bindings as the
    /// game reads them now (none while a screen has the keys).
    pub fn mod_keys(&self) -> ruthenium_mods::Keys {
        let keys = self.keys();
        ruthenium_mods::Keys {
            forward: keys.forward,
            left: keys.left,
            back: keys.backward,
            right: keys.right,
            jump: keys.jump,
            sneak: keys.shift,
            sprint: keys.sprint,
            attack: self.attack_down(),
            use_item: self.use_down(),
        }
    }

    /// The mouse's motion that turned the camera since the last call, before the
    /// sensitivity: what Mouse Movement's pad moves by.
    pub fn trackpad_take(&mut self) -> [f64; 2] {
        std::mem::take(&mut self.trackpad_motion)
    }

    /// Relative mouse motion (SDL's `xrel`, `yrel`).
    pub fn mouse_moved(&mut self, dx: f32, dy: f32) {
        self.motion.moved(dx, dy, self.focused);
    }

    /// The wheel, as SDL reports it (no natural-scrolling flip, as vanilla reads it) and
    /// the wheel options scale it.
    pub fn wheel(&mut self, x: f64, y: f64, session: Option<&Session>) {
        if let Some((wheel_x, wheel_y)) = self.wheel.scrolled_xy(x, y)
            && let Some(s) = session.filter(|_| !self.scripted)
        {
            s.spectator_scroll(wheel_x, wheel_y);
        }
    }

    /// Whether the Zoom module's key is held in the world.
    pub fn zoom_held(&self) -> bool {
        self.held.action_down(&self.binds, Action::Zoom)
    }

    /// How the Zoom module has the mouse turn the camera from now on: its turn scaled by
    /// `scale` (1: as the game turns it), and with the game's smooth camera or not.
    pub fn zoom_set_turn(&mut self, scale: f64, cinematic: bool) {
        self.zoom_scale = scale;
        self.zoom_cinematic = cinematic;
    }

    /// The frame's turn of the camera, after its events. The Zoom module may turn it
    /// slower, or smoothly; what the server is sent is the camera's rotation as it turns.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn frame(&mut self, mouse: &MouseOptions, session: Option<&Session>) {
        let frame = session.and_then(|s| s.scene().frame());
        self.frame_with_scene(mouse, session, frame.as_deref(), Instant::now());
    }

    /// Same as [`Self::frame`], reusing an already-fetched [`ruthenium_sim::scene::Frame`]
    /// and timestamp to avoid extra mutex locks and clock reads.
    pub fn frame_with_scene(
        &mut self,
        mouse: &MouseOptions,
        session: Option<&Session>,
        frame: Option<&ruthenium_sim::scene::Frame>,
        now: Instant,
    ) {
        if self.player_list
            && let Some(s) = session
        {
            s.set_player_list(true);
        }
        let (dx, dy) = self.motion.take();
        // `isFirstPerson() && player.isScoping()`, as of the latest frame.
        self.scope_turn =
            frame.is_some_and(|f| f.hud.first_person && f.player.first_person.scoping);
        if self.focused && !self.scripted {
            // What turns the camera, for Mouse Movement's pad.
            self.trackpad_motion[0] += dx;
            self.trackpad_motion[1] += dy;
        }
        let seconds = self.zoom_turned.replace(now).map_or(0.0, |t| {
            (now - t).as_secs_f64().min(ZOOM_SMOOTH_MAX_SECONDS)
        });
        if let Some((xo, yo)) = self.zoom_turn_amount(dx, dy, seconds, mouse)
            && let Some(s) = session
        {
            s.turn(xo, yo);
        }
    }

    /// The camera's turn for the motion `(dx, dy)` gathered over a frame of `seconds`:
    /// the game's (`turnPlayer`), scaled as the Zoom module says, or with its smooth
    /// camera (which glides on after the mouse stops); `None` for no turn.
    fn zoom_turn_amount(
        &mut self,
        dx: f64,
        dy: f64,
        seconds: f64,
        mouse: &MouseOptions,
    ) -> Option<(f64, f64)> {
        if self.zoom_cinematic && self.focused && !self.scripted {
            let (xo, yo) = input::smooth_turn_amount(
                dx,
                dy,
                seconds,
                mouse,
                self.zoom_scale,
                &mut self.zoom_smooth,
            );
            return (xo != 0.0 || yo != 0.0).then_some((xo, yo));
        }
        self.zoom_smooth = [SmoothDouble::default(); 2];
        if !self.focused || self.scripted || (dx == 0.0 && dy == 0.0) {
            return None;
        }
        let (xo, yo) = if self.scope_turn {
            input::scope_turn_amount(dx, dy, mouse)
        } else {
            input::turn_amount(dx, dy, mouse)
        };
        if self.zoom_scale == 1.0 {
            return Some((xo, yo));
        }
        Some((xo * self.zoom_scale, yo * self.zoom_scale))
    }
}

/// A click of a binding the game thread acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Click {
    Attack,
    Use,
    SwapHands,
    Drop,
    PickItem,
    /// Select On Hotbar: the spectator menu's key.
    SpectatorHotbar,
    Inventory,
    Hotbar(u8),
    /// Toggle Spectator Shader Effects.
    SpectatorEffect,
    /// Toggle Perspective (F5).
    Perspective,
}

/// What a press of `key` clicks: every binding on it that the game acts on so far.
fn clicks(binds: &KeyBinds, key: Key) -> impl Iterator<Item = Click> + '_ {
    binds.on(key).filter_map(|a| match a {
        Action::Attack => Some(Click::Attack),
        Action::Use => Some(Click::Use),
        Action::SwapOffhand => Some(Click::SwapHands),
        Action::Drop => Some(Click::Drop),
        Action::PickItem => Some(Click::PickItem),
        Action::SpectatorHotbar => Some(Click::SpectatorHotbar),
        Action::Inventory => Some(Click::Inventory),
        Action::ToggleSpectatorShaderEffects => Some(Click::SpectatorEffect),
        Action::TogglePerspective => Some(Click::Perspective),
        a => a.hotbar_slot().map(Click::Hotbar),
    })
}

/// What a frame draws of the world: what the game thread published, and where it is
/// seen from.
#[derive(Debug, Clone)]
pub struct WorldView {
    pub scene: Scene,
    pub camera: CameraPose,
    /// The FOV option's degrees, which the camera's own field of view widens or
    /// narrows from.
    pub fov_option: f32,
    /// The render distance in chunks, as the server was told it.
    pub view_distance: i32,
    /// The game thread's frame the camera is of, and how far its tick had come.
    pub frame: Arc<Frame>,
    pub partial_tick: f32,
    /// The same while the level is frozen too ([`Frame::tick_partial_unfrozen`]): what
    /// players, what carries one and the local player's own view go by.
    pub unfrozen_partial_tick: f32,
    /// The same going on while the next tick is late ([`Frame::motion_tick_unfrozen`]).
    pub motion_tick: f32,
    /// Where the other entities are drawn ([`Frame::others_tick`]).
    pub others_tick: OthersTick,
    /// The level loading screen stands for the world: it is not drawn yet.
    pub covered: bool,
}

/// The partial tick the camera goes by: its entity's (`getCameraEntityPartialTicks`,
/// Camera.java:111-113). The player's goes on while the level is frozen; a spectated
/// entity that is frozen (`isEntityFrozen`) stands where its last tick left it.
fn camera_partial_tick(f: &Frame, now: Instant) -> f32 {
    match f
        .camera_entity
        .filter(|id| f.entities.iter().any(|e| e.id == *id))
    {
        Some(id) if f.tick_entity_frozen(id) => 1.0,
        _ => f.tick_partial_unfrozen(now),
    }
}

/// The entity the camera is in when it is not the player, and how far it is through its
/// tick: as it is drawn ([`Frame::others_tick`]).
fn camera_entity(f: &Frame, others: OthersTick) -> Option<(&EntityRecord, f32)> {
    let id = f.camera_entity?;
    let e = f.others(others).iter().find(|e| e.id == id)?;
    Some((
        e,
        if f.tick_entity_frozen(id) {
            1.0
        } else {
            others.partial
        },
    ))
}

/// The world as the session's latest frame has it, seen from the player's eyes: the
/// player's place between its last two ticks (`now` says how far), looking where the
/// mouse has turned to since, with a field of view of `fov` degrees from top to bottom as
/// the player's speed, flight and items widen or narrow it.
pub fn world_view(session: &Session, now: Instant, fov: f32) -> Option<WorldView> {
    let camera = session.camera()?;
    Some(world_view_from_camera(session, camera, now, fov))
}

/// Same as [`world_view`], reusing an already-fetched `Arc<Frame>` to avoid locking the
/// scene mutex.
pub fn world_view_with_frame(
    session: &Session,
    frame: Arc<ruthenium_sim::scene::Frame>,
    now: Instant,
    fov: f32,
) -> WorldView {
    let camera = session.camera_with_frame(frame);
    world_view_from_camera(session, camera, now, fov)
}

fn world_view_from_camera(
    session: &Session,
    camera: ruthenium_sim::session::Camera,
    now: Instant,
    fov: f32,
) -> WorldView {
    let f = &camera.frame;
    let partial_tick = f.partial_tick(now);
    let unfrozen_partial_tick = f.tick_partial_unfrozen(now);
    let camera_partial = camera_partial_tick(f, now);
    let motion_tick = f.motion_tick_unfrozen(now);
    let others_tick = f.others_tick(now);
    let p = &f.player;
    let mut position: [f64; 3] =
        ruthenium_sim::scene::place_at(p.old_position, p.position, p.on_ground, motion_tick);
    let (mut y_rot, mut x_rot) = (camera.y_rot, camera.x_rot);
    let mut eye_height = p.eye_height;
    // A spectated entity's eyes instead (`Camera.alignWithEntity`, Camera.java:250): its
    // place between its ticks (still while the game is frozen), its head's turn if it
    // lives (`LivingEntity.getViewYRot`), else its body's, and its pitch.
    if let Some((e, a)) = camera_entity(f, others_tick) {
        position = ruthenium_sim::scene::place_at(e.old_position, e.position, e.on_ground, a);
        let head = e
            .mob
            .as_ref()
            .map(|m| m.head_rot)
            .or_else(|| e.avatar.as_ref().map(|a| a.head_rot));
        y_rot = match head {
            Some((old, new)) => rot_lerp(a, old, new),
            None => rot_lerp(a, e.old_rot.0, e.y_rot),
        };
        x_rot = e.old_rot.1 + (e.x_rot - e.old_rot.1) * a;
        eye_height = e.eye_height;
    }
    // `Camera.alignWithEntity`: the camera's own eased eye height, not the entity's.
    position[1] += f64::from(p.camera_eye.at(camera_partial).unwrap_or(eye_height));
    // Out of the eyes (F5): behind them, or before them looking back, as far as the
    // blocks allow.
    let (position, y_rot, x_rot) =
        session.perspective_place(f.camera_type, position, y_rot, x_rot, f.camera_distance);
    WorldView {
        scene: session.scene().clone(),
        camera: CameraPose {
            position,
            y_rot,
            x_rot,
            // The option's degrees times the eased modifier (`Camera.calculateFov`).
            fov: p.fov.field_of_view(fov, camera_partial),
        },
        fov_option: fov,
        // What every session tells its server (`crate::join`).
        view_distance: i32::from(ClientInformation::default().view_distance),
        frame: camera.frame,
        partial_tick,
        unfrozen_partial_tick,
        motion_tick,
        others_tick,
        covered: false,
    }
}

/// `Mth.rotLerp`: from `from` to `to` the short way round.
fn rot_lerp(a: f32, from: f32, to: f32) -> f32 {
    let mut d = (to - from) % 360.0;
    if d >= 180.0 {
        d -= 360.0;
    }
    if d < -180.0 {
        d += 360.0;
    }
    from + d * a
}

/// What the terrain is doing, as lines for the readout.
pub fn terrain_lines(s: &WorldStats) -> String {
    let mib = |bytes: u64| bytes as f64 / f64::from(1 << 20);
    let average = if s.tracker.jobs == 0 {
        0.0
    } else {
        s.mesh_micros as f64 / s.tracker.jobs as f64
    };
    let culling = if s.culling {
        format!(
            "Reached from the camera: {} sections ({} meshes are of sections that are not); {} answers from the graph, {} of them walks from the camera, the longest {:.2} ms\n",
            s.reached,
            s.hidden,
            s.graph_updates,
            s.graph_walks,
            f64::from(s.slowest_graph_micros) / 1000.0,
        )
    } else {
        "No cave culling: every loaded section is meshed\n".to_owned()
    };
    format!(
        "Terrain: {} sections with a mesh of {} ({} waiting, {} jobs out, {} on their way); drawn {} of {} tested, {} quads in {} draws with {} buffer binds\n\
         {culling}\
         Meshed {} times ({} for the player's changes, {} stale, {} waits for neighbours), {:.2} ms a section, slowest {:.2} ms; to the screen in at most {:.1} ms\n\
         Seen through: {} quads of {} sections, sorted again {} times ({} under way)\n\
         Block entities: {} of {} sections, {} parts and {} glyphs on {} sides of signs in {} draws ({} left out)\n\
         Animated: {} sprites, {} ticks, written {} times ({:.1} MiB, {} waits, the longest {:.2} ms)\n\
         Pages {:.1} MiB holding {:.1} MiB ({:.0} planned); left out: {} meshes for memory, {} sections a frame's data had no room for",
        s.meshed,
        s.sections,
        s.dirty,
        s.jobs_out,
        s.pending,
        s.visible,
        s.tested,
        s.quads,
        s.draws,
        s.binds,
        s.tracker.jobs,
        s.tracker.urgent_jobs,
        s.tracker.stale,
        s.tracker.waits_for_neighbours,
        average / 1000.0,
        s.slowest_mesh_micros as f64 / 1000.0,
        s.slowest_install_ms,
        s.translucent_drawn,
        s.translucent_sections,
        s.sorts,
        s.sorting,
        s.block_entities.drawn,
        s.block_entities.sections,
        s.block_entities.parts,
        s.block_entities.glyphs,
        s.block_entities.texts,
        s.block_entities.draws,
        s.block_entities.overflowed,
        s.animated_sprites,
        s.animation_ticks,
        s.animation_writes,
        mib(s.animation_bytes),
        s.animation_waits,
        f64::from(s.slowest_animation_micros) / 1000.0,
        mib(s.pool.reserved_bytes),
        mib(s.pool.payload_bytes),
        mib(s.envelope_bytes),
        s.dropped,
        s.overflowed,
    )
}

/// `Mth.wrapDegrees` for floats.
fn wrap_degrees(v: f32) -> f32 {
    let mut w = v % 360.0;
    if w >= 180.0 {
        w -= 360.0;
    }
    if w < -180.0 {
        w += 360.0;
    }
    w
}

/// The readout: where the player is and what it's doing, a crosshair, and how to get
/// to the menu.
/// What the game thread has published for drawing and how the handoff to it fares, as
/// a line for the HUD while there is no world to look at: the camera as drawing would
/// take it (the latest frame, turned by the mouse's moves the game thread has yet to
/// take in), the published chunks, and the queues' worst moments.
pub fn scene_line(session: &Session) -> Option<String> {
    let camera = session.camera()?;
    let f = &camera.frame;
    let scene = session.scene();
    let feet = f.player.position.map(|v| v.floor() as i32);
    let (chunks, light) = scene.with_terrain(|t| (t.len(), t.probe(feet)));
    let light = light.map_or_else(
        || "no chunk here".to_owned(),
        |p| format!("light {} sky, {} block", p.sky_light, p.block_light),
    );
    let dirty = scene.queue_stats();
    let handoff = session.handoff_stats();
    // From the main thread handing the frame's input over to the game thread having
    // published a frame with it.
    let input_to_frame = f.input_at.map_or(0.0, |at| {
        f.published.saturating_duration_since(at).as_secs_f64() * 1000.0
    });
    Some(format!(
        "Published: {chunks} chunks ({light}), level {}, frame {} with input {} ({} turns ahead, camera {:.1} / {:.1}), {} entities\n\
         Input to frame {input_to_frame:.2} ms; input queue at most {} frames, oldest {:.1} ms, {} waits; dirty queue at most {}, {} rescans",
        f.epoch,
        f.sequence,
        f.input_sequence,
        camera.turns_ahead,
        wrap_degrees(camera.y_rot),
        camera.x_rot,
        f.entities.len(),
        handoff.high_water,
        handoff.oldest_age.as_secs_f64() * 1000.0,
        handoff.stalls,
        dirty.high_water,
        dirty.overflows,
    ))
}

/// What the HUD's text says: the player as of its last tick, the published scene
/// ([`scene_line`]), the terrain ([`terrain_lines`]) and the server's name.
#[derive(Debug, Clone, Copy)]
pub struct HudText<'a> {
    pub view: Option<&'a PlayerView>,
    pub world: Option<&'a str>,
    pub terrain: Option<&'a str>,
    pub server: &'a str,
    /// The world is drawn behind the HUD.
    pub drawn: bool,
    /// Show the readout over a drawn world too (with the frame statistics).
    pub debug: bool,
    pub crosshair: bool,
}

pub fn draw_hud(
    hud: HudText<'_>,
    scale: &UiScale,
    fonts: &Fonts,
    line_cache: &ruthenium_ui::text::LineCache,
    atlas: Option<&GlyphAtlas>,
    shapes: &mut ShapeList,
    text: &mut TextList,
) {
    let HudText {
        view,
        world,
        terrain,
        server,
        drawn,
        debug,
        crosshair,
    } = hud;
    let (cx, cy) = (scale.width / 2.0, scale.height / 2.0);
    let white = [1.0, 1.0, 1.0, 0.9];
    if crosshair {
        shapes.rounded(
            scale,
            Rect {
                x: cx - 9.0,
                y: cy - 1.0,
                w: 18.0,
                h: 2.0,
            },
            1.0,
            white,
        );
        shapes.rounded(
            scale,
            Rect {
                x: cx - 1.0,
                y: cy - 9.0,
                w: 2.0,
                h: 18.0,
            },
            1.0,
            white,
        );
    }
    let Some(atlas) = atlas else { return };
    // Over a drawn world there is only the crosshair, unless the statistics are on.
    if drawn && !debug {
        return;
    }
    let style = |size: f32, weight| TextStyle {
        size: size * scale.px,
        weight,
        tracking: 0.0,
    };
    let mut lines = vec![(server.to_owned(), style(20.0, Weight::SEMIBOLD))];
    let body = style(16.0, Weight::MEDIUM);
    match view {
        Some(v) => {
            let p = v.position;
            lines.push((
                format!("XYZ: {:.3} / {:.5} / {:.3}", p[0], p[1], p[2]),
                body,
            ));
            lines.push((
                format!("Facing: {:.1} / {:.1}", wrap_degrees(v.y_rot), v.x_rot),
                body,
            ));
            let mut state = vec![format!("Slot {}", v.selected_slot + 1)];
            if v.on_ground {
                state.push("on the ground".into());
            }
            if v.sprinting {
                state.push("sprinting".into());
            }
            if v.flying {
                state.push("flying".into());
            }
            if v.pose != Pose::Standing {
                state.push(format!("{:?}", v.pose).to_lowercase());
            }
            lines.push((state.join(", "), body));
            let mode = match v.game_type {
                0 => "Survival",
                1 => "Creative",
                2 => "Adventure",
                _ => "Spectator",
            };
            let mut status = vec![
                mode.to_owned(),
                format!("health {:.1}", v.health),
                format!("food {}", v.food),
            ];
            for &(id, amplifier, duration) in &v.effects {
                let name = u32::try_from(id)
                    .ok()
                    .and_then(MobEffect::from_id)
                    .map_or("unknown effect", |e| {
                        e.name().trim_start_matches("minecraft:")
                    });
                let time = if duration < 0 {
                    "∞".to_owned()
                } else {
                    format!("{}s", duration / 20)
                };
                status.push(format!("{name} {} ({time})", amplifier + 1));
            }
            lines.push((status.join(", "), body));
            let hand = |s: &str| {
                if s.is_empty() {
                    "empty".to_owned()
                } else {
                    s.trim_start_matches("minecraft:").replace('*', " x")
                }
            };
            let mut hands = format!(
                "Main hand: {}, off hand: {}",
                hand(&v.main_hand),
                hand(&v.off_hand)
            );
            if let Some((h, item, left)) = &v.using {
                let h = if *h == "OFF_HAND" { "off" } else { "main" };
                hands.push_str(&format!(
                    "; using {} ({h} hand, {left} ticks left)",
                    item.trim_start_matches("minecraft:")
                ));
            }
            hands.push_str(&format!(
                "; attack {:.0}%",
                f64::from(v.attack_strength) * 100.0
            ));
            if let Some(([x, y, z], progress)) = v.breaking {
                hands.push_str(&format!(
                    "; breaking {x} {y} {z} {:.0}%",
                    f64::from(progress.min(1.0)) * 100.0
                ));
            }
            lines.push((hands, body));
            lines.push((format!("{} ({} chunks)", v.dimension, v.chunks), body));
            for line in world.into_iter().chain(terrain).flat_map(str::lines) {
                lines.push((line.to_owned(), body));
            }
        }
        None => lines.push(("Joining...".into(), body)),
    }
    // Below the frame statistics, which sit in the same corner.
    let mut y = if debug {
        ruthenium_render::Overlay::BOTTOM + 28.0 * scale.px
    } else {
        36.0 * scale.px
    };
    for (s, st) in &lines {
        let line = line_cache.shape(fonts, s, *st);
        text.line(atlas, &line, 24.0 * scale.px, y, white);
        y += st.size * 1.5;
    }
    if drawn {
        return;
    }
    let hint = line_cache.shape(
        fonts,
        "The world isn't drawn yet. Esc for the menu.",
        style(15.0, Weight::MEDIUM),
    );
    text.line(
        atlas,
        &hint,
        (scale.width * scale.px - hint.width) / 2.0,
        (scale.height - 32.0) * scale.px,
        [1.0, 1.0, 1.0, 0.6],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The camera's partial tick while the level is frozen: the player's goes on, as does
    /// a spectated player's (or what carries one); a spectated mob's stands at 1. The
    /// world's own stands at 1 then.
    #[test]
    fn the_camera_goes_by_its_entitys_partial_tick() {
        let now = Instant::now();
        let mut f = Frame::new(
            now - Duration::from_millis(25),
            Arc::new(ruthenium_sim::environment::Environment::default()),
            Arc::from("minecraft:overworld"),
        );
        f.ms_per_tick = 50.0;
        assert_eq!(camera_partial_tick(&f, now), 0.5);
        f.frozen = true;
        assert_eq!(f.partial_tick(now), 1.0);
        assert_eq!(camera_partial_tick(&f, now), 0.5);
        Arc::make_mut(&mut f.entities).push(EntityRecord {
            id: 5,
            uuid: 5,
            entity_type: 0,
            position: [0.0; 3],
            old_position: [0.0; 3],
            y_rot: 0.0,
            x_rot: 0.0,
            old_rot: (0.0, 0.0),
            on_ground: true,
            pose: 0,
            baby: false,
            age: 0,
            size: [0.6, 1.8],
            eye_height: 1.62,
            flags: 0,
            vehicle: None,
            look: None,
            mob: None,
            avatar: None,
            name: None,
            outline: None,
            leash: None,
        });
        f.camera_entity = Some(5);
        assert_eq!(camera_partial_tick(&f, now), 1.0);
        // It is where the others are drawn, never past its tick; frozen, at its end.
        let motion = |f: &Frame, at| camera_entity(f, f.others_tick(at)).map(|(_, a)| a);
        let late = now + Duration::from_millis(60);
        assert_eq!(motion(&f, now), Some(1.0));
        f.tick_unfrozen.push(5);
        assert_eq!(camera_partial_tick(&f, now), 0.5);
        assert_eq!(camera_partial_tick(&f, late), 1.0);
        assert!((motion(&f, now).unwrap() - 0.35).abs() < 1e-6);
        assert_eq!(motion(&f, late), Some(1.0));
        // One not in the frame: the player's.
        f.tick_unfrozen.clear();
        f.camera_entity = Some(6);
        assert_eq!(camera_partial_tick(&f, now), 0.5);
        assert_eq!(motion(&f, now), None);
    }

    #[test]
    fn wraps_degrees_like_vanilla() {
        assert_eq!(wrap_degrees(190.0), -170.0);
        assert_eq!(wrap_degrees(-180.0), -180.0);
        assert_eq!(wrap_degrees(180.0), -180.0);
        assert_eq!(wrap_degrees(-540.0), -180.0);
        assert_eq!(wrap_degrees(725.0), 5.0);
    }

    #[test]
    fn the_zoom_turns_the_camera_slower_or_smoothly_and_else_as_the_game() {
        let mouse = MouseOptions::DEFAULT;
        let mut g = InGame::default();
        // As the game turns it, to the bit; nothing without motion.
        let game = input::turn_amount(12.5, -3.0, &mouse);
        assert_eq!(g.zoom_turn_amount(12.5, -3.0, 0.016, &mouse), Some(game));
        assert_eq!(g.zoom_turn_amount(0.0, 0.0, 0.016, &mouse), None);
        // Zoomed four times with the slower mouse: a quarter of it.
        g.zoom_set_turn(0.25, false);
        assert_eq!(
            g.zoom_turn_amount(12.5, -3.0, 0.016, &mouse),
            Some((game.0 * 0.25, game.1 * 0.25))
        );
        // The smooth camera: less at first, and on after the mouse stops.
        g.zoom_set_turn(0.25, true);
        let (first, _) = g.zoom_turn_amount(12.5, 0.0, 0.016, &mouse).unwrap();
        assert!(first > 0.0 && first < game.0 * 0.25);
        let (then, _) = g.zoom_turn_amount(0.0, 0.0, 0.016, &mouse).unwrap();
        assert!(then > 0.0);
        // Out of it, the glide is forgotten and the turn is the game's again.
        g.zoom_set_turn(1.0, false);
        assert_eq!(g.zoom_turn_amount(12.5, -3.0, 0.016, &mouse), Some(game));
        assert_eq!(g.zoom_smooth, [SmoothDouble::default(); 2]);
        // The zoom's key, held in the world (C by default).
        assert!(!g.zoom_held());
        g.key(6, true, None);
        assert!(g.zoom_held());
        g.release(None);
        assert!(!g.zoom_held());
    }

    /// Through a spyglass in first person the view turns an eighth as fast; the smooth
    /// camera, which vanilla asks first, is not slowed.
    #[test]
    fn a_spyglass_slows_the_turn() {
        let mouse = MouseOptions::default();
        let mut g = InGame::default();
        let game = input::turn_amount(12.5, -3.0, &mouse);
        g.scope_turn = true;
        let scoped = g.zoom_turn_amount(12.5, -3.0, 0.016, &mouse).unwrap();
        assert_eq!(scoped, input::scope_turn_amount(12.5, -3.0, &mouse));
        assert_eq!(scoped, (game.0 / 8.0, game.1 / 8.0));
        g.zoom_set_turn(1.0, true);
        let smooth = g.zoom_turn_amount(12.5, 0.0, 0.016, &mouse).unwrap();
        let mut fresh = InGame::default();
        fresh.zoom_set_turn(1.0, true);
        assert_eq!(
            fresh.zoom_turn_amount(12.5, 0.0, 0.016, &mouse),
            Some(smooth)
        );
    }

    #[test]
    fn the_trackpad_gets_the_motion_that_turns_the_camera() {
        let mouse = MouseOptions::default();
        let mut g = InGame::default();
        g.enter(None, std::iter::empty());
        // The first motion after the grab is dropped, as the camera drops it.
        g.mouse_moved(50.0, 50.0);
        g.mouse_moved(3.0, -2.0);
        g.mouse_moved(4.0, 1.0);
        g.frame(&mouse, None);
        assert_eq!(g.trackpad_take(), [7.0, -1.0]);
        assert_eq!(g.trackpad_take(), [0.0, 0.0], "taken once");
        // Frames sum until it is taken.
        g.mouse_moved(1.0, 0.0);
        g.frame(&mouse, None);
        g.mouse_moved(1.0, 0.0);
        g.frame(&mouse, None);
        assert_eq!(g.trackpad_take(), [2.0, 0.0]);
        // Out of focus or under a route the camera does not turn, and the pad gets
        // nothing either.
        g.set_focus(false, None);
        g.mouse_moved(5.0, 5.0);
        g.frame(&mouse, None);
        assert_eq!(g.trackpad_take(), [0.0, 0.0]);
        g.set_focus(true, None);
        g.set_scripted();
        g.mouse_moved(5.0, 5.0);
        g.frame(&mouse, None);
        assert_eq!(g.trackpad_take(), [0.0, 0.0]);
    }

    #[test]
    fn hotbar_and_movement_keys_reach_the_input() {
        let mut g = InGame::default();
        g.enter(None, std::iter::empty());
        g.key(26, true, None);
        assert!(g.held.keys(&g.binds).forward);
        g.set_focus(false, None);
        assert!(
            !g.held.keys(&g.binds).forward,
            "focus loss lets go of the keys"
        );
        assert!(!g.should_pause(), "not before half a second");
        g.unfocused_since = Some(Instant::now() - Duration::from_secs(1));
        assert!(g.should_pause());
        g.set_focus(true, None);
        assert!(!g.should_pause());
    }

    #[test]
    fn keys_and_buttons_press_what_is_bound_to_them() {
        let mut b = KeyBinds::DEFAULT;
        let of = |b: &KeyBinds, k| clicks(b, k).collect::<Vec<_>>();
        // The defaults: the buttons attack and use, the number keys pick slots, F swaps.
        assert_eq!(of(&b, Key::Mouse(1)), [Click::Attack]);
        assert_eq!(of(&b, Key::Mouse(3)), [Click::Use]);
        assert_eq!(of(&b, Key::Keyboard(32)), [Click::Hotbar(2)]);
        assert_eq!(of(&b, Key::Keyboard(9)), [Click::SwapHands]);
        assert_eq!(of(&b, Key::Keyboard(26)), []);
        // Q drops, the middle button picks and works the spectator menu (Select On
        // Hotbar), in the bindings' order.
        assert_eq!(of(&b, Key::Keyboard(20)), [Click::Drop]);
        assert_eq!(
            of(&b, Key::Mouse(2)),
            [Click::PickItem, Click::SpectatorHotbar]
        );
        // Rebound: attack on a key, use on a side button, the hotbar on letters, and
        // two bindings on one key both click.
        b.set(Action::Attack, Key::Keyboard(13));
        b.set(Action::Use, Key::Mouse(5));
        b.set(Action::Hotbar1, Key::Keyboard(20));
        b.set(Action::SwapOffhand, Key::Keyboard(20));
        assert_eq!(of(&b, Key::Keyboard(13)), [Click::Attack]);
        assert_eq!(of(&b, Key::Mouse(1)), []);
        assert_eq!(of(&b, Key::Mouse(5)), [Click::Use]);
        assert_eq!(of(&b, Key::Keyboard(30)), []);
        assert_eq!(
            of(&b, Key::Keyboard(20)),
            [Click::Drop, Click::SwapHands, Click::Hotbar(0)]
        );
        // Held, a button walks and a key attacks.
        let mut g = InGame::default();
        b.set(Action::Forward, Key::Mouse(4));
        g.set_binds(&b);
        g.mouse_button(4, true, None);
        g.key(13, true, None);
        assert!(g.held.keys(&g.binds).forward);
        assert!(g.held.action_down(&g.binds, Action::Attack));
        g.mouse_button(4, false, None);
        assert!(!g.held.keys(&g.binds).forward);
        // SDL's unknown key holds nothing, unbound bindings included.
        b.set(Action::Jump, Key::UNBOUND);
        g.set_binds(&b);
        g.key(0, true, None);
        assert!(!g.held.keys(&g.binds).jump);
    }

    #[test]
    fn sneak_and_sprint_toggle_and_come_back_after_a_screen() {
        let mut g = InGame::default();
        // Held, as the keys are.
        assert_eq!(g.toggle_modes(), (false, false));
        g.key(225, true, None);
        assert!(g.keys().shift);
        g.key(225, false, None);
        assert!(!g.keys().shift);
        // Toggled: a press flips it (a repeat too), a release does nothing.
        g.set_toggles(true, false);
        assert_eq!(g.toggle_modes(), (false, true));
        g.set_toggles(false, true);
        assert_eq!(g.toggle_modes(), (true, false));
        g.set_toggles(true, true);
        assert_eq!(g.toggle_modes(), (true, true));
        g.key(225, true, None);
        g.key(225, false, None);
        assert!(g.keys().shift);
        g.key(224, true, None);
        g.key(224, true, None);
        assert!(!g.keys().sprint, "the repeat flipped it back");
        g.key(224, true, None);
        assert!(g.keys().sprint);
        // A screen lets go of them and gives them back when it closes.
        g.release(None);
        assert_eq!((g.keys().shift, g.keys().sprint), (false, false));
        g.enter(None, std::iter::empty());
        assert_eq!((g.keys().shift, g.keys().sprint), (true, true));
        // Losing the focus keeps them; a respawn ends them.
        g.set_focus(false, None);
        assert!(g.keys().shift);
        g.set_focus(true, None);
        g.respawned(None);
        assert_eq!((g.keys().shift, g.keys().sprint), (false, false));
        // Rebound to a button, sneak still toggles, but a screen ends it for good.
        let mut b = KeyBinds::DEFAULT;
        b.set(Action::Sneak, Key::Mouse(4));
        g.set_binds(&b);
        g.mouse_button(4, true, None);
        assert!(g.keys().shift);
        g.release(None);
        g.enter(None, std::iter::empty());
        assert!(!g.keys().shift);
    }

    /// Toggle Attack and Toggle Use (`ToggleKeyMapping` with `toggleAttack`, `toggleUse`):
    /// a press flips them, a screen lets go of them, and only Attack comes back after
    /// it (`shouldRestore`), on a keyboard key.
    #[test]
    fn attack_and_use_toggle_and_only_attack_comes_back_after_a_screen() {
        let mut g = InGame::default();
        // Held, as the buttons are.
        g.mouse_button(1, true, None);
        assert!(g.attack_down());
        g.mouse_button(1, false, None);
        assert!(!g.attack_down());
        g.options_set_toggles(true, true);
        g.mouse_button(1, true, None);
        g.mouse_button(1, false, None);
        g.mouse_button(3, true, None);
        g.mouse_button(3, false, None);
        assert!(g.attack_down() && g.use_down());
        g.mouse_button(3, true, None);
        assert!(!g.use_down(), "a second press stops it");
        // On buttons, a screen ends them.
        g.release(None);
        g.enter(None, std::iter::empty());
        assert!(!g.attack_down() && !g.use_down());
        // On keys, Attack comes back and Use does not.
        let mut b = KeyBinds::DEFAULT;
        b.set(Action::Attack, Key::Keyboard(13));
        b.set(Action::Use, Key::Keyboard(14));
        g.set_binds(&b);
        g.key(13, true, None);
        g.key(14, true, None);
        assert!(g.attack_down() && g.use_down());
        g.release(None);
        assert!(!g.attack_down() && !g.use_down());
        g.enter(None, std::iter::empty());
        assert!(g.attack_down() && !g.use_down());
        // Losing the focus keeps it; a respawn ends it.
        g.set_focus(false, None);
        assert!(g.attack_down());
        g.set_focus(true, None);
        g.respawned(None);
        assert!(!g.attack_down());
        // Off again: held as the keys are.
        g.options_set_toggles(false, false);
        g.key(13, true, None);
        assert!(g.attack_down());
        g.key(13, false, None);
        assert!(!g.attack_down());
    }

    /// `resetToggleKeys` sets every `ToggleKeyMapping` up, held ones too: a respawn with no
    /// screen open (`immediate_respawn`) lets go of a held Attack or Use until its button
    /// is pressed again. A held one on a keyboard key is held again as a screen closes
    /// (`setAll`).
    #[test]
    fn a_respawn_lets_go_of_a_held_attack_until_it_is_pressed_again() {
        let mut g = InGame::default();
        g.mouse_button(1, true, None);
        g.mouse_button(3, true, None);
        assert!(g.attack_down() && g.use_down());
        g.respawned(None);
        assert!(!g.attack_down() && !g.use_down());
        assert!(!g.mod_keys().attack);
        g.mouse_button(1, false, None);
        g.mouse_button(1, true, None);
        assert!(g.attack_down() && !g.use_down());
        let mut b = KeyBinds::DEFAULT;
        b.set(Action::Use, Key::Keyboard(14));
        g.set_binds(&b);
        g.key(14, true, None);
        assert!(g.use_down());
        g.release(None);
        assert!(!g.use_down());
        g.enter(None, [Key::Keyboard(14)].into_iter());
        assert_eq!(g.use_down(), !cfg!(target_os = "macos"));
        // A button is not read again.
        g.release(None);
        g.enter(None, [Key::Mouse(1)].into_iter());
        assert!(!g.attack_down());
    }

    #[test]
    fn the_world_coming_back_holds_the_keys_held_meanwhile() {
        let mut g = InGame::default();
        g.key(26, true, None);
        g.mouse_button(3, true, None);
        g.release(None);
        assert!(!g.held.keys(&g.binds).forward);
        // `KeyMapping.setAll`: keyboard keys only, not the buttons.
        g.enter(
            None,
            [Key::Keyboard(26), Key::Mouse(3), Key::UNBOUND].into_iter(),
        );
        let held = g.held.keys(&g.binds);
        assert_eq!(held.forward, !cfg!(target_os = "macos"));
        assert!(!g.held.action_down(&g.binds, Action::Use));
        assert!(!g.held.is_down(Key::UNBOUND));
    }
}
