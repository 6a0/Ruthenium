//! What an item's definition asks of the world beyond the stack: who has it and where,
//! and how far round the needles of compasses and clocks are (`ItemOwner`,
//! `NeedleDirectionHelper`, `CompassAngleState`, `Time`).

use std::cell::RefCell;
use std::sync::{Arc, Weak};

use ruthenium_assets::item::{Needle, NeedleTo};
use ruthenium_data::v26_3::registries::EntityType;
use ruthenium_sim::avatar::AvatarRecord;
use ruthenium_sim::entity::look::Look;
use ruthenium_sim::item::{GlobalPos, Stack};
use ruthenium_sim::scene::{EntityRecord, Frame};

/// Who has the stacks that are drawn next (`ItemOwner`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Owner {
    /// What tells its lost needles from others' (its entity's id).
    pub seed: i32,
    pub at: [f64; 3],
    /// Its turn in degrees (`getVisualRotationYInDegrees`).
    pub yaw: f32,
    /// What it is, of a living one (`minecraft:player`).
    pub living: Option<&'static str>,
    /// It is the player of this client.
    pub local: bool,
    /// Whether the arm that holds the rod of its line is the left one, while it has a
    /// line out (`FishingHookRenderer.getHoldingArm`).
    pub cast_left: Option<bool>,
}

/// Which arm holds the rod of a line that is out: the main hand's if there is a rod in
/// it, or else the other.
fn rod_arm(main: &Stack, left_handed: bool) -> bool {
    (main.c.name == "minecraft:fishing_rod") == left_handed
}

/// The turn of what an item frame shows (`ItemFrame.getVisualRotationYInDegrees`), in one
/// that faces `direction` (0 to 5: down, up, north, south, west, east).
fn frame_yaw(direction: u8, rotation: u8) -> f32 {
    let (quarter, correction) = match direction {
        0 => (-1, -90),
        1 => (-1, 90),
        2 => (2, 0),
        3 => (0, 0),
        4 => (1, 0),
        _ => (3, 0),
    };
    let degrees = 180 + quarter * 90 + i32::from(rotation) * 45 + correction;
    ((degrees + 180).rem_euclid(360) - 180) as f32
}

/// The turn of an item that lies on the ground (`ItemEntity.getVisualRotationYInDegrees`).
fn lying_yaw(age: i32, bob: f32) -> f32 {
    let spin = (age as f32 + 0.5) / 20.0 + bob;
    180.0 - spin / (std::f32::consts::PI * 2.0) * 360.0
}

/// A needle that swings after where it points (`NeedleDirectionHelper.Wobbler`): one step
/// each game tick.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Wobbler {
    rotation: f32,
    delta: f32,
    last: i64,
}

impl Wobbler {
    /// Its turn at `tick`, pointed at what `target` says if it moves then. One that does
    /// not `wobble` is there at once.
    fn turn(&mut self, tick: i64, wobble: bool, factor: f32, target: impl FnOnce() -> f32) -> f32 {
        if !wobble {
            self.rotation = target();
        } else if self.last != tick {
            self.last = tick;
            let off = turns(target() - self.rotation + 0.5) - 0.5;
            self.delta += off * 0.1;
            self.delta *= factor;
            self.rotation = turns(self.rotation + self.delta);
        }
        self.rotation
    }
}

/// `Mth.positiveModulo(turn, 1)`.
fn turns(turn: f32) -> f32 {
    (turn % 1.0 + 1.0) % 1.0
}

/// One needle: how it swings while it has somewhere to point, and while it has not.
#[derive(Debug, Clone, Copy, Default)]
struct Swing {
    pointing: Wobbler,
    lost: Wobbler,
}

#[derive(Debug)]
struct Swings {
    /// By [`Needle::index`].
    needles: Vec<Swing>,
    /// `RandomSource`, unseeded as the game's: a state of xorshift64*.
    random: u64,
}

impl Swings {
    fn next_float(&mut self) -> f32 {
        let mut s = self.random;
        s ^= s >> 12;
        s ^= s << 25;
        s ^= s >> 27;
        self.random = s;
        (s.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32 / (1u32 << 24) as f32
    }
}

/// The level and the player as items' definitions ask about them.
#[derive(Debug)]
pub(super) struct ItemWorld {
    pub dimension: Arc<str>,
    game_time: i64,
    /// `TickRateManager.runsNormally`.
    runs: bool,
    spawn: Option<GlobalPos>,
    death: Option<GlobalPos>,
    /// The sun's turn and the moon's phase, 0 to 1.
    day: f32,
    moon: f32,
    /// Shift is held.
    pub shift: bool,
    /// The player, and the stacks it has selected, on the cursor, and a line out with.
    pub player: Option<Owner>,
    selected: u64,
    pub carried: u64,
    rod: u64,
    /// Those of the player's cooldowns that run: their groups and how much is left.
    cooldowns: Vec<(String, f32)>,
    /// Who has a line out, among `entities`.
    casting: Vec<i32>,
    entities: Weak<Vec<EntityRecord>>,
    swings: RefCell<Swings>,
}

impl Default for ItemWorld {
    fn default() -> ItemWorld {
        ItemWorld {
            dimension: "".into(),
            game_time: 0,
            runs: true,
            spawn: None,
            death: None,
            day: 0.0,
            moon: 0.0,
            shift: false,
            player: None,
            selected: 0,
            carried: 0,
            rod: 0,
            cooldowns: Vec::new(),
            casting: Vec::new(),
            entities: Weak::new(),
            swings: RefCell::new(Swings {
                needles: Vec::new(),
                random: 0x9E37_79B9_7F4A_7C15,
            }),
        }
    }
}

impl ItemWorld {
    /// Takes in a frame; `day` and `moon` are the sun's turn and the moon's phase over the
    /// camera, 0 to 1.
    pub fn update(&mut self, frame: &Frame, day: f32, moon: f32) {
        if self.dimension != frame.dimension {
            self.dimension = frame.dimension.clone();
        }
        self.game_time = frame.game_time;
        self.runs = !frame.frozen;
        self.spawn.clone_from(&frame.spawn_point);
        self.death.clone_from(&frame.last_death);
        self.day = day;
        self.moon = moon;
        if Weak::as_ptr(&self.entities) != Arc::as_ptr(&frame.entities) {
            self.entities = Arc::downgrade(&frame.entities);
            self.casting.clear();
            self.casting
                .extend(frame.entities.iter().filter_map(|e| match e.look {
                    Some(Look::FishingHook { owner, .. }) => Some(owner),
                    _ => None,
                }));
        }
        let (p, r) = (&frame.player, &frame.player.first_person);
        let slots = &frame.hud.slots;
        let selected = usize::try_from(p.selected_slot).ok();
        let main = selected.and_then(|i| slots.get(i)).unwrap_or(&r.held[0]);
        let cast_left = (self.casting.contains(&p.entity_id)).then(|| rod_arm(main, r.left_handed));
        self.selected = main.identity;
        self.rod = match cast_left {
            Some(left) if left == r.left_handed => main.identity,
            Some(_) => slots
                .get(ruthenium_sim::hud::OFF_HAND)
                .map_or(0, |s| s.identity),
            None => 0,
        };
        self.player = Some(Owner {
            seed: p.entity_id,
            at: p.position,
            // (`LocalPlayer.getVisualRotationYInDegrees`: where it looks, not its body.)
            yaw: p.y_rot,
            living: Some(EntityType::Player.name()),
            local: true,
            cast_left,
        });
        self.cooldowns.clear();
        self.cooldowns.extend(
            (frame.hud.active_cooldowns.iter()).map(|c| (c.group.clone(), c.cooldown.percent(0.0))),
        );
    }

    /// A player or a mannequin as an owner.
    pub fn avatar(&self, e: &EntityRecord, r: &AvatarRecord) -> Owner {
        if let Some(player) = self.player.filter(|p| p.seed == e.id) {
            return Owner {
                cast_left: self.cast_left(e.id, r),
                ..player
            };
        }
        Owner {
            seed: e.id,
            at: e.position,
            yaw: r.body_rot.1,
            living: name_of(e.entity_type),
            local: false,
            cast_left: self.cast_left(e.id, r),
        }
    }

    /// [`Owner::cast_left`] of a player.
    pub fn cast_left(&self, id: i32, r: &AvatarRecord) -> Option<bool> {
        (self.casting.contains(&id)).then(|| rod_arm(&r.held[0], r.left_handed))
    }

    /// Any other entity as an owner.
    pub fn entity(&self, e: &EntityRecord) -> Owner {
        let mut living = None;
        let mut yaw = e.y_rot;
        match (&e.mob, &e.look) {
            (Some(mob), _) => {
                yaw = mob.body_rot.1;
                living = name_of(e.entity_type);
            }
            (_, Some(Look::ArmorStand(_))) => living = name_of(e.entity_type),
            (
                _,
                Some(Look::ItemFrame {
                    direction,
                    rotation,
                    ..
                }),
            ) => yaw = frame_yaw(*direction, *rotation),
            (_, Some(Look::Item { bob, .. })) => yaw = lying_yaw(e.age, *bob),
            _ => {}
        }
        Owner {
            seed: e.id,
            at: e.position,
            yaw,
            living,
            local: false,
            cast_left: None,
        }
    }

    /// The player has this very stack selected.
    pub fn is_selected(&self, stack: &Stack) -> bool {
        stack.identity == self.selected
    }

    /// The player has a line out with this very stack.
    pub fn is_cast(&self, stack: &Stack) -> bool {
        self.rod != 0 && stack.identity == self.rod
    }

    /// How much of the player's cooldown for a stack is left (`getCooldownPercent`).
    pub fn cooldown(&self, stack: &Stack) -> f32 {
        if self.cooldowns.is_empty() {
            return 0.0;
        }
        let group = stack.cooldown_group();
        (self.cooldowns.iter())
            .find(|(g, _)| *g == group)
            .map_or(0.0, |(_, left)| *left)
    }

    /// How far round a needle is for a stack that `owner` has, whose lodestone is at
    /// `lodestone`; `seed` tells lost ones apart.
    pub fn needle(
        &self,
        needle: Needle,
        owner: &Owner,
        lodestone: Option<&GlobalPos>,
        seed: i32,
    ) -> f32 {
        let swings = &mut *self.swings.borrow_mut();
        let i = needle.index as usize;
        if swings.needles.len() <= i {
            swings.needles.resize(i + 1, Swing::default());
        }
        let mut swing = swings.needles[i];
        let (tick, wobble) = (self.game_time, needle.wobble);
        let time = |swing: &mut Swing, to: f32| swing.pointing.turn(tick, wobble, 0.9, || to);
        let turn = match needle.to {
            NeedleTo::Daytime => time(&mut swing, self.day),
            NeedleTo::MoonPhase => time(&mut swing, self.moon),
            NeedleTo::RandomTime => {
                let to = swings.next_float();
                time(&mut swing, to)
            }
            NeedleTo::Nowhere | NeedleTo::Lodestone | NeedleTo::Spawn | NeedleTo::Recovery => {
                let to = match needle.to {
                    NeedleTo::Lodestone => lodestone,
                    NeedleTo::Spawn => self.spawn.as_ref(),
                    // (Of others the client is not told.)
                    NeedleTo::Recovery if owner.local => self.death.as_ref(),
                    _ => None,
                };
                match to.and_then(|to| self.towards(owner, to)) {
                    Some(angle) => {
                        let yaw = turns(owner.yaw / 360.0);
                        if owner.local && self.runs {
                            let to = || 0.5 - (yaw - 0.25);
                            turns(angle + swing.pointing.turn(tick, wobble, 0.8, to))
                        } else {
                            turns(0.5 - (yaw - 0.25 - angle))
                        }
                    }
                    None => {
                        let to = || swings.next_float();
                        let lost = swing.lost.turn(tick, wobble, 0.8, to);
                        let apart = seed.wrapping_mul(1_327_217_883) as f32 / i32::MAX as f32;
                        turns(lost + apart)
                    }
                }
            }
        };
        swings.needles[i] = swing;
        turn
    }

    /// Which way a block's middle is from `owner`, in turns
    /// (`getAngleFromEntityToPos`): none in another dimension or on the spot.
    fn towards(&self, owner: &Owner, to: &GlobalPos) -> Option<f32> {
        if to.dimension != self.dimension {
            return None;
        }
        let d: [f64; 3] = std::array::from_fn(|i| f64::from(to.at[i]) + 0.5 - owner.at[i]);
        let away: f64 = d.iter().map(|d| d * d).sum();
        (away >= f64::from(1.0e-5_f32))
            .then(|| (d[2].atan2(d[0]) / f64::from(std::f32::consts::PI * 2.0)) as f32)
    }
}

/// An entity type's key.
fn name_of(entity_type: i32) -> Option<&'static str> {
    let id = u32::try_from(entity_type).ok()?;
    EntityType::from_id(id).map(|t| t.name())
}

#[cfg(test)]
mod tests {
    use super::super::needle_golden::{SPAWN, SWING_COMPASS, SWING_TIME};
    use super::*;

    /// The cases' generator (research/tools/NeedleGolden.java's).
    struct Cases(i64);

    impl Cases {
        fn below(&mut self, n: i32) -> i32 {
            self.0 = (self.0.wrapping_mul(6_364_136_223_846_793_005))
                .wrapping_add(1_442_695_040_888_963_407);
            (((self.0 as u64) >> 33) % n as u64) as i32
        }
    }

    fn overworld(at: [i32; 3]) -> GlobalPos {
        GlobalPos {
            dimension: "minecraft:overworld".into(),
            at,
        }
    }

    fn owner(at: [f64; 3], yaw: f32, local: bool) -> Owner {
        Owner {
            seed: 3,
            at,
            yaw,
            living: Some("minecraft:player"),
            local,
            cast_left: None,
        }
    }

    fn needle(to: NeedleTo) -> Needle {
        Needle {
            index: 0,
            wobble: true,
            to,
        }
    }

    fn world() -> ItemWorld {
        ItemWorld {
            dimension: "minecraft:overworld".into(),
            ..ItemWorld::default()
        }
    }

    #[test]
    fn needles_swing_and_point_as_the_games_do() {
        let mut cases = Cases(0x4e65_6564_6c65);
        for (factor, want) in [(0.8, SWING_COMPASS), (0.9, SWING_TIME)] {
            let (mut w, mut target) = (Wobbler::default(), 0.0);
            for (i, want) in want.iter().enumerate() {
                if i % 8 == 0 {
                    target = cases.below(1024) as f32 / 1024.0;
                }
                let tick = i as i64 + 1;
                assert_eq!(
                    w.turn(tick, true, factor, || target).to_bits(),
                    *want,
                    "{i}"
                );
                // (Asked again in the same tick it stays.)
                assert_eq!(w.turn(tick, true, factor, || 0.5).to_bits(), *want, "{i}");
            }
        }
        let mut world = world();
        for (i, want) in SPAWN.iter().enumerate() {
            let at = [
                f64::from(cases.below(32000) - 16000) / 16.0,
                f64::from(cases.below(4096)) / 16.0,
                f64::from(cases.below(32000) - 16000) / 16.0,
            ];
            let yaw = (cases.below(11520) - 5760) as f32 / 8.0;
            let x = cases.below(2000) - 1000;
            let y = cases.below(256);
            world.spawn = Some(overworld([x, y, cases.below(2000) - 1000]));
            let got = world.needle(needle(NeedleTo::Spawn), &owner(at, yaw, false), None, 0);
            assert_eq!(got.to_bits(), *want, "case {i}: {got}");
        }
    }

    #[test]
    fn the_players_own_compass_swings_until_it_points_as_others_do() {
        let mut world = world();
        world.spawn = Some(overworld([100, 64, -40]));
        let (mine, other) = (
            owner([3.0, 70.0, 9.0], 77.0, true),
            owner([3.0, 70.0, 9.0], 77.0, false),
        );
        let ask = |w: &ItemWorld, o: &Owner| w.needle(needle(NeedleTo::Spawn), o, None, 0);
        let still = ask(&world, &other);
        world.game_time = 1;
        assert!((ask(&world, &mine) - still).abs() > 0.05);
        for tick in 2..200 {
            world.game_time = tick;
            ask(&world, &mine);
        }
        assert!((ask(&world, &mine) - still).abs() < 1e-3);
        // While the level stands still it is there at once, however the player turns.
        world.runs = false;
        assert_eq!(ask(&world, &mine), still);
        let turned = |local| owner([3.0, 70.0, 9.0], 200.0, local);
        assert_eq!(ask(&world, &turned(true)), ask(&world, &turned(false)));
    }

    #[test]
    fn a_compass_without_a_place_to_point_to_spins() {
        let mut world = world();
        let me = owner([0.5, 64.5, 0.5], 0.0, true);
        let settled = |world: &mut ItemWorld, to, o: &Owner, lodestone: Option<&GlobalPos>| {
            let turns: Vec<f32> = (1..60)
                .map(|tick| {
                    world.game_time += tick;
                    world.needle(needle(to), o, lodestone, o.seed)
                })
                .collect();
            let [a, b] = [turns[57], turns[58]];
            assert!(turns.iter().all(|t| (0.0..1.0).contains(t)), "{turns:?}");
            (a - b).abs() < 1e-3
        };
        let far = overworld([50, 64, 0]);
        let nether = GlobalPos {
            dimension: "minecraft:the_nether".into(),
            ..far.clone()
        };
        let here = overworld([0, 64, 0]);
        let mut check = |to, o: &Owner, l: Option<&GlobalPos>| settled(&mut world, to, o, l);
        assert!(!check(NeedleTo::Nowhere, &me, Some(&far)));
        assert!(!check(NeedleTo::Lodestone, &me, None));
        assert!(check(NeedleTo::Lodestone, &me, Some(&far)));
        assert!(!check(NeedleTo::Lodestone, &me, Some(&nether)));
        assert!(!check(NeedleTo::Lodestone, &me, Some(&here)));
        // Where one died is the player's own to know.
        world.death = Some(far);
        let other = owner(me.at, 0.0, false);
        assert!(settled(&mut world, NeedleTo::Recovery, &me, None));
        assert!(!settled(&mut world, NeedleTo::Recovery, &other, None));
        // Two lost ones are not turned alike.
        let turn = |seed| world.needle(needle(NeedleTo::Nowhere), &me, None, seed);
        assert_ne!(turn(1), turn(2));
    }

    #[test]
    fn a_clock_goes_after_the_sun_and_the_moon() {
        let mut world = world();
        (world.day, world.moon) = (0.25, 0.625);
        let me = owner([0.0; 3], 0.0, true);
        for tick in 1..400 {
            world.game_time = tick;
            world.needle(needle(NeedleTo::Daytime), &me, None, 0);
        }
        assert!((world.needle(needle(NeedleTo::Daytime), &me, None, 0) - 0.25).abs() < 1e-3);
        // One that does not swing is there at once.
        let moon = Needle {
            index: 1,
            wobble: false,
            to: NeedleTo::MoonPhase,
        };
        assert_eq!(world.needle(moon, &me, None, 0), 0.625);
    }

    /// Not by the body, which trails the head (`LocalPlayer.getVisualRotationYInDegrees`).
    #[test]
    fn the_players_own_compass_goes_by_where_the_player_looks() {
        let env = std::sync::Arc::new(ruthenium_sim::environment::Environment::default());
        let mut f = Frame::new(std::time::Instant::now(), env, "minecraft:overworld".into());
        f.player.entity_id = 9;
        f.player.y_rot = 77.0;
        let mut world = world();
        world.update(&f, 0.25, 0.5);
        let me = world.player.unwrap();
        assert_eq!((me.yaw, me.seed, me.local), (77.0, 9, true));
        // So too as the player sees itself.
        let mut e = crate::block_entity::avatar::tests::entity();
        let mut r = crate::block_entity::avatar::tests::record();
        r.body_rot = (12.0, 12.0);
        assert_eq!(world.avatar(&e, &r).yaw, 12.0);
        e.id = 9;
        assert_eq!(world.avatar(&e, &r), me);
    }

    /// `ItemFrame.getVisualRotationYInDegrees` by `Direction.get2DDataValue`.
    #[test]
    fn a_framed_compass_is_turned_with_its_frame() {
        // North, south, west and east; the ceiling and the floor.
        assert_eq!(
            [2, 3, 4, 5, 0, 1].map(|d| frame_yaw(d, 0)),
            [0.0, -180.0, -90.0, 90.0, 0.0, -180.0]
        );
        assert_eq!([1, 4, 7].map(|r| frame_yaw(2, r)), [45.0, -180.0, -45.0]);
    }

    #[test]
    fn a_line_is_out_from_the_hand_with_the_rod() {
        let named = |name: &'static str| Stack {
            c: Arc::new(ruthenium_sim::item::Components {
                name,
                ..Default::default()
            }),
            ..Stack::empty()
        };
        let (rod, stick) = (named("minecraft:fishing_rod"), named("minecraft:stick"));
        // The main hand of the right-handed is the right one.
        assert!(!rod_arm(&rod, false) && rod_arm(&stick, false));
        assert!(rod_arm(&rod, true) && !rod_arm(&stick, true));
    }
}
