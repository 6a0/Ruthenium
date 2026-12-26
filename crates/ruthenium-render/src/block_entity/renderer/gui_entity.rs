//! Entities a container screen draws beside its slots, other than the inventory's own
//! player: the mount beside its inventory (`AbstractMountInventoryScreen`, through
//! `InventoryScreen.extractEntityInInventoryFollowsMouse`) and the smithing table's
//! armour stand (`SmithingScreen.armorStandPreview`). Vanilla draws both with
//! `GuiEntityRenderer`: the entity's render state at full light
//! (`GuiGraphicsExtractor.entity`), lit as `ENTITY_IN_UI`, into a picture the size of
//! the box with its own depth (`PictureInPictureRenderer.prepare`), centred in it
//! (`GuiEntityRenderer.getTranslateY`: half the height). Here they are gathered into a
//! [`GuiPlayer`] as the inventory's player is, and drawn by
//! [`BlockEntityRenderer::draw_gui_player`]: clipped to the box, over cleared depth.

use std::f32::consts::PI;

use ruthenium_sim::entity::look::Stand;
use ruthenium_sim::entity::mob::MobRecord;
use ruthenium_sim::item::{EquipmentSlot, Stack};
use ruthenium_sim::scene::{EntityRecord, Frame};

use super::entities::stand_at;
use super::*;

/// `SmithingScreen`'s armour stand: its scale in GUI units per block
/// (`ARMOR_STAND_SCALE`), how it is moved and turned in its box
/// (`ARMOR_STAND_TRANSLATION`, `ARMOR_STAND_ANGLE`: `rotationXYZ(25 degrees, 0, PI)`),
/// and its body's turn (`bodyRot`, 210 degrees).
const STAND_SCALE: f32 = 25.0;
const STAND_LIFT: f32 = 1.0;
const STAND_TILT: f32 = 0.436_332_32;
const STAND_BODY_ROT: f32 = 210.0;

/// The mount a screen was opened for, if the client knows it as a mob: vanilla's screen
/// holds the entity itself, and without one it has nothing to draw.
pub(super) fn gui_entity_mount_of(
    entities: &[EntityRecord],
    entity_id: i32,
) -> Option<(&EntityRecord, &MobRecord)> {
    let e = entities.iter().find(|e| e.id == entity_id)?;
    Some((e, e.mob.as_deref()?))
}

/// The mount turned after the pointer (`extractEntityInInventoryFollowsMouse`): its
/// state of the last tick (`createRenderState(entity, 1.0F)`) with the body turned to
/// `180 + angle_x * 20` degrees, the head `angle_x * 20` further, pitched
/// `-angle_y * 20` (level when fall flying), and at scale 1 (its box divided by it).
pub(super) fn gui_entity_mount_posed(
    e: &EntityRecord,
    mob: &MobRecord,
    angle_x: f32,
    angle_y: f32,
) -> (EntityRecord, MobRecord) {
    let body = 180.0 + angle_x * 20.0;
    let mut turn = angle_x * 20.0;
    let mut pitch = if e.pose == ruthenium_sim::entity::pose::FALL_FLYING {
        0.0
    } else {
        -angle_y * 20.0
    };
    // A Dinnerbone's head is turned the other way as its state is taken, before the
    // screen sets it; [`BlockEntityRenderer::add_mob`] turns it the other way after.
    if mob.upside_down {
        turn = -turn;
        pitch = -pitch;
    }
    let head = body + turn;
    let mut mob = mob.clone();
    mob.body_rot = (body, body);
    mob.head_rot = (head, head);
    mob.rot_old.1 = pitch;
    mob.vehicle_body = None;
    mob.scale = 1.0;
    let e = EntityRecord {
        x_rot: pitch,
        old_rot: (e.old_rot.0, pitch),
        mob: None,
        ..e.clone()
    };
    (e, mob)
}

/// `SmithingScreen.updateArmorStandPreview`: an armour stand without its base plate,
/// with arms, wearing the result if it is worn on the head, chest, legs or feet, or
/// else holding it in its left hand.
pub(super) fn gui_entity_smithing_stand(result: &Stack) -> Stand {
    let mut s = Stand {
        arms: true,
        plate: false,
        ..Stand::default()
    };
    if result.is_empty() {
        return s;
    }
    let place = match result.c.equippable.map(|e| e.slot) {
        Some(EquipmentSlot::Head) => Some(0),
        Some(EquipmentSlot::Chest) => Some(1),
        Some(EquipmentSlot::Legs) => Some(2),
        Some(EquipmentSlot::Feet) => Some(3),
        _ => None,
    };
    match place {
        Some(place) => s.worn[place] = result.clone(),
        None => s.held[1] = result.clone(),
    }
    s
}

/// Where `SmithingScreen`'s armour stand stands in the GUI (`rect`, its box in GUI
/// units), from its own space to the GUI's pixels: the middle of the box, then
/// `scale(s, s, -s)`, `ARMOR_STAND_TRANSLATION` and `ARMOR_STAND_ANGLE` as
/// `PictureInPictureRenderer.prepare` and `GuiEntityRenderer.renderToTexture` take
/// them.
pub(super) fn gui_entity_stand_transform(rect: [i32; 4], gui_scale: f32) -> Affine {
    let middle = |a: i32, b: i32| (a + b) as f32 / 2.0 * gui_scale;
    let s = STAND_SCALE * gui_scale;
    Affine::IDENTITY
        .translate([middle(rect[0], rect[2]), middle(rect[1], rect[3]), 0.0])
        .scale([s, s, -s])
        .translate([0.0, STAND_LIFT, 0.0])
        .rotate_x(STAND_TILT)
        .rotate_z(PI)
}

impl BlockEntityRenderer {
    /// Gathers the mount `entity_id` for its inventory screen, turned after the pointer
    /// as `preview` says (`AbstractMountInventoryScreen.extractBackground`); nothing
    /// for a mount the client doesn't know.
    pub(crate) fn gather_gui_entity_mount(
        &mut self,
        frame: &Frame,
        entity_id: i32,
        preview: InventoryPreview,
        gui_scale: f32,
        block_atlas: TextureId,
        textures: &TextureTable,
    ) -> GuiPlayer {
        let Some((e, mob)) = gui_entity_mount_of(&frame.entities, entity_id) else {
            return GuiPlayer::default();
        };
        let scale = if mob.scale > 0.0 { mob.scale } else { 1.0 };
        let (angle_x, angle_y, gui) =
            avatar::inventory_transform(preview, 1.0, e.size[1] / scale, gui_scale);
        let (e, mob) = gui_entity_mount_posed(e, mob, angle_x, angle_y);
        let atlases = Atlases {
            items: self.item_atlas.filter(|t| textures.is_ready(*t)),
            blocks: Some(block_atlas).filter(|t| textures.is_ready(*t)),
        };
        let light = record_light(GUI_LIGHT.0, GUI_LIGHT.1);
        let mut picture = self.gui_entity_picture(gui, preview.rect, gui_scale, |r| {
            let _ = r.add_mob(
                &e,
                &mob,
                frame,
                (1.0, 1.0),
                [0.0; 3],
                0.0,
                light,
                atlases,
                textures,
                None,
            );
        });
        // (Only an avatar is drawn lower as it crouches.)
        let burns = e.flags & ruthenium_sim::entity::look::shared::ON_FIRE != 0;
        let size = e.size.map(|c| c / scale);
        picture.flames = self.gui_flames(burns, gui, false, size, atlases.blocks);
        picture
    }

    /// Gathers the smithing table's armour stand in its box `rect` (GUI units), with
    /// the result slot's stack on it (`SmithingScreen.extractBackground`).
    pub(crate) fn gather_gui_entity_stand(
        &mut self,
        result: &Stack,
        rect: [i32; 4],
        gui_scale: f32,
        block_atlas: TextureId,
        textures: &TextureTable,
    ) -> GuiPlayer {
        let s = gui_entity_smithing_stand(result);
        let atlases = Atlases {
            items: self.item_atlas.filter(|t| textures.is_ready(*t)),
            blocks: Some(block_atlas).filter(|t| textures.is_ready(*t)),
        };
        let light = record_light(GUI_LIGHT.0, GUI_LIGHT.1);
        let gui = gui_entity_stand_transform(rect, gui_scale);
        // (A new render state's `wiggle` is 0: it has just been struck, by no turn; and
        // its `yRot` is 0.)
        let at = stand_at(Affine::IDENTITY, STAND_BODY_ROT, 0.0);
        self.gui_entity_picture(gui, rect, gui_scale, |r| {
            r.add_armour_stand(&s, at, 0.0, true, 1.0, light, atlases, textures);
        })
    }

    /// Gathers what `add` adds, in its own space, as a picture in the GUI box `rect`
    /// placed by `gui`, apart from the world's parts gathered so far.
    fn gui_entity_picture(
        &mut self,
        gui: Affine,
        rect: [i32; 4],
        gui_scale: f32,
        add: impl FnOnce(&mut Self),
    ) -> GuiPlayer {
        // (A picture's things are nobody's in the level.)
        self.owner = None;
        let world_sorted = std::mem::take(&mut self.sorted);
        let world = std::mem::take(&mut self.instances);
        add(self);
        let instances = std::mem::replace(&mut self.instances, world);
        let sorted = std::mem::replace(&mut self.sorted, world_sorted);
        gui_entity_framed(gui, rect, gui_scale, instances, sorted)
    }
}

/// The parts gathered in an entity's own space (`instances`, with the see-through ones'
/// ranges `sorted`) as a picture in the GUI box `rect`: placed by `gui`, sorted by
/// their depth there, and clipped to the box in the GUI's pixels.
fn gui_entity_framed(
    gui: Affine,
    rect: [i32; 4],
    gui_scale: f32,
    mut instances: Vec<Instance>,
    mut sorted: Vec<(f32, std::ops::Range<usize>)>,
) -> GuiPlayer {
    for inst in &mut instances {
        inst.transform = gui.then_inner(inst.transform);
    }
    // Back to front in the GUI is nearest last: the GUI's z grows towards the eye.
    for (away, range) in &mut sorted {
        *away = -instances[range.start].transform.0[2][3];
    }
    GuiPlayer {
        instances,
        flames: Vec::new(),
        sorted,
        scissor: rect.map(|c| (c as f32 * gui_scale).round() as i32),
    }
}

// (The game's numbers as it writes them, in the shapes its cases have.)
#[cfg(test)]
#[allow(clippy::approx_constant, clippy::type_complexity)]
#[path = "gui_entity_golden.rs"]
mod golden;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ruthenium_javamath::mth;
    use ruthenium_protocol::item::ComponentPatch;
    use ruthenium_sim::entity::mob::MobExtra;
    use ruthenium_sim::item::{Components, Equippable};

    use super::super::entities::stand_part;
    use super::super::entities::tests::{close, models, parts_are};
    use super::*;

    fn record(id: i32, size: [f32; 2], mob: Option<MobRecord>) -> EntityRecord {
        EntityRecord {
            id,
            uuid: 0,
            entity_type: 0,
            position: [0.0; 3],
            old_position: [0.0; 3],
            y_rot: 0.0,
            x_rot: 12.0,
            old_rot: (0.0, 7.0),
            on_ground: true,
            pose: 0,
            baby: false,
            age: 0,
            size,
            eye_height: 0.0,
            flags: 0,
            vehicle: None,
            look: None,
            mob: mob.map(Box::new),
            avatar: None,
            name: None,
            outline: None,
            leash: None,
        }
    }

    /// A horse's record as the world has it, turned its own way.
    fn horse() -> MobRecord {
        MobRecord {
            body_rot: (40.0, 45.0),
            head_rot: (50.0, 60.0),
            rot_old: (0.0, 7.0),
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
            saddled: true,
            held: Default::default(),
            worn: Default::default(),
            body_item: Default::default(),
            elytra: Default::default(),
            vehicle_body: Some((10.0, 20.0)),
            in_water: false,
            ridden: false,
            extra: MobExtra::None,
        }
    }

    #[test]
    fn a_mount_is_turned_after_the_pointer_as_the_games() {
        for (n, (i, rows, state)) in golden::MOUNTS.iter().enumerate() {
            let [x0, y0, x1, y1, g, mx, my, bb, scale, flying] = *i;
            let rect = [x0, y0, x1, y1].map(|c| c as i32);
            let preview = InventoryPreview {
                rect,
                size: 17.0,
                y_offset: 0.25,
                mouse: (mx, my),
            };
            let mut mob = horse();
            mob.scale = scale;
            let mut e = record(1, [1.3, bb], None);
            if flying == 1.0 {
                e.pose = ruthenium_sim::entity::pose::FALL_FLYING;
            }
            // (As the mount is gathered: its box at scale 1.)
            let (ax, ay, gui) = avatar::inventory_transform(preview, 1.0, bb / scale, g);
            // The picture's own pixels are the GUI's from the box's corner.
            let picture = Affine::IDENTITY
                .translate([-x0 * g, -y0 * g, 0.0])
                .then_inner(gui);
            close(picture, rows, &format!("mount {n}"));
            let (posed, m) = gui_entity_mount_posed(&e, &mob, ax, ay);
            let [body, head, pitch, height, one, light] = *state;
            let what = format!("mount {n}: {m:?}");
            assert!((m.body_rot.1 - body).abs() < 1e-4, "{what}");
            assert_eq!(m.body_rot.0, m.body_rot.1, "{what}");
            let turn = mth::wrap_degrees(m.head_rot.1 - m.body_rot.1);
            assert!((turn - head).abs() < 1e-3, "{what}");
            assert!((posed.x_rot - pitch).abs() < 1e-4, "{what}");
            assert_eq!(posed.x_rot, m.rot_old.1, "{what}");
            assert!(m.vehicle_body.is_none() && m.scale == one, "{what}");
            assert!((e.size[1] / scale - height).abs() < 1e-5, "{what}");
            assert_eq!(light, 15728880.0);
        }
        assert_eq!(GUI_LIGHT, (15, 15));
    }

    #[test]
    fn a_dinnerbones_head_is_turned_back_before_the_mob_turns_it_again() {
        let mut mob = horse();
        mob.upside_down = true;
        let e = record(1, [1.3, 1.6], None);
        let (posed, m) = gui_entity_mount_posed(&e, &mob, 0.5, -0.25);
        // [`BlockEntityRenderer::add_mob`] turns an upside-down head the other way.
        let turn = mth::wrap_degrees(m.head_rot.1 - m.body_rot.1);
        assert!((turn + 0.5 * 20.0).abs() < 1e-4, "{turn}");
        assert!((posed.x_rot + 0.25 * 20.0).abs() < 1e-6, "{}", posed.x_rot);
    }

    #[test]
    fn the_mount_screen_draws_nothing_for_an_entity_it_does_not_know() {
        let entities = [
            record(5, [1.3, 1.6], Some(horse())),
            record(6, [0.5, 0.5], None),
        ];
        assert!(gui_entity_mount_of(&entities, 5).is_some_and(|(e, _)| e.id == 5));
        // Not in the level (out of range), or not a mob the client has a record of.
        assert!(gui_entity_mount_of(&entities, 7).is_none());
        assert!(gui_entity_mount_of(&entities, 6).is_none());
        assert!(gui_entity_mount_of(&[], 5).is_none());
    }

    #[test]
    fn a_picture_is_placed_sorted_and_clipped_in_its_box() {
        let part = |z: f32| Instance {
            batch: (0, 0, 0),
            quads: 1,
            transform: Affine::IDENTITY.translate([0.0, 0.0, z]),
            light: 0,
            colour: 0,
            texture: TextureId::MISSING,
            hurt: false,
            glint: Glint::None,
            source: 0,
        };
        // The stand's box at GUI scale 3: its parts a block in front of and behind it.
        let gui = gui_entity_stand_transform([10, 20, 50, 80], 3.0);
        let framed = gui_entity_framed(
            gui,
            [10, 20, 50, 80],
            3.0,
            vec![part(1.0), part(-1.0)],
            vec![(0.0, 0..1), (0.0, 1..2)],
        );
        assert_eq!(framed.scissor, [30, 60, 150, 240]);
        for (inst, z) in framed.instances.iter().zip([1.0, -1.0]) {
            let want = gui.then_inner(Affine::IDENTITY.translate([0.0, 0.0, z]));
            assert_eq!(inst.transform.0, want.0);
        }
        // Sorted by how far each is from the eye, which looks down the GUI's -z.
        let away: Vec<f32> = framed.sorted.iter().map(|s| s.0).collect();
        let z: Vec<f32> = framed
            .instances
            .iter()
            .map(|i| i.transform.0[2][3])
            .collect();
        assert_eq!(away, [-z[0], -z[1]]);
        assert!(away[0] != away[1]);
    }

    fn stack(name: &'static str, slot: Option<EquipmentSlot>) -> Stack {
        Stack {
            identity: 1,
            item: 1,
            count: 1,
            patch: Arc::new(ComponentPatch::EMPTY),
            c: Arc::new(Components {
                name,
                equippable: slot.map(|slot| Equippable {
                    slot,
                    swappable: true,
                    equip_on_interact: false,
                    can_be_sheared: false,
                }),
                ..Components::default()
            }),
        }
    }

    #[test]
    fn the_smithing_stand_wears_or_holds_the_result() {
        let bare = gui_entity_smithing_stand(&Stack::empty());
        assert!(bare.arms && !bare.plate && !bare.small);
        assert!(bare.worn.iter().chain(&bare.held).all(Stack::is_empty));
        for (slot, place) in [
            (EquipmentSlot::Head, 0),
            (EquipmentSlot::Chest, 1),
            (EquipmentSlot::Legs, 2),
            (EquipmentSlot::Feet, 3),
        ] {
            let s = gui_entity_smithing_stand(&stack("minecraft:netherite_helmet", Some(slot)));
            for (i, worn) in s.worn.iter().enumerate() {
                assert_eq!(worn.is_empty(), i != place, "{slot:?}");
            }
            assert!(s.held.iter().all(Stack::is_empty), "{slot:?}");
        }
        // Anything else (a tool, a mount's armour, a shield) is held in its left hand.
        for slot in [
            None,
            Some(EquipmentSlot::Body),
            Some(EquipmentSlot::OffHand),
        ] {
            let s = gui_entity_smithing_stand(&stack("minecraft:netherite_sword", slot));
            assert!(s.worn.iter().all(Stack::is_empty), "{slot:?}");
            assert!(s.held[0].is_empty() && !s.held[1].is_empty(), "{slot:?}");
        }
    }

    #[test]
    fn the_smithing_stand_is_posed_as_the_games() {
        let (bounds, state, lift, angle) = golden::STAND;
        assert_eq!(bounds, [121, 20, 161, 80, 25]);
        let [body, _pitch, plate, arms, _] = state;
        assert_eq!(
            (STAND_SCALE, STAND_BODY_ROT, STAND_LIFT),
            (bounds[4] as f32, body, lift[1])
        );
        assert_eq!((lift[0], lift[2]), (0.0, 0.0));
        let bare = gui_entity_smithing_stand(&Stack::empty());
        assert_eq!((bare.plate, bare.arms), (plate == 1.0, arms == 1.0));
        // `ARMOR_STAND_ANGLE`'s quaternion is our turns.
        let [x, y, z, w] = angle;
        let turned = Affine::IDENTITY.rotate_x(STAND_TILT).rotate_z(PI);
        let from_quaternion = Affine([
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - z * w),
                2.0 * (x * z + y * w),
                0.0,
            ],
            [
                2.0 * (x * y + z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - x * w),
                0.0,
            ],
            [
                2.0 * (x * z - y * w),
                2.0 * (y * z + x * w),
                1.0 - 2.0 * (x * x + y * y),
                0.0,
            ],
        ]);
        close(
            turned,
            &from_quaternion.0.concat().try_into().unwrap(),
            "angle",
        );

        let set = models();
        let model = Model::ArmorStand { small: false };
        for (n, ([left, top, g, light], own, armour, hands)) in golden::STANDS.iter().enumerate() {
            let (left, top) = (*left as i32, *top as i32);
            let rect = [left + 121, top + 20, left + 161, top + 80];
            let gui = gui_entity_stand_transform(rect, *g);
            let picture =
                Affine::IDENTITY.translate([-rect[0] as f32 * g, -rect[1] as f32 * g, 0.0]);
            let at =
                picture
                    .then_inner(gui)
                    .then_inner(stand_at(Affine::IDENTITY, STAND_BODY_ROT, 0.0));
            let what = format!("stand {n}");
            parts_are(&set, model, at, own, &what, |name, m| {
                stand_part(name, m, &bare, 0.0, true);
            });
            for (piece, want) in armour.iter().enumerate() {
                let model = Model::StandArmour {
                    small: false,
                    piece: piece as u8,
                };
                parts_are(
                    &set,
                    model,
                    at,
                    want,
                    &format!("{what}, armour {piece}"),
                    |name, m| {
                        stand_part(name, m, &bare, 0.0, false);
                    },
                );
            }
            for (arm, want) in ["right_arm", "left_arm"].iter().zip(hands) {
                let on_arm = set
                    .part_transform(model, arm, |name, m| {
                        stand_part(name, m, &bare, 0.0, true);
                    })
                    .unwrap();
                close(at.then_inner(on_arm), want, &format!("{what}, {arm}"));
            }
            assert_eq!(*light, 15728880.0);
        }
    }
}
