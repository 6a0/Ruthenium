use std::path::PathBuf;

use ruthenium_prepare::exporters;
use ruthenium_protocol::packets::play;

use super::*;
use crate::entity::{Entities, EntityTypes, PlayerInfos};

/// The real game's entities.
struct Setup {
    data: Vec<EntityTypeData>,
    types: EntityTypes,
    entities: Entities,
}

impl Setup {
    fn new() -> Option<Setup> {
        let dir = PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR")?);
        let file = dir
            .join("versions/26.3/exports")
            .join(exporters::ENTITY_DIMENSIONS);
        let data = exporters::read_entity_types(&std::fs::read(file).unwrap()).unwrap();
        Some(Setup {
            types: EntityTypes::new(&data),
            data,
            entities: Entities::default(),
        })
    }

    fn add(&mut self, id: i32, name: &str, position: [f64; 3]) -> &mut Entity {
        let key = format!("minecraft:{name}");
        let kind = self.data.iter().find(|d| d.key == key).expect(name).id;
        let add = play::AddEntity {
            entity_id: id,
            uuid: id as u128,
            entity_type: kind as i32,
            position,
            movement: [0.0; 3],
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data: 0,
        };
        self.entities
            .add(&add, &self.types, &PlayerInfos::default());
        self.entities.get_mut(id).unwrap()
    }
}

fn record(kind: EntityType, size: [f32; 2]) -> EntityRecord {
    EntityRecord {
        id: 9,
        uuid: 0,
        entity_type: kind.id() as i32,
        position: [0.0; 3],
        old_position: [0.0; 3],
        y_rot: 0.0,
        x_rot: 0.0,
        old_rot: (0.0, 0.0),
        on_ground: true,
        pose: 0,
        baby: false,
        age: 1,
        size,
        eye_height: size[1] * 0.85,
        flags: 0,
        vehicle: None,
        look: None,
        mob: None,
        avatar: None,
        name: None,
        outline: None,
        leash: None,
    }
}

#[track_caller]
fn close(a: [f64; 3], b: [f64; 3]) {
    // (`Mth.sin`'s table is a little off.)
    let near = (0..3).all(|i| (a[i] - b[i]).abs() < 2e-4);
    assert!(near, "{a:?} is not {b:?}");
}

/// Each class's `getLeashOffset`: how much of its eyes' height or of its own, and how
/// much of its width forward.
#[test]
fn each_kind_is_tied_where_its_class_says() {
    let Some(mut s) = Setup::new() else { return };
    for (name, eyes, height, forward) in [
        ("cow", 1.0, 0.0, 0.4),
        ("horse", 1.0, 0.0, 0.4),
        ("donkey", 1.0, 0.0, 0.4),
        ("zombie_horse", 1.0, 0.0, 0.4),
        ("trader_llama", 0.75, 0.0, 0.5),
        ("wolf", 0.6, 0.0, 0.4),
        ("fox", 0.55, 0.0, 0.4),
        ("bee", 0.5, 0.0, 0.2),
        ("parrot", 0.5, 0.0, 0.4),
        ("iron_golem", 0.875, 0.0, 0.4),
        ("snow_golem", 0.75, 0.0, 0.4),
        ("copper_golem", 0.75, 0.0, 0.0),
        ("happy_ghast", 0.0, 0.0, 0.0),
        ("sulfur_cube", 0.0, 0.5, 0.0),
        ("oak_boat", 0.0, 0.88, 0.64),
        ("bamboo_chest_raft", 0.0, 0.88, 0.64),
    ] {
        let e = s.add(1, name, [0.0; 3]);
        assert_eq!(e.leash_record(0), None, "{name} is loose");
        e.facts.set_leash(7);
        let l = e.leash_record(0).unwrap();
        assert_eq!((l.holder, l.holder_at), (7, None));
        let up = eyes * e.eye_height() + height * e.size.height;
        let tied = [0.0, f64::from(up), f64::from(e.size.width * forward)];
        assert_eq!(l.tied, [tied; 2], "{name}");
        s.entities.remove(1);
    }
}

/// `createQuadLeashOffsets`: two on its left, front and back, then two on its right,
/// back and front.
#[test]
fn boats_and_the_large_can_have_four_leashes() {
    let Some(mut s) = Setup::new() else { return };
    let quad = |s: &mut Setup, name| {
        let e = s.add(1, name, [0.0; 3]);
        e.facts.set_leash(7);
        let size = [e.size.width, e.size.height].map(f64::from);
        let q = e.leash_record(0).unwrap().quad;
        s.entities.remove(1);
        (size, q)
    };
    let ([w, h], q) = quad(&mut s, "oak_boat");
    let (x, y, z) = (0.382 * w, 0.88 * h, 0.64 * w);
    assert_eq!(q, Some([[-x, y, z], [-x, y, -z], [x, y, -z], [x, y, z]]));
    let ([w, h], q) = quad(&mut s, "sniffer");
    let [first, second, ..] = q.unwrap();
    close(first, [-0.38 * w, 1.15 * h, 0.62 * w]);
    close(second, [-0.38 * w, 1.15 * h, -0.64 * w]);
    for name in ["horse", "donkey", "zombie_horse", "camel"] {
        assert!(quad(&mut s, name).1.is_some(), "{name}");
    }
    for name in ["cow", "llama", "happy_ghast"] {
        assert_eq!(quad(&mut s, name).1, None, "{name}");
    }
    // A happy ghast holds four, a little under its middle's outside.
    let ghast = record(EntityType::HappyGhast, [4.0, 4.0]);
    let [first, second, ..] = quad_held(&ghast).unwrap();
    close(first, [-1.875, 0.125, 1.625]);
    close(second, [-1.875, 0.125, -1.875]);
    assert_eq!(quad_held(&record(EntityType::Cow, [0.9, 1.4])), None);
}

/// A sitting camel's leash comes down with it.
#[test]
fn a_camels_leash_follows_its_body() {
    let Some(mut s) = Setup::new() else { return };
    let e = s.add(1, "camel", [0.0; 3]);
    e.facts.set_leash(7);
    e.last_pose_change_tick = 0;
    let up = |e: &Entity, time| e.leash_record(time).unwrap().tied.map(|t| t[1]);
    let [_, standing] = up(e, 1000);
    assert!(
        (standing - (2.375 - 0.375 - 0.2)).abs() < 1e-6,
        "{standing}"
    );
    // Sitting down since tick 1000: moving within a tick too.
    e.last_pose_change_tick = -1000;
    e.pose = pose::SITTING;
    e.refresh_dimensions();
    let [old, now] = up(e, 1010);
    assert!(now < old && old < standing, "{old} {now}");
    let [old, now] = up(e, 2000);
    assert!(old == now && now < standing - 1.0, "{now}");
}

/// `LeashFenceKnotEntity.recalculateBoundingBox`: in its block's middle, its bottom three
/// eighths up.
#[test]
fn a_knot_hangs_in_the_middle_of_its_fence() {
    let Some(mut s) = Setup::new() else { return };
    let knot = s.add(3, "leash_knot", [4.0, 64.0, -7.0]);
    assert_eq!(knot.position, [4.5, 64.375, -6.5]);
    assert_eq!(knot.look, Some(crate::entity::look::Look::LeashKnot));
}

#[test]
fn holders_are_found_in_the_list() {
    let leash = |holder| {
        Some(Box::new(LeashRecord {
            holder,
            holder_at: None,
            tied: [[0.0; 3]; 2],
            quad: None,
        }))
    };
    let mut list = [1, 2, 3].map(|id| EntityRecord {
        id,
        leash: match id {
            1 => leash(3),
            2 => leash(99),
            _ => None,
        },
        ..record(EntityType::Cow, [1.0, 1.0])
    });
    find_holders(&mut list);
    let at = |i: usize| list[i].leash.as_ref().unwrap().holder_at;
    assert_eq!((at(0), at(1)), (Some(2), None));
}

#[test]
fn each_holder_has_it_where_its_class_says() {
    let at = [10.0, 64.0, 20.0];
    // Seven tenths of the eyes' height.
    let cow = record(EntityType::Cow, [0.9, 1.4]);
    close(held_at(&cow, at, 1.0), [10.0, 64.0 + 1.19 * 0.7, 20.0]);
    // A knot: a little over its bottom.
    let knot = record(EntityType::LeashKnot, [0.375, 0.5]);
    close(held_at(&knot, at, 1.0), [10.0, 64.2, 20.0]);
    // A trader: before its belly, which faces west.
    let mut trader = record(EntityType::WanderingTrader, [0.6, 1.95]);
    (trader.y_rot, trader.old_rot.0) = (90.0, 90.0);
    close(held_at(&trader, at, 1.0), [9.8, 64.95, 20.0]);
    trader.old_rot.0 = 0.0;
    // (As it turns: halfway, south-west.)
    let d = 0.2 * std::f64::consts::FRAC_1_SQRT_2;
    close(held_at(&trader, at, 0.5), [10.0 - d, 64.95, 20.0 + d]);
}

/// `Player.getRopeHoldPosition`, facing south: the right hand is to the west.
#[test]
fn a_player_has_it_in_its_hand() {
    let mut p = record(EntityType::Player, [0.6, 1.8]);
    p.avatar = Some(Box::new(
        crate::avatar::Avatar::new(
            true,
            crate::avatar::SkinSource::Player {
                id: 1,
                textures: None,
            },
            (0.0, 0.0),
            0.0,
            [0.0; 3],
        )
        .record(),
    ));
    let held = |p: &EntityRecord| held_at(p, [0.0; 3], 1.0);
    close(held(&p), [-0.22, 0.8, 0.07]);
    p.avatar.as_mut().unwrap().left_handed = true;
    close(held(&p), [0.22, 0.8, 0.07]);
    p.pose = pose::CROUCHING;
    p.size[1] = 1.5;
    close(held(&p), [0.22, 0.5, -0.2]);
    // Swimming straight down, what was above is ahead.
    p.pose = pose::SWIMMING;
    (p.x_rot, p.old_rot.1) = (90.0, 90.0);
    close(held(&p), [0.22, 0.15, 0.2]);
}

/// `LocalPlayer.getRopeHoldPosition`: under the eyes, to the hand's side.
#[test]
fn in_ones_own_eyes_it_is_beside_the_view() {
    let eyes = [1.0, 2.0, 3.0];
    let held = |y, x, left| held_in_view(eyes, (y, x), (y, x), left, 1.0);
    close(held(0.0, 0.0, false), [0.61, 1.4, 3.3]);
    close(held(0.0, 0.0, true), [1.39, 1.4, 3.3]);
    // Facing west, the right is north.
    close(held(90.0, 0.0, false), [0.7, 1.4, 2.61]);
    // Looking down, what is under the view is behind.
    close(held(0.0, 90.0, false), [0.61, 1.7, 2.4]);
    // Half of the way back to where the last tick had it.
    let turning = held_in_view(eyes, (0.0, 0.0), (90.0, 0.0), false, 1.0);
    let r = std::f64::consts::FRAC_1_SQRT_2;
    close(turning, [1.0 - 0.69 * r, 1.4, 3.0 - 0.09 * r]);
}

/// A glider's hands lean with it into a turn.
#[test]
fn a_glider_leans() {
    // Straight on: not at all. Moving to its left or right: the angle between.
    assert_eq!(roll([0.0, 0.0, 1.0], [0.0, 0.0, 0.0]), 0.0);
    let left = roll([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    let right = roll([0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]);
    assert!((left - std::f32::consts::FRAC_PI_2).abs() < 1e-6, "{left}");
    assert_eq!(right, -left);
}
