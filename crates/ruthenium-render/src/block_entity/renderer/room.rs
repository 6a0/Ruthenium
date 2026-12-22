//! Room in a texture table of few slots (`TextureTable::few_slots`): the pictures made
//! when they are first drawn (mobs', chests', armour's, trims') go again once nothing has
//! drawn them for a while and something else waits for a slot.
//!
//! What draws a picture remembers its texture in caches, so whether it is still drawn is
//! not known from frame to frame. It is found out when it matters: with room wanted, the
//! caches are emptied once, every picture looked up from then on is noted ([`Room::note`]),
//! and after [`UNWANTED`] frames those that were not go.

use std::cell::RefCell;
use std::collections::HashSet;

use ruthenium_gpu::{TextureId, TextureTable};

use super::BlockEntityRenderer;

/// Frames a picture is not drawn in before it makes room for one that waits.
const UNWANTED: u32 = 120;
/// Frames before pictures are watched again when all of them were drawn.
const PAUSE: u32 = 600;
/// Frames after [`BlockEntityRenderer::make_room`] in which no picture is made: what made
/// room for a reload is not taken back before the reload has it.
const HELD_BACK: u32 = 30;

/// What a frame has to do for the pictures being watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watch {
    Nothing,
    /// The caches are to be emptied, so that what is drawn is looked up again.
    Begins,
    /// The pictures not noted since are to go.
    Ends,
}

/// See the module docs.
#[derive(Debug, Default)]
pub(super) struct Room {
    /// Something waits for a slot.
    wanted: bool,
    /// Frames left of the watch (0: none).
    watching: u32,
    /// Frames left before the next one.
    pause: u32,
    /// Frames left in which nothing is made.
    held: u32,
    /// The pictures looked up during the watch.
    drawn: RefCell<HashSet<TextureId>>,
    /// Raised when whoever remembers a picture's texture has to look it up again.
    revision: u64,
}

impl Room {
    /// Notes that a picture was looked up to be drawn.
    pub fn note(&self, id: TextureId) {
        if self.watching > 0 {
            self.drawn.borrow_mut().insert(id);
        }
    }

    /// Something waits for a slot.
    pub fn want(&mut self) {
        self.wanted = true;
    }

    /// Whether nothing is to be made for now.
    pub fn held(&self) -> bool {
        self.held > 0
    }

    /// What is remembered of the pictures is to be looked up again.
    fn look_again(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Once a frame, before anything is made or looked up in it.
    fn step(&mut self) -> Watch {
        self.held = self.held.saturating_sub(1);
        if self.watching > 0 {
            self.watching -= 1;
            return if self.watching == 0 {
                Watch::Ends
            } else {
                Watch::Nothing
            };
        }
        self.pause = self.pause.saturating_sub(1);
        if self.pause > 0 || !std::mem::take(&mut self.wanted) {
            return Watch::Nothing;
        }
        self.drawn.get_mut().clear();
        self.look_again();
        self.watching = UNWANTED;
        Watch::Begins
    }
}

impl BlockEntityRenderer {
    /// Whoever keeps item models or their pictures' textures from frame to frame outside
    /// of here (the HUD) gathers them again when this changes: a picture that goes unnoted
    /// in a watch is let go of.
    pub(crate) fn pictures_revision(&self) -> u64 {
        self.room.revision
    }

    /// A frame's step of the watch, before the frame makes any picture.
    pub(super) fn watch_pictures(&mut self, textures: &mut TextureTable) {
        match self.room.step() {
            Watch::Nothing => {}
            Watch::Begins => {
                // What waits and is still drawn is asked for again.
                self.mob_textures_wanted.get_mut().clear();
                self.trims.watch();
                self.pending_texture_arrival = true;
            }
            Watch::Ends => {
                let drawn = std::mem::take(self.room.drawn.get_mut());
                let mut gone = self.trims.let_go_unwatched();
                // (A roomy table's are not all made again.)
                if self.few_slots {
                    gone += self.let_go_pictures(textures, |id| !drawn.contains(&id));
                }
                if gone == 0 {
                    self.room.pause = PAUSE;
                }
            }
        }
    }

    /// Lets go of textures that are made again when next wanted, to make room in a full
    /// texture table, and says how many: skins and capes that are textures of their own,
    /// trims, and on a table of few slots the pictures made on demand.
    pub(crate) fn make_room(&mut self, textures: &mut TextureTable) -> usize {
        let own = |id: Option<TextureId>, _| id.is_some_and(|id| !id.is_cell());
        let mut gone = self.skins.let_go(textures) + self.trims.let_go(own);
        gone += self.maps.let_go_unused(textures);
        let trims = self.trims.take_gone();
        self.drop_trims(textures, trims);
        if self.few_slots {
            gone += self.let_go_pictures(textures, |_| true);
        }
        if gone > 0 {
            self.room.held = HELD_BACK;
        }
        gone
    }

    /// Lets go of the pictures made on demand that `goes` says, wherever they are
    /// remembered, and says how many. Before anything is gathered in a frame.
    fn let_go_pictures(
        &mut self,
        textures: &mut TextureTable,
        goes: impl Fn(TextureId) -> bool,
    ) -> usize {
        let mut gone = HashSet::new();
        self.textures.retain(|_, id| {
            let goes = goes(*id);
            if goes {
                gone.insert(*id);
            }
            !goes
        });
        if gone.is_empty() {
            return 0;
        }
        let chests = self.chests.iter_mut().flatten().flatten();
        for place in chests.chain(&mut self.shulkers).chain(&mut self.skulls) {
            if place.is_some_and(|(id, _)| gone.contains(&id)) {
                *place = None;
            }
        }
        self.skins.forget_defaults(&gone);
        for &id in &gone {
            self.armour_alphas.remove(&id);
            self.wind_frames.remove(&id);
            textures.destroy(id);
        }
        // (The caches that remember them are emptied as the frame's gathering begins.)
        self.banner_pictures = None;
        self.pending_texture_arrival = true;
        self.room.look_again();
        gone.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(room: &mut Room, frames: u32) -> Vec<Watch> {
        (0..frames)
            .map(|_| room.step())
            .filter(|w| *w != Watch::Nothing)
            .collect()
    }

    /// Pictures are watched only while something waits for a slot, and what is looked up
    /// meanwhile is what stays.
    #[test]
    fn pictures_are_watched_when_room_is_wanted() {
        let mut room = Room::default();
        let (one, two) = (TextureId::MISSING, TextureId::MISSING.cell(1, false));
        assert!(steps(&mut room, 1000).is_empty());
        room.note(one);
        assert!(
            room.drawn.get_mut().is_empty(),
            "nothing is noted unwatched"
        );
        let before = room.revision;
        room.want();
        assert_eq!(room.step(), Watch::Begins);
        assert_ne!(
            room.revision, before,
            "what is remembered is looked up again"
        );
        room.note(two);
        room.want();
        assert!(steps(&mut room, UNWANTED - 1).is_empty());
        assert_eq!(room.step(), Watch::Ends);
        let drawn = room.drawn.get_mut();
        assert!(drawn.contains(&two) && !drawn.contains(&one));
        // Still wanted: the next watch begins, with nothing noted.
        assert_eq!(room.step(), Watch::Begins);
        assert!(room.drawn.get_mut().is_empty());
        // One that let nothing go is not followed by another at once.
        assert_eq!(steps(&mut room, UNWANTED), [Watch::Ends]);
        room.pause = PAUSE;
        room.want();
        assert!(steps(&mut room, PAUSE - 1).is_empty());
        assert_eq!(room.step(), Watch::Begins);
    }
}
