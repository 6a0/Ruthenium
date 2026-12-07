//! What clicking a mount does on the client: `Entity.interact` as `Mob.interact` runs
//! it (name tags, spawn eggs, shears, leads, then the mob's own `mobInteract`), each
//! mount's `mobInteract` (the horse family's food, chests and armour, camels, pigs,
//! striders, happy ghasts, nautiluses, with `Animal`'s and `AgeableMob`'s under them),
//! `AbstractBoat.interact`, and the held item's `interactLivingEntity` that
//! `Player.interactOn` tries after (equipping a saddle, harness or armour, a name tag).
//!
//! The client answers whether the click is taken and who swings, and does what vanilla's
//! client does before the server says so: the item it uses up (a fed horse's food, a
//! donkey's chest, horse armour, a golden dandelion) and the mount's health, chest, body
//! armour, age lock and shorn-off equipment. What only the server does (taming, love, temper, riding,
//! sounds) isn't done here. Leashes aren't kept on the client: a mount is taken as held
//! by no one.

use ruthenium_protocol::item::HolderSet;
use ruthenium_protocol::packets::play;

use super::{HORSE_TAMED, RideKind};
use crate::entity::Entity;
use crate::interact::Outcome;
use crate::inventory::Hand;
use crate::item::{EquipmentSlot, ItemTags, Items, Stack};
use crate::player::LocalPlayer;

/// The mounts whose clicks the client works out, by their classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mount {
    /// `Horse`.
    Horse,
    /// `ZombieHorse`.
    ZombieHorse,
    /// `SkeletonHorse`.
    SkeletonHorse,
    /// `AbstractChestedHorse`: donkeys and mules, llamas and trader llamas.
    Chested {
        llama: bool,
    },
    /// `Camel` and `CamelHusk`.
    Camel {
        husk: bool,
    },
    Pig,
    Strider,
    HappyGhast,
    /// `AbstractNautilus` (zombie nautiluses too).
    Nautilus,
    /// `AbstractBoat` (rafts and chest boats too).
    Boat,
}

impl Mount {
    /// The mount a type is, from its class chain's simple names.
    pub(crate) fn of(is: impl Fn(&str) -> bool) -> Option<Mount> {
        Some(if is("AbstractBoat") {
            Mount::Boat
        } else if is("Camel") {
            Mount::Camel {
                husk: is("CamelHusk"),
            }
        } else if is("AbstractChestedHorse") {
            Mount::Chested { llama: is("Llama") }
        } else if is("ZombieHorse") {
            Mount::ZombieHorse
        } else if is("SkeletonHorse") {
            Mount::SkeletonHorse
        } else if is("Horse") {
            Mount::Horse
        } else if is("Pig") {
            Mount::Pig
        } else if is("Strider") {
            Mount::Strider
        } else if is("HappyGhast") {
            Mount::HappyGhast
        } else if is("AbstractNautilus") {
            Mount::Nautilus
        } else {
            return None;
        })
    }

    /// `isFood`'s tag (a nautilus's while it is wild and grown: its taming items).
    fn food(self, e: &Entity) -> &'static str {
        match self {
            Mount::Horse | Mount::SkeletonHorse | Mount::Chested { llama: false } => {
                "minecraft:horse_food"
            }
            Mount::ZombieHorse => "minecraft:zombie_horse_food",
            Mount::Chested { llama: true } => "minecraft:llama_food",
            Mount::Camel { husk: false } => "minecraft:camel_food",
            Mount::Camel { husk: true } => "minecraft:camel_husk_food",
            Mount::Pig => "minecraft:pig_food",
            Mount::Strider => "minecraft:strider_food",
            Mount::HappyGhast => "minecraft:happy_ghast_food",
            Mount::Nautilus if !e.tame && !e.baby => "minecraft:nautilus_taming_items",
            Mount::Nautilus => "minecraft:nautilus_food",
            Mount::Boat => "",
        }
    }
}

/// What a click changes of a mount on the client, until the server's data says
/// otherwise. Clicks in the same tick see what the ones before them changed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MountState {
    pub(crate) health: f32,
    pub(crate) chested: bool,
    pub(crate) age_locked: bool,
    pub(crate) age_lock_timer: i32,
    /// The saddle and body slots (`equipBodyArmor`, shears).
    pub(crate) saddle: Stack,
    pub(crate) body: Stack,
}

impl MountState {
    pub(crate) fn of(e: &Entity) -> MountState {
        MountState {
            health: e.health,
            chested: e.chested,
            age_locked: e.age_locked,
            age_lock_timer: e.age_lock_timer,
            saddle: e
                .mob
                .as_ref()
                .map(|m| m.saddle_item.clone())
                .unwrap_or_default(),
            body: e
                .mob
                .as_ref()
                .map(|m| m.body_item.clone())
                .unwrap_or_default(),
        }
    }
}

impl Entity {
    /// Puts back what a click changed (`MountState`).
    pub(crate) fn set_mount_state(&mut self, s: MountState) {
        self.health = s.health;
        self.chested = s.chested;
        self.age_locked = s.age_locked;
        self.age_lock_timer = s.age_lock_timer;
        let name = |s: &Stack| (!s.is_empty()).then_some(s.c.name);
        self.saddled = name(&s.saddle) == Some("minecraft:saddle");
        // As `Entities::set_equipment` reads the body slot.
        self.body_armor = name(&s.body).is_some_and(|n| n.ends_with("_harness"))
            || name(&s.body).is_some() && self.info.ride != RideKind::HappyGhast;
        if let Some(m) = self.mob.as_deref_mut() {
            m.saddle_item = s.saddle;
            m.body_item = s.body;
        }
    }
}

/// What the click reads besides the mount and the player.
pub(crate) struct Lookup<'a> {
    pub(crate) items: Option<&'a Items>,
    pub(crate) item_tags: Option<&'a ItemTags>,
}

impl Lookup<'_> {
    fn is(&self, stack: &Stack, tag: &str) -> bool {
        self.item_tags.is_some_and(|t| t.is(stack, tag))
    }

    fn entity_is(&self, entity_type: i32, tag: &str) -> bool {
        self.items.is_some_and(|i| {
            i.tags
                .entity_types
                .holds(&HolderSet::Tag(tag.into()), entity_type)
        })
    }
}

/// A click on a mount, as `Entity.interact` runs on the client: `None` for an entity
/// that isn't a mount.
pub(crate) struct Click<'a, 'p> {
    pub(crate) e: &'a Entity,
    pub(crate) mount: Mount,
    pub(crate) s: &'a mut MountState,
    pub(crate) p: &'p mut LocalPlayer,
    pub(crate) hand: Hand,
    pub(crate) look: Lookup<'a>,
}

impl Click<'_, '_> {
    /// `Entity.interact` (`Mob.interact`, `AbstractBoat.interact`) and, when it
    /// passes, the held item's `interactLivingEntity` (`Player.interactOn`).
    pub(crate) fn run(&mut self) -> Outcome {
        let r = if self.mount == Mount::Boat {
            self.boat()
        } else {
            self.mob()
        };
        if r.consumes_action() {
            return r;
        }
        let r = if self.e.info.living && !self.held().is_empty() {
            self.item_on_entity()
        } else {
            Outcome::Pass
        };
        if r.consumes_action() {
            r
        } else {
            Outcome::Pass
        }
    }

    fn held(&self) -> &Stack {
        self.p.hand(self.hand)
    }

    fn holds(&self, name: &str) -> bool {
        let s = self.held();
        !s.is_empty() && s.c.name == name
    }

    fn holding_either(&self, name: &str) -> bool {
        Hand::BOTH
            .iter()
            .any(|&h| !self.p.hand(h).is_empty() && self.p.hand(h).c.name == name)
    }

    fn is_food(&self) -> bool {
        self.look.is(self.held(), self.mount.food(self.e))
    }

    fn alive(&self) -> bool {
        !self.e.removed && (!self.e.info.living || self.s.health > 0.0)
    }

    fn tamed(&self) -> bool {
        match self.mount {
            // `Camel.isTamed`.
            Mount::Camel { .. } => true,
            Mount::Nautilus => self.e.tame,
            _ => self.e.horse_flags & HORSE_TAMED != 0,
        }
    }

    fn vehicle(&self) -> bool {
        !self.e.passengers.is_empty()
    }

    fn max_health(&self) -> f32 {
        self.e.mob.as_ref().map_or(1.0, |m| m.max_health)
    }

    /// `LivingEntity.heal` (`setHealth` keeps it within the maximum).
    fn heal(&mut self, amount: f32) {
        if self.s.health > 0.0 {
            self.s.health = (self.s.health + amount).clamp(0.0, self.max_health());
        }
    }

    /// `ItemStack.consume(1, player)` on the held stack.
    fn consume(&mut self) {
        let infinite = self.p.infinite_materials();
        self.p.inventory.hand_mut(self.hand).consume(1, infinite);
    }

    /// `Mob.usePlayerItem`: one used up, its use remainder in its place.
    fn use_player_item(&mut self) {
        let before = self.held().clone();
        self.consume();
        let Some(remainder) = before.c.remainder.clone() else {
            return;
        };
        // `UseRemainder.convertIntoRemainder`.
        let now = self.held();
        if !self.p.infinite_materials() && now.count < before.count {
            let made = remainder.copy();
            if now.is_empty() {
                self.p.inventory.set_hand(self.hand, made);
            } else {
                // Dropped when it doesn't fit: the server's inventory update follows.
                let _ = self.p.inventory.add(made);
            }
        }
    }

    fn slot_item(&self, slot: EquipmentSlot) -> Stack {
        match slot {
            EquipmentSlot::Saddle => self.s.saddle.clone(),
            EquipmentSlot::Body => self.s.body.clone(),
            _ => {
                let Some(m) = self.e.mob.as_deref() else {
                    return Stack::empty();
                };
                match slot {
                    EquipmentSlot::MainHand => m.held[0].clone(),
                    EquipmentSlot::OffHand => m.held[1].clone(),
                    EquipmentSlot::Head => m.worn[0].clone(),
                    EquipmentSlot::Chest => m.worn[1].clone(),
                    EquipmentSlot::Legs => m.worn[2].clone(),
                    EquipmentSlot::Feet => m.worn[3].clone(),
                    _ => Stack::empty(),
                }
            }
        }
    }

    /// `canUseSlot`.
    fn can_use_slot(&self, slot: EquipmentSlot) -> bool {
        let grown = self.alive() && !self.e.baby;
        match (self.mount, slot) {
            // `Horse`, `Llama`, `SkeletonHorse` and `ZombieHorse` use every slot.
            (
                Mount::Horse
                | Mount::ZombieHorse
                | Mount::SkeletonHorse
                | Mount::Chested { llama: true },
                _,
            ) => true,
            // `AbstractHorse`.
            (Mount::Chested { llama: false } | Mount::Camel { .. }, EquipmentSlot::Saddle) => {
                grown && self.tamed()
            }
            (Mount::Pig | Mount::Strider, EquipmentSlot::Saddle) => grown,
            (Mount::HappyGhast, EquipmentSlot::Body) => grown,
            (Mount::Nautilus, EquipmentSlot::Saddle | EquipmentSlot::Body) => grown && self.tamed(),
            _ => true,
        }
    }

    /// `LivingEntity.isEquippableInSlot`.
    fn is_equippable_in_slot(&self, stack: &Stack, slot: EquipmentSlot) -> bool {
        match stack.c.equippable {
            None => slot == EquipmentSlot::MainHand && self.can_use_slot(EquipmentSlot::MainHand),
            Some(q) => {
                slot == q.slot
                    && self.can_use_slot(q.slot)
                    && self
                        .look
                        .items
                        .is_none_or(|i| i.can_be_equipped_by(stack, self.e.entity_type))
            }
        }
    }

    /// `Mob.isWearingBodyArmor`.
    fn wearing_body_armor(&self) -> bool {
        !self.s.body.is_empty()
            && self.is_equippable_in_slot(&self.s.body.clone(), EquipmentSlot::Body)
    }

    /// `isSaddled` as the click sees the saddle slot.
    fn saddled(&self) -> bool {
        !self.s.saddle.is_empty()
            && self.is_equippable_in_slot(&self.s.saddle.clone(), EquipmentSlot::Saddle)
    }

    /// `ItemStack.interactLivingEntity`: an equippable that goes on by clicking
    /// (`Equippable.equipOnTarget`), a name tag with a name (`NameTagItem`). Dyes only
    /// colour sheep.
    fn item_on_entity(&mut self) -> Outcome {
        let held = self.held().clone();
        if let Some(q) = held.c.equippable
            && q.equip_on_interact
            && self.is_equippable_in_slot(&held, q.slot)
            && self.slot_item(q.slot).is_empty()
            && self.alive()
        {
            // The server puts it on.
            return Outcome::Success;
        }
        if held.c.name == "minecraft:name_tag" && held.c.custom_name.is_some() {
            return Outcome::Success;
        }
        Outcome::Pass
    }

    /// `Entity.interact` (the part the client runs): shears cut a leash, or shear off
    /// what can be; a lead held for a mob no player holds is the server's to tie.
    fn entity(&mut self) -> Outcome {
        // `shearOffAllLeashConnections`: leashes aren't known, so there are none.
        if self.holds("minecraft:shears")
            && self.mount != Mount::Boat
            && !self.vehicle()
            && !self.p.secondary_use()
            && self.shear_equipment()
        {
            return Outcome::Success;
        }
        // `getLeashHolder() == player` isn't known (none); a lead ties on the server.
        if self.alive() && self.holds("minecraft:lead") {
            return Outcome::Consume;
        }
        Outcome::Pass
    }

    /// `Mob.attemptToShearEquipment`: the first slot holding what shears take off
    /// (unless bound, for one not in creative) is emptied.
    fn shear_equipment(&mut self) -> bool {
        for slot in EquipmentSlot::VALUES {
            let item = self.slot_item(slot);
            if let Some(q) = item.c.equippable
                && !item.is_empty()
                && q.can_be_sheared
                && (!item.c.prevent_armor_change || self.p.game_type() == play::CREATIVE)
            {
                match slot {
                    EquipmentSlot::Saddle => self.s.saddle = Stack::empty(),
                    EquipmentSlot::Body => self.s.body = Stack::empty(),
                    // (No mount wears anything shears take elsewhere.)
                    _ => {}
                }
                return true;
            }
        }
        false
    }

    /// `AbstractBoat.interact`.
    fn boat(&mut self) -> Outcome {
        let r = self.entity();
        if r != Outcome::Pass {
            return r;
        }
        let out_of_control = self
            .e
            .body
            .as_deref()
            .map_or(0.0, |b| b.out_of_control_ticks);
        if self.p.secondary_use() || !(out_of_control < 60.0) {
            Outcome::Pass
        } else {
            Outcome::Success
        }
    }

    /// `Mob.interact`.
    fn mob(&mut self) -> Outcome {
        if !self.alive() {
            return Outcome::Pass;
        }
        // `checkAndHandleImportantInteractions`.
        if self.holds("minecraft:name_tag") && self.held().c.custom_name.is_some() {
            return Outcome::Success;
        }
        if !self.held().is_empty() && self.held().c.is("SpawnEggItem") {
            return Outcome::Consume;
        }
        let r = self.entity();
        if r != Outcome::Pass {
            return r;
        }
        let r = self.mob_interact();
        if r.consumes_action() {
            r
        } else {
            Outcome::Pass
        }
    }

    /// Each mount's `mobInteract`.
    fn mob_interact(&mut self) -> Outcome {
        let held_something = !self.held().is_empty();
        let sec = self.p.secondary_use();
        match self.mount {
            Mount::Horse | Mount::ZombieHorse | Mount::Chested { .. } => {
                let open_inventory = !self.e.baby && self.tamed() && sec;
                // A foal held out a golden dandelion goes on to have its age locked
                // (not a zombie horse's).
                let dandelion = self.mount != Mount::ZombieHorse
                    && self.e.baby
                    && self.holding_either("minecraft:golden_dandelion");
                if !self.vehicle() && !open_inventory && !dandelion && held_something {
                    if self.is_food() {
                        return self.fed_food();
                    }
                    if !self.tamed() {
                        // `makeMad`: the server's.
                        return Outcome::Success;
                    }
                    if matches!(self.mount, Mount::Chested { .. })
                        && !self.s.chested
                        && self.holds("minecraft:chest")
                    {
                        // `equipChest`.
                        self.s.chested = true;
                        self.consume();
                        return Outcome::Success;
                    }
                }
                self.horse()
            }
            Mount::SkeletonHorse => {
                if self.tamed() {
                    self.horse()
                } else {
                    Outcome::Pass
                }
            }
            Mount::Camel { .. } => {
                if sec && !self.e.baby {
                    // The inventory opens on the server.
                    return Outcome::Success;
                }
                let r = self.item_on_entity();
                if r.consumes_action() {
                    r
                } else if self.is_food() {
                    self.fed_food()
                } else if self.e.passengers.len() < 2 && !self.e.baby {
                    // `doPlayerRide`: the server seats the player.
                    Outcome::Consume
                } else if self.e.baby && self.holding_either("minecraft:golden_dandelion") {
                    self.horse()
                } else {
                    Outcome::Fail
                }
            }
            Mount::Pig | Mount::Strider => {
                let food = self.is_food();
                if !food && self.saddled() && !self.vehicle() && !sec {
                    return Outcome::Success;
                }
                let r = self.animal();
                if r.consumes_action() {
                    return r;
                }
                if self.is_equippable_in_slot(&self.held().clone(), EquipmentSlot::Saddle) {
                    self.item_on_entity()
                } else {
                    Outcome::Pass
                }
            }
            Mount::HappyGhast => {
                if self.e.baby {
                    return self.animal();
                }
                if held_something {
                    let r = self.item_on_entity();
                    if r.consumes_action() {
                        return r;
                    }
                }
                if self.wearing_body_armor() && !sec {
                    Outcome::Success
                } else {
                    self.animal()
                }
            }
            Mount::Nautilus => {
                if self.e.baby {
                    return self.animal();
                }
                if self.tamed() && sec {
                    return Outcome::Success;
                }
                if held_something {
                    // (Taming a wild one is the server's.)
                    if self.is_food() && self.s.health < self.max_health() {
                        // `TamableAnimal.feed(2, 1)`.
                        let food = self.held().c.food;
                        self.use_player_item();
                        self.heal(food.map_or(1.0, |f| 2.0 * f.nutrition as f32));
                        return Outcome::Success;
                    }
                    let r = self.item_on_entity();
                    if r.consumes_action() {
                        return r;
                    }
                }
                if self.tamed() && !sec && !self.is_food() {
                    Outcome::Success
                } else {
                    self.animal()
                }
            }
            Mount::Boat => Outcome::Pass,
        }
    }

    /// `AbstractHorse.mobInteract`.
    fn horse(&mut self) -> Outcome {
        if self.vehicle() || self.e.baby {
            return self.animal();
        }
        if self.tamed() && self.p.secondary_use() {
            // The inventory opens on the server.
            return Outcome::Success;
        }
        if !self.held().is_empty() {
            let r = self.item_on_entity();
            if r.consumes_action() {
                return r;
            }
            let held = self.held().clone();
            if self.is_equippable_in_slot(&held, EquipmentSlot::Body) && !self.wearing_body_armor()
            {
                // `equipBodyArmor`: `consumeAndReturn(1)`.
                let infinite = self.p.infinite_materials();
                let stack = self.p.inventory.hand_mut(self.hand);
                let one = stack.copy_with_count(1);
                stack.consume(1, infinite);
                self.s.body = one;
                return Outcome::Success;
            }
        }
        // `doPlayerRide`: the server seats the player.
        Outcome::Success
    }

    /// `AbstractHorse.fedFood`: the client always takes the click (the server's
    /// `SUCCESS_SERVER`), using the food up where `handleEating` ate it.
    fn fed_food(&mut self) -> Outcome {
        if self.handle_eating() {
            self.consume();
        }
        Outcome::Consume
    }

    /// `handleEating` as the client runs it: what heals (the age, temper and love are
    /// the server's; the client's `getAge` is never 0).
    fn handle_eating(&mut self) -> bool {
        if let Mount::Camel { .. } = self.mount {
            // `Camel.handleEating`.
            let could_heal = self.s.health < self.max_health();
            if could_heal {
                self.heal(2.0);
            }
            let could_age_up = self.can_age_up();
            return could_heal || could_age_up;
        }
        let name = self.held().c.name;
        let heal = if let Mount::Chested { llama: true } = self.mount {
            match name {
                "minecraft:wheat" => 2.0,
                "minecraft:hay_block" => 10.0,
                _ => 0.0,
            }
        } else {
            match name {
                "minecraft:wheat" => 2.0,
                "minecraft:sugar" => 1.0,
                "minecraft:hay_block" => 20.0,
                "minecraft:apple" | "minecraft:red_mushroom" | "minecraft:carrot" => 3.0,
                "minecraft:golden_carrot" => 4.0,
                "minecraft:golden_apple" | "minecraft:enchanted_golden_apple" => 10.0,
                _ => 0.0,
            }
        };
        if self.s.health < self.max_health() && heal > 0.0 {
            self.heal(heal);
            return true;
        }
        false
    }

    /// `AgeableMob.canAgeUp` (never for skeleton and zombie horses).
    fn can_age_up(&self) -> bool {
        !matches!(self.mount, Mount::SkeletonHorse | Mount::ZombieHorse)
            && self.e.baby
            && !self.s.age_locked
    }

    /// `Animal.mobInteract` and `AgeableMob.mobInteract`.
    fn animal(&mut self) -> Outcome {
        if self.is_food() {
            // (Love is the server's.)
            if self.can_age_up() {
                self.use_player_item();
                return Outcome::Success;
            }
            return Outcome::Consume;
        }
        // `canUseGoldenDandelion`.
        if self.holds("minecraft:golden_dandelion")
            && self.e.baby
            && self.s.age_lock_timer == 0
            && !self
                .look
                .entity_is(self.e.entity_type, "minecraft:cannot_be_age_locked")
        {
            self.s.age_locked = !self.s.age_locked;
            self.s.age_lock_timer = 40;
            self.consume();
            return Outcome::Success;
        }
        Outcome::Pass
    }
}

#[cfg(test)]
mod tests;
