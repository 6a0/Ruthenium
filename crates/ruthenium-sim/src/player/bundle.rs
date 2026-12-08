//! A bundle in use throws its contents out, one stack at a time (`BundleItem.onUseTick`,
//! BundleItem.java:219). Vanilla's client runs it too: the stack in the hand loses its
//! stacks as the server's does, the remove sound is heard at once, the main hand swings
//! (`LivingEntity.drop` with `Prediction.PREDICTED`) and the level's random is drawn for
//! the drop sound the server plays. The item entities and the stat are the server's.
//!
//! The first stack goes on the use's first tick; the next ones every second tick once ten
//! more have gone (ticks left below 190 and even), until the bundle is empty. The use lasts
//! 200 ticks (`getUseDuration`); the server finishes it.

use super::LocalPlayer;
use crate::inventory::Hand;
use crate::item::{Class, Items};
use crate::menu::bundle::Contents;
use crate::sound::PlayerSound;

/// `BundleItem.getUseDuration`.
pub const BUNDLE_USE_DURATION: i32 = 200;
/// `TICKS_AFTER_FIRST_THROW` and `TICKS_BETWEEN_THROWS`.
const TICKS_AFTER_FIRST_THROW: i32 = 10;
const TICKS_BETWEEN_THROWS: i32 = 2;

/// `BundleItem.onUseTick`'s rule: whether a use with `ticks_remaining` left (before this
/// tick counts down) throws a stack out. Java's `%` keeps the sign, as Rust's does: past
/// the end (the client never finishes the use itself) the even ticks still throw.
pub fn bundle_drops_on(ticks_remaining: i32) -> bool {
    ticks_remaining == BUNDLE_USE_DURATION
        || ticks_remaining < BUNDLE_USE_DURATION - TICKS_AFTER_FIRST_THROW
            && ticks_remaining % TICKS_BETWEEN_THROWS == 0
}

impl LocalPlayer {
    /// `BundleItem.onUseTick` for the item in use, with the ticks left before this tick
    /// counts down. Without the items (a tick with no level around it) nothing is thrown.
    pub(super) fn bundle_use_tick(&mut self, items: Option<&Items>) {
        if self.use_item.c.class != Class::Bundle || !bundle_drops_on(self.use_remaining) {
            return;
        }
        if let Some(items) = items {
            self.bundle_drop_content(items);
        }
    }

    /// `BundleItem.dropContent` (BundleItem.java:164 and :193): one stack out of the
    /// bundle in use (`removeOneItemFromBundle`: the picked-out one, else the first), its
    /// sound, the drop's swing of the main hand and the drop sound's draw. A bundle with no
    /// stacks, or whose weight leaves an `int` (`asMutable` is empty then), throws nothing
    /// and is left as it is.
    fn bundle_drop_content(&mut self, items: &Items) {
        let hand = self.used_hand();
        // `useItem` is the hand's stack itself (`updatingUsingItem` just took it).
        let Some(mut contents) = Contents::of(&self.use_item, items) else {
            return;
        };
        if contents.remove_one(items).is_none() {
            return;
        }
        // `playRemoveOneSound`: `LocalPlayer.playSound` where the player is now.
        self.sound(PlayerSound::BundleRemoveOne { at: self.position });
        // `self.set(BUNDLE_CONTENTS, ...)` on the hand's stack: the same object stays in
        // use (`completeUsingItem` tells it from a replaced one).
        contents.write(self.inventory.hand_mut(hand), items);
        self.use_item = self.hand(hand).clone();
        // `player.drop(stack, true, PREDICTED)`: on the client only the swing, always
        // of the main hand, with no packet (`LivingEntity.drop`, LivingEntity.java:784).
        self.swing(Hand::Main, crate::item::DEFAULT_SWING);
        // `playDropContentsSound`: `level.playSound(null, ...)`, which the client doesn't
        // play for anyone (the server's packet brings it), after its pitch is drawn.
        self.sound(PlayerSound::BundleDropContents);
    }
}

#[cfg(test)]
mod tests;
