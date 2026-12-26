//! Entity hitboxes (F3+B), drawn with the world's depth-tested line pipeline.

use ruthenium_data::v26_3::registries::EntityType;
use ruthenium_javamath::mth;
use ruthenium_sim::entity::look::shared;
use ruthenium_sim::scene::{Frame, OthersTick};

/// Red (`0xFFFF_0000` ARGB -> `0xFF00_00FF` ABGR) for living entity eye-height rings.
const EYE_LINE_ABGR: u32 = 0xFF00_00FF;
/// Blue (`0xFF00_00FF` ARGB -> `0xFFFF_0000` ABGR) for living entity look vectors.
const LOOK_VECTOR_ABGR: u32 = 0xFFFF_0000;
/// Vanilla F3+B look vector length in blocks (`EntityRenderDispatcher`).
const LOOK_VECTOR_LENGTH: f32 = 2.0;

/// How entity hitboxes are styled when drawn in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitboxStyle {
    /// Default bounding box colour (`0xAARRGGBB`).
    pub colour: u32,
    /// Line width multiplier relative to the game's base line width.
    pub width: f32,
    /// Draw the bounding boxes.
    pub boxes: bool,
    /// Draw a red horizontal ring at each living entity's eye level.
    pub eye_line: bool,
    /// Draw a blue facing line from each living entity's eyes.
    pub look_vector: bool,
    /// Use distinct colours for players, projectiles, crystals and dropped items.
    pub category_colours: bool,
    /// Colour for players when [`Self::category_colours`] is enabled (`0xAARRGGBB`).
    pub player_colour: u32,
    /// Colour for projectiles when [`Self::category_colours`] is enabled (`0xAARRGGBB`).
    pub projectile_colour: u32,
    /// Colour for end crystals when [`Self::category_colours`] is enabled (`0xAARRGGBB`).
    pub crystal_colour: u32,
    /// Colour for dropped items when [`Self::category_colours`] is enabled (`0xAARRGGBB`).
    pub item_colour: u32,
}

impl Default for HitboxStyle {
    /// Vanilla F3+B defaults: white box, 100% width, red eye ring, blue look vector.
    fn default() -> Self {
        Self {
            colour: 0xFFFF_FFFF,
            width: 1.0,
            boxes: true,
            eye_line: true,
            look_vector: true,
            category_colours: false,
            player_colour: 0xFF55_FF55,
            projectile_colour: 0xFFFF_AA00,
            crystal_colour: 0xFFFF_55FF,
            item_colour: 0xFF55_FFFF,
        }
    }
}

/// One camera-relative world line segment drawn by [`crate::block_marks::BlockMarks`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExtraLine {
    /// Start and end positions relative to the camera, in blocks.
    pub ends: [[f32; 3]; 2],
    /// Stroke width in pixels.
    pub width: f32,
    /// Packed colour with red in the low byte (`0xAABBGGRR`).
    pub abgr: u32,
}

/// Converts `0xAARRGGBB` to `0xAABBGGRR` (red in the low byte, as the line shader reads it).
#[inline]
pub fn argb_to_abgr(argb: u32) -> u32 {
    (argb & 0xFF00_FF00) | ((argb >> 16) & 0xFF) | ((argb & 0xFF) << 16)
}

/// Resolves the ARGB box colour for an entity type registry id under `style`.
fn box_colour_argb(entity_type: i32, style: &HitboxStyle) -> u32 {
    if !style.category_colours {
        return style.colour;
    }
    let Some(kind) = u32::try_from(entity_type)
        .ok()
        .and_then(EntityType::from_id)
    else {
        return style.colour;
    };
    match kind {
        EntityType::Player => style.player_colour,
        EntityType::EndCrystal => style.crystal_colour,
        EntityType::Item => style.item_colour,
        EntityType::Arrow
        | EntityType::SpectralArrow
        | EntityType::EnderPearl
        | EntityType::WindCharge
        | EntityType::BreezeWindCharge
        | EntityType::Snowball
        | EntityType::Egg
        | EntityType::Trident
        | EntityType::FireworkRocket
        | EntityType::SplashPotion
        | EntityType::LingeringPotion
        | EntityType::ExperienceBottle
        | EntityType::FishingBobber
        | EntityType::Fireball
        | EntityType::SmallFireball
        | EntityType::DragonFireball
        | EntityType::WitherSkull
        | EntityType::ShulkerBullet
        | EntityType::LlamaSpit => style.projectile_colour,
        _ => style.colour,
    }
}

/// Vanilla `Entity.calculateViewVector(xRot, yRot)` unit direction vector.
///
/// Yaw 0 faces south (`+Z`), yaw 90 faces west (`-X`), yaw 180 faces north (`-Z`),
/// pitch -90 faces up (`+Y`), pitch 90 faces down (`-Y`).
fn view_vector(y_rot: f32, x_rot: f32) -> [f32; 3] {
    let yaw = -y_rot.to_radians();
    let pitch = -x_rot.to_radians();
    let cos_p = pitch.cos();
    [yaw.sin() * cos_p, pitch.sin(), yaw.cos() * cos_p]
}

/// Pushes the 4 horizontal edges of a rectangle `[x[0]..x[1], z[0]..z[1]]` at height `y`.
fn push_ring(out: &mut Vec<ExtraLine>, x: [f32; 2], y: f32, z: [f32; 2], width: f32, abgr: u32) {
    let edges = [
        [[x[0], y, z[0]], [x[1], y, z[0]]],
        [[x[1], y, z[0]], [x[1], y, z[1]]],
        [[x[1], y, z[1]], [x[0], y, z[1]]],
        [[x[0], y, z[1]], [x[0], y, z[0]]],
    ];
    for ends in edges {
        out.push(ExtraLine { ends, width, abgr });
    }
}

/// Gathers depth-tested entity hitbox line segments for `frame` into `out`: the player's
/// own, and what carries them, at `motion` and the rest at `others`, as they are drawn
/// (partial ticks that go on while the level is frozen: a frozen entity's box
/// stands where its last tick left it, `EntityHitboxDebugRenderer.java:41`). Invisible
/// ones are left out, as the game leaves them out.
pub fn gather(
    frame: &Frame,
    others: OthersTick,
    motion: f32,
    camera: [f64; 3],
    base_width: f32,
    style: &HitboxStyle,
    out: &mut Vec<ExtraLine>,
) {
    out.clear();
    let width = base_width * style.width;
    // The local player's own box only from a detached camera (F5), as
    // `EntityHitboxDebugRenderer` draws the camera entity's out of the first person.
    let entities = frame
        .others(others)
        .iter()
        .filter(|e| e.id != frame.player.entity_id);
    for e in entities.chain(&frame.own) {
        let e = frame.as_drawn(e, others);
        if e.size[0] <= 0.0 || e.size[1] <= 0.0 {
            continue;
        }
        // `Entity.isInvisible`: a box would show where it is.
        if e.flags & shared::INVISIBLE != 0 {
            continue;
        }
        let partial = if frame.tick_entity_frozen(e.id) {
            1.0
        } else if frame.moves_with_player(e.id, e.vehicle) {
            motion
        } else {
            others.partial
        };
        let at = ruthenium_sim::scene::place_at(e.old_position, e.position, e.on_ground, partial);
        let rel: [f32; 3] = std::array::from_fn(|i| (at[i] - camera[i]) as f32);
        let hw = e.size[0] * 0.5;
        let h = e.size[1];
        let x = [rel[0] - hw, rel[0] + hw];
        let (y0, y1) = (rel[1], rel[1] + h);
        let z = [rel[2] - hw, rel[2] + hw];
        let box_abgr = argb_to_abgr(box_colour_argb(e.entity_type, style));

        // 12 edges of the entity's AABB: bottom ring, top ring, 4 vertical posts.
        if style.boxes {
            push_ring(out, x, y0, z, width, box_abgr);
            push_ring(out, x, y1, z, width, box_abgr);
            for [px, pz] in [[x[0], z[0]], [x[1], z[0]], [x[1], z[1]], [x[0], z[1]]] {
                out.push(ExtraLine {
                    ends: [[px, y0, pz], [px, y1, pz]],
                    width,
                    abgr: box_abgr,
                });
            }
        }

        let living = e.avatar.is_some() || e.mob.is_some();
        if style.eye_line && living && e.eye_height > 0.0 {
            push_ring(out, x, rel[1] + e.eye_height, z, width, EYE_LINE_ABGR);
        }
        if style.look_vector && living {
            let y_rot = mth::rot_lerp(partial, e.old_rot.0, e.y_rot);
            let x_rot = mth::lerp(partial, e.old_rot.1, e.x_rot);
            let dir = view_vector(y_rot, x_rot);
            let start = [rel[0], rel[1] + e.eye_height, rel[2]];
            let end = std::array::from_fn(|i| start[i] + dir[i] * LOOK_VECTOR_LENGTH);
            out.push(ExtraLine {
                ends: [start, end],
                width,
                abgr: LOOK_VECTOR_ABGR,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use ruthenium_sim::avatar::{ArmPose, AvatarRecord, Chest, SkinSource};
    use ruthenium_sim::entity::mob::{MobExtra, MobRecord};
    use ruthenium_sim::environment::Environment;
    use ruthenium_sim::scene::EntityRecord;

    use super::*;

    fn empty_frame(player_id: i32) -> Frame {
        let mut frame = Frame::new(
            Instant::now(),
            Arc::new(Environment::default()),
            Arc::from("minecraft:overworld"),
        );
        frame.player.entity_id = player_id;
        frame
    }

    fn base_entity(id: i32, kind: EntityType) -> EntityRecord {
        EntityRecord {
            id,
            uuid: id as u128,
            entity_type: kind.id() as i32,
            position: [0.0; 3],
            old_position: [0.0; 3],
            y_rot: 0.0,
            x_rot: 0.0,
            old_rot: (0.0, 0.0),
            on_ground: true,
            pose: 0,
            baby: false,
            age: 0,
            size: [0.6, 1.8],
            eye_height: 1.62,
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

    fn dummy_avatar() -> Box<AvatarRecord> {
        Box::new(AvatarRecord {
            skin: Arc::new(SkinSource::Player {
                id: 0,
                textures: None,
            }),
            parts: 0x7F,
            left_handed: false,
            on_fire: false,
            invisible: false,
            fall_flying: false,
            spin_attack: false,
            shaking: false,
            spectator: false,
            in_water: false,
            bed: None,
            upside_down: false,
            hidden: false,
            alive: true,
            old_rot: (0.0, 0.0),
            body_rot: (0.0, 0.0),
            head_rot: (0.0, 0.0),
            walk_speed: (0.0, 0.0),
            walk_position: 0.0,
            swing: None,
            swing_progress: (0.0, 0.0),
            swim: (0.0, 0.0),
            hurt: false,
            death_time: 0,
            fall_fly_ticks: 0,
            movement: ([0.0; 3], [0.0; 3]),
            cloak: ([0.0; 3], [0.0; 3]),
            chest: Chest::Bare,
            left_arm: ArmPose::Empty,
            right_arm: ArmPose::Empty,
            using: None,
            age: 0,
            scale: 1.0,
            size: [0.6, 1.8],
            eye_height: 1.62,
            vehicle_body: None,
            use_remaining: 0,
            held: Default::default(),
            worn: Default::default(),
            elytra: Default::default(),
        })
    }

    fn dummy_mob() -> Box<MobRecord> {
        Box::new(MobRecord {
            body_rot: (0.0, 0.0),
            head_rot: (0.0, 0.0),
            rot_old: (0.0, 0.0),
            walk_speed: (0.0, 0.0),
            walk_position: 0.0,
            swing: (0.0, 0.0),
            swing_off_hand: false,
            hurt: false,
            death_time: 0,
            scale: 1.0,
            health_ratio: 1.0,
            upside_down: false,
            shaking: false,
            hidden: false,
            invisible: false,
            left_handed: false,
            aggressive: false,
            saddled: false,
            held: Default::default(),
            worn: Default::default(),
            body_item: Default::default(),
            elytra: Default::default(),
            vehicle_body: None,
            in_water: false,
            ridden: false,
            extra: MobExtra::None,
        })
    }

    fn assert_vec_close(got: [f32; 3], want: [f32; 3], eps: f32) {
        for i in 0..3 {
            assert!(
                (got[i] - want[i]).abs() < eps,
                "axis {i}: got {got:?}, want {want:?}"
            );
        }
    }

    #[test]
    fn argb_to_abgr_swaps_red_and_blue() {
        assert_eq!(argb_to_abgr(0xFFFF_FFFF), 0xFFFF_FFFF);
        assert_eq!(argb_to_abgr(0xFFFF_0000), 0xFF00_00FF);
        assert_eq!(argb_to_abgr(0xFF00_00FF), 0xFFFF_0000);
        assert_eq!(argb_to_abgr(0x8012_3456), 0x8056_3412);
    }

    #[test]
    fn living_entity_emits_17_lines_and_non_living_emits_12() {
        let mut frame = empty_frame(1);

        let mut player = base_entity(2, EntityType::Player);
        player.avatar = Some(dummy_avatar());
        std::sync::Arc::make_mut(&mut frame.entities).push(player);

        let mut out = Vec::new();
        let style = HitboxStyle::default();
        gather(
            &frame,
            OthersTick::at(1.0),
            1.0,
            [0.0; 3],
            2.5,
            &style,
            &mut out,
        );
        assert_eq!(out.len(), 17);
        assert!(
            out[..12]
                .iter()
                .all(|l| l.abgr == 0xFFFF_FFFF && l.width == 2.5)
        );
        assert!(out[12..16].iter().all(|l| l.abgr == EYE_LINE_ABGR));
        assert_eq!(out[16].abgr, LOOK_VECTOR_ABGR);

        // Living mob also gets eye ring + look vector.
        let mut mob = base_entity(3, EntityType::Zombie);
        mob.mob = Some(dummy_mob());
        frame.entities = std::sync::Arc::new(vec![mob]);
        gather(
            &frame,
            OthersTick::at(1.0),
            1.0,
            [0.0; 3],
            2.5,
            &style,
            &mut out,
        );
        assert_eq!(out.len(), 17);

        // Non-living entities (dropped item, end crystal) emit only the 12 AABB edges.
        let mut item = base_entity(4, EntityType::Item);
        item.size = [0.25, 0.25];
        item.eye_height = 0.0;
        let mut crystal = base_entity(5, EntityType::EndCrystal);
        crystal.size = [2.0, 2.0];
        crystal.eye_height = 0.0;
        frame.entities = std::sync::Arc::new(vec![item, crystal]);
        gather(
            &frame,
            OthersTick::at(1.0),
            1.0,
            [0.0; 3],
            2.5,
            &style,
            &mut out,
        );
        assert_eq!(out.len(), 24);
        assert!(out.iter().all(|l| l.abgr == 0xFFFF_FFFF));

        // Disabling eye_line and look_vector leaves 12 lines for a living entity too.
        let mut player = base_entity(2, EntityType::Player);
        player.avatar = Some(dummy_avatar());
        frame.entities = std::sync::Arc::new(vec![player]);
        let box_only = HitboxStyle {
            eye_line: false,
            look_vector: false,
            width: 2.0,
            ..style
        };
        gather(
            &frame,
            OthersTick::at(1.0),
            1.0,
            [0.0; 3],
            2.5,
            &box_only,
            &mut out,
        );
        assert_eq!(out.len(), 12);
        assert!(out.iter().all(|l| l.width == 5.0));

        // The vector alone is one line for it, and nothing for what does not look.
        let vector_only = HitboxStyle {
            boxes: false,
            eye_line: false,
            ..style
        };
        gather(
            &frame,
            OthersTick::at(1.0),
            1.0,
            [0.0; 3],
            2.5,
            &vector_only,
            &mut out,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].abgr, LOOK_VECTOR_ABGR);
        frame.entities = std::sync::Arc::new(vec![base_entity(4, EntityType::Item)]);
        gather(
            &frame,
            OthersTick::at(1.0),
            1.0,
            [0.0; 3],
            2.5,
            &vector_only,
            &mut out,
        );
        assert!(out.is_empty());
    }

    /// A box around an invisible player would give away where they are and look.
    #[test]
    fn invisible_entities_have_no_lines() {
        let lines = |entities: Vec<EntityRecord>, own: Option<EntityRecord>| {
            let mut frame = empty_frame(1);
            frame.entities = Arc::new(entities);
            frame.own = own;
            let mut out = Vec::new();
            gather(
                &frame,
                OthersTick::at(1.0),
                1.0,
                [0.0; 3],
                2.5,
                &HitboxStyle::default(),
                &mut out,
            );
            out.len()
        };
        let player = |id| {
            let mut e = base_entity(id, EntityType::Player);
            e.avatar = Some(dummy_avatar());
            e
        };
        let hidden = |mut e: EntityRecord| {
            e.flags = shared::INVISIBLE;
            e
        };
        let mut zombie = base_entity(3, EntityType::Zombie);
        zombie.mob = Some(dummy_mob());
        let stand = base_entity(4, EntityType::ArmorStand);
        assert_eq!(lines(vec![player(2), zombie.clone()], None), 2 * 17);
        assert_eq!(lines(vec![hidden(player(2)), zombie.clone()], None), 17);
        assert_eq!(lines(vec![hidden(zombie), hidden(stand)], None), 0);
        // The player's own, seen from outside.
        assert_eq!(lines(vec![], Some(player(1))), 17);
        assert_eq!(lines(vec![], Some(hidden(player(1)))), 0);
    }

    #[test]
    fn view_vector_matches_vanilla_cardinal_directions_and_wraps_yaw() {
        assert_vec_close(view_vector(0.0, 0.0), [0.0, 0.0, 1.0], 1e-5);
        assert_vec_close(view_vector(90.0, 0.0), [-1.0, 0.0, 0.0], 1e-5);
        assert_vec_close(view_vector(180.0, 0.0), [0.0, 0.0, -1.0], 1e-5);
        assert_vec_close(view_vector(0.0, -90.0), [0.0, 1.0, 0.0], 1e-5);
        assert_vec_close(view_vector(0.0, 90.0), [0.0, -1.0, 0.0], 1e-5);

        // Shortest-angle yaw wrap: 170 -> -170 at partial=0.5 interpolates to 180 (-Z),
        // not 0 (+Z).
        let mut frame = empty_frame(1);
        let mut e = base_entity(2, EntityType::Player);
        e.avatar = Some(dummy_avatar());
        e.old_rot = (170.0, 0.0);
        e.y_rot = -170.0;
        e.x_rot = 0.0;
        std::sync::Arc::make_mut(&mut frame.entities).push(e);

        let mut out = Vec::new();
        gather(
            &frame,
            OthersTick::at(0.5),
            0.5,
            [0.0; 3],
            2.5,
            &HitboxStyle::default(),
            &mut out,
        );
        let look = out.last().unwrap();
        assert_eq!(look.abgr, LOOK_VECTOR_ABGR);
        assert_vec_close(look.ends[0], [0.0, 1.62, 0.0], 1e-5);
        assert_vec_close(look.ends[1], [0.0, 1.62, -2.0], 1e-4);
    }

    /// While the level is frozen, a box stands where its entity's last tick left it,
    /// unless the entity goes on (a player, or what carries one):
    /// `EntityHitboxDebugRenderer`'s partial tick by `isEntityFrozen`.
    #[test]
    fn a_frozen_entitys_box_stands_still() {
        let mut frame = empty_frame(1);
        frame.frozen = true;
        for id in [2, 3] {
            let mut e = base_entity(id, EntityType::Item);
            e.old_position = [0.0; 3];
            e.position = [2.0, 0.0, 0.0];
            e.size = [1.0, 1.0];
            std::sync::Arc::make_mut(&mut frame.entities).push(e);
        }
        frame.tick_unfrozen.push(3);
        let mut out = Vec::new();
        gather(
            &frame,
            OthersTick::at(0.5),
            0.5,
            [0.0; 3],
            2.5,
            &HitboxStyle::default(),
            &mut out,
        );
        // Each box's first edge starts at its low x corner.
        assert_eq!(out[0].ends[0][0], 1.5);
        assert_eq!(out[12].ends[0][0], 0.5);
    }

    #[test]
    fn position_interpolates_at_partial_tick_relative_to_camera() {
        let mut frame = empty_frame(1);
        let mut e = base_entity(2, EntityType::Item);
        e.old_position = [10.0, 64.0, -4.0];
        e.position = [12.0, 66.0, -2.0];
        e.size = [1.0, 2.0];
        std::sync::Arc::make_mut(&mut frame.entities).push(e);

        let mut out = Vec::new();
        gather(
            &frame,
            OthersTick::at(0.5),
            0.5,
            [10.0, 64.0, -4.0],
            2.5,
            &HitboxStyle::default(),
            &mut out,
        );
        // Midpoint is [11, 65, -3], camera-relative feet are [1, 1, 1].
        // AABB is [0.5..1.5, 1.0..3.0, 0.5..1.5].
        assert_eq!(out.len(), 12);
        assert_vec_close(out[0].ends[0], [0.5, 1.0, 0.5], 1e-5);
        assert_vec_close(out[0].ends[1], [1.5, 1.0, 0.5], 1e-5);
        // First top-ring edge starts at y = 3.0.
        assert_vec_close(out[4].ends[0], [0.5, 3.0, 0.5], 1e-5);
    }

    #[test]
    fn category_colours_assign_distinct_colours_when_enabled() {
        let mut frame = empty_frame(1);
        let style = HitboxStyle {
            colour: 0xFFFF_FFFF,
            category_colours: true,
            eye_line: false,
            look_vector: false,
            player_colour: 0xFF55_FF55,
            projectile_colour: 0xFFFF_AA00,
            crystal_colour: 0xFFFF_55FF,
            item_colour: 0xFF55_FFFF,
            ..HitboxStyle::default()
        };

        let cases = [
            (2, EntityType::Player, style.player_colour),
            (3, EntityType::Arrow, style.projectile_colour),
            (4, EntityType::EnderPearl, style.projectile_colour),
            (5, EntityType::WindCharge, style.projectile_colour),
            (6, EntityType::SplashPotion, style.projectile_colour),
            (7, EntityType::EndCrystal, style.crystal_colour),
            (8, EntityType::Item, style.item_colour),
            (9, EntityType::Zombie, style.colour),
        ];
        for &(id, kind, _) in &cases {
            std::sync::Arc::make_mut(&mut frame.entities).push(base_entity(id, kind));
        }

        let mut out = Vec::new();
        gather(
            &frame,
            OthersTick::at(1.0),
            1.0,
            [0.0; 3],
            2.5,
            &style,
            &mut out,
        );
        assert_eq!(out.len(), cases.len() * 12);
        for (idx, &(_, kind, expected_argb)) in cases.iter().enumerate() {
            let expected_abgr = argb_to_abgr(expected_argb);
            for line in &out[idx * 12..(idx + 1) * 12] {
                assert_eq!(line.abgr, expected_abgr, "wrong colour for {kind:?}");
            }
        }
    }

    #[test]
    fn skips_local_player_and_zero_sized_entities() {
        let mut frame = empty_frame(42);
        let mut local = base_entity(42, EntityType::Player);
        local.avatar = Some(dummy_avatar());
        let mut marker = base_entity(43, EntityType::Marker);
        marker.size = [0.0, 0.0];
        let mut flat = base_entity(44, EntityType::Interaction);
        flat.size = [1.0, 0.0];
        let other = base_entity(45, EntityType::EndCrystal);
        frame.entities = std::sync::Arc::new(vec![local.clone(), marker, flat, other]);

        let mut out = Vec::new();
        gather(
            &frame,
            OthersTick::at(1.0),
            1.0,
            [0.0; 3],
            2.5,
            &HitboxStyle::default(),
            &mut out,
        );
        assert_eq!(out.len(), 12);
        // From a detached camera (F5) the player's own box is drawn, once, with its
        // eyes' line and look (a living one's 17 lines).
        frame.own = Some(local);
        gather(
            &frame,
            OthersTick::at(1.0),
            1.0,
            [0.0; 3],
            2.5,
            &HitboxStyle::default(),
            &mut out,
        );
        assert_eq!(out.len(), 12 + 17);
    }
}
