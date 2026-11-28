//! The debug key for advanced tooltips (`KeyboardHandler.handleDebugKeys`: the debug
//! modifier held, F3, and the key bound to Advanced Tooltips, H).

use ruthenium_sim::keybinds::{Action, Key, KeyBinds};

/// Whether the debug modifier is held.
#[derive(Debug, Default)]
pub struct TooltipKeys {
    modifier: bool,
}

impl TooltipKeys {
    /// A key went down or up. Whether it flips Advanced Tooltips: its key pressed while
    /// the debug modifier is held (and no key is being bound).
    pub fn key(&mut self, binds: &KeyBinds, capturing: bool, key: Key, down: bool) -> bool {
        if binds.matches(Action::DebugModifier, key) {
            self.modifier = down;
            return false;
        }
        down && self.modifier && !capturing && binds.matches(Action::DebugShowAdvancedTooltips, key)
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
}
