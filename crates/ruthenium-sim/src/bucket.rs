//! Buckets on the client (`BucketItem.use`): a full bucket pours its fluid into the
//! level and an empty one takes a fluid source out (or the water of a waterlogged
//! block, or powder snow), predicted as vanilla's client predicts them. The player
//! then moves through the new fluid (or out of the old one) from the same tick, as
//! the server's simulation of the player has it; until the block update arrived, a
//! player walking on had moved as if it weren't there.
//!
//! The server's side is the server's: the block the fluid washes away breaking,
//! the fluid's tick, the fish of a mob bucket.

use crate::block::{self, Class as BlockClass, Pos, flags, state};
use crate::blocks::AIR;
use crate::interact::{Outcome, World};
use crate::inventory::Hand;
use crate::item::Stack;
use crate::pick::{BlockHit, FluidMode};
use crate::player::LocalPlayer;
use crate::sound::{Pitch, UseSound};
use ruthenium_audio::SoundSource;
use ruthenium_protocol::packets::play;

/// What a bucket holds (`BucketItem.content`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Content {
    Empty,
    Water,
    Lava,
    /// A mob and no fluid: the sulfur cube's (`Fluids.EMPTY` in a `MobBucketItem`).
    Mob,
}

/// The bucket's content. The exporter writes both flowing fluids as `Source{}`, so
/// the item tells: only the lava bucket holds lava, the mob buckets hold water but for
/// the sulfur cube's.
fn content(stack: &Stack) -> Content {
    match stack.c.name {
        "minecraft:bucket" => Content::Empty,
        "minecraft:lava_bucket" => Content::Lava,
        "minecraft:sulfur_cube_bucket" => Content::Mob,
        _ => Content::Water,
    }
}

/// `BucketItem.playEmptySound`, and `MobBucketItem`'s own.
fn empty_sound(stack: &Stack, pos: Pos) -> UseSound {
    let mob = |event| UseSound::block(pos, event).source(SoundSource::Neutral);
    match stack.c.name {
        "minecraft:lava_bucket" => UseSound::block(pos, "minecraft:item.bucket.empty_lava"),
        "minecraft:axolotl_bucket" => mob("minecraft:item.bucket.empty_axolotl"),
        "minecraft:tadpole_bucket" => mob("minecraft:item.bucket.empty_tadpole"),
        "minecraft:sulfur_cube_bucket" => mob("minecraft:item.bucket.empty_sulfur_cube"),
        _ if stack.c.is("MobBucketItem") => mob("minecraft:item.bucket.empty_fish"),
        _ => UseSound::block(pos, "minecraft:item.bucket.empty"),
    }
}

/// `BucketItem.use` on the client: the view's ray (through fluids for an empty
/// bucket, which takes only sources), then the fluid poured in or taken out. The
/// hand then holds what is left (`ItemUtils.createFilledResult`).
pub fn use_bucket(p: &mut LocalPlayer, w: &mut World<'_>, hand: Hand, stack: &Stack) -> Outcome {
    let content = content(stack);
    let mode = if content == Content::Empty {
        FluidMode::SourceOnly
    } else {
        FluidMode::None
    };
    let hit = crate::interact::pov_hit(p, w, mode);
    if hit.miss {
        return Outcome::Pass;
    }
    // `Level.mayInteract` is always true on the client; `mayUseItemAt` for the
    // block in front of the face reads the clicked block back.
    let may_use = p.abilities.may_build
        || crate::mining::can_place_on_in_adventure(stack, w.get(hit.pos), w.tags);
    if !may_use {
        return Outcome::Fail;
    }
    let water = match content {
        Content::Empty => return pick_up(p, w, hand, hit.pos),
        Content::Water => true,
        Content::Lava => false,
        Content::Mob => {
            // `MobBucketItem.emptyContents` with nothing to pour: only heard; the mob is
            // the server's.
            w.use_sounds
                .push(empty_sound(stack, hit.direction.step(hit.pos)));
            let left = emptied(p, w, stack);
            crate::use_on::filled_result(p, hand, left, true);
            return Outcome::Success;
        }
    };
    let into_clicked = water && liquid_container(w, w.get(hit.pos));
    let at = if into_clicked {
        hit.pos
    } else {
        hit.direction.step(hit.pos)
    };
    if !empty_contents(w, p, stack, water, at, Some(&hit)) {
        return Outcome::Fail;
    }
    let left = emptied(p, w, stack);
    crate::use_on::filled_result(p, hand, left, true);
    Outcome::Success
}

/// `getEmptySuccessItem`: an empty bucket, unless building without materials.
fn emptied(p: &LocalPlayer, w: &World<'_>, stack: &Stack) -> Stack {
    if p.infinite_materials() {
        stack.clone()
    } else {
        w.new_stack("minecraft:bucket", 1)
    }
}

/// `BucketItem.emptyContents` on the client: the fluid goes where the block is air,
/// or one it washes away, or into a block that holds water (unless the player sneaks
/// at a clicked block: then in front of the clicked face). Water where it evaporates
/// counts as poured without changing the block.
fn empty_contents(
    w: &mut World<'_>,
    p: &LocalPlayer,
    stack: &Stack,
    water: bool,
    pos: Pos,
    hit: Option<&BlockHit>,
) -> bool {
    let s = w.get(pos);
    let may_replace = block::can_be_replaced_by_fluid(w, s, water);
    let container = liquid_container(w, s);
    let place_liquid = may_replace || container && can_place_liquid(w, p, s, water);
    let inside = w.blocks.is_air(s) || place_liquid && (!p.secondary_use() || hit.is_none());
    if !inside {
        return hit
            .is_some_and(|h| empty_contents(w, p, stack, water, h.direction.step(h.pos), None));
    }
    if water && w.water_evaporates(pos) {
        w.use_sounds.push(
            UseSound::block(pos, "minecraft:block.fire.extinguish")
                .volume(0.5)
                .pitch(Pitch::Spread(2.6, 0.8)),
        );
        return true;
    }
    if water && container {
        place_water(w, pos, s);
        w.use_sounds.push(empty_sound(stack, pos));
        return true;
    }
    // Breaking what the fluid replaces is the server's (`destroyBlock` is skipped on
    // the client).
    let poured =
        w.set_block(pos, source(water), flags::ALL_IMMEDIATE) || w.blocks.fluid(s).is_source();
    if poured {
        w.use_sounds.push(empty_sound(stack, pos));
    }
    poured
}

/// A fluid's source block (`defaultFluidState().createLegacyBlock()`).
fn source(water: bool) -> u32 {
    state::default_of(if water {
        "minecraft:water"
    } else {
        "minecraft:lava"
    })
}

/// The block is a `LiquidBlockContainer`: one that can be waterlogged (each
/// `SimpleWaterloggedBlock` has the property), kelp or seagrass.
fn liquid_container(w: &World<'_>, s: u32) -> bool {
    if state::has(s, "waterlogged") {
        return true;
    }
    let kind = w.blocks.kind(s);
    [
        BlockClass::KelpBlock,
        BlockClass::KelpPlantBlock,
        BlockClass::SeagrassBlock,
        BlockClass::TallSeagrassBlock,
    ]
    .into_iter()
    .any(|c| kind.is(c))
}

/// `canPlaceLiquid`: water into a block that can be waterlogged (a barrier only for a
/// creative player); never into kelp or seagrass.
fn can_place_liquid(w: &World<'_>, p: &LocalPlayer, s: u32, water: bool) -> bool {
    if !state::has(s, "waterlogged") {
        return false;
    }
    if w.blocks.kind(s).is(BlockClass::BarrierBlock) && p.game_type() != play::CREATIVE {
        return false;
    }
    water
}

/// `placeLiquid` with water, on the client: a dry campfire goes out and is
/// waterlogged, a dry candle too; the other blocks are waterlogged by the server
/// (`SimpleWaterloggedBlock` changes nothing on the client), kelp and seagrass
/// stay as they are.
fn place_water(w: &mut World<'_>, pos: Pos, s: u32) {
    if !state::has(s, "waterlogged") || state::get_bool(s, "waterlogged") {
        return;
    }
    let kind = w.blocks.kind(s);
    let wet = state::set_bool(s, "waterlogged", true);
    if kind.is(BlockClass::CampfireBlock) {
        // `douse` on the client is only its smoke.
        w.set_block_and_update(pos, state::set_bool(wet, "lit", false));
    } else if kind.is(BlockClass::CandleBlock) {
        if state::get_bool(s, "lit") {
            // `AbstractCandleBlock.extinguish`.
            w.set_block(
                pos,
                state::set_bool(wet, "lit", false),
                flags::ALL_IMMEDIATE,
            );
        } else {
            w.set_block_and_update(pos, wet);
        }
    }
}

/// An empty bucket on a block: `BucketPickup.pickupBlock` (a fluid source, a bubble
/// column, powder snow, the water of a waterlogged block; a barrier's only for a
/// creative player), and the hand gets the filled bucket.
fn pick_up(p: &mut LocalPlayer, w: &mut World<'_>, hand: Hand, pos: Pos) -> Outcome {
    let s = w.get(pos);
    let kind = w.blocks.kind(s);
    let taken = if kind.is(BlockClass::LiquidBlock) {
        if state::get_int(s, "level") != 0 {
            return Outcome::Fail;
        }
        let water = w.blocks.fluid(s).fluid.is_water();
        w.set_block(pos, AIR, flags::ALL_IMMEDIATE);
        if water {
            "minecraft:water_bucket"
        } else {
            "minecraft:lava_bucket"
        }
    } else if kind.is(BlockClass::PowderSnowBlock) {
        w.set_block(pos, AIR, flags::ALL_IMMEDIATE);
        "minecraft:powder_snow_bucket"
    } else if kind.is(BlockClass::BubbleColumnBlock) {
        w.set_block(pos, AIR, flags::ALL_IMMEDIATE);
        "minecraft:water_bucket"
    } else if state::has(s, "waterlogged")
        && state::get_bool(s, "waterlogged")
        && (!kind.is(BlockClass::BarrierBlock) || p.game_type() == play::CREATIVE)
    {
        let dry = state::set_bool(s, "waterlogged", false);
        w.set_block_and_update(pos, dry);
        if !block::can_survive(w, dry, pos) {
            // `Level.destroyBlock` on the client: its break effects, and what it
            // held left behind (its drops are the server's).
            w.sounds
                .push(crate::sound::BlockSound::Break { pos, state: dry });
            let left = w.blocks.left_behind(dry);
            w.set_block(pos, left, flags::ALL);
        }
        "minecraft:water_bucket"
    } else {
        return Outcome::Fail;
    };
    // `getPickupSound`.
    let event = match taken {
        "minecraft:lava_bucket" => "minecraft:item.bucket.fill_lava",
        "minecraft:powder_snow_bucket" => "minecraft:item.bucket.fill_powder_snow",
        _ => "minecraft:item.bucket.fill",
    };
    w.use_sounds.push(UseSound::player(p.position, event));
    let filled = w.new_stack(taken, 1);
    crate::use_on::filled_result(p, hand, filled, true);
    Outcome::Success
}

#[cfg(test)]
mod tests {
    use crate::block::testing::Fixture;
    use crate::direction::Direction;
    use crate::inventory::Hand;
    use ruthenium_protocol::packets::play;

    /// The state at `pos`.
    fn at(f: &Fixture, pos: [i32; 3]) -> u32 {
        f.level.block(pos[0], pos[1], pos[2])
    }

    /// A player on the floor at the block `[0, -60, 0]`, looking straight down,
    /// holding `item`.
    fn looking_down(item: &str) -> Option<Fixture> {
        let mut f = Fixture::new()?;
        f.floor();
        f.player.position = [0.5, -60.0, 0.5];
        f.player.x_rot = 90.0;
        f.hold(Hand::Main, item, 1);
        Some(f)
    }

    /// The reported case: water poured where the player stands is there at once (the
    /// same tick's movement is in it), under the use's prediction, and the hand holds
    /// an empty bucket. The packets are vanilla's: the click on the floor, then the
    /// use.
    #[test]
    fn water_poured_at_the_feet_is_there_at_once() {
        let Some(mut f) = looking_down("minecraft:water_bucket") else {
            return;
        };
        let sent = f.click_face([0, -61, 0], Direction::Up);
        assert_eq!(f.get([0, -60, 0]), "minecraft:water[level=0]");
        assert_eq!(f.player.hand(Hand::Main).c.name, "minecraft:bucket");
        assert_eq!(f.player.hand(Hand::Main).count, 1);
        assert_eq!(f.predictions.pending(), 1);
        assert_eq!(sent.len(), 2, "use_item_on, then use_item");
        assert_eq!(
            sent[1],
            play::use_item(0, f.predictions.sequence(), f.player.y_rot, f.player.x_rot)
        );
    }

    #[test]
    fn lava_is_poured_too_and_creative_keeps_the_bucket() {
        let Some(mut f) = looking_down("minecraft:lava_bucket") else {
            return;
        };
        f.player.abilities.instabuild = true;
        f.click_face([0, -61, 0], Direction::Up);
        assert_eq!(f.get([0, -60, 0]), "minecraft:lava[level=0]");
        assert_eq!(f.player.hand(Hand::Main).c.name, "minecraft:lava_bucket");
    }

    /// Water poured at a block that holds water goes into it (which only the server
    /// shows); sneaking pours it in front of the face instead.
    #[test]
    fn a_slab_takes_the_water_unless_the_player_sneaks() {
        let Some(mut f) = looking_down("minecraft:water_bucket") else {
            return;
        };
        f.set([0, -61, 0], "minecraft:oak_slab[type=bottom]");
        let slab = at(&f, [0, -61, 0]);
        f.click_face([0, -61, 0], Direction::Up);
        assert_eq!(at(&f, [0, -61, 0]), slab, "waterlogged by the server");
        assert_eq!(f.get([0, -60, 0]), "minecraft:air");
        assert_eq!(f.player.hand(Hand::Main).c.name, "minecraft:bucket");

        f.hold(Hand::Main, "minecraft:water_bucket", 1);
        f.player.set_shift(true);
        f.click_face([0, -61, 0], Direction::Up);
        assert_eq!(at(&f, [0, -61, 0]), slab);
        assert_eq!(f.get([0, -60, 0]), "minecraft:water[level=0]");
    }

    /// Water puts out a campfire on the client too; grass looked at is hit by its
    /// outline, so the water goes above it (and the server's flow washes it away).
    #[test]
    fn a_campfire_goes_out_and_grass_takes_water_above() {
        let Some(mut f) = looking_down("minecraft:water_bucket") else {
            return;
        };
        f.set([0, -61, 0], "minecraft:campfire[lit=true]");
        f.player.position = [0.5, -60.5625, 0.5];
        f.click_face([0, -61, 0], Direction::Up);
        let out = f.get([0, -61, 0]);
        assert!(
            out.contains("lit=false") && out.contains("waterlogged=true"),
            "{out}"
        );

        let Some(mut f) = looking_down("minecraft:water_bucket") else {
            return;
        };
        f.set([0, -60, 0], "minecraft:short_grass");
        f.click_face([0, -61, 0], Direction::Up);
        assert_eq!(f.get([0, -60, 0]), "minecraft:short_grass");
        assert_eq!(f.get([0, -59, 0]), "minecraft:water[level=0]");
    }

    /// An empty bucket takes a source (the one the player stands in, a waterlogged
    /// block's water), not flowing water.
    #[test]
    fn an_empty_bucket_takes_sources() {
        let Some(mut f) = looking_down("minecraft:bucket") else {
            return;
        };
        f.set([0, -60, 0], "minecraft:water[level=0]");
        f.click_face([0, -61, 0], Direction::Up);
        assert_eq!(f.get([0, -60, 0]), "minecraft:air");
        assert_eq!(f.player.hand(Hand::Main).c.name, "minecraft:water_bucket");
        assert_eq!(f.predictions.pending(), 1);

        let Some(mut f) = looking_down("minecraft:bucket") else {
            return;
        };
        f.set([0, -60, 0], "minecraft:water[level=1]");
        f.click_face([0, -61, 0], Direction::Up);
        assert_eq!(f.get([0, -60, 0]), "minecraft:water[level=1]");
        assert_eq!(f.player.hand(Hand::Main).c.name, "minecraft:bucket");

        let Some(mut f) = looking_down("minecraft:bucket") else {
            return;
        };
        f.set(
            [0, -61, 0],
            "minecraft:oak_slab[type=bottom,waterlogged=true]",
        );
        f.click_face([0, -61, 0], Direction::Up);
        assert!(f.get([0, -61, 0]).contains("waterlogged=false"));
        assert_eq!(f.player.hand(Hand::Main).c.name, "minecraft:water_bucket");
    }

    /// Where water evaporates (the nether) the bucket empties and nothing is poured;
    /// lava still is.
    #[test]
    fn water_evaporates_in_the_nether() {
        let Some(mut f) = looking_down("minecraft:water_bucket") else {
            return;
        };
        let mut nether = crate::environment::Environment::default();
        nether.attributes.insert(
            "minecraft:gameplay/water_evaporates".into(),
            serde_json::json!(true),
        );
        f.environment = Some(nether);
        f.click_face([0, -61, 0], Direction::Up);
        assert_eq!(f.get([0, -60, 0]), "minecraft:air");
        assert_eq!(f.player.hand(Hand::Main).c.name, "minecraft:bucket");
        f.hold(Hand::Main, "minecraft:lava_bucket", 1);
        f.click_face([0, -61, 0], Direction::Up);
        assert_eq!(f.get([0, -60, 0]), "minecraft:lava[level=0]");
    }
}
