//! Bundles in a menu (`BundleItem`, `BundleContents`). A pickup click with a bundle on the
//! cursor puts the clicked slot's stack in it, or takes one out into an empty slot
//! (`overrideStackedOnOther`); a pickup click on a bundle in a slot puts the carried stack
//! in it, or takes one out onto an empty cursor (`overrideOtherStackedOnMe`); each plays
//! its sound. Taking out takes the stack the wheel picked out, or else the last put in:
//! the wheel over a bundle in a slot picks one (`BundleMouseActions`), and the server is
//! told (`ServerboundSelectBundleItemPacket`).
//!
//! The contents are the stack's `bundle_contents` component, set again as
//! `PatchedDataComponentMap.set` does (contents equal to the item's own, empty, leave the
//! patch). The picked-out stack is kept beside the components
//! ([`crate::item::Components::bundle_selected`]): no packet carries it.

use std::sync::Arc;

use ruthenium_data::v26_3::registries::DataComponentType as Kind;
use ruthenium_protocol::item::{Component, ItemStack};

use super::screen::{Clicker, Screen};
use super::{Input, Menu, Outcome, Who};
use crate::inventory::Inventory;
use crate::item::{Class, Items, Stack};
use crate::tooltip::bundle::{self as weights, Fraction};

/// `ItemTags.BUNDLES`: the stacks the wheel picks from (`BundleMouseActions.matches`).
pub const BUNDLES: &str = "minecraft:bundles";

/// A sound a bundle's click plays (`LocalPlayer.playSound`: at the player, as a
/// player's sound, heard only here).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    /// `playInsertSound`.
    Insert,
    /// `playInsertFailSound`.
    InsertFail,
    /// `playRemoveOneSound`.
    RemoveOne,
}

impl Sound {
    pub fn event(self) -> &'static str {
        match self {
            Sound::Insert => "minecraft:item.bundle.insert",
            Sound::InsertFail => "minecraft:item.bundle.insert_fail",
            Sound::RemoveOne => "minecraft:item.bundle.remove_one",
        }
    }

    pub fn volume(self) -> f32 {
        match self {
            Sound::InsertFail => 1.0,
            _ => 0.8,
        }
    }

    /// Whether its pitch is drawn from the level's random (`0.8 + nextFloat() * 0.4`);
    /// the failed insert's is 1.
    pub fn drawn_pitch(self) -> bool {
        self != Sound::InsertFail
    }
}

/// `BundleContents.canItemBeInBundle`: anything but a shulker box
/// (`canFitInsideContainerItems`).
pub fn can_be_in_bundle(stack: &Stack) -> bool {
    !stack.is_empty() && !super::is_shulker_box(stack)
}

/// A bundle: its item is a `BundleItem` (an empty stack's is air).
fn is_bundle(stack: &Stack) -> bool {
    !stack.is_empty() && stack.c.class == Class::Bundle
}

/// `BundleContents.Mutable`: a bundle's stacks (the last put in first), what they
/// weigh, and the one picked out (-1 for none).
#[derive(Debug, Clone)]
pub struct Contents {
    pub items: Vec<Stack>,
    pub weight: Fraction,
    pub selected: i32,
}

impl Contents {
    /// `get(BUNDLE_CONTENTS).asMutable()`: none if the stack has no contents, and empty
    /// ones (nothing picked out) if what they weigh leaves an `int`.
    pub fn of(stack: &Stack, items: &Items) -> Option<Contents> {
        let list = weights::stack_contents(stack, items)?;
        Some(match weights::contents_weight(list, items) {
            Some(weight) => Contents {
                items: list.iter().map(|t| items.stack(t)).collect(),
                weight,
                selected: stack.bundle_selected(),
            },
            None => Contents {
                items: Vec::new(),
                weight: Fraction::ZERO,
                selected: -1,
            },
        })
    }

    /// `getMaxAmountToAdd`: how many of a stack weighing `each` still fit.
    pub fn max_amount_to_add(&self, each: Fraction) -> i32 {
        Fraction::ONE
            .minus(self.weight)
            .and_then(|room| room.divided_by(each))
            .map_or(0, Fraction::int_value)
            .max(0)
    }

    /// `findStackIndex`: the first stack `other` would join (only a stackable one joins).
    fn find_stack_index(&self, other: &Stack) -> Option<usize> {
        if !other.is_stackable() {
            return None;
        }
        self.items
            .iter()
            .position(|s| s.same_item_same_components(other))
    }

    /// `tryInsert`: as much of `other` as fits goes in first (joining a stack of its kind,
    /// which moves to the front), `other` keeping the rest; how many went in.
    pub fn try_insert(&mut self, other: &mut Stack, items: &Items) -> i32 {
        if !can_be_in_bundle(other) {
            return 0;
        }
        let Some(each) = weights::stack_weight(other, items) else {
            return 0;
        };
        let amount = other.count.min(self.max_amount_to_add(each));
        if amount == 0 {
            return 0;
        }
        if let Some(w) = each.times(amount).and_then(|w| self.weight.plus(w)) {
            self.weight = w;
        }
        match self.find_stack_index(other) {
            Some(i) => {
                let joined = self.items.remove(i);
                let merged = joined.copy_with_count(joined.count + amount);
                other.shrink(amount);
                self.items.insert(0, merged);
            }
            None => {
                let part = other.split(amount);
                self.items.insert(0, part);
            }
        }
        amount
    }

    /// `indexIsOutsideAllowedBounds`.
    fn outside(&self, i: i32) -> bool {
        usize::try_from(i).map_or(true, |i| i >= self.items.len())
    }

    /// `toggleSelectedItem`: `i` is picked out unless it already is or isn't there.
    pub fn toggle_selected(&mut self, i: i32) {
        self.selected = if self.selected != i && !self.outside(i) {
            i
        } else {
            -1
        };
    }

    /// `removeOne`: the picked-out stack (or else the first) comes out, a copy, and
    /// nothing is picked out any more.
    pub fn remove_one(&mut self, items: &Items) -> Option<Stack> {
        if self.items.is_empty() {
            return None;
        }
        let at = if self.outside(self.selected) {
            0
        } else {
            self.selected as usize
        };
        let stack = self.items.remove(at).copy();
        if let Some(w) = weights::stack_weight(&stack, items)
            .and_then(|each| each.times(stack.count))
            .and_then(|w| self.weight.minus(w))
        {
            self.weight = w;
        }
        self.toggle_selected(-1);
        Some(stack)
    }

    /// `stack.set(BUNDLE_CONTENTS, toImmutable())`: the stack's patch takes the
    /// contents in the component's place (or drops them, if they are the item's own
    /// empty ones), and the picked-out stack goes with them.
    pub fn write(self, stack: &mut Stack, items: &Items) {
        let list: Vec<ItemStack> = (self.items.iter())
            .map(|s| ItemStack {
                item: s.item,
                count: s.count,
                patch: (*s.patch).clone(),
            })
            .collect();
        let own =
            (items.tooltip.defaults_of(stack.item)).is_some_and(|d| d.has(Kind::BundleContents));
        let kind = Kind::BundleContents.id() as i32;
        let patch = Arc::make_mut(&mut stack.patch);
        let at = patch.added.iter().position(|(k, _)| *k == kind);
        match (list.is_empty() && own, at) {
            (true, Some(i)) => {
                patch.added.remove(i);
            }
            (true, None) => {}
            (false, Some(i)) => patch.added[i].1 = Component::BundleContents(list),
            (false, None) => patch.added.push((kind, Component::BundleContents(list))),
        }
        let selected = (self.selected >= 0).then_some(self.selected);
        if selected.is_some() || stack.c.bundle_selected.is_some() {
            let c = Arc::make_mut(&mut stack.c);
            c.bundle_selected = selected;
            c.bundle_item = selected
                .and_then(|i| self.items.get(i as usize))
                .map(|s| Arc::new(s.clone()));
        }
        weights::weigh(stack, items);
    }
}

/// `getNumberOfItemsToShow` of a stack (none without contents).
fn shown(stack: &Stack, items: &Items) -> i32 {
    weights::stack_contents(stack, items).map_or(0, |l| weights::items_to_show(l.len()) as i32)
}

impl Menu {
    /// `tryItemClickBehaviourOverride` for a pickup click on slot `i`: the carried
    /// stack's `overrideStackedOnOther`, then the clicked one's
    /// `overrideOtherStackedOnMe`; whether either took the click (only bundles do).
    pub(super) fn bundle_click(
        &mut self,
        inv: &mut Inventory,
        who: &Who,
        i: usize,
        primary: bool,
        out: &mut Outcome,
    ) -> bool {
        (is_bundle(&self.carried) && self.bundle_stacked_on_other(inv, who, i, primary, out))
            || (is_bundle(self.item(inv, i))
                && self.bundle_other_stacked_on_me(inv, who, i, primary, out))
    }

    /// `BundleItem.overrideStackedOnOther` (`BundleItem.java:60`): the bundle carried
    /// takes the stack of slot `i` (left button, `tryTransfer`), or puts one into it
    /// while it is empty (right button).
    fn bundle_stacked_on_other(
        &mut self,
        inv: &mut Inventory,
        who: &Who,
        i: usize,
        primary: bool,
        out: &mut Outcome,
    ) -> bool {
        let Some(mut contents) = Contents::of(&self.carried, who.items) else {
            return false;
        };
        let other = self.get(inv, i);
        if primary && !other.is_empty() {
            // `tryTransfer`: as many as fit are taken from the slot (`safeTake`).
            let moved = match weights::stack_weight(&other, who.items) {
                Some(each) if can_be_in_bundle(&other) => {
                    let max = contents.max_amount_to_add(each);
                    let mut taken = self.safe_take(inv, i, other.count, max, who, out);
                    contents.try_insert(&mut taken, who.items)
                }
                _ => 0,
            };
            out.sounds.push(if moved > 0 {
                Sound::Insert
            } else {
                Sound::InsertFail
            });
        } else if !primary && other.is_empty() {
            if let Some(one) = contents.remove_one(who.items) {
                let count = one.count;
                let mut rest = self.safe_insert(inv, i, one, count, who);
                if rest.count > 0 {
                    contents.try_insert(&mut rest, who.items);
                } else {
                    out.sounds.push(Sound::RemoveOne);
                }
            }
        } else {
            return false;
        }
        let mut bundle = std::mem::take(&mut self.carried);
        contents.write(&mut bundle, who.items);
        self.carried = bundle;
        // (`broadcastChangesOnContainerMenu`: `slotsChanged` with the player's inventory,
        // which none of the menus the client runs makes anything of that a slot's own
        // change hasn't.)
        true
    }

    /// `BundleItem.overrideOtherStackedOnMe` (`BundleItem.java:98`): the bundle in slot
    /// `i` takes the carried stack (left button), or puts one onto the empty cursor
    /// (right button); a left click with nothing carried, or any other, lets go of the
    /// picked-out stack and goes on as a plain click.
    fn bundle_other_stacked_on_me(
        &mut self,
        inv: &mut Inventory,
        who: &Who,
        i: usize,
        primary: bool,
        out: &mut Outcome,
    ) -> bool {
        let nothing_carried = self.carried.is_empty();
        if primary && nothing_carried {
            self.bundle_toggle_selected(inv, i, -1, who.items);
            return false;
        }
        let Some(mut contents) = Contents::of(self.item(inv, i), who.items) else {
            return false;
        };
        if primary {
            let mut carried = std::mem::take(&mut self.carried);
            let moved = self.allow_modification(inv, i, who)
                && contents.try_insert(&mut carried, who.items) > 0;
            self.carried = carried;
            out.sounds.push(if moved {
                Sound::Insert
            } else {
                Sound::InsertFail
            });
        } else if nothing_carried {
            if self.allow_modification(inv, i, who)
                && let Some(removed) = contents.remove_one(who.items)
            {
                out.sounds.push(Sound::RemoveOne);
                self.carried = removed;
            }
        } else {
            self.bundle_toggle_selected(inv, i, -1, who.items);
            return false;
        }
        // (The bundle changes where it is: no container hears of it.)
        let mut bundle = self.get(inv, i);
        contents.write(&mut bundle, who.items);
        self.own_or_inv_put(inv, i, bundle);
        true
    }

    /// `BundleItem.toggleSelectedItem` on the stack slot `i` shows (a stack without
    /// contents is left alone).
    pub fn bundle_toggle_selected(
        &mut self,
        inv: &mut Inventory,
        i: usize,
        selected: i32,
        items: &Items,
    ) {
        if i >= self.slots.len() {
            return;
        }
        let mut stack = self.get(inv, i);
        if let Some(mut contents) = Contents::of(&stack, items) {
            contents.toggle_selected(selected);
            contents.write(&mut stack, items);
            self.own_or_inv_put(inv, i, stack);
        }
    }
}

/// `BundleMouseActions.matches`: the stack in slot `i` is in the bundles tag.
fn bundle_in(c: &dyn Clicker, i: usize) -> bool {
    let (menu, inv, who) = (c.menu(), c.inventory(), c.who());
    i < menu.slots.len() && who.items.tags.items.is(menu.item(inv, i), BUNDLES)
}

/// `toggleSelectedBundleItem`: within the stacks shown, the bundle in slot `i` picks
/// `selected` out, and the server is told.
fn bundle_toggle(c: &mut dyn Clicker, i: usize, selected: i32) {
    let (menu, inv, who) = (c.menu(), c.inventory(), c.who());
    if selected < shown(menu.item(inv, i), who.items) {
        c.select_bundle_item(i, selected);
    }
}

impl Screen {
    /// `BundleMouseActions.onMouseScrolled` over the hovered slot
    /// (`AbstractContainerScreen.mouseScrolled`'s item slot actions): the wheel's whole
    /// notches move the pick through the stacks shown, the first notch up from none
    /// picking the last. Whether a bundle took the wheel.
    pub fn bundle_scrolled(&mut self, c: &mut dyn Clicker, scroll_x: f64, scroll_y: f64) -> bool {
        let Some(h) = self.hovered.filter(|&h| bundle_in(c, h)) else {
            return false;
        };
        let (menu, inv, who) = (c.menu(), c.inventory(), c.who());
        let stack = menu.item(inv, h);
        let shown = shown(stack, who.items);
        if shown == 0 {
            return false;
        }
        let selected = stack.bundle_selected();
        if let Some(wheel) = self.bundle_wheel.scrolled(scroll_x, scroll_y) {
            let next = crate::input::next_scroll_selection(f64::from(wheel), selected, shown);
            if next != selected {
                bundle_toggle(c, h, next);
            }
        }
        true
    }

    /// `onStopHovering`: the pointer left slot `i`; a bundle there lets go of its pick
    /// (`unselectedBundleItem`, sent whether or not anything was picked).
    pub fn bundle_stop_hovering(&mut self, c: &mut dyn Clicker, i: usize) {
        if bundle_in(c, i) {
            bundle_toggle(c, i, -1);
        }
    }

    /// `extractContents` after [`Screen::frame`]: the slot drawn as hovered changed,
    /// so the one it was lets go of its pick.
    pub fn bundle_frame(&mut self, c: &mut dyn Clicker) {
        let before = std::mem::replace(&mut self.bundle_drawn, self.hovered);
        if let Some(left) = before.filter(|&b| self.hovered != Some(b)) {
            self.bundle_stop_hovering(c, left);
        }
    }

    /// `onMouseClickAction` before a click goes (`slotClicked`): a shift-click or a
    /// swap on a bundle lets go of its pick first.
    pub fn bundle_clicked(c: &mut dyn Clicker, slot: Option<usize>, input: Input) {
        if let Some(i) = slot.filter(|_| matches!(input, Input::QuickMove | Input::Swap))
            && bundle_in(c, i)
        {
            bundle_toggle(c, i, -1);
        }
    }

    /// `onClose`'s `onStopHovering`, which comes after the menu has closed: the
    /// hovered slot's bundle lets go of its pick now, and the slot whose pick the server
    /// is to drop is returned, to be sent once the close has gone.
    pub fn bundle_closing(&mut self, c: &mut dyn Clicker) -> Option<usize> {
        let h = self.hovered.filter(|&h| bundle_in(c, h))?;
        c.work(&mut |menu, inv, who| menu.bundle_toggle_selected(inv, h, -1, who.items));
        Some(h)
    }
}

#[cfg(test)]
mod tests;
