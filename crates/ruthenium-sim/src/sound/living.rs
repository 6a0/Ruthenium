//! The sounds the client plays by itself for living entities: the local player's
//! falls and what it eats or drinks, and the break of any living entity's item.
//!
//! Only the local player's are the client's: `LocalPlayer.playSound` plays at once
//! (LocalPlayer.java:557), where `Player.playSound` leaves out the player it is for
//! (Player.java:400) and `Entity.playSound` plays nothing on a client
//! (Entity.java:1524, ClientLevel.java:680); the server sends those to everyone else.
//! An item breaking is the entity event's own `playLocalSound`, for any living entity
//! (LivingEntity.java:1444).

use std::borrow::Cow;
use std::sync::Arc;

use ruthenium_audio::SoundSource;
use ruthenium_data::v26_3::registries::SoundEvent;
use ruthenium_javamath::random::JavaRandom;
use ruthenium_protocol::packets::play::SoundEventRef;

use crate::block::{Class, state};
use crate::blocks::Blocks;

/// A sound an item names: its consumable's, its break sound. An entry of the
/// `sound_event` registry, or one written out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemSound {
    Registry(u32),
    Named(Arc<str>),
}

impl ItemSound {
    /// `Consumable`'s and `ItemStack`'s default: `entity.generic.eat`.
    pub fn eat() -> ItemSound {
        ItemSound::named("minecraft:entity.generic.eat")
    }

    /// By name, as the item report has it: the registry's entry if there is one.
    pub fn named(name: &str) -> ItemSound {
        let full = if name.contains(':') {
            Cow::Borrowed(name)
        } else {
            Cow::Owned(format!("minecraft:{name}"))
        };
        match SoundEvent::from_name(&full) {
            Some(s) => ItemSound::Registry(s.id()),
            None => ItemSound::Named(Arc::from(full.as_ref())),
        }
    }

    /// The item report's value: a name, or `{"sound_id": name, "range": ...}`.
    pub fn from_json(v: &serde_json::Value) -> Option<ItemSound> {
        v.as_str()
            .or_else(|| v.get("sound_id").and_then(serde_json::Value::as_str))
            .map(ItemSound::named)
    }

    /// As the network sends it (`SoundEvent.STREAM_CODEC`).
    pub fn from_wire(s: &SoundEventRef) -> Option<ItemSound> {
        match s {
            SoundEventRef::Registry(id) => u32::try_from(*id).ok().map(ItemSound::Registry),
            SoundEventRef::Direct { id, .. } => Some(ItemSound::Named(Arc::from(id.as_str()))),
        }
    }

    /// The event's name, as the engine's events are keyed (none for an id past the
    /// registry).
    pub fn event(&self) -> Option<Cow<'static, str>> {
        match self {
            ItemSound::Registry(id) => SoundEvent::NAMES
                .get(*id as usize)
                .map(|n| Cow::Borrowed(*n)),
            ItemSound::Named(n) => Some(Cow::Owned(n.to_string())),
        }
    }
}

/// `Consumable.shouldEmitParticlesAndSounds` (Consumable.java:119): every fourth tick
/// once a little over a fifth of the use is over, by the ticks left before this
/// tick's count goes down.
pub fn should_emit(consume_ticks: i32, remaining: i32) -> bool {
    let used = consume_ticks - remaining;
    let wait = (consume_ticks as f32 * 0.21875) as i32;
    used > wait && remaining % 4 == 0
}

/// `Consumable.emitParticlesAndSounds` (Consumable.java:104): the volume and pitch of
/// an eating or a drinking sound. Every draw is made either way, in vanilla's order.
pub fn consume_volume_pitch(random: &mut JavaRandom, drink: bool) -> (f32, f32) {
    let eat_volume = if random.next(1) != 0 { 0.5 } else { 1.0 };
    // `triangle(1, 0.2)`, then `randomBetween(0.9, 1)`.
    let a = random.next_float();
    let eat_pitch = 1.0 + 0.2 * (a - random.next_float());
    let drink_pitch = random.next_float() * (1.0 - 0.9) + 0.9;
    if drink {
        (0.5, drink_pitch)
    } else {
        (eat_volume, eat_pitch)
    }
}

/// `LivingEntity.breakItem` (LivingEntity.java:1444): the break sound's pitch.
pub fn break_pitch(random: &mut JavaRandom) -> f32 {
    0.8 + random.next_float() * 0.4
}

/// `LivingEntity.breakItem`'s volume.
pub const BREAK_VOLUME: f32 = 0.8;

/// `LivingEntity.breakItem` (LivingEntity.java:1444) for a stack that isn't empty:
/// its break sound's event, volume and pitch, unless it has none or the entity is
/// silent (then nothing is drawn).
pub fn item_break(
    sound: Option<&ItemSound>,
    silent: bool,
    random: &mut JavaRandom,
) -> Option<(Cow<'static, str>, f32, f32)> {
    let sound = sound.filter(|_| !silent)?;
    let pitch = break_pitch(random);
    Some((sound.event()?, BREAK_VOLUME, pitch))
}

/// `getSoundSource` of a type by the classes it is (and an evil rabbit's own).
pub fn type_sound_source(is: impl Fn(&str) -> bool) -> SoundSource {
    if is("Player") {
        SoundSource::Players
    } else if is("SulfurCube") || is("Parrot") || is("HappyGhast") {
        // (Overrides under a hostile parent: Monster's, AbstractCubeMob's.)
        SoundSource::Neutral
    } else if is("Monster")
        || is("Shulker")
        || is("Phantom")
        || is("Ghast")
        || is("Hoglin")
        || is("EnderDragon")
        || is("AbstractCubeMob")
        || is("ShulkerBullet")
    {
        SoundSource::Hostile
    } else if is("ExperienceOrb") || is("ItemEntity") {
        SoundSource::Ambient
    } else if is("LightningBolt") {
        SoundSource::Weather
    } else {
        SoundSource::Neutral
    }
}

/// What a block does to a fall onto it (`Block.fallOn` and its overrides).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FallBlock {
    /// `Block.fallOn` (Block.java:486): the distance less the block's reduction
    /// (beds and shelf mushrooms halve it), at the usual damage.
    Plain { reduction: f32 },
    /// `SlimeBlock.fallOn`: no damage, and nothing at all while sneaking.
    Slime,
    /// `HayBlock.fallOn`: a fifth of the damage.
    Hay,
    /// `HoneyBlock.fallOn` (HoneyBlock.java:45): its slide, a fifth of the damage, and
    /// its own fall sound again if that hurts.
    Honey,
    /// `PowderSnowBlock.fallOn` (PowderSnowBlock.java:101): no damage, the fall sound
    /// from 4 blocks.
    PowderSnow,
    /// `PointedDripstoneBlock.fallOn` on a stalagmite's tip: 2.5 blocks more, double.
    StalagmiteTip,
}

impl FallBlock {
    /// The block of `state`. Farmland and turtle eggs trample on the server and fall as
    /// any block here; dripstone that is not an upward tip does too.
    pub fn of(blocks: &Blocks, state: u32) -> FallBlock {
        if blocks.is_class(state, Class::SlimeBlock) {
            FallBlock::Slime
        } else if blocks.is_class(state, Class::HayBlock) {
            FallBlock::Hay
        } else if blocks.is_class(state, Class::HoneyBlock) {
            FallBlock::Honey
        } else if blocks.is_class(state, Class::PowderSnowBlock) {
            FallBlock::PowderSnow
        } else if blocks.is_class(state, Class::PointedDripstoneBlock)
            && state::get(state, "vertical_direction") == Some("up")
            && state::get(state, "thickness") == Some("tip")
        {
            FallBlock::StalagmiteTip
        } else if blocks.is_class(state, Class::BedBlock)
            || blocks.is_class(state, Class::ShelfMushroomBlock)
        {
            // `fallDistanceReduction(0.5F)` (Blocks.java:721, 2728).
            FallBlock::Plain { reduction: 0.5 }
        } else {
            FallBlock::Plain { reduction: 0.0 }
        }
    }
}

/// The faller, as a fall reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Faller {
    /// `abilities.mayfly`: `Player.causeFallDamage` does nothing (Player.java:1425).
    pub may_fly: bool,
    /// `isSuppressingBounce`: sneaking.
    pub suppress_bounce: bool,
    pub safe_fall_distance: f64,
    pub fall_damage_multiplier: f64,
}

/// A sound a fall makes, in the order it is played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallSound {
    /// The player's own event at volume and pitch 1 (`LocalPlayer.playSound`).
    Event(&'static str),
    /// `playBlockFallSound`: the fall sound of the block under the feet, unless the
    /// player is silent.
    BlockBelow,
    /// The fallen-on block's own fall sound (`HoneyBlock.fallOn`), as loud as
    /// `playBlockFallSound` makes it.
    FallenOn,
}

/// `Player.getFallSounds`.
pub const SMALL_FALL: &str = "minecraft:entity.player.small_fall";
pub const BIG_FALL: &str = "minecraft:entity.player.big_fall";
const HONEY_SLIDE: &str = "minecraft:block.honey_block.slide";

/// `causeFallDamage` on the local player (Player.java:1425, LivingEntity.java:1792):
/// the damage (`calculateFallDamage`, LivingEntity.java:1849) decides the sounds; the
/// hurt itself is the server's. The client has no impulse context (only the server
/// sets one), so the whole distance counts. Whether it hurt.
fn cause_fall_damage(
    fall_distance: f64,
    modifier: f32,
    who: &Faller,
    out: &mut Vec<FallSound>,
) -> bool {
    if who.may_fly {
        return false;
    }
    let power = fall_distance + 1.0E-6 - who.safe_fall_distance;
    let damage = (power * f64::from(modifier) * who.fall_damage_multiplier).floor() as i32;
    if damage <= 0 {
        return false;
    }
    out.push(FallSound::Event(if damage > 4 {
        BIG_FALL
    } else {
        SMALL_FALL
    }));
    out.push(FallSound::BlockBelow);
    true
}

/// `Block.fallOn` for the local player: the sounds the fall makes.
pub fn fall_on(block: FallBlock, fall_distance: f64, who: &Faller) -> Vec<FallSound> {
    let mut out = Vec::new();
    match block {
        FallBlock::Plain { reduction } => {
            let reduced = fall_distance * f64::from(1.0 - reduction);
            cause_fall_damage(reduced, 1.0, who, &mut out);
        }
        FallBlock::Slime => {
            if !who.suppress_bounce {
                cause_fall_damage(fall_distance, 0.0, who, &mut out);
            }
        }
        FallBlock::Hay => {
            cause_fall_damage(fall_distance, 0.2, who, &mut out);
        }
        FallBlock::Honey => {
            out.push(FallSound::Event(HONEY_SLIDE));
            if cause_fall_damage(fall_distance, 0.2, who, &mut out) {
                out.push(FallSound::FallenOn);
            }
        }
        FallBlock::PowderSnow => {
            // (`!(fallDistance < 4.0)`, as written.)
            #[allow(clippy::neg_cmp_op_on_partial_ord)]
            if !(fall_distance < 4.0) {
                let event = if fall_distance < 7.0 {
                    SMALL_FALL
                } else {
                    BIG_FALL
                };
                out.push(FallSound::Event(event));
            }
        }
        FallBlock::StalagmiteTip => {
            cause_fall_damage(fall_distance + 2.5, 2.0, who, &mut out);
        }
    }
    out
}

/// `playBlockFallSound`'s block (LivingEntity.java:1864): under the feet, a fifth of
/// a block down.
pub fn block_below(position: [f64; 3]) -> [i32; 3] {
    [
        position[0].floor() as i32,
        (position[1] - 0.20000000298023224).floor() as i32,
        position[2].floor() as i32,
    ]
}

impl super::GameSounds {
    /// The local player's own sounds of this module, and the elytra's start.
    pub(super) fn instance_living_sound(&mut self, sound: super::PlayerSound) {
        use super::PlayerSound;
        let players = SoundSource::Players;
        match sound {
            PlayerSound::Plain { event, at } => self.local_at(event, players, 1.0, 1.0, at, false),
            PlayerSound::BlockFall { state, at } => {
                if let Some(t) = self.blocks().and_then(|b| b.of(state)).copied() {
                    self.local_at(t.fall, players, t.volume * 0.5, t.pitch * 0.75, at, false);
                }
            }
            PlayerSound::Consume { sound, drink, at } => {
                let (volume, pitch) = consume_volume_pitch(&mut self.random, drink);
                if let Some(event) = sound.event() {
                    self.local_at(event, players, volume, pitch, at, false);
                }
            }
            PlayerSound::ElytraStart => self.instance_start_elytra(),
            _ => {}
        }
    }

    /// `ElytraOnPlayerSoundInstance` is played (LocalPlayer.java:608); it ticks from the
    /// next sound tick.
    fn instance_start_elytra(&mut self) {
        if !self.handle.is_on() {
            return;
        }
        let seed = self.seed();
        if let Some(id) = self
            .handle
            .play(super::ticking::ElytraSound::sound(seed))
            .id()
        {
            self.ticking.push(super::ticking::Ticking {
                id,
                kind: super::ticking::Kind::Elytra(super::ticking::ElytraSound::default()),
                orphaned: false,
            });
        }
    }

    /// The local player was replaced (a respawn): the sounds that followed the old one
    /// see it removed, and stop.
    pub fn instance_player_replaced(&mut self) {
        for t in &mut self.ticking {
            t.orphaned = true;
        }
    }

    /// An item of a living entity broke (entity events 47 to 52, 65, 68): its break
    /// sound where the entity is, by the entity's category.
    pub fn instance_item_break(
        &mut self,
        sound: Option<&ItemSound>,
        silent: bool,
        source: SoundSource,
        at: [f64; 3],
    ) {
        if !self.handle.is_on() {
            return;
        }
        if let Some((event, volume, pitch)) = item_break(sound, silent, &mut self.random) {
            self.local_at(event, source, volume, pitch, at, false);
        }
    }
}

#[cfg(test)]
#[path = "living_tests.rs"]
mod tests;
