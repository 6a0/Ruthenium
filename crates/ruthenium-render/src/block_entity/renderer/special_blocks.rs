//! Block entities whose models are layers by name: a bell's body (BellRenderer), a
//! conduit (ConduitRenderer), a decorated pot (DecoratedPotRenderer) and a copper golem
//! statue (CopperGolemStatueBlockRenderer); and the beams of beacons (BeaconRenderer),
//! which are drawn from wherever they are, whatever of their sections is seen.

use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::OnceLock;

use ruthenium_javamath::mth;
use ruthenium_sim::block_entity::BeamSection;
use ruthenium_sim::direction::Direction;

use super::display_block::COPPER_GOLEMS;
use super::entities::{DEGREES, entity_diffuse_shade};
use super::*;

const CAGE_LAYER: &str = "minecraft:conduit#cage";
const WIND_LAYER: &str = "minecraft:conduit#wind";
const EYE_LAYER: &str = "minecraft:conduit#eye";
const CAGE: &str = "conduit/cage";
/// The wind's pictures: strips of frames, each half as high as it is wide.
const WIND: &str = "conduit/wind";
const WIND_VERTICAL: &str = "conduit/wind_vertical";
const OPEN_EYE: &str = "conduit/open_eye";
const CLOSED_EYE: &str = "conduit/closed_eye";
/// The ticks a frame of the wind's pictures is shown for (their animation's frametime).
const WIND_FRAME_TICKS: u128 = 3;
/// BeaconRenderer.BEAM_LOCATION, below textures/entity.
const BEAM: &str = "beacon/beacon_beam";
/// BeaconRenderer.MAX_RENDER_Y: how high the last stretch of a beam is drawn.
const BEAM_TOP: i32 = 2048;
/// A corner's light that is none: its colour is drawn as it is (lit_quad.vert).
const UNLIT: u16 = u16::MAX;

/// One bell, conduit, decorated pot or copper golem statue of a section.
#[derive(Clone, Copy)]
pub(super) struct CachedSpecial {
    pub(super) pos: [i32; 3],
    pub(super) state: u32,
    pub(super) kind: Kind,
    pub(super) light: u32,
    /// A pot's sides ([pot_sides]).
    pub(super) sides: [Option<u8>; 4],
}

/// The pictures a conduit and a beam are drawn with, beside those of the items.
pub(super) const TEXTURES: [&str; 6] = [CAGE, WIND, WIND_VERTICAL, OPEN_EYE, CLOSED_EYE, BEAM];

impl CachedSpecial {
    /// One block's, with a pot's sides read from its column's data.
    pub(super) fn of(
        pos: [i32; 3],
        state: u32,
        kind: Kind,
        light: u32,
        column: &ruthenium_sim::world::Column,
    ) -> CachedSpecial {
        let sides = if kind == Kind::DecoratedPot {
            let entity = column.block_entities().iter().find(|e| e.pos == pos);
            pot_sides(entity.and_then(|e| e.tag.as_deref()))
        } else {
            [None; 4]
        };
        CachedSpecial {
            pos,
            state,
            kind,
            light,
            sides,
        }
    }
}

/// The picture of a pottery pattern, by its place in [POTTERY_PATTERNS].
fn pottery_path(pattern: u8) -> Option<&'static str> {
    static PATHS: OnceLock<Vec<String>> = OnceLock::new();
    PATHS
        .get_or_init(|| {
            POTTERY_PATTERNS
                .iter()
                .map(|p| format!("decorated_pot/{p}_pottery_pattern"))
                .collect()
        })
        .get(usize::from(pattern))
        .map(String::as_str)
}

/// A pattern's place in [POTTERY_PATTERNS], by its name there.
pub(super) fn pattern_index(pattern: &str) -> Option<u8> {
    let i = POTTERY_PATTERNS.iter().position(|p| *p == pattern)?;
    Some(i as u8)
}

/// The patterns on the sides of a decorated pot, from its block entity's data
/// (PotDecorations.CODEC under sherds: an item for each of back, left, right and
/// front), in that order; none for a side without one or with an item that gives none.
pub(super) fn pot_sides(tag: Option<&nbt::Tag>) -> [Option<u8>; 4] {
    let sherds = tag
        .and_then(|t| t.as_compound()?.get("sherds"))
        .and_then(nbt::Tag::as_compound);
    let Some(sherds) = sherds else {
        return [None; 4];
    };
    ["back", "left", "right", "front"].map(|side| sherds.get(side).and_then(sherd_pattern_of))
}

/// The pattern an item gives a pot's side (ItemStackTemplate.CODEC: an item's name, or
/// its id with components, which may give another pattern or take the item's own away).
fn sherd_pattern_of(template: &nbt::Tag) -> Option<u8> {
    const GIVES: &str = "minecraft:provides_pottery_pattern";
    let (id, components) = match template {
        nbt::Tag::String(id) => (id.as_str(), None),
        nbt::Tag::Compound(c) => match c.get("id")? {
            nbt::Tag::String(id) => (
                id.as_str(),
                c.get("components").and_then(nbt::Tag::as_compound),
            ),
            _ => return None,
        },
        _ => return None,
    };
    if let Some(components) = components {
        if components
            .get("!minecraft:provides_pottery_pattern")
            .is_some()
        {
            return None;
        }
        if let Some(nbt::Tag::String(pattern)) = components.get(GIVES) {
            return pattern_index(pattern.strip_prefix("minecraft:").unwrap_or(pattern));
        }
    }
    let item = if id.contains(':') {
        ItemRegistry::from_name(id)
    } else {
        ItemRegistry::from_name(&format!("minecraft:{id}"))
    }?;
    pattern_index(sherd_pattern(item.id() as i32)?)
}

/// BellModel.setupAnim: how far a bell rung ticks ago leans about x and z, pushed the
/// way of direction.
fn bell_swing(ticks: f32, direction: Direction) -> [f32; 2] {
    let lean = mth::sin(f64::from(ticks / PI)) / (4.0 + ticks / 3.0);
    match direction {
        Direction::North => [-lean, 0.0],
        Direction::South => [lean, 0.0],
        Direction::East => [0.0, -lean],
        Direction::West => [0.0, lean],
        Direction::Down | Direction::Up => [0.0; 2],
    }
}

/// DecoratedPotRenderer.submit: how far a pot is turned about its middle, a share
/// progress of the way through its wobble. (26.3 never tells the renderer which wobble
/// it is, so every one is drawn as the one for a pot that takes nothing more, over the
/// time of its own.)
fn pot_turn(progress: f32) -> f32 {
    let turn = mth::sin(f64::from(-progress * 3.0 * PI)) * 0.125;
    turn * (1.0 - progress)
}

/// ConduitRenderer.submit's hh: how high an active conduit's cage and eye float.
fn conduit_lift(time: f32) -> f32 {
    let wave = mth::sin(f64::from(time * 0.1)) / 2.0 + 0.5;
    0.3 + (wave * wave + wave) * 0.2
}

/// A record of a sorted list by its position.
fn at_pos<T: Copy>(list: &[T], pos: [i32; 3], of: impl Fn(&T) -> [i32; 3]) -> Option<T> {
    if list.is_empty() {
        return None;
    }
    let i = list.binary_search_by_key(&pos, of).ok()?;
    Some(list[i])
}

/// The quads of one stretch of a beam (BeaconRenderer.submitBeaconBeam): a square
/// column that turns with the time, and a wider one around it that is seen through;
/// at is the block's corner, from the camera, and the picture runs up both.
#[allow(clippy::too_many_arguments)]
fn beam_quads(
    at: Affine,
    time: f32,
    start: i32,
    height: i32,
    colour: u32,
    radius: f32,
    glow_radius: f32,
    texture: TextureId,
    solid: &mut Vec<LitQuad>,
    glow: &mut Vec<LitQuad>,
) {
    let (bottom, top) = (start as f32, (start + height) as f32);
    let middle = at.translate([0.5, 0.0, 0.5]);
    let scroll = if height < 0 { time } else { -time };
    let slide = scroll * 0.2 - (scroll * 0.1).floor();
    let v_bottom = -1.0 + (slide - slide.floor());
    let part = |at: Affine, colour: u32, corners: [[f32; 2]; 4], v_top: f32, out: &mut Vec<_>| {
        let [wn, en, ws, es] = corners;
        // BeaconRenderer.renderPart and renderQuad: each side from its top.
        for (a, b) in [(wn, en), (es, ws), (en, es), (ws, wn)] {
            out.push(LitQuad {
                corners: [
                    at.point([a[0], top, a[1]]),
                    at.point([a[0], bottom, a[1]]),
                    at.point([b[0], bottom, b[1]]),
                    at.point([b[0], top, b[1]]),
                ],
                uvs: [[1.0, v_top], [1.0, v_bottom], [0.0, v_bottom], [0.0, v_top]],
                colours: [colour; 4],
                lights: [UNLIT; 4],
                texture,
            });
        }
    };
    let r = radius;
    part(
        middle.rotate_y((time * 2.25 - 45.0) * DEGREES),
        record_colour(colour),
        [[0.0, r], [r, 0.0], [-r, 0.0], [0.0, -r]],
        height as f32 * (0.5 / r) + v_bottom,
        solid,
    );
    let g = glow_radius;
    part(
        middle,
        // ARGB.color(32, color).
        (record_colour(colour) & 0x00FF_FFFF) | (32 << 24),
        [[-g, -g], [g, -g], [-g, g], [g, g]],
        height as f32 + v_bottom,
        glow,
    );
}

impl BlockEntityRenderer {
    /// Which way the camera looks, has to its right and has above it: a conduit's eye
    /// faces it.
    pub fn set_camera_axes(&mut self, axes: [[f32; 3]; 3]) {
        self.camera_axes = axes;
    }

    /// Notes how many frames a picture of a conduit's wind has, when it is uploaded.
    pub(super) fn note_strip(&mut self, path: &str, id: TextureId, width: u32, height: u32) {
        if path == WIND || path == WIND_VERTICAL {
            let frames = (u64::from(height) * 2 / u64::from(width.max(1))).max(1);
            self.wind_frames.insert(id, frames as u32);
        }
    }

    /// Adds a bell's body, a conduit, a decorated pot or a copper golem statue; origin
    /// is its block's corner, from the camera.
    pub(super) fn add_special_block(
        &mut self,
        s: &CachedSpecial,
        origin: [f32; 3],
        frame: &Frame,
        partial: f32,
        textures: &TextureTable,
    ) {
        let at = Affine::IDENTITY.translate(origin);
        let placed = at.then_inner(place::transform(s.kind, s.state));
        match s.kind {
            Kind::Bell => {
                let Some(t) = self.mob_texture(BELL_TEXTURE, textures) else {
                    return;
                };
                let swing = at_pos(&frame.bells, s.pos, |b| b.pos)
                    .map(|b| bell_swing(b.ticks as f32 + partial, b.direction));
                self.add_layer_parts(
                    BELL_LAYER,
                    placed,
                    s.light,
                    SOLID,
                    t,
                    WHITE,
                    Glint::None,
                    |name, m| {
                        if let (Some([x, z]), "bell_body") = (swing, name) {
                            m.rotation[0] = x;
                            m.rotation[2] = z;
                        }
                        true
                    },
                );
            }
            Kind::DecoratedPot => {
                let turn = at_pos(&frame.pot_wobbles, s.pos, |w| w.pos)
                    .map(|w| w.progress(frame.game_time, partial))
                    .filter(|p| (0.0..=1.0).contains(p))
                    .map(pot_turn);
                let placed = match turn {
                    Some(turn) => placed
                        .translate([0.5, 0.0, 0.5])
                        .rotate_y(turn)
                        .translate([-0.5, 0.0, -0.5]),
                    None => placed,
                };
                self.add_pot(placed, s.light, s.sides, textures);
            }
            Kind::CopperGolemStatue(weather) => {
                let path = COPPER_GOLEMS[usize::from(weather.min(3))];
                let (Some(t), Some(pose)) = (
                    self.mob_texture(path, textures),
                    place::statue_pose(s.state),
                ) else {
                    return;
                };
                // (As the item's: no side of it is seen from behind.)
                self.add_layer_parts(
                    copper_golem_statue_layer(pose),
                    placed,
                    s.light,
                    CUTOUT,
                    t,
                    WHITE,
                    Glint::None,
                    copper_golem_statue_pose,
                );
            }
            Kind::Conduit => self.add_conduit(s, at, frame, partial, textures),
            _ => {}
        }
    }

    /// Adds a decorated pot's neck, top and bottom, and its four sides with their
    /// patterns ([back, left, right, front]) or plain (DecoratedPotRenderer.submit).
    pub(super) fn add_pot(
        &mut self,
        placed: Affine,
        light: u32,
        sides: [Option<u8>; 4],
        textures: &TextureTable,
    ) {
        if let Some(base) = self.mob_texture(DECORATED_POT_BASE_TEXTURE, textures) {
            self.add_layer_parts(
                DECORATED_POT_BASE_LAYER,
                placed,
                light,
                SOLID,
                base,
                WHITE,
                Glint::None,
                |_, _| true,
            );
        }
        for (part, pattern) in ["back", "left", "right", "front"].into_iter().zip(sides) {
            let picture = pattern
                .and_then(pottery_path)
                .and_then(|path| self.mob_texture(path, textures))
                .or_else(|| self.mob_texture(DECORATED_POT_SIDE_TEXTURE, textures));
            if let Some(t) = picture {
                self.add_layer_parts(
                    DECORATED_POT_SIDES_LAYER,
                    placed,
                    light,
                    SOLID,
                    t,
                    WHITE,
                    Glint::None,
                    |name, _| name.is_empty() || name == part,
                );
            }
        }
    }

    /// Adds a conduit (ConduitRenderer.submit): its shell at rest, or active its cage,
    /// its wind twice and its eye, which faces the camera.
    fn add_conduit(
        &mut self,
        s: &CachedSpecial,
        at: Affine,
        frame: &Frame,
        partial: f32,
        textures: &TextureTable,
    ) {
        let record = at_pos(&frame.conduits, s.pos, |c| c.pos);
        let Some(active) = record.filter(|r| r.conduit.active) else {
            let Some(t) = self.mob_texture(CONDUIT_TEXTURE, textures) else {
                return;
            };
            // (Turned by as many degrees as an active one is by radians, as the game
            // has it.)
            let turned = record.map_or(0.0, |r| r.rotation(0.0)) * DEGREES;
            let placed = at.translate([0.5; 3]).rotate_y(turned);
            self.add_layer_parts(
                CONDUIT_LAYER,
                placed,
                s.light,
                SOLID,
                t,
                WHITE,
                Glint::None,
                |_, _| true,
            );
            return;
        };
        let lifted = at.translate([0.5, conduit_lift(active.time(partial)), 0.5]);
        if let Some(t) = self.mob_texture(CAGE, textures) {
            // About (0.5, 1, 0.5), made one long.
            let axis = [0.408_248_3, 0.816_496_6, 0.408_248_3];
            self.add_layer_parts(
                CAGE_LAYER,
                lifted.rotate_axis(active.rotation(partial), axis),
                s.light,
                CUTOUT_FACES,
                t,
                WHITE,
                Glint::None,
                |_, _| true,
            );
        }
        let phase = active.phase();
        let wind = if phase == 1 { WIND_VERTICAL } else { WIND };
        if let Some(t) = self.mob_texture(wind, textures) {
            let middle = at.translate([0.5; 3]);
            let blown = match phase {
                1 => middle.rotate_x(FRAC_PI_2),
                2 => middle.rotate_z(FRAC_PI_2),
                _ => middle,
            };
            let frames = self.wind_frames.get(&t).copied().unwrap_or(1);
            // (The game's pictures move on with the client's ticks, whatever the level's
            // do.)
            let ticks = self.started.elapsed().as_millis() / 50;
            let shown = (ticks / WIND_FRAME_TICKS % u128::from(frames)) as u32;
            let cardinal = frame.environment.cardinal_light;
            // (Turned about x and z by half a turn each: about y by one.)
            for placed in [blown, middle.scale([0.875; 3]).rotate_y(PI)] {
                self.add_wind(placed, t, [shown as f32, frames as f32], s.light, cardinal);
            }
        }
        let eye = if active.conduit.hunting {
            OPEN_EYE
        } else {
            CLOSED_EYE
        };
        if let Some(t) = self.mob_texture(eye, textures) {
            // The camera's orientation, turned about z and about y by half a turn each.
            let [forward, right, up] = self.camera_axes;
            let facing = Affine::basis(right, up.map(|c| -c), forward);
            self.add_layer_parts(
                EYE_LAYER,
                lifted
                    .scale([0.5; 3])
                    .then_inner(facing)
                    .scale([1.333_333_4; 3]),
                s.light,
                CUTOUT_FACES,
                t,
                WHITE,
                Glint::None,
                |_, _| true,
            );
        }
    }

    /// Adds a conduit's wind at placed: its box's faces with the frame shown of the
    /// frames its picture has, each lit from the side it is seen from (entityCutout).
    fn add_wind(
        &mut self,
        placed: Affine,
        texture: TextureId,
        [shown, frames]: [f32; 2],
        light: u32,
        cardinal: CardinalLight,
    ) {
        self.parts.clear();
        if !self
            .models
            .draw_layer(WIND_LAYER, &mut self.parts, |_, _| true)
        {
            return;
        }
        let faces = self.models.quads();
        for p in &self.parts {
            let t = placed.then_inner(p.transform);
            let first = p.first_quad as usize;
            for face in &faces[first..first + p.quads as usize] {
                let corners = face
                    .corners
                    .map(|[x, y, z, ..]| t.point([x / 16.0, y / 16.0, z / 16.0]));
                let uvs = face.corners.map(|[.., u, v]| [u, (v + shown) / frames]);
                let [nx, ny, nz] = face.normal;
                let mut n: [f32; 3] =
                    std::array::from_fn(|i| t.0[i][0] * nx + t.0[i][1] * ny + t.0[i][2] * nz);
                let long = n.iter().map(|c| c * c).sum::<f32>().sqrt().max(1.0e-6);
                // (The camera is where the corners are counted from.)
                let towards: f32 = (0..3).map(|i| n[i] * corners[0][i]).sum();
                let side = if towards > 0.0 { -1.0 } else { 1.0 };
                n = n.map(|c| c / long * side);
                let shade = (entity_diffuse_shade(n, cardinal) * 255.0).round() as u32;
                self.lit_quads[LIT_CUTOUT].push(LitQuad {
                    corners,
                    uvs,
                    colours: [0xFF00_0000 | (shade << 16) | (shade << 8) | shade; 4],
                    lights: [light as u16; 4],
                    texture,
                });
            }
        }
    }

    /// Adds the beams of the frame's beacons that are within the view distance of the
    /// camera, sideways (BeaconRenderer.shouldRender; shouldRenderOffScreen): each
    /// stretch in its colour, the last on up, wider the farther away it is unless the
    /// player looks through a spyglass.
    pub fn gather_beams(
        &mut self,
        frame: &Frame,
        partial: f32,
        camera: [f64; 3],
        view: &View,
        view_distance: i32,
        textures: &TextureTable,
    ) {
        if frame.beacons.is_empty() {
            return;
        }
        let Some(texture) = self.mob_texture(BEAM, textures) else {
            return;
        };
        let time = frame.game_time.rem_euclid(40) as f32 + partial;
        let reach = f64::from(view_distance) * 16.0;
        let scoping = frame.player.first_person.scoping;
        let (solid, glow) = self.lit_quads.split_at_mut(LIT_BEAM_GLOW);
        let (solid, glow) = (&mut solid[LIT_BEAM], &mut glow[0]);
        for beacon in &frame.beacons {
            let [x, y, z] = beacon.pos;
            let (dx, dz) = (
                f64::from(x) + 0.5 - camera[0],
                f64::from(z) + 0.5 - camera[2],
            );
            let away = dx * dx + dz * dz;
            if away >= reach * reach {
                continue;
            }
            let wider = if scoping {
                1.0
            } else {
                (away.sqrt() as f32 / 96.0).max(1.0)
            };
            let at = Affine::IDENTITY.translate([
                (x - view.block[0]) as f32 + view.offset[0],
                (y - view.block[1]) as f32 + view.offset[1],
                (z - view.block[2]) as f32 + view.offset[2],
            ]);
            let mut start = 0;
            let last = beacon.sections.len().saturating_sub(1);
            for (i, &BeamSection { colour, height }) in beacon.sections.iter().enumerate() {
                let drawn = if i == last { BEAM_TOP } else { height };
                beam_quads(
                    at,
                    time,
                    start,
                    drawn,
                    colour,
                    0.2 * wider,
                    0.25 * wider,
                    texture,
                    solid,
                    glow,
                );
                start += height;
            }
            self.stats.drawn += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(s: &str) -> nbt::Tag {
        nbt::Tag::String(s.to_owned())
    }

    fn compound(entries: &[(&str, nbt::Tag)]) -> nbt::Tag {
        let mut c = nbt::Compound::new();
        for (name, tag) in entries {
            c.put(name, tag.clone());
        }
        nbt::Tag::Compound(c)
    }

    #[test]
    fn a_pots_sides_are_its_sherds_patterns() {
        let index = pattern_index;
        assert_eq!(pot_sides(None), [None; 4]);
        assert_eq!(pot_sides(Some(&compound(&[]))), [None; 4]);
        // An item's name alone, an id in a compound, a brick (which gives none) and a
        // side left out.
        let tag = compound(&[(
            "sherds",
            compound(&[
                ("front", string("minecraft:angler_pottery_sherd")),
                (
                    "back",
                    compound(&[("id", string("minecraft:skull_pottery_sherd"))]),
                ),
                ("left", string("minecraft:brick")),
            ]),
        )]);
        assert_eq!(
            pot_sides(Some(&tag)),
            [index("skull"), None, None, index("angler")]
        );
        assert!(index("skull").is_some() && index("angler") == Some(0));
        // Components give another pattern, or take the item's own away; a name without
        // a namespace is minecraft's.
        let side = |components: nbt::Tag| {
            compound(&[
                ("id", string("minecraft:heart_pottery_sherd")),
                ("components", components),
            ])
        };
        let tag = compound(&[(
            "sherds",
            compound(&[
                (
                    "back",
                    side(compound(&[(
                        "minecraft:provides_pottery_pattern",
                        string("minecraft:snort"),
                    )])),
                ),
                (
                    "left",
                    side(compound(&[(
                        "!minecraft:provides_pottery_pattern",
                        compound(&[]),
                    )])),
                ),
                ("right", side(compound(&[]))),
                ("front", string("howl_pottery_sherd")),
            ]),
        )]);
        assert_eq!(
            pot_sides(Some(&tag)),
            [index("snort"), None, index("heart"), index("howl")]
        );
        // The older list of four items is not this version's data.
        let list = compound(&[("sherds", nbt::Tag::List(vec![string("minecraft:brick")]))]);
        assert_eq!(pot_sides(Some(&list)), [None; 4]);
        assert_eq!(
            pottery_path(0),
            Some("decorated_pot/angler_pottery_pattern")
        );
        assert_eq!(pottery_path(23), None);
    }

    #[test]
    fn a_bell_swings_away_from_where_it_was_hit_and_comes_to_rest() {
        // The game's own numbers: sin(t / PI) / (4 + t / 3).
        let lean = |t: f32| mth::sin(f64::from(t / PI)) / (4.0 + t / 3.0);
        assert_eq!(bell_swing(2.5, Direction::North), [-lean(2.5), 0.0]);
        assert_eq!(bell_swing(2.5, Direction::South), [lean(2.5), 0.0]);
        assert_eq!(bell_swing(2.5, Direction::East), [0.0, -lean(2.5)]);
        assert_eq!(bell_swing(2.5, Direction::West), [0.0, lean(2.5)]);
        assert_eq!(bell_swing(2.5, Direction::Up), [0.0; 2]);
        assert_eq!(bell_swing(0.0, Direction::North), [0.0, 0.0]);
        // It leans most early on and less with every swing.
        let most =
            |range: std::ops::Range<i32>| range.map(|t| lean(t as f32).abs()).fold(0.0, f32::max);
        assert!(most(0..10) > 0.15 && most(0..10) < 0.25);
        assert!(most(40..50) < most(20..30) && most(20..30) < most(0..10));
    }

    #[test]
    fn a_pot_turns_back_and_forth_less_and_less() {
        assert_eq!(pot_turn(0.0), 0.0);
        assert!(pot_turn(1.0).abs() < 1e-6);
        // One way first, then the other, then the first again: three half waves.
        assert!(pot_turn(1.0 / 6.0) < -0.1);
        assert!(pot_turn(0.5) > 0.06 && pot_turn(0.5) < 0.0626);
        assert!(pot_turn(5.0 / 6.0) < 0.0 && pot_turn(5.0 / 6.0) > -0.03);
    }

    #[test]
    fn a_conduits_cage_floats_within_its_block() {
        let heights: Vec<f32> = (0..200).map(|t| conduit_lift(t as f32 * 0.5)).collect();
        let (low, high) = heights
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), &y| (l.min(y), h.max(y)));
        // hh runs from 0 to 2: from 0.3 to 0.7 of the block.
        assert!((0.3..0.302).contains(&low), "{low}");
        assert!((0.698..=0.7001).contains(&high), "{high}");
    }

    #[test]
    fn a_beam_is_a_turning_column_in_a_wider_one() {
        let (mut solid, mut glow) = (Vec::new(), Vec::new());
        let texture = TextureId::MISSING;
        let at = Affine::IDENTITY.translate([10.0, 20.0, 30.0]);
        // At time 20 the column has turned by 0 degrees: 20 * 2.25 - 45.
        beam_quads(
            at, 20.0, 3, 5, 0x11_2233, 0.2, 0.25, texture, &mut solid, &mut glow,
        );
        assert_eq!((solid.len(), glow.len()), (4, 4));
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5);
        // Its first side runs from the south corner to the east one, from the top.
        let q = &solid[0];
        assert!(near(q.corners[0], [10.5, 28.0, 30.7]), "{:?}", q.corners);
        assert!(near(q.corners[1], [10.5, 23.0, 30.7]));
        assert!(near(q.corners[2], [10.7, 23.0, 30.5]));
        assert!(near(q.corners[3], [10.7, 28.0, 30.5]));
        // The picture runs up it once every 0.4 blocks, and has slid by the time:
        // frac(-20 * 0.2 - floor(-20 * 0.1)) is 0.
        assert_eq!(q.uvs[1], [1.0, -1.0]);
        assert_eq!(q.uvs[0], [1.0, 5.0 * 2.5 - 1.0]);
        assert_eq!(q.uvs[2][0], 0.0);
        // Its own colour, whole and unlit; the wider one's is an eighth there.
        assert_eq!(q.colours, [0xFF33_2211; 4]);
        assert_eq!(q.lights, [UNLIT; 4]);
        let g = &glow[0];
        assert_eq!(g.colours, [0x2033_2211; 4]);
        assert!(near(g.corners[0], [10.25, 28.0, 30.25]));
        assert!(near(g.corners[2], [10.75, 23.0, 30.25]));
        assert_eq!(g.uvs[0], [1.0, 5.0 - 1.0]);
        // Between ticks the picture slides down and the column turns on.
        solid.clear();
        glow.clear();
        beam_quads(at, 21.5, 0, 1, 0, 0.2, 0.25, texture, &mut solid, &mut glow);
        let slide = -21.5f32 * 0.2 - (-21.5f32 * 0.1).floor();
        assert_eq!(solid[0].uvs[1][1], -1.0 + (slide - slide.floor()));
        assert!(!near(solid[0].corners[1], [10.5, 20.0, 30.7]));
        assert!(near(glow[0].corners[1], [10.25, 20.0, 30.25]));
    }
}
