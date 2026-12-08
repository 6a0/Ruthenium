//! The game mode switcher (F3 + F4, `GameModeSwitcherScreen`): four icons, the debug
//! key's F4 picking the next while the debug modifier is held, the pointer picking the
//! one it is over once it moves, and letting go of the modifier asking the server for
//! the picked game mode (`ServerboundChangeGameModePacket`), as an operator may.

use ruthenium_protocol::packets::play;

/// `Permissions.COMMANDS_GAMEMASTER`: the operator level `/gamemode` needs
/// (`GameModeCommand.PERMISSION_CHECK`), and so the switcher.
pub const GAMEMASTER: i32 = 2;

/// The width of a slot with the gap after it (`SLOT_AREA_PADDED`), and the slot's own
/// (`SLOT_AREA`), in GUI units.
pub const SLOT_PADDED: i32 = 31;
pub const SLOT: i32 = 26;
/// The four slots side by side, without the last gap (`ALL_SLOTS_WIDTH`).
pub const ALL_SLOTS_WIDTH: i32 = 4 * SLOT_PADDED - 5;

/// One of the switcher's icons (`GameModeSwitcherScreen.GameModeIcon`), in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameModeIcon {
    Creative,
    Survival,
    Adventure,
    Spectator,
}

impl GameModeIcon {
    /// In the order they are shown (`VALUES`).
    pub const ALL: [GameModeIcon; 4] = [
        GameModeIcon::Creative,
        GameModeIcon::Survival,
        GameModeIcon::Adventure,
        GameModeIcon::Spectator,
    ];

    /// `getFromGameType` (an unknown id is survival, as `GameType.byId` reads it).
    pub fn of(game_type: i32) -> GameModeIcon {
        match game_type {
            play::CREATIVE => GameModeIcon::Creative,
            play::ADVENTURE => GameModeIcon::Adventure,
            play::SPECTATOR => GameModeIcon::Spectator,
            _ => GameModeIcon::Survival,
        }
    }

    /// The game mode it asks for (`mode`).
    pub fn game_type(self) -> i32 {
        match self {
            GameModeIcon::Creative => play::CREATIVE,
            GameModeIcon::Survival => play::SURVIVAL,
            GameModeIcon::Adventure => play::ADVENTURE,
            GameModeIcon::Spectator => play::SPECTATOR,
        }
    }

    /// `getNext`: the one after it, round to the first.
    pub fn next(self) -> GameModeIcon {
        match self {
            GameModeIcon::Creative => GameModeIcon::Survival,
            GameModeIcon::Survival => GameModeIcon::Adventure,
            GameModeIcon::Adventure => GameModeIcon::Spectator,
            GameModeIcon::Spectator => GameModeIcon::Creative,
        }
    }

    /// Its name's translation key (`name`).
    pub fn name_key(self) -> &'static str {
        match self {
            GameModeIcon::Creative => "gameMode.creative",
            GameModeIcon::Survival => "gameMode.survival",
            GameModeIcon::Adventure => "gameMode.adventure",
            GameModeIcon::Spectator => "gameMode.spectator",
        }
    }

    /// The item its slot shows (`renderStack`).
    pub fn item(self) -> &'static str {
        match self {
            GameModeIcon::Creative => "minecraft:grass_block",
            GameModeIcon::Survival => "minecraft:iron_sword",
            GameModeIcon::Adventure => "minecraft:buried_treasure_map",
            GameModeIcon::Spectator => "minecraft:ender_eye",
        }
    }

    /// Its place among [`Self::ALL`].
    pub fn index(self) -> usize {
        self as usize
    }
}

/// Whether an operator of `permission_level` may switch game modes: the switcher
/// opens, and its choice is sent (`GameModeCommand.PERMISSION_CHECK`).
pub fn may_switch(permission_level: i32) -> bool {
    permission_level >= GAMEMASTER
}

/// Where the slot of the icon at `index` is, on a GUI `width` by `height` units
/// (`init`): the row's middle at the middle, a slot's padded width apart.
pub fn slot_at(index: usize, width: i32, height: i32) -> (i32, i32) {
    (
        width / 2 - ALL_SLOTS_WIDTH / 2 + index as i32 * SLOT_PADDED,
        height / 2 - SLOT_PADDED,
    )
}

/// `switchToHoveredGameMode`: the game mode to ask the server for, if any: not the one
/// the player is in, and only for an operator.
pub fn switch_to(to: GameModeIcon, game_type: i32, permission_level: i32) -> Option<i32> {
    (to != GameModeIcon::of(game_type) && may_switch(permission_level)).then(|| to.game_type())
}

/// The switcher while it is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameModeSwitcher {
    /// What it opened on (`previousHovered`).
    first: GameModeIcon,
    /// What is picked (`currentlyHovered`).
    current: GameModeIcon,
    /// Where the pointer was when it was first seen since it opened or F4 was last
    /// pressed (`firstMouseX`, `firstMouseY`): until it leaves there, it picks nothing.
    first_mouse: Option<(i32, i32)>,
}

impl GameModeSwitcher {
    /// Opened by a player in `game_type` who was in `previous` before
    /// (`getDefaultSelected`): the previous game mode is picked, else creative, or
    /// survival for a player in creative.
    pub fn new(game_type: i32, previous: Option<i32>) -> GameModeSwitcher {
        let first = match previous {
            Some(p) => GameModeIcon::of(p),
            None if game_type == play::CREATIVE => GameModeIcon::Survival,
            None => GameModeIcon::Creative,
        };
        GameModeSwitcher {
            first,
            current: first,
            first_mouse: None,
        }
    }

    /// What is picked.
    pub fn selected(&self) -> GameModeIcon {
        self.current
    }

    /// The debug key's F4 (`keyPressed`): the next one, and the pointer picks nothing
    /// until it moves again.
    pub fn next(&mut self) {
        self.first_mouse = None;
        self.current = self.current.next();
    }

    /// The pointer at `mouse` (GUI units) on a GUI `width` by `height`, each frame
    /// (`extractRenderState`): once it has moved from where it was first seen, the
    /// slot it is over is picked.
    pub fn pointer(&mut self, mouse: (i32, i32), width: i32, height: i32) {
        let first = *self.first_mouse.get_or_insert(mouse);
        if first == mouse {
            return;
        }
        for icon in GameModeIcon::ALL {
            let (x, y) = slot_at(icon.index(), width, height);
            // (`AbstractWidget.isMouseOver`.)
            let (mx, my) = mouse;
            if mx >= x && my >= y && mx < x + SLOT && my < y + SLOT {
                self.current = icon;
            }
        }
    }

    /// The screen made anew (`init`, as on a resize): what it opened on is picked again.
    pub fn reset(&mut self) {
        self.current = self.first;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_opens_on_the_previous_game_mode_or_else_creative_or_survival() {
        let s = GameModeSwitcher::new(play::SURVIVAL, Some(play::SPECTATOR));
        assert_eq!(s.selected(), GameModeIcon::Spectator);
        let s = GameModeSwitcher::new(play::SURVIVAL, None);
        assert_eq!(s.selected(), GameModeIcon::Creative);
        let s = GameModeSwitcher::new(play::ADVENTURE, None);
        assert_eq!(s.selected(), GameModeIcon::Creative);
        let s = GameModeSwitcher::new(play::CREATIVE, None);
        assert_eq!(s.selected(), GameModeIcon::Survival);
        // (Even should the previous be the one the player is in.)
        let s = GameModeSwitcher::new(play::CREATIVE, Some(play::CREATIVE));
        assert_eq!(s.selected(), GameModeIcon::Creative);
    }

    #[test]
    fn f4_cycles_creative_survival_adventure_spectator_and_round() {
        let mut s = GameModeSwitcher::new(play::SURVIVAL, None);
        let mut seen = Vec::new();
        for _ in 0..5 {
            seen.push(s.selected());
            s.next();
        }
        use GameModeIcon::*;
        assert_eq!(seen, [Creative, Survival, Adventure, Spectator, Creative]);
        for icon in GameModeIcon::ALL {
            assert_eq!(GameModeIcon::of(icon.game_type()), icon);
            assert_eq!(GameModeIcon::ALL[icon.index()], icon);
        }
        assert_eq!(GameModeIcon::of(7), Survival);
    }

    #[test]
    fn the_pointer_picks_the_slot_it_is_over_once_it_moves() {
        let (w, h) = (427, 240);
        let mut s = GameModeSwitcher::new(play::SURVIVAL, None);
        // The slots: 26 wide, 31 apart, the row centred, 31 above the middle.
        assert_eq!(slot_at(0, w, h), (213 - 59, 89));
        assert_eq!(slot_at(3, w, h), (213 - 59 + 93, 89));
        let (x3, y3) = slot_at(3, w, h);
        // Where it first is, it picks nothing, even over a slot.
        s.pointer((x3 + 1, y3 + 1), w, h);
        assert_eq!(s.selected(), GameModeIcon::Creative);
        s.pointer((x3 + 2, y3 + 1), w, h);
        assert_eq!(s.selected(), GameModeIcon::Spectator);
        // Between slots and off them, the pick stays.
        s.pointer((x3 - 2, y3 + 1), w, h);
        assert_eq!(s.selected(), GameModeIcon::Spectator);
        s.pointer((x3 + SLOT, y3), w, h);
        assert_eq!(s.selected(), GameModeIcon::Spectator);
        // F4 goes on from it, and the still pointer picks nothing until it moves.
        let (x1, y1) = slot_at(1, w, h);
        s.pointer((x1, y1), w, h);
        assert_eq!(s.selected(), GameModeIcon::Survival);
        s.next();
        s.pointer((x1, y1), w, h);
        assert_eq!(s.selected(), GameModeIcon::Adventure);
        s.pointer((x1, y1 + SLOT - 1), w, h);
        assert_eq!(s.selected(), GameModeIcon::Survival);
        s.reset();
        assert_eq!(s.selected(), GameModeIcon::Creative);
    }

    #[test]
    fn letting_go_asks_for_another_game_mode_as_an_operator_only() {
        use GameModeIcon::*;
        assert_eq!(switch_to(Creative, play::SURVIVAL, 2), Some(play::CREATIVE));
        assert_eq!(
            switch_to(Spectator, play::CREATIVE, 4),
            Some(play::SPECTATOR)
        );
        assert_eq!(
            switch_to(Adventure, play::SURVIVAL, 2),
            Some(play::ADVENTURE)
        );
        assert_eq!(
            switch_to(Survival, play::ADVENTURE, 3),
            Some(play::SURVIVAL)
        );
        // Not the one the player is in, and not below level 2.
        assert_eq!(switch_to(Survival, play::SURVIVAL, 4), None);
        assert_eq!(switch_to(Creative, play::SURVIVAL, 1), None);
        assert_eq!(switch_to(Creative, play::SURVIVAL, 0), None);
        assert!(may_switch(2) && !may_switch(1));
    }
}
