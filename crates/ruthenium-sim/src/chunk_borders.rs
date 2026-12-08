//! Whether F3 + G's chunk borders show (`DebugScreenEntries.CHUNK_BORDERS` in the
//! debug screen's entries, `DebugScreenEntryList`): the key's toggle, which with the
//! debug screen up shows them only while it is up, and the reduced debug info that
//! hides them.

/// An entry's status (`DebugScreenEntryStatus`); none until it is first toggled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugEntryStatus {
    Never,
    /// Shown while the debug screen is up.
    InOverlay,
    AlwaysOn,
}

/// The chunk borders' entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChunkBorders {
    status: Option<DebugEntryStatus>,
}

impl ChunkBorders {
    /// `toggleStatus`, with the debug screen up or not: whether they show now.
    pub fn toggle(&mut self, overlay: bool) -> bool {
        use DebugEntryStatus::*;
        let (status, shown) = match self.status {
            Some(AlwaysOn) => (Never, false),
            Some(InOverlay) if overlay => (Never, false),
            Some(InOverlay) => (AlwaysOn, true),
            Some(Never) if overlay => (InOverlay, true),
            Some(Never) | None => (AlwaysOn, true),
        };
        self.status = Some(status);
        shown
    }

    /// Whether they are drawn (`isCurrentlyEnabled`): on, or on while the debug screen
    /// is and it is up, and the server has not reduced the debug info (`isAllowed`).
    pub fn shown(&self, overlay: bool, reduced_debug_info: bool) -> bool {
        let on = match self.status {
            Some(DebugEntryStatus::AlwaysOn) => true,
            Some(DebugEntryStatus::InOverlay) => overlay,
            _ => false,
        };
        on && !reduced_debug_info
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_toggles_them_and_with_the_debug_screen_up_ties_them_to_it() {
        let mut b = ChunkBorders::default();
        assert!(!b.shown(false, false));
        // Without the debug screen: on, off, on.
        assert!(b.toggle(false));
        assert!(b.shown(false, false) && b.shown(true, false));
        assert!(!b.toggle(false));
        assert!(!b.shown(false, false) && !b.shown(true, false));
        // Off, toggled with it up: shown only while it is.
        assert!(b.toggle(true));
        assert!(b.shown(true, false) && !b.shown(false, false));
        // Then toggled with it down: on for good; with it up: off.
        assert!(b.toggle(false));
        assert!(b.shown(false, false));
        let mut c = b;
        assert!(!c.toggle(true));
        // Never toggled, it is on for good, the debug screen up or not.
        let mut d = ChunkBorders::default();
        assert!(d.toggle(true));
        assert!(d.shown(false, false));
        assert!(!d.toggle(true));
        assert!(!d.shown(true, false));
        // Off with the screen up: on while it is up; toggled again with it up: off.
        assert!(d.toggle(true));
        assert!(!d.toggle(true));
        // Reduced debug info hides them.
        assert!(!b.shown(false, true) && !b.shown(true, true));
    }
}
