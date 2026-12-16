//! F3 + G's chunk borders and F3 + F4's game mode switcher
//! (`KeyboardHandler.handleDebugKeys`, `GameModeSwitcherScreen`): the keys, the screen
//! over the world, and what the renderer is told of both each frame.

use ruthenium_data::v26_3::registries::Item;
use ruthenium_render::Renderer;
use ruthenium_sim::game_mode_switcher::{GameModeIcon, GameModeSwitcher, may_switch};
use ruthenium_sim::input::Key;
use ruthenium_sim::item::Stack;
use ruthenium_sim::keybinds::Action;
use ruthenium_ui::hud::GameModeSwitcherView;

use super::{Menu, SCANCODE_ESCAPE, Screen};

impl Menu {
    /// A debug key did something: the frame stats the modifier's press flipped go
    /// back (`undo`: it was a real key's, and the debug screen's key is the
    /// modifier's), as vanilla's debug screen stays as it is when its key was held for
    /// another.
    fn game_mode_switcher_undo_stats(&mut self, undo: bool) {
        let binds = self.binds();
        if undo && binds.get(Action::DebugOverlay) == binds.get(Action::DebugModifier) {
            self.toggle_frame_stats();
        }
    }

    /// F3 + G (`KeyboardHandler.java:214`): with a player whose debug info the server
    /// has not reduced, the chunk borders are toggled and the chat says so.
    pub fn debug_chunk_borders(&mut self, undo: bool) {
        let Some(frame) = self.session.as_ref().and_then(|s| s.scene().frame()) else {
            return;
        };
        if frame.hud.reduced_debug_info {
            return;
        }
        self.game_mode_switcher_undo_stats(undo);
        let on = self
            .chunk_borders
            .toggle(self.settings.settings.frame_stats);
        if let Some(s) = &self.session {
            s.game_mode_switcher_feedback(if on {
                "debug.chunk_boundaries.on"
            } else {
                "debug.chunk_boundaries.off"
            });
        }
    }

    /// F3 + F4 (`KeyboardHandler.java:248`): in the world with no screen open, the
    /// switcher opens for an operator, else the chat says it can't. Over the switcher
    /// its own F4 has picked the next already ([`Self::game_mode_switcher_screen_key`]
    /// is not handed this press: here it does the same).
    pub fn game_mode_switcher_key(&mut self, undo: bool) {
        if let Screen::GameModeSwitcher(s) = &mut self.screen {
            s.next();
            return;
        }
        if !matches!(self.screen, Screen::Game) {
            return;
        }
        let Some(frame) = self.session.as_ref().and_then(|s| s.scene().frame()) else {
            return;
        };
        self.game_mode_switcher_undo_stats(undo);
        let p = &frame.player;
        if may_switch(p.permission_level) {
            self.game.release(self.session.as_ref());
            let switcher = GameModeSwitcher::new(p.game_type, p.previous_game_type);
            self.screen = Screen::GameModeSwitcher(Box::new(switcher));
        } else if let Some(s) = &self.session {
            s.game_mode_switcher_feedback("debug.gamemodes.error");
        }
    }

    /// A key over the switcher (`GameModeSwitcherScreen.keyPressed`, `keyReleased`):
    /// its F4 picks the next, letting go of the debug modifier asks for the picked game
    /// mode and closes it, and Escape closes it (`Screen.keyPressed`).
    pub(super) fn game_mode_switcher_screen_key(&mut self, scancode: u32, down: bool) {
        let key = Key::scancode(scancode);
        let binds = self.binds();
        let (next, modifier) = (
            binds.matches(Action::DebugSwitchGameMode, key),
            binds.matches(Action::DebugModifier, key),
        );
        let Screen::GameModeSwitcher(s) = &mut self.screen else {
            return;
        };
        if down && next {
            s.next();
        } else if !down && modifier {
            let to = s.selected();
            if let Some(session) = &self.session {
                session.game_mode_switcher_switch(to.game_type());
            }
            self.enter_game();
        } else if down && scancode == SCANCODE_ESCAPE {
            self.enter_game();
        }
    }

    /// Whether the debug screen's 3D crosshair shows in place of the crosshair
    /// (`render3dCrosshair` and `Hud.extractCrosshair`): its entry is on while the
    /// debug screen is (the default profile's `IN_OVERLAY`; the debug screen is the frame
    /// stats here) and the server has not reduced the debug info (`isAllowed`), with
    /// the camera in the eyes and the HUD shown.
    pub(super) fn debug_crosshair(&self) -> bool {
        let Some(frame) = self.session.as_ref().and_then(|s| s.scene().frame()) else {
            return false;
        };
        self.settings.settings.frame_stats
            && !frame.hud.reduced_debug_info
            && frame.camera_type.is_first_person()
            && self.hud
    }

    /// The frame's part: whether the renderer draws the chunk borders, and the switcher
    /// with the pointer's pick.
    pub(super) fn game_mode_switcher_frame(
        &mut self,
        renderer: &mut Renderer,
        frame: Option<&ruthenium_sim::scene::Frame>,
    ) {
        let reduced = frame.is_none_or(|f| f.hud.reduced_debug_info);
        let overlay = self.settings.settings.frame_stats;
        renderer.set_chunk_borders(self.chunk_borders.shown(overlay, reduced));
        renderer.set_debug_crosshair(self.debug_crosshair());
        if !matches!(self.screen, Screen::GameModeSwitcher(_)) {
            if self.game_mode_switcher_shown {
                renderer.set_game_mode_switcher(None);
                self.game_mode_switcher_shown = false;
            }
            return;
        }
        let pointer = self.gui_pointer();
        let Screen::GameModeSwitcher(s) = &mut self.screen else {
            return;
        };
        if let Some(p) = pointer {
            // (`Gui`'s whole units: the pointer's `(int)`.)
            s.pointer((p.x.floor() as i32, p.y.floor() as i32), p.width, p.height);
        }
        let selected = s.selected();
        if self.game_mode_switcher_icons.is_none() {
            self.game_mode_switcher_icons = self.game_mode_switcher_stacks();
        }
        let icons = self.game_mode_switcher_icons.clone().unwrap_or_default();
        renderer.set_game_mode_switcher(Some(GameModeSwitcherView { selected, icons }));
        self.game_mode_switcher_shown = true;
    }

    /// The items the switcher's slots show (`renderStack`), once the game's data is
    /// there.
    fn game_mode_switcher_stacks(&mut self) -> Option<[Stack; 4]> {
        let data = self.joiner.as_mut()?.data_if_ready()?;
        let items = &data.physics.as_ref()?.items;
        let stack = |icon: GameModeIcon| {
            Item::from_name(icon.item())
                .map_or_else(Stack::empty, |i| items.new_stack(i.id() as i32, 1))
        };
        Some(GameModeIcon::ALL.map(stack))
    }
}
