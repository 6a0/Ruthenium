//! What clicking an entity does on the client (`Player.interactOn`): each class's
//! `interact` and `mobInteract` as they run there, with `Mob`'s, `Animal`'s and
//! `AgeableMob`'s under them, and the held item's `interactLivingEntity` tried after
//! (equipping a saddle, harness or armour, a name tag, a dye).
//!
//! The answer matters to the server: a click that passes goes on to the held item's own
//! use, and so to a `use_item` packet, which vanilla doesn't send after a cow is milked
//! or a trader opened. Besides it the client does what vanilla's does before the server
//! says so: the item it uses up or fills, what is changed of the entity
//! ([`ClickState`]), and the few sounds the server leaves to it. What only the server
//! does (taming, love, temper, riding, trading, most sounds) isn't done here.

use std::sync::Arc;

use ruthenium_audio::SoundSource;
use ruthenium_prepare::exporters::EntityTypeData;
use ruthenium_protocol::item::HolderSet;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::play::{self, DataValue};

use super::look::Look;
use super::mob::MobExtra;
use super::{Entities, Entity, pose};
use crate::block::Class as BlockClass;
use crate::blocks::Blocks;
use crate::interact::Outcome;
use crate::inventory::Hand;
use crate::item::{EquipmentSlot, ItemTags, Items, Stack};
use crate::player::LocalPlayer;
use crate::sound::{Pitch, SoundAt, UseSound};
use crate::use_on::filled_result;
use crate::vehicle::{HORSE_TAMED, RideKind};

/// What an entity is to a click, by its class.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Kind {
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
    /// `AbstractBoat` (rafts too), and `AbstractChestBoat`.
    Boat {
        chest: bool,
    },
    /// `AbstractCow`, and `MushroomCow`.
    Cow {
        mooshroom: bool,
    },
    Goat,
    Sheep,
    Wolf,
    Cat,
    Ocelot,
    Parrot,
    Panda,
    Bee,
    Armadillo,
    Axolotl,
    /// Any other `Animal`, by its food's tag (none: it eats nothing).
    Animal {
        food: Option<&'static str>,
    },
    /// Any other `AgeableMob`.
    Ageable,
    Villager,
    WanderingTrader,
    Dolphin,
    Allay,
    /// `AbstractFish`, but a tadpole.
    Fish,
    Tadpole,
    CopperGolem,
    IronGolem,
    SnowGolem,
    Creeper,
    SulfurCube,
    Piglin,
    Bogged,
    ZombieVillager,
    /// Any other `Mob`.
    Mob,
    ArmorStand,
    Cushion,
    /// Item frames, glowing ones too.
    ItemFrame,
    LeashKnot,
    Interaction,
    /// `Minecart`, `AbstractMinecartContainer`, and those with a command block or a
    /// furnace.
    Minecart,
    ContainerCart,
    CommandCart,
    FurnaceCart,
    /// Anything else: `Entity.interact`.
    #[default]
    Other,
}

impl Kind {
    /// The kind a type is.
    pub(crate) fn of(d: &EntityTypeData) -> Kind {
        let is = |class: &str| d.is(class);
        // The first class that fits: those below another come before it.
        let kinds = [
            ("AbstractChestBoat", Kind::Boat { chest: true }),
            ("AbstractBoat", Kind::Boat { chest: false }),
            ("CamelHusk", Kind::Camel { husk: true }),
            ("Camel", Kind::Camel { husk: false }),
            ("Llama", Kind::Chested { llama: true }),
            ("AbstractChestedHorse", Kind::Chested { llama: false }),
            ("ZombieHorse", Kind::ZombieHorse),
            ("SkeletonHorse", Kind::SkeletonHorse),
            ("Horse", Kind::Horse),
            ("Pig", Kind::Pig),
            ("Strider", Kind::Strider),
            ("HappyGhast", Kind::HappyGhast),
            ("AbstractNautilus", Kind::Nautilus),
            ("MushroomCow", Kind::Cow { mooshroom: true }),
            ("AbstractCow", Kind::Cow { mooshroom: false }),
            ("Goat", Kind::Goat),
            ("Sheep", Kind::Sheep),
            ("Wolf", Kind::Wolf),
            ("Cat", Kind::Cat),
            ("Ocelot", Kind::Ocelot),
            ("Parrot", Kind::Parrot),
            ("Panda", Kind::Panda),
            ("Bee", Kind::Bee),
            ("Armadillo", Kind::Armadillo),
            ("Axolotl", Kind::Axolotl),
            ("Villager", Kind::Villager),
            ("WanderingTrader", Kind::WanderingTrader),
            ("Dolphin", Kind::Dolphin),
            ("SulfurCube", Kind::SulfurCube),
            ("Allay", Kind::Allay),
            ("Tadpole", Kind::Tadpole),
            ("AbstractFish", Kind::Fish),
            ("CopperGolem", Kind::CopperGolem),
            ("IronGolem", Kind::IronGolem),
            ("SnowGolem", Kind::SnowGolem),
            ("Creeper", Kind::Creeper),
            ("Piglin", Kind::Piglin),
            ("Bogged", Kind::Bogged),
            ("ZombieVillager", Kind::ZombieVillager),
            ("ArmorStand", Kind::ArmorStand),
            ("Cushion", Kind::Cushion),
            ("ItemFrame", Kind::ItemFrame),
            ("LeashFenceKnotEntity", Kind::LeashKnot),
            ("Interaction", Kind::Interaction),
            ("Minecart", Kind::Minecart),
            ("AbstractMinecartContainer", Kind::ContainerCart),
            ("MinecartCommandBlock", Kind::CommandCart),
            ("MinecartFurnace", Kind::FurnaceCart),
        ];
        if let Some((_, kind)) = kinds.into_iter().find(|(class, _)| is(class)) {
            kind
        } else if is("Animal") {
            let foods = [
                ("Chicken", "minecraft:chicken_food"),
                ("Fox", "minecraft:fox_food"),
                ("Frog", "minecraft:frog_food"),
                ("Hoglin", "minecraft:hoglin_food"),
                ("Rabbit", "minecraft:rabbit_food"),
                ("Sniffer", "minecraft:sniffer_food"),
                ("Turtle", "minecraft:turtle_food"),
            ];
            let food = foods.into_iter().find(|(class, _)| is(class));
            Kind::Animal {
                food: food.map(|(_, tag)| tag),
            }
        } else if is("AgeableMob") {
            Kind::Ageable
        } else if is("Mob") {
            Kind::Mob
        } else {
            Kind::Other
        }
    }

    /// The items its `isFood` takes.
    fn food(self, e: &Entity) -> &'static str {
        match self {
            Kind::Horse | Kind::SkeletonHorse | Kind::Chested { llama: false } => {
                "minecraft:horse_food"
            }
            Kind::ZombieHorse => "minecraft:zombie_horse_food",
            Kind::Chested { llama: true } => "minecraft:llama_food",
            Kind::Camel { husk: false } => "minecraft:camel_food",
            Kind::Camel { husk: true } => "minecraft:camel_husk_food",
            Kind::Pig => "minecraft:pig_food",
            Kind::Strider => "minecraft:strider_food",
            Kind::HappyGhast => "minecraft:happy_ghast_food",
            Kind::Nautilus if !e.tame && !e.baby => "minecraft:nautilus_taming_items",
            Kind::Nautilus => "minecraft:nautilus_food",
            Kind::Cow { .. } => "minecraft:cow_food",
            Kind::Goat => "minecraft:goat_food",
            Kind::Sheep => "minecraft:sheep_food",
            Kind::Wolf => "minecraft:wolf_food",
            Kind::Cat => "minecraft:cat_food",
            Kind::Ocelot => "minecraft:ocelot_food",
            Kind::Panda => "minecraft:panda_food",
            Kind::Bee => "minecraft:bee_food",
            Kind::Armadillo => "minecraft:armadillo_food",
            Kind::Axolotl => "minecraft:axolotl_food",
            Kind::Tadpole => "minecraft:frog_food",
            Kind::SulfurCube => "minecraft:sulfur_cube_food",
            Kind::Animal { food: Some(tag) } => tag,
            _ => "",
        }
    }

    /// Whether `Leashable`: every `Mob`, and boats.
    pub(super) fn leashable(self, e: &Entity) -> bool {
        e.info.mob || matches!(self, Kind::Boat { .. })
    }
}

/// The ids of the synched data only a click reads.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Fields {
    /// `TamableAnimal.DATA_OWNERUUID_ID`.
    owner: Option<u8>,
    /// The one yes or no that decides about its kind ([`Facts::flag`]).
    flag: Option<u8>,
    /// `Panda.DATA_ID_FLAGS` and `MAIN_GENE_ID`, `SulfurCube.MAX_FUSE`.
    panda_flags: Option<u8>,
    panda_gene: Option<u8>,
    fuse: Option<u8>,
    /// `MinecartCommandBlock.DATA_ID_COMMAND_NAME` and `DATA_ID_LAST_OUTPUT`.
    pub(crate) command: Option<u8>,
    pub(crate) last_output: Option<u8>,
}

impl Fields {
    pub(crate) fn of(d: &EntityTypeData) -> Fields {
        Fields {
            owner: d.field("TamableAnimal.DATA_OWNERUUID_ID"),
            flag: [
                "Interaction.DATA_RESPONSE_ID",
                "Allay.DATA_CAN_DUPLICATE",
                "Ocelot.DATA_TRUSTING",
                "Goat.DATA_IS_SCREAMING_GOAT",
                "Bogged.DATA_SHEARED",
                "Piglin.DATA_IS_DANCING",
            ]
            .into_iter()
            .find_map(|name| d.field(name)),
            panda_flags: d.field("Panda.DATA_ID_FLAGS"),
            panda_gene: d.field("Panda.MAIN_GENE_ID"),
            fuse: d.field("SulfurCube.MAX_FUSE"),
            command: d.field("MinecartCommandBlock.DATA_ID_COMMAND_NAME"),
            last_output: d.field("MinecartCommandBlock.DATA_ID_LAST_OUTPUT"),
        }
    }
}

/// What only a click asks of an entity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Facts {
    /// Whose it is (`TamableAnimal.getOwnerReference`).
    owner: Option<u128>,
    /// An interaction answers with a swing, an allay can duplicate, an ocelot trusts, a
    /// goat screams, a bogged is sheared, a piglin dances.
    flag: bool,
    panda_on_back: bool,
    panda_worried: bool,
    /// `SulfurCube.isPrimed`.
    primed: bool,
    /// `Leashable.LeashData.delayedLeashHolderId`: who holds its leash (0: no one).
    leash: i32,
    /// `MushroomCow.stewEffects`, once this client fed it a flower.
    stewed: bool,
    /// `MinecartFurnace.fuel`, what this client put in it.
    fuel: i32,
}

impl Facts {
    pub(crate) fn of(kind: Kind) -> Facts {
        Facts {
            owner: None,
            flag: kind == Kind::Allay,
            panda_on_back: false,
            panda_worried: false,
            primed: false,
            leash: 0,
            stewed: false,
            fuel: 0,
        }
    }

    /// One field of entity data.
    pub(crate) fn set_data(&mut self, f: &Fields, field: u8, value: &DataValue) {
        let is = |id: Option<u8>| id == Some(field);
        match value {
            DataValue::OptionalEntity(owner) if is(f.owner) => self.owner = *owner,
            DataValue::Boolean(b) if is(f.flag) => self.flag = *b,
            DataValue::Byte(b) if is(f.panda_flags) => self.panda_on_back = b & 16 != 0,
            // `Gene.WORRIED` (dominant: the hidden one doesn't matter).
            DataValue::Byte(b) if is(f.panda_gene) => self.panda_worried = *b == 2,
            DataValue::Int(n) if is(f.fuse) => self.primed = *n >= 0,
            _ => {}
        }
    }

    /// `handleEntityLinkPacket` (`setDelayedLeashHolderId`).
    pub(crate) fn set_leash(&mut self, holder: i32) {
        self.leash = holder;
    }

    pub(crate) fn leash(&self) -> i32 {
        self.leash
    }
}

/// A command block minecart's `BaseCommandBlock` as this client knows it.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandCart {
    pub command: String,
    /// `getLastOutput`: none is empty.
    pub last_output: Option<Arc<Tag>>,
    /// `isTrackOutput`: the server never tells, so on until it is switched off here.
    pub track_output: bool,
}

impl CommandCart {
    pub(crate) fn of(kind: Kind) -> Option<Box<CommandCart>> {
        (kind == Kind::CommandCart).then(|| {
            Box::new(CommandCart {
                command: String::new(),
                last_output: None,
                track_output: true,
            })
        })
    }

    /// `onSyncedDataUpdated`.
    pub(crate) fn set_data(&mut self, f: &Fields, field: u8, value: &DataValue) {
        match value {
            DataValue::String(s) if f.command == Some(field) => self.command.clone_from(s),
            DataValue::Component(t) if f.last_output == Some(field) => {
                self.last_output = Some(Arc::new(t.clone()));
            }
            _ => {}
        }
    }
}

/// What a click changes of an entity on the client, until the server's data says
/// otherwise. Clicks in the same tick see what the ones before them changed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ClickState {
    pub(crate) health: f32,
    pub(crate) chested: bool,
    pub(crate) age_locked: bool,
    pub(crate) age_lock_timer: i32,
    /// The saddle and body slots (`equipBodyArmor`, shears), and the main hand (an
    /// allay's, a copper golem's).
    pub(crate) saddle: Stack,
    pub(crate) body: Stack,
    pub(crate) main_hand: Stack,
    /// A wolf's collar.
    pub(crate) collar: Option<u8>,
    pub(crate) facts: Facts,
    /// What was leashed to it is loose.
    pub(crate) freed: bool,
    /// Scooped up in a bucket (`Entity.discard`): it leaves the level.
    pub(crate) discarded: bool,
}

impl ClickState {
    pub(crate) fn of(e: &Entity) -> ClickState {
        let m = e.mob.as_deref();
        let slot = |item: fn(&super::mob::MobSim) -> &Stack| {
            m.map(|m| item(m).clone()).unwrap_or_default()
        };
        ClickState {
            health: e.health,
            chested: e.chested,
            age_locked: e.age_locked,
            age_lock_timer: e.age_lock_timer,
            saddle: slot(|m| &m.saddle_item),
            body: slot(|m| &m.body_item),
            main_hand: slot(|m| &m.held[0]),
            collar: match m.map(|m| &m.extra) {
                Some(MobExtra::Wolf { collar, .. }) => Some(*collar),
                _ => None,
            },
            facts: e.facts,
            freed: false,
            discarded: false,
        }
    }
}

impl Entity {
    /// Puts back what a click changed (`ClickState`).
    pub(crate) fn set_click_state(&mut self, s: ClickState) {
        self.health = s.health;
        self.chested = s.chested;
        self.age_locked = s.age_locked;
        self.age_lock_timer = s.age_lock_timer;
        self.facts = s.facts;
        let name = |s: &Stack| (!s.is_empty()).then_some(s.c.name);
        self.saddled = name(&s.saddle) == Some("minecraft:saddle");
        // As `Entities::set_equipment` reads the body slot.
        self.body_armor = name(&s.body).is_some_and(|n| n.ends_with("_harness"))
            || name(&s.body).is_some() && self.info.ride != RideKind::HappyGhast;
        if let Some(m) = self.mob.as_deref_mut() {
            m.saddle_item = s.saddle;
            m.body_item = s.body;
            m.held[0] = s.main_hand;
            if let (MobExtra::Wolf { collar, .. }, Some(c)) = (&mut m.extra, s.collar) {
                *collar = c;
            }
        }
    }
}

/// What the click reads besides the entity and the player.
pub(crate) struct Lookup<'a> {
    pub(crate) items: Option<&'a Items>,
    pub(crate) item_tags: Option<&'a ItemTags>,
    pub(crate) blocks: Option<&'a Blocks>,
    pub(crate) entities: &'a Entities,
    /// The player's UUID, as its animals name their owner.
    pub(crate) uuid: u128,
    pub(crate) thundering: bool,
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

/// A click on an entity, as it runs on the client.
pub(crate) struct Click<'a, 'p> {
    pub(crate) e: &'a Entity,
    pub(crate) kind: Kind,
    pub(crate) s: &'a mut ClickState,
    pub(crate) p: &'p mut LocalPlayer,
    pub(crate) hand: Hand,
    pub(crate) look: Lookup<'a>,
    /// The sounds the server leaves to the player's client.
    pub(crate) sounds: &'a mut Vec<UseSound>,
}

impl Click<'_, '_> {
    /// `Entity.interact` and, when it passes, the held item's `interactLivingEntity`
    /// (`Player.interactOn`).
    pub(crate) fn run(&mut self) -> Outcome {
        let r = self.interact();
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

    /// Each class's `interact`.
    fn interact(&mut self) -> Outcome {
        let sec = self.p.secondary_use();
        match self.kind {
            Kind::Boat { chest } => {
                let r = self.boat();
                // `AbstractChestBoat`: with no seat to take (the player sneaks, or its
                // rower sits under water) the chest opens.
                if chest && !r.consumes_action() {
                    Outcome::Success
                } else {
                    r
                }
            }
            // The server says what goes on or comes off.
            Kind::ArmorStand if !self.e.marker && !self.holds("minecraft:name_tag") => {
                Outcome::Consume
            }
            Kind::Cushion | Kind::Minecart => {
                if sec || self.vehicle() {
                    Outcome::Pass
                } else {
                    Outcome::Consume
                }
            }
            Kind::ItemFrame => {
                let framed = matches!(&self.e.look, Some(Look::ItemFrame { item, .. })
                    if !item.is_empty());
                if framed || !self.held().is_empty() {
                    Outcome::Success
                } else {
                    Outcome::Pass
                }
            }
            Kind::LeashKnot | Kind::ContainerCart => Outcome::Success,
            Kind::Interaction => {
                if self.s.facts.flag {
                    Outcome::Success
                } else {
                    Outcome::Consume
                }
            }
            // (`openMinecartCommandBlock` is the caller's.)
            Kind::CommandCart => {
                if self.p.can_use_game_master_blocks() {
                    Outcome::Success
                } else {
                    Outcome::Pass
                }
            }
            Kind::FurnaceCart => {
                // `addFuel`.
                if self.held_is("minecraft:furnace_minecart_fuel")
                    && self.s.facts.fuel + 3600 <= 32000
                {
                    self.s.facts.fuel += 3600;
                    self.consume();
                }
                Outcome::Success
            }
            Kind::ArmorStand | Kind::Other => self.entity(),
            _ => self.mob(),
        }
    }

    fn held(&self) -> &Stack {
        self.p.hand(self.hand)
    }

    fn holds(&self, name: &str) -> bool {
        let s = self.held();
        !s.is_empty() && s.c.name == name
    }

    fn held_is(&self, tag: &str) -> bool {
        self.look.is(self.held(), tag)
    }

    fn holding_either(&self, name: &str) -> bool {
        Hand::BOTH
            .iter()
            .any(|&h| !self.p.hand(h).is_empty() && self.p.hand(h).c.name == name)
    }

    fn is_food(&self) -> bool {
        self.look.is(self.held(), self.kind.food(self.e))
    }

    fn alive(&self) -> bool {
        !self.e.removed && !self.s.discarded && (!self.e.info.living || self.s.health > 0.0)
    }

    fn tamed(&self) -> bool {
        match self.kind {
            // `Camel.isTamed`.
            Kind::Camel { .. } => true,
            Kind::Nautilus | Kind::Wolf | Kind::Cat | Kind::Parrot => self.e.tame,
            _ => self.e.horse_flags & HORSE_TAMED != 0,
        }
    }

    /// `TamableAnimal.isOwnedBy(player)`.
    fn owned(&self) -> bool {
        self.s.facts.owner == Some(self.look.uuid)
    }

    fn hurt(&self) -> bool {
        self.s.health < self.max_health()
    }

    /// A sound the client plays with the entity (`level.playSound(player, entity, ...)`).
    fn sound(&mut self, event: &'static str, source: SoundSource, volume: f32) {
        self.sounds.push(UseSound {
            source,
            volume,
            at: SoundAt::Entity {
                id: self.e.id,
                position: self.e.position,
            },
            ..UseSound::player(self.e.position, event)
        });
    }

    /// A new item for one of the held (`ItemUtils.createFilledResult`).
    fn fill(&mut self, name: &str, limit_creative: bool) {
        let id = ruthenium_data::v26_3::registries::Item::from_name(name);
        if let (Some(items), Some(id)) = (self.look.items, id) {
            let made = items.new_stack(id.id() as i32, 1);
            filled_result(self.p, self.hand, made, limit_creative);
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

    /// `Mob.usePlayerItem`: one used up, its use remainder in the hand if it was the last.
    fn use_player_item(&mut self) {
        // Those that eat out of a bucket leave its water.
        let water = match self.kind {
            Kind::Axolotl => self.holds("minecraft:tropical_fish_bucket"),
            Kind::Nautilus => self.held_is("minecraft:nautilus_bucket_food"),
            _ => false,
        };
        if water {
            return self.fill("minecraft:water_bucket", true);
        }
        let before = self.held().clone();
        self.consume();
        let Some(remainder) = before.c.remainder.clone() else {
            return;
        };
        // `UseRemainder.convertIntoRemainder`; of a stack with some left, the server
        // hands it out (`handleExtraItemsCreatedOnUse` does nothing on the client).
        let now = self.held();
        if !self.p.infinite_materials() && now.count < before.count && now.is_empty() {
            self.p.inventory.set_hand(self.hand, remainder.copy());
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
                    EquipmentSlot::MainHand => self.s.main_hand.clone(),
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
        match (self.kind, slot) {
            // `Horse`, `Llama`, `SkeletonHorse` and `ZombieHorse` use every slot.
            (
                Kind::Horse
                | Kind::ZombieHorse
                | Kind::SkeletonHorse
                | Kind::Chested { llama: true },
                _,
            ) => true,
            // `AbstractHorse`.
            (Kind::Chested { llama: false } | Kind::Camel { .. }, EquipmentSlot::Saddle) => {
                grown && self.tamed()
            }
            (Kind::Pig | Kind::Strider, EquipmentSlot::Saddle) => grown,
            (Kind::HappyGhast | Kind::SulfurCube, EquipmentSlot::Body) => grown,
            (Kind::Nautilus, EquipmentSlot::Saddle | EquipmentSlot::Body) => grown && self.tamed(),
            _ => true,
        }
    }

    /// `LivingEntity.isEquippableInSlot`.
    fn is_equippable_in_slot(&self, stack: &Stack, slot: EquipmentSlot) -> bool {
        if self.kind == Kind::SulfurCube && slot == EquipmentSlot::Body {
            return self.look.is(stack, SWALLOWABLE);
        }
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
    /// (`Equippable.equipOnTarget`), a name tag with a name (`NameTagItem`; players
    /// aren't saved, so they take none), a dye on a sheep (`DyeItem`).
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
        if held.c.name == "minecraft:name_tag"
            && held.c.custom_name.is_some()
            && !self.e.info.player
        {
            return Outcome::Success;
        }
        if held.c.is("DyeItem")
            && self.alive()
            && let Some(MobExtra::Sheep {
                colour,
                sheared: false,
                ..
            }) = self.e.mob.as_ref().map(|m| &m.extra)
            && held.c.dye.is_some_and(|d| d != *colour)
        {
            self.sound("minecraft:item.dye.use", SoundSource::Players, 1.0);
            return Outcome::Success;
        }
        Outcome::Pass
    }

    /// `Leashable.getLeashHolder`, once the level has it.
    fn leash_holder(&self) -> Option<i32> {
        let id = self.s.facts.leash;
        let known = id == self.p.entity_id || self.look.entities.get(id).is_some();
        (id != 0 && known).then_some(id)
    }

    /// `shearOffAllLeashConnections`: its own leash, and those tied to it.
    fn shear_leashes(&mut self) -> bool {
        let own = self.kind.leashable(self.e) && self.leash_holder().is_some();
        if own {
            self.s.facts.leash = 0;
        }
        let (id, freed) = (self.e.id, self.s.freed);
        let others = !freed && (self.look.entities.iter()).any(|e| e.facts.leash == id);
        self.s.freed |= others;
        own || others
    }

    /// `Entity.interact` (the part the client runs): shears cut leashes, or shear off
    /// what can be; a click undoes the leash the player holds; a lead held for one no
    /// player holds is the server's to tie.
    fn entity(&mut self) -> Outcome {
        if self.holds("minecraft:shears") {
            // `canShearEquipment`.
            let may = if self.kind == Kind::Wolf {
                self.owned()
            } else {
                !self.vehicle()
            };
            if self.shear_leashes()
                || self.e.info.mob && may && !self.p.secondary_use() && self.shear_equipment()
            {
                return Outcome::Success;
            }
        }
        if self.alive() && self.kind.leashable(self.e) {
            let holder = self.leash_holder();
            if holder == Some(self.p.entity_id) {
                return Outcome::Success;
            }
            let a_players = holder
                .and_then(|id| self.look.entities.get(id))
                .is_some_and(|e| e.info.player);
            if self.holds("minecraft:lead") && !a_players {
                return Outcome::Consume;
            }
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
        if self.p.secondary_use() || out_of_control >= 60.0 {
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
        match self.kind {
            Kind::Horse | Kind::ZombieHorse | Kind::Chested { .. } => {
                let open_inventory = !self.e.baby && self.tamed() && sec;
                // A foal held out a golden dandelion goes on to have its age locked
                // (not a zombie horse's).
                let dandelion = self.kind != Kind::ZombieHorse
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
                    if matches!(self.kind, Kind::Chested { .. })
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
            Kind::SkeletonHorse => {
                if self.tamed() {
                    self.horse()
                } else {
                    Outcome::Pass
                }
            }
            Kind::Camel { .. } => {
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
            Kind::Pig | Kind::Strider => {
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
            Kind::HappyGhast => {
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
            Kind::Nautilus => {
                if self.e.baby {
                    return self.animal();
                }
                if self.tamed() && sec {
                    return Outcome::Success;
                }
                if held_something {
                    // (Taming a wild one is the server's.)
                    if self.is_food() && self.hurt() {
                        self.feed(2.0, 1.0);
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
            _ => self.creature(),
        }
    }

    /// The `mobInteract` of those that aren't ridden.
    fn creature(&mut self) -> Outcome {
        let extra = self.e.mob.as_ref().map(|m| &m.extra);
        let grown = !self.e.baby;
        let shears = self.holds("minecraft:shears");
        let done = |taken| {
            if taken {
                Outcome::Success
            } else {
                Outcome::Pass
            }
        };
        match self.kind {
            Kind::Cow { mooshroom: true } if self.holds("minecraft:bowl") && grown => {
                let stewed = std::mem::take(&mut self.s.facts.stewed);
                self.fill(
                    if stewed {
                        "minecraft:suspicious_stew"
                    } else {
                        "minecraft:mushroom_stew"
                    },
                    false,
                );
                Outcome::Success
            }
            Kind::Cow { mooshroom: true } if shears && grown => Outcome::Success,
            Kind::Cow { mooshroom: true }
                if grown
                    && matches!(extra, Some(MobExtra::Mooshroom { brown: true }))
                    && self.is_flower() =>
            {
                if !self.s.facts.stewed {
                    self.consume();
                    self.s.facts.stewed = true;
                }
                Outcome::Success
            }
            Kind::Cow { .. } | Kind::Goat if self.holds("minecraft:bucket") && grown => {
                let event = match self.kind {
                    Kind::Goat if self.s.facts.flag => "minecraft:entity.goat.screaming.milk",
                    Kind::Goat => "minecraft:entity.goat.milk",
                    _ => "minecraft:entity.cow.milk",
                };
                self.sounds.push(UseSound::player(self.p.position, event));
                self.fill("minecraft:milk_bucket", true);
                Outcome::Success
            }
            Kind::Sheep if shears => Outcome::Consume,
            Kind::Wolf if self.tamed() => self.tame_wolf(),
            Kind::Cat if self.tamed() => {
                if !self.owned() {
                    return self.animal();
                }
                if self.held_is("minecraft:cat_collar_dyes") {
                    let collar = match extra {
                        Some(MobExtra::Cat { collar, .. }) => Some(*collar),
                        _ => None,
                    };
                    if self.held().c.dye.is_some_and(|d| Some(d) != collar) {
                        return Outcome::Success;
                    }
                } else if self.is_food() && self.hurt() {
                    return Outcome::Success;
                }
                let r = self.animal();
                // It sits down or gets up.
                if r.consumes_action() {
                    r
                } else {
                    Outcome::Success
                }
            }
            // Taming is the server's.
            Kind::Cat if self.is_food() => Outcome::Success,
            Kind::Ocelot
                if !self.s.facts.flag && self.is_food() && {
                    let (a, b) = (self.p.position, self.e.position);
                    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>() < 9.0
                } =>
            {
                self.use_player_item();
                Outcome::Success
            }
            Kind::Parrot => {
                let eats = !self.e.tame && self.held_is("minecraft:parrot_food");
                if eats || self.held_is("minecraft:parrot_poisonous_food") {
                    self.use_player_item();
                    Outcome::Success
                } else if self.e.on_ground && self.e.tame && self.owned() {
                    Outcome::Success
                } else {
                    self.animal()
                }
            }
            Kind::Panda => {
                if self.s.facts.panda_worried && self.look.thundering {
                    Outcome::Pass
                } else if self.s.facts.panda_on_back {
                    self.s.facts.panda_on_back = false;
                    Outcome::Success
                } else if self.is_food() {
                    // (A grown one is the server's.)
                    if self.can_age_up() {
                        self.use_player_item();
                        Outcome::Consume
                    } else {
                        Outcome::Pass
                    }
                } else if self.e.baby && self.holding_either("minecraft:golden_dandelion") {
                    self.animal()
                } else {
                    Outcome::Pass
                }
            }
            // `FlowerBlock.getBeeInteractionEffect`: wither roses and eyeblossoms.
            Kind::Bee
                if self.is_food()
                    && (self.holds("minecraft:wither_rose")
                        || self.held().c.name.ends_with("_eyeblossom")) =>
            {
                self.use_player_item();
                Outcome::Success
            }
            Kind::Armadillo => {
                if self.holds("minecraft:brush") && grown {
                    Outcome::Success
                } else if matches!(extra, Some(MobExtra::Armadillo { state, .. }) if *state != 0) {
                    Outcome::Fail
                } else {
                    self.animal()
                }
            }
            Kind::Axolotl | Kind::Fish => {
                if self.holds("minecraft:water_bucket") && self.alive() {
                    self.scoop()
                } else {
                    self.animal()
                }
            }
            Kind::Tadpole => {
                if self.is_food() && !self.s.age_locked {
                    self.consume();
                    Outcome::Success
                } else if self.dandelion(true) {
                    Outcome::Success
                } else if self.holds("minecraft:water_bucket") && self.alive() {
                    self.scoop()
                } else {
                    Outcome::Pass
                }
            }
            Kind::Villager if self.e.pose != pose::SLEEPING => Outcome::Success,
            Kind::WanderingTrader if grown => Outcome::Consume,
            Kind::Dolphin if self.held_is("minecraft:fishes") => {
                self.consume();
                Outcome::Success
            }
            Kind::Allay => self.allay(),
            Kind::CopperGolem => {
                if self.held().is_empty() && !self.s.main_hand.is_empty() {
                    self.s.main_hand = Stack::empty();
                    return Outcome::Success;
                }
                let tag = "minecraft:shearable_from_copper_golem";
                done(shears && self.look.is(&self.s.saddle, tag))
            }
            Kind::IronGolem => {
                let before = self.s.health;
                if self.holds("minecraft:iron_ingot") {
                    self.heal(25.0);
                }
                let healed = self.s.health != before;
                if healed {
                    self.consume();
                }
                done(healed)
            }
            Kind::SnowGolem => {
                done(shears && matches!(extra, Some(MobExtra::SnowGolem { pumpkin: true })))
            }
            Kind::Bogged => done(shears && !self.s.facts.flag),
            Kind::Creeper if self.held_is("minecraft:creeper_igniters") => {
                let event = if self.holds("minecraft:fire_charge") {
                    "minecraft:item.firecharge.use"
                } else {
                    "minecraft:item.flintandsteel.use"
                };
                self.sounds.push(
                    UseSound::player(self.e.position, event)
                        .source(self.e.sound_source())
                        .pitch(Pitch::Range(0.8, 0.4)),
                );
                Outcome::Success
            }
            // (Weakness, which it needs, is known to the server only.)
            Kind::ZombieVillager if self.holds("minecraft:golden_apple") => Outcome::Consume,
            Kind::Piglin => {
                // `PiglinAi.canAdmire`, and not admiring something already.
                let admiring =
                    !self.s.facts.flag && self.look.is(&self.offhand(), "minecraft:piglin_loved");
                done(grown && self.holds("minecraft:gold_ingot") && !admiring)
            }
            Kind::SulfurCube => self.sulfur_cube(),
            Kind::Creeper | Kind::ZombieVillager | Kind::Mob => Outcome::Pass,
            _ => self.animal(),
        }
    }

    fn offhand(&self) -> Stack {
        self.slot_item(EquipmentSlot::OffHand)
    }

    /// `SuspiciousEffectHolder.tryGet`: a flower's own block.
    fn is_flower(&self) -> bool {
        let block = self
            .held()
            .c
            .block
            .map(crate::block::state::default_of_block);
        block
            .zip(self.look.blocks)
            .is_some_and(|(s, blocks)| blocks.is_class(s, BlockClass::FlowerBlock))
    }

    /// `Bucketable.bucketMobPickup`: into the held bucket, and out of the level.
    fn scoop(&mut self) -> Outcome {
        self.fill(&format!("{}_bucket", self.e.info.key), false);
        self.s.facts.leash = 0;
        self.s.discarded = true;
        Outcome::Success
    }

    /// `Wolf.mobInteract` of a tame one.
    fn tame_wolf(&mut self) -> Outcome {
        if self.is_food() && self.hurt() {
            self.feed(2.0, 2.0);
            return Outcome::Success;
        }
        let owned = self.owned();
        let held = self.held().clone();
        if owned && self.held_is("minecraft:wolf_collar_dyes") {
            if held.c.dye.is_some() && held.c.dye != self.s.collar {
                self.s.collar = held.c.dye;
                self.consume();
                return Outcome::Success;
            }
            return self.animal();
        }
        if owned
            && !self.e.baby
            && self.is_equippable_in_slot(&held, EquipmentSlot::Body)
            && !self.wearing_body_armor()
        {
            self.s.body = held.copy_with_count(1);
            self.consume();
            return Outcome::Success;
        }
        // `isValidRepairItem` of wolf armour. (How much it mends, the server says.)
        if owned
            && self.e.sitting
            && self.wearing_body_armor()
            && self.s.body.is_damaged()
            && self.s.body.c.name == "minecraft:wolf_armor"
            && self.holds("minecraft:armadillo_scute")
        {
            self.p.inventory.hand_mut(self.hand).shrink(1);
            return Outcome::Success;
        }
        let r = self.animal();
        // It sits down or gets up.
        if owned && !r.consumes_action() {
            Outcome::Success
        } else {
            r
        }
    }

    /// `Allay.mobInteract`.
    fn allay(&mut self) -> Outcome {
        let dancing = matches!(
            self.e.mob.as_ref().map(|m| &m.extra),
            Some(MobExtra::Allay { dancing: true, .. })
        );
        let neutral = SoundSource::Neutral;
        if dancing && self.s.facts.flag && self.held_is("minecraft:duplicates_allays") {
            self.s.facts.flag = false;
            self.sound("minecraft:block.amethyst_block.chime", neutral, 2.0);
            self.consume();
            return Outcome::Success;
        }
        let held = self.held().clone();
        if self.s.main_hand.is_empty() && !held.is_empty() {
            self.s.main_hand = held.copy_with_count(1);
            self.consume();
            self.sound("minecraft:entity.allay.item_given", neutral, 2.0);
            return Outcome::Success;
        }
        if !self.s.main_hand.is_empty() && self.hand == Hand::Main && held.is_empty() {
            let mut given = std::mem::take(&mut self.s.main_hand);
            self.sound("minecraft:entity.allay.item_taken", neutral, 2.0);
            let infinite = self.p.infinite_materials();
            self.p.inventory.add_stack(&mut given, infinite);
            return Outcome::Success;
        }
        Outcome::Pass
    }

    /// `SulfurCube.mobInteract`. (Whether it can explode, only the server knows, so
    /// lighting one passes.)
    fn sulfur_cube(&mut self) -> Outcome {
        if self.e.baby {
            if self.is_food() && self.can_age_up() {
                self.use_player_item();
                return Outcome::Success;
            }
        } else if self.s.facts.primed {
            return Outcome::Pass;
        } else if self.holds("minecraft:shears") && !self.s.body.is_empty() {
            return Outcome::Success;
        } else if self.held_is(SWALLOWABLE) {
            // `equipItem`: it swallows one that isn't what it has.
            let held = self.held();
            if !self.s.body.is_empty() && held.same_item(&self.s.body) {
                return Outcome::Pass;
            }
            self.consume();
            return Outcome::Consume;
        } else if self.holds("minecraft:bucket") && self.alive() {
            return self.scoop();
        }
        self.ageable()
    }

    /// `TamableAnimal.feed`.
    fn feed(&mut self, healing_factor: f32, otherwise: f32) {
        let food = self.held().c.food;
        self.use_player_item();
        self.heal(food.map_or(otherwise, |f| healing_factor * f.nutrition as f32));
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
        if let Kind::Camel { .. } = self.kind {
            // `Camel.handleEating`.
            let could_heal = self.s.health < self.max_health();
            if could_heal {
                self.heal(2.0);
            }
            let could_age_up = self.can_age_up();
            return could_heal || could_age_up;
        }
        let name = self.held().c.name;
        let heal = if let Kind::Chested { llama: true } = self.kind {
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
        !matches!(self.kind, Kind::SkeletonHorse | Kind::ZombieHorse)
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
        self.ageable()
    }

    /// `AgeableMob.mobInteract`.
    fn ageable(&mut self) -> Outcome {
        if self.dandelion(self.e.baby) {
            Outcome::Success
        } else {
            Outcome::Pass
        }
    }

    /// `canUseGoldenDandelion`, and `setAgeLocked`.
    fn dandelion(&mut self, baby: bool) -> bool {
        let may = self.holds("minecraft:golden_dandelion")
            && baby
            && self.s.age_lock_timer == 0
            && !self
                .look
                .entity_is(self.e.entity_type, "minecraft:cannot_be_age_locked");
        if may {
            self.s.age_locked = !self.s.age_locked;
            self.s.age_lock_timer = 40;
            self.consume();
        }
        may
    }
}

/// What a sulfur cube swallows.
const SWALLOWABLE: &str = "minecraft:sulfur_cube_swallowable";

#[cfg(test)]
mod tests;
#[cfg(test)]
mod vanilla_tests;
