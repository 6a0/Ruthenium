//! What the HUD shows of the local player (`client/gui/Hud.java`), as the game thread keeps
//! and publishes it: the counters the HUD's own ticks keep (`Hud.tick`) and each frame's
//! record of the player's bars, effects and hotbar. Laying the record out and drawing it is
//! done elsewhere, on what a frame carries.

use std::sync::Mutex;
use std::time::Instant;

use ruthenium_data::v26_3::registries::{DataComponentType as Kind, MobEffect};
use ruthenium_protocol::item::Component;

use crate::effect::{Effect, INFINITE};
use crate::hud_text::HudTexts;
use crate::item::Stack;
use crate::player::LocalPlayer;

/// The hotbar's slots and the off hand after them.
pub const SLOTS: usize = 10;
/// The off hand's place in a record's slots.
pub const OFF_HAND: usize = 9;

/// How long the selected item's name shows: 40 ticks times the notification time
/// option, which is 1.
const HIGHLIGHT_TICKS: i32 = 40;
/// `ItemStack.setPopTime(5)`: how long a stack that grew in the hotbar bulges.
const POP_TICKS: i32 = 5;
/// `Entity.getMaxAirSupply` and `getTicksRequiredToFreeze`.
pub(crate) const MAX_AIR: i32 = 300;
pub(crate) const TICKS_TO_FREEZE: i32 = 140;

/// `ClientboundUpdateMobEffectPacket`'s flags.
const EFFECT_AMBIENT: u8 = 1;
const EFFECT_SHOW_ICON: u8 = 4;
/// Effects with more ticks left than this are not ordered by them
/// (`MobEffectInstance.compareTo`).
pub(crate) const EFFECT_ORDER_CUT_OFF: i32 = 32147;

/// The name a stack shows (`getHoverName`), as far as two stacks of one item can
/// differ in it: its own name and its item's name where the stack says them.
fn names(stack: &Stack) -> [Option<&Component>; 2] {
    [Kind::CustomName, Kind::ItemName].map(|kind| {
        stack
            .patch
            .added
            .iter()
            .find(|(k, _)| u32::try_from(*k).ok() == Some(kind.id()))
            .map(|(_, c)| c)
    })
}

/// The HUD's own state (`Hud`'s fields that its ticks change). It outlives levels.
#[derive(Debug, Clone, Default)]
pub struct HudState {
    /// `tickCount`.
    ticks: i32,
    /// `toolHighlightTimer` and `lastToolHighlight`.
    highlight_timer: i32,
    last_highlight: Stack,
    /// `ItemStack.popTime` of the stacks in the hotbar, by slot.
    pop: [i32; SLOTS],
    /// The player's own hits the server took, and its hurts, by this count's ticks.
    pub hits: crate::hits::HitLog,
}

/// `Hud.tickCount` is the client's, not a connection's: `Minecraft.gui` outlives
/// connections and `Gui.tick` runs every client tick, in the menus too. Where the last
/// session's count stood, and when.
static CLIENT_COUNT: Mutex<Option<(Instant, i32)>> = Mutex::new(None);

fn client_count() -> std::sync::MutexGuard<'static, Option<(Instant, i32)>> {
    CLIENT_COUNT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The count a new HUD starts at, `now`, after the last stood at `last`.
fn count_from(last: Option<(Instant, i32)>, now: Instant) -> i32 {
    last.map_or(0, |(when, ticks)| {
        let since = now.saturating_duration_since(when).as_millis() / 50;
        ticks.wrapping_add(i32::try_from(since).unwrap_or(i32::MAX))
    })
}

impl HudState {
    /// A new session's HUD: its count goes on from the last session's as if the client
    /// had ticked 20 times a second since (0 for the first). Starting each session at
    /// 0 left the hearts' blinking, which the renderer keeps across sessions with the
    /// tick it ends at, far ahead of the new count: they blinked on for minutes.
    pub fn continuing() -> HudState {
        let ticks = count_from(*client_count(), Instant::now());
        HudState {
            ticks,
            ..HudState::default()
        }
    }

    /// `Hud.tick`, and the hotbar's part of `Inventory.tick`. Returns whether the
    /// selected stack is another, or has changed ([`Self::selected`]).
    pub fn tick(&mut self, player: &LocalPlayer) -> bool {
        self.tick_with_changed(player).0
    }

    /// Same as [`Self::tick`], also returning whether any HUD-visible state changed or
    /// ticked down (selected stack, highlight timer, or slot pop animations).
    pub fn tick_with_changed(&mut self, player: &LocalPlayer) -> (bool, bool) {
        self.ticks = self.ticks.wrapping_add(1);
        *client_count() = Some((Instant::now(), self.ticks));
        let prev_highlight = self.highlight_timer;
        let selected = player.inventory.hand(crate::inventory::Hand::Main);
        if selected.is_empty() {
            self.highlight_timer = 0;
        } else if self.last_highlight.is_empty()
            || !selected.same_item(&self.last_highlight)
            || names(selected) != names(&self.last_highlight)
        {
            self.highlight_timer = HIGHLIGHT_TICKS;
        } else if self.highlight_timer > 0 {
            self.highlight_timer -= 1;
        }
        let changed = *selected != self.last_highlight;
        if changed {
            self.last_highlight = selected.clone();
        }
        let mut pop_changed = false;
        for pop in &mut self.pop {
            if *pop > 0 {
                *pop -= 1;
                pop_changed = true;
            }
        }
        let hud_changed = changed || prev_highlight != self.highlight_timer || pop_changed;
        (changed, hud_changed)
    }

    /// The stack whose name shows, as the last tick found it.
    pub fn selected(&self) -> &Stack {
        &self.last_highlight
    }

    /// How long its name still shows, in ticks.
    pub fn highlight(&self) -> i32 {
        self.highlight_timer
    }

    /// `handleContainerSetSlot`: the server put `new` where `old` was, in the hotbar's
    /// slot `slot`. A stack that came or grew bulges; any other is a new one, at rest.
    pub fn slot_set(&mut self, slot: usize, old: &Stack, new: &Stack) {
        if let Some(pop) = self.pop.get_mut(slot) {
            let grew = !new.is_empty() && (old.is_empty() || old.count < new.count);
            *pop = if grew { POP_TICKS } else { 0 };
        }
    }

    /// A stack was put into a slot some other way (a new object, at rest).
    pub fn slot_replaced(&mut self, slot: usize) {
        if let Some(pop) = self.pop.get_mut(slot) {
            *pop = 0;
        }
    }

    /// The whole inventory was replaced.
    pub fn slots_replaced(&mut self) {
        self.pop = [0; SLOTS];
    }

    pub fn ticks(&self) -> i32 {
        self.ticks
    }
}

/// An effect as the HUD shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HudEffect {
    /// The `minecraft:mob_effect` registry id.
    pub id: i32,
    pub amplifier: i32,
    /// Ticks left, or -1 for one that does not end.
    pub duration: i32,
    pub ambient: bool,
    pub show_icon: bool,
}

impl HudEffect {
    /// Whether it looks another way each tick: the icon of one that is not ambient fades
    /// in and out over its last 200 ticks (`Hud.java:514`), and Regeneration's wave goes
    /// over the `hearts`, where they show.
    pub fn animates(&self, hearts: bool) -> bool {
        let fades = !self.ambient && self.duration != INFINITE && self.duration <= 200;
        fades || hearts && self.id == MobEffect::Regeneration.id() as i32
    }
}

impl From<&Effect> for HudEffect {
    fn from(e: &Effect) -> HudEffect {
        HudEffect {
            id: e.id,
            amplifier: e.amplifier,
            duration: e.duration,
            ambient: e.flags & EFFECT_AMBIENT != 0,
            show_icon: e.flags & EFFECT_SHOW_ICON != 0,
        }
    }
}

/// A cooldown as of the frame's last tick (`ItemCooldowns`): the ticks it has left and
/// the ticks it lasts.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Cooldown {
    pub left: f32,
    pub of: f32,
}

impl Cooldown {
    /// `getCooldownPercent`, `partial` of a tick on.
    pub fn percent(&self, partial: f32) -> f32 {
        if self.of == 0.0 && self.left == 0.0 {
            return 0.0;
        }
        let v = (self.left - partial) / self.of;
        if v < 0.0 {
            0.0
        } else if v.is_nan() {
            v
        } else {
            v.min(1.0)
        }
    }
}

/// One active item cooldown on the local player, with a representative stack to draw it.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveCooldown {
    /// The cooldown group id (e.g. `minecraft:ender_pearl`, `minecraft:shield`).
    pub group: String,
    /// A stack from the player's inventory in this group (or a synthetic stack of the group's
    /// item if it is not currently held/in inventory).
    pub stack: Stack,
    pub cooldown: Cooldown,
}

/// The modern PvP kit consumables counted across the full inventory.
pub const KIT_COUNT: usize = 12;

/// The 12 modern PvP kit consumables counted by [`HudRecord::kit`], in fixed index order:
/// `(registry_id, short_label)`. Index 11 counts every `#minecraft:arrows` item.
pub const KIT_ITEMS: [(&str, &str); KIT_COUNT] = [
    ("minecraft:totem_of_undying", "Totem"),
    ("minecraft:splash_potion", "Splash Pot"),
    ("minecraft:golden_apple", "Gapple"),
    ("minecraft:enchanted_golden_apple", "EGapple"),
    ("minecraft:experience_bottle", "XP"),
    ("minecraft:ender_pearl", "Pearl"),
    ("minecraft:end_crystal", "Crystal"),
    ("minecraft:respawn_anchor", "Anchor"),
    ("minecraft:glowstone", "Glowstone"),
    ("minecraft:obsidian", "Obsidian"),
    ("minecraft:wind_charge", "Wind Charge"),
    ("minecraft:arrow", "Arrows"),
];

/// A minimal stack for drawing an item by its registry name when none is in the inventory
/// (e.g. an active cooldown after throwing the last pearl, or a HUD editor preview).
pub fn icon_stack(name: &str) -> Stack {
    use std::sync::Arc;

    use ruthenium_data::v26_3::registries::Item;

    use crate::item::Components;

    let item = Item::from_name(name).or_else(|| {
        (!name.contains(':'))
            .then(|| Item::from_name(&format!("minecraft:{name}")))
            .flatten()
    });
    let Some(item) = item.filter(|i| i.id() != 0) else {
        return Stack::empty();
    };
    let canonical = item.name();
    Stack {
        identity: 0,
        item: item.id() as i32,
        count: 1,
        c: Arc::new(Components {
            name: canonical,
            item_model: Some(Arc::from(canonical)),
            ..Components::default()
        }),
        ..Stack::empty()
    }
}

/// One counted kit consumable across the player's inventory.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KitCount {
    /// Representative stack (from the inventory when present, else empty).
    pub stack: Stack,
    /// Total item count across hotbar, main inventory and off-hand.
    pub count: i32,
}

/// The local player as the HUD shows it, as its last tick left it.
#[derive(Debug, Clone, PartialEq)]
pub struct HudRecord {
    /// `Hud.tickCount`: the HUD's ticks so far.
    pub ticks: i32,
    /// `canHurtPlayer` and `hasExperience`: survival or adventure mode.
    pub survival: bool,
    /// The local game mode is spectator.
    pub spectator: bool,
    /// The camera is in the eyes (`CameraType.isFirstPerson`): the crosshair is drawn only
    /// then (`Hud.extractCrosshair`).
    pub first_person: bool,
    /// The camera looks at the player from in front (`CameraType.isMirrored`): the
    /// middle of the screen is not where the player looks.
    pub camera_front: bool,
    pub hardcore: bool,
    pub health: f32,
    /// The `max_health` attribute's value.
    pub max_health: f32,
    pub absorption: f32,
    /// `damageCooldownTime`: ticks since health was last set lower (20) or higher (10).
    pub damage_cooldown: i32,
    /// `getArmorValue`.
    pub armor: i32,
    pub food: i32,
    pub saturation: f32,
    /// The player rides something alive, whose hearts take the food's place
    /// (`Hud.getVehicleMaxHearts` above 0: `Hud.java:747`, `:804-809`).
    pub vehicle_hearts: bool,
    /// What the player rides that is alive: its health and its `max_health` (0 when it
    /// rides nothing alive).
    pub vehicle_health: f32,
    pub vehicle_max_health: f32,
    /// A press of use would be taken by the main hand's item before the off hand's is
    /// tried, looking at nothing ([`crate::interact::saturation_main_hand_takes_use`]).
    pub main_hand_uses: bool,
    pub air: i32,
    pub max_air: i32,
    pub eye_in_water: bool,
    /// `isFullyFrozen` and `getPercentFrozen`.
    pub fully_frozen: bool,
    pub frozen: f32,
    pub experience_progress: f32,
    pub experience_level: i32,
    pub effects: Vec<HudEffect>,
    pub selected: i32,
    /// The hotbar's stacks and the off hand's ([`OFF_HAND`]).
    pub slots: [Stack; SLOTS],
    /// How long each still bulges, in ticks.
    pub pop: [i32; SLOTS],
    pub cooldowns: [Cooldown; SLOTS],
    /// The main hand is the left one.
    pub left_handed: bool,
    /// What the player wears: head, chest, legs, feet.
    pub armour: [Stack; 4],
    /// How many of what each hand holds (the main hand's, then the off hand's) the
    /// inventory has in all, the hand's own among them; for a bow or a crossbow, how
    /// many arrows (what it shoots, `ProjectileWeaponItem.ARROW_ONLY`).
    pub held_counts: [i32; 2],
    /// The server's ticks a second (`TickRateManager.tickrate`).
    pub tick_rate: f32,
    /// `getAttackStrengthScale(0)` and `getCurrentItemAttackStrengthDelay`.
    pub attack_strength: f32,
    pub attack_delay: f32,
    /// The crosshair is on something alive that an attack would reach.
    pub target_alive: bool,
    /// The player's own latency as the server's player list has it, in milliseconds
    /// (none while the list does not have the player).
    pub ping: Option<i32>,
    /// The server reduces the debug information (`Player.isReducedDebugInfo`).
    pub reduced_debug_info: bool,
    /// What the server says of Ruthenium's modules (`ruthenium:policy`).
    pub server_policy: std::sync::Arc<crate::policy::ServerPolicy>,
    /// The network id of the biome the player's feet are in (the environment's
    /// `biomes` name it); `None` where no chunk is.
    pub biome: Option<u16>,
    /// All active item cooldowns on the player (including items off the hotbar).
    pub active_cooldowns: Vec<ActiveCooldown>,
    /// Counts of the modern PvP kit consumables across the entire inventory.
    pub kit: [KitCount; KIT_COUNT],
    pub texts: HudTexts,
    /// The player's own hits the server took, and its hurts, by [`Self::ticks`].
    pub hits: crate::hits::HitLog,
    /// The server's ticks a second as measured from its time packets.
    pub tps: crate::tps::TpsReading,
    /// The round trips the Precise Ping module's requests measured (`None`: it is off,
    /// the server turned it off, or no echo has come yet).
    pub precise_ping: Option<crate::precise_ping::PingReading>,
    /// The spectator menu while it is open (`SpectatorGui`), drawn in place of the
    /// hotbar while the local game mode is spectator.
    pub spectator_menu: Option<crate::spectator_menu::SpectatorMenuRecord>,
    /// The pictures what the player wears lays over the view (`equippable`'s
    /// `camera_overlay` of a stack worn in its own slot, `minecraft:misc/pumpkinblur`),
    /// in `EquipmentSlot`'s order ([`overlay_worn`]).
    pub camera_overlays: Vec<std::sync::Arc<str>>,
}

impl Default for HudRecord {
    fn default() -> HudRecord {
        HudRecord {
            ticks: 0,
            survival: false,
            spectator: false,
            first_person: true,
            camera_front: false,
            hardcore: false,
            health: 0.0,
            max_health: 20.0,
            absorption: 0.0,
            damage_cooldown: 0,
            armor: 0,
            food: 0,
            saturation: 0.0,
            vehicle_hearts: false,
            vehicle_health: 0.0,
            vehicle_max_health: 0.0,
            main_hand_uses: false,
            air: MAX_AIR,
            max_air: MAX_AIR,
            eye_in_water: false,
            fully_frozen: false,
            frozen: 0.0,
            experience_progress: 0.0,
            experience_level: 0,
            effects: Vec::new(),
            selected: 0,
            slots: Default::default(),
            pop: [0; SLOTS],
            cooldowns: [Cooldown::default(); SLOTS],
            left_handed: false,
            armour: Default::default(),
            held_counts: [0; 2],
            tick_rate: 20.0,
            attack_strength: 0.0,
            attack_delay: 0.0,
            target_alive: false,
            ping: None,
            reduced_debug_info: false,
            server_policy: Default::default(),
            biome: None,
            active_cooldowns: Vec::new(),
            kit: std::array::from_fn(|_| KitCount::default()),
            texts: HudTexts::default(),
            hits: crate::hits::HitLog::default(),
            tps: crate::tps::TpsReading::default(),
            precise_ping: None,
            spectator_menu: None,
            camera_overlays: Vec::new(),
        }
    }
}

/// `EquipmentSlot.values()`, in the enum's own order (`Hud.extractCameraOverlays` goes
/// through them so).
const OVERLAY_SLOTS: [crate::item::EquipmentSlot; 8] = {
    use crate::item::EquipmentSlot as S;
    [
        S::MainHand,
        S::OffHand,
        S::Feet,
        S::Legs,
        S::Chest,
        S::Head,
        S::Body,
        S::Saddle,
    ]
};

/// The camera overlays of what `player` wears (Hud.java:284-290): each slot's stack
/// whose `equippable` is for that slot and names one, in [`OVERLAY_SLOTS`]' order.
pub fn overlay_worn(player: &LocalPlayer, out: &mut Vec<std::sync::Arc<str>>) {
    out.clear();
    for slot in OVERLAY_SLOTS {
        let stack = player.inventory.get(player.inventory.slot_of(slot));
        if let (Some(e), Some(overlay)) = (&stack.c.equippable, &stack.c.camera_overlay)
            && e.slot == slot
        {
            out.push(overlay.clone());
        }
    }
}

impl HudRecord {
    /// `Hud.getVehicleMaxHearts` (`Hud.java:747`): how many hearts the mount shows, at
    /// most thirty; none for one under 1.5 health at most, or nothing alive.
    pub fn vehicle_max_hearts(&self) -> i32 {
        if self.vehicle_max_health <= 0.0 {
            return 0;
        }
        ((self.vehicle_max_health + 0.5) as i32 / 2).min(30)
    }

    /// `Player.getXpNeededForNextLevel`.
    pub fn experience_needed(&self) -> i32 {
        let level = self.experience_level;
        if level >= 30 {
            112 + (level - 30) * 9
        } else if level >= 15 {
            37 + (level - 15) * 5
        } else {
            7 + level * 2
        }
    }

    /// Takes in the player and the HUD's state as a tick left them. `target_alive` is
    /// the frame's: whether the crosshair is on something alive within the held item's reach.
    /// `item_tags`: the server's (`#minecraft:arrows` counts a bow's arrows).
    pub fn fill(
        &mut self,
        state: &HudState,
        player: &LocalPlayer,
        hardcore: bool,
        left_handed: bool,
        target_alive: bool,
        item_tags: &crate::item::ItemTags,
    ) {
        use ruthenium_protocol::packets::play;
        let p = player;
        let mode = p.game_type();
        self.ticks = state.ticks;
        self.hits = state.hits;
        self.survival = mode == play::SURVIVAL || mode == play::ADVENTURE;
        self.spectator = mode == play::SPECTATOR;
        self.hardcore = hardcore;
        self.health = p.health;
        self.max_health = p.attributes.max_health.value() as f32;
        self.absorption = p.data.absorption;
        self.damage_cooldown = p.damage_cooldown;
        self.armor = p.attributes.armor.value().floor() as i32;
        self.food = p.food;
        self.saturation = p.saturation;
        self.air = p.data.air_supply;
        self.max_air = MAX_AIR;
        self.eye_in_water = p.is_eye_in_water();
        self.fully_frozen = p.data.ticks_frozen >= TICKS_TO_FREEZE;
        self.frozen = p.data.ticks_frozen.min(TICKS_TO_FREEZE) as f32 / TICKS_TO_FREEZE as f32;
        overlay_worn(p, &mut self.camera_overlays);
        self.experience_progress = p.experience_progress;
        self.experience_level = p.experience_level;
        self.effects.clear();
        self.effects.extend(p.effects.iter().map(HudEffect::from));
        self.selected = p.inventory.selected;
        for (slot, held) in self.slots.iter_mut().enumerate() {
            let stack = if slot == OFF_HAND {
                p.inventory.get(crate::inventory::SLOT_OFFHAND)
            } else {
                p.inventory.get(slot)
            };
            // A stack is copied only when the slot holds another.
            if held != stack {
                *held = stack.clone();
            }
            self.cooldowns[slot] = if stack.is_empty() {
                Cooldown::default()
            } else {
                p.cooldowns.of(&stack.cooldown_group())
            };
        }
        self.pop = state.pop;
        self.left_handed = left_handed;
        for (i, worn) in self.armour.iter_mut().enumerate() {
            // Head (39) down to feet (36).
            let stack = p.inventory.get(39 - i);
            if worn != stack {
                *worn = stack.clone();
            }
        }
        let held = [
            p.inventory.hand(crate::inventory::Hand::Main),
            p.inventory.hand(crate::inventory::Hand::Off),
        ];
        self.held_counts = held.map(|h| held_count(&p.inventory, h, item_tags));
        self.attack_strength = p.attack_strength_scale(0.0);
        self.attack_delay = p.attack_strength_delay();
        self.target_alive = target_alive;

        self.active_cooldowns.clear();
        for (group, cooldown) in p.cooldowns.iter() {
            let stack = (0..crate::inventory::SIZE)
                .map(|slot| p.inventory.get(slot))
                .find(|s| !s.is_empty() && s.cooldown_group() == group)
                .cloned()
                .unwrap_or_else(|| icon_stack(group));
            self.active_cooldowns.push(ActiveCooldown {
                group: group.to_owned(),
                stack,
                cooldown,
            });
        }
        self.active_cooldowns.sort_by(|a, b| {
            a.cooldown
                .left
                .total_cmp(&b.cooldown.left)
                .then_with(|| a.group.cmp(&b.group))
        });

        let mut kit_found = [false; KIT_COUNT];
        for entry in &mut self.kit {
            entry.count = 0;
        }
        for slot in 0..crate::inventory::SIZE {
            let stack = p.inventory.get(slot);
            if stack.is_empty() {
                continue;
            }
            if let Some(i) = kit_index(stack, item_tags) {
                self.kit[i].count += stack.count;
                if !kit_found[i] {
                    kit_found[i] = true;
                    if self.kit[i].stack != *stack {
                        self.kit[i].stack = stack.clone();
                    }
                }
            }
        }
        for (entry, found) in self.kit.iter_mut().zip(kit_found) {
            if !found && !entry.stack.is_empty() {
                entry.stack = Stack::empty();
            }
        }
    }
}

/// Which slot in [`KIT_ITEMS`] a stack belongs to, if any.
fn kit_index(stack: &Stack, item_tags: &crate::item::ItemTags) -> Option<usize> {
    if status_is_arrow(stack, item_tags) {
        return Some(11);
    }
    KIT_ITEMS[..11]
        .iter()
        .position(|&(id, _)| id == stack.c.name)
}

/// The item tag `#minecraft:arrows`.
const ARROWS_TAG: &str = "minecraft:arrows";
/// What it holds in vanilla's data pack (`data/minecraft/tags/item/arrows.json`): only
/// until the server has sent its tags.
const ARROWS: [&str; 3] = [
    "minecraft:arrow",
    "minecraft:tipped_arrow",
    "minecraft:spectral_arrow",
];

/// `stack.is(ItemTags.ARROWS)` (`ProjectileWeaponItem.ARROW_ONLY`), by the server's tag
/// (a data pack may change it), or vanilla's own list while the server has sent none.
fn status_is_arrow(stack: &Stack, item_tags: &crate::item::ItemTags) -> bool {
    if item_tags.knows(ARROWS_TAG) {
        item_tags.is(stack, ARROWS_TAG)
    } else {
        !stack.is_empty() && ARROWS.contains(&stack.c.name)
    }
}

/// How many of what `held` is the inventory has (`Inventory.countItem`); for a bow or a
/// crossbow, how many arrows (`BowItem.java:107`, `CrossbowItem.java:60`); nothing for
/// an empty hand.
fn held_count(
    inventory: &crate::inventory::Inventory,
    held: &Stack,
    item_tags: &crate::item::ItemTags,
) -> i32 {
    if held.is_empty() {
        return 0;
    }
    let weapon = matches!(held.c.name, "minecraft:bow" | "minecraft:crossbow");
    (0..crate::inventory::SIZE)
        .map(|i| inventory.get(i))
        .filter(|s| {
            if weapon {
                status_is_arrow(s, item_tags)
            } else {
                s.same_item(held)
            }
        })
        .map(|s| s.count)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_need_more_experience_the_higher_they_are() {
        let needed = |level| {
            HudRecord {
                experience_level: level,
                ..HudRecord::default()
            }
            .experience_needed()
        };
        assert_eq!(
            [needed(0), needed(14), needed(15), needed(29)],
            [7, 35, 37, 107]
        );
        assert_eq!([needed(30), needed(31), needed(100)], [112, 121, 742]);
    }

    /// The count goes on from the last HUD's, 20 a second since, so a blink the
    /// renderer kept from the last session (its end tick) is long past.
    #[test]
    fn a_new_hud_counts_on_from_the_last() {
        let then = Instant::now();
        assert_eq!(count_from(None, then), 0);
        assert_eq!(count_from(Some((then, 5000)), then), 5000);
        let later = then + std::time::Duration::from_millis(3020);
        assert_eq!(count_from(Some((then, 5000)), later), 5060);
        // A clock that went back counts nothing.
        assert_eq!(count_from(Some((later, 7)), then), 7);
        let mut hud = HudState::continuing();
        let p = LocalPlayer::default();
        hud.tick(&p);
        assert!(count_from(*client_count(), Instant::now()) >= 1);
    }

    #[test]
    fn a_stack_that_came_or_grew_bulges_for_five_ticks() {
        let mut hud = HudState::default();
        let one = Stack {
            identity: 1,
            item: 5,
            count: 1,
            ..Stack::empty()
        };
        let two = Stack {
            identity: 2,
            count: 2,
            ..one.clone()
        };
        hud.slot_set(3, &Stack::empty(), &one);
        assert_eq!(hud.pop[3], 5);
        hud.slot_set(3, &two, &one);
        assert_eq!(hud.pop[3], 0, "a smaller stack is at rest");
        hud.slot_set(3, &one, &two);
        hud.slot_set(3, &two, &two);
        assert_eq!(hud.pop[3], 0, "and so is one of the same size");
        hud.slot_set(3, &one, &two);
        hud.slot_set(4, &one, &Stack::empty());
        assert_eq!((hud.pop[3], hud.pop[4]), (5, 0));
        hud.slot_replaced(3);
        assert_eq!(hud.pop[3], 0);
        // Slots beyond the hotbar and the off hand are not the HUD's.
        hud.slot_set(27, &Stack::empty(), &one);
        assert_eq!(hud.pop, [0; SLOTS]);
    }

    #[test]
    fn the_selected_items_name_shows_for_forty_ticks_after_it_changes() {
        use ruthenium_protocol::item::ComponentPatch;
        use std::sync::Arc;
        let mut hud = HudState::default();
        let mut p = LocalPlayer::new();
        let mut record = HudRecord::default();
        let mut shows = |hud: &HudState, p: &LocalPlayer| {
            record.fill(hud, p, false, false, false, &crate::item::ItemTags::new());
            (record.ticks, hud.highlight())
        };
        let stack = |identity, item, added: Vec<(i32, Component)>| Stack {
            identity,
            item,
            count: 1,
            patch: Arc::new(ComponentPatch {
                added,
                removed: Vec::new(),
                ..Default::default()
            }),
            ..Stack::empty()
        };
        // Nothing in the hand: nothing to name.
        hud.tick(&p);
        assert_eq!(shows(&hud, &p), (1, 0));
        // An item comes into the selected slot: its name shows, and counts down.
        p.inventory.set(0, stack(1, 5, Vec::new()));
        hud.tick(&p);
        assert_eq!(shows(&hud, &p), (2, 40));
        hud.tick(&p);
        hud.tick(&p);
        assert_eq!(shows(&hud, &p).1, 38);
        // The same item a little more worn is another stack of the same name.
        p.inventory.set(
            0,
            stack(2, 5, vec![(Kind::Damage.id() as i32, Component::Damage(3))]),
        );
        hud.tick(&p);
        assert_eq!(shows(&hud, &p).1, 37);
        // Given a name of its own, it is named again; so is another item.
        let named = Component::Other {
            kind: Kind::CustomName.id() as i32,
            data: vec![8, 0, 1, b'x'],
        };
        p.inventory
            .set(0, stack(3, 5, vec![(Kind::CustomName.id() as i32, named)]));
        hud.tick(&p);
        assert_eq!(shows(&hud, &p).1, 40);
        hud.tick(&p);
        p.inventory.set(0, stack(4, 6, Vec::new()));
        hud.tick(&p);
        assert_eq!(shows(&hud, &p).1, 40);
        // Another slot selected, with nothing in it.
        p.inventory.selected = 1;
        hud.tick(&p);
        assert_eq!(shows(&hud, &p).1, 0);
        // A stack that bulges comes to rest tick by tick.
        hud.slot_set(0, &Stack::empty(), &stack(5, 5, Vec::new()));
        hud.tick(&p);
        hud.tick(&p);
        record.fill(&hud, &p, false, false, false, &crate::item::ItemTags::new());
        assert_eq!(record.pop[0], 3);
        assert_eq!(record.selected, 1);
        assert_eq!(record.slots[0].item, 6);
    }

    #[test]
    fn an_effect_animates_as_its_icon_fades_and_regeneration_over_the_hearts() {
        let effect = |id: MobEffect, duration, ambient| HudEffect {
            id: id.id() as i32,
            amplifier: 0,
            duration,
            ambient,
            show_icon: true,
        };
        let speed = |duration, ambient| effect(MobEffect::Speed, duration, ambient);
        for hearts in [false, true] {
            assert!(speed(200, false).animates(hearts) && speed(0, false).animates(hearts));
            assert!(!speed(201, false).animates(hearts));
            assert!(!speed(INFINITE, false).animates(hearts));
            assert!(!speed(100, true).animates(hearts));
            let wave = effect(MobEffect::Regeneration, INFINITE, true);
            assert_eq!(wave.animates(hearts), hearts);
        }
    }

    #[test]
    fn a_mounts_hearts_are_its_health_halved_and_rounded_to_thirty_at_most() {
        let hearts = |max| {
            HudRecord {
                vehicle_max_health: max,
                ..HudRecord::default()
            }
            .vehicle_max_hearts()
        };
        // `Hud.getVehicleMaxHearts`: `(int)(maxHealth + 0.5f) / 2`, at most 30.
        assert_eq!(hearts(0.0), 0);
        assert_eq!(hearts(15.0), 7);
        assert_eq!(hearts(15.5), 8);
        assert_eq!(hearts(53.0), 26);
        assert_eq!(hearts(100.0), 30);
    }

    #[test]
    fn the_record_has_the_armour_worn_and_counts_what_the_hands_hold() {
        use crate::item::Components;
        use std::sync::Arc;
        let stack = |identity, item, count, name: &'static str| Stack {
            identity,
            item,
            count,
            c: Arc::new(Components {
                name,
                ..Components::default()
            }),
            ..Stack::empty()
        };
        let mut p = LocalPlayer::new();
        let hud = HudState::default();
        let mut record = HudRecord::default();
        record.fill(&hud, &p, false, false, false, &crate::item::ItemTags::new());
        assert_eq!(record.held_counts, [0, 0]);
        assert!(record.armour.iter().all(Stack::is_empty));
        // Stone in the hand and two more stacks of it; a helmet and boots worn.
        p.inventory.set(0, stack(1, 1, 10, "minecraft:stone"));
        p.inventory.set(20, stack(2, 1, 64, "minecraft:stone"));
        p.inventory.set(35, stack(3, 1, 3, "minecraft:stone"));
        p.inventory.set(39, stack(4, 7, 1, "minecraft:iron_helmet"));
        p.inventory.set(36, stack(5, 8, 1, "minecraft:iron_boots"));
        // A bow in the other hand, and arrows of every kind, and something else.
        p.inventory.set(40, stack(6, 9, 1, "minecraft:bow"));
        let id = |name| {
            ruthenium_data::v26_3::registries::Item::from_name(name).map_or(0, |i| i.id() as i32)
        };
        p.inventory
            .set(5, stack(7, id("minecraft:arrow"), 16, "minecraft:arrow"));
        p.inventory.set(
            6,
            stack(
                8,
                id("minecraft:spectral_arrow"),
                2,
                "minecraft:spectral_arrow",
            ),
        );
        p.inventory.set(
            7,
            stack(9, id("minecraft:tipped_arrow"), 5, "minecraft:tipped_arrow"),
        );
        p.inventory
            .set(8, stack(10, 13, 7, "minecraft:firework_rocket"));
        record.fill(&hud, &p, false, false, false, &crate::item::ItemTags::new());
        assert_eq!(record.held_counts, [77, 23]);
        // A server whose data pack leaves tipped arrows out of `#minecraft:arrows`.
        let mut tags = crate::item::ItemTags::new();
        tags.set(
            "minecraft:arrows",
            ["minecraft:arrow", "minecraft:spectral_arrow"],
        );
        record.fill(&hud, &p, false, false, false, &tags);
        assert_eq!(record.held_counts, [77, 18]);
        assert_eq!(record.kit[11].count, 18);
        record.fill(&hud, &p, false, false, false, &crate::item::ItemTags::new());
        let worn: Vec<i32> = record.armour.iter().map(|s| s.item).collect();
        assert_eq!(worn, [7, 0, 0, 8]);
        // An empty main hand counts nothing, though the inventory has empty slots.
        p.inventory.selected = 1;
        record.fill(&hud, &p, false, false, false, &crate::item::ItemTags::new());
        assert_eq!(record.held_counts[0], 0);
    }

    #[test]
    fn a_cooldown_runs_out_with_the_tick() {
        let c = Cooldown {
            left: 5.0,
            of: 20.0,
        };
        assert_eq!(c.percent(0.0), 0.25);
        assert_eq!(c.percent(1.0), 0.2);
        assert_eq!(
            Cooldown {
                left: 30.0,
                of: 20.0
            }
            .percent(0.0),
            1.0
        );
        assert_eq!(
            Cooldown {
                left: 0.5,
                of: 20.0
            }
            .percent(1.0),
            0.0
        );
        assert_eq!(Cooldown::default().percent(0.5), 0.0);
    }

    #[test]
    fn fill_populates_and_sorts_active_cooldowns() {
        use std::sync::Arc;

        use crate::item::{Components, UseCooldown};

        let mut p = LocalPlayer::new();
        let hud = HudState::default();
        let mut record = HudRecord::default();

        // A shield in the off-hand and an item with a custom cooldown group in main inventory.
        let shield = Stack {
            identity: 10,
            item: 1446,
            count: 1,
            c: Arc::new(Components {
                name: "minecraft:shield",
                ..Components::default()
            }),
            ..Stack::empty()
        };
        let custom = Stack {
            identity: 11,
            item: 50,
            count: 1,
            c: Arc::new(Components {
                name: "minecraft:stick",
                use_cooldown: Some(UseCooldown {
                    seconds: 2.0,
                    group: Some("custom:dash".to_owned()),
                }),
                ..Components::default()
            }),
            ..Stack::empty()
        };
        p.inventory
            .set(crate::inventory::SLOT_OFFHAND, shield.clone());
        p.inventory.set(22, custom.clone());

        // Shield (100t), Ender Pearl not in inventory (20t), custom dash (20t), unknown group (40t).
        p.cooldowns.add("minecraft:shield", 100);
        p.cooldowns.add("minecraft:ender_pearl", 20);
        p.cooldowns.add("custom:dash", 20);
        p.cooldowns.add("custom:mystery", 40);
        p.cooldowns.add("minecraft:wind_charge", 0);

        record.fill(&hud, &p, false, false, false, &crate::item::ItemTags::new());

        // Zero-length cooldown excluded; sorted by (left asc, group asc).
        let summary: Vec<(&str, f32, f32)> = record
            .active_cooldowns
            .iter()
            .map(|c| (c.group.as_str(), c.cooldown.left, c.cooldown.of))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("custom:dash", 20.0, 20.0),
                ("minecraft:ender_pearl", 20.0, 20.0),
                ("custom:mystery", 40.0, 40.0),
                ("minecraft:shield", 100.0, 100.0),
            ]
        );
        // Custom dash uses the real inventory stack (slot 22).
        assert_eq!(record.active_cooldowns[0].stack, custom);
        // Ender pearl isn't in inventory -> synthetic stack with item model.
        assert!(!record.active_cooldowns[1].stack.is_empty());
        assert_eq!(
            record.active_cooldowns[1].stack.c.name,
            "minecraft:ender_pearl"
        );
        assert_eq!(
            record.active_cooldowns[1].stack.c.item_model.as_deref(),
            Some("minecraft:ender_pearl")
        );
        // Unknown group -> Stack::empty().
        assert!(record.active_cooldowns[2].stack.is_empty());
        // Shield -> off-hand stack.
        assert_eq!(record.active_cooldowns[3].stack, shield);

        // After ticking past 20 ticks, the 20-tick cooldowns disappear.
        for _ in 0..20 {
            p.cooldowns.tick();
        }
        record.fill(&hud, &p, false, false, false, &crate::item::ItemTags::new());
        let groups: Vec<&str> = record
            .active_cooldowns
            .iter()
            .map(|c| c.group.as_str())
            .collect();
        assert_eq!(groups, vec!["custom:mystery", "minecraft:shield"]);
        assert_eq!(record.active_cooldowns[0].cooldown.left, 20.0);
        assert_eq!(record.active_cooldowns[1].cooldown.left, 80.0);
    }

    #[test]
    fn fill_counts_all_twelve_pvp_kit_consumables() {
        use std::sync::Arc;

        use crate::item::Components;

        let make = |identity, item, count, name: &'static str, potion_color: Option<u32>| Stack {
            identity,
            item,
            count,
            c: Arc::new(Components {
                name,
                potion_color,
                ..Components::default()
            }),
            ..Stack::empty()
        };

        let mut p = LocalPlayer::new();
        let hud = HudState::default();
        let mut record = HudRecord::default();

        // Off-hand totem + two more in main inventory.
        p.inventory.set(
            crate::inventory::SLOT_OFFHAND,
            make(1, 1454, 1, "minecraft:totem_of_undying", None),
        );
        p.inventory
            .set(10, make(2, 1454, 1, "minecraft:totem_of_undying", None));
        p.inventory
            .set(11, make(3, 1454, 1, "minecraft:totem_of_undying", None));
        // Splash potions with distinct tints: first stack's tint is preserved.
        p.inventory.set(
            2,
            make(4, 1442, 1, "minecraft:splash_potion", Some(0xF82423)),
        );
        p.inventory.set(
            15,
            make(5, 1442, 1, "minecraft:splash_potion", Some(0x385DC6)),
        );
        // Rest of the kit consumables.
        p.inventory
            .set(3, make(6, 1100, 32, "minecraft:golden_apple", None));
        p.inventory.set(
            4,
            make(7, 1101, 2, "minecraft:enchanted_golden_apple", None),
        );
        p.inventory
            .set(5, make(8, 1368, 64, "minecraft:experience_bottle", None));
        p.inventory
            .set(6, make(9, 1265, 16, "minecraft:ender_pearl", None));
        p.inventory
            .set(7, make(10, 1433, 64, "minecraft:end_crystal", None));
        p.inventory
            .set(8, make(11, 1549, 12, "minecraft:respawn_anchor", None));
        p.inventory
            .set(12, make(12, 441, 24, "minecraft:glowstone", None));
        p.inventory
            .set(13, make(13, 394, 48, "minecraft:obsidian", None));
        p.inventory
            .set(14, make(14, 1370, 16, "minecraft:wind_charge", None));
        // All three arrow kinds sum into index 11.
        p.inventory
            .set(20, make(15, 1009, 10, "minecraft:arrow", None));
        p.inventory
            .set(21, make(16, 1444, 5, "minecraft:tipped_arrow", None));
        p.inventory
            .set(22, make(17, 1443, 3, "minecraft:spectral_arrow", None));
        // Non-kit item is ignored.
        p.inventory
            .set(23, make(18, 1, 64, "minecraft:stone", None));

        record.fill(&hud, &p, false, false, false, &crate::item::ItemTags::new());

        let counts: [i32; KIT_COUNT] = record.kit.each_ref().map(|k| k.count);
        assert_eq!(counts, [3, 2, 32, 2, 64, 16, 64, 12, 24, 48, 16, 18]);
        // First matching stack is kept (slot 2 splash potion with healing red tint).
        assert_eq!(record.kit[1].stack.identity, 4);
        assert_eq!(record.kit[1].stack.c.potion_color, Some(0xF82423));
        // First totem scanned is slot 10 (before off-hand slot 40).
        assert_eq!(record.kit[0].stack.identity, 2);
        // First arrow scanned is slot 20.
        assert_eq!(record.kit[11].stack.identity, 15);

        // Removing all splash potions clears count to 0 and stack to empty.
        p.inventory.set(2, Stack::empty());
        p.inventory.set(15, Stack::empty());
        record.fill(&hud, &p, false, false, false, &crate::item::ItemTags::new());
        assert_eq!(record.kit[1].count, 0);
        assert!(record.kit[1].stack.is_empty());
        // Other items remain intact.
        assert_eq!(record.kit[5].count, 16);
    }

    #[test]
    fn icon_stack_resolves_known_items_and_rejects_unknown_or_air() {
        let pearl = icon_stack("minecraft:ender_pearl");
        assert!(!pearl.is_empty());
        assert_eq!(pearl.c.name, "minecraft:ender_pearl");
        assert_eq!(pearl.c.item_model.as_deref(), Some("minecraft:ender_pearl"));

        let bare = icon_stack("shield");
        assert!(!bare.is_empty());
        assert_eq!(bare.c.name, "minecraft:shield");

        assert!(icon_stack("minecraft:air").is_empty());
        assert!(icon_stack("custom:does_not_exist").is_empty());
    }
}
