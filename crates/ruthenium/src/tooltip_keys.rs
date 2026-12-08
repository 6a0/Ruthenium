//! The debug keys for advanced tooltips and for reloading the resource packs
//! (`KeyboardHandler.handleDebugKeys`: the debug modifier held, F3, and the key bound to
//! Advanced Tooltips, H, or to Reload Resource Packs, T).

use ruthenium_sim::keybinds::{Action, Key, KeyBinds};

/// Which of the debug keys was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DebugKey {
    #[default]
    AdvancedTooltips,
    ReloadResourcePacks,
    /// F3 + G.
    ShowChunkBorders,
    /// F3 + F4.
    SwitchGameMode,
}

/// Whether the debug modifier is held, and the debug key last pressed.
#[derive(Debug, Default)]
pub struct TooltipKeys {
    modifier: bool,
    pressed: DebugKey,
}

impl TooltipKeys {
    /// A key went down or up. Whether it is one of the debug keys ([`Self::pressed`]
    /// says which): its key pressed while the debug modifier is held (and no key is being
    /// bound).
    pub fn key(&mut self, binds: &KeyBinds, capturing: bool, key: Key, down: bool) -> bool {
        if binds.matches(Action::DebugModifier, key) {
            self.modifier = down;
            return false;
        }
        if !down || !self.modifier || capturing {
            return false;
        }
        // (In `handleDebugKeys`' order: Advanced Tooltips is looked at first.)
        self.pressed = if binds.matches(Action::DebugShowChunkBorders, key) {
            DebugKey::ShowChunkBorders
        } else if binds.matches(Action::DebugShowAdvancedTooltips, key) {
            DebugKey::AdvancedTooltips
        } else if binds.matches(Action::DebugSwitchGameMode, key) {
            DebugKey::SwitchGameMode
        } else if binds.matches(Action::DebugReloadResourcePacks, key) {
            DebugKey::ReloadResourcePacks
        } else {
            return false;
        };
        true
    }

    /// The debug key [`Self::key`] last said was pressed.
    pub fn pressed(&self) -> DebugKey {
        self.pressed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_counts_only_with_the_modifier_held() {
        let binds = KeyBinds::DEFAULT;
        let modifier = binds.get(Action::DebugModifier);
        let key = binds.get(Action::DebugShowAdvancedTooltips);
        let mut keys = TooltipKeys::default();
        // Alone, it is any key.
        assert!(!keys.key(&binds, false, key, true));
        assert!(!keys.key(&binds, false, key, false));
        // With the modifier held: on its press, not its release, and not while a key
        // is being bound.
        assert!(!keys.key(&binds, false, modifier, true));
        assert!(keys.key(&binds, false, key, true));
        assert!(!keys.key(&binds, false, key, false));
        assert!(!keys.key(&binds, true, key, true));
        assert!(keys.key(&binds, false, key, true));
        // Another key does nothing, and the modifier let go ends it.
        assert!(!keys.key(&binds, false, binds.get(Action::Jump), true));
        assert!(!keys.key(&binds, false, modifier, false));
        assert!(!keys.key(&binds, false, key, true));
        // An unbound key is never pressed.
        let mut unbound = KeyBinds::DEFAULT;
        unbound.set(Action::DebugShowAdvancedTooltips, Key::UNBOUND);
        assert!(!keys.key(&unbound, false, modifier, true));
        assert!(!keys.key(&unbound, false, Key::UNBOUND, true));
    }

    #[test]
    fn the_reload_key_counts_with_the_modifier_held() {
        let binds = KeyBinds::DEFAULT;
        let modifier = binds.get(Action::DebugModifier);
        let reload = binds.get(Action::DebugReloadResourcePacks);
        let tooltips = binds.get(Action::DebugShowAdvancedTooltips);
        let mut keys = TooltipKeys::default();
        assert!(!keys.key(&binds, false, reload, true));
        assert!(!keys.key(&binds, false, modifier, true));
        assert!(keys.key(&binds, false, reload, true));
        assert_eq!(keys.pressed(), DebugKey::ReloadResourcePacks);
        assert!(keys.key(&binds, false, tooltips, true));
        assert_eq!(keys.pressed(), DebugKey::AdvancedTooltips);
        assert!(!keys.key(&binds, true, reload, true));
    }

    #[test]
    fn the_chunk_borders_and_game_mode_switcher_keys_count_with_the_modifier_held() {
        let binds = KeyBinds::DEFAULT;
        let modifier = binds.get(Action::DebugModifier);
        let borders = binds.get(Action::DebugShowChunkBorders);
        let switcher = binds.get(Action::DebugSwitchGameMode);
        let mut keys = TooltipKeys::default();
        assert!(!keys.key(&binds, false, borders, true));
        assert!(!keys.key(&binds, false, switcher, true));
        assert!(!keys.key(&binds, false, modifier, true));
        assert!(keys.key(&binds, false, borders, true));
        assert_eq!(keys.pressed(), DebugKey::ShowChunkBorders);
        assert!(keys.key(&binds, false, switcher, true));
        assert_eq!(keys.pressed(), DebugKey::SwitchGameMode);
        assert!(!keys.key(&binds, false, switcher, false));
        assert!(!keys.key(&binds, true, switcher, true));
    }
}
