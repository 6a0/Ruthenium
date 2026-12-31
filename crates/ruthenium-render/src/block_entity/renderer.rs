//! Draws block entities: instances of model parts, gathered each frame from the sections in
//! view, a draw for all instances of one part in one layer; the text of signs, a draw for
//! all glyphs; and players, from the same parts as their heads, with their shadows under
//! them and their names over them.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::task::Poll;
use std::time::{SystemTime, UNIX_EPOCH};

use needles::{ItemWorld, Owner};
use ruthenium_assets::Font;
use ruthenium_assets::font::Glyph;
use ruthenium_assets::item::{
    ChestHalf, CopperGolemPose, CustomModelData, Drawn, EndCubeEffect, HeadKind, Held, ItemMesh,
    ItemModels, ItemTransform, LocalTime, Needle, Special, Tint,
};
use ruthenium_data::v26_3::registries::{DataComponentType, Item as ItemRegistry};
use ruthenium_gpu::{
    Arrival, BufferPool, DynamicBuffer, Error, FrameData, Gpu, MAX_FRAMES_IN_FLIGHT,
    MAX_INDIRECT_DRAWS, Pass, PoolConfig, RangeHandle, TextureDesc, TextureId, TextureTable,
    UploadRing, UploadTicket, VertexAttribute, VertexInput, vk,
};
use ruthenium_protocol::item::{Component, ItemStack};
use ruthenium_protocol::nbt;
use ruthenium_protocol::profile::ResolvableProfile;
use ruthenium_protocol::text::{Style, StyledText};
use ruthenium_protocol::wire::Reader;
use ruthenium_shaders::interface::{GLINT, GLYPH, LINE, LIT_QUAD, MODEL_PART, SHADOW, SIGN};
use ruthenium_sim::avatar::{AvatarRecord, DEFAULT_SKINS, SkinSource, Swing};
use ruthenium_sim::entity::look::DisplayState;
use ruthenium_sim::environment::CardinalLight;
use ruthenium_sim::item::{Components, DYE_COLOURS, EquipmentSlot, Stack, Trim};
use ruthenium_sim::scene::{EntityRecord, Frame, OthersTick, SectionKey, Terrain};
use ruthenium_sim::scoreboard::{NameRecord, NameText};
use ruthenium_ui::NO_TEXTURE;
use ruthenium_ui::Quad;
use ruthenium_ui::hud::font_of;
use ruthenium_ui::hud::{ExtraItem, HudFace, HudItem, HudItemOwner, HudLayout, HudText};

use super::FastMap;
use super::affine::Affine;
use super::avatar::{self, Figure, InventoryPreview, Moment};
use super::book::{self, BookState};
use super::cape::{self, CapePhysics};
use super::equipment::{self, EquipmentSet};
use super::hand::{self, Hands, Shown};
use super::model::{Model, ModelSet, Moved, PartDraw, Pose, Skull};
use super::nametag;
use super::place::{self, Chest, DYES, Kind};
use super::shadow::{self, Ground, Piece};
use super::sign::{self, GLYPH_WORDS, GlyphPages, SignText};
use super::skins::{self, LoadedSkin, Look, SkinAlpha, Skins, default_path};
use super::trims::{Colouring, TRIM_TEXELS_PER_FRAME, TrimCache, trim_allowed};
use super::tumble;
use crate::Made;
use crate::atmosphere::Fog;
use crate::pipelines::PipelineId;
use crate::sky::SkyImage;
use crate::terrain::table::BlockTable;
use crate::terrain::world::{VANILLA_HURT_COLOUR, write_world, write_world_with_hurt};
use crate::terrain::{CameraPose, View};

mod display_block;
mod entities;
mod flames;
mod gui_entity;
mod leashes;
pub mod lightning;
mod maps;
mod mob_anims;
mod mobs;
mod moving_blocks;
mod needles;
mod outline;
mod portal;
mod room;
mod special_blocks;
mod spit_bullet;
mod vehicles;
pub use mobs::{MOB_EQUIPMENT_DIRS, VillagerHat, mob_texture_paths, villager_hat_paths};
pub(crate) use moving_blocks::{BlockLook, Landed};
pub(crate) use outline::OutlineRegion;
pub(crate) use portal::{FAR_SQ, reaches_far};
// (The game's numbers as it writes them, in the shapes its cases have.)
#[cfg(test)]
#[allow(clippy::approx_constant, clippy::excessive_precision)]
mod display_golden;
#[cfg(test)]
#[allow(clippy::approx_constant, clippy::type_complexity)]
mod entity_golden;
#[cfg(test)]
#[allow(clippy::approx_constant, clippy::type_complexity)]
mod loom_golden;
#[cfg(test)]
#[allow(clippy::approx_constant, clippy::type_complexity)]
mod mob_anim_golden;
#[cfg(test)]
mod needle_golden;
#[cfg(test)]
#[allow(clippy::approx_constant, clippy::type_complexity)]
mod spit_bullet_golden;
#[cfg(test)]
#[allow(clippy::approx_constant, clippy::type_complexity)]
mod vehicle_golden;

/// Bytes of a vertex: position (blocks) and texture coordinate as floats, and the normal.
pub const VERTEX_BYTES: usize = 24;

/// The layout of the models' vertices: `model.vert`'s inputs.
pub const MODEL_VERTEX: VertexInput = VertexInput {
    stride: VERTEX_BYTES as u32,
    attributes: &[
        VertexAttribute {
            offset: 0,
            format: vk::Format::R32G32B32_SFLOAT,
        },
        VertexAttribute {
            offset: 12,
            format: vk::Format::R32G32_SFLOAT,
        },
        VertexAttribute {
            offset: 20,
            format: vk::Format::R8G8B8A8_SNORM,
        },
    ],
    per_instance: false,
    instance_stride: 0,
    instance_attributes: &[],
};

/// Dual-binding vertex layout for `model_fast_vert` pipelines: binding 0 carries the
/// 24-byte mesh vertex (`a_position`, `a_uv`, `a_normal`), and binding 1 carries the
/// 64-byte per-instance `MODEL_PART` record (`a_row0..2`, `a_meta`), eliminating 15
/// scalar SSBO reads per vertex.
pub const MODEL_INSTANCED_VERTEX: VertexInput = VertexInput {
    stride: VERTEX_BYTES as u32,
    attributes: MODEL_VERTEX.attributes,
    per_instance: false,
    instance_stride: PART_BYTES as u32,
    instance_attributes: &[
        VertexAttribute {
            offset: 0,
            format: vk::Format::R32G32B32A32_SFLOAT,
        },
        VertexAttribute {
            offset: 16,
            format: vk::Format::R32G32B32A32_SFLOAT,
        },
        VertexAttribute {
            offset: 32,
            format: vk::Format::R32G32B32A32_SFLOAT,
        },
        VertexAttribute {
            offset: 48,
            format: vk::Format::R32G32B32A32_UINT,
        },
        // `a_meta`'s second word again, its bytes read as a colour (`a_colour`).
        VertexAttribute {
            offset: 52,
            format: vk::Format::R8G8B8A8_UNORM,
        },
    ],
};

/// The same vertices' places alone, for `model_portal.vert`.
pub const MODEL_PORTAL_VERTEX: VertexInput = VertexInput {
    stride: VERTEX_BYTES as u32,
    attributes: &[VertexAttribute {
        offset: 0,
        format: vk::Format::R32G32B32_SFLOAT,
    }],
    per_instance: false,
    instance_stride: 0,
    instance_attributes: &[],
};

/// Same 24-byte vertex buffer, omitting unused location 2 (`a_normal`) for `model_outline.vert`.
pub const MODEL_OUTLINE_VERTEX: VertexInput = VertexInput {
    stride: VERTEX_BYTES as u32,
    attributes: &[
        VertexAttribute {
            offset: 0,
            format: vk::Format::R32G32B32_SFLOAT,
        },
        VertexAttribute {
            offset: 12,
            format: vk::Format::R32G32_SFLOAT,
        },
    ],
    per_instance: false,
    instance_stride: 0,
    instance_attributes: &[],
};

/// Per-instance 48-byte glyph vertex layout (`in_box`, `in_slant_near_around`, `in_tex_size_col_sign`)
/// read by `sign_text.vert` and `sign_outline.vert` from persistent 2-slot `CachedGlyphBuf`s.
pub const GLYPH_VERTEX_INPUT: VertexInput = VertexInput {
    stride: GLYPH_RECORD_BYTES as u32,
    attributes: &[
        VertexAttribute {
            offset: 0,
            format: vk::Format::R32G32B32A32_SFLOAT,
        },
        VertexAttribute {
            offset: 16,
            format: vk::Format::R32G32B32A32_SFLOAT,
        },
        VertexAttribute {
            offset: 32,
            format: vk::Format::R32G32B32A32_UINT,
        },
        // The colour again, as its four bytes: the vertex stage takes it from here and
        // unpacks nothing.
        VertexAttribute {
            offset: 40,
            format: vk::Format::R8G8B8A8_UNORM,
        },
    ],
    per_instance: true,
    instance_stride: 0,
    instance_attributes: &[],
};

/// Where the models' push constants are, in bytes: four words the vertex stage reads, then
/// the fog as the terrain's fragments read it (its colour and its lines), then the
/// camera's view-projection matrix so vertex stages do not chase FrameWords per vertex.
pub(crate) const PUSH_FOG_COLOUR: usize = 16;
pub(crate) const PUSH_FOG_ENVIRONMENTAL: usize = 32;
pub(crate) const PUSH_FOG_RENDER_DISTANCE: usize = 40;
pub(crate) const PUSH_VIEW_PROJECTION: usize = 48;
pub(crate) const MODEL_PUSH_BYTES: usize = 112;

/// Block entities as far as this from the camera are drawn, in blocks.
const VIEW_DISTANCE: f64 = 64.0;
/// How far a section has to have faded in for its block entities to be drawn.
pub(crate) const MIN_VISIBILITY: f32 = 0.3;
/// Item frames and paintings are drawn this much farther from the camera
/// (`VIEW_OFFSET_Z_LAYERING_FORWARD`: a map stays in front of its frame at any distance).
const AWAY_FROM_CAMERA: f32 = 1.0 + 1.0 / 4096.0;
/// Bit 20 of `Instance::light` (`pack_light_rgb` shifts it to GPU bit 28 = `0x1000_0000u`):
/// `model_fast_vert.glsl` and `model.vert` scale `position *= 1.0 - 1.0 / 4096.0` in VS.
const LIGHT_NEARER: u32 = 1 << 20;
/// Patterns of one banner that are drawn.
const MAX_PATTERNS: usize = 16;
/// Banners whose patterns, and signs whose text, are kept between frames.
const KEPT_PATTERNS: usize = 4096;
const KEPT_SIGNS: usize = 4096;
const KEPT_HEADS: usize = 4096;
/// Heads that are items whose skins' sources are kept.
const KEPT_ITEM_HEADS: usize = 512;
const KEPT_NAMES: usize = 4096;
/// Text displays whose laid-out text is kept: once there are as many, all are forgotten.
const KEPT_DISPLAY_TEXTS: usize = 4096;
/// How far a player's shadow reaches from its middle, for a player of the usual size, and
/// how strong it is (`AvatarRenderer`'s shadow radius, `EntityRenderer.shadowStrength`).
const PLAYER_SHADOW: f32 = 0.5;
const SHADOW_STRENGTH: f32 = 1.0;
/// Pieces of shadows drawn in a frame at most.
const MAX_SHADOW_PIECES: usize = 1 << 16;
/// The bit of a text's light that says it is drawn in none (`sign_vert.glsl`).
const UNLIT: u32 = 1 << 31;
/// How near the player has to be for glowing text to have its outline, in blocks.
const OUTLINE_DISTANCE: f64 = 16.0;

/// `AbstractSignRenderer.isOutlineVisible` (AbstractSignRenderer.java:87), for a sign
/// `distance_sqr` from the player: seen through a spyglass in first person, glowing
/// text has its outline at any distance; else only within [`OUTLINE_DISTANCE`].
fn scope_sign_outline_visible(distance_sqr: f64, frame: &Frame) -> bool {
    frame.hud.first_person && frame.player.first_person.scoping
        || distance_sqr < OUTLINE_DISTANCE * OUTLINE_DISTANCE
}
/// Bytes of the frame's data left for what is drawn after block entities.
const RESERVED: u64 = 512 << 10;
/// Bytes of it glyphs take at most.
const GLYPH_BYTES: u64 = 2 << 20;

/// A colour that leaves the texture as it is.
const WHITE: u32 = u32::MAX;
/// How strong the glint is and how fast it moves until the options say: the game's own
/// defaults of its Glint Strength and Glint Speed options.
const GLINT_STRENGTH: f32 = 0.75;
const GLINT_SPEED: f64 = 0.5;
/// The glints: which of the two pictures each is drawn from (armour's or items'), and how
/// large it lies over the pictures of armour, of items' own models (whose pictures are
/// small parts of an atlas) and of the models the game has for a shield or a trident
/// (`ARMOR_ENTITY_GLINT_TEXTURING`, `GLINT_TEXTURING`, `ENTITY_GLINT_TEXTURING`). The
/// last three lie over a compass or a clock, whose own pictures move: they are read by
/// where a face's corners are in the model instead (`ItemFeatureRenderer`'s special
/// foil, `SheetedDecalTextureGenerator`), a block being 128 texels of them
/// (`SPECIAL_FOIL_TEXTURE_SCALE`), drawn half as large in a GUI and three quarters as
/// large in the hand of the one who looks (`computeFoilDecalPose`). The seventh lies over
/// a shield, as over the game's other models, but by where the shield's picture is in the
/// game's atlas of them ([`glint_rows_within`]).
const GLINTS: [(usize, f32, f32); 7] = [
    (0, 0.16, 0.0),
    (1, 8.0, 0.0),
    (1, 0.5, 0.0),
    (1, 8.0, SPECIAL_FOIL / 0.5),
    (1, 8.0, SPECIAL_FOIL / 0.75),
    (1, 8.0, SPECIAL_FOIL),
    (1, 0.5, 0.0),
];
/// Which of [`GLINTS`] lies over a shield: as over the game's other models, but read by
/// where the shield's picture is among the shields' patterns.
const SHIELD_GLINT: usize = 6;
/// `ItemFeatureRenderer.SPECIAL_FOIL_TEXTURE_SCALE`.
const SPECIAL_FOIL: f32 = 0.007_812_5;

/// The game's Glint Strength and Glint Speed options (0 to 1 each), and whether items in
/// a GUI glint at all (a development switch: they do).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlintOptions {
    pub strength: f32,
    pub speed: f64,
    pub gui: bool,
}

impl Default for GlintOptions {
    fn default() -> GlintOptions {
        GlintOptions {
            strength: GLINT_STRENGTH,
            speed: GLINT_SPEED,
            gui: true,
        }
    }
}
/// Trims whose places on armour are kept.
const KEPT_TRIMS: usize = super::trims::KEPT_TRIMS;
/// Bytes of the one page the items' models are copied into as they are first held.
const ITEM_PAGE: u64 = 1 << 20;
/// The items' models at most: all of vanilla's are about 9.4 MiB. Pages are added only as
/// items are first shown.
const ITEM_BUDGET: u64 = 16 << 20;
/// Frames an item's model has gone undrawn before it can make room for another, and frames
/// between two looks for such models while something has no room.
const ITEM_IDLE_FRAMES: u32 = 120;
/// How much of the items' room is made at once when there is none left.
const ITEM_ROOM: u64 = ITEM_BUDGET / 4;
/// The picture of a trident's own model, below `textures/entity`.
const TRIDENT: &str = "trident/trident";
/// Model layers and textures for the remaining special item renderers.
const CONDUIT_LAYER: &str = "minecraft:conduit#shell";
const CONDUIT_TEXTURE: &str = "conduit/base";
const DECORATED_POT_BASE_LAYER: &str = "minecraft:decorated_pot_base#main";
const DECORATED_POT_SIDES_LAYER: &str = "minecraft:decorated_pot_sides#main";
const DECORATED_POT_BASE_TEXTURE: &str = "decorated_pot/decorated_pot_base";
const DECORATED_POT_SIDE_TEXTURE: &str = "decorated_pot/decorated_pot_side";
const BELL_LAYER: &str = "minecraft:bell#main";
const BELL_TEXTURE: &str = "bell/bell_body";
/// Vanilla's 23 decorated pot pattern ids (`DecoratedPotPatterns.java`), in registry order.
const POTTERY_PATTERNS: [&str; 23] = [
    "angler",
    "archer",
    "arms_up",
    "blade",
    "brewer",
    "burn",
    "danger",
    "explorer",
    "flow",
    "friend",
    "guster",
    "heart",
    "heartbreak",
    "howl",
    "miner",
    "mourner",
    "plenty",
    "prize",
    "scrape",
    "sheaf",
    "shelter",
    "skull",
    "snort",
];
/// `BookSpecialRenderer`: degrees to radians (`0.017453292F`).
const BOOK_DEGREES: f32 = 0.017_453_292;

/// A trim's picture and the palette it is coloured by.
type TrimKey = (String, Option<String>);
/// Where a trim and an equipment asset are, and whether it is on the legs.
type TrimPlace = (usize, usize, bool);

/// What glints over a part, or scrolls its texture coordinates, packed into 4 bytes:
/// `0` = none, `1..=7` = glint table index + 1, `0x8000_0000 | uq | (vq << 12)` = UV scroll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
struct Glint(u32);

#[allow(non_upper_case_globals)]
impl Glint {
    const None: Glint = Glint(0);
    const Armour: Glint = Glint(1);
    const Item: Glint = Glint(2);
    const Entity: Glint = Glint(3);
    /// Over a compass or a clock: in a GUI, in the hand of the one who looks, elsewhere.
    const SpecialGui: Glint = Glint(4);
    const SpecialNear: Glint = Glint(5);
    const Special: Glint = Glint(6);
    /// Over a shield without patterns.
    const Shield: Glint = Glint(SHIELD_GLINT as u32 + 1);
    const SCROLL_TAG: u32 = 0x8000_0000;

    /// Quantises a `[0, 1)` repeating UV scroll offset once on gather.
    #[inline]
    fn scroll(u: f32, v: f32) -> Glint {
        let uq = (u.rem_euclid(1.0) * 4096.0).floor() as u32 & 0xFFF;
        let vq = (v.rem_euclid(1.0) * 4096.0).floor() as u32 & 0xFFF;
        Glint(Self::SCROLL_TAG | uq | (vq << 12))
    }

    /// 24 bits the part's own shader reads: an end portal's time.
    #[inline]
    fn bits(bits: u32) -> Glint {
        Glint(Self::SCROLL_TAG | bits & 0x00FF_FFFF)
    }

    /// Non-zero scroll payload `uq | (vq << 12)` if this part scrolls UVs.
    #[inline]
    fn scroll_bits(self) -> Option<u32> {
        ((self.0 & Self::SCROLL_TAG) != 0).then_some(self.0 & 0x00FF_FFFF)
    }

    /// Which of [`GLINTS`] it is.
    #[inline]
    fn record(self) -> Option<usize> {
        let v = self.0;
        if v == 0 || (v & Self::SCROLL_TAG) != 0 {
            None
        } else {
            Some((v - 1) as usize)
        }
    }
}

/// `CuboidItemModelWrapper.hasSpecialAnimatedTexture`: a compass (the items of
/// `#minecraft:compasses` as the game's own data pack lists them) or a clock.
fn special_foil(c: &Components) -> bool {
    matches!(
        c.name,
        "minecraft:compass" | "minecraft:recovery_compass" | "minecraft:clock"
    )
}

/// Where a corner of a face reads a picture laid flat against the face, in blocks: what
/// `SheetedDecalTextureGenerator.setSheetedDecalUv` makes of its place in the model and
/// its face's direction, before the picture's size. `model.vert` does the same.
#[cfg(test)]
fn decal_uv(p: [f32; 3], normal: [f32; 3]) -> [f32; 2] {
    let [x, y, z] = normal.map(f32::abs);
    if y >= x && y >= z {
        [p[0], if normal[1] < 0.0 { -p[2] } else { p[2] }]
    } else if z >= x {
        [if normal[2] < 0.0 { -p[0] } else { p[0] }, -p[1]]
    } else {
        [if normal[0] < 0.0 { -p[2] } else { p[2] }, -p[1]]
    }
}

/// An item's model on its way to the GPU.
#[derive(Debug, Clone, Copy)]
enum ItemRange {
    /// Asked for, and not placed yet.
    Wanted,
    /// Placed, and not copied yet.
    Placed(RangeHandle),
    Copied {
        handle: RangeHandle,
        buffer: vk::Buffer,
        base_vertex: i32,
        ticket: UploadTicket,
    },
    Ready {
        handle: RangeHandle,
        buffer: vk::Buffer,
        base_vertex: i32,
        /// When it was last drawn, by [`BlockEntityRenderer::items_clock`].
        drawn: u32,
    },
    /// There was no room for it: asked for again once others have gone
    /// ([`BlockEntityRenderer::make_item_room`]).
    NoRoom,
    /// It is larger than a page: it never fits.
    TooLarge,
}

/// Which items' models go to make room for others: those not drawn for
/// [`ITEM_IDLE_FRAMES`], the longest unseen first, until `enough` bytes are free. `held` is
/// each one's number, when it was last drawn and its bytes; `now` is the same clock.
fn items_to_let_go(held: impl Iterator<Item = (u32, u32, u64)>, now: u32, enough: u64) -> Vec<u32> {
    let mut idle: Vec<(u32, u32, u64)> = held
        .map(|(mesh, drawn, bytes)| (now.wrapping_sub(drawn), mesh, bytes))
        .filter(|&(unseen, ..)| unseen >= ITEM_IDLE_FRAMES)
        .collect();
    idle.sort_unstable_by_key(|&(unseen, mesh, _)| (std::cmp::Reverse(unseen), mesh));
    let mut freed = 0;
    idle.into_iter()
        .take_while(|&(.., bytes)| {
            let more = freed < enough;
            freed += bytes;
            more
        })
        .map(|(_, mesh, _)| mesh)
        .collect()
}

/// An item's model as vertices: four for a quad, as [`MODEL_VERTEX`] has them.
fn item_vertices(mesh: &ItemMesh) -> Vec<u8> {
    let mut out = Vec::with_capacity(mesh.quads.len() * 4 * VERTEX_BYTES);
    for quad in &mesh.quads {
        let normal = ruthenium_assets::model::NORMALS[usize::from(quad.direction.min(5))]
            .map(|c| (c * 127.0) as i8 as u8);
        for (position, uv) in quad.positions.iter().zip(quad.uvs) {
            for c in position.iter().chain(&uv) {
                out.extend_from_slice(&c.to_le_bytes());
            }
            out.extend_from_slice(&normal);
            out.push(0);
        }
    }
    out
}

/// Whether a stack has a component of this name that is not its item's own.
fn has_component(stack: &Stack, name: &str) -> bool {
    stack.patch.added.iter().any(|(kind, _)| {
        u32::try_from(*kind)
            .ok()
            .and_then(DataComponentType::from_id)
            .is_some_and(|k| k.name() == name)
    })
}

/// `ItemDisplayContext` ordinals (`ItemDisplayContext.java:8-21`), selecting both the
/// item definition's `"display_context"` string and the model's `display` transform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemContext {
    None,
    ThirdPersonLeft,
    ThirdPersonRight,
    FirstPersonLeft,
    FirstPersonRight,
    Head,
    Gui,
    Ground,
    Fixed,
    OnShelf,
}

impl ItemContext {
    fn from_id(id: u8) -> ItemContext {
        match id {
            1 => ItemContext::ThirdPersonLeft,
            2 => ItemContext::ThirdPersonRight,
            3 => ItemContext::FirstPersonLeft,
            4 => ItemContext::FirstPersonRight,
            5 => ItemContext::Head,
            6 => ItemContext::Gui,
            7 => ItemContext::Ground,
            8 => ItemContext::Fixed,
            9 => ItemContext::OnShelf,
            _ => ItemContext::None,
        }
    }

    fn from_held(how: HeldHow, ground: bool) -> ItemContext {
        if how.gui {
            ItemContext::Gui
        } else if ground {
            ItemContext::Ground
        } else {
            match (how.first_person, how.left) {
                (false, true) => ItemContext::ThirdPersonLeft,
                (false, false) => ItemContext::ThirdPersonRight,
                (true, true) => ItemContext::FirstPersonLeft,
                (true, false) => ItemContext::FirstPersonRight,
            }
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            ItemContext::None => "none",
            ItemContext::ThirdPersonLeft => "thirdperson_lefthand",
            ItemContext::ThirdPersonRight => "thirdperson_righthand",
            ItemContext::FirstPersonLeft => "firstperson_lefthand",
            ItemContext::FirstPersonRight => "firstperson_righthand",
            ItemContext::Head => "head",
            ItemContext::Gui => "gui",
            ItemContext::Ground => "ground",
            ItemContext::Fixed => "fixed",
            ItemContext::OnShelf => "on_shelf",
        }
    }

    fn is_left(self) -> bool {
        matches!(
            self,
            ItemContext::ThirdPersonLeft | ItemContext::FirstPersonLeft
        )
    }

    fn transform(self, model: &ItemMesh) -> Option<ItemTransform> {
        match self {
            ItemContext::None => None,
            ItemContext::ThirdPersonLeft => model.hands[1],
            ItemContext::ThirdPersonRight => model.hands[0],
            ItemContext::FirstPersonLeft => model.first_person[1],
            ItemContext::FirstPersonRight => model.first_person[0],
            ItemContext::Head => model.head,
            ItemContext::Gui => model.gui,
            ItemContext::Ground => model.ground,
            ItemContext::Fixed => model.fixed,
            ItemContext::OnShelf => model.on_shelf,
        }
    }
}

/// What an item's definition is asked about a stack in `context`.
fn held<'a>(
    stack: &'a Stack,
    how: HeldHow,
    context: ItemContext,
    has_component: &'a dyn Fn(&str, bool) -> bool,
    local_time: Option<LocalTime>,
) -> Held<'a> {
    let c = &stack.c;
    Held {
        context: context.as_str(),
        left_handed: how.left_handed,
        using: how.using,
        use_ticks: how.use_ticks,
        use_remaining: how.use_remaining,
        damage: c
            .damageable()
            .then(|| (c.damage.unwrap_or(0), c.max_damage.unwrap_or(0))),
        count: (stack.count, c.max_stack_size()),
        charge: match (c.charged, c.charged_rocket) {
            (false, _) => "none",
            (true, true) => "rocket",
            (true, false) => "arrow",
        },
        charge_ticks: c.crossbow_charge_ticks as f32,
        trim_material: c
            .trim
            .as_deref()
            .map(|t| &*t.material)
            .filter(|m| !m.is_empty()),
        block_state: c.block_state.as_deref().map_or(&[][..], Vec::as_slice),
        has_component,
        local_time,
        custom: c
            .custom_model_data
            .as_deref()
            .map_or_else(CustomModelData::default, |d| CustomModelData {
                floats: &d.floats,
                flags: &d.flags,
                strings: &d.strings,
                colors: &d.colors,
            }),
        bundle_fullness: c.bundle_fullness,
        bundle_selected: c.bundle_item.is_some(),
        cast: false,
        selected: false,
        carried: false,
        shift: false,
        cooldown: 0.0,
        dimension: None,
        entity_type: None,
        needle: None,
    }
}

/// The same with what `world` and who has the stack say for it.
fn held_by<'a>(
    held: Held<'a>,
    stack: &Stack,
    context: ItemContext,
    world: &'a ItemWorld,
    owner: Option<&Owner>,
    needle: &'a dyn Fn(Needle) -> f32,
) -> Held<'a> {
    let local = owner.is_some_and(|o| o.local);
    // (In a hand by the arm; the player's own elsewhere by the very stack.)
    let cast = match context {
        ItemContext::ThirdPersonLeft
        | ItemContext::ThirdPersonRight
        | ItemContext::FirstPersonLeft
        | ItemContext::FirstPersonRight => {
            owner.and_then(|o| o.cast_left) == Some(context.is_left())
        }
        _ => local && world.is_cast(stack),
    };
    Held {
        cast,
        selected: local && world.is_selected(stack),
        carried: local && world.carried != 0 && stack.identity == world.carried,
        shift: world.shift,
        cooldown: if local { world.cooldown(stack) } else { 0.0 },
        dimension: Some(&world.dimension)
            .filter(|d| !d.is_empty())
            .map(|d| &**d),
        entity_type: owner.and_then(|o| o.living),
        needle: owner.map(|_| needle),
        ..held
    }
}

/// Reads the player's local wall-clock time from `ruthenium_platform::local_now`.
fn read_local_time() -> Option<LocalTime> {
    let dt = ruthenium_platform::local_now()?;
    Some(LocalTime {
        year: dt.year,
        month: dt.month,
        day: dt.day,
        weekday: dt.weekday,
        hour: dt.hour,
        minute: dt.minute,
        second: dt.second,
        utc_offset: dt.utc_offset,
    })
}

/// Where an item's model is from the hand that holds it (`ItemTransform.apply`): moved,
/// turned and scaled as the model says for the hand, a left hand's the other way round,
/// about the model's middle.
fn place_item(hand: Affine, transform: Option<ItemTransform>, left: bool) -> Affine {
    let Some(t) = transform else {
        return hand.translate([-0.5; 3]);
    };
    let way = if left { -1.0 } else { 1.0 };
    let degrees = std::f32::consts::PI / 180.0;
    hand.translate([way * t.translation[0], t.translation[1], t.translation[2]])
        .rotate_x(t.rotation[0] * degrees)
        .rotate_y(way * t.rotation[1] * degrees)
        .rotate_z(way * t.rotation[2] * degrees)
        .scale(t.scale)
        .translate([-0.5; 3])
}

/// The colour of a model's quads of one tint, for a stack: 0xRRGGBB.
fn tint_colour(tints: &[Tint], index: i32, c: &Components) -> u32 {
    match usize::try_from(index).ok().and_then(|i| tints.get(i)) {
        None => 0xFF_FFFF,
        Some(Tint::Constant(rgb) | Tint::Default(rgb)) => *rgb,
        Some(Tint::Dye(default)) => c.dyed_color.unwrap_or(*default),
        Some(Tint::Potion(default)) => c.potion_color.unwrap_or(*default),
        Some(Tint::Custom(i, default)) => {
            let own = c.custom_model_data.as_ref().and_then(|d| d.colors.get(*i));
            own.map_or(*default, |c| *c as u32 & 0xFF_FFFF)
        }
        Some(Tint::Firework(default)) => c.firework_color.unwrap_or(*default),
    }
}

/// Where the glint's picture is read for a part's texture coordinates, at a time
/// (`TextureTransform.setupGlintTexturing`): moved along, turned by a tenth of a quarter
/// turn, and scaled.
fn glint_rows(millis: u64, speed: f64, scale: f32) -> ([f32; 3], [f32; 3]) {
    let moved = (millis as f64 * speed * 8.0) as i64;
    let along = (moved % 110_000) as f32 / 110_000.0;
    let up = (moved % 30_000) as f32 / 30_000.0;
    let (sin, cos) = 0.174_532_92_f32.sin_cos();
    (
        [cos * scale, -sin * scale, -along],
        [sin * scale, cos * scale, up],
    )
}

/// The glint's rows for a picture that is one of many in an atlas, `within` being its
/// corners there (u0, v0, u1, v1): the game reads the glint by the atlas's coordinates,
/// so it lies as much larger over the picture as the atlas is, and begins where the
/// picture does.
fn glint_rows_within(
    (row_u, row_v): ([f32; 3], [f32; 3]),
    [u0, v0, u1, v1]: [f32; 4],
) -> ([f32; 3], [f32; 3]) {
    let within = |r: [f32; 3]| {
        [
            r[0] * (u1 - u0),
            r[1] * (v1 - v0),
            r[0] * u0 + r[1] * v0 + r[2],
        ]
    };
    (within(row_u), within(row_v))
}

/// What an invisible player is tinted with for those who see it.
const INVISIBLE: u32 = 0x26FF_FFFF;

/// What block entities are drawn from: the models, and the pictures by their path below
/// `textures/entity` without the suffix.
#[derive(Debug)]
pub struct BlockEntityAssets {
    pub models: ModelSet,
    pub textures: Vec<(String, SkyImage)>,
    /// Mob & mob-equipment pictures loaded on the pack thread, uploaded lazily to GPU only
    /// when a mob of that kind is actually gathered.
    pub mob_textures: Vec<(String, SkyImage)>,
    /// How the villagers' clothes cover each other's hats, by the picture's path as in
    /// `mob_textures` (from each picture's metadata).
    pub villager_hats: Vec<(String, VillagerHat)>,
    /// What signs and names are written in.
    pub font: Font,
    /// The `minecraft:alt` font (Standard Galactic: an enchanting table's words).
    pub alt_font: Font,
    pub lang: HashMap<String, String>,
    /// The picture of an entity's shadow (`textures/misc/shadow.png`).
    pub shadow: Option<SkyImage>,
    /// What worn things look like; their pictures are among `textures`, below the folders
    /// [`equipment`] names.
    pub equipment: EquipmentSet,
    /// The pictures of armour trims, by their path below `textures` without the suffix,
    /// each with the palette its colours are of (a path below `textures/palettes`).
    pub trims: Vec<(String, SkyImage, Option<String>)>,
    /// The palettes, by their path below `textures/palettes` without the suffix.
    pub palettes: Vec<(String, SkyImage)>,
    /// The glint over enchanted armour, and over enchanted items
    /// (`textures/misc/enchanted_glint_armor.png`, `enchanted_glint_item.png`).
    pub glint: [Option<SkyImage>; 2],
    /// Where the picture of a shield without patterns is in the atlas the game makes of
    /// the shields' pictures (u0, v0, u1, v1): the glint over a shield is read by it.
    pub gui_glint_shield: Option<[f32; 4]>,
    /// What held things are drawn from; without it they are not drawn.
    pub items: Option<ItemAssets>,
    /// The paintings atlas and its sprite UVs (`atlases/paintings.json`); without it
    /// paintings are not drawn.
    pub paintings: Option<PaintingAssets>,
    /// Shared resource stack for lazy on-demand mob texture decoding (avoiding ~7.5 MiB
    /// of eagerly decoded RGBA8 mob PNGs kept in RAM until first sight).
    pub resources: Option<Arc<ruthenium_assets::Resources>>,
}

/// The items' models, and the first level of the atlas their pictures are in.
#[derive(Debug)]
pub struct ItemAssets {
    pub models: ItemModels,
    pub atlas: SkyImage,
}

/// The paintings atlas and each sprite's UV rectangle `[u0, v0, u1, v1]` in it
/// (`TextureAtlasSprite`), keyed by sprite id (e.g. `"minecraft:kebab"`,
/// `"minecraft:back"`).
#[derive(Debug)]
pub struct PaintingAssets {
    pub atlas: SkyImage,
    pub sprites: HashMap<String, [f32; 4]>,
    pub missing: [f32; 4],
}

/// The folder of the patterns on shields below `textures/entity`: all its pictures are
/// wanted.
pub const SHIELD_DIR: &str = "shield";

/// The folder of the banners' patterns below `textures/entity`.
pub const BANNER_DIR: &str = "banner";

/// The pictures block entities need besides the banners' patterns (which are all those in
/// [`BANNER_DIR`]), by their path below `textures/entity`.
pub fn texture_paths() -> Vec<String> {
    let mut out = Vec::new();
    for chest in CHESTS {
        for christmas in [false, true] {
            let name = place::chest_texture(chest, christmas);
            // An ender chest has no halves.
            let halves: &[&str] = if chest == Chest::Ender {
                &[""]
            } else {
                &HALVES
            };
            for half in halves {
                let path = format!("chest/{name}{half}");
                if !out.contains(&path) {
                    out.push(path);
                }
            }
        }
    }
    out.push("shulker/shulker".to_owned());
    out.extend(DYES.map(|d| format!("shulker/shulker_{d}")));
    out.extend(SKULLS.map(|s| skull_texture(s).to_owned()));
    out.push(TRIDENT.to_owned());
    out.push(book::TEXTURE.to_owned());
    out.push(CONDUIT_TEXTURE.to_owned());
    out.extend(special_blocks::TEXTURES.map(str::to_owned));
    out.push(BELL_TEXTURE.to_owned());
    out.push(portal::STARS.to_owned());
    out.push(portal::SKY.to_owned());
    out.push(DECORATED_POT_BASE_TEXTURE.to_owned());
    out.push(DECORATED_POT_SIDE_TEXTURE.to_owned());
    out.extend(POTTERY_PATTERNS.map(|p| format!("decorated_pot/{p}_pottery_pattern")));
    out.extend(entities::TEXTURES.map(str::to_owned));
    out.extend(vehicles::texture_paths());
    for i in 0..DEFAULT_SKINS {
        let path = default_path(i);
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// The paintings' atlas of the packs, as the renderer builds it when a painting is first
/// gathered.
pub fn painting_atlas(
    resources: &ruthenium_assets::Resources,
    max_side: u32,
) -> Option<PaintingAssets> {
    let atlas = ruthenium_assets::atlas::build(
        resources,
        ruthenium_assets::atlas::atlas_def("paintings")?,
        &ruthenium_assets::atlas::AtlasOptions {
            mip_levels: 0,
            max_size: max_side,
            anisotropy_bit: 0,
        },
    )
    .ok()?;
    Some(PaintingAssets {
        sprites: atlas
            .sprites
            .iter()
            .map(|(id, s)| (id.to_string(), s.uv(atlas.width, atlas.height)))
            .collect(),
        missing: atlas.missing().uv(atlas.width, atlas.height),
        atlas: SkyImage {
            width: atlas.width,
            height: atlas.height,
            rgba: atlas.levels[0].to_rgba8(),
        },
    })
}

/// [`painting_atlas`] on a thread of its own: reading and decoding every painting takes
/// long enough to miss a frame, much longer with a fine pack. Dropped, what it was building
/// is thrown away.
#[derive(Debug, Default)]
struct PaintingsBuild(Option<Receiver<Option<PaintingAssets>>>);

impl PaintingsBuild {
    /// The atlas once it is built (`None`: the packs' can't be), which the first call
    /// begins.
    fn poll(
        &mut self,
        resources: &Arc<ruthenium_assets::Resources>,
        max_side: u32,
    ) -> Poll<Option<PaintingAssets>> {
        let building = self.0.get_or_insert_with(|| {
            let (done, building) = channel();
            let resources = Arc::clone(resources);
            // (If it can't start or panics, `done` is dropped without an atlas.)
            let _ = std::thread::Builder::new()
                .name("paintings".into())
                .spawn(move || done.send(painting_atlas(&resources, max_side)));
            building
        });
        let built = match building.try_recv() {
            Err(TryRecvError::Empty) => return Poll::Pending,
            built => built.ok().flatten(),
        };
        self.0 = None;
        Poll::Ready(built)
    }
}

/// The picture at `path` (below `textures/entity`, without the suffix; `../` is
/// `textures`) as the packs have it, the highest one's first. How every picture that isn't eager is read, on first sight.
pub fn entity_picture(
    resources: &ruthenium_assets::Resources,
    path: &str,
    max_side: u32,
) -> Option<SkyImage> {
    let file = match path.strip_prefix("../") {
        Some(path) => format!("textures/{path}.png"),
        None => format!("{}.png", equipment::under("textures/entity", path)),
    };
    let id = ruthenium_assets::Id::parse(&file)?;
    let img = resources.get(&id)?.image(max_side).ok()?;
    Some(SkyImage {
        width: img.width,
        height: img.height,
        rgba: img.to_rgba8(),
    })
}

/// Minimal core entity textures uploaded eagerly on world join (chests, shulkers, skulls,
/// default skins, and banner cloth/base); banner/shield patterns, equipment layers,
/// pottery patterns, vehicles, and special entity textures load lazily on first sight.
pub fn eager_texture_paths() -> Vec<String> {
    let mut out = Vec::new();
    for chest in CHESTS {
        for christmas in [false, true] {
            let name = place::chest_texture(chest, christmas);
            let halves: &[&str] = if chest == Chest::Ender {
                &[""]
            } else {
                &HALVES
            };
            for half in halves {
                let path = format!("chest/{name}{half}");
                if !out.contains(&path) {
                    out.push(path);
                }
            }
        }
    }
    out.push("shulker/shulker".to_owned());
    out.extend(DYES.map(|d| format!("shulker/shulker_{d}")));
    out.extend(SKULLS.map(|s| skull_texture(s).to_owned()));
    out.push("banner/banner_base".to_owned());
    out.push("banner/base".to_owned());
    for i in 0..DEFAULT_SKINS {
        let path = default_path(i);
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

const CHESTS: [Chest; 7] = [
    Chest::Normal,
    Chest::Trapped,
    Chest::Ender,
    Chest::Copper(0),
    Chest::Copper(1),
    Chest::Copper(2),
    Chest::Copper(3),
];

#[inline]
fn chest_index(chest: Chest) -> usize {
    match chest {
        Chest::Normal => 0,
        Chest::Trapped => 1,
        Chest::Ender => 2,
        Chest::Copper(w) => 3 + usize::from(w.min(3)),
    }
}

const HALVES: [&str; 3] = ["", "_left", "_right"];

#[inline]
fn half_index(half: &str) -> usize {
    match half {
        "" => 0,
        "_left" => 1,
        "_right" => 2,
        _ => 0,
    }
}
const SKULLS: [Skull; 7] = [
    Skull::Skeleton,
    Skull::WitherSkeleton,
    Skull::Player,
    Skull::Zombie,
    Skull::Creeper,
    Skull::Piglin,
    Skull::Dragon,
];

fn skull_texture(skull: Skull) -> &'static str {
    match skull {
        Skull::Skeleton => "skeleton/skeleton",
        Skull::WitherSkeleton => "skeleton/wither_skeleton",
        Skull::Player => "player/slim/steve",
        Skull::Zombie => "zombie/zombie",
        Skull::Creeper => "creeper/creeper",
        Skull::Piglin => "piglin/piglin",
        Skull::Dragon => "enderdragon/dragon",
    }
}

/// The models of the game's own an item's special model draws, posed as it poses them;
/// none for one not drawn yet.
fn special_parts(special: Special) -> [Option<(Model, Pose)>; 2] {
    let one = |model, pose| [Some((model, pose)), None];
    match special {
        Special::Shield => one(Model::Shield, Pose::Rest),
        Special::Trident => one(Model::Trident, Pose::Rest),
        Special::Chest { half, openness, .. } => {
            let model = match half {
                ChestHalf::Single => Model::Chest,
                ChestHalf::Left => Model::ChestLeft,
                ChestHalf::Right => Model::ChestRight,
            };
            // `ChestModel.setupAnim` turns the lid by the openness as it is, where a
            // chest in the world eases it first (`ChestRenderer.submit`), as
            // [`Pose::Chest`] does: so it is given what eases to it.
            let pose = if openness == 0.0 {
                Pose::Rest
            } else {
                Pose::Chest(1.0 - (1.0 - openness).cbrt())
            };
            one(model, pose)
        }
        Special::ShulkerBox { openness, .. } => one(Model::Shulker, Pose::Shulker(openness)),
        Special::Banner { wall: false, .. } => [
            Some((Model::StandingBanner, Pose::Rest)),
            Some((Model::StandingFlag, Pose::Flag(0.0))),
        ],
        Special::Banner { wall: true, .. } => [
            Some((Model::WallBanner, Pose::Rest)),
            Some((Model::WallFlag, Pose::Flag(0.0))),
        ],
        Special::Head {
            kind, animation, ..
        } => one(Model::Skull(skull_of(kind)), Pose::Skull(animation)),
        Special::PlayerHead => one(Model::Skull(Skull::Player), Pose::Skull(0.0)),
        Special::EndCube { .. } => one(Model::EndCube, Pose::Rest),
        Special::Conduit
        | Special::DecoratedPot
        | Special::CopperGolemStatue { .. }
        | Special::Bell
        | Special::Book { .. }
        | Special::Other => [None, None],
    }
}

/// The model layer name for a copper golem statue pose (`CopperGolemStatueSpecialRenderer`).
fn copper_golem_statue_layer(pose: CopperGolemPose) -> &'static str {
    match pose {
        CopperGolemPose::Standing => "minecraft:copper_golem#main",
        CopperGolemPose::Sitting => "minecraft:copper_golem_sitting#main",
        CopperGolemPose::Running => "minecraft:copper_golem_running#main",
        CopperGolemPose::Star => "minecraft:copper_golem_star#main",
    }
}

/// `CopperGolemStatueModel.setupAnim`: zeroes the root's y offset and rotates it by PI about z.
fn copper_golem_statue_pose(name: &str, m: &mut Moved) -> bool {
    if name.is_empty() {
        m.position[1] = 0.0;
        m.rotation[2] = std::f32::consts::PI;
    }
    true
}

/// Draws every posed model part of a special item model into `out` (used for ground
/// bounding boxes and tumbling outlines as well as unit tests).
pub(super) fn draw_special_parts(models: &ModelSet, special: Special, out: &mut Vec<PartDraw>) {
    match special {
        Special::Conduit => {
            models.draw_layer(CONDUIT_LAYER, out, |_, _| true);
        }
        Special::DecoratedPot => {
            models.draw_layer(DECORATED_POT_BASE_LAYER, out, |_, _| true);
            models.draw_layer(DECORATED_POT_SIDES_LAYER, out, |_, _| true);
        }
        Special::CopperGolemStatue { pose, .. } => {
            models.draw_layer(
                copper_golem_statue_layer(pose),
                out,
                copper_golem_statue_pose,
            );
        }
        Special::Bell => {
            models.draw_layer(BELL_LAYER, out, |_, _| true);
        }
        Special::Book {
            open_angle,
            page1,
            page2,
        } => {
            let state = BookState {
                openness: open_angle * BOOK_DEGREES,
                page_flip1: page1,
                page_flip2: page2,
            };
            models.draw_layer(book::LAYER, out, |name, m| state.pose(name, m));
        }
        other => {
            for (model, pose) in special_parts(other).into_iter().flatten() {
                models.draw(model, pose, out);
            }
        }
    }
}

/// Maps a vanilla pottery sherd item id to its pattern name (`DecoratedPotPatterns.java`).
fn sherd_pattern(item_id: i32) -> Option<&'static str> {
    let item = u32::try_from(item_id)
        .ok()
        .and_then(ItemRegistry::from_id)?;
    let idx = match item {
        ItemRegistry::AnglerPotterySherd => 0,
        ItemRegistry::ArcherPotterySherd => 1,
        ItemRegistry::ArmsUpPotterySherd => 2,
        ItemRegistry::BladePotterySherd => 3,
        ItemRegistry::BrewerPotterySherd => 4,
        ItemRegistry::BurnPotterySherd => 5,
        ItemRegistry::DangerPotterySherd => 6,
        ItemRegistry::ExplorerPotterySherd => 7,
        ItemRegistry::FlowPotterySherd => 8,
        ItemRegistry::FriendPotterySherd => 9,
        ItemRegistry::GusterPotterySherd => 10,
        ItemRegistry::HeartPotterySherd => 11,
        ItemRegistry::HeartbreakPotterySherd => 12,
        ItemRegistry::HowlPotterySherd => 13,
        ItemRegistry::MinerPotterySherd => 14,
        ItemRegistry::MournerPotterySherd => 15,
        ItemRegistry::PlentyPotterySherd => 16,
        ItemRegistry::PrizePotterySherd => 17,
        ItemRegistry::ScrapePotterySherd => 18,
        ItemRegistry::SheafPotterySherd => 19,
        ItemRegistry::ShelterPotterySherd => 20,
        ItemRegistry::SkullPotterySherd => 21,
        ItemRegistry::SnortPotterySherd => 22,
        _ => return None,
    };
    Some(POTTERY_PATTERNS[idx])
}

/// Resolves the pottery pattern of one side's item template (`DecoratedPotRenderer.getSideSprite`):
/// checks an explicit `provides_pottery_pattern` patch first, else the item's default sherd.
fn side_pattern(side: &ItemStack) -> Option<&'static str> {
    let pat_kind = DataComponentType::ProvidesPotteryPattern.id() as i32;
    if side.patch.removed.contains(&pat_kind) {
        return None;
    }
    if let Some((_, Component::Other { data, .. })) =
        side.patch.added.iter().find(|(k, _)| *k == pat_kind)
    {
        let mut r = Reader::new(data);
        let idx = usize::try_from(r.varint().ok()?).ok()?;
        return POTTERY_PATTERNS.get(idx).copied();
    }
    sherd_pattern(side.item)
}

/// Decodes `minecraft:pot_decorations` from `stack`'s component patch into `[back, left,
/// right, front]` pattern names (`None` = blank side).
fn pot_decorations(stack: &Stack) -> [Option<&'static str>; 4] {
    let pot_kind = DataComponentType::PotDecorations.id() as i32;
    let Some((_, Component::Other { data, .. })) =
        stack.patch.added.iter().find(|(k, _)| *k == pot_kind)
    else {
        return [None; 4];
    };
    let mut r = Reader::new(data);
    let mut out = [None; 4];
    for slot in &mut out {
        let Ok(present) = r.bool() else {
            return [None; 4];
        };
        if present {
            let Ok(template) = ItemStack::read_template(&mut r) else {
                return [None; 4];
            };
            *slot = side_pattern(&template);
        }
    }
    out
}

/// Adds decoded special-model textures from [`ItemModels`] into the lazy upload map
/// unless a texture with the same key is already uploaded or queued.
fn merge_special_textures(
    waiting: &mut HashMap<String, SkyImage>,
    uploaded: &FastMap<String, TextureId>,
    special: Vec<(String, ruthenium_assets::Image)>,
) {
    for (path, img) in special {
        if !uploaded.contains_key(&path) && !waiting.contains_key(&path) {
            waiting.insert(
                path,
                SkyImage {
                    width: img.width,
                    height: img.height,
                    rgba: img.to_rgba8(),
                },
            );
        }
    }
}

/// The skull model of a kind of head.
fn skull_of(kind: HeadKind) -> Skull {
    match kind {
        HeadKind::Skeleton => Skull::Skeleton,
        HeadKind::WitherSkeleton => Skull::WitherSkeleton,
        HeadKind::Player => Skull::Player,
        HeadKind::Zombie => Skull::Zombie,
        HeadKind::Creeper => Skull::Creeper,
        HeadKind::Piglin => Skull::Piglin,
        HeadKind::Dragon => Skull::Dragon,
    }
}

/// The layer a skin is drawn in.
fn skin_layer(look: &Look) -> u8 {
    if look.blended { SKIN_SORTED } else { SKIN }
}

/// Whether a model of this kind is drawn nearer than it is: a plain skull. (A head with a
/// skin of its own is where it is.)
fn is_nearer(kind: Kind, layer: u8) -> bool {
    matches!(kind, Kind::Skull { .. }) && layer == CUTOUT_FACES
}

/// Per-batch metadata collected while writing `MODEL_PART` records into `FrameData`.
struct BatchRun {
    start: usize,
    count: usize,
    layer: u8,
    place: u32,
    source: u32,
    first_quad: u32,
    quads: u32,
    first_tex: u32,
    same_tex: bool,
    has_special: bool,
    glint_tex: Option<u32>,
    mixed_glint: bool,
    /// True when this run reads 16-byte `PlayerPlanPart` records from `CachedPlanBuf` (`PLAN_SSBO`).
    is_plan: bool,
    /// Uniform `GLINT` record word offset in `FrameData` for `PLAN_SSBO` glinted runs (`0` if unglinted).
    glint_record: u32,
}

#[inline]
fn batch_place(batch: BatchKey) -> u32 {
    ((batch.0 >> 32) & 0xFF_FFFF) as u32
}

/// Groups compatible [`BatchRun`]s within each `(layer, place)` (strictly preserving layer order,
/// `ARMOUR` `layer_n`, `PATTERN` `pat_place`, `SKIN` inner→outer, and `SKIN_SORTED` back-to-front
/// order) and coalesces multi-texture runs into `*Mixed*` MDI draws:
/// - On discrete GPUs (`!split_textures`), all differing textures in a group merge into 1 MDI draw.
/// - On integrated GPUs (`split_textures`), tiny (`<= 4` instances) texture buckets merge into 1
///   `*Mixed*` MDI draw while high-coverage textures stay uniform (`Model*Plain`) to avoid
///   `nonuniformEXT` waterfalls.
///
/// With `!mix` (the fixed texture table, where a `*Mixed*` draw is drawn instance by instance)
/// the runs are only ordered: none that has one texture is made part of a mixed draw.
fn coalesce_batch_runs(runs: &mut [BatchRun], split_textures: bool, mix: bool) {
    if runs.len() <= 1 {
        return;
    }
    runs.sort_by_key(|r| {
        if r.layer >= SKIN_SORTED {
            return (r.layer, 0u32, false, 0u8, false, None, false, 0u32, 0u32);
        }
        let vbuf_bucket = u8::from(r.source != 0);
        let tex_key = if split_textures && r.same_tex {
            r.first_tex
        } else {
            0
        };
        (
            r.layer,
            r.place,
            r.is_plan,
            vbuf_bucket,
            r.has_special,
            r.glint_tex,
            r.mixed_glint,
            r.glint_record,
            tex_key,
        )
    });
    let group_key = |r: &BatchRun| {
        (
            r.layer,
            r.place,
            r.is_plan,
            u8::from(r.source != 0),
            r.has_special,
            r.glint_tex,
            r.mixed_glint,
            r.glint_record,
        )
    };
    let can_mix = |r: &BatchRun| -> bool {
        if r.has_special || r.layer >= SKIN_SORTED {
            return false;
        }
        match r.layer {
            SOLID | CUTOUT | ARMOUR => !r.mixed_glint,
            CUTOUT_FACES | PATTERN | SKIN => r.glint_tex.is_none(),
            _ => false,
        }
    };
    let mut start = 0usize;
    while start < runs.len() {
        let key = group_key(&runs[start]);
        let mut end = start + 1;
        while end < runs.len() && group_key(&runs[end]) == key {
            end += 1;
        }
        if end - start >= 2 && mix && can_mix(&runs[start]) {
            let slice = &mut runs[start..end];
            if !split_textures {
                let first_tex = slice[0].first_tex;
                let all_same = slice.iter().all(|r| r.same_tex && r.first_tex == first_tex);
                if !all_same {
                    for r in slice {
                        r.same_tex = false;
                    }
                }
            } else {
                // Count how many runs are already mixed or belong to tiny (<= 4 instance) texture
                // buckets; only coalesce when at least 2 distinct runs merge into fewer draws.
                const TINY_TEX_LIMIT: usize = 4;
                let mut mixable_runs = 0usize;
                let mut i = 0usize;
                while i < slice.len() {
                    if !slice[i].same_tex {
                        mixable_runs += 1;
                        i += 1;
                        continue;
                    }
                    let tex = slice[i].first_tex;
                    let mut j = i + 1;
                    let mut total = slice[i].count;
                    while j < slice.len() && slice[j].same_tex && slice[j].first_tex == tex {
                        total += slice[j].count;
                        j += 1;
                    }
                    if total <= TINY_TEX_LIMIT {
                        mixable_runs += 1;
                    }
                    i = j;
                }
                if mixable_runs >= 2 {
                    let mut i = 0usize;
                    while i < slice.len() {
                        if !slice[i].same_tex {
                            i += 1;
                            continue;
                        }
                        let tex = slice[i].first_tex;
                        let mut j = i + 1;
                        let mut total = slice[i].count;
                        while j < slice.len() && slice[j].same_tex && slice[j].first_tex == tex {
                            total += slice[j].count;
                            j += 1;
                        }
                        if total <= TINY_TEX_LIMIT {
                            for r in &mut slice[i..j] {
                                r.same_tex = false;
                            }
                        }
                        i = j;
                    }
                    // Partition big uniform runs (`same_tex == true`) before coalesced mixed runs
                    // (`same_tex == false`) so all mixed runs merge into 1 single MDI draw.
                    slice.sort_by_key(|r| !r.same_tex);
                }
            }
        }
        start = end;
    }
}

/// Maximum distinct uniform-texture buckets per opaque/cutout layer on integrated GPUs
/// before remaining textures collapse into a single `MIXED_TEX` bucket.
const MAX_UNIFORM_TEX_PER_LAYER: u32 = 48;

type BatchKey = (u64, u64);

#[inline]
fn batch_layer(batch: BatchKey) -> u8 {
    (batch.0 >> 56) as u8
}

#[inline]
fn batch_source(batch: BatchKey) -> u32 {
    (batch.1 >> 32) as u32
}

#[inline]
fn batch_first_quad(batch: BatchKey) -> u32 {
    batch.1 as u32
}

/// Per-batch summary accumulated during [`draw_order`] pass 1 so [`BlockEntityRenderer::draw_models_in`]
/// never has to re-inspect individual instances for pipeline selection.
#[derive(Clone, Copy)]
struct BatchMeta {
    first_tex: u32,
    tex_diff: u32,
    special_bits: u32,
    glint_mask: u8,
    quads: u32,
}

/// What [`draw_order`] works with, kept for its room.
struct DrawOrder {
    /// Open-addressed flat table mapping `BatchKey` -> batch number (`u32::MAX` = empty).
    /// Power-of-two capacity kept small enough to sit in L1 cache; only `touched` slots are
    /// cleared between calls.
    table: Vec<(BatchKey, u32)>,
    /// Slot indices populated in `table` during the current call.
    touched: Vec<u32>,
    /// Each batch met with its number, sorted once into draw order.
    batches: Vec<(BatchKey, u32)>,
    /// By batch number: part count during pass 1, then running write cursor during scatter.
    next: Vec<u32>,
    /// By batch number: per-batch texture/special/glint summary accumulated in pass 1.
    meta: Vec<BatchMeta>,
    /// The number of each part's batch.
    of: Vec<u32>,
    /// Sorted batches as `(batch_key, start, count, meta)` — ready for `draw_models_in`.
    runs: Vec<(BatchKey, u32, u32, BatchMeta)>,
    /// Per-layer bitset for `tex < 1024` when `split_textures` is enabled; only touched layers are cleared.
    tex_seen: [[u64; 16]; 6],
}

impl Default for DrawOrder {
    fn default() -> Self {
        Self {
            table: vec![((0, 0), u32::MAX); 512],
            touched: Vec::new(),
            batches: Vec::new(),
            next: Vec::new(),
            meta: Vec::new(),
            of: Vec::new(),
            runs: Vec::new(),
            tex_seen: [[0u64; 16]; 6],
        }
    }
}

#[inline]
fn batch_slot(k: BatchKey, mask: usize) -> usize {
    let h = (k.0 ^ k.1.rotate_left(29)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    ((h ^ (h >> 32)) as usize) & mask
}

impl DrawOrder {
    #[inline]
    fn get_or_insert(&mut self, batch: BatchKey, first_tex: u32, quads: u32) -> u32 {
        let mask = self.table.len() - 1;
        let mut idx = batch_slot(batch, mask);
        loop {
            let entry = self.table[idx];
            if entry.1 == u32::MAX {
                let n = self.next.len() as u32;
                self.table[idx] = (batch, n);
                self.touched.push(idx as u32);
                self.batches.push((batch, n));
                self.next.push(0);
                self.meta.push(BatchMeta {
                    first_tex,
                    tex_diff: 0,
                    special_bits: 0,
                    glint_mask: 0,
                    quads,
                });
                if self.batches.len() * 2 >= self.table.len() {
                    self.grow();
                }
                return n;
            }
            if entry.0 == batch {
                return entry.1;
            }
            idx = (idx + 1) & mask;
        }
    }

    /// Gives each of the `total` parts [`draw_order`] was given its place in the order
    /// drawn: `drawn[place]` is the part's index. It uses up the cursors `draw_order` left
    /// in `next`, so it is good for one pass. Every place is written through the list's own
    /// bounds: a second pass, or cursors left by another list of parts, stops here with a
    /// panic and writes nothing past the end.
    fn scatter(&mut self, total: usize, drawn: &mut Vec<u32>) {
        assert_eq!(self.of.len(), total, "the order is another list's");
        drawn.clear();
        drawn.resize(total, 0);
        for (n, &batch_num) in self.of.iter().enumerate() {
            let c = &mut self.next[batch_num as usize];
            let at = *c as usize;
            *c += 1;
            drawn[at] = n as u32;
        }
    }

    #[cold]
    fn grow(&mut self) {
        let new_len = self.table.len() * 2;
        self.table.clear();
        self.table.resize(new_len, ((0, 0), u32::MAX));
        self.touched.clear();
        let mask = new_len - 1;
        for &(batch, n) in &self.batches {
            let mut idx = batch_slot(batch, mask);
            while self.table[idx].1 != u32::MAX {
                idx = (idx + 1) & mask;
            }
            self.table[idx] = (batch, n);
            self.touched.push(idx as u32);
        }
    }
}

/// Groups `instances` into sorted draw batches in `work.runs`, leaving per-instance batch
/// numbers in `work.of` and each batch's destination start cursor in `work.next` so callers
/// can scatter-pack records in a single sequential pass over `instances`. Returns a bitmask
/// of [`GLINTS`].
fn draw_order(instances: &[Instance], work: &mut DrawOrder, split_textures: bool) -> u8 {
    const LIGHT_FLASH: u32 = 1 << 16;
    for &slot in &work.touched {
        work.table[slot as usize].1 = u32::MAX;
    }
    work.touched.clear();
    work.batches.clear();
    work.next.clear();
    work.meta.clear();
    work.of.clear();
    work.runs.clear();
    if instances.is_empty() {
        return 0;
    }
    work.of.reserve(instances.len());
    let mut used_glints = 0u8;
    let mut tex_counts = [0u32; 6];
    let mut last_batch: BatchKey = (u64::MAX, u64::MAX);
    let mut last_number = 0u32;
    for i in instances {
        let glint_rec = i.glint.record();
        let glint_bit = if let Some(g) = glint_rec {
            let b = 1u8 << g;
            used_glints |= b;
            b
        } else {
            0
        };
        let layer = i.batch.0;
        // `PATTERN` keeps `batch.1 = pat_place` (`0, 1, 2...`) without per-texture splitting so
        // banners merge into ~2-6 `ModelPatternMixedPlain` (`DISCARD_ZERO`) draws instead of 35+.
        let group_layer = matches!(layer, SOLID | CUTOUT | CUTOUT_FACES | ARMOUR | SKIN);
        let glint_bucket = if group_layer {
            glint_rec.map_or(0u64, |r| r as u64 + 1)
        } else {
            0
        };
        let tex = i.texture.index();
        let tex_group = if split_textures && group_layer {
            let l = usize::from(layer);
            if tex < 1024 {
                let word = (tex >> 6) as usize;
                let bit = 1u64 << (tex & 63);
                if (work.tex_seen[l][word] & bit) != 0 {
                    u64::from(tex)
                } else if tex_counts[l] < MAX_UNIFORM_TEX_PER_LAYER {
                    work.tex_seen[l][word] |= bit;
                    tex_counts[l] += 1;
                    u64::from(tex)
                } else {
                    0xFF_FFFF
                }
            } else {
                0xFF_FFFF
            }
        } else {
            0
        };
        let batch: BatchKey = (
            (u64::from(layer) << 56)
                | (u64::from(i.batch.1 & 0xFF_FFFF) << 32)
                | (glint_bucket << 24)
                | (tex_group & 0xFF_FFFF),
            (u64::from(i.source) << 32) | u64::from(i.batch.2),
        );
        let number = if batch == last_batch {
            last_number
        } else {
            let n = work.get_or_insert(batch, tex, i.quads);
            last_batch = batch;
            last_number = n;
            n
        };
        let n_idx = number as usize;
        work.next[n_idx] += 1;
        let m = &mut work.meta[n_idx];
        m.tex_diff |= tex ^ m.first_tex;
        m.special_bits |=
            u32::from(i.hurt) | (i.light & LIGHT_FLASH) | (i.glint.0 & Glint::SCROLL_TAG);
        m.glint_mask |= glint_bit;
        work.of.push(number);
    }
    if split_textures {
        for (l, &count) in tex_counts.iter().enumerate() {
            if count != 0 {
                work.tex_seen[l] = [0u64; 16];
            }
        }
    }
    work.batches.sort_unstable();
    work.runs.reserve(work.batches.len());
    let mut first = 0u32;
    for &(batch, number) in work.batches.iter() {
        let n_idx = number as usize;
        let parts = std::mem::replace(&mut work.next[n_idx], first);
        work.runs.push((batch, first, parts, work.meta[n_idx]));
        first += parts;
    }
    used_glints
}

/// The patterns kept for the banner at `pos`, brought up to date: `tag` (its data as
/// its chunk holds it now) is asked for only when `stamp`, that of the chunk's block
/// entities, is not the one they were kept with, and `read` only when the data is then
/// another.
fn kept_patterns(
    kept: &mut FastMap<[i32; 3], Patterns>,
    pos: [i32; 3],
    stamp: (u64, u64),
    tag: impl FnOnce() -> Option<Arc<nbt::Tag>>,
    read: impl FnOnce(&nbt::Tag) -> Vec<(TextureId, u32)>,
) -> &[(TextureId, u32)] {
    if kept.get(&pos).is_none_or(|p| p.stamp != stamp) {
        let tag = tag();
        let same = |p: &Patterns| match (&p.tag, &tag) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        match kept.get_mut(&pos) {
            Some(p) if same(p) => p.stamp = stamp,
            _ => {
                if kept.len() >= KEPT_PATTERNS {
                    kept.clear();
                }
                let layers = tag.as_deref().map(read).unwrap_or_default();
                kept.insert(pos, Patterns { stamp, tag, layers });
            }
        }
    }
    kept.get(&pos).map_or(&[], |p| &p.layers)
}

/// Gives what is drawn from back to front its place among the others, each one's second
/// layer over its first.
fn order(sorted: &mut [(f32, std::ops::Range<usize>)], instances: &mut [Instance]) {
    sorted.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (n, (_, range)) in sorted.iter().enumerate() {
        for i in &mut instances[range.clone()] {
            i.batch.1 += n as u32 * 2;
        }
    }
}

/// An item a module draws, shown faintly (the HUD editor's modules that do not show):
/// its parts drawn through, their colour's alpha times `opacity`. What is cut out
/// is blended as an item's translucent parts are.
fn extra_items_fade(instances: &mut [Instance], opacity: f32) {
    for i in instances {
        i.batch.0 = match i.batch.0 {
            SOLID | CUTOUT => ITEM_SORTED,
            CUTOUT_FACES | ARMOUR | SKIN => SKIN_SORTED,
            layer => layer,
        };
        let alpha = ((i.colour >> 24) as f32 * opacity.clamp(0.0, 1.0)).round() as u32;
        i.colour = alpha << 24 | i.colour & 0x00FF_FFFF;
    }
}

/// The models' vertices, four per quad.
fn vertices(models: &ModelSet) -> Vec<u8> {
    let mut out = Vec::with_capacity(models.quads().len() * 4 * VERTEX_BYTES);
    for face in models.quads() {
        let normal = face.normal.map(|c| (c * 127.0).round() as i8 as u8);
        for [x, y, z, u, v] in face.corners {
            for c in [x / 16.0, y / 16.0, z / 16.0, u, v] {
                out.extend_from_slice(&c.to_le_bytes());
            }
            out.extend_from_slice(&normal);
            out.push(0);
        }
    }
    out
}

/// Whether it is 24 to 26 December, by the world's clock: chests wear their Christmas
/// pictures then. (The game goes by the machine's time zone.)
fn is_christmas(now: SystemTime) -> bool {
    let days = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| (d.as_secs() / 86_400) as i64);
    // Days since 1 March of a year 0, in which the leap day is the year's last.
    let day_of_era = (days + 719_468).rem_euclid(146_097);
    let year = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year + year / 4 - year / 100);
    // 24 December is 298 days after 1 March.
    (298..=300).contains(&day_of_year)
}

/// What the last frame drew.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BlockEntityStats {
    /// Sections with block entities, and block entities drawn.
    pub sections: u32,
    pub drawn: u32,
    /// Their parts, and the draws that drew them.
    pub parts: u32,
    pub draws: u32,
    /// Players and mannequins drawn.
    pub players: u32,
    /// Capes drawn bent (the Capes module), and the widest bend among them from collar
    /// to hem, in degrees.
    pub flexible_capes: u32,
    pub cape_curve_degrees: u32,
    /// Other entities drawn.
    pub entities: u32,
    /// Parts of the player's own hands and of what they hold.
    pub hand_parts: u32,
    /// Parts of the items a GUI shows.
    pub gui_parts: u32,
    /// Sides of signs drawn, and their glyphs.
    pub texts: u32,
    pub glyphs: u32,
    /// Lines over heads drawn, and the pieces of shadows.
    pub names: u32,
    pub shadows: u32,
    /// Parts and glyphs there was no room for, in all frames.
    pub overflowed: u64,
}

/// A GUI layer's items, as [`BlockEntityRenderer::take_gui_items`] took them.
#[derive(Default)]
pub(crate) struct GuiItems([Vec<Instance>; 2]);

impl GuiItems {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0[0].is_empty() && self.0[1].is_empty()
    }
}

/// Outcome of probing a single hotbar stack for off-screen atlas caching.
pub(crate) enum AtlasItemResult {
    /// Model or texture still streaming, or empty stack: draw live and retry next frame.
    Pending,
    /// Uses translucency, glint, or animated block sprite, or shows nothing: draw live and
    /// keep uncached while unchanged.
    Uncacheable,
    /// Static opaque/cutout 3D model ready to bake into the persistent hotbar slot atlas.
    Static(GuiItems),
}

impl std::fmt::Debug for GuiItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GuiItems({} + {})", self.0[0].len(), self.0[1].len())
    }
}

/// A player preview gathered for an inventory screen.
#[derive(Default)]
pub(crate) struct GuiPlayer {
    instances: Vec<Instance>,
    /// The flames on it.
    flames: Vec<LitQuad>,
    /// Its see-through parts' ranges, back to front by their depth in the GUI.
    sorted: Vec<(f32, std::ops::Range<usize>)>,
    /// Scissor rectangle `[x0, y0, x1, y1]` in physical pixels.
    scissor: [i32; 4],
}

impl GuiPlayer {
    pub(crate) fn is_empty(&self) -> bool {
        self.instances.is_empty() && self.flames.is_empty()
    }
}

/// A loom's banner result gathered for its screen (`GuiBannerResultRenderer`).
#[derive(Default)]
pub(crate) struct GuiBanner {
    instances: Vec<Instance>,
    /// Its box `[x0, y0, x1, y1]` in physical pixels: the picture-in-picture's texture.
    scissor: [i32; 4],
}

impl GuiBanner {
    pub(crate) fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

impl std::fmt::Debug for GuiBanner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "GuiBanner({}, scissor={:?})",
            self.instances.len(),
            self.scissor
        )
    }
}

/// Where the loom's banner is drawn from (`PictureInPictureRenderer.prepare` and
/// `GuiBannerResultRenderer.renderToTexture`), its box `rect` in GUI units of
/// `gui_scale` pixels: the middle of the box's bottom, sixteen units a block
/// (`GuiBannerResultRenderState.scale`) with the depth turned towards the eye, then a
/// quarter of a block down. The game draws into a texture as large as the box and lays
/// that over the screen: the same pixels.
pub(crate) fn gui_banner_transform(rect: [i32; 4], gui_scale: f32) -> Affine {
    let width = (rect[2] - rect[0]) as f32 * gui_scale;
    let height = (rect[3] - rect[1]) as f32 * gui_scale;
    let s = gui_scale * 16.0;
    Affine::IDENTITY
        .translate([
            rect[0] as f32 * gui_scale + width / 2.0,
            rect[1] as f32 * gui_scale + height,
            0.0,
        ])
        .scale([s, s, -s])
        .translate([0.0, 0.25, 0.0])
}

/// The layers of a loom's banner of colour `dye` with `patterns` (asset id and dye), from
/// the pictures `picture` finds by path (`BannerRenderer.submitPatterns`): the cloth,
/// the ground in the banner's colour, then each pattern in its dye's, sixteen at most;
/// none without the cloth's picture.
fn gui_banner_layers<T>(
    dye: u8,
    patterns: &[(Arc<str>, u8)],
    picture: impl Fn(&str) -> Option<T>,
) -> Vec<(u8, T, u32)> {
    let dyed = |dye: u8| record_colour(DYE_COLOURS[usize::from(dye.min(15))]);
    let Some(cloth) = picture("banner/banner_base") else {
        return Vec::new();
    };
    let mut layers = vec![(SOLID, cloth, WHITE)];
    if let Some(ground) = picture("banner/base") {
        layers.push((PATTERN, ground, dyed(dye)));
    }
    for (asset, colour) in patterns.iter().take(MAX_PATTERNS) {
        if let Some(pattern) = picture(&pattern_texture(asset)) {
            layers.push((PATTERN, pattern, dyed(*colour)));
        }
    }
    layers
}

#[cfg(test)]
mod gui_banner_tests {
    use super::*;

    #[test]
    fn a_looms_banner_is_its_cloth_its_ground_then_its_patterns() {
        let pictures = [
            "banner/banner_base",
            "banner/base",
            "banner/creeper",
            "custom:banner/flag",
        ];
        let picture = |path: &str| pictures.iter().position(|p| *p == path);
        let patterns: Vec<(Arc<str>, u8)> = vec![
            ("minecraft:creeper".into(), 14),
            ("minecraft:missing".into(), 3),
            ("custom:flag".into(), 15),
        ];
        // A red banner (14): the cloth white, the ground red, then each pattern found in
        // its own dye, in order.
        let dyed = |d: usize| record_colour(DYE_COLOURS[d]);
        assert_eq!(
            gui_banner_layers(14, &patterns, picture),
            [
                (SOLID, 0, WHITE),
                (PATTERN, 1, dyed(14)),
                (PATTERN, 2, dyed(14)),
                (PATTERN, 3, dyed(15)),
            ]
        );
        // Sixteen patterns at most.
        let many = vec![("minecraft:creeper".into(), 0); 20];
        assert_eq!(gui_banner_layers(0, &many, picture).len(), 2 + 16);
        // No cloth, no banner.
        assert!(gui_banner_layers(0, &patterns, |_: &str| None::<usize>).is_empty());
    }

    fn close(a: &Affine, b: &[f32; 12], within: f32) -> bool {
        (0..12).all(|i| (a.0[i / 4][i % 4] - b[i]).abs() <= within)
    }

    #[test]
    fn a_looms_banner_is_placed_as_the_games() {
        for (scale, pose, flag) in &loom_golden::LOOM_RESULT {
            let ours = gui_banner_transform([0, 0, 20, 40], *scale as f32);
            assert!(close(&ours, pose, 1e-4), "{scale}: {ours:?}");
            // The flag's part as the model set places it: `PartPose.offset(0, -44, 0)`,
            // turned as `BannerFlagModel.setupAnim(0)` turns it (`Pose::Flag(0.0)`).
            let x_rot = (-0.0125 + 0.01) * std::f32::consts::PI;
            let part = Affine::IDENTITY
                .translate([0.0, -44.0 / 16.0, 0.0])
                .rotate_x(x_rot);
            let ours = ours.then_inner(part);
            assert!(close(&ours, flag, 1e-3), "{scale}: {ours:?}");
        }
        // Elsewhere on the screen: the same, moved by the box's corner in pixels.
        let at = gui_banner_transform([141, 8, 161, 48], 3.0);
        let origin = gui_banner_transform([0, 0, 20, 40], 3.0);
        assert_eq!(at.0[0][3] - origin.0[0][3], 141.0 * 3.0);
        assert_eq!(at.0[1][3] - origin.0[1][3], 8.0 * 3.0);
    }
}

impl std::fmt::Debug for GuiPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "GuiPlayer({}, scissor={:?})",
            self.instances.len(),
            self.scissor
        )
    }
}

/// One part to draw: its record, and what it is sorted into draws by.
struct Instance {
    /// The layer; its place in it, where that matters; then the part's first quad.
    batch: (u8, u32, u32),
    quads: u32,
    transform: Affine,
    light: u32,
    colour: u32,
    texture: TextureId,
    hurt: bool,
    glint: Glint,
    /// Where its vertices are: 0 for the models', else the number of an item's model
    /// and one.
    source: u32,
}

/// The layers, in the order they are drawn in: patterns lie over the cloth they are on.
const SOLID: u8 = 0;
const CUTOUT: u8 = 1;
const CUTOUT_FACES: u8 = 2;
/// Worn armour and its trims: as `CUTOUT_FACES`, with holes and seen from both sides,
/// and apart from it so that all its fronts are drawn before its backs
/// ([`BlockEntityRenderer::draw_models_in`]).
const ARMOUR: u8 = 3;
const PATTERN: u8 = 4;
/// Skins: those whose texels are whole or clear, in any order; those with others, from back
/// to front; and the invisible.
const SKIN: u8 = 5;
const SKIN_SORTED: u8 = 6;
const SKIN_INVISIBLE: u8 = 7;
/// What of held things is seen through, from back to front.
const ITEM_SORTED: u8 = 8;
/// Repeating cutout translucent (wind charge, energy swirl), sorted back to front.
const REPEAT_TRANSLUCENT: u8 = 9;
/// Emissive eyes (`RenderTypes.eyes`: spider, enderman, phantom, copper golem, creaking),
/// blended as translucent without directional shading.
const EYES: u8 = 10;
/// Directionally shaded translucent emissive (`RenderTypes.entityTranslucentEmissive`:
/// breeze eyes, warden bioluminescent layers), alpha-cutout and translucent without depth write.
const EMISSIVE: u8 = 11;
/// End portals and gateways (`portal.rs`): opaque, so drawn before all that is seen through
/// ([`BlockEntityRenderer::submit_batch_runs`]).
const PORTAL: u8 = 12;
/// What only leaves its depth (`RenderTypes.waterMask`: a boat's water patch), drawn
/// apart, just before the translucent terrain ([`BlockEntityRenderer::draw_water_mask`]).
const WATER_MASK: u8 = 13;
const LAYERS: [PipelineId; 14] = [
    PipelineId::ModelSolid,
    PipelineId::ModelCutout,
    PipelineId::ModelCutoutFaces,
    PipelineId::ModelCutoutFaces,
    PipelineId::ModelPattern,
    PipelineId::ModelCutoutFaces,
    PipelineId::ModelTranslucent,
    PipelineId::ModelTranslucentFront,
    PipelineId::ModelTranslucentFront,
    PipelineId::ModelRepeatTranslucent,
    PipelineId::ModelEyes,
    PipelineId::ModelEmissive,
    PipelineId::ModelPortal,
    PipelineId::ModelWaterMask,
];

/// A frame's water patches, as [`BlockEntityRenderer::draw_models`] left them for
/// [`BlockEntityRenderer::draw_water_mask`]: the push constants and buffers their draws
/// read, and each run's first quad, quads, first record and records.
struct WaterMask {
    push: [u8; MODEL_PUSH_BYTES],
    indices: (vk::Buffer, u64),
    vertices: (vk::Buffer, u64),
    runs: Vec<(u32, u32, u32, u32)>,
}

/// Dynamic per-corner lit quad buckets, matching [`LIT_PIPELINES`].
const LIT_SOLID: usize = 0;
const LIT_CUTOUT: usize = 1;
const LIT_CUTOUT_REPEAT: usize = 2;
/// Blocks out of their place, by their layer.
const LIT_BLOCK_SOLID: usize = 3;
const LIT_BLOCK_CUTOUT: usize = 4;
const LIT_BLOCK_TRANSLUCENT: usize = 5;
/// A beacon's beam, and after it what is seen through around it.
const LIT_BEAM: usize = 6;
const LIT_BEAM_GLOW: usize = 7;
const LIT_PIPELINES: [PipelineId; 8] = [
    PipelineId::LitQuadSolid,
    PipelineId::LitQuadCutout,
    PipelineId::LitQuadCutoutRepeat,
    PipelineId::LitBlockSolid,
    PipelineId::LitBlockCutout,
    PipelineId::LitBlockTranslucent,
    PipelineId::LitQuadBeam,
    PipelineId::LitQuadBeamGlow,
];

/// One dynamic quad with per-corner position, UV, colour and light (end crystal beams,
/// smoothly lit falling blocks).
#[derive(Debug, Clone, Copy)]
struct LitQuad {
    corners: [[f32; 3]; 4],
    uvs: [[f32; 2]; 4],
    colours: [u32; 4],
    /// Per-corner packed light: low byte block (0..240), high byte sky (0..240); all
    /// ones for a corner drawn in its colour as it is, whatever the light.
    lights: [u16; 4],
    texture: TextureId,
}

/// One gathered text display (`TextDisplayRenderer`), rendered through the sign/nametag
/// glyph pipelines.
#[derive(Clone, Copy)]
struct DisplayTextRun {
    transform: Affine,
    light: (u8, u8),
    see_through: bool,
    opacity: u8,
    has_bg: bool,
    away: f32,
    entity_id: i32,
    /// Arena slot in `display_laid_arena` (avoids per-entity hash lookups during draw).
    slot: u32,
    /// Pointer and length of [`LaidDisplayText::glyphs`] for cache-key hashing without
    /// cloning `Arc` per entity per frame.
    glyphs_ptr: usize,
    glyphs_len: u32,
    /// `Some(page)` when every glyph in `glyphs` shares one font page index.
    single_page: Option<u32>,
    /// `Some(page)` when every text+shadow glyph (`glyphs[has_bg..]`) shares one font page index.
    text_single_page: Option<u32>,
}

type LightProbeCache = (u64, u64, [i32; 3], (u8, u8));

/// A text display's text as last laid out: kept while what it was laid out from stays.
struct LaidDisplayText {
    /// The state it was laid out from, which is another once any of it changes.
    state: Arc<DisplayState>,
    /// The ground behind it (ARGB) and how much of 255 its characters cover, which
    /// change while it goes from one state to the next.
    background: i32,
    opacity: u8,
    has_bg: bool,
    /// How wide and how high its lines are, in the text's pixels.
    size: [f32; 2],
    /// `Some(page)` when every glyph in `glyphs` shares one font page index.
    single_page: Option<u32>,
    /// `Some(page)` when every text+shadow glyph (`glyphs[has_bg..]`) shares one font page index.
    text_single_page: Option<u32>,
    /// Records as [`sign::records`] makes them, and the pictures they need.
    glyphs: Arc<[[u32; GLYPH_WORDS]]>,
    newest: sign::Needs,
    /// Some of its characters change every frame.
    obfuscated: bool,
    /// Cached `(terrain_epoch, terrain_stamp, eye_block, (block_light, sky_light))`.
    light_cache: Option<LightProbeCache>,
}

impl LaidDisplayText {
    /// Whether it is what a display with this state shows on this ground with this
    /// opacity: laid out from the same state (not one like it: any of a display's data
    /// makes another), and with no character that changes every frame.
    fn shows(&self, state: &Arc<DisplayState>, background: i32, opacity: u8) -> bool {
        Arc::ptr_eq(&self.state, state)
            && (self.background, self.opacity) == (background, opacity)
            && !self.obfuscated
    }
}

/// One screen-width world-space line (fishing lines).
#[derive(Debug, Clone, Copy)]
struct WorldLine {
    from: [f32; 3],
    to: [f32; 3],
    width: f32,
    colour: u32,
}

/// A banner's patterns as last read from its data: their textures and colours.
struct Patterns {
    /// As a sign's.
    stamp: (u64, u64),
    tag: Option<Arc<nbt::Tag>>,
    layers: Vec<(TextureId, u32)>,
}

/// A player's head as last read from its data: whose it is.
struct Head {
    /// As a sign's.
    stamp: (u64, u64),
    tag: Option<Arc<nbt::Tag>>,
    owner: Option<Arc<SkinSource>>,
}

/// One side of a sign, laid out.
struct Side {
    text: SignText,
    /// Records as [`sign::records`] makes them, and the pictures they need.
    glyphs: Vec<[u32; GLYPH_WORDS]>,
    single_page: Option<u32>,
    newest: sign::Needs,
    obfuscated: bool,
}

/// A sign's text as last read from its data.
struct Sign {
    /// The column's load and the last change to its block entities.
    stamp: (u64, u64),
    tag: Option<Arc<nbt::Tag>>,
    /// The front and the back.
    sides: [Option<Box<Side>>; 2],
}

/// One side of a sign to draw.
struct SignRun {
    slot: u32,
    back: bool,
    outlined: bool,
    obfuscated: bool,
    glyph_len: u16,
    outline: u32,
    transform: Affine,
    light: u32,
    away: f64,
}

/// One line over a head as last laid out.
struct NameGlyphs {
    line: Vec<(char, Style)>,
    /// Records as [`sign::records`] makes them: the glyphs whole, and what lies behind
    /// them with the glyphs seen through.
    solid: Box<[[u32; GLYPH_WORDS]]>,
    sheer: Box<[[u32; GLYPH_WORDS]]>,
    solid_page: Option<u32>,
    sheer_page: Option<u32>,
    /// The pictures they need.
    newest: sign::Needs,
    obfuscated: bool,
}

impl Default for NameGlyphs {
    fn default() -> Self {
        Self {
            line: Vec::new(),
            solid: Box::new([]),
            sheer: Box::new([]),
            solid_page: None,
            sheer_page: None,
            newest: sign::Needs::default(),
            obfuscated: false,
        }
    }
}

/// What is written over an entity's head as last read.
struct Named {
    text: Arc<NameText>,
    offset: i32,
    /// The name, and what stands below it.
    lines: [Option<NameGlyphs>; 2],
    /// `(rank_gen, rank)` per line for zero-`FastMap` stable glyph-buffer layout in `draw_names`.
    stable_rank: [(u32, u32); 2],
}

/// One line over a head to draw (compact 44-byte record sharing the frame's 3×3 billboard basis).
struct NameRun {
    id: i32,
    slot: u32,
    origin: [f32; 3],
    away: f32,
    solid_len: u16,
    sheer_len: u16,
    /// `u16::MAX` when multi-page or empty.
    solid_page: u16,
    sheer_page: u16,
    line: u8,
    /// Block and sky light, 0 to 15.
    light: (u8, u8),
    /// Bit 0 = discrete (not seen through walls), bit 1 = obfuscated.
    flags: u8,
}

impl NameRun {
    const DISCRETE: u8 = 1;
    const OBFUSCATED: u8 = 2;

    #[inline]
    fn discrete(&self) -> bool {
        (self.flags & Self::DISCRETE) != 0
    }

    #[inline]
    fn obfuscated(&self) -> bool {
        (self.flags & Self::OBFUSCATED) != 0
    }

    #[inline]
    fn solid_page_opt(&self) -> Option<u32> {
        (self.solid_page != u16::MAX).then_some(u32::from(self.solid_page))
    }

    #[inline]
    fn sheer_page_opt(&self) -> Option<u32> {
        (self.sheer_page != u16::MAX).then_some(u32::from(self.sheer_page))
    }
}

/// Resolved armour asset layers cached by `Arc<str>` pointer so `add_worn_with` avoids
/// two String HashMap lookups per worn piece every frame.
struct WornLayer {
    texture: Option<TextureId>,
    dyeable: Option<Option<u32>>,
}

struct WornAsset {
    has_wings: bool,
    layers: [Vec<WornLayer>; 2],
}

/// One piece of a shadow to draw.
struct ShadowRun {
    /// Where its entity stands, from the camera.
    origin: [f32; 3],
    radius: f32,
    piece: Piece,
}

/// First-person overlay tweaks applied by [`BlockEntityRenderer`] (low fire, lowered
/// shields, scaled totem pop). Default values match vanilla.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayTweaks {
    /// First-person fire height (`1.0` = vanilla, `0.0` = lowest).
    pub fire_height: f32,
    /// First-person fire opacity (`0.9` = vanilla, `0.0` = hidden).
    pub fire_opacity: f32,
    /// First-person shield lowering fraction (`0.0` = vanilla, up to `0.5`).
    pub shield_offset: f32,
    /// Totem pop animation scale (`1.0` = vanilla, `0.0` = hidden).
    pub totem_scale: f32,
}

impl Default for OverlayTweaks {
    fn default() -> OverlayTweaks {
        OverlayTweaks {
            fire_height: 1.0,
            fire_opacity: 0.9,
            shield_offset: 0.0,
            totem_scale: 1.0,
        }
    }
}

/// How the player's view moves with it (the game's View Bobbing and Damage Tilt options).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewOptions {
    pub bobbing: bool,
    /// 0 to 1.
    pub damage_tilt: f32,
}

impl Default for ViewOptions {
    fn default() -> ViewOptions {
        ViewOptions {
            bobbing: true,
            damage_tilt: 1.0,
        }
    }
}

impl ViewOptions {
    /// `m` with the view's tilt and bob done first (`bobHurt`, then `bobView`).
    pub(crate) fn bob(
        &self,
        m: Affine,
        r: &ruthenium_sim::first_person::FirstPersonRecord,
        partial: f32,
    ) -> Affine {
        let m = hand::bob_hurt(m, r, partial, self.damage_tilt);
        if self.bobbing {
            hand::bob_view(m, r, partial)
        } else {
            m
        }
    }
}

/// What [`BlockEntityRenderer::gather_players`] takes of the frame besides the players.
pub(crate) struct PlayerView<'a> {
    pub camera: &'a CameraPose,
    /// The FOV option's degrees (where the first-person fishing line leaves the rod).
    pub fov_option: f32,
    pub view: &'a View,
    pub view_distance: i32,
    /// The Entity Distance option (`entityDistanceScaling`): the view scale's factor.
    pub entity_distance: f64,
    /// How far the tick has come, also while the level is frozen
    /// (`getGameTimeDeltaPartialTick(true)`): an entity that is frozen
    /// ([`Frame::tick_entity_frozen`]) is drawn at 1 instead.
    pub partial: f32,
    /// The same for where things are and how they are turned: it goes on for a little
    /// past 1 while the next tick is late ([`Frame::motion_tick_unfrozen`]).
    pub motion: f32,
    /// The two above are the player's own, and what carries them; the other entities are
    /// here ([`Frame::others_tick`]).
    pub others: OthersTick,
    /// What the sky's light lacks to its full strength now (`getSkyDarken`).
    pub sky_darken: i32,
    /// Target viewport size in pixels.
    pub screen: [f32; 2],
}

#[cfg(test)]
mod view_scale_tests {
    #[test]
    fn entities_are_seen_as_far_as_the_entity_distance_says() {
        use crate::{CameraPose, View};
        let camera = CameraPose {
            position: [0.0; 3],
            y_rot: 0.0,
            x_rot: 0.0,
            fov: 70.0,
        };
        let view = View::new(&camera, 16.0 / 9.0);
        let seen = |view_distance, entity_distance| {
            super::PlayerView {
                camera: &camera,
                fov_option: 70.0,
                view: &view,
                view_distance,
                entity_distance,
                partial: 0.0,
                motion: 0.0,
                others: super::OthersTick::at(0.0),
                sky_darken: 0,
                screen: [1.0; 2],
            }
            .view_scale()
        };
        // `Mth.clamp(renderDistance / 8.0, 1.0, 2.5) * entityDistanceScaling`.
        assert_eq!(seen(12, 1.0), 1.5);
        assert_eq!(seen(4, 1.0), 1.0);
        assert_eq!(seen(32, 1.0), 2.5);
        assert_eq!(seen(12, 0.5), 0.75);
        assert_eq!(seen(16, 5.0), 10.0);
    }
}

impl PlayerView<'_> {
    /// How far the entity `id`, which rides `vehicle`, is through its tick: for what
    /// animates, and for where it is and how it is turned.
    pub(crate) fn times(&self, frame: &Frame, id: i32, vehicle: Option<i32>) -> (f32, f32) {
        // (What is not a player, nor carries one, stands still while the game is frozen:
        // `isEntityFrozen`, LevelExtractor.java:267.)
        if frame.tick_entity_frozen(id) {
            (1.0, 1.0)
        } else if frame.moves_with_player(id, vehicle) {
            (self.partial, self.motion)
        } else {
            (self.others.partial, self.others.partial)
        }
    }

    /// `Entity.getViewScale` as `LevelExtractor` sets it: the render distance over 8
    /// (1 to 2.5), times the Entity Distance option.
    pub(crate) fn view_scale(&self) -> f64 {
        (f64::from(self.view_distance) / 8.0).clamp(1.0, 2.5) * self.entity_distance
    }
}

/// How a stack is held, as its item's definition asks.
#[derive(Debug, Clone, Copy)]
struct HeldHow {
    /// In a left hand.
    left: bool,
    /// Seen by the one who holds it.
    first_person: bool,
    /// Not held at all: in a slot of a GUI.
    gui: bool,
    left_handed: bool,
    /// The hand uses it, for so many ticks, with so many left.
    using: bool,
    use_ticks: i32,
    use_remaining: i32,
}

/// Which lights shade a model (`model.vert`'s `lights`): the level's usual two, the
/// Nether's, those of an item in a GUI (`ITEMS_FLAT` and `ITEMS_3D`, which a totem's pop
/// is lit by too), and an entity in a GUI (`ENTITY_IN_UI`).
const LIGHTS_USUAL: u32 = 1;
const LIGHTS_NETHER: u32 = 2;
const LIGHTS_GUI_FLAT: u32 = 3;
const LIGHTS_GUI_SIDE: u32 = 4;
const LIGHTS_GUI_ENTITY: u32 = 5;

/// The light of what a GUI shows: the brightest of both kinds.
const GUI_LIGHT: (u8, u8) = (15, 15);

/// A text's shadow: a quarter as bright (`ARGB.scaleRGB(color, 0.25)`).
fn shadow_colour(color: u32) -> u32 {
    let quarter = |shift: u32| ((color >> shift & 0xFF) as f32 * 0.25) as u32;
    color & 0xFF00_0000 | quarter(16) << 16 | quarter(8) << 8 | quarter(0)
}

/// What a text's colour does not show at all: the text shader discards less than a tenth.
const SEEN: u32 = 26;

/// What belongs between a HUD's quads.
enum Woven<'a> {
    Face(&'a HudFace),
    Text(&'a HudText),
}

/// Adds a HUD's quads over its items to `out` (or those under them, for `under`), with
/// `put` adding each face and text where it belongs between them. The faces are all over
/// the items.
fn weave(
    layout: &HudLayout,
    under: bool,
    out: &mut Vec<Quad>,
    mut put: impl FnMut(Woven<'_>, &mut Vec<Quad>),
) {
    let over = if under {
        layout.under.quads()
    } else {
        layout.over.quads()
    };
    let mut taken = 0;
    let faces: &[HudFace] = if under { &[] } else { &layout.faces };
    let mut faces = faces.iter().peekable();
    let mut texts = layout
        .texts()
        .iter()
        .filter(|t| t.under == under)
        .peekable();
    loop {
        let face = faces.peek().map_or(usize::MAX, |f| f.at);
        let text = texts.peek().map_or(usize::MAX, |t| t.at);
        let at = face.min(text).min(over.len()).max(taken);
        out.extend_from_slice(&over[taken..at]);
        taken = at;
        if face <= text {
            match faces.next() {
                Some(face) => put(Woven::Face(face), out),
                // (Neither is left.)
                None => return,
            }
        } else if let Some(text) = texts.next() {
            put(Woven::Text(text), out);
        }
    }
}

/// Cuts the quads from `first` on to `clip` (x0, y0, x1, y1): what is outside goes.
fn cut_from(quads: &mut Vec<Quad>, first: usize, clip: [i32; 4]) {
    let mut kept = first;
    for i in first..quads.len() {
        if let Some(q) = ruthenium_ui::hud::dialog::clip_quad(&quads[i], clip) {
            quads[kept] = q;
            kept += 1;
        }
    }
    quads.truncate(kept);
}

/// A player's face on its skin's picture, and what is worn over it.
fn face_quads(face: &HudFace, skin: TextureId) -> impl Iterator<Item = Quad> {
    let (x, y, size) = (face.x, face.y, face.size);
    // The GUI's stage takes a slot and where to read it: a skin that is a cell of a page
    // is read where the cell is.
    let [u, v, wide, tall] = skin.rect();
    let quad = move |left: f32, flipped: bool| {
        let (top, bottom) = if flipped { (16.0, 8.0) } else { (8.0, 16.0) };
        let [u0, v0, u1, v1] = [left, top, left + 8.0, bottom].map(|c| c / 64.0);
        Quad {
            rect: [x, y, x + size, y + size],
            uv: [u + u0 * wide, v + v0 * tall, u + u1 * wide, v + v1 * tall],
            color: face.color,
            texture: skin.slot(),
            slant: [0.0; 2],
        }
    };
    let hat = face.hat.then(|| quad(40.0, face.flipped));
    std::iter::once(quad(8.0, face.flipped)).chain(hat)
}

/// Where a GUI's line of text has come to.
struct Pen {
    at: [f32; 2],
    scale: f32,
    x: f32,
    color: u32,
    shadow: bool,
    before: Option<Style>,
    /// The lines under and through what was written, drawn over it.
    bars: Vec<Quad>,
}

impl Pen {
    /// Writes one glyph with its picture, if it has one that is there.
    fn put(
        &mut self,
        glyph: &Glyph,
        style: Style,
        picture: Option<(u32, [f32; 4], [f32; 4])>,
        out: &mut Vec<Quad>,
    ) {
        let color = style
            .color
            .map_or(self.color, |rgb| self.color & 0xFF00_0000 | rgb);
        let shadow = match style.shadow {
            Some(own) if color >> 24 == 0xFF => own,
            Some(own) => {
                let part = (color >> 24) as f32 / 255.0 * ((own >> 24) as f32 / 255.0);
                ((part * 255.0).floor() as u32) << 24 | own & 0x00FF_FFFF
            }
            None if self.shadow => shadow_colour(color),
            None => 0,
        };
        let advance = glyph.advance(style.bold);
        let copies = [(glyph.shadow_offset, shadow), (0.0, color)];
        let seen = |c: &(f32, u32)| c.1 >> 24 >= SEEN;
        let (k, [x, y]) = (self.scale, self.at);
        let place = |b: [f32; 4]| [x + b[0] * k, y + b[1] * k, x + b[2] * k, y + b[3] * k];
        if let (Some(p), Some((texture, uv, trim))) = (glyph.picture, picture) {
            let edge = if style.bold { sign::BOLD_EDGE } else { 0.0 };
            let [tx0, ty0, tx1, ty1] = trim;
            let p_left = p.right * tx0;
            let p_right = p.right * tx1;
            let p_top = p.top + (p.bottom - p.top) * ty0;
            let p_bottom = p.top + (p.bottom - p.top) * ty1;
            let slant = if style.italic {
                [1.0 - 0.25 * p_top, 1.0 - 0.25 * p_bottom].map(|s| s * k)
            } else {
                [0.0; 2]
            };
            for (by, color) in copies.into_iter().filter(seen) {
                let bold = style.bold.then_some(glyph.bold_offset);
                for more in std::iter::once(0.0).chain(bold) {
                    let left = self.x + by + more;
                    out.push(Quad {
                        rect: place([
                            left + p_left - edge,
                            p_top + by - edge,
                            left + p_right + edge,
                            p_bottom + by + edge,
                        ]),
                        uv,
                        color,
                        texture,
                        slant,
                    });
                }
            }
        }
        // A run's bars begin a little before it.
        let from = if self.before == Some(style) {
            self.x
        } else {
            self.x - 1.0
        };
        let heights = [
            style.strikethrough.then_some([3.5, 4.5]),
            style.underlined.then_some([8.0, 9.0]),
        ];
        for [top, bottom] in heights.into_iter().flatten() {
            for (by, color) in copies.into_iter().filter(seen) {
                self.bars.push(Quad {
                    rect: place([from + by, top + by, self.x + advance + by, bottom + by]),
                    uv: [0.0; 4],
                    color,
                    texture: NO_TEXTURE,
                    slant: [0.0; 2],
                });
            }
        }
        self.before = Some(style);
        self.x += advance;
    }
}

/// The next of the numbers obfuscated text is picked by, below `below`.
fn next_random(random: &mut u64, below: usize) -> usize {
    // xorshift64
    *random ^= *random << 13;
    *random ^= *random >> 7;
    *random ^= *random << 17;
    (*random % below as u64) as usize
}

/// What is held is drawn with: the atlases its pictures are in.
#[derive(Clone, Copy)]
struct Atlases {
    items: Option<TextureId>,
    blocks: Option<TextureId>,
}

/// One section's block entities: where in the section, and their states.
pub(crate) type SectionEntities = [([u8; 3], u16)];

type ChestTextures = [[[Option<(TextureId, bool)>; 3]; 2]; 7];
/// Cached resolved textures and layer index for a villager's biome/profession/level clothes.
#[derive(Clone, Copy)]
struct CachedVillagerClothes {
    type_layer_idx: Option<usize>,
    type_tex: Option<TextureId>,
    prof_tex: Option<TextureId>,
    level_tex: Option<TextureId>,
}

/// How a deferred see-through text draw (`draw_over`) issues its glyph runs.
enum DeferredTextKind {
    Flat,
    /// Common single-font-page MDI draw (zero heap allocation).
    IndirectSingle {
        cmd_buf: vk::Buffer,
        tex: u32,
        cmd_offset: u64,
        cmd_count: u32,
    },
    Indirect {
        cmd_buf: vk::Buffer,
        groups: Vec<(u32, u64, u32)>,
    },
}

/// Cached glyph buffer slot index, push constants, and draw mode for a deferred see-through text draw.
struct DeferredTextDraw {
    slot_idx: usize,
    push: [u8; MODEL_PUSH_BYTES],
    kind: DeferredTextKind,
}
type TrimKeyEntry = (Arc<Trim>, Arc<str>, Option<TrimKey>, Option<TextureId>);

/// One frame-in-flight slot of a persistent instanced glyph vertex buffer.
struct GlyphBufSlot {
    buf: DynamicBuffer,
    /// `(hash_a, hash_b, glyph_count)` of the glyphs currently resident in `buf`; `(0, 0, 0)` = invalid.
    key: (u64, u64, u32),
    /// Primary texture spans `(tex_id, first_instance, instance_count)`.
    runs: Vec<(u32, u32, u32)>,
    /// Secondary (see-through / `over`) texture spans `(tex_id, first_instance, instance_count)`.
    over_runs: Vec<(u32, u32, u32)>,
    /// Per-entity spans `(tex_id, first_instance, instance_count)` in stable order for MDI
    /// back-to-front reordering without rewriting the glyph vertex buffer on depth swaps.
    entity_spans: Vec<(u32, u32, u32)>,
    over_entity_spans: Vec<(u32, u32, u32)>,
    /// Consecutive frames this slot has been oversized (`capacity > 64 KiB` & `needed <= cap/4`).
    underused_frames: u32,
}

/// 2-slot persistent per-instance glyph vertex buffer keyed by `FrameData::slot()`.
/// Eliminates per-frame PCIe BAR / RAM glyph re-uploads whenever the visible sign,
/// name-tag, or display-text glyph sequence is unchanged from 2 frames ago.
#[derive(Default)]
struct CachedGlyphBuf {
    slots: [Option<GlyphBufSlot>; MAX_FRAMES_IN_FLIGHT],
}

impl CachedGlyphBuf {
    fn ensure(
        &mut self,
        gpu: &Arc<Gpu>,
        slot_idx: usize,
        glyphs: usize,
    ) -> Option<&mut GlyphBufSlot> {
        let needed = (glyphs as u64) * (GLYPH_RECORD_BYTES as u64);
        let slot = &mut self.slots[slot_idx];
        let mut shrink = false;
        if let Some(s) = slot.as_mut() {
            if s.buf.capacity() > (64 << 10) && needed <= s.buf.capacity() / 4 {
                s.underused_frames = s.underused_frames.saturating_add(1);
                if s.underused_frames >= 240 {
                    shrink = true;
                }
            } else {
                s.underused_frames = 0;
            }
        }
        let needs_alloc = shrink || slot.as_ref().is_none_or(|s| s.buf.capacity() < needed);
        if needs_alloc {
            let cap = needed.next_power_of_two().max(16 << 10);
            let buf = DynamicBuffer::new(Arc::clone(gpu), cap, vk::BufferUsageFlags::VERTEX_BUFFER)
                .ok()?;
            *slot = Some(GlyphBufSlot {
                buf,
                key: (0, 0, 0),
                runs: Vec::new(),
                over_runs: Vec::new(),
                entity_spans: Vec::new(),
                over_entity_spans: Vec::new(),
                underused_frames: 0,
            });
        }
        slot.as_mut()
    }
}

const PLAN_PART_BYTES: usize = std::mem::size_of::<PlayerPlanPart>();
const _: () = assert!(PLAN_PART_BYTES == 16);
const _: () = assert!(std::mem::size_of::<Affine>() == 48);

/// One frame-in-flight slot of a persistent 16-byte `PlayerPlanPart` vertex buffer.
struct PlanBufSlot {
    buf: DynamicBuffer,
    key: (u64, usize),
    underused_frames: u32,
}

/// 2-slot persistent per-instance vertex buffer holding 16-byte `PlayerPlanPart` records for
/// GPU-side `PLAN_SSBO` rendering (`ModelPlan*` pipelines). Re-uploaded only on plan rebuild.
#[derive(Default)]
struct CachedPlanBuf {
    slots: [Option<PlanBufSlot>; MAX_FRAMES_IN_FLIGHT],
}

impl CachedPlanBuf {
    fn ensure(
        &mut self,
        gpu: &Arc<Gpu>,
        slot_idx: usize,
        parts: &[PlayerPlanPart],
        plan_gen: u64,
    ) -> Option<vk::Buffer> {
        let count = parts.len();
        if count == 0 {
            return None;
        }
        let needed = (count as u64) * (PLAN_PART_BYTES as u64);
        let slot = &mut self.slots[slot_idx];
        let mut shrink = false;
        if let Some(s) = slot.as_mut() {
            if s.buf.capacity() > (64 << 10) && needed <= s.buf.capacity() / 4 {
                s.underused_frames = s.underused_frames.saturating_add(1);
                if s.underused_frames >= 240 {
                    shrink = true;
                }
            } else {
                s.underused_frames = 0;
            }
        }
        let needs_alloc = shrink || slot.as_ref().is_none_or(|s| s.buf.capacity() < needed);
        if needs_alloc {
            let cap = needed.next_power_of_two().max(16 << 10);
            let buf = DynamicBuffer::new(Arc::clone(gpu), cap, vk::BufferUsageFlags::VERTEX_BUFFER)
                .ok()?;
            *slot = Some(PlanBufSlot {
                buf,
                key: (0, 0),
                underused_frames: 0,
            });
        }
        let s = slot.as_mut()?;
        let key = (plan_gen, count);
        if s.key != key {
            let byte_len = count * PLAN_PART_BYTES;
            let dst = s.buf.as_mut_slice(byte_len);
            #[cfg(target_endian = "little")]
            // SAFETY: `PlayerPlanPart` is `#[repr(C)]`, 16 bytes, no padding, native little-endian.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    parts.as_ptr().cast::<u8>(),
                    dst.as_mut_ptr(),
                    byte_len,
                );
            }
            s.key = key;
        }
        Some(s.buf.raw())
    }
}

#[inline]
fn mix_u64(h: u64, v: u64) -> u64 {
    (h ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(27)
}

/// One pre-resolved static part of a resting block entity (chest, closed shulker, plain
/// skull, or banner pole) in block-local coordinates.
#[derive(Clone, Copy)]
struct CachedStaticPart {
    batch: (u8, u32, u32),
    quads: u32,
    transform: Affine,
    light: u32,
    colour: u32,
    texture: TextureId,
    nearer: bool,
}

/// One resting static block entity (closed chest, closed shulker, or non-player skull).
#[derive(Clone, Copy)]
struct CachedStaticBlock {
    pos: [i32; 3],
    parts: (u32, u32),
}

/// One waving banner with pre-resolved static pole parts, outer transform, and patterns.
#[derive(Clone, Copy)]
struct CachedBanner {
    pos: [i32; 3],
    wall: bool,
    light: u32,
    outer: Affine,
    cloth: TextureId,
    base: Option<TextureId>,
    ground: u32,
    pole_parts: (u32, u32),
    patterns: (u32, u32),
}

/// One sign with pre-resolved light, precomputed front/back local text transforms, and an
/// atomic cached `(sign_rev_lo32, slot)` handle avoiding per-frame `FastMap` probes.
struct CachedSign {
    pos: [i32; 3],
    hanging: bool,
    light: u32,
    transforms: [Affine; 2],
    sign_slot: std::sync::atomic::AtomicU64,
}

/// One enchanting table with pre-resolved light.
#[derive(Clone, Copy)]
struct CachedEnchant {
    pos: [i32; 3],
    light: u32,
}

/// One player-owned skull (resolved live so skin arrival/eviction stays exact).
#[derive(Clone, Copy)]
struct CachedPlayerSkull {
    pos: [i32; 3],
    state: u32,
    light: u32,
}

/// Per-section cache of static/pre-resolved block-entity descriptors, invalidated
/// whenever the chunk's immutable `Arc<Column>` pointer changes (any block, light, or
/// block-entity update), `terrain.epoch()` changes, a cross-chunk double chest sees a new
/// `terrain.stamp()`, or `christmas` toggles.
struct CachedSection {
    epoch: u64,
    column: std::sync::Weak<ruthenium_sim::world::Column>,
    cross_chunk: bool,
    terrain_stamp: u64,
    christmas: bool,
    incomplete: bool,
    /// The section's block entities it was made from. They come with the section's mesh,
    /// frames after the column they are of: one made from the new column and the old
    /// mesh's list lacks what was just placed.
    list: Box<SectionEntities>,
    /// `Some(skins_rev)` if any owned player skull was baked into `static_blocks`.
    skins_rev: Option<u64>,
    static_parts: Vec<CachedStaticPart>,
    static_blocks: Vec<CachedStaticBlock>,
    banners: Vec<CachedBanner>,
    banner_patterns: Vec<(TextureId, u32)>,
    signs: Vec<CachedSign>,
    enchants: Vec<CachedEnchant>,
    player_skulls: Vec<CachedPlayerSkull>,
    ends: Vec<portal::CachedEnd>,
    specials: Vec<special_blocks::CachedSpecial>,
}

impl CachedSection {
    /// Whether it was made from this column and this list of its block entities.
    fn made_from(
        &self,
        column: &Arc<ruthenium_sim::world::Column>,
        list: &SectionEntities,
    ) -> bool {
        std::ptr::eq(self.column.as_ptr(), Arc::as_ptr(column)) && *self.list == *list
    }
}

/// Whether a lid that is not shut is in the section or just beside it: the other half of a
/// double chest opens with it.
fn has_open_lid(key: SectionKey, lids: &[ruthenium_sim::block_entity::LidRecord]) -> bool {
    lids.iter().any(|l| {
        let beside = |i: usize| (-1..=16).contains(&(l.pos[i] - (key[i] << 4)));
        l.pos[1] >> 4 == key[1] && beside(0) && beside(2)
    })
}

/// Whether one of the section's block entities is being broken. (Mostly it is some other
/// block, whose cracks are not drawn on these models.)
fn has_breaking(key: SectionKey, list: &SectionEntities, breaking: &[([i32; 3], u8)]) -> bool {
    breaking.iter().any(|(pos, _)| {
        let at = pos.map(|c| (c & 15) as u8);
        pos.map(|c| c >> 4) == key && list.iter().any(|(a, _)| *a == at)
    })
}

/// Per-entity cached player appearance, worn armour layers, static non-arm limbs, and
/// name-tag arena slot so `gather_players` avoids repeated hash-map lookups, texture
/// readiness checks, and limb trigonometry across frames.
const KEPT_PLAYERS: usize = 2048;

#[derive(Clone, Default)]
struct WornSlotKey {
    empty: bool,
    item: i32,
    equip_slot: Option<EquipmentSlot>,
    asset: Option<Arc<str>>,
    trim: Option<Arc<ruthenium_sim::item::Trim>>,
    dyed_color: Option<u32>,
    glints: bool,
}

impl WornSlotKey {
    #[inline]
    fn matches(&self, stack: &Stack) -> bool {
        if self.empty {
            return stack.is_empty();
        }
        if stack.is_empty() {
            return false;
        }
        let c = &stack.c;
        self.item == stack.item
            && self.equip_slot == c.equippable.map(|e| e.slot)
            && self.dyed_color == c.dyed_color
            && self.glints == c.glints()
            && opt_arc_ptr_eq(&self.asset, &c.equipment_asset)
            && opt_arc_ptr_eq(&self.trim, &c.trim)
    }

    fn from_stack(stack: &Stack) -> Self {
        if stack.is_empty() {
            return Self {
                empty: true,
                ..Self::default()
            };
        }
        let c = &stack.c;
        Self {
            empty: false,
            item: stack.item,
            equip_slot: c.equippable.map(|e| e.slot),
            asset: c.equipment_asset.as_ref().map(Arc::clone),
            trim: c.trim.as_ref().map(Arc::clone),
            dyed_color: c.dyed_color,
            glints: c.glints(),
        }
    }
}

#[inline]
fn opt_arc_ptr_eq<T: ?Sized>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        (None, None) => true,
        _ => false,
    }
}

/// Pre-analyzed per-piece/per-limb alpha summary for an armour or trim texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ArmourTextureAlpha {
    /// For each `(piece 0..4, limb 0..7)`: contiguous visible `(quad_offset, quad_count)`
    /// within a standard 6-face box ordered `[top, side0..side3, bottom]`. `(0, 0)` means
    /// all 6 faces are fully transparent (`alpha < 26`) so the limb part can be skipped.
    face_range: [[(u8, u8); 7]; 4],
    /// For each `(piece 0..4, limb 0..7)`: true when all 6 cube faces are 100% opaque
    /// (`alpha == 255`), so the closed cube can draw in a single backface-culled `SOLID`
    /// pass instead of `ModelCutout` + `ModelCutoutBacks`.
    all_opaque: [[bool; 7]; 4],
    /// For leggings (`piece == 2`): if both legs' top faces are 100% opaque (`alpha == 255`),
    /// the number of contiguous top rows (`0..=12`, scaled to 12 units) that are 100% opaque
    /// across all 4 side faces of both legs.
    leg_top_opaque_rows: u8,
    /// For boots (`piece == 3`): if both legs' bottom faces are 100% opaque (`alpha == 255`),
    /// the lowest row index (`0..=12`, `12` = none) from which all rows down to the bottom
    /// are 100% opaque across all 4 side faces of both legs.
    leg_bot_opaque_start: u8,
    /// For chestplate (`piece == 1`, `limb == 2`): contiguous top rows (`0..=12`) of the
    /// torso box that are 100% opaque (with opaque top face).
    body_top_opaque_rows: u8,
    /// For leggings (`piece == 2`, `limb == 2`): lowest row (`0..=12`, `12` = none) from
    /// which all rows down to the bottom of the waist box (and its bottom face) are 100% opaque.
    body_bot_opaque_start: u8,
}

impl ArmourTextureAlpha {
    const CONSERVATIVE: Self = Self {
        face_range: [[(0, 6); 7]; 4],
        all_opaque: [[false; 7]; 4],
        leg_top_opaque_rows: 0,
        leg_bot_opaque_start: 12,
        body_top_opaque_rows: 0,
        body_bot_opaque_start: 12,
    };

    fn analyze(models: &ModelSet, width: u32, height: u32, rgba: &[u8]) -> Self {
        if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
            return Self::CONSERVATIVE;
        }
        let w = width as i32;
        let h = height as i32;
        let wf = width as f32;
        let hf = height as f32;
        let quads = models.quads();
        let mut out = Self::CONSERVATIVE;

        let face_bounds =
            |q: &ruthenium_prepare::exporters::ModelFace| -> Option<(i32, i32, i32, i32, bool)> {
                let mut u0 = f32::INFINITY;
                let mut u1 = f32::NEG_INFINITY;
                let mut v0 = f32::INFINITY;
                let mut v1 = f32::NEG_INFINITY;
                let mut top_v = 0.0f32;
                let mut top_n = 0u32;
                let mut bot_v = 0.0f32;
                let mut bot_n = 0u32;
                let mut y_min = f32::INFINITY;
                let mut y_max = f32::NEG_INFINITY;
                for [_, y, _, u, v] in q.corners {
                    u0 = u0.min(u);
                    u1 = u1.max(u);
                    v0 = v0.min(v);
                    v1 = v1.max(v);
                    y_min = y_min.min(y);
                    y_max = y_max.max(y);
                }
                if !(u0.is_finite() && u1.is_finite() && v0.is_finite() && v1.is_finite()) {
                    return None;
                }
                let y_mid = (y_min + y_max) * 0.5;
                for [_, y, _, _, v] in q.corners {
                    if y < y_mid {
                        top_v += v;
                        top_n += 1;
                    } else {
                        bot_v += v;
                        bot_n += 1;
                    }
                }
                // In Minecraft entity model space, -Y is up (top of limb); verify top corners
                // map to smaller V than bottom corners before claiming row-by-row coverage.
                let upright_v =
                    top_n > 0 && bot_n > 0 && (top_v / top_n as f32) < (bot_v / bot_n as f32);
                let x0 = ((u0 * wf).floor() as i32).clamp(0, w);
                let x1 = ((u1 * wf).ceil() as i32).clamp(0, w);
                let y0 = ((v0 * hf).floor() as i32).clamp(0, h);
                let y1 = ((v1 * hf).ceil() as i32).clamp(0, h);
                Some((x0, x1, y0, y1, upright_v))
            };

        let rect_alpha = |x0: i32, x1: i32, y0: i32, y1: i32| -> (u8, u8) {
            if x0 >= x1 || y0 >= y1 {
                return (0, 0);
            }
            let mut mn = 255u8;
            let mut mx = 0u8;
            for y in y0..y1 {
                let row = (y as usize) * (width as usize) * 4;
                for x in x0..x1 {
                    let a = rgba[row + (x as usize) * 4 + 3];
                    mn = mn.min(a);
                    mx = mx.max(a);
                }
            }
            (mn, mx)
        };

        let mut leg_top_min = 12u8;
        let mut leg_top_seen = 0u8;
        let mut leg_bot_max = 0u8;
        let mut leg_bot_seen = 0u8;
        let mut body_top_rows = 0u8;
        let mut body_bot_start = 12u8;

        for (piece, (piece_ranges, piece_opaque)) in out
            .face_range
            .iter_mut()
            .zip(out.all_opaque.iter_mut())
            .enumerate()
        {
            for (slot, part) in models.direct_armour_parts(false, piece).iter().enumerate() {
                if !part.standard_box || part.quads != 6 || slot >= 7 {
                    continue;
                }
                let fq = part.first_quad as usize;
                let faces = &quads[fq..fq + 6];
                let mut vis = [true; 6];
                let mut face_opaque = true;
                let mut all_valid = true;
                let mut bounds = [(0i32, 0i32, 0i32, 0i32, false); 6];
                for (k, f) in faces.iter().enumerate() {
                    if let Some(b) = face_bounds(f) {
                        bounds[k] = b;
                        let (mn, mx) = rect_alpha(b.0, b.1, b.2, b.3);
                        vis[k] = mx >= 26;
                        if mn < 255 {
                            face_opaque = false;
                        }
                    } else {
                        all_valid = false;
                        break;
                    }
                }
                if !all_valid {
                    continue;
                }
                let sides_vis = vis[1] | vis[2] | vis[3] | vis[4];
                let range = match (vis[0], sides_vis, vis[5]) {
                    (false, false, false) => (0, 0),
                    (true, false, false) => (0, 1),
                    (false, false, true) => (5, 1),
                    (false, true, false) => (1, 4),
                    (true, true, false) => (0, 5),
                    (false, true, true) => (1, 5),
                    (true, true, true) | (true, false, true) => (0, 6),
                };
                piece_ranges[slot] = range;
                piece_opaque[slot] = face_opaque;

                if part.cached_limb == 2 && piece == 1 {
                    let top_ok =
                        rect_alpha(bounds[0].0, bounds[0].1, bounds[0].2, bounds[0].3).0 == 255;
                    if top_ok {
                        let mut rows = 12u8;
                        for &(x0, x1, y0, y1, upright_v) in &bounds[1..5] {
                            let rh = y1 - y0;
                            if !upright_v || x0 >= x1 || rh <= 0 {
                                rows = 0;
                                break;
                            }
                            let mut opaque_px = 0i32;
                            for y in y0..y1 {
                                if rect_alpha(x0, x1, y, y + 1).0 == 255 {
                                    opaque_px += 1;
                                } else {
                                    break;
                                }
                            }
                            rows = rows.min(((opaque_px * 12) / rh).clamp(0, 12) as u8);
                        }
                        body_top_rows = rows;
                    }
                } else if part.cached_limb == 2 && piece == 2 {
                    let bot_ok =
                        rect_alpha(bounds[5].0, bounds[5].1, bounds[5].2, bounds[5].3).0 == 255;
                    if bot_ok {
                        let mut start = 0u8;
                        for &(x0, x1, y0, y1, upright_v) in &bounds[1..5] {
                            let rh = y1 - y0;
                            if !upright_v || x0 >= x1 || rh <= 0 {
                                start = 12;
                                break;
                            }
                            let mut opaque_px = 0i32;
                            for y in (y0..y1).rev() {
                                if rect_alpha(x0, x1, y, y + 1).0 == 255 {
                                    opaque_px += 1;
                                } else {
                                    break;
                                }
                            }
                            let rows12 = ((opaque_px * 12) / rh).clamp(0, 12) as u8;
                            start = start.max(12u8.saturating_sub(rows12));
                        }
                        body_bot_start = start;
                    }
                }

                if (part.cached_limb == 5 || part.cached_limb == 6) && (piece == 2 || piece == 3) {
                    if piece == 2 {
                        leg_top_seen |= 1u8 << part.cached_limb;
                        let top_ok =
                            rect_alpha(bounds[0].0, bounds[0].1, bounds[0].2, bounds[0].3).0 == 255;
                        if !top_ok {
                            leg_top_min = 0;
                        } else {
                            for &(x0, x1, y0, y1, upright_v) in &bounds[1..5] {
                                let rh = y1 - y0;
                                if !upright_v || x0 >= x1 || rh <= 0 {
                                    leg_top_min = 0;
                                    break;
                                }
                                let mut opaque_px = 0i32;
                                for y in y0..y1 {
                                    if rect_alpha(x0, x1, y, y + 1).0 == 255 {
                                        opaque_px += 1;
                                    } else {
                                        break;
                                    }
                                }
                                let rows12 = ((opaque_px * 12) / rh).clamp(0, 12) as u8;
                                leg_top_min = leg_top_min.min(rows12);
                            }
                        }
                    } else {
                        leg_bot_seen |= 1u8 << part.cached_limb;
                        let bot_ok =
                            rect_alpha(bounds[5].0, bounds[5].1, bounds[5].2, bounds[5].3).0 == 255;
                        if !bot_ok {
                            leg_bot_max = 12;
                        } else {
                            for &(x0, x1, y0, y1, upright_v) in &bounds[1..5] {
                                let rh = y1 - y0;
                                if !upright_v || x0 >= x1 || rh <= 0 {
                                    leg_bot_max = 12;
                                    break;
                                }
                                let mut opaque_px = 0i32;
                                for y in (y0..y1).rev() {
                                    if rect_alpha(x0, x1, y, y + 1).0 == 255 {
                                        opaque_px += 1;
                                    } else {
                                        break;
                                    }
                                }
                                let rows12 = ((opaque_px * 12) / rh).clamp(0, 12) as u8;
                                let start12 = 12u8.saturating_sub(rows12);
                                leg_bot_max = leg_bot_max.max(start12);
                            }
                        }
                    }
                }
            }
        }
        if leg_top_seen == ((1u8 << 5) | (1u8 << 6)) {
            out.leg_top_opaque_rows = leg_top_min;
        }
        if leg_bot_seen == ((1u8 << 5) | (1u8 << 6)) {
            out.leg_bot_opaque_start = leg_bot_max;
        }
        out.body_top_opaque_rows = body_top_rows;
        out.body_bot_opaque_start = body_bot_start;
        out
    }
}

#[derive(Clone, Copy)]
struct CachedArmourPart {
    piece: u8,
    layer_n: u8,
    limb: u8,
    /// Target model layer: `SOLID` (closed opaque base cube, even with glint),
    /// `CUTOUT` (single-sided trim/overlay or sealed inner leggings), or `ARMOUR`
    /// (two-pass front-then-back).
    layer: u8,
    first_quad: u32,
    quads: u32,
    texture: TextureId,
    colour: u32,
    glint: Glint,
}

#[derive(Clone)]
struct CachedWorn {
    slim: bool,
    trims_rev: u64,
    assets_rev: u64,
    glint_active: bool,
    slots: [WornSlotKey; 4],
    parts: Vec<CachedArmourPart>,
    /// True when opaque leggings + boots provably enclose both inner legs and outer pants.
    legs_occluded: bool,
    /// True when opaque chestplate + leggings provably enclose inner body and outer jacket.
    torso_occluded: bool,
    has_wings: bool,
    custom_head: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PlayerPoseKey {
    slim: bool,
    crouching: bool,
    passenger: bool,
    spectator: bool,
    left_handed: bool,
    left_arm: u8,
    right_arm: u8,
    scale: u32,
    body: u32,
    x_rot: u32,
    y_rot: u32,
    walk_pos: u32,
    walk_speed: u32,
    swing: Option<(Swing, u32)>,
}

#[derive(Clone, Copy)]
struct CachedPlayerPose {
    key: PlayerPoseKey,
    local_stand: Affine,
    /// How the body is turned: a cape hangs from it.
    body: avatar::Limb,
    /// Entity-local transforms for `[head(1), body(2), right_leg(5), left_leg(6)]`.
    non_arm_limbs: [Affine; 4],
    /// Pre-`rotate_x` leg bases `[right_leg, left_leg]` for O(1) walking-only updates.
    leg_base: Option<[Affine; 2]>,
    /// Pre-bob `[right_arm, left_arm]` Euler turns.
    arm_base_turn: [[f32; 3]; 2],
    /// Extra Y offset applied to arms (`3.2` when crouching, else `0.0`).
    arm_add_y: f32,
    /// Where a swing has the `[right_arm, left_arm]` instead, sideways and forwards.
    arm_at: [Option<(f32, f32)>; 2],
}

impl CachedPlayerPose {
    /// The arms' places by the model, moved by a swing.
    fn arm_rest(&self, models: &ModelSet, slim: bool) -> [[f32; 3]; 2] {
        let mut rest = models.player_arm_rest(slim);
        for (rest, at) in rest.iter_mut().zip(self.arm_at) {
            if let Some((x, z)) = at {
                *rest = [x, rest[1], z];
            }
        }
        rest
    }
}

#[derive(Clone)]
struct HeldSlotKey {
    item: i32,
    count: i32,
    patch: Arc<ruthenium_protocol::item::ComponentPatch>,
    /// The stack picked in a bundle, which is not of the patch.
    picked: i32,
}

impl HeldSlotKey {
    #[inline]
    fn matches(&self, stack: &Stack) -> bool {
        self.item == stack.item
            && self.count == stack.count
            && self.picked == stack.bundle_selected()
            && (Arc::ptr_eq(&self.patch, &stack.patch) || self.patch == stack.patch)
    }

    fn from_stack(stack: &Stack) -> Self {
        Self {
            item: stack.item,
            count: stack.count,
            patch: Arc::clone(&stack.patch),
            picked: stack.bundle_selected(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct CachedHeldPart {
    batch: (u8, u32, u32),
    quads: u32,
    local: Affine,
    light_flags: u32,
    colour: u32,
    texture: TextureId,
    glint: Glint,
    source: u32,
}

struct CachedHeldHand {
    slot: HeldSlotKey,
    /// Its holder has a line out with it.
    cast: bool,
    left: bool,
    left_handed: bool,
    glint_active: bool,
    glint_item_ready: bool,
    assets_rev: u64,
    /// `Some(skins_rev)` only when the item is a head with a profile.
    skins_rev: Option<u64>,
    atlases: (Option<TextureId>, Option<TextureId>),
    /// `Some(local_time)` only when the item definition references `local_time`.
    local_time: Option<Option<LocalTime>>,
    block_animated: u128,
    /// `Some(local)` when all parts share one arm-local transform and are plan-eligible.
    plan_local: Option<Affine>,
    parts: Vec<CachedHeldPart>,
}

impl CachedHeldHand {
    /// Whether the plan of players has the same parts for both: a tool that wore a little
    /// is another stack, but no reason to make the plan anew.
    fn draws_as(&self, other: &CachedHeldHand) -> bool {
        self.plan_local == other.plan_local && self.parts == other.parts
    }
}

/// Whether players with an outline stay in the plan, their shapes drawn from its own
/// records (`outline.rs`): where those records are written as they lie in memory.
const PLAN_OUTLINES: bool = cfg!(target_endian = "little");

/// Number of `Affine` limb slots per player in [`PersistentPlayerPlan::limbs`]:
/// `0..6` player & armour limbs (armour sets `LIGHT_NEARER` in VS), `6..8` main/off-hand items.
const PLAYER_PLAN_LIMBS: usize = 8;

#[inline]
fn affine_bits_eq(a: &Affine, b: &Affine) -> bool {
    for r in 0..3 {
        for c in 0..4 {
            if a.0[r][c].to_bits() != b.0[r][c].to_bits() {
                return false;
            }
        }
    }
    true
}

#[inline]
fn held_arm_world(world_stand: Affine, arm: Affine, slim: bool, left: bool) -> Affine {
    let mut world_arm = arm;
    if slim {
        let dx = if left { -0.5 / 16.0 } else { 0.5 / 16.0 };
        for row in 0..3 {
            world_arm.0[row][3] += world_stand.0[row][0] * dx;
        }
    }
    world_arm
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PlayerAppearanceKey {
    body: TextureId,
    slim: bool,
    spectator: bool,
    parts_mask: u8,
    opaque_inners: u8,
    hurt: bool,
    /// `0` when wearing no armour, else `entry.worn_rev` (`>= 1`).
    worn_rev: u64,
    /// `0` when empty or not plan-eligible, else `entry.held_rev[hand]` (`>= 1`).
    held_rev: [u64; 2],
}

/// Brings `entry`'s pose up to how its player stands at this moment, for one that
/// `can_fast_pose` holds for. The pose is as old as the last call: `gather_players` draws
/// those the plan has without one, so whoever reads it for another reason asks first.
#[allow(clippy::too_many_arguments)]
fn settle_pose(
    entry: &mut PlayerCacheEntry,
    models: &ModelSet,
    rev_gen: &mut u64,
    e: &EntityRecord,
    r: &AvatarRecord,
    slim: bool,
    partial: f32,
    motion: f32,
    pitch: Option<f32>,
) {
    let leg_sc = 0.005_f32.sin_cos();
    let crouching = e.pose == ruthenium_sim::entity::pose::CROUCHING;
    let (body, y_rot, x_rot, walk_pos, walk_speed) = Figure::standing_angles(e, r, motion, pitch);
    let swing = avatar::swing_at(r, partial);
    let pose_key = PlayerPoseKey {
        slim,
        crouching,
        passenger: e.vehicle.is_some(),
        spectator: r.spectator,
        left_handed: r.left_handed,
        left_arm: r.left_arm as u8,
        right_arm: r.right_arm as u8,
        scale: r.scale.to_bits(),
        body: body.to_bits(),
        x_rot: x_rot.to_bits(),
        y_rot: y_rot.to_bits(),
        walk_pos: walk_pos.to_bits(),
        walk_speed: walk_speed.to_bits(),
        swing: swing.map(|(s, progress)| (s, progress.to_bits())),
    };
    if entry.pose.as_ref().is_none_or(|p| p.key != pose_key) {
        use ruthenium_sim::avatar::ArmPose;
        let walk_only_updated = if let Some(pose) = entry.pose.as_mut()
            && !pose_key.passenger
            && pose_key.swing.is_none()
            && pose.key.swing.is_none()
            && matches!(r.left_arm, ArmPose::Empty | ArmPose::Item)
            && matches!(r.right_arm, ArmPose::Empty | ArmPose::Item)
            && pose.key.slim == pose_key.slim
            && pose.key.crouching == pose_key.crouching
            && pose.key.passenger == pose_key.passenger
            && pose.key.spectator == pose_key.spectator
            && pose.key.left_handed == pose_key.left_handed
            && pose.key.left_arm == pose_key.left_arm
            && pose.key.right_arm == pose_key.right_arm
            && pose.key.scale == pose_key.scale
            && pose.key.body == pose_key.body
            && pose.key.x_rot == pose_key.x_rot
            && pose.key.y_rot == pose_key.y_rot
            && let Some(leg_base) = pose.leg_base
        {
            let stride = walk_pos * 0.6662;
            let c0 = ruthenium_javamath::mth::cos(f64::from(stride));
            let c1 = ruthenium_javamath::mth::cos(f64::from(stride + std::f32::consts::PI));
            let r_leg_x = c0 * 1.4 * walk_speed;
            let l_leg_x = c1 * 1.4 * walk_speed;
            let mut r_arm_x = c1 * 2.0 * walk_speed * 0.5;
            let mut l_arm_x = c0 * 2.0 * walk_speed * 0.5;
            if r.right_arm == ArmPose::Item {
                r_arm_x = r_arm_x * 0.5 - 0.314_159_27;
            }
            if r.left_arm == ArmPose::Item {
                l_arm_x = l_arm_x * 0.5 - 0.314_159_27;
            }
            if crouching {
                r_arm_x += 0.4;
                l_arm_x += 0.4;
            }
            pose.key.walk_pos = pose_key.walk_pos;
            pose.key.walk_speed = pose_key.walk_speed;
            pose.non_arm_limbs[2] = if r_leg_x != 0.0 {
                leg_base[0].rotate_x(r_leg_x)
            } else {
                leg_base[0]
            };
            pose.non_arm_limbs[3] = if l_leg_x != 0.0 {
                leg_base[1].rotate_x(l_leg_x)
            } else {
                leg_base[1]
            };
            pose.arm_base_turn = [[r_arm_x, 0.0, 0.0], [l_arm_x, 0.0, 0.0]];
            *rev_gen = rev_gen.wrapping_add(1);
            entry.pose_rev = *rev_gen;
            true
        } else {
            false
        };
        if !walk_only_updated {
            let (local_stand, limbs) = Figure::build_standing_unbobbed(
                e, r, body, y_rot, x_rot, walk_pos, walk_speed, swing,
            );
            let (non_arm_limbs, leg_base) =
                models.pose_player_non_arm_limbs(slim, local_stand, leg_sc, |limb, m| {
                    limbs.place_limb(limb, m)
                });
            *rev_gen = rev_gen.wrapping_add(1);
            entry.pose_rev = *rev_gen;
            entry.pose = Some(CachedPlayerPose {
                key: pose_key,
                local_stand,
                body: limbs.body,
                non_arm_limbs,
                leg_base,
                arm_base_turn: limbs.arm_base_turns(),
                arm_add_y: if crouching { 3.2 } else { 0.0 },
                arm_at: [limbs.right_arm.at, limbs.left_arm.at],
            });
        }
    }
}

/// Persistent settled nametag summary stored on [`PlayerCacheEntry`] so `sim_tick` frames
/// skip `add_name_with_hint` and `named_arena` probes via one `Arc::ptr_eq` check.
#[derive(Clone)]
struct CachedPlayerName {
    text: Arc<NameText>,
    offset: i32,
    named_rev: u64,
    slot: u32,
    newest: sign::Needs,
    has_below: bool,
    solid_len: [u16; 2],
    sheer_len: [u16; 2],
    solid_page: [u16; 2],
    sheer_page: [u16; 2],
}

/// Cached shadow pieces for a stationary player or entity on unchanged terrain/distance.
#[derive(Default)]
struct CachedShadowPieces {
    terrain_epoch: u64,
    terrain_stamp: u64,
    sky_darken: i32,
    pos_bits: [u64; 3],
    radius_bits: u32,
    power_bits: u32,
    ambient_bits: u32,
    pieces: Vec<Piece>,
}

/// Visible player metadata indexed by compact 8-byte `(f32, u32)` distance sort keys.
#[derive(Clone, Copy)]
struct VisiblePlayer {
    away: f64,
    idx: u32,
    partial: f32,
    motion: f32,
    here: [f64; 3],
    tick_slot: u32,
}

#[derive(Default)]
struct PlayerCacheEntry {
    cloth: Option<Box<cape::Cloth>>,
    skin: Option<(Arc<SkinSource>, u64, Look)>,
    worn: Option<CachedWorn>,
    worn_rev: u64,
    held: [Option<CachedHeldHand>; 2],
    held_rev: [u64; 2],
    pose: Option<CachedPlayerPose>,
    pose_rev: u64,
    appearance_key: Option<PlayerAppearanceKey>,
    appearance_rev: u64,
    /// Cached `(plan_gen, slot)` into `PersistentPlayerPlan` (avoids second hash lookup/frame).
    plan_slot: (u64, u32),
    name_slot: Option<(u64, u32)>,
    /// Persistent settled nametag metadata surviving across `sim_tick` snapshots.
    cached_name: Option<CachedPlayerName>,
    /// Cached `(terrain_epoch, terrain_stamp, eye_block, (block_light, sky_light))`.
    light_cache: Option<LightProbeCache>,
    /// Cached shadow pieces for stationary players (avoids 16 terrain probes/frame each).
    shadow_cache: Option<CachedShadowPieces>,
}

impl PlayerCacheEntry {
    /// `r`'s skin, if `key` was made from it and from what `r` wears as it is known now.
    /// Not so while its skin is on its way, nor in the frame that looked its armour up: it
    /// is not drawn from the plan then.
    fn look_of(
        &self,
        key: &PlayerAppearanceKey,
        r: &AvatarRecord,
        skins_rev: u64,
        any_worn: bool,
    ) -> Option<&Look> {
        let (skin, rev, look) = self.skin.as_ref()?;
        let worn_rev = if any_worn { self.worn_rev } else { 0 };
        (*rev == skins_rev && Arc::ptr_eq(skin, &r.skin) && key.worn_rev == worn_rev)
            .then_some(look)
    }
}

/// One compiled part in [`PersistentPlayerPlan`], already in final sequential `FrameData`
/// batch order (16 bytes/part).
#[repr(C)]
#[derive(Clone, Copy)]
struct PlayerPlanPart {
    /// Index into `PersistentPlayerPlan::limbs` (`player_idx * PLAYER_PLAN_LIMBS + slot`).
    limb_idx: u32,
    /// Index into `PersistentPlayerPlan::packed_lights` (`0..players.len()`).
    player_idx: u16,
    /// Bit 0 = hurt, bit 1 = `LIGHT_NEARER` (armour/trims shifted into GPU bit 28).
    flags: u16,
    colour: u32,
    texture: u32,
}

/// Cross-frame persistent batch plan for standing/walking fast-path players (`crowd`).
/// Eliminates per-frame `Instance` construction, `draw_order` hashing, and scatter/gather
/// across thousands of player skin, armour, trim, and held-item parts.
#[derive(Default)]
struct PersistentPlayerPlan {
    valid: bool,
    active_this_frame: bool,
    plan_gen: u64,
    skins_rev: u64,
    trims_rev: u64,
    held_assets_rev: u64,
    glint_active: bool,
    glint_item_ready: bool,
    hurt_armour: bool,
    split_textures: bool,
    /// `(entity_id, appearance_rev)` of each player in the compiled plan.
    players: Vec<(i32, u64)>,
    /// Number of players in `players` (stride between limb slots in SoA `limbs`).
    player_stride: usize,
    /// `entity_id -> player_idx` (`0..players.len()`).
    player_slots: FastMap<i32, u32>,
    /// Live limb transforms: `0..6*player_stride` in SoA order (`limb_slot * player_stride + player_idx`),
    /// followed by densely packed held-item limbs (`held_limb_slots[player_idx][hand]`).
    /// Sequential 48-byte stride within each batch run eliminates cache misses and trims ~20% WC upload.
    limbs: Vec<Affine>,
    /// Per-player dense indices into `limbs[6*player_stride..]` for `[main, off]` held items
    /// (`u32::MAX` when empty or not plan-eligible).
    held_limb_slots: Vec<[u32; 2]>,
    /// Cached `(from_bits, pose_rev)` per player so static non-arm limbs skip recomputation.
    limb_stamps: Vec<([u32; 3], u64)>,
    /// Live raw `record_light` per player (updated in `gather_players`, packed once per player in `draw_world_models`).
    raw_lights: Vec<u32>,
    /// Each player's outline colour as a record's ([`record_colour`]), or 0 for none: set
    /// in `gather_players` every frame, read by the outline's pass (`outline.rs`), which
    /// draws the plan's own parts for those that glow.
    outline: Vec<u32>,
    /// How many of `outline` are a colour this frame.
    glowing: u32,
    /// True whenever any `raw_lights` entry changed since `packed_lights` was built.
    raw_lights_dirty: bool,
    /// `lightmap_rev` `packed_lights` was built against.
    packed_lightmap_rev: u64,
    /// Scratch pre-packed lightmap RGB8 per player (`players.len()` entries).
    packed_lights: Vec<u32>,
    /// Compiled parts in final sequential `FrameData` batch order.
    parts: Vec<PlayerPlanPart>,
    /// Compiled sorted draw batches `(batch_key, run_start, run_len, meta, static_off, run_nearer)`.
    /// `static_off != u32::MAX` for unglinted non-arm runs pre-packed into `static_packed`;
    /// `run_nearer` is `0` (all !nearer), `0x1000_0000` (all nearer), or `1` (mixed).
    runs: Vec<(BatchKey, u32, u32, BatchMeta, u32, u32)>,
    /// Pre-packed 64-byte `MODEL_PART` records for static non-arm runs (copied via `memcpy`).
    static_packed: Vec<[u8; PART_BYTES]>,
    /// Set whenever any non-arm limb stamp or `packed_lights` changes.
    non_arm_dirty: bool,
    /// Consecutive clean frames without non-arm updates; `static_packed` is only populated once
    /// stationary (`>= 1`) so walking scenes never double-write through `static_packed`.
    clean_streak: u8,
    /// True iff `static_packed` currently holds up-to-date records matching `limbs` and `packed_lights`.
    static_valid: bool,
    /// True when at least one run in `runs` qualifies for GPU-side `PLAN_SSBO` (`ModelPlan*`).
    any_gpu_plan: bool,
    /// Total parts across runs that cannot use `PLAN_SSBO` (need 64-byte `FrameData` fallback; 0 in `crowd`).
    fallback_part_count: usize,
    used_glints: u8,
}

impl PersistentPlayerPlan {
    fn invalidate(&mut self) {
        self.valid = false;
        self.active_this_frame = false;
        self.player_stride = 0;
        self.raw_lights_dirty = true;
        self.non_arm_dirty = true;
        self.clean_streak = 0;
        self.static_valid = false;
        self.any_gpu_plan = false;
        self.fallback_part_count = 0;
        self.glowing = 0;
        self.outline.clear();
        self.players.clear();
        self.player_slots.clear();
        self.held_limb_slots.clear();
    }
}

/// Compact Pass-1 cull descriptor for one avatar in [`PlayerTickCache`] (pre-sorted nearest-first
/// in-place on tick rebuild for 100% sequential L1 streaming without `Box<AvatarRecord>` chases).
#[derive(Clone, Copy)]
struct TickCull {
    idx: u32,
    avatar_slot: u32,
    entity_id: i32,
    away_sq: f32,
    reach_base: f32,
    half_w: f32,
    height: f32,
    pos_stationary: bool,
    pos: [f64; 3],
    block_pos: [i32; 3],
    sec_key: [i32; 3],
}

const TA_ON_FIRE: u8 = 1 << 0;
const TA_CROUCHING: u8 = 1 << 1;
const TA_SPECTATOR: u8 = 1 << 2;
const TA_LEFT_HANDED: u8 = 1 << 3;
const TA_ARM_DEFAULT: u8 = 1 << 4;
const TA_HAS_NAME: u8 = 1 << 5;
const TA_NO_EXTRA: u8 = 1 << 6;

/// Per-avatar metadata cached across sub-tick frames sharing one immutable `Arc<Vec<EntityRecord>>`.
#[derive(Clone, Copy)]
struct TickAvatar {
    entity_id: i32,
    cache_idx: u32,
    age: i32,
    scale: f32,
    height: f32,
    eye_height: f32,
    flags: u8,
    /// Bit 0 = `right_arm == ArmPose::Item`, bit 1 = `left_arm == ArmPose::Item`.
    arm_is_item: u8,
    pos_stationary: bool,
    angles_stationary: bool,
    /// True when alive, not riding or swinging, and arms are `Empty | Item` (allows closed-form
    /// zero-`Box<AvatarRecord>` standing/walking/turning updates on sub-tick frames).
    can_direct_stand: bool,
    body_rot: (f32, f32),
    head_rot: (f32, f32),
    x_rot_pair: (f32, f32),
    walk_position: f32,
    walk_speed: (f32, f32),
    eye_block_stationary: [i32; 3],
    can_fast_pose_base: bool,
    any_worn: bool,
    /// Set once skin, worn, held, and appearance are settled & validated for this tick snapshot.
    meta_settled: bool,
    /// Set once `angles_stationary` and `entry.pose` is validated for this tick snapshot.
    pose_settled: bool,
    look: Option<Look>,
    can_fast_pose: bool,
    can_plan: bool,
    /// The outline's colour as a record's ([`record_colour`]), or 0 for none.
    outline: u32,
    held_valid: [bool; 2],
    held_rev_key: [u64; 2],
    /// Fast-path cached nametag metadata when non-obfuscated and glyph pages have arrived.
    name_settled: bool,
    name_rev: u64,
    name_slot: u32,
    name_newest: sign::Needs,
    name_distance_sq: f64,
    name_below_distance_sq: f64,
    name_discrete: bool,
    name_has_below: bool,
    name_solid_len: [u16; 2],
    name_sheer_len: [u16; 2],
    name_solid_page: [u16; 2],
    name_sheer_page: [u16; 2],
}

/// Sub-tick entity partition and per-avatar metadata cache keyed by `Weak<Vec<EntityRecord>>`.
#[derive(Default)]
struct PlayerTickCache {
    entities: std::sync::Weak<Vec<EntityRecord>>,
    entities_len: usize,
    camera_hidden: Option<i32>,
    own_entity_id: i32,
    skins_rev: u64,
    trims_rev: u64,
    held_assets_rev: u64,
    glint_active: bool,
    glint_item_ready: bool,
    hurt_armour: bool,
    split_textures: bool,
    atlases: (Option<TextureId>, Option<TextureId>),
    skins_under_cap: bool,
    trims_under_cap: bool,
    local_time: Option<LocalTime>,
    player_cache_rev: u64,
    nametag_own: bool,
    cull: Vec<TickCull>,
    prev_cull: Vec<(i32, u32)>,
    avatars: Vec<TickAvatar>,
}

impl PlayerTickCache {
    fn invalidate(&mut self) {
        self.entities = std::sync::Weak::new();
        self.entities_len = 0;
        self.cull.clear();
        self.prev_cull.clear();
        self.avatars.clear();
    }
}

/// Compact descriptor for a settled scale-1 `CENTER` text display (e.g. `crowd` holograms)
/// so sub-tick frames emit `DisplayTextRun` without dereferencing `Arc<DisplayState>` or
/// `display_laid_arena` (and without touching `frame.entities[idx]` when stationary).
#[derive(Clone, Copy)]
struct TickTextDisplay {
    entity_id: i32,
    pos: [f64; 3],
    reach_sq_base: f64,
    half_w: f64,
    height: f64,
    eye_height: f32,
    no_cull: bool,
    on_fire: bool,
    translation: [f32; 3],
    has_tr: bool,
    brightness: i32,
    see_through: bool,
    tx: f32,
    ty: f32,
    opacity: u8,
    has_bg: bool,
    newest: sign::Needs,
    glyphs_ptr: usize,
    glyphs_len: u32,
    single_page: Option<u32>,
    text_single_page: Option<u32>,
}

/// Per-non-avatar entity metadata cached across sub-tick frames sharing one `Arc<Vec<EntityRecord>>`.
#[derive(Clone, Copy)]
struct TickEntity {
    idx: u32,
    entity_id: i32,
    pos_stationary: bool,
    block_pos: [i32; 3],
    sec_key: [i32; 3],
    eye_block: [i32; 3],
    display_slot: u32,
    /// Index into `EntityTickCache::text_displays` when settled scale-1 `CENTER` text display (`u32::MAX` otherwise).
    text_idx: u32,
    display_settled: bool,
    display_simple_center: bool,
    light_cache: Option<LightProbeCache>,
}

/// Sub-tick non-avatar entity cache keyed by `Weak<Vec<EntityRecord>>` (mirrors `PlayerTickCache`).
#[derive(Default)]
struct EntityTickCache {
    entities: std::sync::Weak<Vec<EntityRecord>>,
    entities_len: usize,
    camera_hidden: Option<i32>,
    display_rev: u64,
    text_background_bits: u32,
    items: Vec<TickEntity>,
    text_displays: Vec<TickTextDisplay>,
    /// Previous `(entity_id, display_slot)` sequence for O(1) slot resolution on tick rebuilds.
    prev_display_slots: Vec<(i32, u32)>,
}

impl EntityTickCache {
    fn invalidate(&mut self) {
        self.entities = std::sync::Weak::new();
        self.entities_len = 0;
        self.items.clear();
        self.text_displays.clear();
        self.prev_display_slots.clear();
    }
}

/// Cached resolved parts and scatter layout for a dropped `Look::Item` entity.
struct CachedDroppedItem {
    slot: HeldSlotKey,
    assets_rev: u64,
    skins_rev: u64,
    atlases: (Option<TextureId>, Option<TextureId>),
    glint_item_ready: bool,
    local_time: Option<Option<LocalTime>>,
    lowest: [f32; 3],
    highest: [f32; 3],
    places: [[f32; 3]; 5],
    place_count: u8,
    /// The points of its model that can be its lowest as it tumbles
    /// ([`BlockEntityRenderer::ground_outline`]).
    outline: Box<[[f32; 3]]>,
    block_animated: u128,
    parts: Vec<CachedHeldPart>,
}

/// Cached resolved parts for a static `ItemFrame`'s displayed item (`ItemContext::Fixed`).
struct CachedItemFrame {
    slot: HeldSlotKey,
    assets_rev: u64,
    skins_rev: u64,
    atlases: (Option<TextureId>, Option<TextureId>),
    glint_item_ready: bool,
    local_time: Option<Option<LocalTime>>,
    block_animated: u128,
    parts: Vec<CachedHeldPart>,
}

/// Cached resolved parts for a static `ArmorStand` (stand body + worn + head + held, local to `at`).
struct CachedArmourStand {
    small: bool,
    seen: bool,
    yaw_bits: u32,
    pose_bits: [[u32; 3]; 6],
    show_arms: bool,
    no_base_plate: bool,
    worn: [WornSlotKey; 4],
    /// What is on its head in full: a head's profile and an item's model show there.
    head: HeldSlotKey,
    held: [HeldSlotKey; 2],
    assets_rev: u64,
    trims_rev: u64,
    skins_rev: u64,
    atlases: (Option<TextureId>, Option<TextureId>),
    glint_active: bool,
    glint_item_ready: bool,
    local_time: Option<Option<LocalTime>>,
    block_animated: u128,
    parts: Vec<CachedHeldPart>,
}

/// One static or waving-banner part in [`PersistentBlockPlan`], in final `FrameData` batch order.
#[derive(Clone, Copy)]
struct BlockPlanPart {
    /// `u32::MAX` for static parts (transform in `static_xforms[xform_idx]`), else index into `banner_xforms`.
    banner_idx: u32,
    xform_idx: u32,
    light: u32,
    colour: u32,
    texture: u32,
}

#[derive(Clone, Copy)]
struct BlockPlanBanner {
    pos: [i32; 3],
    /// Precomputed `pos[0]*7 + pos[1]*9 + pos[2]*13` for O(1) 100-bucket banner phase LUT.
    phase_place: i32,
    /// Precomputed `b.outer.translate(pivot)`.
    outer_pivot: Affine,
}

#[derive(Clone, Copy)]
struct BlockPlanStaticXform {
    pos: [i32; 3],
    local: Affine,
}

/// Cross-frame persistent batch plan for cached block-entity sections (`blocks`).
/// Pre-compiles static chests/shulkers/skulls/poles and waving banners into sorted batch
/// runs and pre-packs static 64-byte `MODEL_PART` records for direct `memcpy` into `FrameData`.
#[derive(Default)]
struct PersistentBlockPlan {
    valid: bool,
    active_this_frame: bool,
    split_textures: bool,
    all_sections_fully_visible: bool,
    /// `(sec_origin, section, all_visible)` the plan was made of. The sections are kept, so
    /// that a later one is never taken for one of them by lying where it lay.
    sections: Vec<([i32; 3], Arc<CachedSection>, bool)>,
    cached_view: Option<View>,
    cached_camera: [f64; 3],
    /// Sections visited during this frame's `gather_cached` calls (cleared in `begin()`).
    frame_sections: Vec<([i32; 3], Arc<CachedSection>, bool)>,
    frame_game_time: i64,
    frame_partial: f32,
    frame_camera: [f64; 3],
    frame_view: Option<View>,
    /// Number of block entities accounted for by this plan (for `stats.drawn`).
    drawn_blocks: u32,
    /// Static part transforms (indexed by `BlockPlanPart::xform_idx`).
    static_xforms: Vec<BlockPlanStaticXform>,
    /// Waving banners (updated each frame into `banner_xforms`).
    banners: Vec<BlockPlanBanner>,
    banner_xforms: Vec<Affine>,
    /// All compiled parts in final sequential `FrameData` batch order.
    parts: Vec<BlockPlanPart>,
    /// Pre-packed lightmap RGB8 per `BlockPlanPart` (rebuilt only when `packed_lightmap_rev` changes).
    packed_lights: Vec<u32>,
    packed_lightmap_rev: u64,
    /// `(batch_key, run_start, run_len, meta, static_off)`.
    /// `static_off < u32::MAX - 1`: pure-static run (offset into `static_packed`);
    /// `u32::MAX - 1`: pure-banner run; `u32::MAX`: mixed static+banner run.
    runs: Vec<(BatchKey, u32, u32, BatchMeta, u32)>,
    /// Pre-packed 64-byte `MODEL_PART` records for all static runs (valid when `static_valid` holds).
    static_packed: Vec<[u8; PART_BYTES]>,
    packed_stamp: Option<([i32; 3], [u32; 3], u64)>,
    static_valid: bool,
    /// Per-block visibility bitmask across `!all_visible` sections (avoids rebuilding the plan
    /// on yaw-spin frames where no block entity crossed a frustum edge).
    vis_bits: Vec<u64>,
    vis_bits_scratch: Vec<u64>,
    /// Reusable rebuild scratch vectors (zero heap allocations when plan rebuilds).
    temp_instances: Vec<Instance>,
    temp_parts: Vec<BlockPlanPart>,
    used_glints: u8,
}

impl PersistentBlockPlan {
    fn invalidate(&mut self) {
        self.valid = false;
        self.active_this_frame = false;
        self.sections.clear();
        self.packed_stamp = None;
        self.static_valid = false;
        self.vis_bits.clear();
    }
}

#[inline]
fn add_world_translation(mut t: Affine, from: [f32; 3]) -> Affine {
    t.0[0][3] += from[0];
    t.0[1][3] += from[1];
    t.0[2][3] += from[2];
    t
}

#[inline]
fn compute_player_arms(
    world_stand: Affine,
    pose: &CachedPlayerPose,
    r: &AvatarRecord,
    arm_rest: [[f32; 3]; 2],
    (bob_x, bob_z, bob_sx, bob_cx, bob_sz, bob_cz): (f32, f32, f32, f32, f32, f32),
    local_cache: Option<(Affine, Affine)>,
) -> (Affine, Affine) {
    use ruthenium_sim::avatar::ArmPose;
    let r_base = pose.arm_base_turn[0];
    let r_arm = if r_base == [0.0; 3] && r.right_arm != ArmPose::Spyglass {
        if let Some((local_r, _)) = local_cache {
            world_stand.then_y_stand(local_r)
        } else {
            world_stand
                .translate([
                    arm_rest[0][0] / 16.0,
                    (arm_rest[0][1] + pose.arm_add_y) / 16.0,
                    arm_rest[0][2] / 16.0,
                ])
                .rotate_z_sc(bob_sz, bob_cz)
                .rotate_x_sc(bob_sx, bob_cx)
        }
    } else if r_base[1] == 0.0 && r_base[2] == 0.0 && r.right_arm != ArmPose::Spyglass {
        world_stand
            .translate([
                arm_rest[0][0] / 16.0,
                (arm_rest[0][1] + pose.arm_add_y) / 16.0,
                arm_rest[0][2] / 16.0,
            ])
            .rotate_z_sc(bob_sz, bob_cz)
            .rotate_x(r_base[0] + bob_x)
    } else {
        let mut r_turn = r_base;
        if r.right_arm != ArmPose::Spyglass {
            r_turn[0] += bob_x;
            r_turn[2] += bob_z;
        }
        let r_moved = Moved {
            position: [
                arm_rest[0][0],
                arm_rest[0][1] + pose.arm_add_y,
                arm_rest[0][2],
            ],
            rotation: r_turn,
            scale: [1.0; 3],
            skip_draw: false,
            then: Affine::IDENTITY,
        };
        r_moved.on(world_stand)
    };
    let l_base = pose.arm_base_turn[1];
    let l_arm = if l_base == [0.0; 3] && r.left_arm != ArmPose::Spyglass {
        if let Some((_, local_l)) = local_cache {
            world_stand.then_y_stand(local_l)
        } else {
            world_stand
                .translate([
                    arm_rest[1][0] / 16.0,
                    (arm_rest[1][1] + pose.arm_add_y) / 16.0,
                    arm_rest[1][2] / 16.0,
                ])
                .rotate_z_sc(-bob_sz, bob_cz)
                .rotate_x_sc(-bob_sx, bob_cx)
        }
    } else if l_base[1] == 0.0 && l_base[2] == 0.0 && r.left_arm != ArmPose::Spyglass {
        world_stand
            .translate([
                arm_rest[1][0] / 16.0,
                (arm_rest[1][1] + pose.arm_add_y) / 16.0,
                arm_rest[1][2] / 16.0,
            ])
            .rotate_z_sc(-bob_sz, bob_cz)
            .rotate_x(l_base[0] - bob_x)
    } else {
        let mut l_turn = l_base;
        if r.left_arm != ArmPose::Spyglass {
            l_turn[0] -= bob_x;
            l_turn[2] -= bob_z;
        }
        let l_moved = Moved {
            position: [
                arm_rest[1][0],
                arm_rest[1][1] + pose.arm_add_y,
                arm_rest[1][2],
            ],
            rotation: l_turn,
            scale: [1.0; 3],
            skip_draw: false,
            then: Affine::IDENTITY,
        };
        l_moved.on(world_stand)
    };
    (r_arm, l_arm)
}

/// See the module docs.
pub(crate) struct BlockEntityRenderer {
    gpu: Arc<Gpu>,
    pool: BufferPool,
    range: RangeHandle,
    /// The vertices until they are staged, and their upload after.
    bytes: Vec<u8>,
    upload: Option<UploadTicket>,
    ready: bool,
    models: ModelSet,
    mob_cache: mobs::MobLayerCache,
    textures: FastMap<String, TextureId>,
    /// Mob pictures kept CPU-side until a mob using them is gathered (tests/specials).
    pub(super) mob_textures_waiting: HashMap<String, SkyImage>,
    pub(super) mob_textures_wanted: std::cell::RefCell<Vec<String>>,
    /// Counts what was gathered without something still on its way
    /// ([`Self::note_unsettled`]).
    pub(super) unsettled: std::cell::Cell<u64>,
    pub(super) mob_textures_missing: std::collections::HashSet<String>,
    pub(super) resources: Option<Arc<ruthenium_assets::Resources>>,
    villager_hats: HashMap<String, VillagerHat>,
    villager_clothes_cache: FastMap<(bool, bool, i32, i32, u8), CachedVillagerClothes>,
    chests: ChestTextures,
    shulkers: Vec<Option<(TextureId, bool)>>,
    /// By [`SKULLS`] order: `(texture, opaque)`.
    skulls: Vec<Option<(TextureId, bool)>>,
    /// The resting parts of a state in its block's space.
    resting: FastMap<u32, Vec<PartDraw>>,
    /// Per-section pre-resolved block-entity descriptors for fast steady-frame gathering.
    section_cache: FastMap<SectionKey, Arc<CachedSection>>,
    patterns: FastMap<[i32; 3], Patterns>,
    /// The patterns of the banner being gathered ([`Self::read_patterns`]).
    banner_layers: Vec<(TextureId, u32)>,
    /// The pictures of a banner's cloth and of its ground, once looked up.
    banner_pictures: Option<[Option<TextureId>; 2]>,
    /// True when `banner/base` has `alpha == 255` across every flag UV texel so the dyed
    /// ground overwrites `banner/banner_base` completely and can render in one `SOLID` pass.
    banner_base_opaque: bool,
    font: Font,
    alt_font: Font,
    lang: Arc<HashMap<String, String>>,
    pages: GlyphPages,
    signs: FastMap<[i32; 3], u32>,
    sign_arena: Vec<Sign>,
    sign_rev: u64,
    sign_glyph_buf: CachedGlyphBuf,
    heads: FastMap<[i32; 3], Head>,
    /// The skins' sources of the profiles of heads that are items, by where the profile
    /// is (kept, so that no other takes its place): one source for as long as it is drawn.
    item_heads: FastMap<usize, (Arc<ResolvableProfile>, Arc<SkinSource>)>,
    skins: Skins,
    names: FastMap<i32, u32>,
    named_arena: Vec<Named>,
    /// Monotonic revision bumped whenever `named_arena` changes so cached player name slots and glyph buffers invalidate.
    named_rev: u64,
    name_glyph_buf: CachedGlyphBuf,
    name_runs: Vec<NameRun>,
    /// Shared per-frame 3×3 billboard basis and base Y offset for all nametags.
    pub(super) name_basis: ([[f32; 3]; 3], f32),
    /// Generation and active count for `Named::stable_rank` (zero-`FastMap` stable glyph-buffer
    /// layout seeded from initial back-to-front order).
    name_rank_gen: u32,
    name_rank_count: usize,
    /// Linear `(entity_id, line)` sequence matching `name_glyph_buf`'s layout order (0 `FastMap`
    /// probes on steady frames).
    name_stable_ids: Vec<(i32, u8)>,
    /// Persistent initial-back-to-front layout rank `entity_id -> rank` for opaque+bg split
    /// `TextDisplay` background quads so `DisplayTextBg` collapses to 1 instanced draw when order holds.
    display_bg_rank: FastMap<i32, u32>,
    /// Cached input `entity_id` order and rank-sorted permutation for `draw_display_texts`
    /// (0 `FastMap` probes and 0 sorts on steady frames).
    display_bg_in_ids: Vec<i32>,
    display_bg_perm: Vec<u32>,
    display_bg_scratch: Vec<usize>,
    /// Per-player appearance, worn armour, static limb pose, and name-slot cache (dense arena).
    player_cache_arena: Vec<PlayerCacheEntry>,
    player_cache_by_id: FastMap<i32, u32>,
    player_cache_rev: u64,
    player_tick: PlayerTickCache,
    player_rev_gen: u64,
    player_plan: PersistentPlayerPlan,
    player_plan_buf: CachedPlanBuf,
    /// Where in this frame's `FrameData` the outline's pass put the plan's limbs, in
    /// words, if it drew from them: the world's pass reads them there.
    plan_limbs_at: Option<u32>,
    block_plan: PersistentBlockPlan,
    /// Scratch vectors reused by `rebuild_player_plan_or_emit` (zero per-rebuild allocations).
    plan_temp_instances: Vec<Instance>,
    plan_temp_meta: Vec<(u8, u16)>,
    plan_temp_limbs: Vec<[Affine; PLAYER_PLAN_LIMBS]>,
    /// Sub-tick non-avatar entity cache and static item-frame / armour-stand / shadow caches.
    entity_tick: EntityTickCache,
    cached_item_frames: FastMap<i32, CachedItemFrame>,
    cached_dropped_items: FastMap<i32, CachedDroppedItem>,
    cached_stands: FastMap<i32, CachedArmourStand>,
    entity_shadows: FastMap<i32, CachedShadowPieces>,
    /// Maximum camera-to-player distance (plus margin) gathered into `player_plan` this frame.
    player_plan_max_dist: f32,
    /// Indices into `frame.entities` of non-avatar entities collected during `gather_players`,
    /// paired with `(ptr, len)` of the slice so `gather_entities` skips all avatar records.
    pub(super) non_avatar_entities: Vec<u32>,
    pub(super) non_avatar_slice: (usize, usize),
    /// What [`Self::draw`] leaves for [`Self::draw_over`]: the names seen through walls,
    /// as their draw's base push constants, base glyph word offset and per-page runs
    /// `(texture_index, first_glyph_index, glyph_count)`.
    over: Option<DeferredTextDraw>,
    equipment: EquipmentSet,
    /// The pictures of trims and the palettes, as the pack has them.
    trim_bases: HashMap<String, (SkyImage, Option<String>)>,
    palettes: HashMap<String, Vec<u8>>,
    /// The trims' pictures in their palettes, as far as they were asked for: nothing for
    /// one that is asked for and not made yet, or cannot be.
    trims: TrimCache<TrimKey, TextureId>,
    /// A trim too large to colour in one frame, being coloured a share a frame.
    trim_colouring: Option<Colouring<TrimKey>>,
    /// The trims put on the GPU by the last frame: a cell that is written again shows its
    /// old picture in the frame that writes it, so they are drawn from the next one.
    trims_put: Vec<(TrimKey, TextureId)>,
    /// Pre-analyzed per-piece/per-limb alpha summaries for armour and trim textures.
    armour_alphas: FastMap<TextureId, ArmourTextureAlpha>,
    /// The pictures of each equipment asset's layers, on the body and on the legs, once
    /// it has been worn.
    worn_pictures: [FastMap<String, Vec<Option<TextureId>>>; 2],
    /// Pointer-keyed cache of resolved humanoid/leggings armour layers (`Arc<str>` kept alive
    /// so pointer addresses remain valid until cleared on reload).
    worn_assets: FastMap<usize, (Arc<str>, Option<WornAsset>)>,
    /// Which picture a trim has on an armour (by where the two are, and whether on the
    /// legs), if it has one, plus its resolved `TextureId` once uploaded and while `trims`
    /// has not evicted (`trim_keys_rev`). Both Arcs are kept alive so pointer addresses cannot be reused.
    trim_keys: FastMap<TrimPlace, TrimKeyEntry>,
    trim_keys_rev: u64,
    /// What a worn thing is drawn with, while it is being added.
    worn: Vec<(TextureId, u32)>,
    glint_pictures: [Option<TextureId>; 2],
    started: std::time::Instant,
    /// The share of the level's day that has passed, in 24 bits
    /// ([`Self::portal_set_time`]).
    portal_time: u32,
    /// The glint's strength and speed, as the options have them.
    gui_glint_options: GlintOptions,
    /// Where a shield's picture is in the game's atlas of them.
    gui_glint_shield: Option<[f32; 4]>,
    items: Option<ItemModels>,
    item_atlas: Option<TextureId>,
    /// The items' atlas until its upload has been started.
    item_atlas_waiting: Option<SkyImage>,
    painting_sprites: HashMap<String, [f32; 4]>,
    painting_missing: [f32; 4],
    painting_atlas: Option<TextureId>,
    paintings_build: PaintingsBuild,
    painting_atlas_waiting: Option<SkyImage>,
    pub(super) want_painting_atlas: bool,
    painting_atlas_failed: bool,
    /// The vertices of the items' models that have been held, and where each is.
    item_pool: BufferPool,
    item_ranges: FastMap<u32, ItemRange>,
    items_wanted: Vec<u32>,
    items_copied: Vec<u32>,
    /// Frames staged so far: what says when an item's model was last drawn.
    items_clock: u32,
    /// Whether an item's model found no room, and when room was last looked for.
    items_short: bool,
    items_swept: u32,
    /// Blocks' models made into items' (primed TNT, falling blocks), by the number they
    /// are kept under among the items' models; and those numbers by the parts they are
    /// made of. One is kept for as long as its vertices are, and no number is given twice:
    /// what still names one that has gone draws nothing, not another block.
    block_meshes: FastMap<u32, Arc<ItemMesh>>,
    block_mesh_ids: FastMap<u64, u32>,
    block_meshes_made: u32,
    shadow_picture: Option<TextureId>,
    show_shadows: bool,
    /// Whether enchanting tables' books are drawn (`--table-book`).
    enchant_book_shown: bool,
    /// The Item Physics module: dropped items tumble and come to rest on a side.
    item_physics: bool,
    /// How strongly they tumble (1: as made), each one's tumble by its entity, and the
    /// mark of the last gathering, which the tumbles of entities still there carry.
    item_physics_tumble: f32,
    cape_physics: Option<CapePhysics>,
    tumbles: HashMap<i32, tumble::Tumble>,
    tumble_mark: u32,
    shadows: Vec<ShadowRun>,
    pieces: Vec<Piece>,
    /// What is drawn from back to front: how far it is, and where its instances are.
    sorted: Vec<(f32, std::ops::Range<usize>)>,
    runs: Vec<SignRun>,
    /// State of the numbers obfuscated text is picked by.
    random: u64,
    instances: Vec<Instance>,
    /// The order they were last drawn in (`draw_order`): kept for its room.
    drawn: Vec<u32>,
    draw_order: DrawOrder,
    batch_runs: Vec<BatchRun>,
    /// Reusable scratch buffers for MDI glyph reordering in `draw_names` / `draw_display_texts`.
    display_run_indices: Vec<usize>,
    glyph_stable: Vec<usize>,
    glyph_stable_pos: Vec<usize>,
    glyph_over_pos: Vec<usize>,
    glyph_draw_order: Vec<(f32, i32, usize)>,
    glyph_tex_runs: Vec<(u32, usize, u32)>,
    glyph_groups: Vec<(u32, u64, u32)>,
    /// Whether the GPU supports `multi_draw_indirect && draw_indirect_first_instance`.
    indirect: bool,
    /// Split opaque/cutout model batches by texture on integrated GPUs where
    /// `nonuniformEXT` waterfalls cost far more than extra draw calls.
    split_model_textures: bool,
    /// Whether the texture table is the fixed one (`TextureTablePath::Fixed`).
    fixed_table: bool,
    /// Whether the texture table has few slots (`TextureTable::few_slots`): pictures are
    /// made when they are first drawn, and go again ([`room`]).
    few_slots: bool,
    room: room::Room,
    /// A small table's last slots were kept back from a picture made on demand: said once.
    kept_back_said: bool,
    /// Low quality tier: skip second-pass back-faces on worn armour (`ModelCutoutBacks`).
    cull_model_backs: bool,
    /// Scratch indirect draw commands (`VkDrawIndexedIndirectCommand`, 5 × u32) for `draw_models_in`.
    indirect_cmds: Vec<[u32; 5]>,
    /// Visible players sorted nearest-first in `gather_players` via compact 8-byte keys
    /// `(away_f32, visible_idx)` indexing `player_visible`.
    player_order: Vec<(f32, u32)>,
    player_visible: Vec<VisiblePlayer>,
    /// Where the parts of entities with an outline begin and end: from each mark's
    /// instance on, the outline's colour (`0xRRGGBB`), or none.
    outline_marks: Vec<(usize, Option<u32>)>,
    /// The frame's parts with an outline, listed for their draws, and what is kept of
    /// their vertices from frame to frame.
    outlines: outline::Outlines,
    /// Dynamic per-corner lit quads (end crystal beams, smoothly lit falling blocks,
    /// conduits' wind, beacons' beams).
    lit_quads: [Vec<LitQuad>; LIT_PIPELINES.len()],
    /// Which way the camera looks, has to its right and has above it
    /// ([`Self::set_camera_axes`]).
    camera_axes: [[f32; 3]; 3],
    /// How many frames the pictures of conduits' wind have, by their textures.
    wind_frames: HashMap<TextureId, u32>,
    /// The lightning bolts' quads, from the camera ([`lightning::bolt_quads`]).
    bolt_quads: Vec<[[f32; 3]; 4]>,
    /// World-space screen-width lines (fishing hook lines).
    world_lines: Vec<WorldLine>,
    /// Gathered `TextDisplay` runs for this frame, and the see-through draw deferred to
    /// [`Self::draw_over`].
    display_texts: Vec<DisplayTextRun>,
    /// The text displays' texts as last laid out, mapped from entity id to arena slot.
    display_laid: FastMap<i32, u32>,
    display_laid_arena: Vec<LaidDisplayText>,
    display_rev: u64,
    display_glyph_buf: CachedGlyphBuf,
    /// The maps in item frames.
    maps: maps::FramedMaps,
    over_displays: Option<DeferredTextDraw>,
    /// The boats' water patches, drawn apart.
    water_mask: Option<WaterMask>,
    /// The player's own hands, which are drawn over the whole world: their parts, and
    /// what of them is drawn from back to front.
    hand: Vec<Instance>,
    hand_sorted: Vec<(f32, std::ops::Range<usize>)>,
    /// First-person fire overlay quads drawn in eye space over the hands.
    hand_fire: Vec<LitQuad>,
    /// First-person overlay adjustments (low fire, low shield, totem pop scale).
    overlay_tweaks: OverlayTweaks,
    /// Entity hurt flash tint written into model `WORLD` records (packed ABGR).
    hurt_colour: u32,
    /// Whether worn armour flashes along with a hurt entity.
    hurt_armour: bool,
    /// How names over heads are drawn (the Nametags module), and Nick Hider's swap of
    /// the player's own name in them and in text displays.
    nametag_style: nametag::NametagStyle,
    /// How dark the default ground behind text displays is, 0 to 1.
    text_background: f32,
    nick: Option<ruthenium_protocol::text::nick::NickSwap>,
    /// The item a totem's pop holds up, drawn over the hands in the eye's own space: its
    /// parts, what of them is drawn from back to front, and the view it is seen with.
    activation: Vec<Instance>,
    activation_sorted: Vec<(f32, std::ops::Range<usize>)>,
    activation_view: Option<View>,
    /// The items a GUI shows, drawn over everything with a view and lights of their own:
    /// the flat ones, and those lit from the side as blocks are.
    gui: [Vec<Instance>; 2],
    parts: Vec<PartDraw>,
    /// Item Physics: the points of the last stack's ground model, all and a flat
    /// picture's edges (`ground_bounds`).
    ground_points: [Vec<[f32; 3]>; 2],
    christmas: bool,
    /// Cached wall-clock local time (`LocalTime.java`: refreshed once per second).
    local_time: Option<LocalTime>,
    local_time_at: std::time::Instant,
    /// The level as items' definitions ask about it (taken out while one is read), and who
    /// has the stacks drawn next.
    item_world: Option<Box<ItemWorld>>,
    owner: Option<Owner>,
    /// Bitmask of animated block-atlas sprite indices referenced by gathered models/items.
    pub(super) active_block_animated: u128,
    /// The world's flames as last gathered, for those a GUI shows.
    flames: Option<flames::Flames>,
    /// CPU copy of the active 16×16 lightmap (`0x00BB_GGRR`, indexed by `(sky << 4) | block`)
    /// so `model.vert`, `model_fast_vert.glsl`, and `sign_vert.glsl` skip per-vertex
    /// `textureLod(lightmap)` fetches.
    lightmap_rgb: [u32; 256],
    lightmap_rev: u64,
    /// Bumped whenever item meshes, the item atlas, or lazy textures become ready.
    held_assets_rev: u64,
    /// Set when `Arrival::NextFrame` textures are staged so `begin()` refreshes caches on
    /// the frame those textures actually become ready.
    pending_texture_arrival: bool,
    stats: BlockEntityStats,
}

impl std::fmt::Debug for BlockEntityRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlockEntityRenderer")
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

/// 0xRRGGBB as a record's colour: red in the low byte, opaque.
pub(super) fn record_colour(rgb: u32) -> u32 {
    0xFF00_0000 | (rgb & 0xFF) << 16 | rgb & 0xFF00 | rgb >> 16 & 0xFF
}

/// A block's light as a record's, from its levels.
fn record_light(block: u8, sky: u8) -> u32 {
    u32::from(block) << 4 | u32::from(sky) << 12
}

/// The patterns a banner's data lists: the pattern's id (or the picture it names itself)
/// and the dye.
fn listed_patterns(tag: &nbt::Tag) -> impl Iterator<Item = (&str, u8)> {
    tag.as_compound()
        .map_or(&[][..], |c| c.list("patterns"))
        .iter()
        .filter_map(|layer| {
            let layer = layer.as_compound()?;
            let pattern = layer
                .string("pattern")
                .or_else(|| layer.get("pattern")?.as_compound()?.string("asset_id"))?;
            Some((pattern, place::dye(layer.string("color")?)?))
        })
        .take(MAX_PATTERNS)
}

/// The picture of a pattern id, below `textures/entity`.
/// Short, as [`equipment::under`] makes it: a pattern of a pack's own namespace has its
/// picture there (`Sheets.getBannerSprite`: `assetId.withPrefix("entity/banner/")`).
fn pattern_texture(id: &str) -> String {
    equipment::under(BANNER_DIR, id)
}

/// The pictures of a set of assets, on the GPU.
pub(crate) struct Pictures {
    ids: FastMap<String, TextureId>,
    armour_alphas: FastMap<TextureId, ArmourTextureAlpha>,
    chests: ChestTextures,
    shulkers: Vec<Option<(TextureId, bool)>>,
    /// By [`SKULLS`] order: `(texture, opaque)`.
    skulls: Vec<Option<(TextureId, bool)>>,
    default_skins: [Option<(TextureId, SkinAlpha)>; DEFAULT_SKINS],
    shadow: Option<TextureId>,
    glints: [Option<TextureId>; 2],
    banner_base_opaque: bool,
    /// On a texture table of few slots (`TextureTable::few_slots`): none of the pictures
    /// below `textures/entity` was made. Each is made when it is first wanted, as a mob's is
    /// ([`BlockEntityRenderer::place_core_picture`]).
    on_demand: bool,
}

/// Slots of a small texture table that pictures made on demand leave free: a resource
/// reload makes about seventeen textures before the old ones go, and a screen a few.
pub(crate) const KEPT_BACK: u32 = 24;

/// The models a chest's three pictures are drawn on, in [`HALVES`]' order.
const CHEST_MODELS: [Model; 3] = [Model::Chest, Model::ChestLeft, Model::ChestRight];

/// The path of the picture at `[chest_index(chest)][row][half]` of [`ChestTextures`].
fn chest_picture_path(chest: Chest, row: usize, half: usize) -> String {
    let name = place::chest_texture(chest, row == 1);
    format!("chest/{name}{}", HALVES[half])
}

/// Where in [`ChestTextures`] the picture at `path` belongs: several places when the
/// game has one picture for them (a chest that Christmas does not change).
fn chest_picture_places(path: &str) -> Vec<(usize, usize, usize)> {
    let mut places = Vec::new();
    for chest in CHESTS {
        for row in 0..2 {
            for half in 0..HALVES.len() {
                if chest_picture_path(chest, row, half) == path {
                    places.push((chest_index(chest), row, half));
                }
            }
        }
    }
    places
}

/// The path of a shulker box's picture (0: undyed, then by [`DYES`]).
fn shulker_picture_path(i: usize) -> String {
    match i.checked_sub(1) {
        None => "shulker/shulker".to_owned(),
        Some(dye) => format!("shulker/shulker_{}", DYES[dye]),
    }
}

/// Which shulker box's picture the one at `path` is.
fn shulker_picture_place(path: &str) -> Option<usize> {
    (0..=DYES.len()).find(|&i| shulker_picture_path(i) == path)
}

/// Returns `true` when every texel covered by any quad of `model` in `image` has
/// `alpha >= min_alpha`.
fn model_texture_alpha_at_least(
    models: &ModelSet,
    model: Model,
    image: &SkyImage,
    min_alpha: u8,
) -> bool {
    if image.width == 0 || image.height == 0 {
        return false;
    }
    let mut parts = Vec::new();
    models.draw(model, Pose::Rest, &mut parts);
    if parts.is_empty() {
        return false;
    }
    let w = image.width as i32;
    let h = image.height as i32;
    let wf = image.width as f32;
    let hf = image.height as f32;
    let quads = models.quads();
    for p in parts {
        let start = p.first_quad as usize;
        let end = start + p.quads as usize;
        for q in &quads[start..end] {
            let mut u0 = f32::INFINITY;
            let mut u1 = f32::NEG_INFINITY;
            let mut v0 = f32::INFINITY;
            let mut v1 = f32::NEG_INFINITY;
            for [_, _, _, u, v] in q.corners {
                u0 = u0.min(u);
                u1 = u1.max(u);
                v0 = v0.min(v);
                v1 = v1.max(v);
            }
            if !(u0.is_finite() && u1.is_finite() && v0.is_finite() && v1.is_finite()) {
                return false;
            }
            let x0 = ((u0 * wf).floor() as i32).clamp(0, w);
            let x1 = ((u1 * wf).ceil() as i32).clamp(0, w);
            let y0 = ((v0 * hf).floor() as i32).clamp(0, h);
            let y1 = ((v1 * hf).ceil() as i32).clamp(0, h);
            for y in y0..y1 {
                let row = (y as usize) * (image.width as usize) * 4;
                for x in x0..x1 {
                    if image.rgba[row + (x as usize) * 4 + 3] < min_alpha {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// Returns `true` when every texel covered by any quad of `model` in `image` has
/// `alpha >= 26` (above the `0.1` cutout threshold), so `SOLID` (Early-Z, no `discard`)
/// renders bit-for-bit identically to `CUTOUT`.
fn model_texture_opaque(models: &ModelSet, model: Model, image: &SkyImage) -> bool {
    model_texture_alpha_at_least(models, model, image, 26)
}

/// Creates the textures of the pictures below `textures/entity` (and the shadow's and
/// the glints'), and finds the chests', shulker boxes' and skulls' among them.
/// A full upload ring or texture table is an error (see [`Made::picture`]), with the
/// textures made so far in `made`.
///
/// On a texture table of few slots only the shadow's and the glints' are made here
/// ([`Pictures::on_demand`]): a world at rest took 116 of its 128 slots otherwise, most
/// of them for chests, shulker boxes, heads and default skins that nothing showed.
pub(crate) fn make_pictures(
    made: &mut Made,
    textures: &mut TextureTable,
    uploads: &mut UploadRing,
    assets: &BlockEntityAssets,
) -> Result<Pictures, Error> {
    let mut ids = FastMap::default();
    let mut armour_alphas: FastMap<TextureId, ArmourTextureAlpha> = FastMap::default();
    let mut skin_alphas: FastMap<String, SkinAlpha> = FastMap::default();
    let mut images_by_path: FastMap<&str, &SkyImage> = FastMap::default();
    let on_demand = textures.few_slots();
    let eager: &[(String, SkyImage)] = if on_demand { &[] } else { &assets.textures };
    for (path, i) in eager {
        if let Some(id) = made.picture(textures, uploads, Some(i))? {
            if path.starts_with("player/") {
                skin_alphas.insert(path.clone(), SkinAlpha::analyze(i));
            } else if path.starts_with("chest/")
                || path.starts_with("shulker/")
                || path == "banner/base"
                || SKULLS.iter().any(|&s| skull_texture(s) == path)
            {
                images_by_path.insert(path.as_str(), i);
            } else if path.contains("equipment/humanoid") {
                armour_alphas.insert(
                    id,
                    ArmourTextureAlpha::analyze(&assets.models, i.width, i.height, &i.rgba),
                );
            }
            ids.insert(path.clone(), id);
        }
    }
    let default_skins = std::array::from_fn(|i| {
        let path = default_path(i);
        let id = *ids.get(&path)?;
        let alpha = skin_alphas
            .get(&path)
            .copied()
            .unwrap_or(SkinAlpha::CONSERVATIVE);
        Some((id, alpha))
    });
    let mut chests = [[[None; 3]; 2]; 7];
    for chest in CHESTS {
        for christmas in [false, true] {
            for (i, half) in HALVES.into_iter().enumerate() {
                let name = place::chest_texture(chest, christmas);
                let key = format!("chest/{name}{half}");
                if let Some(&id) = ids.get(&key) {
                    let opaque = images_by_path.get(key.as_str()).is_some_and(|img| {
                        model_texture_opaque(&assets.models, CHEST_MODELS[i], img)
                    });
                    chests[chest_index(chest)][usize::from(christmas)][i] = Some((id, opaque));
                }
            }
        }
    }
    let shulkers = std::iter::once("shulker/shulker".to_owned())
        .chain(DYES.map(|d| format!("shulker/shulker_{d}")))
        .map(|p| {
            let id = *ids.get(&p)?;
            let opaque = images_by_path
                .get(p.as_str())
                .is_some_and(|img| model_texture_opaque(&assets.models, Model::Shulker, img));
            Some((id, opaque))
        })
        .collect();
    let skulls = SKULLS
        .map(|s| {
            let key = skull_texture(s);
            let id = *ids.get(key)?;
            let opaque = images_by_path
                .get(key)
                .is_some_and(|img| model_texture_opaque(&assets.models, Model::Skull(s), img));
            Some((id, opaque))
        })
        .to_vec();
    let shadow = made.picture(textures, uploads, assets.shadow.as_ref())?;
    let glints = [
        made.picture(textures, uploads, assets.glint[0].as_ref())?,
        made.picture(textures, uploads, assets.glint[1].as_ref())?,
    ];
    let banner_base_opaque = images_by_path.get("banner/base").is_some_and(|img| {
        model_texture_alpha_at_least(&assets.models, Model::StandingFlag, img, 255)
            && model_texture_alpha_at_least(&assets.models, Model::WallFlag, img, 255)
    });
    Ok(Pictures {
        ids,
        armour_alphas,
        chests,
        shulkers,
        skulls,
        default_skins,
        shadow,
        glints,
        banner_base_opaque,
        on_demand,
    })
}

impl Pictures {
    fn destroy(self, textures: &mut TextureTable) {
        let ids = self.ids.into_values().chain(self.shadow);
        for id in ids.chain(self.glints.into_iter().flatten()) {
            textures.destroy(id);
        }
    }
}

impl BlockEntityRenderer {
    /// Creates the models' buffer, and takes the pictures' textures ([`make_pictures`]),
    /// which are destroyed if it fails. Not on a frame's path.
    pub(crate) fn new(
        gpu: &Arc<Gpu>,
        textures: &mut TextureTable,
        assets: BlockEntityAssets,
        pictures: Pictures,
    ) -> Result<BlockEntityRenderer, Error> {
        let pools = BlockEntityRenderer::pools(gpu, &assets);
        let (pool, range, bytes, item_pool) = match pools {
            Ok(p) => p,
            Err(e) => {
                pictures.destroy(textures);
                return Err(e);
            }
        };
        let p = pictures;
        let (ids, armour_alphas, chests, shulkers, skulls, shadow_picture, glint_pictures) = (
            p.ids,
            p.armour_alphas,
            p.chests,
            p.shulkers,
            p.skulls,
            p.shadow,
            p.glints,
        );
        let mut mob_textures_waiting: HashMap<String, SkyImage> =
            assets.mob_textures.into_iter().collect();
        if p.on_demand {
            mob_textures_waiting.extend(assets.textures);
        }
        // (Their atlas is too large to stage at once: it is streamed, from `stage` on.)
        let (items, item_atlas_waiting) = match assets.items {
            Some(mut i) => {
                merge_special_textures(
                    &mut mob_textures_waiting,
                    &ids,
                    i.models.take_special_textures(),
                );
                (Some(i.models), Some(i.atlas))
            }
            None => (None, None),
        };
        let (painting_sprites, painting_missing, painting_atlas_waiting) = match assets.paintings {
            Some(p) => (p.sprites, p.missing, Some(p.atlas)),
            None => (HashMap::new(), [0.0, 0.0, 1.0, 1.0], None),
        };
        let opt = gpu.caps().optional;
        let indirect = opt.multi_draw_indirect && opt.draw_indirect_first_instance;
        // On the fixed texture table a draw of mixed textures is drawn instance by
        // instance, so there too the textures are kept apart wherever they can be.
        let fixed_table = gpu.caps().texture_table == ruthenium_gpu::TextureTablePath::Fixed;
        let few_slots = textures.few_slots();
        let split_model_textures =
            gpu.caps().device_type == vk::PhysicalDeviceType::INTEGRATED_GPU || fixed_table;
        let mob_cache = mobs::MobLayerCache::new(&assets.models);
        Ok(BlockEntityRenderer {
            gpu: Arc::clone(gpu),
            pool,
            range,
            bytes,
            upload: None,
            ready: false,
            models: assets.models,
            mob_cache,
            chests,
            shulkers,
            skulls,
            resting: FastMap::default(),
            section_cache: FastMap::default(),
            patterns: FastMap::default(),
            banner_layers: Vec::new(),
            banner_pictures: None,
            banner_base_opaque: p.banner_base_opaque,
            font: assets.font,
            alt_font: assets.alt_font,
            lang: Arc::new(assets.lang),
            pages: GlyphPages::default(),
            signs: FastMap::default(),
            sign_arena: Vec::new(),
            sign_rev: 1,
            sign_glyph_buf: CachedGlyphBuf::default(),
            heads: FastMap::default(),
            item_heads: FastMap::default(),
            skins: {
                let mut skins = Skins::new(p.default_skins);
                if few_slots {
                    // A third of the table at most: a crowd's skins leave room for the
                    // rest (a lobby's world, HUD and menus took 44 of 128 slots).
                    skins.set_budget(gpu.caps().texture_slots as usize / 3);
                }
                skins
            },
            names: FastMap::default(),
            named_arena: Vec::new(),
            named_rev: 1,
            name_glyph_buf: CachedGlyphBuf::default(),
            name_runs: Vec::new(),
            name_basis: ([[0.0; 3]; 3], 0.0),
            name_rank_gen: 0,
            name_rank_count: 0,
            name_stable_ids: Vec::new(),
            display_bg_rank: FastMap::default(),
            display_bg_in_ids: Vec::new(),
            display_bg_perm: Vec::new(),
            display_bg_scratch: Vec::new(),
            player_cache_arena: Vec::new(),
            player_cache_by_id: FastMap::default(),
            player_cache_rev: 1,
            player_tick: PlayerTickCache::default(),
            player_rev_gen: 1,
            player_plan: PersistentPlayerPlan::default(),
            player_plan_buf: CachedPlanBuf::default(),
            plan_limbs_at: None,
            block_plan: PersistentBlockPlan::default(),
            plan_temp_instances: Vec::new(),
            plan_temp_meta: Vec::new(),
            plan_temp_limbs: Vec::new(),
            entity_tick: EntityTickCache::default(),
            cached_item_frames: FastMap::default(),
            cached_dropped_items: FastMap::default(),
            cached_stands: FastMap::default(),
            entity_shadows: FastMap::default(),
            player_plan_max_dist: 0.0,
            non_avatar_entities: Vec::new(),
            non_avatar_slice: (0, 0),
            over: None,
            equipment: assets.equipment,
            trim_bases: assets
                .trims
                .into_iter()
                .map(|(path, image, palette)| (path, (image, palette)))
                .collect(),
            palettes: assets
                .palettes
                .into_iter()
                .map(|(path, image)| (path, image.rgba))
                .collect(),
            trims: TrimCache::default(),
            trim_colouring: None,
            trims_put: Vec::new(),
            armour_alphas,
            worn_pictures: [FastMap::default(), FastMap::default()],
            worn_assets: FastMap::default(),
            trim_keys: FastMap::default(),
            trim_keys_rev: 0,
            worn: Vec::new(),
            glint_pictures,
            started: std::time::Instant::now(),
            portal_time: 0,
            gui_glint_options: GlintOptions::default(),
            gui_glint_shield: assets.gui_glint_shield,
            items,
            item_atlas: None,
            item_atlas_waiting,
            painting_sprites,
            painting_missing,
            painting_atlas: None,
            paintings_build: PaintingsBuild::default(),
            painting_atlas_waiting,
            want_painting_atlas: false,
            painting_atlas_failed: false,
            item_pool,
            item_ranges: FastMap::default(),
            items_wanted: Vec::new(),
            items_copied: Vec::new(),
            block_meshes: FastMap::default(),
            block_mesh_ids: FastMap::default(),
            block_meshes_made: 0,
            items_clock: 0,
            items_short: false,
            items_swept: 0,
            shadow_picture,
            show_shadows: true,
            enchant_book_shown: true,
            item_physics: false,
            item_physics_tumble: 1.0,
            cape_physics: None,
            tumbles: HashMap::new(),
            tumble_mark: 0,
            shadows: Vec::new(),
            pieces: Vec::new(),
            sorted: Vec::new(),
            runs: Vec::new(),
            random: 0x9E37_79B9_7F4A_7C15,
            instances: Vec::new(),
            drawn: Vec::new(),
            draw_order: DrawOrder::default(),
            batch_runs: Vec::new(),
            display_run_indices: Vec::new(),
            glyph_stable: Vec::new(),
            glyph_stable_pos: Vec::new(),
            glyph_over_pos: Vec::new(),
            glyph_draw_order: Vec::new(),
            glyph_tex_runs: Vec::new(),
            glyph_groups: Vec::new(),
            indirect,
            split_model_textures,
            fixed_table,
            few_slots,
            room: room::Room::default(),
            kept_back_said: false,
            cull_model_backs: false,
            indirect_cmds: Vec::new(),
            player_order: Vec::new(),
            player_visible: Vec::new(),
            outline_marks: Vec::new(),
            outlines: outline::Outlines::default(),
            lit_quads: Default::default(),
            camera_axes: [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            wind_frames: HashMap::new(),
            bolt_quads: Vec::new(),
            world_lines: Vec::new(),
            display_texts: Vec::new(),
            display_laid: FastMap::default(),
            display_laid_arena: Vec::new(),
            display_rev: 1,
            display_glyph_buf: CachedGlyphBuf::default(),
            maps: maps::FramedMaps::default(),
            over_displays: None,
            water_mask: None,
            hand: Vec::new(),
            hand_sorted: Vec::new(),
            hand_fire: Vec::new(),
            overlay_tweaks: OverlayTweaks::default(),
            hurt_colour: VANILLA_HURT_COLOUR,
            hurt_armour: false,
            nametag_style: nametag::NametagStyle::default(),
            text_background: 0.25,
            nick: None,
            activation: Vec::new(),
            activation_sorted: Vec::new(),
            activation_view: None,
            gui: [Vec::new(), Vec::new()],
            parts: Vec::new(),
            ground_points: [Vec::new(), Vec::new()],
            textures: ids,
            mob_textures_waiting,
            mob_textures_wanted: std::cell::RefCell::new(Vec::new()),
            unsettled: std::cell::Cell::new(0),
            mob_textures_missing: std::collections::HashSet::new(),
            resources: assets.resources,
            villager_hats: assets.villager_hats.into_iter().collect(),
            villager_clothes_cache: FastMap::default(),
            christmas: is_christmas(SystemTime::now()),
            local_time: read_local_time(),
            local_time_at: std::time::Instant::now(),
            item_world: Some(Box::default()),
            owner: None,
            active_block_animated: 0,
            flames: None,
            lightmap_rgb: [0x00FF_FFFF; 256],
            lightmap_rev: 1,
            held_assets_rev: 1,
            pending_texture_arrival: false,
            stats: BlockEntityStats::default(),
        })
    }

    /// The models' vertex buffer (its range and the vertices to stage into it) and the
    /// items' vertex pool.
    #[allow(clippy::type_complexity)]
    fn pools(
        gpu: &Arc<Gpu>,
        assets: &BlockEntityAssets,
    ) -> Result<(BufferPool, RangeHandle, Vec<u8>, BufferPool), Error> {
        let bytes = vertices(&assets.models);
        let page = (bytes.len() as u64).next_power_of_two().max(1 << 16);
        let mut pool = BufferPool::new(
            gpu.clone(),
            PoolConfig {
                page_bytes: page,
                budget_bytes: page,
                low_watermark: 0,
                high_watermark: page,
                release_after: u32::MAX,
                granule: 8,
            },
            vk::BufferUsageFlags::VERTEX_BUFFER,
        );
        pool.grow_now()?;
        let range = pool
            .alloc(bytes.len() as u64, 8)
            .map_err(|e| Error::Unsupported(format!("no room for the models: {e:?}")))?;
        let mut item_pool = BufferPool::new(
            gpu.clone(),
            PoolConfig {
                page_bytes: ITEM_PAGE,
                budget_bytes: ITEM_BUDGET,
                low_watermark: 128 << 10,
                high_watermark: 2 << 20,
                release_after: 600,
                granule: 8,
            },
            vk::BufferUsageFlags::VERTEX_BUFFER,
        );
        if assets.items.is_some() {
            item_pool.grow_now()?;
        }
        Ok((pool, range, bytes, item_pool))
    }

    pub fn stats(&self) -> BlockEntityStats {
        self.stats
    }

    /// Returns `Some(has_non_avatars)` when [`Self::gather_players`] has already
    /// partitioned `entities` for this frame, letting callers avoid re-scanning all avatar
    /// records in them.
    pub(crate) fn non_avatar_partition(&self, entities: &[EntityRecord]) -> Option<bool> {
        (self.non_avatar_slice == (entities.as_ptr() as usize, entities.len()))
            .then_some(!self.non_avatar_entities.is_empty())
    }

    /// Updates the CPU lightmap lookup table used when packing `MODEL_PART` and `SIGN` records.
    pub fn set_lightmap_rgb(&mut self, rgb: &[u32; 256]) {
        if self.lightmap_rgb != *rgb {
            self.lightmap_rgb = *rgb;
            self.lightmap_rev = self.lightmap_rev.wrapping_add(1);
        }
    }

    /// The items' atlas, which the pieces of items that particles are made of are in.
    pub(crate) fn particle_item_atlas(&self) -> Option<TextureId> {
        self.item_atlas
    }

    /// Whether to skip second-pass back-faces on worn armour (Low quality tier).
    pub fn set_cull_model_backs(&mut self, cull: bool) {
        self.cull_model_backs = cull;
    }

    /// Whether entities cast shadows (the game's Entity Shadows option).
    pub fn set_shadows(&mut self, on: bool) {
        self.show_shadows = on;
    }

    /// Whether enchanting tables' books are drawn (`--table-book`; they are unless said
    /// otherwise).
    pub fn enchant_set_book_shown(&mut self, on: bool) {
        self.enchant_book_shown = on;
    }

    /// How capes bend (the Capes module), or `None` for the game's stiff cape. Turning
    /// it on or off lets go of what every cape was doing; a changed setting does not, so
    /// the cloths go on from where they are while a slider is dragged.
    pub(crate) fn set_cape_physics(&mut self, physics: Option<CapePhysics>) {
        if self.cape_physics.is_some() != physics.is_some() {
            for entry in &mut self.player_cache_arena {
                entry.cloth = None;
            }
        }
        self.cape_physics = physics;
    }

    /// Whether dropped items tumble and come to rest on a side (the Item Physics module).
    pub fn item_physics_set(&mut self, on: bool) {
        self.item_physics = on;
        if !on {
            self.tumbles.clear();
        }
    }

    /// How strongly dropped items tumble with the Item Physics module on (1: as made, 0:
    /// not at all, so that they lie flat and still).
    pub fn item_physics_tumble_set(&mut self, strength: f32) {
        self.item_physics_tumble = strength.max(0.0);
    }

    /// How strong the glint is, how fast it moves, and whether a GUI's items have it.
    pub fn set_gui_glint_options(&mut self, options: GlintOptions) {
        self.gui_glint_options = options;
    }

    /// Configures first-person overlay tweaks (low fire, low shield, totem pop scale).
    pub fn set_overlay_tweaks(&mut self, t: OverlayTweaks) {
        self.overlay_tweaks = t;
    }

    /// Sets the entity hurt flash tint as packed ABGR (`0xAABBGGRR`).
    pub fn set_hurt_colour_abgr(&mut self, abgr: u32) {
        self.hurt_colour = abgr;
    }

    /// Whether worn armour flashes when the entity wearing it is hurt.
    pub fn set_hurt_armour(&mut self, on: bool) {
        self.hurt_armour = on;
    }

    /// How names over heads are drawn; they are laid out again when it changes.
    pub fn nametag_set_style(&mut self, style: nametag::NametagStyle) {
        if self.nametag_style != style {
            self.nametag_style = style;
            self.names.clear();
            self.named_arena.clear();
            self.named_rev = self.named_rev.wrapping_add(1);
        }
    }

    /// How dark the default ground behind text displays is, 0 to 1 (vanilla's
    /// `getBackgroundOpacity(0.25F)`); one drawn on another ground is laid out again.
    pub fn nametag_set_text_background(&mut self, opacity: f32) {
        self.text_background = opacity;
    }

    /// Nick Hider's swap of the player's own name, or none; names over heads are laid
    /// out again when it changes.
    pub fn nick_set(&mut self, nick: Option<&ruthenium_protocol::text::nick::NickSwap>) {
        if self.nick.as_ref() != nick {
            self.nick = nick.cloned();
            self.names.clear();
            self.named_arena.clear();
            self.named_rev = self.named_rev.wrapping_add(1);
            self.display_laid.clear();
            self.display_laid_arena.clear();
            self.display_rev = self.display_rev.wrapping_add(1);
            self.signs.clear();
            self.sign_arena.clear();
            self.sign_rev = self.sign_rev.wrapping_add(1);
            self.maps.forget_marks();
        }
    }

    /// Takes a resource reload's assets (other packs) in place of the ones it has:
    /// every picture made from the packs is destroyed and made anew, the items' models
    /// and their atlas replaced (their vertices are made again as items are held), and
    /// what was laid out with the old font, language or pictures (signs, names, banner
    /// patterns, trims, worn layers) is laid out again. The models' vertices stay: the
    /// models come from the game's exported layers, not from a pack. The players' skins
    /// stay too, except the profiles' own pictures from the packs, which are asked for
    /// again (`Skins::forget_patched`); the default skins are among the pictures.
    ///
    /// The pictures' textures come made ([`make_pictures`]), and the items' vertex pool
    /// has a page if there are items ([`Self::reserve_items`]).
    pub(crate) fn replace_assets(
        &mut self,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        assets: BlockEntityAssets,
        pictures: Pictures,
        frame: u64,
    ) {
        let mut gone: std::collections::HashSet<TextureId> = std::collections::HashSet::new();
        gone.extend(self.textures.drain().map(|(_, id)| id));
        gone.extend(self.shadow_picture.take());
        gone.extend(self.glint_pictures.iter_mut().filter_map(Option::take));
        gone.extend(self.item_atlas.take());
        gone.extend(self.painting_atlas.take());
        let mut trims = self.trims.clear();
        trims.extend(self.trims_put.drain(..).map(|(_, id)| id));
        self.drop_trims(textures, trims);
        self.trim_colouring = None;
        for worn in &mut self.worn_pictures {
            gone.extend(worn.drain().flat_map(|(_, layers)| layers).flatten());
        }
        self.worn_assets.clear();
        for id in gone {
            textures.destroy(id);
        }
        self.pages.destroy(textures);
        let users = ruthenium_gpu::Users::until_frame(frame);
        for (_, r) in self.item_ranges.drain() {
            match r {
                ItemRange::Placed(h) | ItemRange::Ready { handle: h, .. } => {
                    self.item_pool.retire(h, users);
                }
                ItemRange::Copied {
                    handle: h,
                    ticket: t,
                    ..
                } => {
                    self.item_pool.retire(h, users.and(uploads.users_of(t)));
                }
                ItemRange::Wanted | ItemRange::NoRoom | ItemRange::TooLarge => {}
            }
        }
        self.items_wanted.clear();
        self.items_copied.clear();
        self.items_short = false;
        self.block_meshes.clear();
        self.outlines.forget();
        self.block_mesh_ids.clear();
        let p = pictures;
        self.skins.set_defaults(p.default_skins);
        self.skins.forget_patched();
        self.textures = p.ids;
        self.armour_alphas = p.armour_alphas;
        self.wind_frames.clear();
        self.kept_back_said = false;
        self.banner_pictures = None;
        self.banner_base_opaque = p.banner_base_opaque;
        self.held_assets_rev = self.held_assets_rev.wrapping_add(1);
        self.mob_textures_waiting = assets.mob_textures.into_iter().collect();
        if p.on_demand {
            self.mob_textures_waiting.extend(assets.textures);
        }
        self.mob_textures_wanted.borrow_mut().clear();
        self.mob_textures_missing.clear();
        self.want_painting_atlas = false;
        self.paintings_build = PaintingsBuild::default();
        self.painting_atlas_failed = false;
        self.pending_texture_arrival = false;
        self.resources = assets.resources;
        self.villager_hats = assets.villager_hats.into_iter().collect();
        self.villager_clothes_cache.clear();
        self.mob_cache.clear_textures();
        self.chests = p.chests;
        self.shulkers = p.shulkers;
        self.skulls = p.skulls;
        self.shadow_picture = p.shadow;
        self.glint_pictures = p.glints;
        self.gui_glint_shield = assets.gui_glint_shield;
        (self.items, self.item_atlas_waiting) = match assets.items {
            Some(mut i) => {
                merge_special_textures(
                    &mut self.mob_textures_waiting,
                    &self.textures,
                    i.models.take_special_textures(),
                );
                (Some(i.models), Some(i.atlas))
            }
            None => (None, None),
        };
        (
            self.painting_sprites,
            self.painting_missing,
            self.painting_atlas_waiting,
        ) = match assets.paintings {
            Some(p) => (p.sprites, p.missing, Some(p.atlas)),
            None => (HashMap::new(), [0.0, 0.0, 1.0, 1.0], None),
        };
        self.font = assets.font;
        self.alt_font = assets.alt_font;
        self.lang = Arc::new(assets.lang);
        self.equipment = assets.equipment;
        self.trim_bases = assets
            .trims
            .into_iter()
            .map(|(path, image, palette)| (path, (image, palette)))
            .collect();
        self.palettes = assets
            .palettes
            .into_iter()
            .map(|(path, image)| (path, image.rgba))
            .collect();
        self.trim_keys.clear();
        self.trim_keys_rev = self.trims.revision();
        self.worn.clear();
        self.forget_level();
    }

    /// Forgets what is kept of a level's entities and block entities, and the buffers
    /// they were drawn from: the session is over, or their pictures are others now.
    pub fn forget_level(&mut self) {
        self.section_cache.clear();
        self.patterns.clear();
        self.heads.clear();
        self.item_heads.clear();
        self.signs.clear();
        self.sign_arena.clear();
        self.sign_rev = self.sign_rev.wrapping_add(1);
        self.names.clear();
        self.named_arena.clear();
        self.named_rev = self.named_rev.wrapping_add(1);
        self.player_cache_arena.clear();
        self.player_cache_by_id.clear();
        self.player_cache_rev = self.player_cache_rev.wrapping_add(1);
        self.player_tick.invalidate();
        self.entity_tick.invalidate();
        self.player_plan.invalidate();
        self.player_plan_buf = CachedPlanBuf::default();
        self.block_plan.invalidate();
        self.name_rank_count = 0;
        self.name_rank_gen = 0;
        self.name_stable_ids.clear();
        self.display_bg_rank.clear();
        self.display_bg_in_ids.clear();
        self.display_bg_perm.clear();
        self.cached_item_frames.clear();
        self.cached_dropped_items.clear();
        self.cached_stands.clear();
        self.entity_shadows.clear();
        self.tumbles.clear();
        self.display_laid.clear();
        self.display_laid_arena.clear();
        self.display_rev = self.display_rev.wrapping_add(1);
        self.sign_glyph_buf = CachedGlyphBuf::default();
        self.name_glyph_buf = CachedGlyphBuf::default();
        self.display_glyph_buf = CachedGlyphBuf::default();
        self.name_runs.clear();
        self.display_texts.clear();
        self.maps.forget_marks();
        self.maps.clear_runs();
        self.runs.clear();
    }

    /// Development: [`Skins::set_page_cells`].
    pub(crate) fn set_skin_page_cells(&mut self, cells: u32) {
        self.skins.set_page_cells(cells);
    }

    /// What the pictures made when first wanted are of, for a census of a full table:
    /// their paths below `textures/entity`, and how many skins, capes and trims share
    /// pages.
    pub(crate) fn pictures_census(&self) -> String {
        let mut paths: Vec<&str> = self.textures.keys().map(String::as_str).collect();
        paths.sort_unstable();
        format!(
            "{} skins, capes and trims in {} pages; entity pictures: {}",
            self.skins.cells_taken(),
            self.skins.pages(),
            paths.join(", ")
        )
    }

    /// Gives the items' vertex pool its first page if `assets` have items and it has none
    /// yet: the one thing taking them in can fail on, asked for before anything is
    /// replaced ([`Self::replace_assets`]).
    pub(crate) fn reserve_items(&mut self, assets: &BlockEntityAssets) -> Result<(), Error> {
        if assets.items.is_some() && self.item_pool.stats().pages == 0 {
            self.item_pool.grow_now()?;
        }
        Ok(())
    }

    /// The items' vertex pool, as full as it is (for `--exercise-reloads`).
    pub fn item_pool_stats(&self) -> ruthenium_gpu::PoolStats {
        self.item_pool.stats()
    }

    /// Asks for the vertices of items' models by their numbers, as holding them does
    /// (for `--exercise-reloads`, which holds no items), and says how many of them there
    /// are and how many have theirs.
    pub fn want_items(&mut self, meshes: std::ops::Range<u32>) -> (u32, u32) {
        let (mut drawn, mut ready) = (0, 0);
        let Some(items) = &self.items else {
            return (drawn, ready);
        };
        for mesh in meshes {
            if items.mesh(mesh).is_none_or(|m| m.quads.is_empty()) {
                continue;
            }
            drawn += 1;
            match self.item_ranges.get(&mesh) {
                Some(ItemRange::Ready { .. }) => ready += 1,
                Some(_) => {}
                None => {
                    self.item_ranges.insert(mesh, ItemRange::Wanted);
                    self.items_wanted.push(mesh);
                }
            }
        }
        (drawn, ready)
    }

    /// The most bytes the items' vertices take (for `--exercise-reloads`, to run out of
    /// them with the game's own items).
    pub fn set_item_budget(&mut self, bytes: u64) {
        self.item_pool.set_budget(bytes);
    }

    /// Asks for a picture of the core set (a chest's, a shulker box's, a head's, a
    /// banner's cloth) that a texture table of few slots left unmade, and notes that what
    /// is gathered now is without it.
    fn want_core_picture(&self, path: &str) {
        if self.few_slots && self.queue_lazy_texture(path) {
            self.note_unsettled();
        }
    }

    /// The picture of a chest's half (by [`HALVES`]) in a row of [`ChestTextures`] (1:
    /// Christmas), and whether it is opaque on its model. One a small table has not made
    /// yet is asked for.
    fn chest_picture(&self, chest: Chest, row: usize, half: usize) -> Option<(TextureId, bool)> {
        let made = self.chests[chest_index(chest)][row][half];
        if let Some((id, _)) = made {
            self.room.note(id);
        } else {
            self.want_core_picture(&chest_picture_path(chest, row, half));
        }
        made
    }

    /// The picture of a shulker box (0: undyed, then by [`DYES`]), as [`Self::chest_picture`].
    fn shulker_picture(&self, i: usize) -> Option<(TextureId, bool)> {
        let made = self.shulkers[i];
        if let Some((id, _)) = made {
            self.room.note(id);
        } else {
            self.want_core_picture(&shulker_picture_path(i));
        }
        made
    }

    /// The picture of a head (by [`SKULLS`]), as [`Self::chest_picture`].
    fn skull_picture(&self, i: usize) -> Option<(TextureId, bool)> {
        let made = self.skulls[i];
        if let Some((id, _)) = made {
            self.room.note(id);
        } else {
            self.want_core_picture(skull_texture(SKULLS[i]));
        }
        made
    }

    /// The picture made for a path below `textures/entity`, if it is.
    fn picture(&self, path: &str) -> Option<TextureId> {
        let id = *self.textures.get(path)?;
        self.room.note(id);
        Some(id)
    }

    /// The two pictures of a banner's cloth, looked up once until a picture arrives.
    fn banner_cloth_pictures(&mut self) -> [Option<TextureId>; 2] {
        if let Some(found) = self.banner_pictures {
            return found;
        }
        let found = ["banner/banner_base", "banner/base"].map(|path| {
            let id = self.picture(path);
            if id.is_none() {
                self.want_core_picture(path);
            }
            id
        });
        self.banner_pictures = Some(found);
        found
    }

    /// Puts a picture a small table made when it was first wanted where
    /// [`make_pictures`] puts it on the other tables: among the chests', the shulker
    /// boxes', the heads' or the default skins', with what is read from its texels there.
    /// (One picture can be several of them: a default skin is the player head's too.)
    fn place_core_picture(&mut self, path: &str, id: TextureId, image: &SkyImage) {
        for (chest, row, half) in chest_picture_places(path) {
            let opaque = model_texture_opaque(&self.models, CHEST_MODELS[half], image);
            self.chests[chest][row][half] = Some((id, opaque));
        }
        if let Some(i) = shulker_picture_place(path) {
            let opaque = model_texture_opaque(&self.models, Model::Shulker, image);
            self.shulkers[i] = Some((id, opaque));
        }
        for (i, skull) in SKULLS.into_iter().enumerate() {
            if skull_texture(skull) == path {
                let opaque = model_texture_opaque(&self.models, Model::Skull(skull), image);
                self.skulls[i] = Some((id, opaque));
            }
        }
        // (A default skin that goes in a cell has one: [`Self::stage_default_skin`].)
        if path.starts_with("player/") && !skins::goes_in_a_cell(image.width, image.height) {
            let alpha = SkinAlpha::analyze(image);
            for i in (0..DEFAULT_SKINS).filter(|&i| default_path(i) == path) {
                self.skins.set_default(i, id, alpha);
            }
        }
    }

    /// Makes default skin `i` ([`default_path`]), as a cell of the skins' pages; one of
    /// another size than the game's is made as a mob's picture is.
    fn stage_default_skin(
        &mut self,
        i: usize,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
    ) {
        let path = default_path(i);
        if !self.mob_textures_waiting.contains_key(&path)
            && !self.mob_textures_missing.contains(&path)
            && let Some(resources) = &self.resources
            && let Some(image) =
                entity_picture(resources, &path, self.gpu.caps().max_image_dimension_2d)
        {
            self.mob_textures_waiting.insert(path.clone(), image);
        }
        let put = self.mob_textures_waiting.get(&path).is_some_and(|image| {
            image.rgba.len() == image.width as usize * image.height as usize * 4
                && self.skins.put_default(textures, uploads, i, image)
        });
        if !put {
            self.queue_lazy_texture(&path);
        }
    }

    /// Destroys the textures of trims that were let go of, or gives their cells back.
    fn drop_trims(&mut self, textures: &mut TextureTable, trims: Vec<TextureId>) {
        for id in trims {
            self.armour_alphas.remove(&id);
            self.skins.let_go_picture(textures, id);
        }
    }

    /// Stages the models, until that has worked once, and the glyphs that wait for it:
    /// before the frame's `UploadRing::record`.
    pub fn stage(&mut self, textures: &mut TextureTable, uploads: &mut UploadRing) {
        // The items' vertices a reload retired are taken back once the frames that drew
        // them are done. (The pool's one page comes with the items' models: without it
        // there is nothing to take back, and no page is to be made here.)
        if self.item_pool.reserved_bytes() > 0 {
            self.item_pool.maintain(&uploads.completed());
        }
        self.items_clock = self.items_clock.wrapping_add(1);
        if self.items_short && self.items_clock.wrapping_sub(self.items_swept) >= ITEM_IDLE_FRAMES {
            self.make_item_room(uploads);
        }
        self.watch_pictures(textures);
        self.pages.stage(textures, uploads);
        self.skins.stage(textures, uploads);
        if self.skins.waiting() && textures.spare() == 0 {
            self.room.want();
        }
        // On a table of few slots a default skin is made when a player first wears it.
        let mut wanted_skins = self.skins.take_wanted_defaults();
        while self.few_slots && !self.room.held() && wanted_skins != 0 {
            let i = wanted_skins.trailing_zeros() as usize;
            wanted_skins &= wanted_skins - 1;
            self.stage_default_skin(i, textures, uploads);
        }
        let trims = self.trims.take_gone();
        self.drop_trims(textures, trims);
        self.stage_trims(textures, uploads);
        // Lazy entity/equipment/pattern textures are decoded & uploaded on first sight,
        // capped per frame to avoid multi-ms `vkCreateImage` spikes during crowded spawns.
        const MAX_MOB_TEXTURES_PER_FRAME: usize = 16;
        let mut retry_mobs = Vec::new();
        let mut mobs_created = 0usize;
        let wanted_mobs = std::mem::take(&mut *self.mob_textures_wanted.borrow_mut());
        for path in wanted_mobs {
            if self.textures.contains_key(&path) || self.mob_textures_missing.contains(&path) {
                continue;
            }
            if mobs_created >= MAX_MOB_TEXTURES_PER_FRAME {
                retry_mobs.push(path);
                continue;
            }
            // On a small table the last slots are kept for what a screen or a reload
            // cannot do without: a mob's picture waits (the mob undrawn), until those that
            // nothing draws any more have gone, rather than a menu's backdrop, a
            // container's background or a world's new textures. The default skins are not
            // kept waiting: a player is drawn in one until its own is there.
            let low = self.few_slots && textures.spare() < KEPT_BACK;
            if self.room.held() || (low && !path.starts_with("player/")) {
                if low {
                    self.room.want();
                    if !std::mem::replace(&mut self.kept_back_said, true) {
                        eprintln!(
                            "[render] the texture table has {} slots left: pictures made on demand wait ({path})",
                            textures.spare()
                        );
                    }
                }
                retry_mobs.push(path);
                continue;
            }
            // (On a small table the picture stays here too: its texture may go again.)
            let image = if self.few_slots {
                self.mob_textures_waiting.get(&path).cloned()
            } else {
                self.mob_textures_waiting.remove(&path)
            };
            let image = image.or_else(|| (path == leashes::PLAIN).then(leashes::plain_picture));
            let image = image.or_else(|| {
                let resources = self.resources.as_ref()?;
                entity_picture(resources, &path, self.gpu.caps().max_image_dimension_2d)
            });
            let Some(i) = image else {
                self.mob_textures_missing.insert(path);
                continue;
            };
            if i.rgba.is_empty() || i.rgba.len() != i.width as usize * i.height as usize * 4 {
                self.mob_textures_missing.insert(path);
                continue;
            }
            match textures.create_with(
                uploads,
                TextureDesc::rgba8(i.width, i.height),
                &[&i.rgba],
                Arrival::NextFrame,
            ) {
                Ok(id) => {
                    if path == "banner/base" {
                        self.banner_base_opaque = model_texture_alpha_at_least(
                            &self.models,
                            Model::StandingFlag,
                            &i,
                            255,
                        ) && model_texture_alpha_at_least(
                            &self.models,
                            Model::WallFlag,
                            &i,
                            255,
                        );
                    } else if path.contains("equipment/humanoid") {
                        self.armour_alphas.insert(
                            id,
                            ArmourTextureAlpha::analyze(&self.models, i.width, i.height, &i.rgba),
                        );
                    }
                    self.note_strip(&path, id, i.width, i.height);
                    if self.few_slots {
                        self.place_core_picture(&path, id, &i);
                    }
                    self.textures.insert(path, id);
                    self.banner_pictures = None;
                    self.villager_clothes_cache.clear();
                    self.worn_assets.clear();
                    self.worn_pictures[0].clear();
                    self.worn_pictures[1].clear();
                    self.patterns.clear();
                    self.held_assets_rev = self.held_assets_rev.wrapping_add(1);
                    self.player_plan.invalidate();
                    self.block_plan.invalidate();
                    self.section_cache.clear();
                    self.pending_texture_arrival = true;
                    mobs_created += 1;
                }
                Err(e) if e.try_again() => {
                    if textures.spare() == 0 {
                        self.room.want();
                    }
                    self.mob_textures_waiting.insert(path.clone(), i);
                    retry_mobs.push(path);
                }
                Err(_) => {
                    self.mob_textures_missing.insert(path);
                }
            }
        }
        *self.mob_textures_wanted.borrow_mut() = retry_mobs;
        // The items' atlas, once the ring has a stream to spare for it.
        if let Some(atlas) = self.item_atlas_waiting.take() {
            let whole = atlas.rgba.len() == atlas.width as usize * atlas.height as usize * 4;
            if whole {
                match textures.create(TextureDesc::rgba8(atlas.width, atlas.height)) {
                    Ok(id) => match textures.stream(uploads, id, vec![atlas.rgba.clone()]) {
                        Ok(()) => {
                            self.item_atlas = Some(id);
                            self.held_assets_rev = self.held_assets_rev.wrapping_add(1);
                            self.pending_texture_arrival = true;
                        }
                        Err(e) => {
                            textures.destroy(id);
                            if e.try_again() {
                                self.item_atlas_waiting = Some(atlas);
                            }
                        }
                    },
                    Err(e) if e.try_again() => self.item_atlas_waiting = Some(atlas),
                    Err(_) => {}
                }
            }
        }
        // The paintings' atlas (`atlases/paintings.json`), built and uploaded lazily only
        // when a painting entity is actually gathered.
        if self.want_painting_atlas && self.painting_atlas.is_none() {
            let max = self.gpu.caps().max_image_dimension_2d;
            if self.painting_atlas_waiting.is_none()
                && !self.painting_atlas_failed
                && let Some(resources) = self.resources.as_ref()
                && let Poll::Ready(built) = self.paintings_build.poll(resources, max)
            {
                if let Some(pa) = built {
                    self.painting_sprites = pa.sprites;
                    self.painting_missing = pa.missing;
                    self.painting_atlas_waiting = Some(pa.atlas);
                } else {
                    self.painting_atlas_failed = true;
                }
            }
            if let Some(atlas) = self.painting_atlas_waiting.take() {
                let whole = atlas.rgba.len() == atlas.width as usize * atlas.height as usize * 4;
                if whole {
                    match textures.create(TextureDesc::rgba8(atlas.width, atlas.height)) {
                        Ok(id) => match textures.stream(uploads, id, vec![atlas.rgba.clone()]) {
                            Ok(()) => self.painting_atlas = Some(id),
                            Err(e) => {
                                textures.destroy(id);
                                if e.try_again() {
                                    self.painting_atlas_waiting = Some(atlas);
                                }
                            }
                        },
                        Err(e) if e.try_again() => self.painting_atlas_waiting = Some(atlas),
                        Err(_) => {}
                    }
                }
                // (Asked for again, it would be built again only to fail again.)
                self.painting_atlas_failed =
                    self.painting_atlas.is_none() && self.painting_atlas_waiting.is_none();
            }
        }
        // The models of what is newly held, capped per frame so bursts of new item types
        // never stall a frame; overflow waits for the next frame.
        const MAX_ITEMS_PER_FRAME: usize = 16;
        let wanted_items = std::mem::take(&mut self.items_wanted);
        let mut items_staged = 0usize;
        for mesh in wanted_items {
            if items_staged >= MAX_ITEMS_PER_FRAME {
                self.items_wanted.push(mesh);
                continue;
            }
            let model = match self.block_meshes.get(&mesh) {
                Some(block) => Some(&**block),
                None => self.items.as_ref().and_then(|i| i.mesh(mesh)),
            };
            let Some(model) = model else {
                continue;
            };
            items_staged += 1;
            let bytes = item_vertices(model);
            // Pad by up to 16 bytes so the vertex start can be aligned to the 24-byte
            // `MODEL_VERTEX` stride (with 8-byte pool granule), letting all items on a
            // page share one vertex-buffer bind at offset 0 via `vertex_offset`.
            let coming_back = self.item_pool.stats().retiring > 0;
            let handle = match self.item_ranges.get(&mesh) {
                Some(ItemRange::Placed(handle)) => *handle,
                _ => match self.item_pool.alloc(bytes.len() as u64 + 16, 8) {
                    Ok(handle) => handle,
                    // A page is on its way: a later frame tries again.
                    Err(ruthenium_gpu::PoolError::Growing) => {
                        self.items_wanted.push(mesh);
                        continue;
                    }
                    // So is room that was let go, once the frames that used it are done.
                    Err(ruthenium_gpu::PoolError::Full) if coming_back => {
                        self.items_wanted.push(mesh);
                        continue;
                    }
                    Err(e) => {
                        let why = if e == ruthenium_gpu::PoolError::TooLarge {
                            ItemRange::TooLarge
                        } else {
                            self.items_short = true;
                            ItemRange::NoRoom
                        };
                        self.item_ranges.insert(mesh, why);
                        self.stats.overflowed += 1;
                        continue;
                    }
                },
            };
            let copied = self.item_pool.resolve(handle).and_then(|r| {
                let aligned = r.offset.next_multiple_of(VERTEX_BYTES as u64);
                let ticket = uploads.upload_buffer(r.buffer, aligned, &bytes).ok()?;
                Some((r.buffer, (aligned / VERTEX_BYTES as u64) as i32, ticket))
            });
            match copied {
                Some((buffer, base_vertex, ticket)) => {
                    self.item_ranges.insert(
                        mesh,
                        ItemRange::Copied {
                            handle,
                            buffer,
                            base_vertex,
                            ticket,
                        },
                    );
                    self.items_copied.push(mesh);
                }
                None => {
                    self.item_ranges.insert(mesh, ItemRange::Placed(handle));
                    self.items_wanted.push(mesh);
                }
            }
        }
        if self.upload.is_none()
            && let Some(range) = self.pool.resolve(self.range)
        {
            // Full for now: the next frame tries again.
            self.upload = uploads
                .upload_buffer(range.buffer, range.offset, &self.bytes)
                .ok();
            if self.upload.is_some() {
                self.bytes = Vec::new();
            }
        }
    }

    /// Lets go of the items' models that have not been drawn for a while, some at a time, so
    /// that those with no room are asked for again; looked for again later if there are none.
    fn make_item_room(&mut self, uploads: &UploadRing) {
        self.items_swept = self.items_clock;
        let held = self.item_ranges.iter().filter_map(|(&mesh, r)| match *r {
            ItemRange::Ready { handle, drawn, .. } => {
                Some((mesh, drawn, self.item_pool.resolve(handle)?.size))
            }
            _ => None,
        });
        let gone = items_to_let_go(held, self.items_clock, ITEM_ROOM);
        if gone.is_empty() {
            return;
        }
        // (The last frame recorded may still draw with them, as far as is known here.)
        let users = ruthenium_gpu::Users::until_frame(
            uploads.completed().frame + ruthenium_gpu::MAX_FRAMES_IN_FLIGHT as u64,
        );
        for mesh in gone {
            if let Some(ItemRange::Ready { handle, .. }) = self.item_ranges.remove(&mesh) {
                self.item_pool.retire(handle, users);
            }
        }
        self.items_short = false;
        self.item_ranges
            .retain(|_, r| !matches!(r, ItemRange::NoRoom));
        let ranges = &self.item_ranges;
        self.block_meshes.retain(|id, _| ranges.contains_key(id));
        let meshes = &self.block_meshes;
        self.block_mesh_ids.retain(|_, id| meshes.contains_key(id));
        self.outlines.forget();
        // What was gathered with them, or without those that had no room, is gathered anew.
        self.held_assets_rev = self.held_assets_rev.wrapping_add(1);
    }

    /// Notes whether the models can be read: after the frame's `UploadRing::record`.
    pub fn note_ready(&mut self, uploads: &UploadRing) {
        if !self.ready {
            self.ready = self.upload.is_some_and(|t| uploads.is_ready(t));
        }
        if !self.items_copied.is_empty() {
            let ranges = &mut self.item_ranges;
            let drawn = self.items_clock;
            self.items_copied.retain(|&mesh| {
                let Some(range) = ranges.get_mut(&mesh) else {
                    return false;
                };
                if let ItemRange::Copied {
                    handle,
                    buffer,
                    base_vertex,
                    ticket,
                } = *range
                {
                    if uploads.is_ready(ticket) {
                        *range = ItemRange::Ready {
                            handle,
                            buffer,
                            base_vertex,
                            drawn,
                        };
                        self.held_assets_rev = self.held_assets_rev.wrapping_add(1);
                        return false;
                    }
                    true
                } else {
                    false
                }
            });
        }
    }

    /// The skins that are wanted and have not been asked for.
    pub fn take_skin_requests(&mut self) -> Vec<Arc<SkinSource>> {
        self.skins.take_requests()
    }

    /// The answer to one of [`Self::take_skin_requests`].
    pub fn skin_found(&mut self, source: &Arc<SkinSource>, skin: LoadedSkin) {
        self.skins.found(source, skin);
    }

    /// Starts a frame's gathering.
    pub fn begin(&mut self) {
        if std::mem::take(&mut self.pending_texture_arrival) {
            self.held_assets_rev = self.held_assets_rev.wrapping_add(1);
            self.player_plan.invalidate();
            self.block_plan.invalidate();
            self.section_cache.clear();
            self.worn_assets.clear();
            self.worn_pictures[0].clear();
            self.worn_pictures[1].clear();
            self.patterns.clear();
            self.banner_pictures = None;
            self.villager_clothes_cache.clear();
            self.mob_cache.clear_textures();
            self.cached_item_frames.clear();
            self.cached_stands.clear();
        }
        self.instances.clear();
        self.player_plan.active_this_frame = false;
        self.player_plan.glowing = 0;
        self.plan_limbs_at = None;
        self.player_plan_max_dist = 0.0;
        self.block_plan.active_this_frame = false;
        self.block_plan.frame_sections.clear();
        self.block_plan.frame_view = None;
        self.outline_marks.clear();
        self.lit_quads.iter_mut().for_each(Vec::clear);
        self.bolt_quads.clear();
        self.world_lines.clear();
        self.display_texts.clear();
        self.maps.clear_runs();
        if self.display_laid.len() >= KEPT_DISPLAY_TEXTS {
            self.display_laid.clear();
            self.display_laid_arena.clear();
            self.display_rev = self.display_rev.wrapping_add(1);
            self.display_bg_rank.clear();
            self.display_bg_in_ids.clear();
            self.display_bg_perm.clear();
            self.entity_tick.invalidate();
        }
        self.over_displays = None;
        self.water_mask = None;
        self.sorted.clear();
        self.hand.clear();
        self.hand_sorted.clear();
        self.hand_fire.clear();
        self.activation.clear();
        self.activation_sorted.clear();
        self.activation_view = None;
        self.gui.iter_mut().for_each(Vec::clear);
        self.skins.begin();
        self.refresh_local_time();
        self.owner = None;
        self.active_block_animated = 0;
        self.runs.clear();
        self.name_runs.clear();
        if self.signs.len() >= KEPT_SIGNS {
            self.signs.clear();
            self.sign_arena.clear();
            self.sign_rev = self.sign_rev.wrapping_add(1);
        }
        if self.names.len() >= KEPT_NAMES {
            self.names.clear();
            self.named_arena.clear();
            self.named_rev = self.named_rev.wrapping_add(1);
            self.name_rank_count = 0;
            self.name_rank_gen = 0;
            self.name_stable_ids.clear();
        }
        if self.player_cache_arena.len() >= KEPT_PLAYERS {
            self.player_cache_arena.clear();
            self.player_cache_by_id.clear();
            self.player_cache_rev = self.player_cache_rev.wrapping_add(1);
            self.player_tick.invalidate();
        }
        if self.cached_item_frames.len() >= 1024 {
            self.cached_item_frames.clear();
        }
        if self.cached_dropped_items.len() >= 1024 {
            self.cached_dropped_items.clear();
        }
        if self.cached_stands.len() >= 512 {
            self.cached_stands.clear();
        }
        if self.entity_shadows.len() >= 1024 {
            self.entity_shadows.clear();
        }
        self.non_avatar_slice = (0, 0);
        self.shadows.clear();
        self.over = None;
        self.stats = BlockEntityStats {
            overflowed: self.stats.overflowed,
            ..BlockEntityStats::default()
        };
    }

    /// Bitmask of animated block-atlas sprite indices referenced by gathered models/items.
    pub fn active_block_animated(&self) -> u128 {
        self.active_block_animated
    }

    /// Adds the block entities of a section in view, as the level has them now: one whose
    /// block has changed since the section was meshed is left out.
    #[allow(clippy::too_many_arguments)]
    pub fn gather(
        &mut self,
        key: SectionKey,
        list: &SectionEntities,
        terrain: &Terrain,
        table: &BlockTable,
        frame: &Frame,
        partial: f32,
        camera: [f64; 3],
        view: &View,
        textures: &TextureTable,
        mut marks: Option<&mut crate::block_marks::BlockMarks>,
    ) {
        self.stats.sections += 1;
        let Some(column) = terrain.column(key[0], key[2]) else {
            return;
        };
        let sec_x = key[0] << 4;
        let sec_y = key[1] << 4;
        let sec_z = key[2] << 4;
        let has_lids = has_open_lid(key, &frame.lids);
        let has_breaking = marks.is_some() && has_breaking(key, list, &frame.breaking);
        let chest_row = usize::from(self.christmas);
        if !has_lids && !has_breaking {
            let cached = self.cached_section(key, list, terrain, column, table, textures);
            self.gather_cached(
                [sec_x, sec_y, sec_z],
                &cached,
                column,
                frame,
                partial,
                camera,
                view,
                textures,
            );
            return;
        }
        for &(at, state) in list {
            let pos = [
                sec_x + i32::from(at[0]),
                sec_y + i32::from(at[1]),
                sec_z + i32::from(at[2]),
            ];
            let dx = f64::from(pos[0]) + 0.5 - camera[0];
            let dy = f64::from(pos[1]) + 0.5 - camera[1];
            let dz = f64::from(pos[2]) + 0.5 - camera[2];
            let away = dx * dx + dy * dy + dz * dz;
            if away >= portal::reach_sq(Kind::of(u32::from(state))) {
                continue;
            }
            // Its model reaches a block beyond its own at most, a banner two up.
            let bx = (pos[0] - view.block[0]) as f32;
            let by = (pos[1] - view.block[1]) as f32;
            let bz = (pos[2] - view.block[2]) as f32;
            if !view.sees(
                [bx - 1.0, by - 1.0, bz - 1.0],
                [bx + 3.0, by + 3.0, bz + 3.0],
            ) {
                continue;
            }
            let state = u32::from(state);
            let probe = terrain.probe_in(column, pos);
            if u32::from(probe.block) != state {
                continue;
            }
            let Some(kind) = Kind::of(state) else {
                continue;
            };
            let lit = |p: ruthenium_sim::scene::Probe| {
                let info = table.state(u32::from(p.block));
                if info.flags & crate::terrain::table::StateInfo::EMISSIVE != 0 {
                    (15, 15)
                } else {
                    (p.block_light.max(info.light_emission), p.sky_light)
                }
            };
            let lid = |at: [i32; 3]| {
                if !has_lids {
                    return 0.0;
                }
                frame
                    .lids
                    .binary_search_by_key(&at, |l| l.pos)
                    .map_or(0.0, |i| {
                        let l = frame.lids[i];
                        l.old + partial * (l.now - l.old)
                    })
            };
            let (mut block, mut sky) = lit(probe);
            let mut open = match kind {
                Kind::Chest(_) | Kind::Shulker(_) => lid(pos),
                _ => 0.0,
            };
            // A double chest opens and is lit as one.
            if let Kind::Chest(_) = kind
                && let Some(towards) = place::other_half(state)
            {
                let other = towards.step(pos);
                let other_probe = if other[0] >> 4 == key[0] && other[2] >> 4 == key[2] {
                    Some(terrain.probe_in(column, other))
                } else {
                    terrain.probe(other)
                };
                if let Some(p) =
                    other_probe.filter(|p| place::is_other_half(state, u32::from(p.block)))
                {
                    let (b, s) = lit(p);
                    (block, sky) = (block.max(b), sky.max(s));
                    open = open.max(lid(other));
                }
            }
            let origin = [
                bx + view.offset[0],
                by + view.offset[1],
                bz + view.offset[2],
            ];
            let place = Placed {
                origin,
                light: record_light(block, sky),
            };
            if let Kind::Sign { hanging, wall } = kind {
                self.add_sign(pos, state, [hanging, wall], column, frame, place, away);
                self.stats.drawn += 1;
                continue;
            }
            if let Kind::EndPortal | Kind::EndGateway = kind {
                self.add_end_block(kind, state, origin, textures);
                self.stats.drawn += 1;
                continue;
            }
            let usable = |id: Option<TextureId>| id.filter(|t| textures.is_ready(*t));
            let first = self.instances.len();
            match kind {
                Kind::Chest(chest) => {
                    let (model, half) = place::chest_half(state);
                    let Some((texture, opaque)) = self
                        .chest_picture(chest, chest_row, half_index(half))
                        .filter(|(t, _)| textures.is_ready(*t))
                    else {
                        continue;
                    };
                    let pose = if open > 0.0 {
                        Pose::Chest(open)
                    } else {
                        Pose::Rest
                    };
                    let layer = if opaque { SOLID } else { CUTOUT };
                    self.add(kind, state, model, pose, place, layer, texture, WHITE);
                }
                Kind::Shulker(dye) => {
                    let i = dye.map_or(0, |d| usize::from(d) + 1);
                    let Some((texture, opaque)) = self
                        .shulker_picture(i)
                        .filter(|(t, _)| textures.is_ready(*t))
                    else {
                        continue;
                    };
                    // Closed shulkers form a sealed 16x16x16 box; when their texture has no
                    // cutout holes, backface-culled `SOLID` enables Early-Z and skips `discard`.
                    let layer = if opaque && open == 0.0 {
                        SOLID
                    } else {
                        CUTOUT_FACES
                    };
                    self.add(
                        kind,
                        state,
                        Model::Shulker,
                        Pose::Shulker(open),
                        place,
                        layer,
                        texture,
                        WHITE,
                    );
                }
                Kind::Skull { skull, .. } => {
                    let model = Model::Skull(skull);
                    let still = Pose::Skull(0.0);
                    let (layer, texture) = if skull == Skull::Player
                        && let Some(owner) = self.owner(column, pos)
                    {
                        let Some(look) = self.skins.look(&owner, textures) else {
                            continue;
                        };
                        (skin_layer(&look), look.body)
                    } else {
                        let i = SKULLS.iter().position(|s| *s == skull).unwrap_or(0);
                        let Some((texture, opaque)) =
                            self.skull_picture(i).filter(|(t, _)| textures.is_ready(*t))
                        else {
                            continue;
                        };
                        let layer = if opaque && skull != Skull::Player {
                            SOLID
                        } else {
                            CUTOUT_FACES
                        };
                        (layer, texture)
                    };
                    self.add(kind, state, model, still, place, layer, texture, WHITE);
                    self.sort(first, layer);
                }
                Kind::Sign { .. } | Kind::EndPortal | Kind::EndGateway => {}
                Kind::Bell | Kind::Conduit | Kind::DecoratedPot | Kind::CopperGolemStatue(_) => {
                    let special =
                        special_blocks::CachedSpecial::of(pos, state, kind, place.light, column);
                    self.add_special_block(&special, origin, frame, partial, textures);
                }
                Kind::EnchantingTable => {
                    let at = frame
                        .enchant_tables
                        .binary_search_by_key(&pos, |t| t.pos)
                        .map(|i| frame.enchant_tables[i]);
                    let book = self.mob_texture(book::TEXTURE, textures);
                    let (Ok(at), Some(book), true) = (at, book, self.enchant_book_shown) else {
                        continue;
                    };
                    self.add_enchant_book(at.at(partial), place, book);
                }
                Kind::Banner { dye, wall } => {
                    let (pole, flag) = if wall {
                        (Model::WallBanner, Model::WallFlag)
                    } else {
                        (Model::StandingBanner, Model::StandingFlag)
                    };
                    // The cloth's two pictures are looked up once.
                    let [cloth, base] = self.banner_cloth_pictures();
                    let Some(cloth) = usable(cloth) else {
                        continue;
                    };
                    let wave = Pose::Flag(place::banner_phase(pos, frame.game_time, partial));
                    self.add(kind, state, pole, Pose::Rest, place, SOLID, cloth, WHITE);
                    // The flag is posed once for its cloth and all that is on it.
                    self.pose_parts(kind, state, flag, wave);
                    let ground = record_colour(DYE_COLOURS[usize::from(dye)]);
                    let mut pat_place = 0u32;
                    if let Some(base) = usable(base) {
                        if self.banner_base_opaque {
                            self.add_posed(kind, place, SOLID, base, ground);
                        } else {
                            self.add_posed(kind, place, SOLID, cloth, WHITE);
                            self.add_posed_place(kind, place, PATTERN, pat_place, base, ground);
                            pat_place += 1;
                        }
                    } else {
                        self.add_posed(kind, place, SOLID, cloth, WHITE);
                    }
                    self.read_patterns(column, pos);
                    for n in 0..self.banner_layers.len() {
                        let (texture, colour) = self.banner_layers[n];
                        if textures.is_ready(texture) {
                            self.add_posed_place(kind, place, PATTERN, pat_place, texture, colour);
                            pat_place += 1;
                        }
                    }
                }
            }
            if has_breaking
                && let Some((_, stage)) = frame.breaking.iter().find(|(p, _)| *p == pos)
                && let Some(marks) = marks.as_deref_mut()
            {
                // Each physical part casts one decal. The pattern layers repeat the banner cloth.
                let parts = self.instances[first..]
                    .iter()
                    .filter(|part| part.batch.0 != PATTERN)
                    .map(|part| {
                        let (layer, _, first_quad) = part.batch;
                        let faces = &self.models.quads()
                            [first_quad as usize..(first_quad + part.quads) as usize];
                        (layer >= SKIN, part.transform, faces)
                    });
                marks.add_model_block(*stage, parts, origin, view);
            }
            self.stats.drawn += 1;
        }
    }

    /// Returns a validated per-section cache of pre-resolved block-entity descriptors,
    /// building and caching it on first visit or after any column/light/block-entity change.
    fn cached_section(
        &mut self,
        key: SectionKey,
        list: &SectionEntities,
        terrain: &Terrain,
        column: &Arc<ruthenium_sim::world::Column>,
        table: &BlockTable,
        textures: &TextureTable,
    ) -> Arc<CachedSection> {
        let epoch = terrain.epoch();
        let stamp = terrain.stamp();
        let christmas = self.christmas;
        let skins_under_cap = self.skins.is_under_cap();
        let skins_rev = self.skins.revision();
        if let Some(c) = self.section_cache.get(&key)
            && !c.incomplete
            && c.epoch == epoch
            && c.made_from(column, list)
            && (!c.cross_chunk || c.terrain_stamp == stamp)
            && c.christmas == christmas
            && c.skins_rev
                .is_none_or(|rev| skins_under_cap && rev == skins_rev)
        {
            return Arc::clone(c);
        }

        let sec_x = key[0] << 4;
        let sec_y = key[1] << 4;
        let sec_z = key[2] << 4;
        let chest_row = usize::from(christmas);
        let lit = |p: ruthenium_sim::scene::Probe| {
            let info = table.state(u32::from(p.block));
            if info.flags & crate::terrain::table::StateInfo::EMISSIVE != 0 {
                (15, 15)
            } else {
                (p.block_light.max(info.light_emission), p.sky_light)
            }
        };

        let mut cross_chunk = false;
        let mut incomplete = false;
        let mut has_baked_player_skull = false;
        let mut static_parts = Vec::new();
        let mut static_blocks = Vec::new();
        let mut banners = Vec::new();
        let mut banner_patterns = Vec::new();
        let mut signs = Vec::new();
        let mut enchants = Vec::new();
        let mut player_skulls = Vec::new();
        let mut ends = Vec::new();
        let mut specials = Vec::new();

        for &(at, raw_state) in list {
            let pos = [
                sec_x + i32::from(at[0]),
                sec_y + i32::from(at[1]),
                sec_z + i32::from(at[2]),
            ];
            let state = u32::from(raw_state);
            let probe = terrain.probe_in(column, pos);
            if u32::from(probe.block) != state {
                continue;
            }
            let Some(kind) = Kind::of(state) else {
                continue;
            };
            let (mut block, mut sky) = lit(probe);
            if let Kind::Chest(_) = kind
                && let Some(towards) = place::other_half(state)
            {
                let other = towards.step(pos);
                let other_probe = if other[0] >> 4 == key[0] && other[2] >> 4 == key[2] {
                    Some(terrain.probe_in(column, other))
                } else {
                    cross_chunk = true;
                    terrain.probe(other)
                };
                if let Some(p) =
                    other_probe.filter(|p| place::is_other_half(state, u32::from(p.block)))
                {
                    let (b, s) = lit(p);
                    (block, sky) = (block.max(b), sky.max(s));
                }
            }
            let light = record_light(block, sky);
            match kind {
                Kind::Sign { hanging, wall } => {
                    signs.push(CachedSign {
                        pos,
                        hanging,
                        light,
                        transforms: [
                            place::sign_text(state, hanging, wall, true),
                            place::sign_text(state, hanging, wall, false),
                        ],
                        sign_slot: std::sync::atomic::AtomicU64::new(0),
                    });
                }
                Kind::EnchantingTable => {
                    enchants.push(CachedEnchant { pos, light });
                }
                Kind::EndPortal | Kind::EndGateway => {
                    ends.push(portal::CachedEnd { pos, kind, state });
                }
                Kind::Bell | Kind::Conduit | Kind::DecoratedPot | Kind::CopperGolemStatue(_) => {
                    specials.push(special_blocks::CachedSpecial::of(
                        pos, state, kind, light, column,
                    ));
                }
                Kind::Chest(chest) => {
                    let (model, half) = place::chest_half(state);
                    let Some((texture, opaque)) = self
                        .chest_picture(chest, chest_row, half_index(half))
                        .filter(|(t, _)| textures.is_ready(*t))
                    else {
                        incomplete = true;
                        continue;
                    };
                    let layer = if opaque { SOLID } else { CUTOUT };
                    let start = static_parts.len() as u32;
                    self.push_cached_resting(
                        kind,
                        state,
                        model,
                        Pose::Rest,
                        layer,
                        light,
                        WHITE,
                        texture,
                        &mut static_parts,
                    );
                    static_blocks.push(CachedStaticBlock {
                        pos,
                        parts: (start, static_parts.len() as u32),
                    });
                }
                Kind::Shulker(dye) => {
                    let i = dye.map_or(0, |d| usize::from(d) + 1);
                    let Some((texture, opaque)) = self
                        .shulker_picture(i)
                        .filter(|(t, _)| textures.is_ready(*t))
                    else {
                        incomplete = true;
                        continue;
                    };
                    let layer = if opaque { SOLID } else { CUTOUT_FACES };
                    let start = static_parts.len() as u32;
                    self.push_cached_resting(
                        kind,
                        state,
                        Model::Shulker,
                        Pose::Shulker(0.0),
                        layer,
                        light,
                        WHITE,
                        texture,
                        &mut static_parts,
                    );
                    static_blocks.push(CachedStaticBlock {
                        pos,
                        parts: (start, static_parts.len() as u32),
                    });
                }
                Kind::Skull { skull, .. } => {
                    if skull == Skull::Player
                        && let Some(owner) = self.owner(column, pos)
                    {
                        if skins_under_cap
                            && let Some((look, true)) = self.skins.look_cacheable(&owner, textures)
                            && !look.blended
                        {
                            let start = static_parts.len() as u32;
                            let kept = if let Some(kept) = self.resting.get(&state) {
                                kept
                            } else {
                                let outer = place::transform(kind, state);
                                let mut kept = Vec::new();
                                self.models.draw(
                                    Model::Skull(Skull::Player),
                                    Pose::Skull(0.0),
                                    &mut kept,
                                );
                                for p in &mut kept {
                                    p.transform = outer.then_inner(p.transform);
                                }
                                self.resting.entry(state).or_insert(kept)
                            };
                            let inner_opaque = (look.opaque_inners & (1u8 << 1)) != 0;
                            let draw_hat = (look.visible_layers & avatar::part::HAT) != 0;
                            let base_layer = skin_layer(&look);
                            for p in kept {
                                if p.over && !draw_hat {
                                    continue;
                                }
                                let (part_layer, part_place) = if !p.over && inner_opaque {
                                    (SOLID, 0)
                                } else {
                                    (base_layer, u32::from(p.over))
                                };
                                static_parts.push(CachedStaticPart {
                                    batch: (part_layer, part_place, p.first_quad),
                                    quads: p.quads,
                                    transform: p.transform,
                                    light,
                                    colour: WHITE,
                                    texture: look.body,
                                    nearer: is_nearer(kind, part_layer),
                                });
                            }
                            static_blocks.push(CachedStaticBlock {
                                pos,
                                parts: (start, static_parts.len() as u32),
                            });
                            has_baked_player_skull = true;
                        } else {
                            player_skulls.push(CachedPlayerSkull { pos, state, light });
                        }
                        continue;
                    }
                    let i = SKULLS.iter().position(|s| *s == skull).unwrap_or(0);
                    let Some((texture, opaque)) =
                        self.skull_picture(i).filter(|(t, _)| textures.is_ready(*t))
                    else {
                        incomplete = true;
                        continue;
                    };
                    let layer = if opaque && skull != Skull::Player {
                        SOLID
                    } else {
                        CUTOUT_FACES
                    };
                    let start = static_parts.len() as u32;
                    self.push_cached_resting(
                        kind,
                        state,
                        Model::Skull(skull),
                        Pose::Skull(0.0),
                        layer,
                        light,
                        WHITE,
                        texture,
                        &mut static_parts,
                    );
                    static_blocks.push(CachedStaticBlock {
                        pos,
                        parts: (start, static_parts.len() as u32),
                    });
                }
                Kind::Banner { dye, wall } => {
                    let pole = if wall {
                        Model::WallBanner
                    } else {
                        Model::StandingBanner
                    };
                    let [cloth, base] = self.banner_cloth_pictures();
                    let Some(cloth) = cloth.filter(|t| textures.is_ready(*t)) else {
                        incomplete = true;
                        continue;
                    };
                    if base.is_some_and(|t| !textures.is_ready(t)) {
                        incomplete = true;
                    }
                    let pole_start = static_parts.len() as u32;
                    self.push_cached_resting(
                        kind,
                        state,
                        pole,
                        Pose::Rest,
                        SOLID,
                        light,
                        WHITE,
                        cloth,
                        &mut static_parts,
                    );
                    let pole_end = static_parts.len() as u32;
                    self.read_patterns(column, pos);
                    let pat_start = banner_patterns.len() as u32;
                    for &(tex, col) in &self.banner_layers {
                        if textures.is_ready(tex) {
                            banner_patterns.push((tex, col));
                        } else {
                            incomplete = true;
                        }
                    }
                    let pat_end = banner_patterns.len() as u32;
                    banners.push(CachedBanner {
                        pos,
                        wall,
                        light,
                        outer: place::transform(kind, state),
                        cloth,
                        base: base.filter(|t| textures.is_ready(*t)),
                        ground: record_colour(DYE_COLOURS[usize::from(dye)]),
                        pole_parts: (pole_start, pole_end),
                        patterns: (pat_start, pat_end),
                    });
                }
            }
        }

        let built = Arc::new(CachedSection {
            epoch,
            column: Arc::downgrade(column),
            cross_chunk,
            terrain_stamp: stamp,
            christmas,
            incomplete,
            list: list.into(),
            skins_rev: has_baked_player_skull.then_some(skins_rev),
            static_parts,
            static_blocks,
            banners,
            banner_patterns,
            signs,
            enchants,
            player_skulls,
            ends,
            specials,
        });
        if self.section_cache.len() >= 2048 {
            self.section_cache.clear();
        }
        self.section_cache.insert(key, Arc::clone(&built));
        built
    }

    #[allow(clippy::too_many_arguments)]
    fn push_cached_resting(
        &mut self,
        kind: Kind,
        state: u32,
        model: Model,
        pose: Pose,
        layer: u8,
        light: u32,
        colour: u32,
        texture: TextureId,
        out: &mut Vec<CachedStaticPart>,
    ) {
        let nearer = is_nearer(kind, layer);
        if matches!(pose, Pose::Rest | Pose::Shulker(0.0))
            && let Some((first_quad, quads)) = self.models.merged_resting(model)
        {
            out.push(CachedStaticPart {
                batch: (layer, 0, first_quad),
                quads,
                transform: place::transform(kind, state),
                light,
                colour,
                texture,
                nearer,
            });
            return;
        }
        let kept = if let Some(kept) = self.resting.get(&state) {
            kept
        } else {
            let outer = place::transform(kind, state);
            let mut kept = Vec::new();
            self.models.draw(model, pose, &mut kept);
            for p in &mut kept {
                p.transform = outer.then_inner(p.transform);
            }
            self.resting.entry(state).or_insert(kept)
        };
        for p in kept {
            out.push(CachedStaticPart {
                batch: (layer, u32::from(p.over), p.first_quad),
                quads: p.quads,
                transform: p.transform,
                light,
                colour,
                texture,
                nearer,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn gather_cached(
        &mut self,
        sec_origin: [i32; 3],
        cached: &Arc<CachedSection>,
        column: &ruthenium_sim::world::Column,
        frame: &Frame,
        partial: f32,
        camera: [f64; 3],
        view: &View,
        textures: &TextureTable,
    ) {
        let max_dist_sq = VIEW_DISTANCE * VIEW_DISTANCE;
        // Section-level fast path: if every block box in this 16×16×16 section lies
        // strictly inside all 5 frustum planes and within `VIEW_DISTANCE`, skip per-block
        // distance and frustum tests across all static blocks and banners.
        let far_dx = (f64::from(sec_origin[0]) + 0.5 - camera[0])
            .abs()
            .max((f64::from(sec_origin[0]) + 15.5 - camera[0]).abs());
        let far_dy = (f64::from(sec_origin[1]) + 0.5 - camera[1])
            .abs()
            .max((f64::from(sec_origin[1]) + 15.5 - camera[1]).abs());
        let far_dz = (f64::from(sec_origin[2]) + 0.5 - camera[2])
            .abs()
            .max((f64::from(sec_origin[2]) + 15.5 - camera[2]).abs());
        let all_in_range = far_dx * far_dx + far_dy * far_dy + far_dz * far_dz < max_dist_sq;
        let sx = (sec_origin[0] - view.block[0]) as f32;
        let sy = (sec_origin[1] - view.block[1]) as f32;
        let sz = (sec_origin[2] - view.block[2]) as f32;
        let all_visible = all_in_range
            && view.sees_all(
                [sx - 1.0, sy - 1.0, sz - 1.0],
                [sx + 18.0, sy + 18.0, sz + 18.0],
            );
        if !cached.static_blocks.is_empty() || !cached.banners.is_empty() {
            self.block_plan
                .frame_sections
                .push((sec_origin, Arc::clone(cached), all_visible));
            self.block_plan.frame_game_time = frame.game_time;
            self.block_plan.frame_partial = partial;
            self.block_plan.frame_camera = camera;
            self.block_plan.frame_view = Some(*view);
        }
        if cached.signs.is_empty()
            && cached.enchants.is_empty()
            && cached.player_skulls.is_empty()
            && cached.ends.is_empty()
            && cached.specials.is_empty()
        {
            return;
        }
        let origin_base = [
            view.offset[0] - view.block[0] as f32,
            view.offset[1] - view.block[1] as f32,
            view.offset[2] - view.block[2] as f32,
        ];
        let origin_of = |pos: [i32; 3]| -> [f32; 3] {
            [
                pos[0] as f32 + origin_base[0],
                pos[1] as f32 + origin_base[1],
                pos[2] as f32 + origin_base[2],
            ]
        };
        let visible_within = |pos: [i32; 3], reach_sq: f64| -> Option<(f64, [f32; 3])> {
            let dx = f64::from(pos[0]) + 0.5 - camera[0];
            let dy = f64::from(pos[1]) + 0.5 - camera[1];
            let dz = f64::from(pos[2]) + 0.5 - camera[2];
            let away = dx * dx + dy * dy + dz * dz;
            if away >= reach_sq {
                return None;
            }
            if !all_visible {
                let bx = (pos[0] - view.block[0]) as f32;
                let by = (pos[1] - view.block[1]) as f32;
                let bz = (pos[2] - view.block[2]) as f32;
                if !view.sees(
                    [bx - 1.0, by - 1.0, bz - 1.0],
                    [bx + 3.0, by + 3.0, bz + 3.0],
                ) {
                    return None;
                }
            }
            Some((away, origin_of(pos)))
        };
        let check_visible = |pos: [i32; 3]| visible_within(pos, max_dist_sq);

        for s in &cached.signs {
            let (away, origin) = if all_visible {
                let dx = f64::from(s.pos[0]) + 0.5 - camera[0];
                let dy = f64::from(s.pos[1]) + 0.5 - camera[1];
                let dz = f64::from(s.pos[2]) + 0.5 - camera[2];
                (dx * dx + dy * dy + dz * dz, origin_of(s.pos))
            } else {
                let Some(v) = check_visible(s.pos) else {
                    continue;
                };
                v
            };
            self.add_sign_cached(
                s,
                column,
                frame,
                Placed {
                    origin,
                    light: s.light,
                },
                away,
            );
            self.stats.drawn += 1;
        }

        if self.enchant_book_shown
            && !cached.enchants.is_empty()
            && !frame.enchant_tables.is_empty()
            && let Some(book) = self.mob_texture(book::TEXTURE, textures)
        {
            for e in &cached.enchants {
                let Some((_, origin)) = check_visible(e.pos) else {
                    continue;
                };
                if let Ok(i) = frame.enchant_tables.binary_search_by_key(&e.pos, |t| t.pos) {
                    self.add_enchant_book(
                        frame.enchant_tables[i].at(partial),
                        Placed {
                            origin,
                            light: e.light,
                        },
                        book,
                    );
                    self.stats.drawn += 1;
                }
            }
        }

        for e in &cached.ends {
            if let Some((_, origin)) = visible_within(e.pos, portal::reach_sq(Some(e.kind))) {
                self.add_end_block(e.kind, e.state, origin, textures);
                self.stats.drawn += 1;
            }
        }

        for s in &cached.specials {
            if let Some((_, origin)) = check_visible(s.pos) {
                self.add_special_block(s, origin, frame, partial, textures);
                self.stats.drawn += 1;
            }
        }

        for sk in &cached.player_skulls {
            let Some((_, origin)) = check_visible(sk.pos) else {
                continue;
            };
            let Some(kind) = Kind::of(sk.state) else {
                continue;
            };
            let place = Placed {
                origin,
                light: sk.light,
            };
            let (layer, texture) = if let Some(owner) = self.owner(column, sk.pos) {
                let Some(look) = self.skins.look(&owner, textures) else {
                    continue;
                };
                (skin_layer(&look), look.body)
            } else {
                let i = SKULLS.iter().position(|s| *s == Skull::Player).unwrap_or(0);
                let Some((texture, _)) =
                    self.skull_picture(i).filter(|(t, _)| textures.is_ready(*t))
                else {
                    continue;
                };
                (CUTOUT_FACES, texture)
            };
            let first = self.instances.len();
            self.add(
                kind,
                sk.state,
                Model::Skull(Skull::Player),
                Pose::Skull(0.0),
                place,
                layer,
                texture,
                WHITE,
            );
            self.sort(first, layer);
            self.stats.drawn += 1;
        }
    }

    /// Adds the players and mannequins that are in view and in a section that is shown,
    /// with their shadows and their names.
    #[allow(clippy::too_many_arguments)]
    pub fn gather_players(
        &mut self,
        frame: &Frame,
        terrain: &Terrain,
        table: &BlockTable,
        seen: &PlayerView<'_>,
        textures: &TextureTable,
        block_atlas: TextureId,
        mut shown: impl FnMut([i32; 3]) -> bool,
    ) {
        let (view, camera) = (seen.view, seen.camera.position);
        let entities = frame.others(seen.others);
        let atlases = Atlases {
            items: self.item_atlas.filter(|t| textures.is_ready(*t)),
            blocks: Some(block_atlas).filter(|t| textures.is_ready(*t)),
        };
        let axes = seen.camera.axes();
        self.name_basis = nametag::basis(axes, self.nametag_style.scale);
        let name_base_y = self.name_basis.1;
        let name_scale = self.nametag_style.scale;
        let shadow_picture = self
            .shadow_picture
            .filter(|t| self.show_shadows && textures.is_ready(*t));
        // `Entity.getViewScale`.
        let scale = seen.view_scale();
        // Cull visible players and sort nearest-first so opaque armour and skins draw
        // front-to-back for Early-Z rejection of occluded players behind nearer ones.
        // Partition non-avatar entities in the same scan so `gather_entities` skips all
        // avatar records without touching their cache lines again.
        let own_idx = entities.len();
        let skins_under_cap = self.skins.is_under_cap();
        let skins_rev = self.skins.revision();
        let trims_rev = self.trims.revision();
        let trims_under_cap = self.trims.is_under_cap();
        let glint_active = self.gui_glint_options.strength > 0.0
            && self.glint_pictures[0].is_some_and(|t| textures.is_ready(t));
        let glint_item_ready = self.gui_glint_options.strength > 0.0
            && self.glint_pictures[1].is_some_and(|t| textures.is_ready(t));
        let held_assets_rev = self.held_assets_rev;
        let atlas_pair = (atlases.blocks, atlases.items);
        let camera_hidden = if frame.camera_type.is_first_person() {
            frame.camera_entity
        } else {
            None
        };
        let mut order = std::mem::take(&mut self.player_order);
        order.clear();
        let mut visible = std::mem::take(&mut self.player_visible);
        visible.clear();
        let mut player_cache_arena = std::mem::take(&mut self.player_cache_arena);
        let mut player_cache_by_id = std::mem::take(&mut self.player_cache_by_id);
        let mut player_tick = std::mem::take(&mut self.player_tick);
        let tick_hit = !frame.frozen
            && std::sync::Weak::as_ptr(&player_tick.entities) == Arc::as_ptr(entities)
            && player_tick.entities_len == own_idx
            && player_tick.camera_hidden == camera_hidden
            && player_tick.own_entity_id == frame.player.entity_id
            && player_tick.skins_rev == skins_rev
            && player_tick.trims_rev == trims_rev
            && player_tick.held_assets_rev == held_assets_rev
            && player_tick.glint_active == glint_active
            && player_tick.glint_item_ready == glint_item_ready
            && player_tick.hurt_armour == self.hurt_armour
            && player_tick.split_textures == self.split_model_textures
            && player_tick.atlases == atlas_pair
            && player_tick.skins_under_cap == skins_under_cap
            && player_tick.trims_under_cap == trims_under_cap
            && player_tick.local_time == self.local_time
            && player_tick.player_cache_rev == self.player_cache_rev
            && player_tick.nametag_own == self.nametag_style.own;
        if !tick_hit {
            self.non_avatar_entities.clear();
            // Save previous `(entity_id, cache_idx)` sequence so tick rebuilds resolve
            // `cache_idx` in O(1) without 400 `FastMap` hash probes when entity order holds.
            player_tick.prev_cull.clear();
            if player_tick.player_cache_rev == self.player_cache_rev {
                player_tick.prev_cull.extend(
                    player_tick
                        .avatars
                        .iter()
                        .map(|a| (a.entity_id, a.cache_idx)),
                );
            }
            player_tick.cull.clear();
            player_tick.avatars.clear();
            let mut prev_cursor = 0usize;
            let prev_len = player_tick.prev_cull.len();
            for (idx, e) in entities.iter().enumerate() {
                if camera_hidden == Some(e.id) {
                    continue;
                }
                let Some(r) = e.avatar.as_deref() else {
                    if e.is_drawn() {
                        self.non_avatar_entities.push(idx as u32);
                    }
                    continue;
                };
                let cache_idx =
                    if prev_cursor < prev_len && player_tick.prev_cull[prev_cursor].0 == e.id {
                        let ci = player_tick.prev_cull[prev_cursor].1;
                        prev_cursor += 1;
                        ci
                    } else {
                        if prev_cursor < prev_len {
                            prev_cursor += 1;
                        }
                        *player_cache_by_id.entry(e.id).or_insert_with(|| {
                            let slot = player_cache_arena.len() as u32;
                            player_cache_arena.push(PlayerCacheEntry::default());
                            slot
                        })
                    };
                let [width, height] = r.size;
                let reach_base = (width + height + width) / 3.0 * 640.0;
                let pos_stationary = e.position == e.old_position;
                let rot_base_stationary = r.body_rot.0 == r.body_rot.1
                    && r.head_rot.0 == r.head_rot.1
                    && r.vehicle_body.is_none_or(|(o, n)| o == n)
                    && r.old_rot.1 == e.x_rot;
                let angles_stationary = rot_base_stationary
                    && r.swing.is_none()
                    && (e.vehicle.is_some()
                        || !r.alive
                        || (r.walk_speed.0 == 0.0 && r.walk_speed.1 == 0.0));
                use ruthenium_sim::avatar::ArmPose;
                let can_direct_stand = e.vehicle.is_none()
                    && r.alive
                    && r.swing.is_none()
                    && matches!(r.right_arm, ArmPose::Empty | ArmPose::Item)
                    && matches!(r.left_arm, ArmPose::Empty | ArmPose::Item);
                let arm_is_item = u8::from(r.right_arm == ArmPose::Item)
                    | (u8::from(r.left_arm == ArmPose::Item) << 1);
                let block_pos = [
                    e.position[0].floor() as i32,
                    e.position[1].floor() as i32,
                    e.position[2].floor() as i32,
                ];
                let sec_key = [block_pos[0] >> 4, block_pos[1] >> 4, block_pos[2] >> 4];
                let eye_block_stationary = [
                    block_pos[0],
                    (e.position[1] + f64::from(r.eye_height)).floor() as i32,
                    block_pos[2],
                ];
                let can_fast_pose_base = !r.hidden
                    && !r.fall_flying
                    && !r.spin_attack
                    && !r.shaking
                    && !r.upside_down
                    && e.pose != ruthenium_sim::entity::pose::SLEEPING
                    && r.death_time == 0
                    && r.swim == (0.0, 0.0)
                    && r.using.is_none();
                let any_worn = !r.spectator && r.worn.iter().any(|s| !s.is_empty());
                let mut ta_flags = 0u8;
                if r.on_fire {
                    ta_flags |= TA_ON_FIRE;
                }
                if e.pose == ruthenium_sim::entity::pose::CROUCHING {
                    ta_flags |= TA_CROUCHING;
                }
                if r.spectator {
                    ta_flags |= TA_SPECTATOR;
                }
                if r.left_handed {
                    ta_flags |= TA_LEFT_HANDED;
                }
                if r.right_arm != ruthenium_sim::avatar::ArmPose::Spyglass
                    && r.left_arm != ruthenium_sim::avatar::ArmPose::Spyglass
                {
                    ta_flags |= TA_ARM_DEFAULT;
                }
                if e.name.is_some() && (e.id != frame.player.entity_id || self.nametag_style.own) {
                    ta_flags |= TA_HAS_NAME;
                }
                let avatar_slot = player_tick.avatars.len() as u32;
                let dx0 = e.position[0] - camera[0];
                let dy0 = e.position[1] - camera[1];
                let dz0 = e.position[2] - camera[2];
                let away_sq = (dx0 * dx0 + dy0 * dy0 + dz0 * dz0) as f32;
                player_tick.cull.push(TickCull {
                    idx: idx as u32,
                    avatar_slot,
                    entity_id: e.id,
                    away_sq,
                    reach_base,
                    half_w: width * 0.5,
                    height,
                    pos_stationary,
                    pos: e.position,
                    block_pos,
                    sec_key,
                });
                let (
                    name_settled,
                    name_rev,
                    name_slot,
                    name_newest,
                    name_distance_sq,
                    name_below_distance_sq,
                    name_discrete,
                    name_has_below,
                    name_solid_len,
                    name_sheer_len,
                    name_solid_page,
                    name_sheer_page,
                ) = if (ta_flags & TA_HAS_NAME) != 0
                    && let Some(name) = e.name.as_ref()
                    && let Some(cn) = player_cache_arena[cache_idx as usize].cached_name.as_ref()
                    && cn.named_rev == self.named_rev
                    && cn.offset == name.offset
                    && Arc::ptr_eq(&cn.text, &name.text)
                    && self.pages.arrived(cn.newest)
                {
                    let d = f64::from(name.distance);
                    let bd = f64::from(name.below_distance);
                    (
                        true,
                        cn.named_rev,
                        cn.slot,
                        cn.newest,
                        d * d,
                        bd * bd,
                        name.discrete,
                        cn.has_below,
                        cn.solid_len,
                        cn.sheer_len,
                        cn.solid_page,
                        cn.sheer_page,
                    )
                } else {
                    (
                        false,
                        0,
                        0,
                        sign::Needs::default(),
                        0.0,
                        0.0,
                        false,
                        false,
                        [0; 2],
                        [0; 2],
                        [u16::MAX; 2],
                        [u16::MAX; 2],
                    )
                };
                // Pre-validate `meta_settled` & `pose_settled` right while `r` is hot in L1 on
                // 20 Hz tick rebuilds so steady/walking mannequins skip the slow Pass 2 path
                // completely on tick frames (eliminating 20 Hz P99 spikes).
                let (
                    meta_settled,
                    pose_settled,
                    pre_look,
                    pre_can_fast_pose,
                    pre_can_plan,
                    pre_held_valid,
                    pre_held_rev_key,
                ) = {
                    let entry = &player_cache_arena[cache_idx as usize];
                    let skin_look = entry.skin.as_ref().and_then(|(cached_skin, rev, look)| {
                        (skins_under_cap && *rev == skins_rev && Arc::ptr_eq(cached_skin, &r.skin))
                            .then_some(*look)
                    });
                    if let Some(look) = skin_look
                        && can_fast_pose_base
                        && !r.invisible
                        && !look.blended
                        && (PLAN_OUTLINES || e.outline.is_none())
                        && self.models.player_overlays_direct(look.slim)
                        && self.models.armour_matches_player(look.slim)
                        && (!any_worn
                            || entry.worn.as_ref().is_some_and(|w| {
                                trims_under_cap
                                    && w.slim == look.slim
                                    && w.trims_rev == trims_rev
                                    && w.assets_rev == held_assets_rev
                                    && w.glint_active == glint_active
                                    && !w.custom_head
                                    && !w.has_wings
                                    && w.slots[0].matches(&r.worn[0])
                                    && w.slots[1].matches(&r.worn[1])
                                    && w.slots[2].matches(&r.worn[2])
                                    && w.slots[3].matches(&r.worn[3])
                            }))
                    {
                        let cast_left =
                            (self.item_world.as_ref()).and_then(|w| w.cast_left(e.id, r));
                        let mut held_rev_key = [0u64; 2];
                        let mut held_valid = [false; 2];
                        let mut all_held_ok = true;
                        if !r.spectator {
                            for off_hand in [false, true] {
                                let h = usize::from(off_hand);
                                let stack = &r.held[h];
                                if stack.is_empty() {
                                    continue;
                                }
                                let left = off_hand != r.left_handed;
                                if let Some(ch) = entry.held[h].as_ref()
                                    && ch.left == left
                                    && ch.left_handed == r.left_handed
                                    && ch.glint_active == glint_active
                                    && ch.glint_item_ready == glint_item_ready
                                    && ch.assets_rev == held_assets_rev
                                    && ch.skins_rev.is_none_or(|rev| rev == skins_rev)
                                    && ch.atlases == atlas_pair
                                    && ch.local_time.is_none_or(|lt| lt == self.local_time)
                                    && ch.cast == (cast_left == Some(left))
                                    && ch.slot.matches(stack)
                                    && ch.plan_local.is_some()
                                {
                                    held_valid[h] = true;
                                    held_rev_key[h] = entry.held_rev[h];
                                } else {
                                    all_held_ok = false;
                                    break;
                                }
                            }
                        }
                        let worn_rev_key = if any_worn { entry.worn_rev } else { 0 };
                        let app_key = PlayerAppearanceKey {
                            body: look.body,
                            slim: look.slim,
                            spectator: r.spectator,
                            parts_mask: r.parts & look.visible_layers,
                            opaque_inners: look.opaque_inners,
                            hurt: r.hurt,
                            worn_rev: worn_rev_key,
                            held_rev: held_rev_key,
                        };
                        let no_extra = all_held_ok
                            && !r.spectator
                            && !r.hurt
                            && e.vehicle.is_none()
                            && !(look.cape.is_some() && avatar::wears_cape(r))
                            && entry.appearance_key == Some(app_key);
                        if no_extra {
                            let pose_ok =
                                if angles_stationary && let Some(pose) = entry.pose.as_ref() {
                                    let (body, y_rot, x_rot, walk_pos, walk_speed) =
                                        Figure::standing_angles(e, r, 0.0, None);
                                    let pk = PlayerPoseKey {
                                        slim: look.slim,
                                        crouching: e.pose == ruthenium_sim::entity::pose::CROUCHING,
                                        passenger: false,
                                        spectator: false,
                                        left_handed: r.left_handed,
                                        left_arm: r.left_arm as u8,
                                        right_arm: r.right_arm as u8,
                                        scale: r.scale.to_bits(),
                                        body: body.to_bits(),
                                        x_rot: x_rot.to_bits(),
                                        y_rot: y_rot.to_bits(),
                                        walk_pos: walk_pos.to_bits(),
                                        walk_speed: walk_speed.to_bits(),
                                        swing: None,
                                    };
                                    pose.key == pk
                                        && pose.arm_base_turn[0][1] == 0.0
                                        && pose.arm_base_turn[0][2] == 0.0
                                        && pose.arm_base_turn[1][1] == 0.0
                                        && pose.arm_base_turn[1][2] == 0.0
                                } else {
                                    false
                                };
                            let arm_no_yz = pose_ok || can_direct_stand;
                            if arm_no_yz {
                                ta_flags |= TA_NO_EXTRA;
                            }
                            (
                                arm_no_yz,
                                pose_ok,
                                Some(look),
                                true,
                                true,
                                held_valid,
                                held_rev_key,
                            )
                        } else {
                            (false, false, None, false, false, [false; 2], [0; 2])
                        }
                    } else {
                        (false, false, None, false, false, [false; 2], [0; 2])
                    }
                };
                player_tick.avatars.push(TickAvatar {
                    entity_id: e.id,
                    cache_idx,
                    age: r.age,
                    scale: r.scale,
                    height,
                    eye_height: r.eye_height,
                    flags: ta_flags,
                    arm_is_item,
                    pos_stationary,
                    angles_stationary,
                    can_direct_stand,
                    body_rot: r.body_rot,
                    head_rot: r.head_rot,
                    x_rot_pair: (r.old_rot.1, e.x_rot),
                    walk_position: r.walk_position,
                    walk_speed: r.walk_speed,
                    eye_block_stationary,
                    can_fast_pose_base,
                    any_worn,
                    meta_settled,
                    pose_settled,
                    look: pre_look,
                    can_fast_pose: pre_can_fast_pose,
                    can_plan: pre_can_plan,
                    outline: e.outline.map_or(0, record_colour),
                    held_valid: pre_held_valid,
                    held_rev_key: pre_held_rev_key,
                    name_settled,
                    name_rev,
                    name_slot,
                    name_newest,
                    name_distance_sq,
                    name_below_distance_sq,
                    name_discrete,
                    name_has_below,
                    name_solid_len,
                    name_sheer_len,
                    name_solid_page,
                    name_sheer_page,
                });
            }
            // Sort `cull` in-place nearest-first by precomputed `away_sq` so Pass 1 streams
            // sequentially across L1 cache lines and sub-tick `order` skips sorting.
            if player_tick.cull.len() > 1 {
                player_tick
                    .cull
                    .sort_unstable_by(|a, b| a.away_sq.total_cmp(&b.away_sq));
            }
            if !frame.frozen {
                player_tick.entities = Arc::downgrade(entities);
                player_tick.entities_len = own_idx;
                player_tick.camera_hidden = camera_hidden;
                player_tick.own_entity_id = frame.player.entity_id;
                player_tick.skins_rev = skins_rev;
                player_tick.trims_rev = trims_rev;
                player_tick.held_assets_rev = held_assets_rev;
                player_tick.glint_active = glint_active;
                player_tick.glint_item_ready = glint_item_ready;
                player_tick.hurt_armour = self.hurt_armour;
                player_tick.split_textures = self.split_model_textures;
                player_tick.atlases = atlas_pair;
                player_tick.skins_under_cap = skins_under_cap;
                player_tick.trims_under_cap = trims_under_cap;
                player_tick.local_time = self.local_time;
                player_tick.player_cache_rev = self.player_cache_rev;
                player_tick.nametag_own = self.nametag_style.own;
            } else {
                player_tick.entities = std::sync::Weak::new();
                player_tick.entities_len = 0;
            }
        }
        self.non_avatar_slice = (entities.as_ptr() as usize, own_idx);
        let mut last_shown_sec: Option<([i32; 3], bool)> = None;
        let vb = [
            f64::from(view.block[0]),
            f64::from(view.block[1]),
            f64::from(view.block[2]),
        ];
        // (Only one that rides what the player does needs its record for its time.)
        let carried = frame.carrier().is_some();
        // Pass 1: stream compact `player_tick.cull` sequentially in pre-sorted nearest-first order
        // (zero `Box<AvatarRecord>` chases, zero indirect gathers).
        for tc in &player_tick.cull {
            let tick_slot = tc.avatar_slot;
            let dx = tc.pos[0] - camera[0];
            let dy = tc.pos[1] - camera[1];
            let dz = tc.pos[2] - camera[2];
            let away = dx * dx + dy * dy + dz * dz;
            let reach = f64::from(tc.reach_base) * scale;
            // (What is not a number is left out too.)
            if away >= reach * reach || away.is_nan() {
                continue;
            }
            let vehicle = if carried {
                entities[tc.idx as usize].vehicle
            } else {
                None
            };
            let (e_partial, motion) = seen.times(frame, tc.entity_id, vehicle);
            let here = if tc.pos_stationary {
                tc.pos
            } else {
                avatar::position(&entities[tc.idx as usize], motion)
            };
            let half_w = f64::from(tc.half_w);
            let height = f64::from(tc.height);
            let min = [
                (here[0] - half_w - 0.5 - vb[0]) as f32,
                (here[1] - 0.5 - vb[1]) as f32,
                (here[2] - half_w - 0.5 - vb[2]) as f32,
            ];
            let max = [
                (here[0] + half_w + 0.5 - vb[0]) as f32,
                (here[1] + height + 0.5 - vb[1]) as f32,
                (here[2] + half_w + 0.5 - vb[2]) as f32,
            ];
            if !view.sees(min, max) {
                continue;
            }
            let sec_shown = match last_shown_sec {
                Some((k, v)) if k == tc.sec_key => v,
                _ => {
                    let v = shown(tc.block_pos);
                    last_shown_sec = Some((tc.sec_key, v));
                    v
                }
            };
            if !sec_shown {
                continue;
            }
            let vis_idx = visible.len() as u32;
            visible.push(VisiblePlayer {
                away,
                idx: tc.idx,
                partial: e_partial,
                motion,
                here,
                tick_slot,
            });
            order.push((away as f32, vis_idx));
        }
        if let Some(e) = &frame.own
            && !frame.camera_hides(e.id)
            && let Some(r) = e.avatar.as_deref()
        {
            let (e_partial, motion) = seen.times(frame, e.id, e.vehicle);
            let here = avatar::position(e, motion);
            let [width, height] = r.size.map(f64::from);
            let reach = (width + height + width) / 3.0 * 640.0 * scale;
            let dx = e.position[0] - camera[0];
            let dy = e.position[1] - camera[1];
            let dz = e.position[2] - camera[2];
            let away = dx * dx + dy * dy + dz * dz;
            if away < reach * reach && !away.is_nan() {
                let half_w = width * 0.5;
                let min = [
                    (here[0] - half_w - 0.5 - vb[0]) as f32,
                    (here[1] - 0.5 - vb[1]) as f32,
                    (here[2] - half_w - 0.5 - vb[2]) as f32,
                ];
                let max = [
                    (here[0] + half_w + 0.5 - vb[0]) as f32,
                    (here[1] + height + 0.5 - vb[1]) as f32,
                    (here[2] + half_w + 0.5 - vb[2]) as f32,
                ];
                if view.sees(min, max) {
                    let block_pos = [
                        e.position[0].floor() as i32,
                        e.position[1].floor() as i32,
                        e.position[2].floor() as i32,
                    ];
                    let sec_key = [block_pos[0] >> 4, block_pos[1] >> 4, block_pos[2] >> 4];
                    let sec_shown = match last_shown_sec {
                        Some((k, v)) if k == sec_key => v,
                        _ => shown(block_pos),
                    };
                    if sec_shown {
                        let vis_idx = visible.len() as u32;
                        visible.push(VisiblePlayer {
                            away,
                            idx: own_idx as u32,
                            partial: e_partial,
                            motion,
                            here,
                            tick_slot: u32::MAX,
                        });
                        order.push((away as f32, vis_idx));
                    }
                }
            }
        }
        if order.len() > 1 && !order.windows(2).all(|w| w[0].0 <= w[1].0) {
            order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        }
        let flames =
            flames::Flames::new(axes, frame.environment.cardinal_light, table, block_atlas);
        let mut probes = terrain.probe_cache();
        let terrain_epoch = terrain.epoch();
        let terrain_stamp = terrain.stamp();
        let leg_sc = 0.005_f32.sin_cos();
        // Memoize `(age_bits, bob_x, bob_z, sx, cx, sz, cz)` and 4-slot local arm transforms
        // `(local_r, local_l, local_r_z, local_l_z)` indexed by `(slim | (crouching << 1))`
        // across players (zero slim/wide thrashing, fast `then_y_stand` for both standing & walking).
        let mut last_bob: Option<(u32, f32, f32, f32, f32, f32, f32)> = None;
        type LocalArmEntry = (u32, Affine, Affine, Affine, Affine);
        let mut last_local_arms: [Option<LocalArmEntry>; 4] = [None; 4];
        #[derive(Clone, Copy, PartialEq, Eq)]
        struct StandingPoseCacheKey {
            flags: u8, // bit 0: slim, bit 1: crouching, bits 2..=3: arm_is_item
            scale: u32,
            body: u32,
            y_rot: u32,
            x_rot: u32,
            walk_pos: u32,
            walk_speed: u32,
        }
        #[derive(Clone, Copy)]
        struct StandingPoseCacheVal {
            local_stand: Affine,
            non_arm_limbs: [Affine; 4],
            arm_x: [f32; 2],
        }
        let mut standing_pose_cache: [(Option<StandingPoseCacheKey>, StandingPoseCacheVal); 8] = [(
            None,
            StandingPoseCacheVal {
                local_stand: Affine::IDENTITY,
                non_arm_limbs: [Affine::IDENTITY; 4],
                arm_x: [0.0; 2],
            },
        );
            8];
        let mut standing_pose_cursor = 0usize;
        #[derive(Clone, Copy, PartialEq, Eq)]
        struct PosedArmCacheKey {
            /// Unique linear+Y-offset fingerprint of a standing `local_stand` (`[m00, m02, m11, m13]`).
            stand_sig: [u32; 4],
            flags: u8, // bit 0: slim, bit 1: crouching
            age_bits: u32,
            r_arm_x: u32,
            l_arm_x: u32,
        }
        #[derive(Clone, Copy)]
        struct PosedArmCacheVal {
            r_arm: Affine,
            l_arm: Affine,
            held_r: Affine,
            held_l: Affine,
        }
        let mut posed_arm_cache: [(Option<PosedArmCacheKey>, PosedArmCacheVal); 8] = [(
            None,
            PosedArmCacheVal {
                r_arm: Affine::IDENTITY,
                l_arm: Affine::IDENTITY,
                held_r: Affine::IDENTITY,
                held_l: Affine::IDENTITY,
            },
        ); 8];
        let mut posed_arm_cursor = 0usize;
        let plan_usable = self.player_plan.valid
            && !self.player_plan.players.is_empty()
            && self.player_plan.skins_rev == skins_rev
            && self.player_plan.trims_rev == trims_rev
            && self.player_plan.held_assets_rev == held_assets_rev
            && self.player_plan.glint_active == glint_active
            && self.player_plan.glint_item_ready == glint_item_ready
            && self.player_plan.hurt_armour == self.hurt_armour
            && self.player_plan.split_textures == self.split_model_textures;
        let mut plan_ok = plan_usable;
        let mut plan_matched = 0usize;
        let mut plan_glowing = 0u32;
        let mut plan_eligible_count = 0usize;
        if !plan_usable {
            self.instances.reserve(order.len() * 4);
        }
        let mut max_plan_away_sq = 0.0f64;
        let mut max_plan_scale = 0.0f32;
        let stride = self.player_plan.player_stride;
        for &(_, vis_idx) in &order {
            let VisiblePlayer {
                away,
                idx,
                partial,
                motion,
                here,
                tick_slot,
            } = visible[vis_idx as usize];
            // Its flames (`displayFireAnimation`), whichever way it is drawn itself, and
            // of one that can't be seen as well.
            let may_burn = tick_slot == u32::MAX
                || player_tick.avatars[tick_slot as usize].flags & TA_ON_FIRE != 0;
            if may_burn
                && atlases.blocks.is_some()
                && let Some(e) = if idx as usize == own_idx {
                    frame.own.as_ref()
                } else {
                    entities.get(idx as usize)
                }
                && let Some(r) = e.avatar.as_deref()
                && r.on_fire
                && !r.spectator
            {
                let eyes = [here[0], here[1] + f64::from(r.eye_height), here[2]];
                let sky =
                    (probes.probe(eyes.map(|c| c.floor() as i32))).map_or(15, |p| p.sky_light);
                let mut from: [f32; 3] = std::array::from_fn(|i| (here[i] - camera[i]) as f32);
                // (`AvatarRenderer.getRenderOffset`.)
                if e.pose == ruthenium_sim::entity::pose::CROUCHING {
                    from[1] -= r.scale * 2.0 / 16.0;
                }
                flames.add(from, r.size, sky, &mut self.lit_quads[LIT_CUTOUT]);
                self.active_block_animated |= flames.anims;
            }
            // Ultra-fast settled sub-tick path: skips `entities[idx]` and `Box<AvatarRecord>`
            // heap dereferences completely across ALL standing, turning, and walking settled
            // players (with or without held items) in `crowd`!
            if tick_slot != u32::MAX && plan_ok {
                let ta = &player_tick.avatars[tick_slot as usize];
                let has_name = (ta.flags & TA_HAS_NAME) != 0;
                if ta.meta_settled
                    && (ta.pose_settled || ta.can_direct_stand)
                    && ta.can_fast_pose
                    && ta.can_plan
                    && (ta.flags & (TA_NO_EXTRA | TA_ARM_DEFAULT | TA_SPECTATOR))
                        == (TA_NO_EXTRA | TA_ARM_DEFAULT)
                    && (!has_name
                        || (ta.name_settled
                            && ta.name_rev == self.named_rev
                            && self.pages.arrived(ta.name_newest)))
                {
                    let entry = &mut player_cache_arena[ta.cache_idx as usize];
                    let matched_slot = if entry.plan_slot.0 == self.player_plan.plan_gen {
                        Some(entry.plan_slot.1)
                    } else if let Some(&s) = self.player_plan.player_slots.get(&ta.entity_id) {
                        entry.plan_slot = (self.player_plan.plan_gen, s);
                        Some(s)
                    } else {
                        None
                    }
                    .filter(|&s| {
                        self.player_plan
                            .players
                            .get(s as usize)
                            .is_some_and(|&(pid, rev)| {
                                pid == ta.entity_id && rev == entry.appearance_rev
                            })
                    });
                    let look = ta.look.expect("settled");
                    let crouching = (ta.flags & TA_CROUCHING) != 0;
                    let direct_pose = if matched_slot.is_some() {
                        if ta.pose_settled {
                            entry.pose.as_ref().map(|p| {
                                (
                                    p.local_stand,
                                    p.non_arm_limbs,
                                    [p.arm_base_turn[0][0], p.arm_base_turn[1][0]],
                                    true,
                                )
                            })
                        } else {
                            let body = ruthenium_javamath::mth::rot_lerp(
                                motion,
                                ta.body_rot.0,
                                ta.body_rot.1,
                            );
                            let head_rot = ruthenium_javamath::mth::rot_lerp(
                                motion,
                                ta.head_rot.0,
                                ta.head_rot.1,
                            );
                            let y_rot = ruthenium_javamath::mth::wrap_degrees(head_rot - body);
                            let x_rot = ruthenium_javamath::mth::lerp(
                                motion,
                                ta.x_rot_pair.0,
                                ta.x_rot_pair.1,
                            );
                            let walk_pos = ta.walk_position - ta.walk_speed.1 * (1.0 - motion);
                            let walk_speed = ruthenium_javamath::mth::lerp(
                                motion,
                                ta.walk_speed.0,
                                ta.walk_speed.1,
                            )
                            .clamp(0.0, 1.0);
                            let sp_key = StandingPoseCacheKey {
                                flags: u8::from(look.slim)
                                    | (u8::from(crouching) << 1)
                                    | (ta.arm_is_item << 2),
                                scale: ta.scale.to_bits(),
                                body: body.to_bits(),
                                y_rot: y_rot.to_bits(),
                                x_rot: x_rot.to_bits(),
                                walk_pos: walk_pos.to_bits(),
                                walk_speed: walk_speed.to_bits(),
                            };
                            let mut hit = None;
                            for &(k, v) in &standing_pose_cache {
                                if k == Some(sp_key) {
                                    hit = Some(v);
                                    break;
                                }
                            }
                            let val = match hit {
                                Some(v) => Some(v),
                                None => self
                                    .models
                                    .pose_standing_direct(
                                        look.slim,
                                        crouching,
                                        ta.arm_is_item,
                                        ta.scale,
                                        body,
                                        y_rot,
                                        x_rot,
                                        walk_pos,
                                        walk_speed,
                                        leg_sc,
                                    )
                                    .map(|(local_stand, non_arm_limbs, arm_x)| {
                                        let v = StandingPoseCacheVal {
                                            local_stand,
                                            non_arm_limbs,
                                            arm_x,
                                        };
                                        standing_pose_cache[standing_pose_cursor] =
                                            (Some(sp_key), v);
                                        standing_pose_cursor = (standing_pose_cursor + 1) & 7;
                                        v
                                    }),
                            };
                            val.map(|v| (v.local_stand, v.non_arm_limbs, v.arm_x, false))
                        }
                    } else {
                        None
                    };
                    if let Some(slot_u32) = matched_slot
                        && let Some((
                            local_stand,
                            non_arm_limbs,
                            [r_arm_x, l_arm_x],
                            is_static_pose,
                        )) = direct_pose
                    {
                        let slot = slot_u32 as usize;
                        // (Its shape is drawn from the plan: no parts to mark.)
                        self.outline_from(None);
                        self.player_plan.outline[slot] = ta.outline;
                        plan_glowing += u32::from(ta.outline != 0);
                        let eye_block = if ta.pos_stationary {
                            ta.eye_block_stationary
                        } else {
                            [
                                here[0].floor() as i32,
                                (here[1] + f64::from(ta.eye_height)).floor() as i32,
                                here[2].floor() as i32,
                            ]
                        };
                        let light_pair = match entry.light_cache {
                            Some((ep, st, blk, lv))
                                if ep == terrain_epoch
                                    && st == terrain_stamp
                                    && blk == eye_block =>
                            {
                                lv
                            }
                            _ => {
                                let lv = probes
                                    .probe(eye_block)
                                    .map_or((0, 15), |p| (p.block_light, p.sky_light));
                                entry.light_cache =
                                    Some((terrain_epoch, terrain_stamp, eye_block, lv));
                                lv
                            }
                        };
                        let levels = (
                            if (ta.flags & TA_ON_FIRE) != 0 {
                                15
                            } else {
                                light_pair.0
                            },
                            light_pair.1,
                        );
                        let light = record_light(levels.0, levels.1);
                        let from = [
                            (here[0] - camera[0]) as f32,
                            (here[1] - camera[1]) as f32,
                            (here[2] - camera[2]) as f32,
                        ];
                        plan_eligible_count += 1;
                        plan_matched += 1;
                        max_plan_away_sq = max_plan_away_sq.max(away);
                        max_plan_scale = max_plan_scale.max(ta.scale);
                        if self.player_plan.raw_lights[slot] != light {
                            self.player_plan.raw_lights[slot] = light;
                            self.player_plan.raw_lights_dirty = true;
                        }
                        if is_static_pose {
                            let stamp = (from.map(f32::to_bits), entry.pose_rev);
                            if self.player_plan.limb_stamps[slot] != stamp {
                                self.player_plan.limb_stamps[slot] = stamp;
                                self.player_plan.non_arm_dirty = true;
                                self.player_plan.limbs[slot] =
                                    add_world_translation(non_arm_limbs[0], from);
                                self.player_plan.limbs[stride + slot] =
                                    add_world_translation(non_arm_limbs[1], from);
                                self.player_plan.limbs[4 * stride + slot] =
                                    add_world_translation(non_arm_limbs[2], from);
                                self.player_plan.limbs[5 * stride + slot] =
                                    add_world_translation(non_arm_limbs[3], from);
                            }
                        } else {
                            self.player_plan.limb_stamps[slot] = ([u32::MAX; 3], 0);
                            self.player_plan.non_arm_dirty = true;
                            self.player_plan.limbs[slot] =
                                add_world_translation(non_arm_limbs[0], from);
                            self.player_plan.limbs[stride + slot] =
                                add_world_translation(non_arm_limbs[1], from);
                            self.player_plan.limbs[4 * stride + slot] =
                                add_world_translation(non_arm_limbs[2], from);
                            self.player_plan.limbs[5 * stride + slot] =
                                add_world_translation(non_arm_limbs[3], from);
                        }
                        let age = ta.age as f32 + partial;
                        let age_bits = age.to_bits();
                        let pa_key = PosedArmCacheKey {
                            stand_sig: [
                                local_stand.0[0][0].to_bits(),
                                local_stand.0[0][2].to_bits(),
                                local_stand.0[1][1].to_bits(),
                                local_stand.0[1][3].to_bits(),
                            ],
                            flags: u8::from(look.slim) | (u8::from(crouching) << 1),
                            age_bits,
                            r_arm_x: r_arm_x.to_bits(),
                            l_arm_x: l_arm_x.to_bits(),
                        };
                        let mut pa_hit = None;
                        for &(k, v) in &posed_arm_cache {
                            if k == Some(pa_key) {
                                pa_hit = Some(v);
                                break;
                            }
                        }
                        let pa = match pa_hit {
                            Some(v) => v,
                            None => {
                                let (bob_x, _, sx, cx, sz, cz) = match last_bob {
                                    Some((b, bx, bz, sx, cx, sz, cz)) if b == age_bits => {
                                        (bx, bz, sx, cx, sz, cz)
                                    }
                                    _ => {
                                        let (bx, bz) = avatar::Limbs::arm_bob(age);
                                        let (sx, cx) = bx.sin_cos();
                                        let (sz, cz) = bz.sin_cos();
                                        last_bob = Some((age_bits, bx, bz, sx, cx, sz, cz));
                                        (bx, bz, sx, cx, sz, cz)
                                    }
                                };
                                let arm_slot =
                                    usize::from(look.slim) | (usize::from(crouching) << 1);
                                let arm_add_y = if crouching { 3.2 } else { 0.0 };
                                let (local_r, local_l, local_r_z, local_l_z) =
                                    match last_local_arms[arm_slot] {
                                        Some((ab, lr, ll, lrz, llz)) if ab == age_bits => {
                                            (lr, ll, lrz, llz)
                                        }
                                        _ => {
                                            let arm_rest = self.models.player_arm_rest(look.slim);
                                            let lrz = Affine::IDENTITY
                                                .translate([
                                                    arm_rest[0][0] / 16.0,
                                                    (arm_rest[0][1] + arm_add_y) / 16.0,
                                                    arm_rest[0][2] / 16.0,
                                                ])
                                                .rotate_z_sc(sz, cz);
                                            let lr = lrz.rotate_x_sc(sx, cx);
                                            let llz = Affine::IDENTITY
                                                .translate([
                                                    arm_rest[1][0] / 16.0,
                                                    (arm_rest[1][1] + arm_add_y) / 16.0,
                                                    arm_rest[1][2] / 16.0,
                                                ])
                                                .rotate_z_sc(-sz, cz);
                                            let ll = llz.rotate_x_sc(-sx, cx);
                                            last_local_arms[arm_slot] =
                                                Some((age_bits, lr, ll, lrz, llz));
                                            (lr, ll, lrz, llz)
                                        }
                                    };
                                let lr_world = if r_arm_x == 0.0 {
                                    local_stand.then_y_stand(local_r)
                                } else {
                                    local_stand.then_y_stand(local_r_z.rotate_x(r_arm_x + bob_x))
                                };
                                let ll_world = if l_arm_x == 0.0 {
                                    local_stand.then_y_stand(local_l)
                                } else {
                                    local_stand.then_y_stand(local_l_z.rotate_x(l_arm_x - bob_x))
                                };
                                let held_r =
                                    held_arm_world(local_stand, lr_world, look.slim, false);
                                let held_l = held_arm_world(local_stand, ll_world, look.slim, true);
                                let v = PosedArmCacheVal {
                                    r_arm: lr_world,
                                    l_arm: ll_world,
                                    held_r,
                                    held_l,
                                };
                                posed_arm_cache[posed_arm_cursor] = (Some(pa_key), v);
                                posed_arm_cursor = (posed_arm_cursor + 1) & 7;
                                v
                            }
                        };
                        self.player_plan.limbs[2 * stride + slot] =
                            add_world_translation(pa.r_arm, from);
                        self.player_plan.limbs[3 * stride + slot] =
                            add_world_translation(pa.l_arm, from);
                        let held_slots = self.player_plan.held_limb_slots[slot];
                        if held_slots[0] != u32::MAX || held_slots[1] != u32::MAX {
                            let left_handed = (ta.flags & TA_LEFT_HANDED) != 0;
                            for off_hand in [false, true] {
                                let h = usize::from(off_hand);
                                let hl = held_slots[h];
                                if hl != u32::MAX
                                    && let Some(ch) = entry.held[h].as_ref()
                                    && let Some(local) = ch.plan_local
                                {
                                    let left = off_hand != left_handed;
                                    let held_base = if left { pa.held_l } else { pa.held_r };
                                    self.player_plan.limbs[hl as usize] =
                                        add_world_translation(held_base.then_inner(local), from);
                                    self.active_block_animated |= ch.block_animated;
                                }
                            }
                        }
                        self.stats.players += 1;
                        if shadow_picture.is_some() && away < 256.0 {
                            let radius = PLAYER_SHADOW * ta.scale;
                            let power = shadow::power(away, SHADOW_STRENGTH);
                            let ambient = frame.environment.ambient_light;
                            let pos_bits = here.map(f64::to_bits);
                            let radius_bits = radius.to_bits();
                            let power_bits = power.to_bits();
                            let ambient_bits = ambient.to_bits();
                            let cached_hit = entry.shadow_cache.as_ref().is_some_and(|sc| {
                                sc.terrain_epoch == terrain_epoch
                                    && sc.terrain_stamp == terrain_stamp
                                    && sc.sky_darken == seen.sky_darken
                                    && sc.pos_bits == pos_bits
                                    && sc.radius_bits == radius_bits
                                    && sc.power_bits == power_bits
                                    && sc.ambient_bits == ambient_bits
                            });
                            let pieces: &[Piece] = if cached_hit {
                                &entry.shadow_cache.as_ref().expect("checked").pieces
                            } else {
                                let ground = |pos: [i32; 3]| {
                                    let below = probes.probe([pos[0], pos[1] - 1, pos[2]])?;
                                    let bounds = table.shadow_ground(u32::from(below.block))?;
                                    let over = probes.probe(pos)?;
                                    let sky = i32::from(over.sky_light) - seen.sky_darken;
                                    Some(Ground {
                                        bounds,
                                        light: sky.max(i32::from(over.block_light)),
                                    })
                                };
                                self.pieces.clear();
                                shadow::pieces(
                                    here,
                                    radius,
                                    power,
                                    ambient,
                                    ground,
                                    &mut self.pieces,
                                );
                                let sc = entry.shadow_cache.get_or_insert_with(Default::default);
                                sc.terrain_epoch = terrain_epoch;
                                sc.terrain_stamp = terrain_stamp;
                                sc.sky_darken = seen.sky_darken;
                                sc.pos_bits = pos_bits;
                                sc.radius_bits = radius_bits;
                                sc.power_bits = power_bits;
                                sc.ambient_bits = ambient_bits;
                                sc.pieces.clear();
                                sc.pieces.extend_from_slice(&self.pieces);
                                &sc.pieces
                            };
                            let room = MAX_SHADOW_PIECES.saturating_sub(self.shadows.len());
                            self.stats.overflowed += pieces.len().saturating_sub(room) as u64;
                            let clamped_radius = radius.min(32.0);
                            self.shadows
                                .extend(pieces.iter().take(room).map(|&piece| ShadowRun {
                                    origin: from,
                                    radius: clamped_radius,
                                    piece,
                                }));
                        }
                        if has_name
                            && away < ta.name_distance_sq
                            && (!ta.name_discrete
                                || away < nametag::DISCRETE_DISTANCE * nametag::DISCRETE_DISTANCE)
                        {
                            let mut top = from;
                            top[1] += ta.height;
                            if crouching {
                                top[1] += ta.scale * -2.0 / 16.0;
                            }
                            let below = ta.name_has_below && away < ta.name_below_distance_sq;
                            let lift0 = if below { nametag::LINE } else { 0.0 };
                            let flags = if ta.name_discrete {
                                NameRun::DISCRETE
                            } else {
                                0
                            };
                            self.name_runs.push(NameRun {
                                id: ta.entity_id,
                                slot: ta.name_slot,
                                origin: [top[0], top[1] + name_base_y + lift0 * name_scale, top[2]],
                                away: away as f32,
                                solid_len: ta.name_solid_len[0],
                                sheer_len: ta.name_sheer_len[0],
                                solid_page: ta.name_solid_page[0],
                                sheer_page: ta.name_sheer_page[0],
                                line: 0,
                                light: levels,
                                flags,
                            });
                            if below {
                                self.name_runs.push(NameRun {
                                    id: ta.entity_id,
                                    slot: ta.name_slot,
                                    origin: [top[0], top[1] + name_base_y, top[2]],
                                    away: away as f32,
                                    solid_len: ta.name_solid_len[1],
                                    sheer_len: ta.name_sheer_len[1],
                                    solid_page: ta.name_solid_page[1],
                                    sheer_page: ta.name_sheer_page[1],
                                    line: 1,
                                    light: levels,
                                    flags,
                                });
                            }
                        }
                        continue;
                    }
                }
            }
            let idx = idx as usize;
            let e = if idx < own_idx {
                &entities[idx]
            } else {
                frame.own.as_ref().expect("own index present")
            };
            self.outline_from(e.outline);
            let r = e.avatar.as_deref().expect("avatar checked");
            self.owner = self.item_world.as_ref().map(|w| w.avatar(e, r));
            let cast_left = self.owner.and_then(|o| o.cast_left);
            // The local player's head pitches with the camera, which has the mouse's
            // turns the frame has not (F5: behind it, or before it looking back).
            let pitch = (idx == own_idx).then(|| {
                let x_rot = seen.camera.x_rot;
                if frame.camera_type.is_mirrored() {
                    -x_rot
                } else {
                    x_rot
                }
            });
            let ta_opt = (tick_slot != u32::MAX).then(|| player_tick.avatars[tick_slot as usize]);
            let cache_idx = match &ta_opt {
                Some(ta) => ta.cache_idx as usize,
                None => *player_cache_by_id.entry(e.id).or_insert_with(|| {
                    let slot = player_cache_arena.len() as u32;
                    player_cache_arena.push(PlayerCacheEntry::default());
                    slot
                }) as usize,
            };
            let entry = &mut player_cache_arena[cache_idx];
            let meta_settled = ta_opt.as_ref().is_some_and(|ta| ta.meta_settled);
            let look = if meta_settled {
                ta_opt.as_ref().expect("checked").look.expect("settled")
            } else if skins_under_cap
                && let Some((s, rev, l)) = &entry.skin
                && *rev == skins_rev
                && Arc::ptr_eq(s, &r.skin)
            {
                *l
            } else {
                let Some((look, settled)) = self.skins.look_cacheable(&r.skin, textures) else {
                    continue;
                };
                // (Not the last one's while this one is on its way: the plan of players
                // would go by its layers.)
                entry.skin = settled.then(|| (Arc::clone(&r.skin), skins_rev, look));
                look
            };
            let cached_name_slot = entry
                .name_slot
                .filter(|&(rev, _)| rev == self.named_rev)
                .map(|(_, slot)| slot);
            let eye_block = match &ta_opt {
                Some(ta) if ta.pos_stationary => ta.eye_block_stationary,
                _ => [
                    here[0].floor() as i32,
                    (here[1] + f64::from(r.eye_height)).floor() as i32,
                    here[2].floor() as i32,
                ],
            };
            let light = match entry.light_cache {
                Some((ep, st, blk, lv))
                    if ep == terrain_epoch && st == terrain_stamp && blk == eye_block =>
                {
                    lv
                }
                _ => {
                    let lv = probes
                        .probe(eye_block)
                        .map_or((0, 15), |p| (p.block_light, p.sky_light));
                    entry.light_cache = Some((terrain_epoch, terrain_stamp, eye_block, lv));
                    lv
                }
            };
            let levels = (if r.on_fire { 15 } else { light.0 }, light.1);
            let light = record_light(levels.0, levels.1);
            let from = [
                (here[0] - camera[0]) as f32,
                (here[1] - camera[1]) as f32,
                (here[2] - camera[2]) as f32,
            ];
            let cape = (look.cape).filter(|_| !r.invisible && avatar::wears_cape(r));
            let crouching = e.pose == ruthenium_sim::entity::pose::CROUCHING;
            let can_fast_pose = if meta_settled {
                ta_opt.as_ref().expect("checked").can_fast_pose
            } else {
                let base_ok = match &ta_opt {
                    Some(ta) => ta.can_fast_pose_base,
                    None => {
                        !r.hidden
                            && !r.fall_flying
                            && !r.spin_attack
                            && !r.shaking
                            && !r.upside_down
                            && e.pose != ruthenium_sim::entity::pose::SLEEPING
                            && r.death_time == 0
                            && r.swim == (0.0, 0.0)
                            && r.using.is_none()
                    }
                };
                base_ok
                    && self.models.player_overlays_direct(look.slim)
                    && self.models.armour_matches_player(look.slim)
            };
            if can_fast_pose {
                let pose_settled = ta_opt
                    .as_ref()
                    .is_some_and(|ta| ta.pose_settled && entry.pose.is_some());
                if !pose_settled {
                    settle_pose(
                        entry,
                        &self.models,
                        &mut self.player_rev_gen,
                        e,
                        r,
                        look.slim,
                        partial,
                        motion,
                        pitch,
                    );
                    if let Some(ta) = ta_opt
                        && ta.angles_stationary
                    {
                        player_tick.avatars[tick_slot as usize].pose_settled = true;
                    }
                }
                let cached_pose = entry.pose.as_ref().expect("populated above");
                let any_worn = match &ta_opt {
                    Some(ta) => ta.any_worn,
                    None => !r.spectator && r.worn.iter().any(|s| !s.is_empty()),
                };
                let worn_valid = if meta_settled {
                    true
                } else {
                    entry.worn.as_ref().is_some_and(|w| {
                        trims_under_cap
                            && w.slim == look.slim
                            && w.trims_rev == trims_rev
                            && w.assets_rev == held_assets_rev
                            && w.glint_active == glint_active
                            && w.slots[0].matches(&r.worn[0])
                            && w.slots[1].matches(&r.worn[1])
                            && w.slots[2].matches(&r.worn[2])
                            && w.slots[3].matches(&r.worn[3])
                    })
                };
                let age = r.age as f32 + partial;
                let age_bits = age.to_bits();
                let bob = match last_bob {
                    Some((b, bx, bz, sx, cx, sz, cz)) if b == age_bits => (bx, bz, sx, cx, sz, cz),
                    _ => {
                        let (bx, bz) = avatar::Limbs::arm_bob(age);
                        let (sx, cx) = bx.sin_cos();
                        let (sz, cz) = bz.sin_cos();
                        last_bob = Some((age_bits, bx, bz, sx, cx, sz, cz));
                        (bx, bz, sx, cx, sz, cz)
                    }
                };
                let can_plan = if meta_settled {
                    ta_opt.as_ref().expect("checked").can_plan
                } else {
                    !r.invisible
                        && !look.blended
                        && (PLAN_OUTLINES || e.outline.is_none())
                        && entry.skin.is_some()
                };
                if can_plan && (!any_worn || worn_valid) {
                    let (held_rev_key, held_valid) = if meta_settled {
                        let ta = ta_opt.as_ref().expect("checked");
                        (ta.held_rev_key, ta.held_valid)
                    } else {
                        let mut held_rev_key = [0u64; 2];
                        let mut held_valid = [false; 2];
                        let mut all_held_resolved = true;
                        if !r.spectator {
                            for off_hand in [false, true] {
                                let h = usize::from(off_hand);
                                let stack = &r.held[h];
                                if stack.is_empty() {
                                    continue;
                                }
                                let left = off_hand != r.left_handed;
                                let hit = entry.held[h].as_ref().is_some_and(|ch| {
                                    ch.left == left
                                        && ch.left_handed == r.left_handed
                                        && ch.glint_active == glint_active
                                        && ch.glint_item_ready == glint_item_ready
                                        && ch.assets_rev == held_assets_rev
                                        && ch.skins_rev.is_none_or(|rev| rev == skins_rev)
                                        && ch.atlases == atlas_pair
                                        && ch.local_time.is_none_or(|lt| lt == self.local_time)
                                        && ch.cast == (cast_left == Some(left))
                                        && ch.slot.matches(stack)
                                });
                                if hit {
                                    held_valid[h] = true;
                                    if entry.held[h]
                                        .as_ref()
                                        .is_some_and(|ch| ch.plan_local.is_some())
                                    {
                                        held_rev_key[h] = entry.held_rev[h];
                                    }
                                } else if let Some(resolved) = self.resolve_held_hand(
                                    stack,
                                    left,
                                    r.left_handed,
                                    glint_active,
                                    glint_item_ready,
                                    held_assets_rev,
                                    atlases,
                                    textures,
                                ) {
                                    let planned = resolved.plan_local.is_some();
                                    let same = (entry.held[h].as_ref())
                                        .is_some_and(|old| old.draws_as(&resolved));
                                    if !same {
                                        self.player_rev_gen = self.player_rev_gen.wrapping_add(1);
                                        entry.held_rev[h] = self.player_rev_gen;
                                    }
                                    entry.held[h] = Some(resolved);
                                    held_valid[h] = true;
                                    if planned {
                                        held_rev_key[h] = entry.held_rev[h];
                                    }
                                } else {
                                    all_held_resolved = false;
                                }
                            }
                        }
                        let worn_rev_key = if any_worn { entry.worn_rev } else { 0 };
                        let app_key = PlayerAppearanceKey {
                            body: look.body,
                            slim: look.slim,
                            spectator: r.spectator,
                            parts_mask: r.parts & look.visible_layers,
                            opaque_inners: look.opaque_inners,
                            hurt: r.hurt,
                            worn_rev: worn_rev_key,
                            held_rev: held_rev_key,
                        };
                        if entry.appearance_key != Some(app_key) {
                            self.player_rev_gen = self.player_rev_gen.wrapping_add(1);
                            entry.appearance_key = Some(app_key);
                            entry.appearance_rev = self.player_rev_gen;
                        }
                        if tick_slot != u32::MAX && all_held_resolved {
                            let no_extra = !r.spectator
                                && cape.is_none()
                                && (!any_worn
                                    || entry
                                        .worn
                                        .as_ref()
                                        .is_some_and(|w| !w.custom_head && !w.has_wings))
                                && (0..2).all(|h| r.held[h].is_empty() || held_rev_key[h] != 0)
                                && cached_pose.arm_base_turn[0][1] == 0.0
                                && cached_pose.arm_base_turn[0][2] == 0.0
                                && cached_pose.arm_base_turn[1][1] == 0.0
                                && cached_pose.arm_base_turn[1][2] == 0.0;
                            let ta = &mut player_tick.avatars[tick_slot as usize];
                            if no_extra {
                                ta.flags |= TA_NO_EXTRA;
                            } else {
                                ta.flags &= !TA_NO_EXTRA;
                            }
                            ta.look = Some(look);
                            ta.can_fast_pose = true;
                            ta.can_plan = true;
                            ta.held_valid = held_valid;
                            ta.held_rev_key = held_rev_key;
                            ta.meta_settled = true;
                        }
                        (held_rev_key, held_valid)
                    };
                    plan_eligible_count += 1;
                    max_plan_away_sq = max_plan_away_sq.max(away);
                    max_plan_scale = max_plan_scale.max(r.scale);
                    let world_stand = add_world_translation(cached_pose.local_stand, from);
                    let arm_rest = cached_pose.arm_rest(&self.models, look.slim);
                    let (r_arm, l_arm) = if !r.spectator {
                        let local_cache = if cached_pose.arm_base_turn[0] == [0.0; 3]
                            || cached_pose.arm_base_turn[1] == [0.0; 3]
                        {
                            let (_, _, sx, cx, sz, cz) = bob;
                            let arm_slot = usize::from(look.slim) | (usize::from(crouching) << 1);
                            let pair = match last_local_arms[arm_slot] {
                                Some((ab, lr, ll, _, _)) if ab == age_bits => (lr, ll),
                                _ => {
                                    let lrz = Affine::IDENTITY
                                        .translate([
                                            arm_rest[0][0] / 16.0,
                                            (arm_rest[0][1] + cached_pose.arm_add_y) / 16.0,
                                            arm_rest[0][2] / 16.0,
                                        ])
                                        .rotate_z_sc(sz, cz);
                                    let lr = lrz.rotate_x_sc(sx, cx);
                                    let llz = Affine::IDENTITY
                                        .translate([
                                            arm_rest[1][0] / 16.0,
                                            (arm_rest[1][1] + cached_pose.arm_add_y) / 16.0,
                                            arm_rest[1][2] / 16.0,
                                        ])
                                        .rotate_z_sc(-sz, cz);
                                    let ll = llz.rotate_x_sc(-sx, cx);
                                    // (Never where a swing has them: it turns both arms too.)
                                    last_local_arms[arm_slot] = Some((age_bits, lr, ll, lrz, llz));
                                    (lr, ll)
                                }
                            };
                            Some(pair)
                        } else {
                            None
                        };
                        compute_player_arms(world_stand, cached_pose, r, arm_rest, bob, local_cache)
                    } else {
                        (Affine::IDENTITY, Affine::IDENTITY)
                    };
                    let mut world_limbs = [None; 7];
                    let matched_slot =
                        if plan_ok {
                            let cached_s = if entry.plan_slot.0 == self.player_plan.plan_gen {
                                Some(entry.plan_slot.1)
                            } else if let Some(&s) = self.player_plan.player_slots.get(&e.id) {
                                entry.plan_slot = (self.player_plan.plan_gen, s);
                                Some(s)
                            } else {
                                None
                            };
                            cached_s.filter(|&s| {
                                self.player_plan.players.get(s as usize).is_some_and(
                                    |&(pid, rev)| pid == e.id && rev == entry.appearance_rev,
                                )
                            })
                        } else {
                            None
                        };
                    if let Some(slot_u32) = matched_slot {
                        let slot = slot_u32 as usize;
                        plan_matched += 1;
                        let glow = e.outline.map_or(0, record_colour);
                        self.player_plan.outline[slot] = glow;
                        plan_glowing += u32::from(glow != 0);
                        if self.player_plan.raw_lights[slot] != light {
                            self.player_plan.raw_lights[slot] = light;
                            self.player_plan.raw_lights_dirty = true;
                        }
                        let from_bits = from.map(f32::to_bits);
                        let stamp = (from_bits, entry.pose_rev);
                        if self.player_plan.limb_stamps[slot] != stamp {
                            self.player_plan.limb_stamps[slot] = stamp;
                            self.player_plan.non_arm_dirty = true;
                            self.player_plan.limbs[slot] =
                                add_world_translation(cached_pose.non_arm_limbs[0], from);
                            if !r.spectator {
                                self.player_plan.limbs[stride + slot] =
                                    add_world_translation(cached_pose.non_arm_limbs[1], from);
                                self.player_plan.limbs[4 * stride + slot] =
                                    add_world_translation(cached_pose.non_arm_limbs[2], from);
                                self.player_plan.limbs[5 * stride + slot] =
                                    add_world_translation(cached_pose.non_arm_limbs[3], from);
                            }
                        }
                        if !r.spectator {
                            self.player_plan.limbs[2 * stride + slot] = r_arm;
                            self.player_plan.limbs[3 * stride + slot] = l_arm;
                            let held_slots = self.player_plan.held_limb_slots[slot];
                            for off_hand in [false, true] {
                                let h = usize::from(off_hand);
                                let hl = held_slots[h];
                                if hl != u32::MAX
                                    && let Some(ch) = entry.held[h].as_ref()
                                    && let Some(local) = ch.plan_local
                                {
                                    let left = off_hand != r.left_handed;
                                    let arm = if left { l_arm } else { r_arm };
                                    let world_arm =
                                        held_arm_world(world_stand, arm, look.slim, left);
                                    self.player_plan.limbs[hl as usize] =
                                        world_arm.then_inner(local);
                                    self.active_block_animated |= ch.block_animated;
                                }
                            }
                            world_limbs[1] = Some(self.player_plan.limbs[slot]);
                            world_limbs[3] = Some(r_arm);
                            world_limbs[4] = Some(l_arm);
                        }
                    } else {
                        plan_ok = false;
                        if !r.spectator {
                            world_limbs[1] =
                                Some(add_world_translation(cached_pose.non_arm_limbs[0], from));
                            world_limbs[3] = Some(r_arm);
                            world_limbs[4] = Some(l_arm);
                        }
                    }
                    if !r.spectator {
                        if any_worn && let Some(w) = entry.worn.as_ref() {
                            if w.custom_head
                                && let Some(head_world) = world_limbs[1]
                            {
                                let anim_pos = if r.alive {
                                    r.walk_position - r.walk_speed.1 * (1.0 - partial)
                                } else {
                                    0.0
                                };
                                self.add_head_item(
                                    head_world, &r.worn[0], anim_pos, light, atlases, textures,
                                );
                            }
                            if w.has_wings {
                                let player_elytra =
                                    look.cape.filter(|_| r.parts & avatar::part::CAPE != 0);
                                self.add_wings(
                                    world_stand,
                                    &r.worn[1],
                                    false,
                                    cached_pose.key.crouching,
                                    r.elytra.at(partial),
                                    player_elytra,
                                    light,
                                    textures,
                                );
                            }
                        }
                        for off_hand in [false, true] {
                            let h = usize::from(off_hand);
                            if r.held[h].is_empty() || held_rev_key[h] != 0 {
                                continue;
                            }
                            if held_valid[h]
                                && let Some(ch) = entry.held[h].as_ref()
                            {
                                let left = off_hand != r.left_handed;
                                let arm = if left { l_arm } else { r_arm };
                                let world_arm = held_arm_world(world_stand, arm, look.slim, left);
                                self.emit_cached_held_hand(ch, world_arm, light);
                            } else {
                                self.add_held_cached(
                                    world_stand,
                                    r,
                                    look.slim,
                                    off_hand,
                                    light,
                                    &world_limbs,
                                    atlases,
                                    textures,
                                );
                            }
                        }
                    }
                } else {
                    let worn_ref = if worn_valid {
                        entry.worn.as_ref()
                    } else {
                        None
                    };
                    if let Some(w) = self.add_player_parts_fast(
                        cached_pose,
                        worn_ref,
                        from,
                        bob,
                        r,
                        look,
                        partial,
                        light,
                        trims_under_cap,
                        glint_active,
                        atlases,
                        textures,
                    ) {
                        self.player_rev_gen = self.player_rev_gen.wrapping_add(1);
                        entry.worn_rev = self.player_rev_gen;
                        entry.worn = Some(w);
                    }
                }
                // Beside the plan: it swings with every frame.
                if let Some(cape) = cape {
                    let stand = add_world_translation(cached_pose.local_stand, from);
                    let figure = Figure::of_cape(r, stand, cached_pose.body, here, motion);
                    let bend = self.bend_cape(&mut entry.cloth, e, r, &figure, motion, away);
                    self.add_cape(&figure, cape, light, bend.as_ref());
                }
            } else {
                let at = Moment {
                    partial,
                    motion,
                    camera,
                };
                let figure = Figure::new_with_cape(e, r, at, cape.is_some(), pitch);
                // (No cloth is made for players without capes.)
                let bend = cape
                    .and_then(|_| self.bend_cape(&mut entry.cloth, e, r, &figure, motion, away));
                self.add_player_parts(
                    &figure,
                    r,
                    look,
                    crouching,
                    partial,
                    light,
                    atlases,
                    textures,
                    bend.as_ref(),
                );
            }
            self.stats.players += 1;
            // The invisible cast none, whoever sees them. Shadows vanish at 16 blocks (256 sq).
            if shadow_picture.is_some() && !r.invisible && away < 256.0 {
                let radius = PLAYER_SHADOW * r.scale;
                let power = shadow::power(away, SHADOW_STRENGTH);
                let ambient = frame.environment.ambient_light;
                let pos_bits = here.map(f64::to_bits);
                let radius_bits = radius.to_bits();
                let power_bits = power.to_bits();
                let ambient_bits = ambient.to_bits();
                let cached_hit = entry.shadow_cache.as_ref().is_some_and(|sc| {
                    sc.terrain_epoch == terrain_epoch
                        && sc.terrain_stamp == terrain_stamp
                        && sc.sky_darken == seen.sky_darken
                        && sc.pos_bits == pos_bits
                        && sc.radius_bits == radius_bits
                        && sc.power_bits == power_bits
                        && sc.ambient_bits == ambient_bits
                });
                let pieces: &[Piece] = if cached_hit {
                    &entry.shadow_cache.as_ref().expect("checked").pieces
                } else {
                    let ground = |pos: [i32; 3]| {
                        let below = probes.probe([pos[0], pos[1] - 1, pos[2]])?;
                        let bounds = table.shadow_ground(u32::from(below.block))?;
                        let over = probes.probe(pos)?;
                        let sky = i32::from(over.sky_light) - seen.sky_darken;
                        Some(Ground {
                            bounds,
                            light: sky.max(i32::from(over.block_light)),
                        })
                    };
                    self.pieces.clear();
                    shadow::pieces(here, radius, power, ambient, ground, &mut self.pieces);
                    if ta_opt.as_ref().is_some_and(|ta| ta.pos_stationary) {
                        let sc = entry.shadow_cache.get_or_insert_with(Default::default);
                        sc.terrain_epoch = terrain_epoch;
                        sc.terrain_stamp = terrain_stamp;
                        sc.sky_darken = seen.sky_darken;
                        sc.pos_bits = pos_bits;
                        sc.radius_bits = radius_bits;
                        sc.power_bits = power_bits;
                        sc.ambient_bits = ambient_bits;
                        sc.pieces.clear();
                        sc.pieces.extend_from_slice(&self.pieces);
                        &sc.pieces
                    } else {
                        &self.pieces
                    }
                };
                let room = MAX_SHADOW_PIECES.saturating_sub(self.shadows.len());
                self.stats.overflowed += pieces.len().saturating_sub(room) as u64;
                let clamped_radius = radius.min(32.0);
                self.shadows
                    .extend(pieces.iter().take(room).map(|&piece| ShadowRun {
                        origin: from,
                        radius: clamped_radius,
                        piece,
                    }));
            }
            // (The player's own only as the Nametags module has it: vanilla's camera entity
            // has none, LivingEntityRenderer.java:224.)
            let own = e.id == frame.player.entity_id;
            if let Some(name) = e.name.as_ref().filter(|_| !own || self.nametag_style.own) {
                // Its top, lowered with it where it crouches.
                let mut top = from;
                top[1] += r.size[1];
                if crouching {
                    top[1] += r.scale * -2.0 / 16.0;
                }
                let mut emitted_fast = false;
                if tick_slot != u32::MAX {
                    let ta = &mut player_tick.avatars[tick_slot as usize];
                    if !ta.name_settled
                        && let Some(cn) = entry.cached_name.as_ref()
                        && cn.named_rev == self.named_rev
                        && cn.offset == name.offset
                        && Arc::ptr_eq(&cn.text, &name.text)
                        && self.pages.arrived(cn.newest)
                    {
                        ta.name_settled = true;
                        ta.name_rev = cn.named_rev;
                        ta.name_slot = cn.slot;
                        ta.name_newest = cn.newest;
                        let d = f64::from(name.distance);
                        ta.name_distance_sq = d * d;
                        let bd = f64::from(name.below_distance);
                        ta.name_below_distance_sq = bd * bd;
                        ta.name_discrete = name.discrete;
                        ta.name_has_below = cn.has_below;
                        ta.name_solid_len = cn.solid_len;
                        ta.name_sheer_len = cn.sheer_len;
                        ta.name_solid_page = cn.solid_page;
                        ta.name_sheer_page = cn.sheer_page;
                    }
                    if ta.name_settled
                        && ta.name_rev == self.named_rev
                        && self.pages.arrived(ta.name_newest)
                    {
                        if away < ta.name_distance_sq
                            && (!ta.name_discrete
                                || away < nametag::DISCRETE_DISTANCE * nametag::DISCRETE_DISTANCE)
                        {
                            let below = ta.name_has_below && away < ta.name_below_distance_sq;
                            let lift0 = if below { nametag::LINE } else { 0.0 };
                            let flags = if ta.name_discrete {
                                NameRun::DISCRETE
                            } else {
                                0
                            };
                            self.name_runs.push(NameRun {
                                id: e.id,
                                slot: ta.name_slot,
                                origin: [top[0], top[1] + name_base_y + lift0 * name_scale, top[2]],
                                away: away as f32,
                                solid_len: ta.name_solid_len[0],
                                sheer_len: ta.name_sheer_len[0],
                                solid_page: ta.name_solid_page[0],
                                sheer_page: ta.name_sheer_page[0],
                                line: 0,
                                light: levels,
                                flags,
                            });
                            if below {
                                self.name_runs.push(NameRun {
                                    id: e.id,
                                    slot: ta.name_slot,
                                    origin: [top[0], top[1] + name_base_y, top[2]],
                                    away: away as f32,
                                    solid_len: ta.name_solid_len[1],
                                    sheer_len: ta.name_sheer_len[1],
                                    solid_page: ta.name_solid_page[1],
                                    sheer_page: ta.name_sheer_page[1],
                                    line: 1,
                                    light: levels,
                                    flags,
                                });
                            }
                        }
                        emitted_fast = true;
                    }
                }
                if !emitted_fast {
                    let slot = self.add_name_with_hint(
                        e.id,
                        cached_name_slot,
                        name,
                        top,
                        away,
                        levels,
                        axes,
                    );
                    if let Some(slot) = slot {
                        if cached_name_slot != Some(slot) {
                            entry.name_slot = Some((self.named_rev, slot));
                        }
                        if let Some(named) = self.named_arena.get(slot as usize)
                            && let Some(l0) = named.lines[0].as_ref()
                        {
                            let l1 = named.lines[1].as_ref();
                            let obf = l0.obfuscated || l1.is_some_and(|g| g.obfuscated);
                            let newest = l1.map_or(l0.newest, |g| l0.newest.and(g.newest));
                            if !obf && self.pages.arrived(newest) {
                                let solid_len = [
                                    l0.solid.len() as u16,
                                    l1.map_or(0, |g| g.solid.len() as u16),
                                ];
                                let sheer_len = [
                                    l0.sheer.len() as u16,
                                    l1.map_or(0, |g| g.sheer.len() as u16),
                                ];
                                let solid_page = [
                                    l0.solid_page.map_or(u16::MAX, |p| p as u16),
                                    l1.and_then(|g| g.solid_page).map_or(u16::MAX, |p| p as u16),
                                ];
                                let sheer_page = [
                                    l0.sheer_page.map_or(u16::MAX, |p| p as u16),
                                    l1.and_then(|g| g.sheer_page).map_or(u16::MAX, |p| p as u16),
                                ];
                                entry.cached_name = Some(CachedPlayerName {
                                    text: Arc::clone(&name.text),
                                    offset: name.offset,
                                    named_rev: self.named_rev,
                                    slot,
                                    newest,
                                    has_below: l1.is_some(),
                                    solid_len,
                                    sheer_len,
                                    solid_page,
                                    sheer_page,
                                });
                                if tick_slot != u32::MAX {
                                    let ta = &mut player_tick.avatars[tick_slot as usize];
                                    ta.name_settled = true;
                                    ta.name_rev = self.named_rev;
                                    ta.name_slot = slot;
                                    ta.name_newest = newest;
                                    let d = f64::from(name.distance);
                                    ta.name_distance_sq = d * d;
                                    let bd = f64::from(name.below_distance);
                                    ta.name_below_distance_sq = bd * bd;
                                    ta.name_discrete = name.discrete;
                                    ta.name_has_below = l1.is_some();
                                    ta.name_solid_len = solid_len;
                                    ta.name_sheer_len = sheer_len;
                                    ta.name_solid_page = solid_page;
                                    ta.name_sheer_page = sheer_page;
                                }
                            }
                        }
                    }
                }
            }
        }
        if plan_eligible_count > 0 {
            self.player_plan_max_dist = (max_plan_away_sq as f32).sqrt() + 4.0 * max_plan_scale;
        }
        if plan_ok
            && plan_eligible_count > 0
            && plan_matched == self.player_plan.players.len()
            && plan_eligible_count == plan_matched
        {
            self.player_plan.active_this_frame = true;
            self.player_plan.glowing = plan_glowing;
        } else if plan_eligible_count > 0 {
            self.rebuild_player_plan_or_emit(
                &order,
                &visible,
                &mut player_cache_arena,
                &player_cache_by_id,
                &player_tick.avatars,
                frame,
                entities,
                own_idx,
                camera,
                skins_rev,
                trims_rev,
                trims_under_cap,
                held_assets_rev,
                glint_active,
                glint_item_ready,
                plan_eligible_count,
            );
        }
        self.player_cache_arena = player_cache_arena;
        self.player_cache_by_id = player_cache_by_id;
        self.player_tick = player_tick;
        self.player_order = order;
        self.player_visible = visible;
        self.outline_from(None);
    }

    /// Rebuilds [`PersistentPlayerPlan`] when `plan_eligible_count >= 4`, or emits those
    /// few players' skin and armour parts directly into `self.instances` when `< 4`.
    #[allow(clippy::too_many_arguments)]
    fn rebuild_player_plan_or_emit(
        &mut self,
        order: &[(f32, u32)],
        visible: &[VisiblePlayer],
        player_cache_arena: &mut [PlayerCacheEntry],
        player_cache_by_id: &FastMap<i32, u32>,
        tick_avatars: &[TickAvatar],
        frame: &Frame,
        entities: &[EntityRecord],
        own_idx: usize,
        camera: [f64; 3],
        skins_rev: u64,
        trims_rev: u64,
        trims_under_cap: bool,
        held_assets_rev: u64,
        glint_active: bool,
        glint_item_ready: bool,
        plan_eligible_count: usize,
    ) {
        let build_plan = plan_eligible_count >= 4;
        let armour_hurt_flag = self.hurt_armour;
        let mut last_bob: Option<(u32, f32, f32, f32, f32, f32, f32)> = None;
        let mut temp_instances = std::mem::take(&mut self.plan_temp_instances);
        let mut temp_meta = std::mem::take(&mut self.plan_temp_meta);
        let mut temp_limbs = std::mem::take(&mut self.plan_temp_limbs);
        temp_instances.clear();
        temp_meta.clear();
        temp_limbs.clear();
        if build_plan {
            temp_instances.reserve(plan_eligible_count * 22);
            temp_meta.reserve(plan_eligible_count * 22);
            temp_limbs.reserve(plan_eligible_count);
            let plan = &mut self.player_plan;
            plan.players.clear();
            plan.player_slots.clear();
            plan.limbs.clear();
            plan.limb_stamps.clear();
            plan.raw_lights.clear();
            plan.outline.clear();
            plan.glowing = 0;
            plan.players.reserve(plan_eligible_count);
            plan.player_slots.reserve(plan_eligible_count);
            plan.limb_stamps.reserve(plan_eligible_count);
            plan.raw_lights.reserve(plan_eligible_count);
        } else {
            self.player_plan.invalidate();
        }
        for &(_, vis_idx) in order {
            let VisiblePlayer {
                idx,
                partial,
                motion,
                here,
                tick_slot,
                ..
            } = visible[vis_idx as usize];
            let idx = idx as usize;
            let e = if idx < own_idx {
                &entities[idx]
            } else {
                frame.own.as_ref().expect("own index present")
            };
            if !PLAN_OUTLINES && e.outline.is_some() {
                continue;
            }
            let r = e.avatar.as_deref().expect("avatar checked");
            let entry = if tick_slot != u32::MAX {
                &mut player_cache_arena[tick_avatars[tick_slot as usize].cache_idx as usize]
            } else if let Some(&ci) = player_cache_by_id.get(&e.id) {
                &mut player_cache_arena[ci as usize]
            } else {
                continue;
            };
            let Some(app_key) = entry.appearance_key else {
                continue;
            };
            if entry.pose.is_none() || r.invisible || r.hidden {
                continue;
            }
            let any_worn = !r.spectator && r.worn.iter().any(|s| !s.is_empty());
            let worn_valid = entry.worn.as_ref().is_some_and(|w| {
                trims_under_cap
                    && w.slim == app_key.slim
                    && w.trims_rev == trims_rev
                    && w.assets_rev == held_assets_rev
                    && w.glint_active == glint_active
                    && w.slots[0].matches(&r.worn[0])
                    && w.slots[1].matches(&r.worn[1])
                    && w.slots[2].matches(&r.worn[2])
                    && w.slots[3].matches(&r.worn[3])
            });
            // Match exact eligibility predicate from the main loop.
            let Some(look) = entry.look_of(&app_key, r, skins_rev, any_worn) else {
                continue;
            };
            let is_blended = look.blended;
            let can_fast_pose = self.models.player_overlays_direct(app_key.slim)
                && self.models.armour_matches_player(app_key.slim)
                && !r.fall_flying
                && !r.spin_attack
                && !r.shaking
                && !r.upside_down
                && e.pose != ruthenium_sim::entity::pose::SLEEPING
                && r.death_time == 0
                && r.swim == (0.0, 0.0)
                && r.using.is_none();
            if !can_fast_pose || is_blended || (any_worn && !worn_valid) {
                continue;
            }
            // The plan had most of them this frame, which leaves their pose as it was: they
            // would face where they did some time ago, until the next frame. (The player's
            // own is never drawn from the plan alone, and its pitch is the camera's.)
            if tick_slot != u32::MAX {
                settle_pose(
                    entry,
                    &self.models,
                    &mut self.player_rev_gen,
                    e,
                    r,
                    app_key.slim,
                    partial,
                    motion,
                    None,
                );
            }
            let Some(cached_pose) = entry.pose.as_ref() else {
                continue;
            };
            let from: [f32; 3] = std::array::from_fn(|i| (here[i] - camera[i]) as f32);
            let levels = entry.light_cache.map_or((0, 15), |(_, _, _, lv)| lv);
            let light = record_light(if r.on_fire { 15 } else { levels.0 }, levels.1);
            let world_stand = add_world_translation(cached_pose.local_stand, from);
            let age = r.age as f32 + partial;
            let age_bits = age.to_bits();
            let bob = match last_bob {
                Some((b, bx, bz, sx, cx, sz, cz)) if b == age_bits => (bx, bz, sx, cx, sz, cz),
                _ => {
                    let (bx, bz) = avatar::Limbs::arm_bob(age);
                    let (sx, cx) = bx.sin_cos();
                    let (sz, cz) = bz.sin_cos();
                    last_bob = Some((age_bits, bx, bz, sx, cx, sz, cz));
                    (bx, bz, sx, cx, sz, cz)
                }
            };
            let arm_rest = cached_pose.arm_rest(&self.models, app_key.slim);
            let (r_arm, l_arm) = if !r.spectator {
                compute_player_arms(world_stand, cached_pose, r, arm_rest, bob, None)
            } else {
                (Affine::IDENTITY, Affine::IDENTITY)
            };
            let mut limbs = [Affine::IDENTITY; PLAYER_PLAN_LIMBS];
            limbs[0] = add_world_translation(cached_pose.non_arm_limbs[0], from);
            if !r.spectator {
                limbs[1] = add_world_translation(cached_pose.non_arm_limbs[1], from);
                limbs[2] = r_arm;
                limbs[3] = l_arm;
                limbs[4] = add_world_translation(cached_pose.non_arm_limbs[2], from);
                limbs[5] = add_world_translation(cached_pose.non_arm_limbs[3], from);
                for off_hand in [false, true] {
                    let h = usize::from(off_hand);
                    if app_key.held_rev[h] != 0
                        && let Some(ch) = entry.held[h].as_ref()
                        && let Some(local) = ch.plan_local
                    {
                        let left = off_hand != r.left_handed;
                        let arm = if left { l_arm } else { r_arm };
                        let world_arm = held_arm_world(world_stand, arm, app_key.slim, left);
                        limbs[6 + h] = world_arm.then_inner(local);
                        self.active_block_animated |= ch.block_animated;
                    }
                }
            }
            let worn_ref = if any_worn { entry.worn.as_ref() } else { None };
            let legs_occluded = !r.spectator && worn_ref.is_some_and(|w| w.legs_occluded);
            let torso_occluded = !r.spectator && worn_ref.is_some_and(|w| w.torso_occluded);
            let armour_hurt = r.hurt && armour_hurt_flag;
            if build_plan {
                let slot = self.player_plan.players.len();
                self.player_plan.players.push((e.id, entry.appearance_rev));
                self.player_plan.player_slots.insert(e.id, slot as u32);
                temp_limbs.push(limbs);
                self.player_plan
                    .limb_stamps
                    .push((from.map(f32::to_bits), entry.pose_rev));
                self.player_plan.raw_lights.push(light);
                let glow = e.outline.map_or(0, record_colour);
                self.player_plan.outline.push(glow);
                self.player_plan.glowing += u32::from(glow != 0);
                for part in self.models.direct_player_parts(app_key.slim) {
                    if r.spectator && part.limb != 1 {
                        continue;
                    }
                    if legs_occluded && (part.limb == 5 || part.limb == 6) {
                        continue;
                    }
                    if torso_occluded && part.limb == 2 {
                        continue;
                    }
                    if part.layer_bit != 0 && (app_key.parts_mask & part.layer_bit) == 0 {
                        continue;
                    }
                    let (part_layer, part_place) =
                        if !part.over && (app_key.opaque_inners & (1u8 << part.limb)) != 0 {
                            (SOLID, 0)
                        } else {
                            (SKIN, u32::from(part.over))
                        };
                    temp_instances.push(Instance {
                        batch: (part_layer, part_place, part.first_quad),
                        quads: part.quads,
                        transform: Affine::IDENTITY,
                        light,
                        colour: WHITE,
                        texture: app_key.body,
                        hurt: r.hurt,
                        glint: Glint::None,
                        source: 0,
                    });
                    temp_meta.push((part.limb - 1, slot as u16));
                }
                if let Some(w) = worn_ref {
                    for part in &w.parts {
                        if part.limb == 0 || part.limb > 6 {
                            continue;
                        }
                        let a_place = if part.layer == SOLID {
                            0
                        } else {
                            u32::from(part.layer_n)
                        };
                        temp_instances.push(Instance {
                            batch: (part.layer, a_place, part.first_quad),
                            quads: part.quads,
                            transform: Affine::IDENTITY,
                            light: light | LIGHT_NEARER,
                            colour: part.colour,
                            texture: part.texture,
                            hurt: armour_hurt,
                            glint: part.glint,
                            source: 0,
                        });
                        temp_meta.push((part.limb - 1, slot as u16));
                    }
                }
                if !r.spectator {
                    for h in 0..2 {
                        if app_key.held_rev[h] != 0
                            && let Some(ch) = entry.held[h].as_ref()
                        {
                            for p in &ch.parts {
                                temp_instances.push(Instance {
                                    batch: p.batch,
                                    quads: p.quads,
                                    transform: Affine::IDENTITY,
                                    light: light | p.light_flags,
                                    colour: p.colour,
                                    texture: p.texture,
                                    hurt: false,
                                    glint: p.glint,
                                    source: p.source,
                                });
                                temp_meta.push((6 + h as u8, slot as u16));
                            }
                        }
                    }
                }
            } else {
                // Too few for a plan: their parts as any other entity's, each player's
                // marked with its outline.
                self.outline_from(e.outline);
                for part in self.models.direct_player_parts(app_key.slim) {
                    if r.spectator && part.limb != 1 {
                        continue;
                    }
                    if legs_occluded && (part.limb == 5 || part.limb == 6) {
                        continue;
                    }
                    if torso_occluded && part.limb == 2 {
                        continue;
                    }
                    if part.layer_bit != 0 && (app_key.parts_mask & part.layer_bit) == 0 {
                        continue;
                    }
                    let (part_layer, part_place) =
                        if !part.over && (app_key.opaque_inners & (1u8 << part.limb)) != 0 {
                            (SOLID, 0)
                        } else {
                            (SKIN, u32::from(part.over))
                        };
                    self.instances.push(Instance {
                        batch: (part_layer, part_place, part.first_quad),
                        quads: part.quads,
                        transform: limbs[usize::from(part.limb - 1)],
                        light,
                        colour: WHITE,
                        texture: app_key.body,
                        hurt: r.hurt,
                        glint: Glint::None,
                        source: 0,
                    });
                }
                if let Some(w) = worn_ref {
                    for part in &w.parts {
                        if part.limb == 0 || part.limb > 6 {
                            continue;
                        }
                        let a_place = if part.layer == SOLID {
                            0
                        } else {
                            u32::from(part.layer_n)
                        };
                        self.instances.push(Instance {
                            batch: (part.layer, a_place, part.first_quad),
                            quads: part.quads,
                            transform: limbs[usize::from(part.limb - 1)],
                            light: light | LIGHT_NEARER,
                            colour: part.colour,
                            texture: part.texture,
                            hurt: armour_hurt,
                            glint: part.glint,
                            source: 0,
                        });
                    }
                }
                if !r.spectator {
                    for h in 0..2 {
                        if app_key.held_rev[h] != 0
                            && let Some(ch) = entry.held[h].as_ref()
                        {
                            for p in &ch.parts {
                                self.instances.push(Instance {
                                    batch: p.batch,
                                    quads: p.quads,
                                    transform: limbs[6 + h],
                                    light: light | p.light_flags,
                                    colour: p.colour,
                                    texture: p.texture,
                                    hurt: false,
                                    glint: p.glint,
                                    source: p.source,
                                });
                            }
                        }
                    }
                }
            }
        }
        if build_plan {
            let used_glints = draw_order(
                &temp_instances,
                &mut self.draw_order,
                self.split_model_textures,
            );
            let total = temp_instances.len();
            let mut parts = vec![
                PlayerPlanPart {
                    limb_idx: 0,
                    player_idx: 0,
                    flags: 0,
                    colour: 0,
                    texture: 0,
                };
                total
            ];
            let stride = self.player_plan.players.len();
            self.player_plan.player_stride = stride;
            self.player_plan.held_limb_slots.clear();
            self.player_plan
                .held_limb_slots
                .resize(stride, [u32::MAX; 2]);
            let mut held_limb_count = 0usize;
            for &(limb_slot, player_idx) in &temp_meta {
                if limb_slot >= 6 {
                    let h = usize::from(limb_slot - 6);
                    let slot_ref =
                        &mut self.player_plan.held_limb_slots[usize::from(player_idx)][h];
                    if *slot_ref == u32::MAX {
                        *slot_ref = (6 * stride + held_limb_count) as u32;
                        held_limb_count += 1;
                    }
                }
            }
            self.player_plan
                .limbs
                .resize(6 * stride + held_limb_count, Affine::IDENTITY);
            for (p_idx, p_limbs) in temp_limbs.iter().enumerate() {
                for l in 0..6 {
                    self.player_plan.limbs[l * stride + p_idx] = p_limbs[l];
                }
                for h in 0..2 {
                    let hl = self.player_plan.held_limb_slots[p_idx][h];
                    if hl != u32::MAX {
                        self.player_plan.limbs[hl as usize] = p_limbs[6 + h];
                    }
                }
            }
            let cursors = self.draw_order.next.as_mut_slice();
            for (n, &batch_num) in self.draw_order.of.iter().enumerate() {
                let c = &mut cursors[batch_num as usize];
                let at = *c as usize;
                *c = (at + 1) as u32;
                let inst = &temp_instances[n];
                let (limb_slot, player_idx) = temp_meta[n];
                let limb_idx = if limb_slot < 6 {
                    (usize::from(limb_slot) * stride + usize::from(player_idx)) as u32
                } else {
                    self.player_plan.held_limb_slots[usize::from(player_idx)]
                        [usize::from(limb_slot - 6)]
                };
                parts[at] = PlayerPlanPart {
                    limb_idx,
                    player_idx,
                    flags: u16::from(inst.hurt)
                        | if (inst.light & LIGHT_NEARER) != 0 {
                            2
                        } else {
                            0
                        },
                    colour: inst.colour,
                    texture: inst.texture.index(),
                };
            }
            let plan = &mut self.player_plan;
            plan.plan_gen = plan.plan_gen.wrapping_add(1).max(1);
            plan.raw_lights_dirty = true;
            plan.non_arm_dirty = true;
            plan.clean_streak = 0;
            plan.static_valid = false;
            plan.runs.clear();
            plan.runs.reserve(self.draw_order.runs.len());
            const NON_ARM_MASK: u32 = (1 << 0) | (1 << 1) | (1 << 4) | (1 << 5);
            let stride_u32 = stride as u32;
            let mut static_count = 0u32;
            let players_fit_u16 = plan.players.len() <= u16::MAX as usize;
            let mut any_gpu_plan = false;
            let mut fallback_part_count = 0usize;
            for &(batch, run_start, run_len, meta) in &self.draw_order.runs {
                let s = run_start as usize;
                let e = s + run_len as usize;
                let glint_bucket = ((batch.0 >> 24) & 0xFF) as usize;
                let mut all_non_arm = glint_bucket == 0 && stride_u32 > 0;
                let mut any_nearer = false;
                let mut all_nearer = true;
                let mut any_hurt = false;
                for p in &parts[s..e] {
                    if all_non_arm {
                        let limb_slot = p.limb_idx / stride_u32;
                        if limb_slot >= 6 || (NON_ARM_MASK & (1u32 << limb_slot)) == 0 {
                            all_non_arm = false;
                        }
                    }
                    let nearer = (p.flags & 2) != 0;
                    any_nearer |= nearer;
                    all_nearer &= nearer;
                    any_hurt |= (p.flags & 1) != 0;
                }
                let layer = batch_layer(batch);
                let uniform_glint = (meta.glint_mask == 0 && glint_bucket == 0)
                    || (glint_bucket != 0 && meta.glint_mask == (1u8 << (glint_bucket - 1)));
                let has_glint = glint_bucket != 0;
                let layer_ok = match layer {
                    SOLID | CUTOUT | ARMOUR => true,
                    CUTOUT_FACES | SKIN | SKIN_SORTED => !has_glint,
                    _ => false,
                };
                let run_plan_ok = players_fit_u16
                    && meta.special_bits == 0
                    && !any_hurt
                    && uniform_glint
                    && layer_ok;
                if run_plan_ok {
                    any_gpu_plan = true;
                } else {
                    fallback_part_count += run_len as usize;
                }
                let run_nearer = if !any_nearer {
                    0u32
                } else if all_nearer {
                    0x1000_0000u32
                } else {
                    1u32
                } | if any_hurt { 2u32 } else { 0u32 }
                    | if run_plan_ok { 4u32 } else { 0u32 };
                let static_off = if all_non_arm {
                    let off = static_count;
                    static_count += run_len;
                    off
                } else {
                    u32::MAX
                };
                plan.runs
                    .push((batch, run_start, run_len, meta, static_off, run_nearer));
            }
            plan.any_gpu_plan = any_gpu_plan;
            plan.fallback_part_count = fallback_part_count;
            plan.static_packed
                .resize(static_count as usize, [0u8; PART_BYTES]);
            plan.parts = parts;
            plan.used_glints = used_glints;
            plan.skins_rev = skins_rev;
            plan.trims_rev = trims_rev;
            plan.held_assets_rev = held_assets_rev;
            plan.glint_active = glint_active;
            plan.glint_item_ready = glint_item_ready;
            plan.hurt_armour = armour_hurt_flag;
            plan.split_textures = self.split_model_textures;
            plan.valid = true;
            plan.active_this_frame = !plan.parts.is_empty();
        }
        self.plan_temp_instances = temp_instances;
        self.plan_temp_meta = temp_meta;
        self.plan_temp_limbs = temp_limbs;
    }

    /// Fast-path [`Self::add_player_parts`] for standing/crouching direct-model players:
    /// reuses cached entity-local non-arm limbs, updates only the two bobbing arms, and
    /// reuses cached resolved armour/trim layers without intermediate `self.parts` scratch
    /// or per-slot hash-map lookups.
    #[allow(clippy::too_many_arguments)]
    fn add_player_parts_fast(
        &mut self,
        pose: &CachedPlayerPose,
        worn_hit: Option<&CachedWorn>,
        from: [f32; 3],
        (bob_x, bob_z, bob_sx, bob_cx, bob_sz, bob_cz): (f32, f32, f32, f32, f32, f32),
        r: &AvatarRecord,
        look: Look,
        partial: f32,
        light: u32,
        trims_under_cap: bool,
        glint_active: bool,
        atlases: Atlases,
        textures: &TextureTable,
    ) -> Option<CachedWorn> {
        use ruthenium_sim::avatar::ArmPose;
        let world_stand = add_world_translation(pose.local_stand, from);
        let mut world_limbs = [None; 7];
        world_limbs[1] = Some(add_world_translation(pose.non_arm_limbs[0], from));
        if !r.spectator {
            world_limbs[2] = Some(add_world_translation(pose.non_arm_limbs[1], from));
            world_limbs[5] = Some(add_world_translation(pose.non_arm_limbs[2], from));
            world_limbs[6] = Some(add_world_translation(pose.non_arm_limbs[3], from));
            let arm_rest = pose.arm_rest(&self.models, look.slim);
            let r_base = pose.arm_base_turn[0];
            world_limbs[3] = Some(if r_base == [0.0; 3] && r.right_arm != ArmPose::Spyglass {
                world_stand
                    .translate([
                        arm_rest[0][0] / 16.0,
                        (arm_rest[0][1] + pose.arm_add_y) / 16.0,
                        arm_rest[0][2] / 16.0,
                    ])
                    .rotate_z_sc(bob_sz, bob_cz)
                    .rotate_x_sc(bob_sx, bob_cx)
            } else if r_base[1] == 0.0 && r_base[2] == 0.0 && r.right_arm != ArmPose::Spyglass {
                world_stand
                    .translate([
                        arm_rest[0][0] / 16.0,
                        (arm_rest[0][1] + pose.arm_add_y) / 16.0,
                        arm_rest[0][2] / 16.0,
                    ])
                    .rotate_z_sc(bob_sz, bob_cz)
                    .rotate_x(r_base[0] + bob_x)
            } else {
                let mut r_turn = r_base;
                if r.right_arm != ArmPose::Spyglass {
                    r_turn[0] += bob_x;
                    r_turn[2] += bob_z;
                }
                let r_moved = Moved {
                    position: [
                        arm_rest[0][0],
                        arm_rest[0][1] + pose.arm_add_y,
                        arm_rest[0][2],
                    ],
                    rotation: r_turn,
                    scale: [1.0; 3],
                    skip_draw: false,
                    then: Affine::IDENTITY,
                };
                r_moved.on(world_stand)
            });
            let l_base = pose.arm_base_turn[1];
            world_limbs[4] = Some(if l_base == [0.0; 3] && r.left_arm != ArmPose::Spyglass {
                world_stand
                    .translate([
                        arm_rest[1][0] / 16.0,
                        (arm_rest[1][1] + pose.arm_add_y) / 16.0,
                        arm_rest[1][2] / 16.0,
                    ])
                    .rotate_z_sc(-bob_sz, bob_cz)
                    .rotate_x_sc(-bob_sx, bob_cx)
            } else if l_base[1] == 0.0 && l_base[2] == 0.0 && r.left_arm != ArmPose::Spyglass {
                world_stand
                    .translate([
                        arm_rest[1][0] / 16.0,
                        (arm_rest[1][1] + pose.arm_add_y) / 16.0,
                        arm_rest[1][2] / 16.0,
                    ])
                    .rotate_z_sc(-bob_sz, bob_cz)
                    .rotate_x(l_base[0] - bob_x)
            } else {
                let mut l_turn = l_base;
                if r.left_arm != ArmPose::Spyglass {
                    l_turn[0] -= bob_x;
                    l_turn[2] -= bob_z;
                }
                let l_moved = Moved {
                    position: [
                        arm_rest[1][0],
                        arm_rest[1][1] + pose.arm_add_y,
                        arm_rest[1][2],
                    ],
                    rotation: l_turn,
                    scale: [1.0; 3],
                    skip_draw: false,
                    then: Affine::IDENTITY,
                };
                l_moved.on(world_stand)
            });
        }

        let (layer, colour) = if r.invisible {
            (SKIN_INVISIBLE, INVISIBLE)
        } else {
            (skin_layer(&look), WHITE)
        };
        let legs_occluded =
            !r.spectator && layer == SKIN && worn_hit.is_some_and(|w| w.legs_occluded);
        let torso_occluded =
            !r.spectator && layer == SKIN && worn_hit.is_some_and(|w| w.torso_occluded);
        let first = self.instances.len();
        let opaque_inners = if layer == SKIN { look.opaque_inners } else { 0 };
        let visible_mask = r.parts & look.visible_layers;
        for part in self.models.direct_player_parts(look.slim) {
            if r.spectator && part.limb != 1 {
                continue;
            }
            if legs_occluded && (part.limb == 5 || part.limb == 6) {
                continue;
            }
            if torso_occluded && part.limb == 2 {
                continue;
            }
            if part.layer_bit != 0 && (visible_mask & part.layer_bit) == 0 {
                continue;
            }
            let Some(transform) = world_limbs[usize::from(part.limb)] else {
                continue;
            };
            let (part_layer, part_place) =
                if !part.over && (opaque_inners & (1u8 << part.limb)) != 0 {
                    (SOLID, 0)
                } else {
                    (layer, u32::from(part.over))
                };
            self.instances.push(Instance {
                batch: (part_layer, part_place, part.first_quad),
                quads: part.quads,
                transform,
                light,
                colour,
                texture: look.body,
                hurt: r.hurt,
                glint: Glint::None,
                source: 0,
            });
        }
        self.sort(first, layer);

        if r.spectator {
            return None;
        }
        let mut fresh_worn = None;
        let any_worn = r.worn.iter().any(|s| !s.is_empty());
        let mut chest_may_have_wings = false;
        let mut custom_head = false;
        if any_worn {
            let armour_hurt = r.hurt && self.hurt_armour;
            if let Some(w) = worn_hit {
                chest_may_have_wings = w.has_wings;
                custom_head = w.custom_head;
                for part in &w.parts {
                    if let Some(transform) = world_limbs[usize::from(part.limb)] {
                        let a_place = if part.layer == SOLID {
                            0
                        } else {
                            u32::from(part.layer_n)
                        };
                        self.instances.push(Instance {
                            batch: (part.layer, a_place, part.first_quad),
                            quads: part.quads,
                            transform,
                            light: light | LIGHT_NEARER,
                            colour: part.colour,
                            texture: part.texture,
                            hurt: armour_hurt,
                            glint: part.glint,
                            source: 0,
                        });
                    }
                }
            } else {
                let mut parts = Vec::with_capacity(16);
                let mut all_cacheable = trims_under_cap;
                let mut leg_top_opaque = 0u8;
                let mut leg_bot_opaque = 12u8;
                let mut body_top_opaque = 0u8;
                let mut body_bot_opaque = 12u8;
                for (place, stack) in r.worn.iter().enumerate() {
                    if stack.is_empty() {
                        continue;
                    }
                    let (has_wings, slot_cacheable, leg_cov, body_cov) = self
                        .emit_armour_direct_and_record(
                            look.slim,
                            place,
                            stack,
                            light,
                            armour_hurt,
                            glint_active,
                            &world_limbs,
                            textures,
                            &mut parts,
                        );
                    if place == 1 {
                        chest_may_have_wings = has_wings;
                        body_top_opaque = body_top_opaque.max(body_cov);
                    } else if place == 2 {
                        leg_top_opaque = leg_top_opaque.max(leg_cov);
                        body_bot_opaque = body_bot_opaque.min(body_cov);
                    } else if place == 3 {
                        leg_bot_opaque = leg_bot_opaque.min(leg_cov);
                    }
                    all_cacheable &= slot_cacheable;
                }
                if !r.worn[0].is_empty() {
                    let c = &r.worn[0].c;
                    let is_head_armour = Self::skull_of_item(c.name).is_none()
                        && c.equippable
                            .is_some_and(|eq| eq.slot == EquipmentSlot::Head)
                        && c.equipment_asset.is_some();
                    custom_head = !is_head_armour;
                }
                if all_cacheable && self.trims.is_under_cap() {
                    let legs_occluded = leg_top_opaque > 0
                        && leg_bot_opaque < 12
                        && leg_top_opaque >= leg_bot_opaque;
                    let torso_occluded = body_top_opaque > 0
                        && body_bot_opaque < 12
                        && body_top_opaque >= body_bot_opaque;
                    // When leggings (+ trims) are sealed at their open ends strictly inside
                    // the wider opaque boots (`+1.0` > `+0.5`) or chestplate (`+1.0` > `+0.5`),
                    // no exterior ray can reach their interior back faces -> promote from
                    // 2-pass `ARMOUR` to single-pass `CUTOUT` (zero `ModelCutoutBacks`).
                    if legs_occluded || torso_occluded {
                        for p in &mut parts {
                            if p.piece == 2
                                && p.layer == ARMOUR
                                && ((legs_occluded && (p.limb == 5 || p.limb == 6))
                                    || (torso_occluded && p.limb == 2))
                            {
                                p.layer = CUTOUT;
                            }
                        }
                    }
                    fresh_worn = Some(CachedWorn {
                        slim: look.slim,
                        trims_rev: self.trims.revision(),
                        assets_rev: self.held_assets_rev,
                        glint_active,
                        slots: std::array::from_fn(|i| WornSlotKey::from_stack(&r.worn[i])),
                        parts,
                        legs_occluded,
                        torso_occluded,
                        has_wings: chest_may_have_wings,
                        custom_head,
                    });
                }
            }
            if custom_head && let Some(head_world) = world_limbs[1] {
                let anim_pos = if r.alive {
                    r.walk_position - r.walk_speed.1 * (1.0 - partial)
                } else {
                    0.0
                };
                self.add_head_item(head_world, &r.worn[0], anim_pos, light, atlases, textures);
            }
            if chest_may_have_wings {
                let player_elytra = look.cape.filter(|_| r.parts & avatar::part::CAPE != 0);
                self.add_wings(
                    world_stand,
                    &r.worn[1],
                    false,
                    pose.key.crouching,
                    r.elytra.at(partial),
                    player_elytra,
                    light,
                    textures,
                );
            }
        }
        for off_hand in [false, true] {
            if !r.held[usize::from(off_hand)].is_empty() {
                self.add_held_cached(
                    world_stand,
                    r,
                    look.slim,
                    off_hand,
                    light,
                    &world_limbs,
                    atlases,
                    textures,
                );
            }
        }
        fresh_worn
    }

    /// Resolves and emits one worn armour slot via [`ModelSet::direct_armour_parts`],
    /// recording each culled [`CachedArmourPart`] into `out_parts` so subsequent frames
    /// emit directly without map lookups or empty armour faces. Returns
    /// `(has_wings, cacheable, leg_coverage)` where `leg_coverage` is `leg_top_opaque_rows`
    /// for `place == 2`, `leg_bot_opaque_start` for `place == 3`, else `0`.
    #[allow(clippy::too_many_arguments)]
    fn emit_armour_direct_and_record(
        &mut self,
        slim: bool,
        place: usize,
        stack: &Stack,
        light: u32,
        hurt: bool,
        glint_active: bool,
        armour_limbs: &[Option<Affine>; 7],
        textures: &TextureTable,
        out_parts: &mut Vec<CachedArmourPart>,
    ) -> (bool, bool, u8, u8) {
        const SLOTS: [EquipmentSlot; 4] = [
            EquipmentSlot::Head,
            EquipmentSlot::Chest,
            EquipmentSlot::Legs,
            EquipmentSlot::Feet,
        ];
        let default_leg_cov = if place == 3 { 12 } else { 0 };
        let default_body_cov = if place == 2 { 12 } else { 0 };
        let c = &stack.c;
        if stack.is_empty() || c.equippable.is_none_or(|e| e.slot != SLOTS[place]) {
            return (false, true, default_leg_cov, default_body_cov);
        }
        let Some(asset_arc) = &c.equipment_asset else {
            return (false, true, default_leg_cov, default_body_cov);
        };
        let asset_ptr = asset_arc.as_ptr() as usize;
        let leggings = SLOTS[place] == EquipmentSlot::Legs;
        let cached = if let Some(e) = self.worn_assets.get(&asset_ptr) {
            e.1.as_ref()
        } else {
            if self.worn_assets.len() >= 256 {
                self.worn_assets.clear();
            }
            let entry = self.equipment.get(asset_arc.as_ref()).map(|worn| {
                let resolve = |layers: &[equipment::Layer], dir: &str| {
                    layers
                        .iter()
                        .map(|l| {
                            let path = equipment::under(dir, &l.texture);
                            let texture = self.picture(&path);
                            if texture.is_none() {
                                self.queue_lazy_texture(&path);
                            }
                            WornLayer {
                                texture,
                                dyeable: l.dyeable,
                            }
                        })
                        .collect()
                };
                WornAsset {
                    has_wings: !worn.wings.is_empty(),
                    layers: [
                        resolve(&worn.humanoid, equipment::HUMANOID_DIR),
                        resolve(&worn.leggings, equipment::LEGGINGS_DIR),
                    ],
                }
            });
            self.worn_assets
                .entry(asset_ptr)
                .or_insert((Arc::clone(asset_arc), entry))
                .1
                .as_ref()
        };
        let Some(cached) = cached else {
            return (false, true, default_leg_cov, default_body_cov);
        };
        let has_wings = cached.has_wings;
        let layers = &cached.layers[usize::from(leggings)];
        if layers.is_empty() {
            return (has_wings, true, default_leg_cov, default_body_cov);
        }
        let mut all_ready = true;
        let mut stack_drawn: [(TextureId, u32); 4] = [(TextureId::MISSING, 0); 4];
        let mut stack_len = 0usize;
        let mut overflow_drawn: Option<Vec<(TextureId, u32)>> = None;
        let mut push_drawn = |item: (TextureId, u32)| {
            if let Some(v) = &mut overflow_drawn {
                v.push(item);
            } else if stack_len < stack_drawn.len() {
                stack_drawn[stack_len] = item;
                stack_len += 1;
            } else {
                let mut v = std::mem::take(&mut self.worn);
                v.clear();
                v.extend_from_slice(&stack_drawn[..stack_len]);
                v.push(item);
                overflow_drawn = Some(v);
            }
        };
        for layer in layers {
            let colour = match layer.dyeable {
                None => Some(0xFF_FFFF),
                Some(undyed) => c.dyed_color.or(undyed),
            };
            let Some(colour) = colour else {
                continue;
            };
            if let Some(texture) = layer.texture {
                if textures.is_ready(texture) {
                    push_drawn((texture, record_colour(colour)));
                } else {
                    all_ready = false;
                }
            }
        }
        if let Some(trim) = &c.trim {
            let rev = self.trims.revision();
            if self.trim_keys_rev != rev {
                self.trim_keys.clear();
                self.trim_keys_rev = rev;
            }
            let at = (Arc::as_ptr(trim) as usize, asset_ptr, leggings);
            let fast_tex = if self.trims.is_under_cap() {
                self.trim_keys.get(&at).and_then(|e| e.3)
            } else {
                None
            };
            if let Some(texture) = fast_tex {
                if textures.is_ready(texture) {
                    push_drawn((texture, WHITE));
                } else {
                    all_ready = false;
                }
            } else {
                if !self.trim_keys.contains_key(&at) {
                    if self.trim_keys.len() >= KEPT_TRIMS {
                        self.trim_keys.clear();
                    }
                    let key = self.equipment.get(asset_arc.as_ref()).and_then(|worn| {
                        let (picture, palette) = worn.trim_picture(trim);
                        equipment::trim_path(&picture, leggings).map(|base| (base, palette))
                    });
                    self.trim_keys
                        .insert(at, (Arc::clone(trim), Arc::clone(asset_arc), key, None));
                }
                let entry = self.trim_keys.get_mut(&at).expect("just inserted");
                if let Some(key) = &entry.2 {
                    if let Some(texture) = self.trims.get_or(key, || {
                        self.trim_bases
                            .get(&key.0)
                            .map_or(0, |(i, _)| i.width as usize * i.height as usize)
                    }) {
                        if textures.is_ready(texture) {
                            entry.3 = Some(texture);
                            push_drawn((texture, WHITE));
                        } else {
                            all_ready = false;
                        }
                    } else {
                        all_ready = false;
                    }
                }
            }
        }
        let glints = c.glints() && glint_active;
        let trimmed = c.trim.is_some();
        let cacheable = all_ready;
        let mut leg_cov = default_leg_cov;
        let mut body_cov = default_body_cov;
        let mut base_all_opaque = [false; 7];
        let mut emit_layer = |n: usize, texture: TextureId, colour: u32| {
            let glint = if glints && (trimmed || n == 0) {
                Glint::Armour
            } else {
                Glint::None
            };
            let alpha = self
                .armour_alphas
                .get(&texture)
                .copied()
                .unwrap_or(ArmourTextureAlpha::CONSERVATIVE);
            if n == 0 {
                base_all_opaque = alpha.all_opaque[place];
            }
            if place == 1 {
                body_cov = body_cov.max(alpha.body_top_opaque_rows);
            } else if place == 2 {
                leg_cov = leg_cov.max(alpha.leg_top_opaque_rows);
                body_cov = body_cov.min(alpha.body_bot_opaque_start);
            } else if place == 3 {
                leg_cov = leg_cov.min(alpha.leg_bot_opaque_start);
            }
            for (slot, part) in self
                .models
                .direct_armour_parts(slim, place)
                .iter()
                .enumerate()
            {
                let (first_quad, quads, layer) = if part.standard_box && slot < 7 {
                    let limb = slot;
                    let (off, cnt) = alpha.face_range[place][limb];
                    if cnt == 0 {
                        continue;
                    }
                    // Closed opaque base cubes draw in single-sided `SOLID` (even with
                    // glint, using `ModelSolidGlint`, no `discard`, full Early-Z).
                    // Overlays/trims (`n > 0`) on an opaque base cube cannot show any
                    // interior back face through the base, so they use single-sided
                    // `CUTOUT` instead of two-pass `ARMOUR`.
                    let layer = if n == 0 && alpha.all_opaque[place][limb] {
                        SOLID
                    } else if n > 0 && base_all_opaque[limb] {
                        CUTOUT
                    } else {
                        ARMOUR
                    };
                    (part.first_quad + u32::from(off), u32::from(cnt), layer)
                } else {
                    (part.first_quad, part.quads, ARMOUR)
                };
                out_parts.push(CachedArmourPart {
                    piece: place as u8,
                    layer_n: n as u8,
                    limb: part.cached_limb,
                    layer,
                    first_quad,
                    quads,
                    texture,
                    colour,
                    glint,
                });
                if let Some(transform) = armour_limbs[usize::from(part.cached_limb)] {
                    let a_place = if layer == SOLID { 0 } else { n as u32 };
                    self.instances.push(Instance {
                        batch: (layer, a_place, first_quad),
                        quads,
                        transform,
                        light: light | LIGHT_NEARER,
                        colour,
                        texture,
                        hurt,
                        glint,
                        source: 0,
                    });
                }
            }
        };
        if let Some(v) = overflow_drawn {
            for (n, &(texture, colour)) in v.iter().enumerate() {
                emit_layer(n, texture, colour);
            }
            self.worn = v;
        } else {
            for (n, &(texture, colour)) in stack_drawn[..stack_len].iter().enumerate() {
                emit_layer(n, texture, colour);
            }
        }
        (has_wings, cacheable, leg_cov, body_cov)
    }

    /// Resolves a standing player's non-using held hand into arm-local cached parts so
    /// subsequent frames skip `ItemModels::resolve_each` and fold single-transform opaque
    /// items directly into [`PersistentPlayerPlan`].
    #[allow(clippy::too_many_arguments)]
    fn resolve_held_hand(
        &mut self,
        stack: &Stack,
        left: bool,
        left_handed: bool,
        glint_active: bool,
        glint_item_ready: bool,
        assets_rev: u64,
        atlases: Atlases,
        textures: &TextureTable,
    ) -> Option<CachedHeldHand> {
        let id = stack
            .c
            .item_model
            .as_deref()
            .filter(|_| !stack.is_empty())?;
        // (What goes by its holder is drawn anew: gathered once, not here first.)
        if self.items.as_ref().is_some_and(|i| i.is_live(id)) {
            return None;
        }
        let uses_time = self.items.as_ref().is_some_and(|i| i.uses_local_time(id));
        let side = if left { -1.0 } else { 1.0 };
        let hand_local = Affine::IDENTITY
            .rotate_x(-std::f32::consts::FRAC_PI_2)
            .rotate_y(std::f32::consts::PI)
            .translate([side / 16.0, 0.125, -0.625]);
        let how = HeldHow {
            left,
            first_person: false,
            gui: false,
            left_handed,
            using: false,
            use_ticks: 0,
            use_remaining: 0,
        };
        let start_inst = self.instances.len();
        let start_sorted = self.sorted.len();
        let start_items_wanted = self.items_wanted.len();
        let start_unsettled = self.unsettled.get();
        let start_mobs_wanted = self.mob_textures_wanted.borrow().len();
        let prev_anim = self.active_block_animated;
        self.active_block_animated = 0;
        let _ = self.add_held_at(stack, hand_local, how, 0, atlases, textures);
        let block_animated = self.active_block_animated;
        self.active_block_animated |= prev_anim;
        let settled = self.items_wanted.len() == start_items_wanted
            && self.unsettled.get() == start_unsettled
            && self.mob_textures_wanted.borrow().len() == start_mobs_wanted;
        self.sorted.truncate(start_sorted);
        let mut parts = Vec::with_capacity(self.instances.len() - start_inst);
        let mut has_scroll = false;
        let mut all_plan_eligible = true;
        for inst in self.instances.drain(start_inst..) {
            if inst.glint.scroll_bits().is_some() {
                has_scroll = true;
            }
            let layer = inst.batch.0;
            if layer >= ITEM_SORTED
                || (inst.light & !LIGHT_NEARER) != 0
                || (inst.glint != Glint::None
                    && !matches!(layer, SOLID | CUTOUT | CUTOUT_FACES | ARMOUR | SKIN))
            {
                all_plan_eligible = false;
            }
            parts.push(CachedHeldPart {
                batch: inst.batch,
                quads: inst.quads,
                local: inst.transform,
                light_flags: inst.light,
                colour: inst.colour,
                texture: inst.texture,
                glint: inst.glint,
                source: inst.source,
            });
        }
        if !settled || has_scroll || parts.is_empty() {
            return None;
        }
        let plan_local = if all_plan_eligible
            && let Some(first) = parts.first()
            && parts
                .iter()
                .skip(1)
                .all(|p| affine_bits_eq(&p.local, &first.local))
        {
            Some(first.local)
        } else {
            None
        };
        Some(CachedHeldHand {
            slot: HeldSlotKey::from_stack(stack),
            cast: self.owner.and_then(|o| o.cast_left) == Some(left),
            left,
            left_handed,
            glint_active,
            glint_item_ready,
            assets_rev,
            skins_rev: stack.c.profile.is_some().then(|| self.skins.revision()),
            atlases: (atlases.blocks, atlases.items),
            local_time: uses_time.then_some(self.local_time),
            block_animated,
            plan_local,
            parts,
        })
    }

    /// Emits a cached non-plan-eligible held hand (multi-transform or translucent item)
    /// directly into `self.instances`, skipping `ItemModels::resolve_each`.
    fn emit_cached_held_hand(&mut self, ch: &CachedHeldHand, world_arm: Affine, light: u32) {
        self.active_block_animated |= ch.block_animated;
        let mut i = 0;
        while i < ch.parts.len() {
            let first = self.instances.len();
            let layer = ch.parts[i].batch.0;
            while i < ch.parts.len() && ch.parts[i].batch.0 == layer {
                let p = &ch.parts[i];
                self.instances.push(Instance {
                    batch: p.batch,
                    quads: p.quads,
                    transform: world_arm.then_inner(p.local),
                    light: light | p.light_flags,
                    colour: p.colour,
                    texture: p.texture,
                    hurt: false,
                    glint: p.glint,
                    source: p.source,
                });
                i += 1;
            }
            if layer >= ITEM_SORTED {
                self.sort(first, layer);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_held_cached(
        &mut self,
        world_stand: Affine,
        r: &AvatarRecord,
        slim: bool,
        off_hand: bool,
        light: u32,
        limb_cache: &[Option<Affine>; 7],
        atlases: Atlases,
        textures: &TextureTable,
    ) {
        let stack = &r.held[usize::from(off_hand)];
        if stack.is_empty() {
            return;
        }
        let left = off_hand != r.left_handed;
        let arm_limb = if left { 4usize } else { 3usize };
        let Some(mut world_arm) = limb_cache[arm_limb] else {
            return;
        };
        if slim {
            let dx = if left { -0.5 / 16.0 } else { 0.5 / 16.0 };
            for row in 0..3 {
                world_arm.0[row][3] += world_stand.0[row][0] * dx;
            }
        }
        let side = if left { -1.0 } else { 1.0 };
        let hand = world_arm
            .rotate_x(-std::f32::consts::FRAC_PI_2)
            .rotate_y(std::f32::consts::PI)
            .translate([side / 16.0, 0.125, -0.625]);
        let how = HeldHow {
            left,
            first_person: false,
            gui: false,
            left_handed: r.left_handed,
            using: r.using.is_some_and(|(_, off)| off == off_hand),
            use_ticks: r.using.map_or(0, |u| u.0),
            use_remaining: r.use_remaining,
        };
        let _ = self.add_held_at(stack, hand, how, light, atlases, textures);
    }

    /// Adds a player's body, armour, head item, wings, held items and cape to
    /// `self.instances`.
    #[allow(clippy::too_many_arguments)]
    fn add_player_parts(
        &mut self,
        figure: &Figure,
        r: &AvatarRecord,
        look: Look,
        crouching: bool,
        partial: f32,
        light: u32,
        atlases: Atlases,
        textures: &TextureTable,
        bend: Option<&cape::Bend>,
    ) {
        let (layer, colour) = if r.invisible {
            (SKIN_INVISIBLE, INVISIBLE)
        } else {
            (skin_layer(&look), WHITE)
        };
        let model = if look.slim {
            Model::PlayerSlim
        } else {
            Model::Player
        };
        // One that is not seen is not drawn, but for what it wears and holds.
        let first = self.instances.len();
        self.parts.clear();
        let mut world_limbs = [None; 7];
        if !r.hidden {
            let visible_layers = look.visible_layers;
            self.models.draw_humanoid_cached(
                model,
                figure.transform,
                &mut self.parts,
                &mut world_limbs,
                |limb, layer_bit, m| figure.place_fast(limb, layer_bit, visible_layers, m),
            );
        }
        let opaque_inners = if layer == SKIN { look.opaque_inners } else { 0 };
        for p in &self.parts {
            let part_layer = if !p.over && (opaque_inners & (1u8 << p.limb)) != 0 {
                SOLID
            } else {
                layer
            };
            self.instances.push(Instance {
                batch: (part_layer, u32::from(p.over), p.first_quad),
                quads: p.quads,
                transform: p.transform,
                light,
                colour,
                texture: look.body,
                hurt: r.hurt,
                glint: Glint::None,
                source: 0,
            });
        }
        self.sort(first, layer);
        if !r.spectator {
            let armour_hurt = r.hurt && self.hurt_armour;
            let cached_armour = !r.hidden && self.models.armour_matches_player(look.slim);
            let mut chest_may_have_wings = false;
            for (place, stack) in r.worn.iter().enumerate() {
                if !stack.is_empty() {
                    let has_wings = self.add_armour(
                        figure,
                        look.slim,
                        place,
                        stack,
                        light,
                        armour_hurt,
                        cached_armour.then_some(&world_limbs),
                        textures,
                    );
                    if place == 1 {
                        chest_may_have_wings = has_wings;
                    }
                }
            }
            // `CustomHeadLayer`: skulls and non-armour items (pumpkins, blocks, items)
            // worn in the head slot. Skip ordinary helmets before computing head transform.
            if !r.worn[0].is_empty() {
                let c = &r.worn[0].c;
                let is_head_armour = Self::skull_of_item(c.name).is_none()
                    && c.equippable.is_some_and(|e| e.slot == EquipmentSlot::Head)
                    && c.equipment_asset.is_some();
                if !is_head_armour
                    && let Some(head_world) = world_limbs[1]
                        .filter(|_| self.models.player_limbs_direct(look.slim))
                        .or_else(|| {
                            self.models
                                .part_transform_of(model, "head", |name, m| {
                                    figure.place_worn(name, m);
                                })
                                .map(|on_head| figure.transform.then_inner(on_head))
                        })
                {
                    let anim_pos = if r.alive {
                        r.walk_position - r.walk_speed.1 * (1.0 - partial)
                    } else {
                        0.0
                    };
                    self.add_head_item(head_world, &r.worn[0], anim_pos, light, atlases, textures);
                }
            }
            // `WingsLayer`: elytra (or any chest equipment with `wings` layers).
            if chest_may_have_wings {
                let player_elytra = look.cape.filter(|_| r.parts & avatar::part::CAPE != 0);
                self.add_wings(
                    figure.transform,
                    &r.worn[1],
                    false,
                    crouching,
                    r.elytra.at(partial),
                    player_elytra,
                    light,
                    textures,
                );
            }
            let direct_arms = !r.hidden && self.models.player_limbs_direct(look.slim);
            for off_hand in [false, true] {
                self.add_held(
                    figure,
                    r,
                    look.slim,
                    off_hand,
                    light,
                    direct_arms.then_some(&world_limbs),
                    atlases,
                    textures,
                );
            }
        }
        if let Some(cape) = look.cape
            && !r.invisible
            && figure.wears_cape()
        {
            self.add_cape(figure, cape, light, bend);
        }
    }

    /// How the Capes module bends the cape of a player `away` (squared) from the camera;
    /// `None` for the game's stiff one.
    fn bend_cape(
        &self,
        cloth: &mut Option<Box<cape::Cloth>>,
        e: &EntityRecord,
        r: &AvatarRecord,
        figure: &Figure,
        motion: f32,
        away: f64,
    ) -> Option<cape::Bend> {
        let config = (self.cape_physics)
            .filter(|_| away < 32.0 * 32.0 && self.models.cape_mesh.is_some())?;
        // The clock the cape's own angles go by (`Moment::motion`).
        let time = (f64::from(r.age) + f64::from(motion)) / 20.0;
        // Fade the deformation over the last eight blocks before switching back to a
        // single draw.
        let fade = ((32.0 - away.sqrt()) / 8.0).min(1.0) as f32;
        let cloth = cloth.get_or_insert_with(Default::default);
        Some(cloth.advance_player(e, time, figure.cape, config, fade))
    }

    /// Adds the cape of a player to `self.instances`.
    fn add_cape(
        &mut self,
        figure: &Figure,
        cape: TextureId,
        light: u32,
        bend: Option<&cape::Bend>,
    ) {
        self.parts.clear();
        self.models
            .draw_quads_by(Model::Cape, &mut self.parts, |name, m| {
                figure.place_cape(name, m)
            });
        let place = figure.cape_transform();
        for p in &self.parts {
            let transform = place.then_inner(p.transform);
            let mut emit = |first, quads, transform| {
                self.instances.push(Instance {
                    batch: (SOLID, 0, first),
                    quads,
                    transform,
                    light,
                    colour: WHITE,
                    texture: cape,
                    // A cape does not redden.
                    hurt: false,
                    glint: Glint::None,
                    source: 0,
                })
            };
            if let (Some(mesh), Some(bend)) = (&self.models.cape_mesh, bend) {
                self.stats.flexible_capes += 1;
                self.stats.cape_curve_degrees =
                    self.stats.cape_curve_degrees.max(bend.curve_degrees());
                for (first, count, strip) in mesh.strips(bend) {
                    emit(first, count, transform.then_inner(strip));
                }
            } else {
                emit(p.first_quad, p.quads, transform);
            }
        }
    }

    /// Gathers the local player's preview for an inventory screen
    /// (`InventoryScreen.extractEntityInInventoryFollowsMouse`). Its state is the last
    /// tick's, as vanilla takes it (`createRenderState(entity, 1.0F)`): it moves by
    /// ticks, not frames.
    pub(crate) fn gather_gui_player(
        &mut self,
        frame: &Frame,
        preview: InventoryPreview,
        gui_scale: f32,
        block_atlas: TextureId,
        textures: &TextureTable,
    ) -> GuiPlayer {
        let Some(r) = frame.player.avatar.as_deref() else {
            return GuiPlayer::default();
        };
        let Some(look) = self.skins.look(&r.skin, textures) else {
            return GuiPlayer::default();
        };
        let atlases = Atlases {
            items: self.item_atlas.filter(|t| textures.is_ready(*t)),
            blocks: Some(block_atlas).filter(|t| textures.is_ready(*t)),
        };
        let partial = 1.0;
        let (angle_x, angle_y, gui_transform) =
            avatar::inventory_transform(preview, r.scale, r.size[1], gui_scale);
        let p = &frame.player;
        let figure = Figure::inventory(
            r,
            p.pose.id(),
            p.vehicle.is_some(),
            p.position,
            p.old_position,
            partial,
            angle_x,
            angle_y,
        );
        let light = record_light(GUI_LIGHT.0, GUI_LIGHT.1);
        let world_sorted = std::mem::take(&mut self.sorted);
        let mut world = std::mem::take(&mut self.instances);
        self.owner = self.item_world.as_ref().and_then(|w| w.player);
        self.add_player_parts(
            &figure,
            r,
            look,
            p.pose == ruthenium_sim::player::Pose::Crouching,
            partial,
            light,
            atlases,
            textures,
            None,
        );
        for inst in &mut self.instances {
            inst.transform = gui_transform.then_inner(inst.transform);
        }
        // Back to front in the GUI is nearest last: the GUI's z grows towards the eye.
        let mut sorted = std::mem::replace(&mut self.sorted, world_sorted);
        for (away, range) in &mut sorted {
            *away = -self.instances[range.start].transform.0[2][3];
        }
        std::mem::swap(&mut self.instances, &mut world);
        let scissor = preview.rect.map(|c| (c as f32 * gui_scale).round() as i32);
        let burns = r.on_fire && !r.spectator;
        let crouches = p.pose == ruthenium_sim::player::Pose::Crouching;
        let size = r.size.map(|c| c / r.scale);
        GuiPlayer {
            instances: world,
            flames: self.gui_flames(burns, gui_transform, crouches, size, atlases.blocks),
            sorted,
            scissor,
        }
    }

    /// The world's flames, for those a GUI shows: whatever else is in view.
    pub(crate) fn set_flames(
        &mut self,
        axes: [[f32; 3]; 3],
        cardinal: CardinalLight,
        table: &BlockTable,
        atlas: TextureId,
    ) {
        self.flames = Some(flames::Flames::new(axes, cardinal, table, atlas));
    }

    /// The flames on an entity of this size at scale 1 in a GUI, if it `burns`, whose own
    /// space `at` places there.
    fn gui_flames(
        &mut self,
        burns: bool,
        at: Affine,
        crouches: bool,
        size: [f32; 2],
        atlas: Option<TextureId>,
    ) -> Vec<LitQuad> {
        let mut out = Vec::new();
        if burns
            && atlas.is_some()
            && let Some(flames) = &self.flames
        {
            flames.add_gui(at, crouches, size, &mut out);
            self.active_block_animated |= flames.anims;
        }
        out
    }

    /// Draws the inventory player preview gathered by [`Self::gather_gui_player`] into
    /// `pass`, clipped to its box with cleared depth and `ENTITY_IN_UI` lighting.
    ///
    /// # Safety
    /// As [`Self::draw`].
    pub(crate) unsafe fn draw_gui_player(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        size: [f32; 2],
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
        player: &mut GuiPlayer,
    ) {
        if player.is_empty() {
            return;
        }
        let Some(range) = self.pool.resolve(self.range).filter(|_| self.ready) else {
            return;
        };
        if !pass.set_scissor(player.scissor) {
            pass.reset_scissor();
            return;
        }
        pass.clear_depth();
        let view = View::gui(size);
        let sorted = std::mem::replace(&mut self.sorted, std::mem::take(&mut player.sorted));
        let shadows = std::mem::take(&mut self.shadows);
        let parts = self.stats.parts;
        std::mem::swap(&mut self.instances, &mut player.instances);
        // SAFETY: the caller's.
        unsafe {
            self.draw_models(
                pass,
                frame_data,
                &view,
                &Fog::NONE,
                LIGHTS_GUI_ENTITY,
                lightmap,
                indices,
                (range.buffer, range.offset),
            )
        };
        self.stats.gui_parts += std::mem::replace(&mut self.stats.parts, parts);
        std::mem::swap(&mut self.instances, &mut player.instances);
        self.shadows = shadows;
        self.sorted = sorted;
        if !player.flames.is_empty() {
            let world = std::mem::take(&mut self.lit_quads);
            std::mem::swap(&mut self.lit_quads[LIT_CUTOUT], &mut player.flames);
            // SAFETY: the caller's.
            unsafe { self.draw_lit_quads(pass, frame_data, &view, &Fog::NONE, lightmap) };
            std::mem::swap(&mut self.lit_quads[LIT_CUTOUT], &mut player.flames);
            self.lit_quads = world;
        }
        pass.reset_scissor();
    }

    /// Gathers the enchanting table screen's book (`EnchantmentScreen.extractBook`,
    /// `GuiBookModelRenderer`) in its box `rect` (GUI units), open `open` and its pages
    /// turned `flip` as of the frame, for [`Self::draw_gui_player`]: the same picture in
    /// a box, drawn in full light with `ENTITY_IN_UI` lighting. Nothing until the
    /// model's picture has arrived.
    pub(crate) fn gather_gui_book(
        &mut self,
        rect: [i32; 4],
        (open, flip): (f32, f32),
        gui_scale: f32,
        textures: &TextureTable,
    ) -> GuiPlayer {
        let Some(texture) = self.mob_texture(book::TEXTURE, textures) else {
            return GuiPlayer::default();
        };
        let at = book::gui_transform(rect, gui_scale, open);
        let state = BookState::turned(0.0, flip, open);
        let light = record_light(GUI_LIGHT.0, GUI_LIGHT.1);
        self.parts.clear();
        self.models
            .draw_layer(book::LAYER, &mut self.parts, |name, m| state.pose(name, m));
        let instances = self
            .parts
            .iter()
            .map(|p| Instance {
                batch: (SOLID, 0, p.first_quad),
                quads: p.quads,
                transform: at.then_inner(p.transform),
                light,
                colour: WHITE,
                texture,
                hurt: false,
                glint: Glint::None,
                source: 0,
            })
            .collect();
        GuiPlayer {
            instances,
            flames: Vec::new(),
            sorted: Vec::new(),
            scissor: rect.map(|c| (c as f32 * gui_scale).round() as i32),
        }
    }

    /// Gathers a loom's banner result (`GuiBannerResultRenderer`) in its box `rect` (GUI
    /// units) from the result `stack`: the standing banner's flag at rest
    /// (`setupAnim(0)`), its cloth, its ground in the banner's colour
    /// (`BannerItem.getColor`) and its patterns over it (`BannerRenderer.submitPatterns`,
    /// sixteen at most), at full light.
    pub(crate) fn gather_gui_banner(
        &mut self,
        rect: [i32; 4],
        stack: &Stack,
        gui_scale: f32,
        textures: &TextureTable,
    ) -> GuiBanner {
        let Some(Kind::Banner { dye, .. }) = Kind::of_block(stack.c.name) else {
            return GuiBanner::default();
        };
        let usable = |r: &Self, path: &str| r.mob_texture(path, textures);
        let patterns = stack.c.banner_patterns.as_deref().unwrap_or(&[]);
        let layers: Vec<_> = gui_banner_layers(dye, patterns, |path| usable(self, path))
            .into_iter()
            .map(|(layer, texture, colour)| (layer, texture, colour, Glint::None))
            .collect();
        if layers.is_empty() {
            return GuiBanner::default();
        }
        let light = record_light(GUI_LIGHT.0, GUI_LIGHT.1);
        let placed = gui_banner_transform(rect, gui_scale);
        let world_sorted = std::mem::take(&mut self.sorted);
        let world = std::mem::take(&mut self.instances);
        let (flag, pose) = (Model::StandingFlag, Pose::Flag(0.0));
        self.add_model_layers(flag, pose, placed, light, &layers, false);
        let instances = std::mem::replace(&mut self.instances, world);
        self.sorted = world_sorted;
        GuiBanner {
            instances,
            scissor: rect.map(|c| (c as f32 * gui_scale).round() as i32),
        }
    }

    /// Draws a loom's banner result gathered by [`Self::gather_gui_banner`] into `pass`,
    /// clipped to its box with cleared depth and `ITEMS_FLAT` lighting.
    ///
    /// # Safety
    /// As [`Self::draw`].
    pub(crate) unsafe fn draw_gui_banner(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        size: [f32; 2],
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
        banner: &mut GuiBanner,
    ) {
        if banner.instances.is_empty() {
            return;
        }
        let Some(range) = self.pool.resolve(self.range).filter(|_| self.ready) else {
            return;
        };
        if !pass.set_scissor(banner.scissor) {
            pass.reset_scissor();
            return;
        }
        pass.clear_depth();
        let view = View::gui(size);
        let sorted = std::mem::take(&mut self.sorted);
        let shadows = std::mem::take(&mut self.shadows);
        let parts = self.stats.parts;
        std::mem::swap(&mut self.instances, &mut banner.instances);
        // SAFETY: the caller's.
        unsafe {
            self.draw_models(
                pass,
                frame_data,
                &view,
                &Fog::NONE,
                LIGHTS_GUI_FLAT,
                lightmap,
                indices,
                (range.buffer, range.offset),
            )
        };
        self.stats.gui_parts += std::mem::replace(&mut self.stats.parts, parts);
        std::mem::swap(&mut self.instances, &mut banner.instances);
        self.shadows = shadows;
        self.sorted = sorted;
        pass.reset_scissor();
    }

    /// A banner pattern's picture by the pattern's asset id, as a texture index, once it
    /// has arrived (a loom's pattern buttons).
    pub(crate) fn gui_banner_pattern(&self, asset: &str, textures: &TextureTable) -> Option<u32> {
        self.mob_texture(&pattern_texture(asset), textures)
            .map(TextureId::index)
    }

    /// Gathers the player's own hands as its eyes see them, for [`Self::draw_hand`]
    /// (`GameRenderer.renderItemInHand`): the bare arm or what each hand holds, moved
    /// with the view's bob and tilt as `options` say, plus the first-person fire overlay
    /// when the player is burning.
    #[allow(clippy::too_many_arguments)]
    pub fn gather_hand(
        &mut self,
        frame: &Frame,
        terrain: &Terrain,
        seen: &PlayerView<'_>,
        textures: &TextureTable,
        block_atlas: TextureId,
        fire_uv: Option<[f32; 4]>,
        fire_anim: u128,
        options: ViewOptions,
    ) {
        /// `GameType.SPECTATOR`.
        const SPECTATOR: i32 = 3;
        let r = &frame.player.first_person;
        // Neither the hands nor the fire before the eyes out of the first person (F5:
        // `renderItemInHand`, and `LevelExtractor` sets `isOnFire` only in it).
        if r.sleeping || frame.player.game_type == SPECTATOR || !frame.camera_type.is_first_person()
        {
            return;
        }
        // From the view's own space (x to the right, y up, ahead at negative z) to
        // blocks around the eyes.
        let [forward, right, up] = seen.camera.axes();
        let from_view = Affine(std::array::from_fn(|i| [right[i], up[i], -forward[i], 0.0]));
        if r.on_fire
            && self.overlay_tweaks.fire_opacity > 0.0
            && let Some(uv) = fire_uv
            && textures.is_ready(block_atlas)
        {
            self.active_block_animated |= fire_anim;
            self.hand_fire.extend(build_fire_quads(
                from_view,
                uv,
                self.overlay_tweaks.fire_height,
                self.overlay_tweaks.fire_opacity,
                block_atlas,
            ));
        }
        // (Only an arm needs it: what is held is drawn without.)
        let look = self.skins.look(&r.skin, textures);
        let atlases = Atlases {
            items: self.item_atlas.filter(|t| textures.is_ready(*t)),
            blocks: Some(block_atlas).filter(|t| textures.is_ready(*t)),
        };
        // In the light at the eyes, as the player itself is drawn.
        let eyes = seen.camera.position.map(|c| c.floor() as i32);
        let (block, sky) = terrain
            .probe(eyes)
            .map_or((0, 15), |p| (p.block_light, p.sky_light));
        let light = record_light(if r.on_fire { 15 } else { block }, sky);
        let m = options.bob(from_view, r, seen.motion);
        let hands = Hands {
            r,
            partial: seen.partial,
            x_rot: seen.camera.x_rot,
            y_rot: seen.camera.y_rot,
        };
        let m = hands.trailing(m, seen.motion);
        let shield_offset = 0.7 * self.overlay_tweaks.shield_offset.clamp(0.0, 0.5);
        self.owner = self.item_world.as_ref().and_then(|w| w.player);
        // The hands are gathered as everything else is, into a list of their own.
        std::mem::swap(&mut self.instances, &mut self.hand);
        std::mem::swap(&mut self.sorted, &mut self.hand_sorted);
        for off_hand in [false, true] {
            let drawn = if off_hand {
                r.hands.off()
            } else {
                r.hands.main()
            };
            if !drawn {
                continue;
            }
            let stack = &r.held[usize::from(off_hand)];
            let swap_scale = match (&self.items, stack.c.item_model.as_deref()) {
                (Some(items), Some(id)) if !stack.is_empty() => items.swap_scale(id),
                _ => 1.0,
            };
            match hands.hand_with_shield_offset(m, off_hand, swap_scale, shield_offset) {
                Shown::Nothing => {}
                Shown::Arm(at) => {
                    if let Some(look) = &look {
                        self.add_arm(at, hands.is_right(off_hand), look, r.parts, light);
                    }
                }
                Shown::Item(at) => {
                    let how = HeldHow {
                        left: !hands.is_right(off_hand),
                        first_person: true,
                        gui: false,
                        left_handed: r.left_handed,
                        using: r.using == Some(off_hand),
                        use_ticks: r.use_duration[usize::from(off_hand)] - r.use_remaining,
                        use_remaining: r.use_remaining,
                    };
                    let _ = self.add_held_at(stack, at, how, light, atlases, textures);
                }
            }
        }
        std::mem::swap(&mut self.instances, &mut self.hand);
        std::mem::swap(&mut self.sorted, &mut self.hand_sorted);
    }

    /// Gathers the item a totem's pop holds up before the eyes, if one does, for
    /// [`Self::draw_item_activation`] (`ScreenEffectRenderer.renderItemActivationAnimation`):
    /// its model in the `fixed` display context, as `updateForTopItem` resolves it, lit
    /// fully, seen with `eye` ([`View::eye_space`]) on a target of `size` pixels. Not
    /// with the player's sleep, game mode or camera: vanilla draws it whenever the HUD is.
    pub fn gather_item_activation(
        &mut self,
        frame: &Frame,
        partial: f32,
        eye: &View,
        size: [f32; 2],
        block_atlas: TextureId,
        textures: &TextureTable,
    ) {
        if self.overlay_tweaks.totem_scale <= 0.0 {
            return;
        }
        let Some(a) = &frame.player.first_person.item_activation else {
            return;
        };
        let atlases = Atlases {
            items: self.item_atlas.filter(|t| textures.is_ready(*t)),
            blocks: Some(block_atlas).filter(|t| textures.is_ready(*t)),
        };
        let at = super::activation::pose_scaled(
            a.ticks,
            partial,
            a.off,
            size[0] / size[1].max(1.0),
            self.overlay_tweaks.totem_scale,
        );
        let how = HeldHow {
            left: false,
            first_person: false,
            gui: false,
            left_handed: false,
            using: false,
            use_ticks: 0,
            use_remaining: 0,
        };
        // `LightTexture.FULL_BRIGHT` (15728880).
        let light = record_light(15, 15);
        std::mem::swap(&mut self.instances, &mut self.activation);
        std::mem::swap(&mut self.sorted, &mut self.activation_sorted);
        self.owner = None;
        let _ = self.add_stack_in_context(
            &a.item,
            at,
            how,
            ItemContext::Fixed,
            light,
            atlases,
            textures,
        );
        std::mem::swap(&mut self.instances, &mut self.activation);
        std::mem::swap(&mut self.sorted, &mut self.activation_sorted);
        if !self.activation.is_empty() {
            self.activation_view = Some(*eye);
        }
    }

    /// Whether the player's own hand or first-person fire has anything to draw this frame.
    pub fn has_hand(&self) -> bool {
        !self.hand.is_empty() || !self.hand_fire.is_empty()
    }

    /// Whether a totem's pop has something to draw this frame.
    pub fn has_item_activation(&self) -> bool {
        self.activation_view.is_some()
    }

    /// Adds the player's own bare arm at `at` (`AvatarRenderer.renderHand`): the arm of
    /// its model at rest, turned a little outwards, with its sleeve if that is shown.
    fn add_arm(&mut self, at: Affine, right: bool, look: &Look, shown: u8, light: u32) {
        let model = if look.slim {
            Model::PlayerSlim
        } else {
            Model::Player
        };
        let (arm, sleeve, bit, arm_inner_bit, turn) = if right {
            (
                "right_arm",
                "right_sleeve",
                avatar::part::RIGHT_SLEEVE,
                1u8 << 3,
                0.1,
            )
        } else {
            (
                "left_arm",
                "left_sleeve",
                avatar::part::LEFT_SLEEVE,
                1u8 << 4,
                -0.1,
            )
        };
        // Skip sleeves whose texels are all transparent (`look.visible_layers`).
        let draw_sleeve = (shown & look.visible_layers) & bit != 0;
        self.parts.clear();
        self.models.draw_by(model, &mut self.parts, |name, m| {
            if name == arm {
                m.rotation[2] = turn;
                true
            } else if name == sleeve {
                draw_sleeve
            } else {
                // The model's root carries the arm; nothing else of it is drawn.
                name.is_empty()
            }
        });
        let skin = skin_layer(look);
        let inner_solid = (look.opaque_inners & arm_inner_bit) != 0;
        let first = self.instances.len();
        let mut any_sorted = false;
        for p in &self.parts {
            let layer = if !p.over && inner_solid {
                // Opaque closed inner arm: backface-culled Early-Z SOLID without discard.
                SOLID
            } else if p.over && !look.blended {
                // Non-blended sleeve over arm: front-before-back (ARMOUR) so back faces
                // Early-Z reject behind the solid inner arm and front sleeve faces.
                ARMOUR
            } else {
                if skin == SKIN_SORTED {
                    any_sorted = true;
                }
                skin
            };
            self.instances.push(Instance {
                batch: (layer, u32::from(p.over), p.first_quad),
                quads: p.quads,
                transform: at.then_inner(p.transform),
                light,
                colour: WHITE,
                texture: look.body,
                hurt: false,
                glint: Glint::None,
                source: 0,
            });
        }
        if any_sorted {
            self.sort(first, SKIN_SORTED);
        }
    }

    /// Adds what is written over the head of the entity `id`, whose top is at `top` from
    /// the camera and whose place is `away` blocks from it, squared: its name, and what
    /// stands below it for those who are near.
    fn add_name(
        &mut self,
        id: i32,
        name: &NameRecord,
        top: [f32; 3],
        away: f64,
        light: (u8, u8),
        axes: [[f32; 3]; 3],
    ) {
        self.name_basis = nametag::basis(axes, self.nametag_style.scale);
        self.add_name_with_hint(id, None, name, top, away, light, axes);
    }

    #[allow(clippy::too_many_arguments)]
    fn add_name_with_hint(
        &mut self,
        id: i32,
        hint: Option<u32>,
        name: &NameRecord,
        top: [f32; 3],
        away: f64,
        light: (u8, u8),
        _axes: [[f32; 3]; 3],
    ) -> Option<u32> {
        let nearer_than = |blocks: f64| away < blocks * blocks;
        if !nearer_than(f64::from(name.distance))
            || name.discrete && !nearer_than(nametag::DISCRETE_DISTANCE)
        {
            return hint;
        }
        let slot = if let Some(slot) = hint
            && let Some(n) = self.named_arena.get(slot as usize)
            && Arc::ptr_eq(&n.text, &name.text)
            && n.offset == name.offset
        {
            slot
        } else if let Some(&slot) = self.names.get(&id)
            && {
                let n = &self.named_arena[slot as usize];
                Arc::ptr_eq(&n.text, &name.text) && n.offset == name.offset
            }
        {
            slot
        } else {
            let (lang, nick) = (&*self.lang, &self.nick);
            let line = |text: &nbt::Tag| {
                let mut line: Vec<(char, Style)> = StyledText::from_nbt_in(text, lang)
                    .spans
                    .iter()
                    .flat_map(|s| s.text.chars().map(|c| (c, s.style)))
                    .collect();
                if let Some(nick) = nick {
                    nick.apply(&mut line);
                }
                NameGlyphs {
                    line,
                    ..NameGlyphs::default()
                }
            };
            let mut named = Named {
                text: name.text.clone(),
                offset: name.offset,
                lines: [
                    Some(line(&name.text.name)),
                    name.text.below.as_ref().map(line),
                ],
                stable_rank: [(0, 0); 2],
            };
            for glyphs in named.lines.iter_mut().flatten() {
                lay_out_name(
                    glyphs,
                    name.offset,
                    &self.font,
                    &mut self.pages,
                    &mut self.random,
                    &self.nametag_style,
                );
            }
            if let Some(&existing) = self.names.get(&id) {
                self.named_arena[existing as usize] = named;
                self.named_rev = self.named_rev.wrapping_add(1);
                existing
            } else {
                let slot = self.named_arena.len() as u32;
                self.named_arena.push(named);
                self.names.insert(id, slot);
                slot
            }
        };
        let named = &mut self.named_arena[slot as usize];
        let below = named.lines[1].is_some() && nearer_than(f64::from(name.below_distance));
        // The name stands a line higher over what is below it.
        let lines = [(0, if below { nametag::LINE } else { 0.0 }), (1, 0.0)];
        for (line, lift) in lines.into_iter().take(if below { 2 } else { 1 }) {
            let Some(glyphs) = &mut named.lines[line] else {
                continue;
            };
            if glyphs.obfuscated {
                lay_out_name(
                    glyphs,
                    name.offset,
                    &self.font,
                    &mut self.pages,
                    &mut self.random,
                    &self.nametag_style,
                );
            }
            if !self.pages.arrived(glyphs.newest) {
                continue;
            }
            let flags = if name.discrete { NameRun::DISCRETE } else { 0 }
                | if glyphs.obfuscated {
                    NameRun::OBFUSCATED
                } else {
                    0
                };
            self.name_runs.push(NameRun {
                id,
                slot,
                origin: [
                    top[0],
                    top[1] + self.name_basis.1 + lift * self.nametag_style.scale,
                    top[2],
                ],
                away: away as f32,
                solid_len: glyphs.solid.len() as u16,
                sheer_len: glyphs.sheer.len() as u16,
                solid_page: glyphs.solid_page.map_or(u16::MAX, |p| p as u16),
                sheer_page: glyphs.sheer_page.map_or(u16::MAX, |p| p as u16),
                line: line as u8,
                light,
                flags,
            });
        }
        Some(slot)
    }

    /// Notes that the instances from `first` on are drawn from back to front with what
    /// else is, if their layer is.
    fn sort(&mut self, first: usize, layer: u8) {
        if matches!(
            layer,
            SKIN_SORTED | SKIN_INVISIBLE | ITEM_SORTED | REPEAT_TRANSLUCENT
        ) && let Some(i) = self.instances.get(first)
        {
            let away = i.transform.0.iter().map(|row| row[3] * row[3]).sum();
            self.sorted.push((away, first..self.instances.len()));
        }
    }

    /// Whose head the one at `pos` is.
    fn owner(
        &mut self,
        column: &ruthenium_sim::world::Column,
        pos: [i32; 3],
    ) -> Option<Arc<SkinSource>> {
        let stamp = (column.generation(), column.block_entities_rev());
        if self.heads.get(&pos).is_none_or(|h| h.stamp != stamp) {
            let tag = column
                .block_entities()
                .iter()
                .find(|e| e.pos == pos)
                .and_then(|e| e.tag.clone());
            let same = |h: &Head| match (&h.tag, &tag) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            match self.heads.get_mut(&pos) {
                Some(h) if same(h) => h.stamp = stamp,
                _ => {
                    if self.heads.len() >= KEPT_HEADS {
                        self.heads.clear();
                    }
                    let owner = tag
                        .as_deref()
                        .and_then(|t| t.as_compound()?.get("profile"))
                        .and_then(ResolvableProfile::from_nbt)
                        .map(|p| Arc::new(SkinSource::Profile(p)));
                    self.heads.insert(pos, Head { stamp, tag, owner });
                }
            }
        }
        self.heads.get(&pos)?.owner.clone()
    }

    /// Adds the sides of a sign that have text and face the camera.
    #[allow(clippy::too_many_arguments)]
    fn add_sign(
        &mut self,
        pos: [i32; 3],
        state: u32,
        [hanging, wall]: [bool; 2],
        column: &ruthenium_sim::world::Column,
        frame: &Frame,
        place: Placed,
        away: f64,
    ) {
        let transforms = [
            place::sign_text(state, hanging, wall, true),
            place::sign_text(state, hanging, wall, false),
        ];
        self.add_sign_with_transforms(pos, hanging, transforms, column, frame, place, away);
    }

    /// Adds the sides of a sign using precomputed local front/back transforms.
    fn add_sign_cached(
        &mut self,
        cached: &CachedSign,
        column: &ruthenium_sim::world::Column,
        frame: &Frame,
        place: Placed,
        away: f64,
    ) {
        let rev32 = (self.sign_rev as u32) as u64;
        let packed = cached.sign_slot.load(std::sync::atomic::Ordering::Relaxed);
        let hint = (rev32 != 0 && (packed >> 32) == rev32).then_some(packed as u32);
        let slot = self.add_sign_with_transforms_hint(
            cached.pos,
            cached.hanging,
            cached.transforms,
            hint,
            column,
            frame,
            place,
            away,
        );
        let new_rev32 = (self.sign_rev as u32) as u64;
        if hint != Some(slot) && new_rev32 != 0 {
            cached.sign_slot.store(
                (new_rev32 << 32) | u64::from(slot),
                std::sync::atomic::Ordering::Relaxed,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_sign_with_transforms(
        &mut self,
        pos: [i32; 3],
        hanging: bool,
        transforms: [Affine; 2],
        column: &ruthenium_sim::world::Column,
        frame: &Frame,
        place: Placed,
        away: f64,
    ) {
        let _ = self.add_sign_with_transforms_hint(
            pos, hanging, transforms, None, column, frame, place, away,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn add_sign_with_transforms_hint(
        &mut self,
        pos: [i32; 3],
        hanging: bool,
        transforms: [Affine; 2],
        hint: Option<u32>,
        column: &ruthenium_sim::world::Column,
        frame: &Frame,
        place: Placed,
        away: f64,
    ) -> u32 {
        let stamp = (column.generation(), column.block_entities_rev());
        let slot = if let Some(slot) = hint
            && self
                .sign_arena
                .get(slot as usize)
                .is_some_and(|s| s.stamp == stamp)
        {
            slot
        } else if let Some(&slot) = self.signs.get(&pos)
            && self.sign_arena[slot as usize].stamp == stamp
        {
            slot
        } else {
            let tag = column
                .block_entities()
                .iter()
                .find(|e| e.pos == pos)
                .and_then(|e| e.tag.clone());
            let same = |s: &Sign| match (&s.tag, &tag) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            if let Some(&slot) = self.signs.get(&pos) {
                let s = &mut self.sign_arena[slot as usize];
                if same(s) && s.stamp.0 == stamp.0 {
                    s.stamp = stamp;
                } else {
                    let nick = self.nick.as_ref();
                    let sides = ["front_text", "back_text"].map(|key| {
                        let mut text = SignText::read(tag.as_ref()?, key, &*self.lang)?;
                        if let Some(nick) = nick {
                            text.nick_apply(nick);
                        }
                        Some(Box::new(Side {
                            text,
                            glyphs: Vec::new(),
                            single_page: None,
                            newest: sign::Needs::default(),
                            obfuscated: false,
                        }))
                    });
                    let mut sign = Sign { stamp, tag, sides };
                    for side in sign.sides.iter_mut().flatten() {
                        lay_out(side, hanging, &self.font, &mut self.pages, &mut self.random);
                    }
                    *s = sign;
                    self.sign_rev = self.sign_rev.wrapping_add(1);
                }
                slot
            } else {
                let nick = self.nick.as_ref();
                let sides = ["front_text", "back_text"].map(|key| {
                    let mut text = SignText::read(tag.as_ref()?, key, &*self.lang)?;
                    // (Nick Hider: a sign that names the player.)
                    if let Some(nick) = nick {
                        text.nick_apply(nick);
                    }
                    Some(Box::new(Side {
                        text,
                        glyphs: Vec::new(),
                        single_page: None,
                        newest: sign::Needs::default(),
                        obfuscated: false,
                    }))
                });
                let mut sign = Sign { stamp, tag, sides };
                for side in sign.sides.iter_mut().flatten() {
                    lay_out(side, hanging, &self.font, &mut self.pages, &mut self.random);
                }
                let slot = self.sign_arena.len() as u32;
                self.sign_arena.push(sign);
                self.signs.insert(pos, slot);
                slot
            }
        };
        let sign = &mut self.sign_arena[slot as usize];
        for (i, side) in sign.sides.iter_mut().enumerate() {
            let Some(side) = side else {
                continue;
            };
            let mut transform = transforms[i];
            for (row, origin) in transform.0.iter_mut().zip(place.origin) {
                row[3] += origin;
            }
            if !faces_camera(&transform) {
                continue;
            }
            if side.obfuscated {
                lay_out(side, hanging, &self.font, &mut self.pages, &mut self.random);
            }
            if !self.pages.arrived(side.newest) {
                continue;
            }
            let outlined = if side.text.glowing {
                let dx = f64::from(pos[0]) + 0.5 - frame.player.position[0];
                let dy = f64::from(pos[1]) + 0.5 - frame.player.position[1];
                let dz = f64::from(pos[2]) + 0.5 - frame.player.position[2];
                let near = dx * dx + dy * dy + dz * dz;
                side.text.outlined(scope_sign_outline_visible(near, frame))
            } else {
                false
            };
            self.runs.push(SignRun {
                slot,
                back: i == 1,
                outline: if outlined {
                    record_colour(side.text.outline())
                } else {
                    0
                },
                outlined,
                obfuscated: side.obfuscated,
                glyph_len: side.glyphs.len().min(u16::MAX as usize) as u16,
                transform,
                light: if side.text.glowing {
                    record_light(15, 15)
                } else {
                    place.light
                },
                away,
            });
        }
        slot
    }

    /// Reads the patterns of the banner at `pos` into [`Self::banner_layers`]
    /// ([`kept_patterns`]).
    fn read_patterns(&mut self, column: &ruthenium_sim::world::Column, pos: [i32; 3]) {
        self.banner_layers.clear();
        let stamp = (column.generation(), column.block_entities_rev());
        if let Some(p) = self.patterns.get(&pos)
            && p.stamp == stamp
        {
            self.banner_layers.extend_from_slice(&p.layers);
            return;
        }
        let (textures, room) = (&self.textures, &self.room);
        let waiting = &self.mob_textures_waiting;
        let missing = &self.mob_textures_missing;
        let has_res = self.resources.is_some();
        let wanted = &self.mob_textures_wanted;
        let layers = kept_patterns(
            &mut self.patterns,
            pos,
            stamp,
            || {
                let entities = column.block_entities();
                let entity = entities.iter().find(|e| e.pos == pos)?;
                entity.tag.clone()
            },
            |tag| {
                listed_patterns(tag)
                    .filter_map(|(id, dye)| {
                        let path = pattern_texture(id);
                        let Some(&texture) = textures.get(&path) else {
                            if waiting.contains_key(&path) || (has_res && !missing.contains(&path))
                            {
                                let mut w = wanted.borrow_mut();
                                if !w.iter().any(|p| p == &path) {
                                    w.push(path);
                                }
                            }
                            return None;
                        };
                        room.note(texture);
                        Some((texture, record_colour(DYE_COLOURS[usize::from(dye)])))
                    })
                    .collect()
            },
        );
        self.banner_layers.extend_from_slice(layers);
    }

    /// Adds a model's parts.
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        kind: Kind,
        state: u32,
        model: Model,
        pose: Pose,
        place: Placed,
        layer: u8,
        texture: TextureId,
        colour: u32,
    ) {
        let still = match pose {
            Pose::Rest | Pose::Skull(_) => true,
            Pose::Shulker(open) => open == 0.0,
            Pose::Chest(_) | Pose::Flag(_) => false,
        };
        if still {
            let kept = if let Some(kept) = self.resting.get(&state) {
                kept
            } else {
                let outer = place::transform(kind, state);
                let mut kept = Vec::new();
                self.models.draw(model, pose, &mut kept);
                for p in &mut kept {
                    p.transform = outer.then_inner(p.transform);
                }
                self.resting.entry(state).or_insert(kept)
            };
            let light = if is_nearer(kind, layer) {
                place.light | LIGHT_NEARER
            } else {
                place.light
            };
            for p in kept.iter() {
                let mut transform = p.transform;
                for (row, origin) in transform.0.iter_mut().zip(place.origin) {
                    row[3] += origin;
                }
                self.instances.push(Instance {
                    batch: (layer, u32::from(p.over), p.first_quad),
                    quads: p.quads,
                    transform,
                    light,
                    colour,
                    texture,
                    hurt: false,
                    glint: Glint::None,
                    source: 0,
                });
            }
            return;
        }
        self.pose_parts(kind, state, model, pose);
        self.add_posed(kind, place, layer, texture, colour);
    }

    /// Poses a model's parts for [`Self::add_posed`], where its block has them.
    fn pose_parts(&mut self, kind: Kind, state: u32, model: Model, pose: Pose) {
        self.parts.clear();
        // What does not move is worked out once for each state. (No state has two models
        // that do not.)
        let still = match pose {
            Pose::Rest | Pose::Skull(_) => true,
            Pose::Shulker(open) => open == 0.0,
            Pose::Chest(_) | Pose::Flag(_) => false,
        };
        if still {
            let (models, parts) = (&self.models, &mut self.parts);
            let kept = self.resting.entry(state).or_insert_with(|| {
                let outer = place::transform(kind, state);
                let mut kept = Vec::new();
                models.draw(model, pose, &mut kept);
                for p in &mut kept {
                    p.transform = outer.then_inner(p.transform);
                }
                kept
            });
            parts.extend_from_slice(kept);
        } else {
            let outer = place::transform(kind, state);
            self.models.draw(model, pose, &mut self.parts);
            for p in &mut self.parts {
                p.transform = outer.then_inner(p.transform);
            }
        }
    }

    /// Adds the parts last posed ([`Self::pose_parts`]) at `place`, drawn so: a banner's
    /// flag is drawn once for its cloth and once for each of its patterns.
    fn add_posed(&mut self, kind: Kind, place: Placed, layer: u8, texture: TextureId, colour: u32) {
        self.add_posed_place(kind, place, layer, 0, texture, colour);
    }

    fn add_posed_place(
        &mut self,
        kind: Kind,
        place: Placed,
        layer: u8,
        pat_place: u32,
        texture: TextureId,
        colour: u32,
    ) {
        // (A head with a skin of its own is where it is.)
        let light = if is_nearer(kind, layer) {
            place.light | LIGHT_NEARER
        } else {
            place.light
        };
        for p in &self.parts {
            let mut transform = p.transform;
            for (row, origin) in transform.0.iter_mut().zip(place.origin) {
                row[3] += origin;
            }
            let batch_place = if layer == PATTERN {
                pat_place * 2 + u32::from(p.over)
            } else {
                u32::from(p.over)
            };
            self.instances.push(Instance {
                batch: (layer, batch_place, p.first_quad),
                quads: p.quads,
                transform,
                light,
                colour,
                texture,
                hurt: false,
                glint: Glint::None,
                source: 0,
            });
        }
    }

    /// Adds an enchanting table's book (`EnchantTableRenderer.submit`) as the table's
    /// render state has it (`(time, flip, open, y_rot)`, [`EnchantTableRecord::at`]):
    /// `BookModel` posed by [`BookState::turned`] where [`book::table_transform`] puts
    /// it, `entitySolid` in the table's light.
    ///
    /// [`EnchantTableRecord::at`]: ruthenium_sim::block_entity::EnchantTableRecord::at
    fn add_enchant_book(
        &mut self,
        (time, flip, open, y_rot): (f32, f32, f32, f32),
        place: Placed,
        texture: TextureId,
    ) {
        let state = BookState::turned(time, flip, open);
        let mut outer = book::table_transform(time, y_rot);
        for (row, origin) in outer.0.iter_mut().zip(place.origin) {
            row[3] += origin;
        }
        self.parts.clear();
        self.models
            .draw_layer(book::LAYER, &mut self.parts, |name, m| state.pose(name, m));
        for p in &self.parts {
            self.instances.push(Instance {
                batch: (SOLID, u32::from(p.over), p.first_quad),
                quads: p.quads,
                transform: outer.then_inner(p.transform),
                light: place.light,
                colour: WHITE,
                texture,
                hurt: false,
                glint: Glint::None,
                source: 0,
            });
        }
    }

    /// Adds what a figure wears in one of its four places, if that is armour for the
    /// place and has a look (`HumanoidArmorLayer`, `EquipmentLayerRenderer`): its layers in
    /// their order, each in its colour, and its trim over them.
    #[allow(clippy::too_many_arguments)]
    fn add_armour(
        &mut self,
        figure: &Figure,
        slim: bool,
        place: usize,
        stack: &Stack,
        light: u32,
        hurt: bool,
        limb_cache: Option<&[Option<Affine>; 7]>,
        textures: &TextureTable,
    ) -> bool {
        let model = Model::Armour {
            slim,
            piece: place as u8,
        };
        if let Some(armour_limbs) = limb_cache {
            self.add_worn_with(
                figure.transform,
                true,
                place,
                stack,
                light,
                hurt,
                textures,
                |models, parts| models.draw_armour_cached(model, armour_limbs, parts),
            )
        } else {
            let wearer = (figure.transform, model);
            self.add_worn_humanoid(wearer, &figure.limbs, place, stack, light, hurt, textures)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_worn_humanoid(
        &mut self,
        (transform, model): (Affine, Model),
        limbs: &avatar::Limbs,
        place: usize,
        stack: &Stack,
        light: u32,
        hurt: bool,
        textures: &TextureTable,
    ) -> bool {
        self.add_worn_with(
            transform,
            false,
            place,
            stack,
            light,
            hurt,
            textures,
            |models, parts| {
                models.draw_humanoid(model, parts, |limb, _, m| {
                    limbs.place_limb(limb, m);
                    true
                });
            },
        )
    }

    /// The same for anything that wears armour as a figure does: `wearer` is where its
    /// model is and the model of the piece, `moves` poses that model's parts.
    fn add_worn(
        &mut self,
        wearer: (Affine, Model),
        moves: &dyn Fn(&str, &mut Moved) -> bool,
        place: usize,
        stack: &Stack,
        light: u32,
        textures: &TextureTable,
    ) {
        self.add_worn_with(
            wearer.0,
            false,
            place,
            stack,
            light,
            false,
            textures,
            |models, parts| {
                models.draw_quads_by(wearer.1, parts, |name, m| moves(name, m));
            },
        );
    }

    /// Returns whether the resolved equipment asset has `wings` layers (for callers to skip
    /// a duplicate `equipment.get` lookup when checking `add_wings` on the chest slot).
    #[allow(clippy::too_many_arguments)]
    fn add_worn_with(
        &mut self,
        transform: Affine,
        pre_transformed: bool,
        place: usize,
        stack: &Stack,
        light: u32,
        hurt: bool,
        textures: &TextureTable,
        gather_parts: impl FnOnce(&ModelSet, &mut Vec<PartDraw>),
    ) -> bool {
        const SLOTS: [EquipmentSlot; 4] = [
            EquipmentSlot::Head,
            EquipmentSlot::Chest,
            EquipmentSlot::Legs,
            EquipmentSlot::Feet,
        ];
        let c = &stack.c;
        if stack.is_empty() || c.equippable.is_none_or(|e| e.slot != SLOTS[place]) {
            return false;
        }
        let Some(asset_arc) = &c.equipment_asset else {
            return false;
        };
        let asset_ptr = asset_arc.as_ptr() as usize;
        let leggings = SLOTS[place] == EquipmentSlot::Legs;
        let cached = if let Some(e) = self.worn_assets.get(&asset_ptr) {
            e.1.as_ref()
        } else {
            if self.worn_assets.len() >= 256 {
                self.worn_assets.clear();
            }
            let entry = self.equipment.get(asset_arc.as_ref()).map(|worn| {
                let resolve = |layers: &[equipment::Layer], dir: &str| {
                    layers
                        .iter()
                        .map(|l| {
                            let path = equipment::under(dir, &l.texture);
                            let texture = self.picture(&path);
                            if texture.is_none() {
                                self.queue_lazy_texture(&path);
                            }
                            WornLayer {
                                texture,
                                dyeable: l.dyeable,
                            }
                        })
                        .collect()
                };
                WornAsset {
                    has_wings: !worn.wings.is_empty(),
                    layers: [
                        resolve(&worn.humanoid, equipment::HUMANOID_DIR),
                        resolve(&worn.leggings, equipment::LEGGINGS_DIR),
                    ],
                }
            });
            self.worn_assets
                .entry(asset_ptr)
                .or_insert((Arc::clone(asset_arc), entry))
                .1
                .as_ref()
        };
        let Some(cached) = cached else {
            return false;
        };
        let has_wings = cached.has_wings;
        let layers = &cached.layers[usize::from(leggings)];
        if layers.is_empty() {
            return has_wings;
        }
        // What it is drawn with, in order: each layer's picture and colour, then the trim.
        // Armour has at most 2-3 layers + 1 trim in vanilla; keep a tiny stack buffer first.
        let mut stack_drawn: [Option<(TextureId, u32)>; 4] = [None; 4];
        let mut stack_len = 0usize;
        let mut overflow_drawn: Option<Vec<(TextureId, u32)>> = None;
        let mut push_drawn = |item: (TextureId, u32)| {
            if let Some(v) = &mut overflow_drawn {
                v.push(item);
            } else if stack_len < stack_drawn.len() {
                stack_drawn[stack_len] = Some(item);
                stack_len += 1;
            } else {
                let mut v = std::mem::take(&mut self.worn);
                v.clear();
                v.extend(stack_drawn.into_iter().flatten());
                v.push(item);
                overflow_drawn = Some(v);
            }
        };
        for layer in layers {
            let colour = match layer.dyeable {
                None => Some(0xFF_FFFF),
                Some(undyed) => c.dyed_color.or(undyed),
            };
            let Some(colour) = colour else {
                continue;
            };
            if let Some(texture) = layer.texture.filter(|t| textures.is_ready(*t)) {
                push_drawn((texture, record_colour(colour)));
            }
        }
        if let Some(trim) = &c.trim {
            let rev = self.trims.revision();
            if self.trim_keys_rev != rev {
                self.trim_keys.clear();
                self.trim_keys_rev = rev;
            }
            let at = (Arc::as_ptr(trim) as usize, asset_ptr, leggings);
            let fast_tex = if self.trims.is_under_cap() {
                self.trim_keys.get(&at).and_then(|e| e.3)
            } else {
                None
            };
            let mut on_its_way = false;
            if let Some(texture) = fast_tex {
                if textures.is_ready(texture) {
                    push_drawn((texture, WHITE));
                } else {
                    on_its_way = true;
                }
            } else {
                if !self.trim_keys.contains_key(&at) {
                    if self.trim_keys.len() >= KEPT_TRIMS {
                        self.trim_keys.clear();
                    }
                    let key = self.equipment.get(asset_arc.as_ref()).and_then(|worn| {
                        let (picture, palette) = worn.trim_picture(trim);
                        equipment::trim_path(&picture, leggings).map(|base| (base, palette))
                    });
                    self.trim_keys
                        .insert(at, (Arc::clone(trim), Arc::clone(asset_arc), key, None));
                }
                let entry = self.trim_keys.get_mut(&at).expect("just inserted");
                if let Some(key) = &entry.2
                    && let Some(texture) = self.trims.get_or(key, || {
                        self.trim_bases
                            .get(&key.0)
                            .map_or(0, |(i, _)| i.width as usize * i.height as usize)
                    })
                    && textures.is_ready(texture)
                {
                    entry.3 = Some(texture);
                    push_drawn((texture, WHITE));
                } else {
                    on_its_way = entry.2.is_some();
                }
            }
            if on_its_way {
                self.unsettled.set(self.unsettled.get().wrapping_add(1));
            }
        }
        if stack_len == 0 && overflow_drawn.is_none() {
            return has_wings;
        }
        // Enchanted, its first layer glints; with a trim, all of it does.
        let glints = c.glints()
            && self.gui_glint_options.strength > 0.0
            && self.glint_pictures[0].is_some_and(|t| textures.is_ready(t));
        let trimmed = c.trim.is_some();
        self.parts.clear();
        gather_parts(&self.models, &mut self.parts);
        if !pre_transformed {
            for p in &mut self.parts {
                p.transform = transform.then_inner(p.transform);
            }
        }
        let armour_light = light | LIGHT_NEARER;
        let mut emit = |n: usize, texture: TextureId, colour: u32| {
            let glint = if glints && (trimmed || n == 0) {
                Glint::Armour
            } else {
                Glint::None
            };
            for p in &self.parts {
                self.instances.push(Instance {
                    batch: (ARMOUR, n as u32, p.first_quad),
                    quads: p.quads,
                    transform: p.transform,
                    light: armour_light,
                    colour,
                    texture,
                    hurt,
                    glint,
                    source: 0,
                });
            }
        };
        if let Some(v) = overflow_drawn {
            for (n, (texture, colour)) in v.iter().copied().enumerate() {
                emit(n, texture, colour);
            }
            self.worn = v;
        } else {
            for (n, entry) in stack_drawn[..stack_len].iter().enumerate() {
                let (texture, colour) = entry.expect("populated");
                emit(n, texture, colour);
            }
        }
        has_wings
    }

    /// Which skull model a worn head item corresponds to (`AbstractSkullBlock`), if any.
    fn skull_of_item(name: &str) -> Option<Skull> {
        match name {
            "minecraft:skeleton_skull" => Some(Skull::Skeleton),
            "minecraft:wither_skeleton_skull" => Some(Skull::WitherSkeleton),
            "minecraft:player_head" => Some(Skull::Player),
            "minecraft:zombie_head" => Some(Skull::Zombie),
            "minecraft:creeper_head" => Some(Skull::Creeper),
            "minecraft:piglin_head" => Some(Skull::Piglin),
            "minecraft:dragon_head" => Some(Skull::Dragon),
            _ => None,
        }
    }

    /// `CustomHeadLayer`: draws a skull or a non-armour item (carved pumpkin, block, item)
    /// worn in the head slot, at `head_transform` (`entity_at * head_part_transform`).
    #[allow(clippy::too_many_arguments)]
    fn add_head_item(
        &mut self,
        head_transform: Affine,
        stack: &Stack,
        anim_pos: f32,
        light: u32,
        atlases: Atlases,
        textures: &TextureTable,
    ) {
        if stack.is_empty() {
            return;
        }
        // Branch A: skull (`CustomHeadLayer.java:53-61`).
        if let Some(skull) = Self::skull_of_item(stack.c.name) {
            let at = head_transform.scale([1.1875; 3]);
            let (layer, texture, nearer) = if skull == Skull::Player
                && let Some(profile) = &stack.c.profile
            {
                let source = self.item_head_source(profile);
                let Some(look) = self.noted_look(&source, textures) else {
                    return;
                };
                (skin_layer(&look), look.body, false)
            } else {
                let Some((texture, opaque)) = self
                    .skull_picture(skull as usize)
                    .filter(|(t, _)| textures.is_ready(*t))
                else {
                    return;
                };
                let layer = if opaque && skull != Skull::Player {
                    SOLID
                } else {
                    CUTOUT_FACES
                };
                (layer, texture, true)
            };
            let first = self.instances.len();
            self.parts.clear();
            self.models
                .draw(Model::Skull(skull), Pose::Skull(anim_pos), &mut self.parts);
            let skull_light = if nearer { light | LIGHT_NEARER } else { light };
            for p in &self.parts {
                self.instances.push(Instance {
                    batch: (layer, u32::from(p.over), p.first_quad),
                    quads: p.quads,
                    transform: at.then_inner(p.transform),
                    light: skull_light,
                    colour: WHITE,
                    texture,
                    hurt: false,
                    glint: Glint::None,
                    source: 0,
                });
            }
            self.sort(first, layer);
            return;
        }
        // Branch B: non-skull, non-armour item (`LivingEntityRenderer.java:285-293`,
        // `CustomHeadLayer.java:62-65, 82-86`). Skip items rendered by `HumanoidArmorLayer`.
        let is_head_armour = stack
            .c
            .equippable
            .is_some_and(|e| e.slot == EquipmentSlot::Head)
            && stack.c.equipment_asset.is_some();
        if is_head_armour {
            return;
        }
        let item_at = head_transform
            .translate([0.0, -0.25, 0.0])
            .rotate_y(std::f32::consts::PI)
            .scale([0.625, -0.625, -0.625]);
        let how = HeldHow {
            left: false,
            first_person: false,
            gui: false,
            left_handed: false,
            using: false,
            use_ticks: 0,
            use_remaining: 0,
        };
        let _ = self.add_stack_in_context(
            stack,
            item_at,
            how,
            ItemContext::Head,
            light,
            atlases,
            textures,
        );
    }

    /// `WingsLayer` (`WingsLayer.java:32-73`, `ElytraModel.java:42-52`): draws elytra
    /// (or any chest equipment with `wings` layers) on a player, armour stand, or mob.
    #[allow(clippy::too_many_arguments)]
    fn add_wings(
        &mut self,
        entity_at: Affine,
        stack: &Stack,
        baby: bool,
        crouching: bool,
        elytra_rot: [f32; 3],
        player_texture: Option<TextureId>,
        light: u32,
        textures: &TextureTable,
    ) {
        let c = &stack.c;
        if stack.is_empty() || c.equippable.is_none_or(|e| e.slot != EquipmentSlot::Chest) {
            return;
        }
        let Some(asset) = c.equipment_asset.as_deref() else {
            return;
        };
        let Some(worn) = self.equipment.get(asset) else {
            return;
        };
        if worn.wings.is_empty() {
            return;
        }
        let mut drawn = std::mem::take(&mut self.worn);
        drawn.clear();
        for layer in &worn.wings {
            let Some(colour) = layer.colour(c.dyed_color) else {
                continue;
            };
            let texture = if layer.use_player_texture {
                player_texture.or_else(|| {
                    self.mob_texture(
                        &equipment::under(equipment::WINGS_DIR, &layer.texture),
                        textures,
                    )
                })
            } else {
                self.mob_texture(
                    &equipment::under(equipment::WINGS_DIR, &layer.texture),
                    textures,
                )
            };
            if let Some(texture) = texture {
                drawn.push((texture, record_colour(colour)));
            }
        }
        if drawn.is_empty() {
            self.worn = drawn;
            return;
        }
        let glints = c.glints()
            && self.gui_glint_options.strength > 0.0
            && self.glint_pictures[0].is_some_and(|t| textures.is_ready(t));
        let at = entity_at.translate([0.0, 0.0, 0.125]);
        let wing_y = if crouching { 3.0 } else { 0.0 };
        self.parts.clear();
        self.models
            .draw_by(Model::Elytra { baby }, &mut self.parts, |name, m| {
                match name {
                    "left_wing" => {
                        m.position[1] = wing_y;
                        m.rotation = elytra_rot;
                    }
                    "right_wing" => {
                        m.position[1] = wing_y;
                        m.rotation = [elytra_rot[0], -elytra_rot[1], -elytra_rot[2]];
                    }
                    _ => {}
                }
                true
            });
        for (n, (texture, colour)) in drawn.iter().copied().enumerate() {
            let glint = if glints && n == 0 {
                Glint::Armour
            } else {
                Glint::None
            };
            for p in &self.parts {
                self.instances.push(Instance {
                    batch: (CUTOUT_FACES, n as u32, p.first_quad),
                    quads: p.quads,
                    transform: at.then_inner(p.transform),
                    light: light | LIGHT_NEARER,
                    colour,
                    texture,
                    hurt: false,
                    glint,
                    source: 0,
                });
            }
        }
        self.worn = drawn;
    }

    /// Adds what a figure holds in its main hand or its other one (`ItemInHandLayer`):
    /// what the stack's item definition draws for it, placed in the hand.
    #[allow(clippy::too_many_arguments)]
    fn add_held(
        &mut self,
        figure: &Figure,
        r: &AvatarRecord,
        slim: bool,
        off_hand: bool,
        light: u32,
        limb_cache: Option<&[Option<Affine>; 7]>,
        atlases: Atlases,
        textures: &TextureTable,
    ) {
        let stack = &r.held[usize::from(off_hand)];
        if stack.is_empty() {
            return;
        }
        // The main hand is the right one, unless it is the left.
        let left = off_hand != r.left_handed;
        // Where the hand is: on the arm, turned to hold (a thin arm half a texel
        // further out).
        let arm_limb = if left { 4usize } else { 3usize };
        let world_arm = if let Some(mut cached) = limb_cache.and_then(|c| c[arm_limb]) {
            if slim {
                let dx = if left { -0.5 / 16.0 } else { 0.5 / 16.0 };
                for row in 0..3 {
                    cached.0[row][3] += figure.transform.0[row][0] * dx;
                }
            }
            Some(cached)
        } else {
            let arm = if left { "left_arm" } else { "right_arm" };
            let model = if slim {
                Model::PlayerSlim
            } else {
                Model::Player
            };
            self.models
                .part_transform_of(model, arm, |name, m| {
                    figure.place_worn(name, m);
                    if slim && name == arm {
                        m.position[0] += if left { -0.5 } else { 0.5 };
                    }
                })
                .map(|on_arm| figure.transform.then_inner(on_arm))
        };
        let Some(world_arm) = world_arm else {
            return;
        };
        let side = if left { -1.0 } else { 1.0 };
        let hand = world_arm
            .rotate_x(-std::f32::consts::FRAC_PI_2)
            .rotate_y(std::f32::consts::PI)
            .translate([side / 16.0, 0.125, -0.625]);
        let how = HeldHow {
            left,
            first_person: false,
            gui: false,
            left_handed: r.left_handed,
            using: r.using.is_some_and(|(_, off)| off == off_hand),
            use_ticks: r.using.map_or(0, |u| u.0),
            use_remaining: r.use_remaining,
        };
        let _ = self.add_held_at(stack, hand, how, light, atlases, textures);
    }

    /// Adds a stack's models where a hand at `hand` holds it, as its item's definition
    /// says for a stack held so. Returns how a GUI lights the first of them: from the
    /// side, as a block, or not; nothing for a stack that has no model.
    fn add_held_at(
        &mut self,
        stack: &Stack,
        hand: Affine,
        how: HeldHow,
        light: u32,
        atlases: Atlases,
        textures: &TextureTable,
    ) -> Option<bool> {
        self.add_stack_at(stack, hand, how, false, light, atlases, textures)
    }

    /// The same; with `ground`, as the definition says for a stack that lies on the
    /// ground or was thrown, at `hand`.
    #[allow(clippy::too_many_arguments)]
    fn add_stack_at(
        &mut self,
        stack: &Stack,
        hand: Affine,
        how: HeldHow,
        ground: bool,
        light: u32,
        atlases: Atlases,
        textures: &TextureTable,
    ) -> Option<bool> {
        let context = ItemContext::from_held(how, ground);
        self.add_stack_in_context(stack, hand, how, context, light, atlases, textures)
    }

    /// Takes in what items' definitions ask of the frame's level and player, before
    /// anything of it is gathered; `day` and `moon`: the sun's turn and the moon's phase,
    /// 0 to 1.
    pub fn set_item_world(&mut self, frame: &Frame, day: f32, moon: f32) {
        if let Some(w) = &mut self.item_world {
            w.update(frame, day, moon);
        }
    }

    /// Whether Shift is held (`extended_view`).
    pub fn set_shift(&mut self, held: bool) {
        if let Some(w) = &mut self.item_world {
            w.shift = held;
        }
    }

    /// Refreshes the cached local time at most once per second (`LocalTime.java`), called
    /// once per frame in [`Self::begin`] instead of on every held item.
    fn refresh_local_time(&mut self) {
        let now = std::time::Instant::now();
        if now.duration_since(self.local_time_at) >= std::time::Duration::from_secs(1) {
            self.local_time = read_local_time();
            self.local_time_at = now;
        }
    }

    /// Draws a stack's item definition in an explicit `ItemDisplayContext` (`head`,
    /// `fixed`, `ground`, `gui`, hands, `on_shelf`, `none`).
    #[allow(clippy::too_many_arguments)]
    fn add_stack_in_context(
        &mut self,
        stack: &Stack,
        hand: Affine,
        how: HeldHow,
        context: ItemContext,
        light: u32,
        atlases: Atlases,
        textures: &TextureTable,
    ) -> Option<bool> {
        let c = &stack.c;
        let id = c.item_model.as_deref().filter(|_| !stack.is_empty())?;
        let local_time = self.local_time;
        // (Taken out for as long as its leaves are read.)
        let items = self.items.take()?;
        let mut side_lit = None;
        let left = context.is_left();
        let has_component = |name: &str, _ignore_default: bool| has_component(stack, name);
        let mut held = held(stack, how, context, &has_component, local_time);
        // What goes by its holder or the level is made anew each time.
        let world = self.item_world.take();
        let owner = self.owner;
        let live = items.is_live(id);
        if live {
            self.note_unsettled();
        }
        let seed = owner.map_or(0, |o| {
            if o.living.is_some() {
                o.seed.wrapping_add(context as i32)
            } else {
                o.seed
            }
        });
        let needle = |n: Needle| match (&world, &owner) {
            (Some(w), Some(o)) => w.needle(n, o, c.lodestone_at.as_ref(), seed),
            _ => 0.0,
        };
        if (live || items.asks_cast(id))
            && let Some(world) = &world
        {
            held = held_by(held, stack, context, world, owner.as_ref(), &needle);
        }
        let mut bundle_item = false;
        {
            // Without strength there is nothing of it to draw.
            let glints = c.glints()
                && self.gui_glint_options.strength > 0.0
                && (!how.gui || self.gui_glint_options.gui);
            let foil = match (glints, special_foil(c)) {
                (false, _) => Glint::None,
                (true, false) => Glint::Item,
                (true, true) if how.gui => Glint::SpecialGui,
                (true, true) if how.first_person => Glint::SpecialNear,
                (true, true) => Glint::Special,
            };
            items.resolve_each(id, &held, &mut |leaf| {
                let (mesh, transformation) = match leaf {
                    Drawn::BundleItem => {
                        bundle_item = true;
                        return;
                    }
                    Drawn::Model {
                        mesh,
                        transformation,
                        ..
                    } => (mesh, transformation),
                    Drawn::Special {
                        base,
                        transformation,
                        ..
                    } => (base, transformation),
                };
                let Some(model) = items.mesh(mesh) else {
                    return;
                };
                side_lit.get_or_insert(model.gui_side_lit);
                let place = context.transform(model);
                let placed = place_item(hand, place, left).then_inner(Affine(*transformation));
                match leaf {
                    Drawn::Model { tints, .. } => self.add_item(
                        mesh,
                        model,
                        placed,
                        |tint| record_colour(tint_colour(tints, tint, c)),
                        light,
                        foil,
                        atlases,
                        textures,
                    ),
                    Drawn::Special { special, .. } => {
                        self.add_special(
                            &items, special, placed, stack, light, glints, how.gui, textures,
                        );
                    }
                    Drawn::BundleItem => {}
                }
            });
        }
        self.items = Some(items);
        self.item_world = world;
        // The stack picked out in a bundle, between the open bundle's two sides (its models
        // are moved nearer and farther for it).
        if bundle_item && let Some(inner) = &c.bundle_item {
            let _ = self.add_stack_in_context(inner, hand, how, context, light, atlases, textures);
        }
        side_lit
    }

    /// Adds an item's model where `placed` puts it: its quads by the atlas they are of
    /// and the tint that colours them, once its vertices are there.
    #[allow(clippy::too_many_arguments)]
    fn add_item(
        &mut self,
        mesh: u32,
        model: &ItemMesh,
        placed: Affine,
        colour: impl Fn(i32) -> u32,
        light: u32,
        foil: Glint,
        atlases: Atlases,
        textures: &TextureTable,
    ) {
        if model.quads.is_empty() {
            return;
        }
        match self.item_ranges.get(&mesh) {
            Some(ItemRange::Ready { .. }) => {}
            Some(ItemRange::NoRoom | ItemRange::TooLarge) => return,
            Some(_) => {
                self.note_unsettled();
                return;
            }
            None => {
                self.item_ranges.insert(mesh, ItemRange::Wanted);
                self.items_wanted.push(mesh);
                self.note_unsettled();
                return;
            }
        }
        let glint = if self.glint_pictures[1].is_some_and(|t| textures.is_ready(t)) {
            foil
        } else {
            Glint::None
        };
        self.active_block_animated |= model.block_animated;
        // What is seen through last, so that it can be put in its place among the rest.
        for translucent in [false, true] {
            let first = self.instances.len();
            for run in model.runs.iter().filter(|r| r.translucent == translucent) {
                let atlas = if run.block_atlas {
                    atlases.blocks
                } else {
                    atlases.items
                };
                let Some(texture) = atlas else {
                    // (An atlas arrives over several frames.)
                    self.note_unsettled();
                    continue;
                };
                let run_layer = if translucent {
                    ITEM_SORTED
                } else if run.opaque {
                    SOLID
                } else {
                    CUTOUT
                };
                self.instances.push(Instance {
                    batch: (run_layer, 0, run.first),
                    quads: run.count,
                    transform: placed,
                    light,
                    colour: colour(run.tint_index),
                    texture,
                    hurt: false,
                    glint,
                    source: mesh + 1,
                });
            }
            if translucent {
                self.sort(first, ITEM_SORTED);
            }
        }
    }

    /// Adds what the game draws by code of its own for an item where `placed` puts it
    /// (the special model renderers). `gui`: in a GUI's slot, where nothing is drawn
    /// nearer to the eyes than it is.
    #[allow(clippy::too_many_arguments)]
    fn add_special(
        &mut self,
        items: &ItemModels,
        special: Special,
        placed: Affine,
        stack: &Stack,
        light: u32,
        glints: bool,
        gui: bool,
        textures: &TextureTable,
    ) {
        let c = &stack.c;
        let parts = special_parts(special);
        let plain = |layer, texture| (layer, texture, WHITE, Glint::None);
        match special {
            Special::Shield | Special::Trident => {
                self.add_shield_or_trident(special, placed, c, light, glints, textures);
            }
            // (`ChestSpecialRenderer`, `ShulkerBoxSpecialRenderer`: never a glint.)
            Special::Chest { texture, .. } | Special::ShulkerBox { texture, .. } => {
                let Some(t) = self.mob_texture(items.name(texture), textures) else {
                    return;
                };
                let layer = if matches!(special, Special::Chest { .. }) {
                    CUTOUT
                } else {
                    CUTOUT_FACES
                };
                for (model, pose) in parts.into_iter().flatten() {
                    self.add_model_layers(model, pose, placed, light, &[plain(layer, t)], false);
                }
            }
            // `BannerRenderer.submitSpecial`: the pole and the cloth, the cloth's ground
            // dyed, then its patterns in their order.
            Special::Banner { colour, .. } => {
                let Some(cloth) = self.mob_texture("banner/banner_base", textures) else {
                    return;
                };
                let [Some(pole), Some(flag)] = parts else {
                    return;
                };
                self.add_model_layers(pole.0, pole.1, placed, light, &[plain(SOLID, cloth)], false);
                let dyed = |dye: u8| record_colour(DYE_COLOURS[usize::from(dye.min(15))]);
                let mut layers = [plain(SOLID, cloth); 2 + MAX_PATTERNS];
                let mut count = 1;
                if let Some(ground) = self.mob_texture("banner/base", textures) {
                    if self.banner_base_opaque {
                        layers[0] = (SOLID, ground, dyed(colour), Glint::None);
                    } else {
                        layers[count] = (PATTERN, ground, dyed(colour), Glint::None);
                        count += 1;
                    }
                }
                let patterns = c.banner_patterns.as_deref().unwrap_or(&[]);
                for (asset, dye) in patterns.iter().take(MAX_PATTERNS) {
                    if let Some(pattern) = self.mob_texture(&pattern_texture(asset), textures) {
                        layers[count] = (PATTERN, pattern, dyed(*dye), Glint::None);
                        count += 1;
                    }
                }
                self.add_model_layers(flag.0, flag.1, placed, light, &layers[..count], false);
            }
            // `SkullSpecialRenderer`: `entityCutoutZOffset`, so nearer than it is.
            Special::Head { kind, texture, .. } => {
                let t = match texture {
                    Some(name) => self.mob_texture(items.name(name), textures),
                    None => self
                        .skull_picture(skull_of(kind) as usize)
                        .filter(|(t, _)| textures.is_ready(*t))
                        .map(|(t, _)| t),
                };
                let Some(t) = t else {
                    return;
                };
                for (model, pose) in parts.into_iter().flatten() {
                    let layers = [plain(CUTOUT_FACES, t)];
                    self.add_model_layers(model, pose, placed, light, &layers, !gui);
                }
            }
            // `PlayerHeadSpecialRenderer`: the profile's skin, else the default one, both
            // `entityTranslucent` (`PlayerSkinRenderCache.DEFAULT_PLAYER_SKIN_RENDER_TYPE`).
            Special::PlayerHead => {
                let (layer, t) = if let Some(profile) = &c.profile {
                    let source = self.item_head_source(profile);
                    let Some(look) = self.noted_look(&source, textures) else {
                        return;
                    };
                    (skin_layer(&look), look.body)
                } else {
                    let skull = self.skull_picture(Skull::Player as usize);
                    let Some((t, _)) = skull.filter(|(t, _)| textures.is_ready(*t)) else {
                        return;
                    };
                    (SKIN, t)
                };
                for (model, pose) in parts.into_iter().flatten() {
                    self.add_model_layers(model, pose, placed, light, &[plain(layer, t)], false);
                }
            }
            // `ConduitSpecialRenderer`: `ModelLayers.CONDUIT_SHELL` with `entitySolid`.
            Special::Conduit => {
                let Some(t) = self.mob_texture(CONDUIT_TEXTURE, textures) else {
                    return;
                };
                self.add_layer_parts(
                    CONDUIT_LAYER,
                    placed,
                    light,
                    SOLID,
                    t,
                    WHITE,
                    Glint::None,
                    |_, _| true,
                );
            }
            // `DecoratedPotSpecialRenderer`: base (`neck`, `top`, `bottom`) + 4 sides
            // textured from `pot_decorations` (`[back, left, right, front]`).
            Special::DecoratedPot => {
                let sides =
                    pot_decorations(stack).map(|p| p.and_then(special_blocks::pattern_index));
                self.add_pot(placed, light, sides, textures);
            }
            // `CopperGolemStatueSpecialRenderer`: `CopperGolemStatueModel` (`entityCutout`,
            // root y=0, zRot=PI).
            Special::CopperGolemStatue { texture, pose } => {
                let Some(t) = self.mob_texture(items.name(texture), textures) else {
                    return;
                };
                self.add_layer_parts(
                    copper_golem_statue_layer(pose),
                    placed,
                    light,
                    CUTOUT,
                    t,
                    WHITE,
                    Glint::None,
                    copper_golem_statue_pose,
                );
            }
            // `BellSpecialRenderer`: `ModelLayers.BELL` at rest (`entitySolid`).
            Special::Bell => {
                let Some(t) = self.mob_texture(BELL_TEXTURE, textures) else {
                    return;
                };
                self.add_layer_parts(
                    BELL_LAYER,
                    placed,
                    light,
                    SOLID,
                    t,
                    WHITE,
                    Glint::None,
                    |_, _| true,
                );
            }
            // `BookSpecialRenderer`: `ModelLayers.BOOK` posed by `open_angle` (deg),
            // `page1`, `page2` (`entitySolid`).
            Special::Book {
                open_angle,
                page1,
                page2,
            } => {
                let Some(t) = self.mob_texture(book::TEXTURE, textures) else {
                    return;
                };
                let state = BookState {
                    openness: open_angle * BOOK_DEGREES,
                    page_flip1: page1,
                    page_flip2: page2,
                };
                self.add_layer_parts(
                    book::LAYER,
                    placed,
                    light,
                    SOLID,
                    t,
                    WHITE,
                    Glint::None,
                    |name, m| state.pose(name, m),
                );
            }
            // `EndCubeSpecialRenderer`.
            Special::EndCube { effect } => self.add_end_faces(effect, placed, false, textures),
            Special::Other => {}
        }
    }

    /// Emits all posed parts of a named `model_layers.bin` layer for a special item model.
    #[allow(clippy::too_many_arguments)]
    fn add_layer_parts(
        &mut self,
        layer_name: &str,
        placed: Affine,
        light: u32,
        render_layer: u8,
        texture: TextureId,
        colour: u32,
        glint: Glint,
        moves: impl FnMut(&str, &mut Moved) -> bool,
    ) {
        self.parts.clear();
        if !self.models.draw_layer(layer_name, &mut self.parts, moves) {
            return;
        }
        let first = self.instances.len();
        for p in &self.parts {
            self.instances.push(Instance {
                batch: (render_layer, u32::from(p.over), p.first_quad),
                quads: p.quads,
                transform: placed.then_inner(p.transform),
                light,
                colour,
                texture,
                hurt: false,
                glint,
                source: 0,
            });
        }
        self.sort(first, render_layer);
    }

    /// Adds a block entity's model posed so where `placed` puts it, once in each of
    /// `layers` (its layer, picture, colour and glint), in order; `nearer`: drawn
    /// nearer to the eyes than it is, as skulls are.
    fn add_model_layers(
        &mut self,
        model: Model,
        pose: Pose,
        placed: Affine,
        light: u32,
        layers: &[(u8, TextureId, u32, Glint)],
        nearer: bool,
    ) {
        self.parts.clear();
        self.models.draw(model, pose, &mut self.parts);
        let mut pat_place = 0u32;
        for &(layer, texture, colour, glint) in layers {
            let first = self.instances.len();
            let this_pat = if layer == PATTERN {
                let p = pat_place;
                pat_place += 1;
                p
            } else {
                0
            };
            let layer_light = if nearer { light | LIGHT_NEARER } else { light };
            for p in &self.parts {
                let batch_place = if layer == PATTERN {
                    this_pat * 2 + u32::from(p.over)
                } else {
                    u32::from(p.over)
                };
                self.instances.push(Instance {
                    batch: (layer, batch_place, p.first_quad),
                    quads: p.quads,
                    transform: placed.then_inner(p.transform),
                    light: layer_light,
                    colour,
                    texture,
                    hurt: false,
                    glint,
                    source: 0,
                });
            }
            self.sort(first, layer);
        }
    }

    /// Whose skin a head that is an item shows: the same source for the same profile, so
    /// that its look is found by it.
    fn item_head_source(&mut self, profile: &Arc<ResolvableProfile>) -> Arc<SkinSource> {
        if self.item_heads.len() >= KEPT_ITEM_HEADS {
            self.item_heads.clear();
        }
        let (_, source) = self
            .item_heads
            .entry(Arc::as_ptr(profile) as usize)
            .or_insert_with(|| {
                let source = Arc::new(SkinSource::Profile((**profile).clone()));
                (Arc::clone(profile), source)
            });
        Arc::clone(source)
    }

    /// The look of a head that is an item, or of a face in a GUI; one whose skin is still
    /// on its way is noted ([`Self::note_unsettled`]), so that its default is not kept for
    /// good.
    fn noted_look(
        &mut self,
        source: &Arc<SkinSource>,
        textures: &TextureTable,
    ) -> Option<super::skins::Look> {
        let look = self.skins.look_cacheable(source, textures);
        if !look.as_ref().is_some_and(|(_, settled)| *settled) {
            self.note_unsettled();
        }
        look.map(|(look, _)| look)
    }

    /// Adds a shield or a trident where `placed` puts it, from the game's own model of
    /// it (`ShieldSpecialRenderer`, `TridentSpecialRenderer`).
    fn add_shield_or_trident(
        &mut self,
        special: Special,
        placed: Affine,
        c: &Components,
        light: u32,
        glints: bool,
        textures: &TextureTable,
    ) {
        let patterns = c.banner_patterns.as_deref().unwrap_or(&[]);
        let patterned = !patterns.is_empty() || c.base_color.is_some();
        let (model, base) = match special {
            Special::Shield if patterned => (Model::Shield, "shield/shield_base"),
            Special::Shield => (Model::Shield, "shield/shield_base_nopattern"),
            Special::Trident => (Model::Trident, TRIDENT),
            _ => return,
        };
        let usable = |r: &Self, path: &str| r.mob_texture(path, textures);
        let Some(texture) = usable(self, base) else {
            return;
        };
        // A shield with patterns does not glint here: its glint is a draw of its own.
        let glint =
            if glints && !patterned && self.glint_pictures[1].is_some_and(|t| textures.is_ready(t))
            {
                match special {
                    Special::Shield => Glint::Shield,
                    _ => Glint::Entity,
                }
            } else {
                Glint::None
            };
        // Its ground, then its patterns over it in their order.
        let mut drawn = [(SOLID, texture, WHITE, glint); 2 + MAX_PATTERNS];
        let mut count = 1;
        let mut push = |entry| {
            drawn[count] = entry;
            count += 1;
        };
        if special == Special::Shield && patterned {
            let dyed = |dye: u8| record_colour(DYE_COLOURS[usize::from(dye.min(15))]);
            if let Some(ground) = usable(self, "shield/base") {
                push((
                    PATTERN,
                    ground,
                    dyed(c.base_color.unwrap_or(0)),
                    Glint::None,
                ));
            }
            for (asset, dye) in patterns.iter().take(MAX_PATTERNS) {
                if let Some(pattern) = usable(self, &equipment::under(SHIELD_DIR, asset)) {
                    push((PATTERN, pattern, dyed(*dye), Glint::None));
                }
            }
        }
        let (base_layer, base_tex, base_col, base_glint) = drawn[0];
        if let Some((first_quad, quads)) = self.models.merged_resting(model) {
            self.instances.push(Instance {
                batch: (base_layer, 0, first_quad),
                quads,
                transform: placed,
                light,
                colour: base_col,
                texture: base_tex,
                hurt: false,
                glint: base_glint,
                source: 0,
            });
        } else {
            self.parts.clear();
            self.models.draw(model, Pose::Rest, &mut self.parts);
            for p in &self.parts {
                self.instances.push(Instance {
                    batch: (base_layer, 0, p.first_quad),
                    quads: p.quads,
                    transform: placed.then_inner(p.transform),
                    light,
                    colour: base_col,
                    texture: base_tex,
                    hurt: false,
                    glint: base_glint,
                    source: 0,
                });
            }
        }
        if count > 1 {
            // Vanilla's `ShieldSpecialRenderer` draws banner ground/patterns only on
            // `model.plate()`, never on `handle` (whose UV has alpha = 0 in pattern textures).
            // (Leaving out all but the plate would leave out the root that carries it.)
            self.parts.clear();
            self.models
                .draw_by(Model::Shield, &mut self.parts, |name, _| name != "handle");
            for (pat_idx, (layer, texture, colour, glint)) in
                drawn.into_iter().take(count).skip(1).enumerate()
            {
                for p in &self.parts {
                    self.instances.push(Instance {
                        batch: (layer, pat_idx as u32, p.first_quad),
                        quads: p.quads,
                        transform: placed.then_inner(p.transform),
                        light,
                        colour,
                        texture,
                        hurt: false,
                        glint,
                        source: 0,
                    });
                }
            }
        }
    }

    /// Colours the trims asked for, at most [`TRIM_TEXELS_PER_FRAME`] texels a frame (a
    /// larger one over several frames, the others waiting), and stages their textures.
    fn stage_trims(&mut self, textures: &mut TextureTable, uploads: &mut UploadRing) {
        let mut put = std::mem::take(&mut self.trims_put);
        for (key, id) in put.drain(..) {
            let gone = self.trims.made(&key, Some(id));
            self.drop_trims(textures, Vec::from_iter(gone));
        }
        self.trims_put = put;
        if self.room.held() {
            return;
        }
        // A large one under way goes on, and takes the frame's share.
        if let Some(c) = &mut self.trim_colouring {
            let done = match self.trim_bases.get(&c.key.0) {
                _ if !self.trims.is_kept(&c.key) => Some(Vec::new()),
                Some((image, _)) => c.step(&image.rgba, TRIM_TEXELS_PER_FRAME),
                None => Some(Vec::new()),
            };
            if let Some(rgba) = done
                && let Some(c) = self.trim_colouring.take()
            {
                self.trim_made(textures, uploads, &c.key, c.width, c.height, rgba);
            }
            return;
        }
        let bases = &self.trim_bases;
        let texels = |key: &TrimKey| {
            bases
                .get(&key.0)
                .map_or(0, |(i, _)| i.width as usize * i.height as usize)
        };
        const MAX_TRIMS_PER_FRAME: usize = 8;
        let mut keys = self.trims.take_wanted(texels).into_iter();
        let mut created = 0usize;
        while let Some(key) = keys.next() {
            if created >= MAX_TRIMS_PER_FRAME {
                self.trims.again(&key);
                for rest in keys {
                    self.trims.again(&rest);
                }
                return;
            }
            let Some((width, height, mapping)) = self.trim_source(&key) else {
                let gone = self.trims.made(&key, None);
                self.drop_trims(textures, Vec::from_iter(gone));
                continue;
            };
            // One that needs a slot of its own leaves a small table's last ones, as a
            // mob's picture does.
            if self.few_slots
                && textures.spare() < KEPT_BACK
                && !skins::goes_in_a_cell(width, height)
            {
                self.room.want();
                self.trims.again(&key);
                continue;
            }
            let mut c = Colouring::new(key, width, height, mapping);
            let Some((image, _)) = self.trim_bases.get(&c.key.0) else {
                continue;
            };
            match c.step(&image.rgba, TRIM_TEXELS_PER_FRAME) {
                Some(rgba) => {
                    self.trim_made(textures, uploads, &c.key, width, height, rgba);
                    created += 1;
                }
                // Larger than a frame's share (so the first, and only one, of the frame's).
                None => {
                    self.trim_colouring = Some(c);
                    for rest in keys {
                        self.trims.again(&rest);
                    }
                    return;
                }
            }
        }
    }

    /// A trim's picture is coloured: its texture is made (a large one streamed), and
    /// kept; one that can't be staged now is asked for again.
    fn trim_made(
        &mut self,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        key: &TrimKey,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) {
        let alpha = (!rgba.is_empty())
            .then(|| ArmourTextureAlpha::analyze(&self.models, width, height, &rgba));
        let made = if rgba.is_empty() {
            Ok(None)
        } else if rgba.len() <= TRIM_TEXELS_PER_FRAME * 4 {
            let image = SkyImage {
                width,
                height,
                rgba,
            };
            self.skins.put_trim(textures, uploads, &image).map(Some)
        } else {
            // In tiles, from the coloured picture itself (no copy of it).
            match textures.create(TextureDesc::rgba8(width, height)) {
                Ok(id) => match textures.stream(uploads, id, vec![rgba]) {
                    Ok(()) => Ok(Some(id)),
                    Err(e) => {
                        textures.destroy(id);
                        Err(e.try_again())
                    }
                },
                Err(e) => Err(e.try_again()),
            }
        };
        if made == Err(true) && textures.spare() == 0 {
            self.room.want();
        }
        match made {
            Ok(Some(id)) => {
                if let Some(a) = alpha {
                    self.armour_alphas.insert(id, a);
                }
                self.trims_put.push((key.clone(), id));
            }
            Err(true) => self.trims.again(key),
            Ok(None) | Err(false) => {
                let gone = self.trims.made(key, None);
                self.drop_trims(textures, Vec::from_iter(gone));
            }
        }
    }

    /// What a trim's picture is coloured from: its size and the mapping of its palette.
    /// Nothing for a picture larger than [`KEPT_TRIM_TEXELS`], or a palette of more than
    /// [`MAX_PALETTE_COLOURS`].
    ///
    /// [`KEPT_TRIM_TEXELS`]: super::trims::KEPT_TRIM_TEXELS
    /// [`MAX_PALETTE_COLOURS`]: super::trims::MAX_PALETTE_COLOURS
    fn trim_source(
        &self,
        key: &(String, Option<String>),
    ) -> Option<(u32, u32, Option<equipment::PaletteMapping>)> {
        let (image, base) = self.trim_bases.get(&key.0)?;
        let palettes: Vec<&[u8]> = [
            base.as_deref(),
            key.1.as_deref().and_then(equipment::palette_path),
        ]
        .into_iter()
        .flatten()
        .filter_map(|p| self.palettes.get(p).map(Vec::as_slice))
        .collect();
        if !trim_allowed(image.width as usize * image.height as usize, &palettes) {
            return None;
        }
        let mapping = key
            .1
            .as_deref()
            .and_then(equipment::palette_path)
            .and_then(|target| {
                equipment::palette_mapping(
                    self.palettes.get(base.as_deref()?)?,
                    self.palettes.get(target)?,
                )
            });
        Some((image.width, image.height, mapping))
    }

    /// Draws what was gathered, into `pass`, which has a depth attachment. `indices` are
    /// the shared quad indices.
    ///
    /// # Safety
    /// `pass` is of the frame being recorded, whose `UploadRing::record` and
    /// [`Self::note_ready`] have run; `indices` and the light map can be read.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        cardinal: CardinalLight,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
        screen: [f32; 2],
    ) {
        profiling::scope!("block_entities_draw");
        let Some(range) = self.pool.resolve(self.range).filter(|_| self.ready) else {
            return;
        };
        // SAFETY: the caller's.
        unsafe {
            self.draw_world_models(
                pass,
                frame_data,
                view,
                fog,
                match cardinal {
                    CardinalLight::Default => LIGHTS_USUAL,
                    CardinalLight::Nether => LIGHTS_NETHER,
                },
                lightmap,
                indices,
                (range.buffer, range.offset),
            )
        };
        // SAFETY: the caller's.
        unsafe { self.draw_lit_quads(pass, frame_data, view, fog, lightmap) };
        // SAFETY: the caller's.
        unsafe { self.draw_bolts(pass, frame_data, view, fog, lightmap) };
        // SAFETY: the caller's.
        unsafe { self.draw_world_lines(pass, frame_data, view, fog, lightmap, screen) };
        // Over the boards the mesher drew.
        // SAFETY: the caller's.
        unsafe { self.draw_signs(pass, frame_data, view, fog, lightmap, indices) };
        // SAFETY: the caller's.
        unsafe { self.draw_maps(pass, frame_data, view, fog, lightmap, indices) };
        // SAFETY: the caller's.
        unsafe { self.draw_names(pass, frame_data, view, fog, lightmap, indices) };
        // SAFETY: the caller's.
        unsafe { self.draw_display_texts(pass, frame_data, view, fog, lightmap, indices) };
    }

    /// Draws the player's own hands, as [`Self::gather_hand`] left them, into `pass`,
    /// whose depths have been cleared: `view` is the hands' own, with the field of view
    /// they are always seen with.
    ///
    /// # Safety
    /// As [`Self::draw`].
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_hand(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        cardinal: CardinalLight,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
    ) {
        if self.hand.is_empty() && self.hand_fire.is_empty() {
            return;
        }
        if !self.hand.is_empty()
            && let Some(range) = self.pool.resolve(self.range).filter(|_| self.ready)
        {
            // Drawn as the world's models are, in their place; no shadow is among them.
            std::mem::swap(&mut self.instances, &mut self.hand);
            std::mem::swap(&mut self.sorted, &mut self.hand_sorted);
            let shadows = std::mem::take(&mut self.shadows);
            let parts = self.stats.parts;
            // SAFETY: the caller's.
            unsafe {
                self.draw_models(
                    pass,
                    frame_data,
                    view,
                    fog,
                    match cardinal {
                        CardinalLight::Default => LIGHTS_USUAL,
                        CardinalLight::Nether => LIGHTS_NETHER,
                    },
                    lightmap,
                    indices,
                    (range.buffer, range.offset),
                )
            };
            self.stats.hand_parts = std::mem::replace(&mut self.stats.parts, parts);
            self.shadows = shadows;
            std::mem::swap(&mut self.instances, &mut self.hand);
            std::mem::swap(&mut self.sorted, &mut self.hand_sorted);
        }
        if !self.hand_fire.is_empty()
            && let Some((world, matrix)) = write_world(frame_data, view, [1.0; 2], lightmap)
        {
            let count = self.hand_fire.len();
            if let Some((first, bytes)) = frame_data.alloc(count as u32 * LIT_QUAD.words(), 4) {
                for (q, record) in self
                    .hand_fire
                    .iter()
                    .zip(bytes.as_chunks_mut::<LIT_QUAD_BYTES>().0)
                {
                    write_lit_quad(record, q);
                }
                let push = model_push([world, matrix, first, 1], &Fog::NONE, &view.view_projection);
                // SAFETY: push constants match lit_quad.vert and records were written above.
                unsafe {
                    pass.draw(
                        PipelineId::LitQuadTranslucent.index(),
                        &push,
                        6,
                        count as u32,
                    )
                };
                self.stats.draws += 1;
            }
        }
    }

    /// Draws what [`Self::gather_item_activation`] gathered, with the depths the hands
    /// left (vanilla's "Screen effects" pass shares the hands' depth buffer), under
    /// `Lighting.Entry.ITEMS_3D`'s two lights in the eye's own space.
    ///
    /// # Safety
    /// As [`Self::draw`].
    pub unsafe fn draw_item_activation(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        fog: &Fog,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
    ) {
        let Some(view) = self.activation_view else {
            return;
        };
        let Some(range) = self.pool.resolve(self.range).filter(|_| self.ready) else {
            return;
        };
        std::mem::swap(&mut self.instances, &mut self.activation);
        std::mem::swap(&mut self.sorted, &mut self.activation_sorted);
        let shadows = std::mem::take(&mut self.shadows);
        let parts = self.stats.parts;
        // SAFETY: the caller's.
        unsafe {
            self.draw_models(
                pass,
                frame_data,
                &view,
                fog,
                LIGHTS_GUI_SIDE,
                lightmap,
                indices,
                (range.buffer, range.offset),
            )
        };
        self.stats.parts = parts;
        self.shadows = shadows;
        std::mem::swap(&mut self.instances, &mut self.activation);
        std::mem::swap(&mut self.sorted, &mut self.activation_sorted);
    }

    /// The game's font, as the signs are written in it.
    pub fn font(&self) -> &Font {
        &self.font
    }

    /// The `minecraft:alt` font.
    pub fn alt_font(&self) -> &Font {
        &self.alt_font
    }

    /// The language texts are translated with.
    pub fn lang(&self) -> &HashMap<String, String> {
        &self.lang
    }

    /// Translates texts with `lang` from now on (the game's language changed): whether
    /// it is another.
    pub fn set_lang(&mut self, lang: Arc<HashMap<String, String>>) -> bool {
        if Arc::ptr_eq(&self.lang, &lang) {
            return false;
        }
        self.lang = lang;
        // (Names and texts laid out in the old one are laid out again.)
        self.names.clear();
        self.named_arena.clear();
        self.named_rev = self.named_rev.wrapping_add(1);
        self.display_laid.clear();
        self.display_laid_arena.clear();
        self.display_rev = self.display_rev.wrapping_add(1);
        self.maps.forget_marks();
        true
    }

    /// Changes whenever something is gathered without a model, texture or skin that is
    /// still on its way: what was gathered meanwhile is not to be kept for later frames.
    #[inline]
    pub fn unsettled(&self) -> u64 {
        self.unsettled.get()
    }

    /// Whether glint rendering is currently visible (strength > 0).
    #[inline]
    pub fn glint_visible(&self) -> bool {
        self.gui_glint_options.strength > 0.0
    }

    /// Current skin cache revision (bumped when default skins, patched skins, or downloaded
    /// player skins arrive/reload), used to invalidate cached hotbar player-head icons.
    #[inline]
    pub fn skins_revision(&self) -> u64 {
        self.skins.revision()
    }

    /// Whether every skin stays that was wanted once. Past the cap those not wanted for
    /// longest go: what is kept with a face in it has to be gathered again, to want it.
    /// (With a budget they go sooner, but then none counts as settled.)
    #[inline]
    pub fn skins_under_cap(&self) -> bool {
        self.skins.is_under_cap()
    }

    /// Whether a glyph page texture has strictly binary (`{0, 255}`) alpha values.
    pub fn page_binary_alpha(&self, tex: u32) -> bool {
        self.pages.page_binary_alpha(tex)
    }

    /// Gathers one hotbar stack at atlas pixel-grid origin `(x, y)` (in GUI units, at `scale`)
    /// and classifies whether it is safe to bake into the persistent off-screen hotbar atlas.
    pub fn gather_atlas_gui_item(
        &mut self,
        stack: &Stack,
        x: i32,
        y: i32,
        scale: f32,
        block_atlas: TextureId,
        textures: &TextureTable,
    ) -> AtlasItemResult {
        if stack.is_empty() || !self.ready {
            return AtlasItemResult::Pending;
        }
        if (stack.c.glints() && self.glint_visible())
            || (self.items.as_ref().zip(stack.c.item_model.as_deref()))
                .is_some_and(|(items, id)| items.is_live(id) || items.asks_cast(id))
        {
            return AtlasItemResult::Uncacheable;
        }
        let atlases = Atlases {
            items: self.item_atlas.filter(|t| textures.is_ready(*t)),
            blocks: Some(block_atlas).filter(|t| textures.is_ready(*t)),
        };
        if atlases.items.is_none() || atlases.blocks.is_none() {
            return AtlasItemResult::Pending;
        }
        let light = record_light(GUI_LIGHT.0, GUI_LIGHT.1);
        let side = 16.0 * scale;
        let at = Affine::IDENTITY
            .translate([(x + 8) as f32 * scale, (y + 8) as f32 * scale, 0.0])
            .scale([side, -side, side]);
        let how = HeldHow {
            left: false,
            first_person: false,
            gui: true,
            left_handed: false,
            using: false,
            use_ticks: 0,
            use_remaining: 0,
        };
        let sorted = std::mem::take(&mut self.sorted);
        let mut gathered = std::mem::take(&mut self.instances);
        let anim_before = self.active_block_animated;
        self.active_block_animated = 0;
        let unsettled_before = self.unsettled.get();
        self.owner = self.item_world.as_ref().and_then(|w| w.player);
        let side_lit = self.add_held_at(stack, at, how, light, atlases, textures);
        let touched_animated = self.active_block_animated != 0;
        self.active_block_animated |= anim_before;
        let result = if self.unsettled.get() != unsettled_before {
            // (A shield without its patterns yet, a head without its skin.)
            AtlasItemResult::Pending
        } else if let Some(side_lit) = side_lit
            && !self.instances.is_empty()
        {
            let static_opaque = !touched_animated
                && self.sorted.is_empty()
                && self.instances.iter().all(|i| {
                    matches!(
                        i.batch.0,
                        SOLID | CUTOUT | CUTOUT_FACES | ARMOUR | PATTERN | SKIN
                    ) && (i.colour >> 24) == 255
                        && i.glint == Glint::None
                });
            if static_opaque {
                let mut out = GuiItems::default();
                out.0[usize::from(side_lit)] = std::mem::take(&mut self.instances);
                AtlasItemResult::Static(out)
            } else {
                AtlasItemResult::Uncacheable
            }
        } else {
            // (An empty or unknown model, or one without room among the meshes: gathered
            // live it shows as soon as there is room.)
            AtlasItemResult::Uncacheable
        };
        self.instances.clear();
        self.sorted.clear();
        std::mem::swap(&mut self.instances, &mut gathered);
        self.sorted = sorted;
        result
    }

    /// Adds the items a GUI shows (`GuiGraphicsExtractor.item`, `GuiItemAtlas.drawToSlot`):
    /// each of `items` holds `slots`' stack of its number in a square of 16 GUI units,
    /// which are `scale` pixels each. `using` is the slot whose stack is being used, for
    /// so many ticks with so many left.
    pub fn gather_gui_items(
        &mut self,
        items: &[HudItem],
        slots: &[Stack],
        scale: f32,
        using: Option<(usize, i32, i32)>,
        block_atlas: TextureId,
        textures: &TextureTable,
    ) {
        let atlases = Atlases {
            items: self.item_atlas.filter(|t| textures.is_ready(*t)),
            blocks: Some(block_atlas).filter(|t| textures.is_ready(*t)),
        };
        let light = record_light(GUI_LIGHT.0, GUI_LIGHT.1);
        let side = 16.0 * scale;
        let sorted = std::mem::take(&mut self.sorted);
        let mut gathered = std::mem::take(&mut self.instances);
        let player = self.item_world.as_ref().and_then(|w| w.player);
        for item in items {
            let Some(stack) = slots.get(item.slot) else {
                continue;
            };
            // The player's, whatever slot it is in, with needles of the slot's own.
            self.owner = player
                .filter(|_| item.owner != HudItemOwner::Nobody)
                .map(|p| Owner {
                    seed: item.slot as i32,
                    ..p
                });
            if let Some(w) = &mut self.item_world {
                w.carried = match item.owner {
                    HudItemOwner::Cursor => stack.identity,
                    _ => 0,
                };
            }
            // Pixels from the target's corner: the slot's middle, the model a slot wide
            // and upright, towards the eyes.
            let mut at = Affine::IDENTITY;
            if let Some([wide, tall]) = item.squeeze {
                let about = [
                    (item.x + 8) as f32 * scale,
                    (item.y + 12) as f32 * scale,
                    0.0,
                ];
                at = at
                    .translate(about)
                    .scale([wide, tall, 1.0])
                    .translate(about.map(|c| -c));
            }
            let at = at
                .translate([
                    (item.x + 8) as f32 * scale,
                    (item.y + 8) as f32 * scale,
                    item.z * scale,
                ])
                .scale([side, -side, side]);
            let used = using.filter(|u| u.0 == item.slot);
            let how = HeldHow {
                left: false,
                first_person: false,
                gui: true,
                left_handed: false,
                using: used.is_some(),
                use_ticks: used.map_or(0, |u| u.1),
                use_remaining: used.map_or(0, |u| u.2),
            };
            // How its first model is lit, all of it is.
            if let Some(side_lit) = self.add_held_at(stack, at, how, light, atlases, textures) {
                self.gui[usize::from(side_lit)].append(&mut self.instances);
            }
            self.instances.clear();
            self.sorted.clear();
        }
        std::mem::swap(&mut self.instances, &mut gathered);
        self.sorted = sorted;
    }

    /// The HUD's extras' items ([`ruthenium_ui::hud::HudExtras`]), with those gathered so
    /// far: as the hotbar's, but anywhere and of any size, in GUI units; `scale` is the
    /// GUI scale.
    pub fn gather_extra_items(
        &mut self,
        items: &[ExtraItem],
        scale: f32,
        block_atlas: TextureId,
        textures: &TextureTable,
    ) {
        let atlases = Atlases {
            items: self.item_atlas.filter(|t| textures.is_ready(*t)),
            blocks: Some(block_atlas).filter(|t| textures.is_ready(*t)),
        };
        let light = record_light(GUI_LIGHT.0, GUI_LIGHT.1);
        let sorted = std::mem::take(&mut self.sorted);
        let mut gathered = std::mem::take(&mut self.instances);
        self.owner = self.item_world.as_ref().and_then(|w| w.player);
        for item in items {
            // As the hotbar's: the middle of its square, a square wide, upright.
            let side = 16.0 * item.scale * scale;
            let at = Affine::IDENTITY
                .translate([
                    (item.x + 8.0 * item.scale) * scale,
                    (item.y + 8.0 * item.scale) * scale,
                    0.0,
                ])
                .scale([side, -side, side]);
            let how = HeldHow {
                left: false,
                first_person: false,
                gui: true,
                left_handed: false,
                using: false,
                use_ticks: 0,
                use_remaining: 0,
            };
            if let Some(side_lit) = self.add_held_at(&item.stack, at, how, light, atlases, textures)
            {
                if let Some(opacity) = item.opacity {
                    extra_items_fade(&mut self.instances, opacity);
                }
                self.gui[usize::from(side_lit)].append(&mut self.instances);
            }
            self.instances.clear();
            self.sorted.clear();
        }
        std::mem::swap(&mut self.instances, &mut gathered);
        self.sorted = sorted;
    }

    /// The items a GUI shows gathered so far, taken out to be drawn as a layer of their
    /// own (with [`Self::put_gui_items`] before [`Self::draw_gui_items`]).
    pub(crate) fn take_gui_items(&mut self) -> GuiItems {
        GuiItems(std::mem::take(&mut self.gui))
    }

    /// The items a layer gathered, to be drawn next.
    pub(crate) fn put_gui_items(&mut self, items: GuiItems) {
        self.gui = items.0;
    }

    /// Draws the items a GUI shows, as [`Self::gather_gui_items`] left them, into
    /// `pass`, whose depths have been cleared, on a target of `size` pixels.
    ///
    /// # Safety
    /// As [`Self::draw`].
    pub unsafe fn draw_gui_items(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        size: [f32; 2],
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
    ) {
        if self.gui.iter().all(Vec::is_empty) {
            return;
        }
        let Some(range) = self.pool.resolve(self.range).filter(|_| self.ready) else {
            return;
        };
        let view = View::gui(size);
        let sorted = std::mem::take(&mut self.sorted);
        let shadows = std::mem::take(&mut self.shadows);
        let parts = self.stats.parts;
        let mut drawn = 0;
        for (list, lights) in [LIGHTS_GUI_FLAT, LIGHTS_GUI_SIDE].into_iter().enumerate() {
            std::mem::swap(&mut self.instances, &mut self.gui[list]);
            // SAFETY: the caller's.
            unsafe {
                self.draw_models(
                    pass,
                    frame_data,
                    &view,
                    &Fog::NONE,
                    lights,
                    lightmap,
                    indices,
                    (range.buffer, range.offset),
                )
            };
            drawn += std::mem::replace(&mut self.stats.parts, 0);
            std::mem::swap(&mut self.instances, &mut self.gui[list]);
        }
        self.stats.gui_parts = drawn;
        self.stats.parts = parts;
        self.shadows = shadows;
        self.sorted = sorted;
    }

    /// What the HUD draws over its items: its quads, with its texts and the faces each
    /// where it belongs between them. A glyph whose picture has not arrived yet is left
    /// out, and a face whose skin has not is noted ([`Self::unsettled`]). Returns how many
    /// of the quads are glyphs'.
    pub fn gui_over(
        &mut self,
        layout: &HudLayout,
        textures: &TextureTable,
        out: &mut Vec<Quad>,
    ) -> u32 {
        let mut glyphs = 0;
        weave(layout, false, out, |piece, out| match piece {
            Woven::Face(face) => {
                if let Some(look) = self.noted_look(&face.skin, textures) {
                    out.extend(face_quads(face, look.body));
                }
            }
            Woven::Text(text) => {
                let before = out.len();
                self.gui_text(text, out);
                glyphs += (out.len() - before) as u32;
            }
        });
        glyphs
    }

    /// What a container screen draws under its items: its quads, with its labels each
    /// where it belongs between them. Returns how many of the quads are glyphs'.
    pub fn gui_under(&mut self, layout: &HudLayout, out: &mut Vec<Quad>) -> u32 {
        let mut glyphs = 0;
        weave(layout, true, out, |piece, out| {
            if let Woven::Text(text) = piece {
                let before = out.len();
                self.gui_text(text, out);
                glyphs += (out.len() - before) as u32;
            }
        });
        glyphs
    }

    /// A line of text as a GUI's quads, in the game's font (`Font.prepareText`,
    /// `BakedSheetGlyph.renderChar`): each glyph over its shadow, then the bars; cut to
    /// the text's own rectangle, if it has one.
    fn gui_text(&mut self, text: &HudText, out: &mut Vec<Quad>) {
        let before = out.len();
        let random = &mut self.random;
        let mut pick = |below: usize| next_random(random, below);
        let font = if text.alt { &self.alt_font } else { &self.font };
        let pages = &mut self.pages;
        let mut pen = Pen {
            at: [text.x, text.y],
            scale: text.scale,
            x: 0.0,
            color: text.color,
            shadow: text.shadow,
            before: None,
            bars: Vec::new(),
        };
        let mut put = |c: char, style: Style| {
            let own = font_of(font, style);
            let c = sign::drawn(c, style, own, &mut pick);
            let glyph = own.glyph(c);
            let ink = if text.alt {
                sign::Ink::Alt(c)
            } else {
                sign::Ink::of(c, style)
            };
            let picture = glyph.picture.and_then(|_| pages.picture(ink, font));
            pen.put(&glyph, style, picture, out);
        };
        match &text.line {
            Some(line) => line.chars.iter().for_each(|(c, style)| put(*c, *style)),
            None => text.text.chars().for_each(|c| put(c, Style::default())),
        }
        out.append(&mut pen.bars);
        if let Some(clip) = text.clip {
            cut_from(out, before, clip);
        }
    }

    /// Draws what is seen through everything else, into `pass`: the names over heads,
    /// once the rest of the world is drawn.
    ///
    /// # Safety
    /// As [`Self::draw`], which has run for this frame with the same `pass`.
    pub unsafe fn draw_over(&mut self, pass: &mut Pass<'_>, indices: (vk::Buffer, u64)) {
        let mut bound_indices = false;
        let draws = [
            (self.over.take(), &self.name_glyph_buf),
            (self.over_displays.take(), &self.display_glyph_buf),
        ];
        for (deferred, glyph_buf) in draws {
            let Some(mut d) = deferred else {
                continue;
            };
            let Some(slot) = glyph_buf.slots[d.slot_idx].as_ref() else {
                continue;
            };
            // SAFETY: shared quad index buffer covers 1 quad (6 indices); slot buffer holds
            // the frame's cached per-instance 48-byte glyph records, and any indirect buffer
            // points at `FrameData` commands written earlier this frame.
            unsafe {
                match d.kind {
                    DeferredTextKind::Flat => {
                        if slot.over_runs.is_empty() {
                            continue;
                        }
                        if !bound_indices {
                            pass.bind_index_buffer(indices.0, indices.1);
                            bound_indices = true;
                        }
                        pass.bind_vertex_buffer(slot.buf.raw(), 0);
                        for (i, &(tex, start, count)) in slot.over_runs.iter().enumerate() {
                            let push_bytes: &[u8] = if i == 0 {
                                d.push[4..8].copy_from_slice(&tex.to_ne_bytes());
                                &d.push
                            } else {
                                pass.push_constants_at(4, &tex.to_ne_bytes());
                                &[]
                            };
                            pass.draw_indexed_instances(
                                PipelineId::NameTagSheer.index(),
                                push_bytes,
                                6,
                                0,
                                0,
                                start,
                                count,
                            );
                            self.stats.draws += 1;
                        }
                    }
                    DeferredTextKind::IndirectSingle {
                        cmd_buf,
                        tex,
                        cmd_offset,
                        cmd_count,
                    } => {
                        if cmd_count == 0 {
                            continue;
                        }
                        if !bound_indices {
                            pass.bind_index_buffer(indices.0, indices.1);
                            bound_indices = true;
                        }
                        pass.bind_vertex_buffer(slot.buf.raw(), 0);
                        d.push[4..8].copy_from_slice(&tex.to_ne_bytes());
                        pass.draw_indexed_indirect(
                            PipelineId::NameTagSheer.index(),
                            &d.push,
                            cmd_buf,
                            cmd_offset,
                            cmd_count,
                        );
                        self.stats.draws += 1;
                    }
                    DeferredTextKind::Indirect { cmd_buf, groups } => {
                        if groups.is_empty() {
                            continue;
                        }
                        if !bound_indices {
                            pass.bind_index_buffer(indices.0, indices.1);
                            bound_indices = true;
                        }
                        pass.bind_vertex_buffer(slot.buf.raw(), 0);
                        for (i, (tex, cmd_offset, cmd_count)) in groups.into_iter().enumerate() {
                            let push_bytes: &[u8] = if i == 0 {
                                d.push[4..8].copy_from_slice(&tex.to_ne_bytes());
                                &d.push
                            } else {
                                pass.push_constants_at(4, &tex.to_ne_bytes());
                                &[]
                            };
                            pass.draw_indexed_indirect(
                                PipelineId::NameTagSheer.index(),
                                push_bytes,
                                cmd_buf,
                                cmd_offset,
                                cmd_count,
                            );
                            self.stats.draws += 1;
                        }
                    }
                }
            }
        }
    }

    /// Draws the boats' water patches into `pass`, depth only: after the world's solid
    /// things and before its translucent ones, so that no water is drawn in a boat
    /// (`FeatureRenderDispatcher.executeTranslucent` has them last, before
    /// `LevelRenderer` draws the translucent terrain).
    ///
    /// # Safety
    /// As [`Self::draw`], which has run for this frame with the same `pass`.
    pub unsafe fn draw_water_mask(&mut self, pass: &mut Pass<'_>) {
        let Some(mask) = self.water_mask.take() else {
            return;
        };
        // SAFETY: the push constants are model.vert's and point at the records
        // `draw_models` wrote into this frame's data; the buffers are the ones it bound.
        unsafe {
            pass.bind_index_buffer(mask.indices.0, mask.indices.1);
            pass.bind_vertex_buffer(mask.vertices.0, mask.vertices.1);
            let mut pushed = false;
            for (first_quad, quads, at, run) in mask.runs {
                pass.draw_indexed_instances(
                    PipelineId::ModelWaterMask.index(),
                    if pushed { &[] } else { &mask.push },
                    quads * 6,
                    0,
                    (first_quad * 4) as i32,
                    at,
                    run,
                );
                pushed = true;
                self.stats.draws += 1;
            }
        }
    }

    /// Compiles or reuses [`PersistentBlockPlan`] for all cached block-entity sections
    /// gathered this frame, returning true if the plan has parts to stream.
    fn prepare_block_plan(&mut self) -> bool {
        if self.block_plan.frame_sections.is_empty() {
            return false;
        }
        let Some(view) = self.block_plan.frame_view else {
            return false;
        };
        let camera = self.block_plan.frame_camera;
        let max_dist_sq = VIEW_DISTANCE * VIEW_DISTANCE;
        let is_vis_block = |pos: [i32; 3]| -> bool {
            let dx = f64::from(pos[0]) + 0.5 - camera[0];
            let dy = f64::from(pos[1]) + 0.5 - camera[1];
            let dz = f64::from(pos[2]) + 0.5 - camera[2];
            if dx * dx + dy * dy + dz * dz >= max_dist_sq {
                return false;
            }
            let bx = (pos[0] - view.block[0]) as f32;
            let by = (pos[1] - view.block[1]) as f32;
            let bz = (pos[2] - view.block[2]) as f32;
            view.sees(
                [bx - 1.0, by - 1.0, bz - 1.0],
                [bx + 3.0, by + 3.0, bz + 3.0],
            )
        };
        let ptrs_match = self.block_plan.valid
            && self.block_plan.split_textures == self.split_model_textures
            && self.block_plan.sections.len() == self.block_plan.frame_sections.len()
            && self
                .block_plan
                .sections
                .iter()
                .zip(self.block_plan.frame_sections.iter())
                .all(|((o, c, av), (fo, fc, fav))| o == fo && Arc::ptr_eq(c, fc) && av == fav);
        let mut vis_bits_computed = false;
        let sections_match = if ptrs_match {
            if self.block_plan.all_sections_fully_visible
                || (self.block_plan.cached_view == Some(view)
                    && self.block_plan.cached_camera == camera)
            {
                true
            } else {
                // Yaw-spin fast path: verify whether the exact bitmask of visible blocks across
                // `!all_visible` edge sections changed. When unchanged (~95% of spin frames),
                // skip rebuilding the plan and preserve `static_packed` `memcpy`.
                let bits = &mut self.block_plan.vis_bits_scratch;
                bits.clear();
                let mut word = 0u64;
                let mut bit = 0u32;
                for &(_, ref cached, all_visible) in &self.block_plan.frame_sections {
                    if all_visible {
                        continue;
                    }
                    for b in &cached.static_blocks {
                        if is_vis_block(b.pos) {
                            word |= 1u64 << bit;
                        }
                        bit += 1;
                        if bit == 64 {
                            bits.push(word);
                            word = 0;
                            bit = 0;
                        }
                    }
                    for b in &cached.banners {
                        if is_vis_block(b.pos) {
                            word |= 1u64 << bit;
                        }
                        bit += 1;
                        if bit == 64 {
                            bits.push(word);
                            word = 0;
                            bit = 0;
                        }
                    }
                }
                if bit > 0 {
                    bits.push(word);
                }
                vis_bits_computed = true;
                *bits == self.block_plan.vis_bits
            }
        } else {
            false
        };
        if sections_match {
            self.stats.drawn += self.block_plan.drawn_blocks;
            self.block_plan.active_this_frame = !self.block_plan.parts.is_empty();
            return self.block_plan.active_this_frame;
        }

        let frame_sections = std::mem::take(&mut self.block_plan.frame_sections);
        let game_time = self.block_plan.frame_game_time;
        let partial = self.block_plan.frame_partial;
        let origin_base = [
            view.offset[0] - view.block[0] as f32,
            view.offset[1] - view.block[1] as f32,
            view.offset[2] - view.block[2] as f32,
        ];
        let mut temp_instances = std::mem::take(&mut self.block_plan.temp_instances);
        temp_instances.clear();
        let mut temp_parts = std::mem::take(&mut self.block_plan.temp_parts);
        temp_parts.clear();
        let mut static_xforms = std::mem::take(&mut self.block_plan.static_xforms);
        static_xforms.clear();
        let mut banners = std::mem::take(&mut self.block_plan.banners);
        banners.clear();
        let mut vis_bits = std::mem::take(&mut self.block_plan.vis_bits_scratch);
        if !vis_bits_computed {
            vis_bits.clear();
        }
        let mut vb_word = 0u64;
        let mut vb_bit = 0u32;
        let mut vb_read_idx = 0usize;
        let mut drawn_blocks = 0u32;
        let mut all_fully_visible = true;
        self.block_plan.sections.clear();
        self.block_plan.sections.reserve(frame_sections.len());

        for &(sec_origin, ref cached, all_visible) in &frame_sections {
            all_fully_visible &= all_visible;
            self.block_plan
                .sections
                .push((sec_origin, Arc::clone(cached), all_visible));
            let mut next_vis = |pos: [i32; 3]| -> bool {
                if all_visible {
                    return true;
                }
                if vis_bits_computed {
                    let v = (vis_bits[vb_read_idx >> 6] >> (vb_read_idx & 63)) & 1 != 0;
                    vb_read_idx += 1;
                    return v;
                }
                let v = is_vis_block(pos);
                if v {
                    vb_word |= 1u64 << vb_bit;
                }
                vb_bit += 1;
                if vb_bit == 64 {
                    vis_bits.push(vb_word);
                    vb_word = 0;
                    vb_bit = 0;
                }
                v
            };
            for b in &cached.static_blocks {
                if !next_vis(b.pos) {
                    continue;
                }
                for p in &cached.static_parts[b.parts.0 as usize..b.parts.1 as usize] {
                    let xform_idx = static_xforms.len() as u32;
                    static_xforms.push(BlockPlanStaticXform {
                        pos: b.pos,
                        local: p.transform,
                    });
                    temp_instances.push(Instance {
                        batch: p.batch,
                        quads: p.quads,
                        transform: Affine::IDENTITY,
                        light: p.light,
                        colour: p.colour,
                        texture: p.texture,
                        hurt: false,
                        glint: Glint::None,
                        source: 0,
                    });
                    let part_light = if p.nearer {
                        p.light | LIGHT_NEARER
                    } else {
                        p.light
                    };
                    temp_parts.push(BlockPlanPart {
                        banner_idx: u32::MAX,
                        xform_idx,
                        light: part_light,
                        colour: p.colour,
                        texture: p.texture.index(),
                    });
                }
                drawn_blocks += 1;
            }
            for b in &cached.banners {
                if !next_vis(b.pos) {
                    continue;
                }
                for p in &cached.static_parts[b.pole_parts.0 as usize..b.pole_parts.1 as usize] {
                    let xform_idx = static_xforms.len() as u32;
                    static_xforms.push(BlockPlanStaticXform {
                        pos: b.pos,
                        local: p.transform,
                    });
                    temp_instances.push(Instance {
                        batch: p.batch,
                        quads: p.quads,
                        transform: Affine::IDENTITY,
                        light: p.light,
                        colour: p.colour,
                        texture: p.texture,
                        hurt: false,
                        glint: Glint::None,
                        source: 0,
                    });
                    temp_parts.push(BlockPlanPart {
                        banner_idx: u32::MAX,
                        xform_idx,
                        light: p.light,
                        colour: p.colour,
                        texture: p.texture.index(),
                    });
                }
                if let Some((first_quad, quads, pivot)) = self.models.direct_banner_flag(b.wall) {
                    let banner_idx = banners.len() as u32;
                    let phase_place = b.pos[0]
                        .wrapping_mul(7)
                        .wrapping_add(b.pos[1].wrapping_mul(9))
                        .wrapping_add(b.pos[2].wrapping_mul(13));
                    banners.push(BlockPlanBanner {
                        pos: b.pos,
                        phase_place,
                        outer_pivot: b.outer.translate(pivot),
                    });
                    let mut push_banner_part =
                        |layer: u8, place: u32, texture: TextureId, colour: u32| {
                            temp_instances.push(Instance {
                                batch: (layer, place, first_quad),
                                quads,
                                transform: Affine::IDENTITY,
                                light: b.light,
                                colour,
                                texture,
                                hurt: false,
                                glint: Glint::None,
                                source: 0,
                            });
                            temp_parts.push(BlockPlanPart {
                                banner_idx,
                                xform_idx: 0,
                                light: b.light,
                                colour,
                                texture: texture.index(),
                            });
                        };
                    let mut pat_place = 0u32;
                    if let Some(base) = b.base {
                        if self.banner_base_opaque {
                            push_banner_part(SOLID, 0, base, b.ground);
                        } else {
                            push_banner_part(SOLID, 0, b.cloth, WHITE);
                            push_banner_part(PATTERN, pat_place, base, b.ground);
                            pat_place += 1;
                        }
                    } else {
                        push_banner_part(SOLID, 0, b.cloth, WHITE);
                    }
                    for &(tex, col) in
                        &cached.banner_patterns[b.patterns.0 as usize..b.patterns.1 as usize]
                    {
                        push_banner_part(PATTERN, pat_place, tex, col);
                        pat_place += 1;
                    }
                } else {
                    // Fallback for custom non-direct banner models: emit directly to `self.instances`.
                    let origin = [
                        b.pos[0] as f32 + origin_base[0],
                        b.pos[1] as f32 + origin_base[1],
                        b.pos[2] as f32 + origin_base[2],
                    ];
                    let phase = place::banner_phase(b.pos, game_time, partial);
                    let flag = if b.wall {
                        Model::WallFlag
                    } else {
                        Model::StandingFlag
                    };
                    self.parts.clear();
                    self.models.draw(flag, Pose::Flag(phase), &mut self.parts);
                    for p in &mut self.parts {
                        let mut transform = b.outer.then_inner(p.transform);
                        for (row, o) in transform.0.iter_mut().zip(origin) {
                            row[3] += o;
                        }
                        p.transform = transform;
                    }
                    let mut emit_flag =
                        |layer: u8, pat_place: u32, texture: TextureId, colour: u32| {
                            for p in &self.parts {
                                let batch_place = if layer == PATTERN {
                                    pat_place * 2 + u32::from(p.over)
                                } else {
                                    u32::from(p.over)
                                };
                                self.instances.push(Instance {
                                    batch: (layer, batch_place, p.first_quad),
                                    quads: p.quads,
                                    transform: p.transform,
                                    light: b.light,
                                    colour,
                                    texture,
                                    hurt: false,
                                    glint: Glint::None,
                                    source: 0,
                                });
                            }
                        };
                    emit_flag(SOLID, 0, b.cloth, WHITE);
                    let mut pat_place = 0u32;
                    if let Some(base) = b.base {
                        emit_flag(PATTERN, pat_place, base, b.ground);
                        pat_place += 1;
                    }
                    for &(tex, col) in
                        &cached.banner_patterns[b.patterns.0 as usize..b.patterns.1 as usize]
                    {
                        emit_flag(PATTERN, pat_place, tex, col);
                        pat_place += 1;
                    }
                }
                drawn_blocks += 1;
            }
        }
        if !vis_bits_computed && vb_bit > 0 {
            vis_bits.push(vb_word);
        }
        self.block_plan.frame_sections = frame_sections;
        let used_glints = draw_order(
            &temp_instances,
            &mut self.draw_order,
            self.split_model_textures,
        );
        let total = temp_instances.len();
        let mut parts = std::mem::take(&mut self.block_plan.parts);
        parts.resize(
            total,
            BlockPlanPart {
                banner_idx: u32::MAX,
                xform_idx: 0,
                light: 0,
                colour: 0,
                texture: 0,
            },
        );
        let cursors = self.draw_order.next.as_mut_slice();
        for (n, &batch_num) in self.draw_order.of.iter().enumerate() {
            let c = &mut cursors[batch_num as usize];
            let at = *c as usize;
            *c = (at + 1) as u32;
            parts[at] = temp_parts[n];
        }
        let mut runs = std::mem::take(&mut self.block_plan.runs);
        runs.clear();
        runs.reserve(self.draw_order.runs.len());
        let mut static_count = 0u32;
        for &(batch, run_start, run_len, meta) in &self.draw_order.runs {
            let s = run_start as usize;
            let e = s + run_len as usize;
            let mut all_static = true;
            let mut all_banner = true;
            for p in &parts[s..e] {
                if p.banner_idx == u32::MAX {
                    all_banner = false;
                } else {
                    all_static = false;
                }
            }
            let static_off = if all_static {
                let off = static_count;
                static_count += run_len;
                off
            } else if all_banner {
                u32::MAX - 1
            } else {
                u32::MAX
            };
            runs.push((batch, run_start, run_len, meta, static_off));
        }
        let plan = &mut self.block_plan;
        plan.temp_instances = temp_instances;
        plan.temp_parts = temp_parts;
        plan.vis_bits_scratch = std::mem::replace(&mut plan.vis_bits, vis_bits);
        plan.static_xforms = static_xforms;
        plan.banners = banners;
        plan.banner_xforms
            .resize(plan.banners.len(), Affine::IDENTITY);
        plan.parts = parts;
        plan.packed_lightmap_rev = 0;
        plan.runs = runs;
        plan.static_packed
            .resize(static_count as usize, [0u8; PART_BYTES]);
        plan.packed_stamp = None;
        plan.static_valid = false;
        plan.used_glints = used_glints;
        plan.drawn_blocks = drawn_blocks;
        plan.split_textures = self.split_model_textures;
        plan.all_sections_fully_visible = all_fully_visible;
        plan.cached_view = Some(view);
        plan.cached_camera = camera;
        plan.valid = true;
        plan.active_this_frame = !plan.parts.is_empty();
        self.stats.drawn += drawn_blocks;
        plan.active_this_frame
    }

    /// World-pass model draw: combines persistent cross-frame player & block-entity plans
    /// with any residual dynamic instances into one contiguous `FrameData` allocation.
    ///
    /// # Safety
    /// As [`Self::draw`].
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_world_models(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        lights: u32,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
        vertices: (vk::Buffer, u64),
    ) {
        let has_block_plan = self.prepare_block_plan();
        let has_player_plan =
            self.player_plan.active_this_frame && !self.player_plan.parts.is_empty();
        if !has_player_plan && !has_block_plan {
            // SAFETY: caller's.
            unsafe {
                self.draw_models(
                    pass, frame_data, view, fog, lights, lightmap, indices, vertices,
                );
            }
            return;
        }
        let inst_used_glints = if !self.instances.is_empty() {
            order(&mut self.sorted, &mut self.instances);
            draw_order(
                &self.instances,
                &mut self.draw_order,
                self.split_model_textures,
            )
        } else {
            self.draw_order.runs.clear();
            0
        };
        let player_total = if has_player_plan {
            self.player_plan.parts.len()
        } else {
            0
        };
        let block_total = if has_block_plan {
            self.block_plan.parts.len()
        } else {
            0
        };
        let inst_total = self.instances.len();
        let grand_total = player_total + block_total + inst_total;
        if grand_total == 0 {
            return;
        }
        // Skip per-vertex fog math (`2 × sqrt` + `fog_amount`) across all model vertices when
        // every gathered part is strictly closer than both fog start distances. Computed up front
        // so fog-free player plans can take the GPU-side `PLAN_SSBO` (`ModelPlan*`) fast path.
        let model_fog = if fog.colour[3] > 0.0 {
            let fog_start = fog.environmental[0].min(fog.render_distance[0]);
            let mut max_dist = 0.0f32;
            if player_total > 0 {
                max_dist = max_dist.max(self.player_plan_max_dist);
            }
            if block_total > 0 {
                max_dist = max_dist.max(VIEW_DISTANCE as f32 + 4.0);
            }
            if max_dist < fog_start {
                for inst in &self.instances {
                    let m = &inst.transform.0;
                    let t_l1 = m[0][3].abs() + m[1][3].abs() + m[2][3].abs();
                    let s_l1 = m[0][0].abs()
                        + m[0][1].abs()
                        + m[0][2].abs()
                        + m[1][0].abs()
                        + m[1][1].abs()
                        + m[1][2].abs()
                        + m[2][0].abs()
                        + m[2][1].abs()
                        + m[2][2].abs();
                    max_dist = max_dist.max(t_l1 + s_l1 * 4.0);
                    if max_dist >= fog_start {
                        break;
                    }
                }
            }
            if max_dist < fog_start {
                &Fog::NONE
            } else {
                fog
            }
        } else {
            fog
        };
        let Some((world, matrix)) =
            write_world_with_hurt(frame_data, view, [1.0; 2], lightmap, self.hurt_colour)
        else {
            self.stats.overflowed += grand_total as u64;
            return;
        };

        let mut glints = [0u32; GLINTS.len()];
        let used_mask = (if has_player_plan {
            self.player_plan.used_glints
        } else {
            0
        }) | (if has_block_plan {
            self.block_plan.used_glints
        } else {
            0
        }) | inst_used_glints;
        if used_mask != 0 {
            let millis = self.started.elapsed().as_millis() as u64;
            let options = self.gui_glint_options;
            for (n, (of, scale, decal)) in GLINTS.into_iter().enumerate() {
                let Some(picture) = self.glint_pictures[of].filter(|_| (used_mask & (1 << n)) != 0)
                else {
                    continue;
                };
                if let Some((at, bytes)) = frame_data.alloc(GLINT.words(), 4) {
                    let mut rows = glint_rows(millis, options.speed, scale);
                    if let Some(within) = self.gui_glint_shield.filter(|_| n == SHIELD_GLINT) {
                        rows = glint_rows_within(rows, within);
                    }
                    write_glint(bytes, picture, options.strength, rows, decal);
                    glints[n] = at;
                }
            }
        }
        let lightmap_rgb = &self.lightmap_rgb;
        let mut plan_binding: Option<(vk::Buffer, u32, u32)> = None;
        if cfg!(target_endian = "little")
            && has_player_plan
            && self.player_plan.any_gpu_plan
            && !self.player_plan.limbs.is_empty()
            && !self.player_plan.raw_lights.is_empty()
        {
            let plan = &mut self.player_plan;
            if plan.raw_lights_dirty
                || plan.packed_lightmap_rev != self.lightmap_rev
                || plan.packed_lights.len() != plan.raw_lights.len()
            {
                plan.packed_lights.clear();
                plan.packed_lights.reserve(plan.raw_lights.len());
                for &raw in &plan.raw_lights {
                    plan.packed_lights.push(pack_light_rgb(raw, lightmap_rgb));
                }
                plan.raw_lights_dirty = false;
                plan.non_arm_dirty = true;
                plan.packed_lightmap_rev = self.lightmap_rev;
            }
            // (The limbs are in the frame's data already if the outline's pass drew from
            // them.)
            let shared_limbs = self.plan_limbs_at;
            let limbs_words = if shared_limbs.is_some() {
                0
            } else {
                (plan.limbs.len() * 12) as u32
            };
            let lights_words = plan.packed_lights.len() as u32;
            let total_plan_words = limbs_words + lights_words;
            let needed_plan_bytes = u64::from(total_plan_words) * 4;
            if (frame_data.capacity() - frame_data.used()).saturating_sub(RESERVED)
                >= needed_plan_bytes
                && let Some(plan_vbuf) = self.player_plan_buf.ensure(
                    &self.gpu,
                    frame_data.slot(),
                    &plan.parts,
                    plan.plan_gen,
                )
                && let Some((limbs_base, plan_dst)) = frame_data.alloc(total_plan_words, 4)
            {
                let limbs_byte_len = limbs_words as usize * 4;
                let lights_byte_len = plan.packed_lights.len() * 4;
                #[cfg(target_endian = "little")]
                // SAFETY: `Affine` is 48 contiguous little-endian bytes (`[[f32; 4]; 3]`) and
                // `u32` is 4 little-endian bytes; `plan_dst.len() == limbs_byte_len + lights_byte_len`.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        plan.limbs.as_ptr().cast::<u8>(),
                        plan_dst.as_mut_ptr(),
                        limbs_byte_len,
                    );
                    std::ptr::copy_nonoverlapping(
                        plan.packed_lights.as_ptr().cast::<u8>(),
                        plan_dst.as_mut_ptr().add(limbs_byte_len),
                        lights_byte_len,
                    );
                }
                plan_binding = Some((
                    plan_vbuf,
                    shared_limbs.unwrap_or(limbs_base),
                    limbs_base + limbs_words,
                ));
            }
        }

        let fallback_player_total = if plan_binding.is_some() {
            self.player_plan.fallback_part_count
        } else {
            player_total
        };
        let fd_part_total = fallback_player_total + block_total + inst_total;
        let room = (frame_data.capacity() - frame_data.used()).saturating_sub(RESERVED)
            / u64::from(MODEL_PART.bytes());
        let fd_count = fd_part_total.min(room as usize);
        self.stats.overflowed += (fd_part_total - fd_count) as u64;
        let fallback_player_count = fallback_player_total.min(fd_count);
        let player_count = if plan_binding.is_some() {
            player_total
        } else {
            fallback_player_count
        };
        let block_base = fallback_player_count;
        let block_count = block_total.min(fd_count - block_base);
        let inst_base = block_base + block_count;
        let inst_count = inst_total.min(fd_count - inst_base);
        let total_drawn = if plan_binding.is_some() {
            (player_total - fallback_player_total)
                + fallback_player_count
                + block_count
                + inst_count
        } else {
            player_count + block_count + inst_count
        };
        if total_drawn == 0 {
            return;
        }
        let slot_offset = frame_data.slot_offset();
        let (first, parts_byte_offset, mut records_slice): (u32, u64, &mut [[u8; PART_BYTES]]) =
            if fd_count > 0 {
                let Some((first_part, bytes)) =
                    frame_data.alloc(fd_count as u32, PART_BYTES as u32)
                else {
                    self.stats.overflowed += fd_count as u64;
                    return;
                };
                (
                    first_part * MODEL_PART.words(),
                    slot_offset + u64::from(first_part) * PART_BYTES as u64,
                    bytes.as_chunks_mut::<PART_BYTES>().0,
                )
            } else {
                (0, 0, &mut [])
            };
        let records = &mut records_slice;

        // 1. Stream any PersistentPlayerPlan runs not using GPU-side `PLAN_SSBO` into 64-byte
        //    `FrameData` records (0 parts in `crowd`/`lobby` when all runs qualify for `PLAN_SSBO`).
        if fallback_player_count > 0 {
            let plan = &mut self.player_plan;
            if plan.raw_lights_dirty
                || plan.packed_lightmap_rev != self.lightmap_rev
                || plan.packed_lights.len() != plan.raw_lights.len()
            {
                plan.packed_lights.clear();
                plan.packed_lights.reserve(plan.raw_lights.len());
                for &raw in &plan.raw_lights {
                    plan.packed_lights.push(pack_light_rgb(raw, lightmap_rgb));
                }
                plan.raw_lights_dirty = false;
                plan.non_arm_dirty = true;
                plan.packed_lightmap_rev = self.lightmap_rev;
            }
            let limbs = plan.limbs.as_slice();
            let packed_lights = plan.packed_lights.as_slice();
            let plan_parts = plan.parts.as_slice();
            let full_fallback = plan_binding.is_none();
            let use_static = if !full_fallback {
                false
            } else if plan.non_arm_dirty {
                // Walking players or camera motion changed non-arm limbs/lights this frame:
                // stream directly into WC `FrameData` in one pass instead of double-writing
                // through `static_packed`.
                plan.non_arm_dirty = false;
                plan.clean_streak = 0;
                plan.static_valid = false;
                false
            } else if plan.static_valid {
                true
            } else if !plan.static_packed.is_empty() && plan.clean_streak >= 1 {
                for &(_, run_start, run_len, _, static_off, run_nearer) in &plan.runs {
                    if static_off == u32::MAX {
                        continue;
                    }
                    let s = run_start as usize;
                    let e = s + run_len as usize;
                    let dst = &mut plan.static_packed
                        [static_off as usize..static_off as usize + run_len as usize];
                    let nearer_bit = run_nearer & 0x1000_0000;
                    if (run_nearer & 3) == 0 {
                        for (p, record) in plan_parts[s..e].iter().zip(dst.iter_mut()) {
                            let t = &limbs[p.limb_idx as usize].0;
                            let light = packed_lights[p.player_idx as usize] | nearer_bit;
                            write_part_raw(record, t, light, p.colour, p.texture, 0);
                        }
                    } else if (run_nearer & 1) == 0 {
                        for (p, record) in plan_parts[s..e].iter().zip(dst.iter_mut()) {
                            let t = &limbs[p.limb_idx as usize].0;
                            let light = packed_lights[p.player_idx as usize] | nearer_bit;
                            write_part_raw(
                                record,
                                t,
                                light,
                                p.colour,
                                p.texture,
                                u32::from(p.flags & 1),
                            );
                        }
                    } else {
                        for (p, record) in plan_parts[s..e].iter().zip(dst.iter_mut()) {
                            let t = &limbs[p.limb_idx as usize].0;
                            let light = packed_lights[p.player_idx as usize]
                                | (u32::from(p.flags & 2) << 27);
                            write_part_raw(
                                record,
                                t,
                                light,
                                p.colour,
                                p.texture,
                                u32::from(p.flags & 1),
                            );
                        }
                    }
                }
                plan.static_valid = true;
                true
            } else {
                plan.clean_streak = plan.clean_streak.saturating_add(1);
                false
            };
            let mut dst_cursor = 0usize;
            for &(batch, run_start, run_len, _meta, static_off, run_nearer) in &plan.runs {
                if !full_fallback && (run_nearer & 4) != 0 {
                    continue;
                }
                if dst_cursor >= fallback_player_count {
                    break;
                }
                let start = run_start as usize;
                let take = (run_len as usize).min(fallback_player_count - dst_cursor);
                let end = start + take;
                let dst_slice = &mut records[dst_cursor..dst_cursor + take];
                dst_cursor += take;
                if use_static && static_off != u32::MAX {
                    let so = static_off as usize;
                    dst_slice.copy_from_slice(&plan.static_packed[so..so + take]);
                    continue;
                }
                let glint_bucket = ((batch.0 >> 24) & 0xFF) as usize;
                let overlay_hi = if glint_bucket != 0 {
                    glints[glint_bucket - 1]
                } else {
                    0
                };
                let overlay_base = overlay_hi << 8;
                let nearer_bit = run_nearer & 0x1000_0000;
                if (run_nearer & 3) == 0 {
                    for (p, record) in plan_parts[start..end].iter().zip(dst_slice.iter_mut()) {
                        let t = &limbs[p.limb_idx as usize].0;
                        let light = packed_lights[p.player_idx as usize] | nearer_bit;
                        write_part_raw(record, t, light, p.colour, p.texture, overlay_base);
                    }
                } else if (run_nearer & 1) == 0 {
                    for (p, record) in plan_parts[start..end].iter().zip(dst_slice.iter_mut()) {
                        let t = &limbs[p.limb_idx as usize].0;
                        let light = packed_lights[p.player_idx as usize] | nearer_bit;
                        write_part_raw(
                            record,
                            t,
                            light,
                            p.colour,
                            p.texture,
                            u32::from(p.flags & 1) | overlay_base,
                        );
                    }
                } else {
                    for (p, record) in plan_parts[start..end].iter().zip(dst_slice.iter_mut()) {
                        let t = &limbs[p.limb_idx as usize].0;
                        let light =
                            packed_lights[p.player_idx as usize] | (u32::from(p.flags & 2) << 27);
                        write_part_raw(
                            record,
                            t,
                            light,
                            p.colour,
                            p.texture,
                            u32::from(p.flags & 1) | overlay_base,
                        );
                    }
                }
            }
        }

        // 2. Stream PersistentBlockPlan: direct `memcpy` for pre-packed static runs +
        //    live transform stream for waving banners (100-entry phase LUT + pre-packed lights).
        if block_count > 0 {
            let plan = &mut self.block_plan;
            if plan.packed_lightmap_rev != self.lightmap_rev
                || plan.packed_lights.len() != plan.parts.len()
            {
                plan.packed_lights.clear();
                plan.packed_lights.reserve(plan.parts.len());
                let mut last_raw = u32::MAX;
                let mut last_packed = 0u32;
                for p in &plan.parts {
                    let pl = if p.light == last_raw {
                        last_packed
                    } else {
                        let packed = pack_light_rgb(p.light, lightmap_rgb);
                        last_raw = p.light;
                        last_packed = packed;
                        packed
                    };
                    plan.packed_lights.push(pl);
                }
                plan.packed_lightmap_rev = self.lightmap_rev;
            }
            let origin_base = [
                view.offset[0] - view.block[0] as f32,
                view.offset[1] - view.block[1] as f32,
                view.offset[2] - view.block[2] as f32,
            ];
            let pack_stamp = (view.block, view.offset.map(f32::to_bits), self.lightmap_rev);
            let packed_lights = plan.packed_lights.as_slice();
            let use_static = if plan.packed_stamp != Some(pack_stamp) {
                // Camera or lightmap changed this frame: stream directly to WC `FrameData`
                // without double-writing through `static_packed`.
                plan.packed_stamp = Some(pack_stamp);
                plan.static_valid = false;
                false
            } else if plan.static_valid {
                true
            } else if !plan.static_packed.is_empty() {
                for &(_, run_start, run_len, _, static_off) in &plan.runs {
                    if static_off >= u32::MAX - 1 {
                        continue;
                    }
                    let s = run_start as usize;
                    let e = s + run_len as usize;
                    let dst = &mut plan.static_packed
                        [static_off as usize..static_off as usize + run_len as usize];
                    for ((p, &packed_light), rec) in plan.parts[s..e]
                        .iter()
                        .zip(&packed_lights[s..e])
                        .zip(dst.iter_mut())
                    {
                        let sx = &plan.static_xforms[p.xform_idx as usize];
                        let mut t = sx.local.0;
                        t[0][3] += sx.pos[0] as f32 + origin_base[0];
                        t[1][3] += sx.pos[1] as f32 + origin_base[1];
                        t[2][3] += sx.pos[2] as f32 + origin_base[2];
                        write_part_raw(rec, &t, packed_light, p.colour, p.texture, 0);
                    }
                }
                plan.static_valid = true;
                true
            } else {
                false
            };
            if !plan.banners.is_empty() {
                let game_time = plan.frame_game_time;
                let partial = plan.frame_partial;
                let mut wave_sc: [Option<(f32, f32)>; 100] = [None; 100];
                for (b, out_xf) in plan.banners.iter().zip(plan.banner_xforms.iter_mut()) {
                    let ticks = i64::from(b.phase_place)
                        .wrapping_add(game_time)
                        .rem_euclid(100) as usize;
                    let (s, c) = match wave_sc[ticks] {
                        Some(sc) => sc,
                        None => {
                            let phase = (ticks as f32 + partial) / 100.0;
                            let wave = ruthenium_javamath::mth::cos(f64::from(
                                std::f32::consts::TAU * phase,
                            ));
                            let angle = (-0.0125 + 0.01 * wave) * std::f32::consts::PI;
                            let sc = angle.sin_cos();
                            wave_sc[ticks] = Some(sc);
                            sc
                        }
                    };
                    let mut xf = b.outer_pivot.rotate_x_sc(s, c);
                    xf.0[0][3] += b.pos[0] as f32 + origin_base[0];
                    xf.0[1][3] += b.pos[1] as f32 + origin_base[1];
                    xf.0[2][3] += b.pos[2] as f32 + origin_base[2];
                    *out_xf = xf;
                }
            }
            let block_records = &mut records[block_base..block_base + block_count];
            let banner_xforms = plan.banner_xforms.as_slice();
            for &(_, run_start, run_len, _, static_off) in &plan.runs {
                let s = run_start as usize;
                if s >= block_count {
                    break;
                }
                let e = (s + run_len as usize).min(block_count);
                let take = e - s;
                if static_off < u32::MAX - 1 {
                    if use_static {
                        let so = static_off as usize;
                        block_records[s..e].copy_from_slice(&plan.static_packed[so..so + take]);
                    } else {
                        for ((p, &packed_light), rec) in plan.parts[s..e]
                            .iter()
                            .zip(&packed_lights[s..e])
                            .zip(&mut block_records[s..e])
                        {
                            let sx = &plan.static_xforms[p.xform_idx as usize];
                            let mut t = sx.local.0;
                            t[0][3] += sx.pos[0] as f32 + origin_base[0];
                            t[1][3] += sx.pos[1] as f32 + origin_base[1];
                            t[2][3] += sx.pos[2] as f32 + origin_base[2];
                            write_part_raw(rec, &t, packed_light, p.colour, p.texture, 0);
                        }
                    }
                } else if static_off == u32::MAX - 1 {
                    for ((p, &packed_light), rec) in plan.parts[s..e]
                        .iter()
                        .zip(&packed_lights[s..e])
                        .zip(&mut block_records[s..e])
                    {
                        let t = &banner_xforms[p.banner_idx as usize].0;
                        write_part_raw(rec, t, packed_light, p.colour, p.texture, 0);
                    }
                } else {
                    for ((p, &packed_light), rec) in plan.parts[s..e]
                        .iter()
                        .zip(&packed_lights[s..e])
                        .zip(&mut block_records[s..e])
                    {
                        if p.banner_idx != u32::MAX {
                            let t = &banner_xforms[p.banner_idx as usize].0;
                            write_part_raw(rec, t, packed_light, p.colour, p.texture, 0);
                        } else {
                            let sx = &plan.static_xforms[p.xform_idx as usize];
                            let mut m = sx.local.0;
                            m[0][3] += sx.pos[0] as f32 + origin_base[0];
                            m[1][3] += sx.pos[1] as f32 + origin_base[1];
                            m[2][3] += sx.pos[2] as f32 + origin_base[2];
                            write_part_raw(rec, &m, packed_light, p.colour, p.texture, 0);
                        }
                    }
                }
            }
        }

        // 3. Stream residual dynamic `self.instances` (held items, mobs, player skulls, etc.).
        if inst_count > 0 {
            self.draw_order
                .scatter(self.instances.len(), &mut self.drawn);
            let instances = self.instances.as_slice();
            let drawn = &self.drawn[..inst_count];
            let inst_records = &mut records[inst_base..inst_base + inst_count];
            let mut last_raw_light = u32::MAX;
            let mut last_packed_light = 0u32;
            for &(batch, run_start, run_len, meta) in &self.draw_order.runs {
                let start = run_start as usize;
                if start >= inst_count {
                    break;
                }
                let end = (start + run_len as usize).min(inst_count);
                let glint_bucket = ((batch.0 >> 24) & 0xFF) as usize;
                let has_scroll = (meta.special_bits & Glint::SCROLL_TAG) != 0;
                if !has_scroll && (glint_bucket != 0 || meta.glint_mask == 0) {
                    let overlay_hi = if glint_bucket != 0 {
                        glints[glint_bucket - 1]
                    } else {
                        0
                    };
                    for (k, record) in inst_records[start..end].iter_mut().enumerate() {
                        let part = drawn[start + k] as usize;
                        let inst = &instances[part];
                        let raw_light = inst.light;
                        let packed_light = if raw_light == last_raw_light {
                            last_packed_light
                        } else {
                            let p = pack_light_rgb(raw_light, lightmap_rgb);
                            last_raw_light = raw_light;
                            last_packed_light = p;
                            p
                        };
                        write_part_prepacked(record, inst, packed_light, overlay_hi);
                    }
                } else {
                    for (k, record) in inst_records[start..end].iter_mut().enumerate() {
                        let part = drawn[start + k] as usize;
                        let inst = &instances[part];
                        let (raw_light, overlay_hi) = if let Some(bits) = inst.glint.scroll_bits() {
                            (inst.light | LIGHT_UV_SCROLL, bits)
                        } else {
                            (inst.light, inst.glint.record().map_or(0, |n| glints[n]))
                        };
                        let packed_light = if raw_light == last_raw_light {
                            last_packed_light
                        } else {
                            let p = pack_light_rgb(raw_light, lightmap_rgb);
                            last_raw_light = raw_light;
                            last_packed_light = p;
                            p
                        };
                        write_part_prepacked(record, inst, packed_light, overlay_hi);
                    }
                }
            }
        }

        // 4. Build merged `batch_runs` from active sources and submit via shared draw path.
        let mut batch_runs = std::mem::take(&mut self.batch_runs);
        batch_runs.clear();
        let mut wm_runs: Vec<(u32, u32, u32, u32)> = Vec::new();
        let glint_pictures = self.glint_pictures;
        let resolve_glint = |meta: BatchMeta| -> (Option<u32>, bool) {
            if meta.glint_mask == 0 {
                return (None, false);
            }
            let mut gt = None;
            let mut mixed = false;
            let mut mask = meta.glint_mask;
            while mask != 0 {
                let n = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if glints[n] != 0
                    && let Some(tex) = glint_pictures[GLINTS[n].0].map(TextureId::index)
                {
                    match gt {
                        None => gt = Some(tex),
                        Some(prev) if prev != tex => mixed = true,
                        _ => {}
                    }
                }
            }
            (gt, mixed)
        };
        let has_gpu_plan = plan_binding.is_some();
        if player_count > 0 {
            let mut fallback_cursor = 0usize;
            for &(batch, run_start, run_len, meta, _, run_nearer) in &self.player_plan.runs {
                let run_is_plan = has_gpu_plan && (run_nearer & 4) != 0;
                let (start, take) = if run_is_plan {
                    let s = run_start as usize;
                    if s >= player_count {
                        break;
                    }
                    (s, (run_len as usize).min(player_count - s))
                } else {
                    if fallback_cursor >= fallback_player_count {
                        continue;
                    }
                    let t = (run_len as usize).min(fallback_player_count - fallback_cursor);
                    let s = fallback_cursor;
                    fallback_cursor += t;
                    (s, t)
                };
                let (glint_tex, mixed_glint) = resolve_glint(meta);
                let glint_bucket = ((batch.0 >> 24) & 0xFF) as usize;
                let glint_record = if glint_bucket != 0 {
                    glints[glint_bucket - 1]
                } else {
                    0
                };
                batch_runs.push(BatchRun {
                    start,
                    count: take,
                    layer: batch_layer(batch),
                    place: batch_place(batch),
                    source: batch_source(batch),
                    first_quad: batch_first_quad(batch),
                    quads: meta.quads,
                    first_tex: meta.first_tex,
                    same_tex: meta.tex_diff == 0,
                    has_special: meta.special_bits != 0,
                    glint_tex,
                    mixed_glint,
                    is_plan: run_is_plan,
                    glint_record,
                });
            }
        }
        if block_count > 0 {
            for &(batch, run_start, run_len, meta, _) in &self.block_plan.runs {
                let start = run_start as usize;
                if start >= block_count {
                    break;
                }
                let take = (run_len as usize).min(block_count - start);
                let (glint_tex, mixed_glint) = resolve_glint(meta);
                batch_runs.push(BatchRun {
                    start: block_base + start,
                    count: take,
                    layer: batch_layer(batch),
                    place: batch_place(batch),
                    source: batch_source(batch),
                    first_quad: batch_first_quad(batch),
                    quads: meta.quads,
                    first_tex: meta.first_tex,
                    same_tex: meta.tex_diff == 0,
                    has_special: meta.special_bits != 0,
                    glint_tex,
                    mixed_glint,
                    is_plan: false,
                    glint_record: 0,
                });
            }
        }
        if inst_count > 0 {
            for &(batch, run_start, run_len, meta) in &self.draw_order.runs {
                let start = run_start as usize;
                if start >= inst_count {
                    break;
                }
                let take = (run_len as usize).min(inst_count - start);
                let layer = batch_layer(batch);
                let global_start = inst_base + start;
                if layer >= WATER_MASK {
                    let first_quad = batch_first_quad(batch);
                    let n = global_start as u32;
                    let t = take as u32;
                    match wm_runs.last_mut() {
                        Some(r) if r.0 == first_quad && r.2 + r.3 == n => r.3 += t,
                        _ => wm_runs.push((first_quad, meta.quads, n, t)),
                    }
                    continue;
                }
                let (glint_tex, mixed_glint) = resolve_glint(meta);
                batch_runs.push(BatchRun {
                    start: global_start,
                    count: take,
                    layer,
                    place: batch_place(batch),
                    source: batch_source(batch),
                    first_quad: batch_first_quad(batch),
                    quads: meta.quads,
                    first_tex: meta.first_tex,
                    same_tex: meta.tex_diff == 0,
                    has_special: meta.special_bits != 0,
                    glint_tex,
                    mixed_glint,
                    is_plan: false,
                    glint_record: 0,
                });
            }
        }
        coalesce_batch_runs(
            &mut batch_runs,
            self.split_model_textures,
            !self.fixed_table,
        );
        // SAFETY: caller's invariants; `fd_count` records written at `parts_byte_offset`,
        // and any `plan_binding` points at resident `CachedPlanBuf` + `FrameData` limbs/lights.
        unsafe {
            self.submit_batch_runs(
                pass,
                frame_data,
                view,
                model_fog,
                lights,
                lightmap,
                indices,
                vertices,
                [world, matrix, first, lights],
                parts_byte_offset,
                total_drawn,
                &batch_runs,
                wm_runs,
                plan_binding,
            );
        }
        self.batch_runs = batch_runs;
    }

    /// # Safety
    /// As [`Self::draw`].
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_models(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        lights: u32,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
        vertices: (vk::Buffer, u64),
    ) {
        if self.instances.is_empty() {
            // Shadows may come without any part (a text display's): they are drawn alone.
            if !self.shadows.is_empty()
                && let Some((world, matrix)) = write_world(frame_data, view, [1.0; 2], lightmap)
                && let Some((push, pieces)) =
                    self.write_shadows(frame_data, [world, matrix], fog, &view.view_projection)
            {
                // SAFETY: shared quad index buffer covers 1 quad (6 indices); push constants
                // match shadow.vert and point at the shadows' records written just above.
                unsafe {
                    pass.bind_index_buffer(indices.0, indices.1);
                    pass.draw_indexed_instances(
                        PipelineId::Shadow.index(),
                        &push,
                        6,
                        0,
                        0,
                        0,
                        pieces,
                    );
                }
                self.stats.draws += 1;
            }
            return;
        }
        // From back to front, each one's second layer over its first.
        order(&mut self.sorted, &mut self.instances);
        // The order they are drawn in: by layer, place, vertices and first quad, those
        // alike as they were gathered (the patterns of a banner stay in their order).
        // Their keys are sorted, not the parts themselves, which are several times a key.
        let used_glints = draw_order(
            &self.instances,
            &mut self.draw_order,
            self.split_model_textures,
        );
        // SAFETY: the caller's.
        unsafe {
            self.draw_models_in(
                pass,
                frame_data,
                view,
                fog,
                lights,
                lightmap,
                indices,
                vertices,
                used_glints,
            );
        }
    }

    /// [`Self::draw_models`] with the parts' order already grouped in `self.draw_order`.
    ///
    /// # Safety
    /// As [`Self::draw`].
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_models_in(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        lights: u32,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
        vertices: (vk::Buffer, u64),
        used_glints: u8,
    ) {
        let Some((world, matrix)) =
            write_world_with_hurt(frame_data, view, [1.0; 2], lightmap, self.hurt_colour)
        else {
            self.stats.overflowed += self.instances.len() as u64;
            return;
        };
        let room = (frame_data.capacity() - frame_data.used()).saturating_sub(RESERVED)
            / u64::from(MODEL_PART.bytes());
        let count = self.instances.len().min(room as usize);
        self.stats.overflowed += (self.instances.len() - count) as u64;
        if count == 0 {
            return;
        }
        // The glints' records first: the parts they lie over name them. In the common case
        // where all instances fit, reuse `used_glints` accumulated during `draw_order`.
        let mut glints = [0u32; GLINTS.len()];
        let used_mask = if count == self.instances.len() {
            used_glints
        } else {
            let mut m = 0u8;
            for &(_, run_start, _, meta) in &self.draw_order.runs {
                if (run_start as usize) >= count {
                    break;
                }
                m |= meta.glint_mask;
            }
            m
        };
        if used_mask != 0 {
            let millis = self.started.elapsed().as_millis() as u64;
            let options = self.gui_glint_options;
            for (n, (of, scale, decal)) in GLINTS.into_iter().enumerate() {
                let Some(picture) = self.glint_pictures[of].filter(|_| (used_mask & (1 << n)) != 0)
                else {
                    continue;
                };
                if let Some((at, bytes)) = frame_data.alloc(GLINT.words(), 4) {
                    let mut rows = glint_rows(millis, options.speed, scale);
                    if let Some(within) = self.gui_glint_shield.filter(|_| n == SHIELD_GLINT) {
                        rows = glint_rows_within(rows, within);
                    }
                    write_glint(bytes, picture, options.strength, rows, decal);
                    glints[n] = at;
                }
            }
        }
        let slot_offset = frame_data.slot_offset();
        // Allocate 64-byte aligned MODEL_PART records so binding 1 (`MODEL_INSTANCED_VERTEX`)
        // can bind `frame_data.buffer()` directly at a 64-byte aligned offset while general
        // `model.vert` SSBO shaders still index `first = first_part * MODEL_PART.words()`.
        let Some((first_part, bytes)) = frame_data.alloc(count as u32, PART_BYTES as u32) else {
            self.stats.overflowed += count as u64;
            return;
        };
        let first = first_part * MODEL_PART.words();
        let parts_byte_offset = slot_offset + u64::from(first_part) * PART_BYTES as u64;
        // Scatter instance indices into `self.drawn` without zero-filling, then stream
        // `MODEL_PART` records directly into WC/BAR `FrameData` in sequential output order
        // (zero intermediate 543 KB copy!) with software prefetching on `self.instances`.
        self.draw_order
            .scatter(self.instances.len(), &mut self.drawn);
        let records = bytes.as_chunks_mut::<PART_BYTES>().0;
        let lightmap_rgb = &self.lightmap_rgb;
        let instances = self.instances.as_slice();
        let drawn = &self.drawn[..count];
        #[cfg(target_arch = "x86_64")]
        const PREFETCH_AHEAD: usize = 8;
        let mut last_raw_light = u32::MAX;
        let mut last_packed_light = 0u32;
        for &(batch, run_start, run_len, meta) in &self.draw_order.runs {
            let start = run_start as usize;
            if start >= count {
                break;
            }
            let end = (start + run_len as usize).min(count);
            let glint_bucket = ((batch.0 >> 24) & 0xFF) as usize;
            let has_scroll = (meta.special_bits & Glint::SCROLL_TAG) != 0;
            if !has_scroll && (glint_bucket != 0 || meta.glint_mask == 0) {
                let overlay_hi = if glint_bucket != 0 {
                    glints[glint_bucket - 1]
                } else {
                    0
                };
                for (k, record) in records[start..end].iter_mut().enumerate() {
                    let idx = start + k;
                    #[cfg(target_arch = "x86_64")]
                    if idx + PREFETCH_AHEAD < count {
                        let next_idx = drawn[idx + PREFETCH_AHEAD] as usize;
                        // SAFETY: a prefetch is a hint and reads nothing, whatever the address (the
                        // pointers are made without the promise that they lie in the list).
                        unsafe {
                            let ptr = instances.as_ptr().wrapping_add(next_idx).cast::<i8>();
                            std::arch::x86_64::_mm_prefetch(ptr, std::arch::x86_64::_MM_HINT_T0);
                            std::arch::x86_64::_mm_prefetch(
                                ptr.wrapping_add(64),
                                std::arch::x86_64::_MM_HINT_T0,
                            );
                        }
                    }
                    let part = drawn[idx] as usize;
                    let inst = &instances[part];
                    let raw_light = inst.light;
                    let packed_light = if raw_light == last_raw_light {
                        last_packed_light
                    } else {
                        let p = pack_light_rgb(raw_light, lightmap_rgb);
                        last_raw_light = raw_light;
                        last_packed_light = p;
                        p
                    };
                    write_part_prepacked(record, inst, packed_light, overlay_hi);
                }
            } else {
                for (k, record) in records[start..end].iter_mut().enumerate() {
                    let idx = start + k;
                    #[cfg(target_arch = "x86_64")]
                    if idx + PREFETCH_AHEAD < count {
                        let next_idx = drawn[idx + PREFETCH_AHEAD] as usize;
                        // SAFETY: a prefetch is a hint and reads nothing, whatever the address (the
                        // pointers are made without the promise that they lie in the list).
                        unsafe {
                            let ptr = instances.as_ptr().wrapping_add(next_idx).cast::<i8>();
                            std::arch::x86_64::_mm_prefetch(ptr, std::arch::x86_64::_MM_HINT_T0);
                            std::arch::x86_64::_mm_prefetch(
                                ptr.wrapping_add(64),
                                std::arch::x86_64::_MM_HINT_T0,
                            );
                        }
                    }
                    let part = drawn[idx] as usize;
                    let inst = &instances[part];
                    let (raw_light, overlay_hi) = if let Some(bits) = inst.glint.scroll_bits() {
                        (inst.light | LIGHT_UV_SCROLL, bits)
                    } else {
                        (inst.light, inst.glint.record().map_or(0, |n| glints[n]))
                    };
                    let packed_light = if raw_light == last_raw_light {
                        last_packed_light
                    } else {
                        let p = pack_light_rgb(raw_light, lightmap_rgb);
                        last_raw_light = raw_light;
                        last_packed_light = p;
                        p
                    };
                    write_part_prepacked(record, inst, packed_light, overlay_hi);
                }
            }
        }
        let mut batch_runs = std::mem::take(&mut self.batch_runs);
        batch_runs.clear();
        let mut wm_runs: Vec<(u32, u32, u32, u32)> = Vec::new();
        for &(batch, run_start, run_len, meta) in &self.draw_order.runs {
            let start = run_start as usize;
            if start >= count {
                break;
            }
            let take = (run_len as usize).min(count - start);
            let layer = batch_layer(batch);
            if layer >= WATER_MASK {
                let first_quad = batch_first_quad(batch);
                let n = start as u32;
                let t = take as u32;
                match wm_runs.last_mut() {
                    Some(r) if r.0 == first_quad && r.2 + r.3 == n => r.3 += t,
                    _ => wm_runs.push((first_quad, meta.quads, n, t)),
                }
                continue;
            }
            let (glint_tex, mixed_glint) = if meta.glint_mask != 0 {
                let mut gt = None;
                let mut mixed = false;
                let mut mask = meta.glint_mask;
                while mask != 0 {
                    let n = mask.trailing_zeros() as usize;
                    mask &= mask - 1;
                    if glints[n] != 0
                        && let Some(tex) = self.glint_pictures[GLINTS[n].0].map(TextureId::index)
                    {
                        match gt {
                            None => gt = Some(tex),
                            Some(prev) if prev != tex => mixed = true,
                            _ => {}
                        }
                    }
                }
                (gt, mixed)
            } else {
                (None, false)
            };
            batch_runs.push(BatchRun {
                start,
                count: take,
                layer,
                place: batch_place(batch),
                source: batch_source(batch),
                first_quad: batch_first_quad(batch),
                quads: meta.quads,
                first_tex: meta.first_tex,
                same_tex: meta.tex_diff == 0,
                has_special: meta.special_bits != 0,
                glint_tex,
                mixed_glint,
                is_plan: false,
                glint_record: 0,
            });
        }
        coalesce_batch_runs(
            &mut batch_runs,
            self.split_model_textures,
            !self.fixed_table,
        );
        // Skip per-vertex fog math (`2 × sqrt` + `fog_amount`) across all model vertices when
        // every gathered part is strictly closer than both fog start distances.
        let model_fog = if fog.colour[3] > 0.0 {
            let fog_start = fog.environmental[0].min(fog.render_distance[0]);
            let mut max_dist = 0.0f32;
            // (All of them, also where only `count` have room: which those are is by their
            // order in the draws, not here.)
            for inst in &self.instances {
                let m = &inst.transform.0;
                let t_l1 = m[0][3].abs() + m[1][3].abs() + m[2][3].abs();
                let s_l1 = m[0][0].abs()
                    + m[0][1].abs()
                    + m[0][2].abs()
                    + m[1][0].abs()
                    + m[1][1].abs()
                    + m[1][2].abs()
                    + m[2][0].abs()
                    + m[2][1].abs()
                    + m[2][2].abs();
                max_dist = max_dist.max(t_l1 + s_l1 * 4.0);
                if max_dist >= fog_start {
                    break;
                }
            }
            if max_dist < fog_start {
                &Fog::NONE
            } else {
                fog
            }
        } else {
            fog
        };
        // SAFETY: caller's invariants; `count` records written at `parts_byte_offset`.
        unsafe {
            self.submit_batch_runs(
                pass,
                frame_data,
                view,
                model_fog,
                lights,
                lightmap,
                indices,
                vertices,
                [world, matrix, first, lights],
                parts_byte_offset,
                count,
                &batch_runs,
                wm_runs,
                None,
            );
        }
        self.batch_runs = batch_runs;
    }

    /// Shared MDI / instanced submission path for `draw_models_in` and `draw_world_models`.
    ///
    /// # Safety
    /// As [`Self::draw`].
    #[allow(clippy::too_many_arguments)]
    unsafe fn submit_batch_runs(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        lights: u32,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
        vertices: (vk::Buffer, u64),
        general_words: [u32; 4],
        parts_byte_offset: u64,
        count: usize,
        batch_runs: &[BatchRun],
        wm_runs: Vec<(u32, u32, u32, u32)>,
        plan_binding: Option<(vk::Buffer, u32, u32)>,
    ) {
        let [world, matrix, first, _] = general_words;
        let fog_free = fog.colour[3] <= 0.0;
        let push = model_push(general_words, fog, &view.view_projection);
        const PLAN_PUSH_BYTES: usize = MODEL_PUSH_BYTES + 8;
        let mut plan_push = [0u8; PLAN_PUSH_BYTES];
        if let Some((_, limbs_base, lights_base)) = plan_binding {
            plan_push[0..MODEL_PUSH_BYTES].copy_from_slice(&push);
            plan_push[MODEL_PUSH_BYTES..MODEL_PUSH_BYTES + 4]
                .copy_from_slice(&limbs_base.to_ne_bytes());
            plan_push[MODEL_PUSH_BYTES + 4..PLAN_PUSH_BYTES]
                .copy_from_slice(&lights_base.to_ne_bytes());
        }
        self.stats.parts = count as u32;
        // Shadows lie under what is seen through: they are drawn before the skins.
        let shadows = self.write_shadows(frame_data, [world, matrix], fog, &view.view_projection);
        let before_skins = batch_runs.partition_point(|r| r.layer < SKIN);
        let mut shadows_at = shadows.map(|s| (before_skins, s));
        // The water patches come last, and wait for their own time.
        self.water_mask = (!wm_runs.is_empty()).then_some(WaterMask {
            push,
            indices,
            vertices,
            runs: wm_runs,
        });
        let mut last_push: Option<(bool, [u32; 4])> = None;
        let mut fast_push = push;
        let lights_lm = (lights & 0xFFFF) | ((lightmap.index() & 0xFFFF) << 16);
        let armour = batch_runs.partition_point(|r| r.layer < ARMOUR)
            ..batch_runs.partition_point(|r| r.layer <= ARMOUR);
        let armour_backs = if self.cull_model_backs {
            armour.start..armour.start
        } else {
            armour.clone()
        };
        let portals = batch_runs.partition_point(|r| r.layer < PORTAL)
            ..batch_runs.partition_point(|r| r.layer <= PORTAL);
        let stretches = [
            (0..armour.start, None),
            (armour.clone(), Some(PipelineId::ModelCutout)),
            (armour_backs, Some(PipelineId::ModelCutoutBacks)),
            (portals.clone(), None),
            (armour.end..portals.start, None),
            (portals.end..batch_runs.len(), None),
        ];
        debug_assert_eq!(vertices.1 % VERTEX_BYTES as u64, 0);
        let model_base_vertex = (vertices.1 / VERTEX_BYTES as u64) as i32;
        let fd_inst_buf = (frame_data.buffer(), parts_byte_offset);
        let plan_inst_buf = plan_binding.map(|(buf, _, _)| (buf, 0u64));
        let mut bound_inst: Option<(vk::Buffer, u64)> = None;
        let indirect = self.indirect;
        let mut cmds = std::mem::take(&mut self.indirect_cmds);
        cmds.clear();
        #[derive(Clone, Copy, PartialEq, Eq)]
        struct IndirectGroup {
            pipeline: PipelineId,
            words: [u32; 4],
            vbuf: vk::Buffer,
            is_plan: bool,
        }
        let mut active_group: Option<IndirectGroup> = None;
        let flush = |pass: &mut Pass<'_>,
                     frame_data: &mut FrameData,
                     group: &mut Option<IndirectGroup>,
                     cmds: &mut Vec<[u32; 5]>,
                     last_push: &mut Option<(bool, [u32; 4])>,
                     bound_inst: &mut Option<(vk::Buffer, u64)>,
                     fast_push: &mut [u8; MODEL_PUSH_BYTES],
                     plan_push: &mut [u8; PLAN_PUSH_BYTES],
                     draws: &mut u32| {
            let Some(g) = group.take() else {
                return;
            };
            if cmds.is_empty() {
                return;
            }
            let target_inst = if g.is_plan {
                plan_inst_buf.expect("plan_binding present for is_plan group")
            } else {
                fd_inst_buf
            };
            // SAFETY: caller's invariants; vertex & instance buffers hold all queued draws.
            unsafe {
                if *bound_inst != Some(target_inst) {
                    pass.bind_instance_buffer(target_inst.0, target_inst.1);
                    *bound_inst = Some(target_inst);
                }
                pass.bind_vertex_buffer(g.vbuf, 0);
                let push_key = (g.is_plan, g.words);
                let push_bytes: &[u8] = match *last_push {
                    Some(prev) if prev == push_key => &[],
                    _ => {
                        *last_push = Some(push_key);
                        if g.is_plan {
                            for (i, w) in g.words.into_iter().enumerate() {
                                plan_push[i * 4..i * 4 + 4].copy_from_slice(&w.to_ne_bytes());
                            }
                            &*plan_push
                        } else if g.words == general_words {
                            &push
                        } else {
                            for (i, w) in g.words.into_iter().enumerate() {
                                fast_push[i * 4..i * 4 + 4].copy_from_slice(&w.to_ne_bytes());
                            }
                            &*fast_push
                        }
                    }
                };
                // (A pipeline that draws one instance per draw, on the fixed texture
                // table, takes its draws one by one: the pass splits them.)
                if indirect
                    && cmds.len() >= 2
                    && !pass.one_instance_per_draw(g.pipeline.index())
                    && let Some((cmd_offset, dst)) =
                        frame_data.alloc_draw_commands(cmds.len() as u32)
                {
                    for (slot, cmd) in dst.as_chunks_mut::<20>().0.iter_mut().zip(cmds.iter()) {
                        for (w_dst, &w) in slot.as_chunks_mut::<4>().0.iter_mut().zip(cmd) {
                            *w_dst = w.to_ne_bytes();
                        }
                    }
                    pass.draw_indexed_indirect(
                        g.pipeline.index(),
                        push_bytes,
                        frame_data.buffer(),
                        cmd_offset,
                        cmds.len() as u32,
                    );
                    *draws += 1;
                } else {
                    for (i, cmd) in cmds.iter().enumerate() {
                        pass.draw_indexed_instances(
                            g.pipeline.index(),
                            if i == 0 { push_bytes } else { &[] },
                            cmd[0],
                            cmd[2],
                            cmd[3] as i32,
                            cmd[4],
                            cmd[1],
                        );
                        *draws += 1;
                    }
                }
            }
            cmds.clear();
        };
        unsafe {
            pass.bind_index_buffer(indices.0, indices.1);
            for (stretch, side) in stretches {
                for run_idx in stretch {
                    if let Some((_, (shadow_push, pieces))) = shadows_at.take_if(|s| s.0 == run_idx)
                    {
                        flush(
                            pass,
                            frame_data,
                            &mut active_group,
                            &mut cmds,
                            &mut last_push,
                            &mut bound_inst,
                            &mut fast_push,
                            &mut plan_push,
                            &mut self.stats.draws,
                        );
                        pass.draw_indexed_instances(
                            PipelineId::Shadow.index(),
                            &shadow_push,
                            6,
                            0,
                            0,
                            0,
                            pieces,
                        );
                        self.stats.draws += 1;
                        last_push = None;
                    }
                    let r = &batch_runs[run_idx];
                    let base_pipeline = side.unwrap_or(LAYERS[usize::from(r.layer)]);
                    let (mut pipeline, mut draw_words) = if !r.has_special {
                        match (base_pipeline, r.same_tex, r.glint_tex, r.mixed_glint) {
                            (PipelineId::ModelSolid, true, None, _) => (
                                PipelineId::ModelSolidPlain,
                                [0, r.first_tex, first, lights_lm],
                            ),
                            (PipelineId::ModelSolid, false, None, _) => {
                                (PipelineId::ModelSolidMixedPlain, [0, 0, first, lights_lm])
                            }
                            (PipelineId::ModelSolid, true, Some(gt), false) => (
                                PipelineId::ModelSolidGlint,
                                [gt, r.first_tex, first, lights_lm],
                            ),
                            (PipelineId::ModelSolid, false, Some(gt), false) => {
                                (PipelineId::ModelSolidMixedGlint, [gt, 0, first, lights_lm])
                            }
                            (PipelineId::ModelCutout, true, None, _) => (
                                PipelineId::ModelCutoutPlain,
                                [0, r.first_tex, first, lights_lm],
                            ),
                            (PipelineId::ModelCutout, false, None, _) => {
                                (PipelineId::ModelCutoutMixedPlain, [0, 0, first, lights_lm])
                            }
                            (PipelineId::ModelCutoutBacks, true, None, _) => (
                                PipelineId::ModelCutoutBacksPlain,
                                [0, r.first_tex, first, lights_lm],
                            ),
                            (PipelineId::ModelCutoutBacks, false, None, _) => (
                                PipelineId::ModelCutoutBacksMixedPlain,
                                [0, 0, first, lights_lm],
                            ),
                            (PipelineId::ModelCutout, true, Some(gt), false) => (
                                PipelineId::ModelCutoutGlint,
                                [gt, r.first_tex, first, lights_lm],
                            ),
                            (PipelineId::ModelCutout, false, Some(gt), false) => {
                                (PipelineId::ModelCutoutMixedGlint, [gt, 0, first, lights_lm])
                            }
                            (PipelineId::ModelCutoutBacks, true, Some(gt), false) => (
                                PipelineId::ModelCutoutBacksGlint,
                                [gt, r.first_tex, first, lights_lm],
                            ),
                            (PipelineId::ModelCutoutBacks, false, Some(gt), false) => (
                                PipelineId::ModelCutoutBacksMixedGlint,
                                [gt, 0, first, lights_lm],
                            ),
                            (PipelineId::ModelCutoutFaces, true, None, _) => (
                                PipelineId::ModelCutoutFacesPlain,
                                [0, r.first_tex, first, lights_lm],
                            ),
                            (PipelineId::ModelCutoutFaces, false, None, _) => (
                                PipelineId::ModelCutoutFacesMixedPlain,
                                [0, 0, first, lights_lm],
                            ),
                            (PipelineId::ModelPattern, true, None, _) => (
                                PipelineId::ModelPatternPlain,
                                [0, r.first_tex, first, lights_lm],
                            ),
                            (PipelineId::ModelPattern, false, None, _) => {
                                (PipelineId::ModelPatternMixedPlain, [0, 0, first, lights_lm])
                            }
                            (PipelineId::ModelTranslucent, true, None, _) => (
                                PipelineId::ModelTranslucentUniformPlain,
                                [0, r.first_tex, first, lights_lm],
                            ),
                            (PipelineId::ModelTranslucent, false, None, _) => {
                                (PipelineId::ModelTranslucentPlain, [0, 0, first, lights_lm])
                            }
                            (PipelineId::ModelTranslucentFront, true, None, _) => (
                                PipelineId::ModelTranslucentFrontPlain,
                                [0, r.first_tex, first, lights_lm],
                            ),
                            (PipelineId::ModelTranslucentFront, false, None, _) => (
                                PipelineId::ModelTranslucentFrontMixedPlain,
                                [0, 0, first, lights_lm],
                            ),
                            _ => (base_pipeline, general_words),
                        }
                    } else {
                        (base_pipeline, general_words)
                    };
                    if r.is_plan {
                        pipeline = pipeline
                            .plan()
                            .expect("run_plan_ok verified plan() pipeline exists");
                        // In `PLAN_SSBO`, push word 2 (`pc.parts`) carries the uniform `GLINT` record offset.
                        draw_words[2] = r.glint_record;
                    } else if fog_free {
                        pipeline = pipeline.nofog().unwrap_or(pipeline);
                    }
                    let (vbuf, base_vertex) = match r.source.checked_sub(1) {
                        None => (vertices.0, model_base_vertex),
                        Some(mesh) => match self.item_ranges.get_mut(&mesh) {
                            Some(ItemRange::Ready {
                                buffer,
                                base_vertex,
                                drawn,
                                ..
                            }) => {
                                *drawn = self.items_clock;
                                (*buffer, *base_vertex)
                            }
                            _ => continue,
                        },
                    };
                    let group = IndirectGroup {
                        pipeline,
                        words: draw_words,
                        vbuf,
                        is_plan: r.is_plan,
                    };
                    if active_group != Some(group) {
                        flush(
                            pass,
                            frame_data,
                            &mut active_group,
                            &mut cmds,
                            &mut last_push,
                            &mut bound_inst,
                            &mut fast_push,
                            &mut plan_push,
                            &mut self.stats.draws,
                        );
                        active_group = Some(group);
                    }
                    // Chunk draws to the shared quad index buffer's capacity (16 384
                    // quads) so a large model can never read out of bounds of the index
                    // buffer.
                    const QUADS_PER_DRAW: u32 = 1 << 14;
                    let mut done = 0u32;
                    while done < r.quads {
                        if cmds.len() >= MAX_INDIRECT_DRAWS as usize {
                            flush(
                                pass,
                                frame_data,
                                &mut active_group,
                                &mut cmds,
                                &mut last_push,
                                &mut bound_inst,
                                &mut fast_push,
                                &mut plan_push,
                                &mut self.stats.draws,
                            );
                            active_group = Some(group);
                        }
                        let piece = (r.quads - done).min(QUADS_PER_DRAW);
                        cmds.push([
                            piece * 6,
                            r.count as u32,
                            0,
                            (base_vertex + ((r.first_quad + done) * 4) as i32) as u32,
                            r.start as u32,
                        ]);
                        done += piece;
                    }
                }
                flush(
                    pass,
                    frame_data,
                    &mut active_group,
                    &mut cmds,
                    &mut last_push,
                    &mut bound_inst,
                    &mut fast_push,
                    &mut plan_push,
                    &mut self.stats.draws,
                );
            }
            // (Nothing but what is solid was drawn.)
            if let Some((_, (shadow_push, pieces))) = shadows_at {
                pass.draw_indexed_instances(
                    PipelineId::Shadow.index(),
                    &shadow_push,
                    6,
                    0,
                    0,
                    0,
                    pieces,
                );
                self.stats.draws += 1;
            }
        }
        self.indirect_cmds = cmds;
    }

    /// Draws the frame's dynamic per-corner lit quads (end crystal beams, smoothly lit
    /// falling blocks).
    ///
    /// # Safety
    /// As [`Self::draw`].
    unsafe fn draw_lit_quads(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        lightmap: TextureId,
    ) {
        if self.lit_quads.iter().all(Vec::is_empty) {
            return;
        }
        let Some((world, matrix)) = write_world(frame_data, view, [1.0; 2], lightmap) else {
            let n: usize = self.lit_quads.iter().map(Vec::len).sum();
            self.stats.overflowed += n as u64;
            return;
        };
        // The blocks seen through from the back to the front (`RenderType.sortOnUpload`).
        self.lit_quads[LIT_BLOCK_TRANSLUCENT].sort_by(|a, b| {
            let away = |q: &LitQuad| -> f32 {
                (0..3)
                    .map(|i| (q.corners[0][i] + q.corners[2][i]).powi(2))
                    .sum()
            };
            away(b).total_cmp(&away(a))
        });
        for (bucket, pipeline) in LIT_PIPELINES.into_iter().enumerate() {
            let quads = &self.lit_quads[bucket];
            if quads.is_empty() {
                continue;
            }
            let room = (frame_data.capacity() - frame_data.used()).saturating_sub(RESERVED)
                / u64::from(LIT_QUAD.bytes());
            let count = quads.len().min(room as usize);
            self.stats.overflowed += (quads.len() - count) as u64;
            if count == 0 {
                continue;
            }
            let Some((first, bytes)) = frame_data.alloc(count as u32 * LIT_QUAD.words(), 4) else {
                self.stats.overflowed += count as u64;
                continue;
            };
            for (q, record) in quads[..count]
                .iter()
                .zip(bytes.as_chunks_mut::<LIT_QUAD_BYTES>().0)
            {
                write_lit_quad(record, q);
            }
            let push = model_push([world, matrix, first, 1], fog, &view.view_projection);
            // SAFETY: push constants match lit_quad.vert and records were written above.
            unsafe { pass.draw(pipeline.index(), &push, 6, count as u32) };
            self.stats.draws += 1;
        }
    }

    /// Draws the lightning bolts gathered ([`lightning`]): their colour added to what is
    /// behind, faded by the fog.
    ///
    /// # Safety
    /// As [`Self::draw`].
    unsafe fn draw_bolts(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        lightmap: TextureId,
    ) {
        if self.bolt_quads.is_empty() {
            return;
        }
        let Some((world, matrix)) = write_world(frame_data, view, [1.0; 2], lightmap) else {
            self.stats.overflowed += self.bolt_quads.len() as u64;
            return;
        };
        let room = (frame_data.capacity() - frame_data.used()).saturating_sub(RESERVED)
            / u64::from(LIT_QUAD.bytes());
        let count = self.bolt_quads.len().min(room as usize);
        self.stats.overflowed += (self.bolt_quads.len() - count) as u64;
        if count == 0 {
            return;
        }
        let Some((first, bytes)) = frame_data.alloc(count as u32 * LIT_QUAD.words(), 4) else {
            self.stats.overflowed += count as u64;
            return;
        };
        let colour = lightning::pack_bolt_colour(lightning::BOLT_COLOUR);
        for (corners, record) in self.bolt_quads[..count]
            .iter()
            .zip(bytes.as_chunks_mut::<LIT_QUAD_BYTES>().0)
        {
            let q = LitQuad {
                corners: *corners,
                uvs: [[0.0; 2]; 4],
                colours: [colour; 4],
                lights: [0; 4],
                texture: lightmap,
            };
            write_lit_quad(record, &q);
        }
        let push = model_push([world, matrix, first, 1], fog, &view.view_projection);
        // SAFETY: push constants match lightning.vert and records were written above.
        unsafe { pass.draw(PipelineId::Lightning.index(), &push, 6, count as u32) };
        self.stats.draws += 1;
    }

    /// Draws the frame's world-space lines (fishing hook lines) using the Outline pipeline.
    ///
    /// # Safety
    /// As [`Self::draw`].
    unsafe fn draw_world_lines(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        lightmap: TextureId,
        screen: [f32; 2],
    ) {
        if self.world_lines.is_empty() {
            return;
        }
        let Some((world, matrix)) = write_world(frame_data, view, [1.0; 2], lightmap) else {
            self.stats.overflowed += self.world_lines.len() as u64;
            return;
        };
        let room = (frame_data.capacity() - frame_data.used()).saturating_sub(RESERVED)
            / u64::from(LINE.bytes());
        let count = self.world_lines.len().min(room as usize);
        self.stats.overflowed += (self.world_lines.len() - count) as u64;
        if count == 0 {
            return;
        }
        let Some((first, bytes)) = frame_data.alloc(count as u32 * LINE.words(), 4) else {
            self.stats.overflowed += count as u64;
            return;
        };
        for (line, record) in self.world_lines[..count]
            .iter()
            .zip(bytes.as_chunks_mut::<LINE_BYTES>().0)
        {
            write_world_line(record, line);
        }
        let mut push = [0u8; MODEL_PUSH_BYTES + 8];
        push[..MODEL_PUSH_BYTES].copy_from_slice(&model_push(
            [world, matrix, first, 1],
            fog,
            &view.view_projection,
        ));
        push[MODEL_PUSH_BYTES..MODEL_PUSH_BYTES + 4].copy_from_slice(&screen[0].to_ne_bytes());
        push[MODEL_PUSH_BYTES + 4..MODEL_PUSH_BYTES + 8].copy_from_slice(&screen[1].to_ne_bytes());
        // SAFETY: push constants match outline.vert/outline.frag and records were written above.
        unsafe { pass.draw(PipelineId::Outline.index(), &push, 6, count as u32) };
        self.stats.draws += 1;
    }

    /// Packs back-to-front per-entity glyph spans `(tex, first_glyph, count)` into `FrameData`
    /// indirect draw command groups `(tex, cmd_offset, cmd_count)` in `out_groups` without
    /// per-frame heap allocations. Returns `false` if `FrameData` has no room.
    fn pack_indirect_glyph_groups(
        frame_data: &mut FrameData,
        spans: impl Iterator<Item = (u32, u32, u32)>,
        cmds: &mut Vec<[u32; 5]>,
        tex_runs: &mut Vec<(u32, usize, u32)>,
        out_groups: &mut Vec<(u32, u64, u32)>,
    ) -> bool {
        cmds.clear();
        tex_runs.clear();
        out_groups.clear();
        for (tex, start, count) in spans {
            if count == 0 {
                continue;
            }
            if let Some(last) = cmds.last_mut()
                && tex_runs.last().is_some_and(|r| r.0 == tex)
                && last[4] + last[1] == start
            {
                last[1] += count;
                continue;
            }
            let at = cmds.len();
            cmds.push([6, count, 0, 0, start]);
            match tex_runs.last_mut() {
                Some(last) if last.0 == tex => last.2 += 1,
                _ => tex_runs.push((tex, at, 1)),
            }
        }
        if cmds.is_empty() {
            return true;
        }
        let Some((base_offset, dst)) = frame_data.alloc_draw_commands(cmds.len() as u32) else {
            return false;
        };
        for (slot, cmd) in dst.as_chunks_mut::<20>().0.iter_mut().zip(cmds.iter()) {
            for (w_dst, &w) in slot.as_chunks_mut::<4>().0.iter_mut().zip(cmd) {
                *w_dst = w.to_ne_bytes();
            }
        }
        out_groups.extend(
            tex_runs
                .iter()
                .map(|&(tex, at, count)| (tex, base_offset + (at as u64) * 20, count)),
        );
        true
    }

    /// Draws gathered `TextDisplay` entities (normal depth-tested ones here, see-through
    /// ones saved for [`Self::draw_over`]). As the text on signs, drawn a little nearer
    /// than they are (`DisplayRenderer.TextDisplayRenderer`: `DisplayMode.POLYGON_OFFSET`):
    /// servers lay them flat on walls.
    ///
    /// # Safety
    /// As [`Self::draw`].
    unsafe fn draw_display_texts(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
    ) {
        if self.display_texts.is_empty() {
            return;
        }
        let lightmap = lightmap.index();
        let lightmap_rgb = &self.lightmap_rgb;
        let slot_idx = frame_data.slot();
        let textures = self.pages.textures();
        let need_fog_check = fog.colour[3] > 0.0;
        let mut runs = std::mem::take(&mut self.display_run_indices);
        runs.clear();
        runs.reserve(self.display_texts.len());
        let mut here_len = 0usize;
        let mut over_len = 0usize;
        let mut here_glyphs = 0usize;
        let mut over_glyphs = 0usize;
        let mut all_single_page = self.indirect;
        let mut here_split_ok = self.indirect;
        let mut last_ok_page: Option<u32> = None;
        let mut max_t_sq = 0.0f32;
        let mut max_c_sq = 0.0f32;
        let mut max_run_glyphs = 0u32;
        for (i, r) in self.display_texts.iter().enumerate() {
            if r.glyphs_len == 0 {
                continue;
            }
            if need_fog_check {
                let m = &r.transform.0;
                let t_sq = m[0][3] * m[0][3] + m[1][3] * m[1][3] + m[2][3] * m[2][3];
                let c0_sq = m[0][0] * m[0][0] + m[1][0] * m[1][0] + m[2][0] * m[2][0];
                let c1_sq = m[0][1] * m[0][1] + m[1][1] * m[1][1] + m[2][1] * m[2][1];
                max_t_sq = max_t_sq.max(t_sq);
                max_c_sq = max_c_sq.max(c0_sq).max(c1_sq);
                max_run_glyphs = max_run_glyphs.max(r.glyphs_len);
            }
            all_single_page &= r.single_page.is_some();
            if !r.see_through {
                runs.push(i);
                here_len += 1;
                here_glyphs += r.glyphs_len as usize;
                if here_split_ok {
                    if r.opacity != 255 {
                        here_split_ok = false;
                    } else if r.glyphs_len > u32::from(r.has_bg) {
                        match r.text_single_page {
                            Some(p) if last_ok_page == Some(p) => {}
                            Some(p) if self.pages.page_binary_alpha(textures[p as usize]) => {
                                last_ok_page = Some(p);
                            }
                            _ => here_split_ok = false,
                        }
                    }
                }
            } else {
                over_len += 1;
                over_glyphs += r.glyphs_len as usize;
                here_split_ok &= r.single_page.is_some();
            }
        }
        if over_len > 0 {
            for (i, r) in self.display_texts.iter().enumerate() {
                if r.glyphs_len > 0 && r.see_through {
                    runs.push(i);
                }
            }
        }
        let total_glyphs = here_glyphs + over_glyphs;
        if total_glyphs == 0 {
            self.display_run_indices = runs;
            return;
        }
        let max_glyphs = (GLYPH_BYTES / u64::from(GLYPH.bytes())) as usize;
        if total_glyphs > max_glyphs {
            self.stats.overflowed += total_glyphs as u64;
            self.display_run_indices = runs;
            return;
        }
        let display_fog = if need_fog_check {
            let fog_start = fog.environmental[0].min(fog.render_distance[0]);
            let max_dist =
                max_t_sq.sqrt() + (max_run_glyphs as f32 * 16.0 + 32.0) * 2.0 * max_c_sq.sqrt();
            if max_dist < fog_start {
                &Fog::NONE
            } else {
                fog
            }
        } else {
            fog
        };
        let fog_free = !need_fog_check || std::ptr::eq(display_fog, &Fog::NONE);
        let sign_count = (here_len + over_len) as u32;
        let Some((signs, sign_bytes)) = frame_data.alloc(sign_count * SIGN.words(), 4) else {
            self.display_run_indices = runs;
            return;
        };
        let here_opaque_split = here_split_ok && here_len > 0;
        if here_opaque_split {
            // Two-pass opaque-text + untextured-bg split (100% pixel-exact):
            //   Pass 1: all opaque binary-alpha text+shadow glyphs FRONT-TO-BACK in 1 instanced
            //           draw/page (`SignTextOpaque[NoFog]`, maximum Early-Z rejection).
            //   Pass 2: all background quads BACK-TO-FRONT in 1 `DisplayTextBg` draw (untextured,
            //           no `discard`, early-Z rejected behind Pass 1 text).
            let texts = &self.display_texts;
            let in_matches = self.display_bg_in_ids.len() == here_len
                && self.display_bg_perm.len() == here_len
                && runs[..here_len]
                    .iter()
                    .zip(&self.display_bg_in_ids)
                    .all(|(&idx, &id)| texts[idx].entity_id == id);
            if in_matches {
                if here_len > 1 {
                    let scratch = &mut self.display_bg_scratch;
                    scratch.clear();
                    scratch.extend(self.display_bg_perm.iter().map(|&pos| runs[pos as usize]));
                    runs[..here_len].copy_from_slice(scratch);
                }
            } else {
                self.display_bg_in_ids.clear();
                self.display_bg_in_ids
                    .extend(runs[..here_len].iter().map(|&idx| texts[idx].entity_id));
                let mut perm = std::mem::take(&mut self.display_bg_perm);
                perm.clear();
                perm.extend(0..here_len as u32);
                let mut rank_valid = self.display_bg_rank.len() <= here_len + 32;
                if rank_valid {
                    for &id in &self.display_bg_in_ids {
                        if !self.display_bg_rank.contains_key(&id) {
                            rank_valid = false;
                            break;
                        }
                    }
                }
                if !rank_valid {
                    if here_len > 1 {
                        perm.sort_unstable_by(|&a, &b| {
                            let ra = &texts[runs[a as usize]];
                            let rb = &texts[runs[b as usize]];
                            rb.away
                                .total_cmp(&ra.away)
                                .then_with(|| ra.entity_id.cmp(&rb.entity_id))
                        });
                    }
                    self.display_bg_rank.clear();
                    self.display_bg_rank.reserve(here_len);
                    for (rank, &pos) in perm.iter().enumerate() {
                        self.display_bg_rank
                            .insert(self.display_bg_in_ids[pos as usize], rank as u32);
                    }
                } else if here_len > 1 {
                    let in_ids = &self.display_bg_in_ids;
                    let ranks = &self.display_bg_rank;
                    perm.sort_unstable_by_key(|&pos| ranks[&in_ids[pos as usize]]);
                }
                if here_len > 1 {
                    let scratch = &mut self.display_bg_scratch;
                    scratch.clear();
                    scratch.extend(perm.iter().map(|&pos| runs[pos as usize]));
                    runs[..here_len].copy_from_slice(scratch);
                }
                self.display_bg_perm = perm;
            }
            if over_len > 1 {
                runs[here_len..].sort_unstable_by_key(|&i| texts[i].entity_id);
            }
            let mut bg_count = 0u32;
            let mut prev_away = f32::INFINITY;
            let mut prev_id = i32::MIN;
            let mut bg_already_ordered = true;
            let mut h1 = mix_u64(self.display_rev, (total_glyphs as u64) | (2u64 << 62));
            let mut h2 = mix_u64(here_glyphs as u64, over_glyphs as u64);
            for t in textures {
                h1 = mix_u64(h1, u64::from(t));
            }
            for (&idx, record) in runs
                .iter()
                .zip(sign_bytes.as_chunks_mut::<SIGN_BYTES>().0.iter_mut())
            {
                let r = &self.display_texts[idx];
                write_sign_record(
                    record,
                    &r.transform,
                    pack_sign_light(record_light(r.light.0, r.light.1), lightmap_rgb),
                    0,
                );
                if !r.see_through && r.has_bg {
                    bg_count += 1;
                    if bg_already_ordered {
                        if r.away > prev_away || (r.away == prev_away && r.entity_id < prev_id) {
                            bg_already_ordered = false;
                        } else {
                            prev_away = r.away;
                            prev_id = r.entity_id;
                        }
                    }
                }
                let ptr = r.glyphs_ptr as u64;
                let len = u64::from(r.glyphs_len);
                h1 = mix_u64(
                    h1,
                    ptr ^ (u64::from(r.see_through) << 63) ^ (u64::from(r.has_bg) << 62),
                );
                h2 = mix_u64(h2, len ^ (u64::from(r.entity_id as u32) << 32));
            }
            let key = (h1 | 1, h2, total_glyphs as u32);
            let Some(slot) = self
                .display_glyph_buf
                .ensure(&self.gpu, slot_idx, total_glyphs)
            else {
                self.display_run_indices = runs;
                return;
            };
            let bg_start = (here_glyphs as u32).saturating_sub(bg_count);
            if slot.key != key {
                let glyph_bytes = slot.buf.as_mut_slice(total_glyphs * GLYPH_RECORD_BYTES);
                let mut out = glyph_bytes
                    .as_chunks_mut::<GLYPH_RECORD_BYTES>()
                    .0
                    .iter_mut();
                slot.runs.clear();
                slot.over_runs.clear();
                slot.entity_spans.clear();
                slot.over_entity_spans.clear();
                slot.entity_spans.reserve(bg_count as usize);
                slot.over_entity_spans.reserve(over_len);
                let mut glyph_idx = 0u32;
                // Pass 1 region: all opaque text + shadow glyphs FRONT-TO-BACK (nearest first)
                // so Early-Z rejects occluded hologram text before texture fetch.
                for (n, &idx) in runs[..here_len].iter().enumerate().rev() {
                    let run = &self.display_texts[idx];
                    let glyphs = &self.display_laid_arena[run.slot as usize].glyphs;
                    let text_glyphs = &glyphs[usize::from(run.has_bg)..];
                    if text_glyphs.is_empty() {
                        continue;
                    }
                    let tex = textures[run.text_single_page.expect("checked single page") as usize];
                    let count = text_glyphs.len() as u32;
                    let n = n as u32;
                    for (g, record) in text_glyphs.iter().zip(&mut out) {
                        write_glyph(record, g, n);
                    }
                    push_glyph_tex_span(&mut slot.runs, tex, glyph_idx, count);
                    glyph_idx += count;
                }
                debug_assert_eq!(glyph_idx, bg_start);
                // Pass 2 region: all background quads (1 per hologram with `has_bg`).
                for (n, &idx) in runs[..here_len].iter().enumerate() {
                    let run = &self.display_texts[idx];
                    if !run.has_bg {
                        continue;
                    }
                    let bg_glyph = &self.display_laid_arena[run.slot as usize].glyphs[0];
                    if let Some(record) = out.next() {
                        write_glyph(record, bg_glyph, n as u32);
                    }
                    slot.entity_spans.push((0, glyph_idx, 1));
                    glyph_idx += 1;
                }
                // Deferred see-through region (`over_displays`).
                for (n, &idx) in runs[here_len..].iter().enumerate() {
                    let run = &self.display_texts[idx];
                    let glyphs = &self.display_laid_arena[run.slot as usize].glyphs;
                    let tex = textures[run.single_page.expect("checked single page") as usize];
                    let count = glyphs.len() as u32;
                    let n = (here_len + n) as u32;
                    for (g, record) in glyphs.iter().zip(&mut out) {
                        write_glyph(record, g, n);
                    }
                    slot.over_entity_spans.push((tex, glyph_idx, count));
                    glyph_idx += count;
                }
                slot.key = key;
            }
            let mut cmds = std::mem::take(&mut self.indirect_cmds);
            let mut draw_order = std::mem::take(&mut self.glyph_draw_order);
            let mut tex_runs = std::mem::take(&mut self.glyph_tex_runs);
            let mut groups = std::mem::take(&mut self.glyph_groups);
            let mut push = model_push([lightmap, 0, 0, signs], display_fog, &view.view_projection);
            let mut full_pushed = false;
            // SAFETY: shared quad index buffer covers 1 quad (6 indices); slot buffer holds
            // cached 48-byte glyph records; any indirect commands are in `FrameData`.
            unsafe {
                pass.bind_index_buffer(indices.0, indices.1);
                pass.bind_vertex_buffer(slot.buf.raw(), 0);
                // Pass 1: opaque text + shadow glyphs (1 instanced draw per font page).
                if !slot.runs.is_empty() {
                    let text_pipe = if fog_free {
                        PipelineId::SignTextOpaqueNoFog
                    } else {
                        PipelineId::SignTextOpaque
                    };
                    for &(tex, start, count) in &slot.runs {
                        let p: &[u8] = if !full_pushed {
                            push[4..8].copy_from_slice(&tex.to_ne_bytes());
                            full_pushed = true;
                            &push
                        } else {
                            pass.push_constants_at(4, &tex.to_ne_bytes());
                            &[]
                        };
                        pass.draw_indexed_instances(text_pipe.index(), p, 6, 0, 0, start, count);
                        self.stats.draws += 1;
                    }
                }
                // Pass 2: untextured background bars back-to-front (`DisplayTextBg[NoFog]`, no discard).
                if bg_count > 0 {
                    let bg_pipe = if fog_free {
                        PipelineId::DisplayTextBgNoFog.index()
                    } else {
                        PipelineId::DisplayTextBg.index()
                    };
                    let bg_push: &[u8] = if !full_pushed { &push } else { &[] };
                    if bg_already_ordered {
                        pass.draw_indexed_instances(bg_pipe, bg_push, 6, 0, 0, bg_start, bg_count);
                        self.stats.draws += 1;
                    } else {
                        draw_order.clear();
                        let mut bg_i = 0usize;
                        for &idx in &runs[..here_len] {
                            let r = &self.display_texts[idx];
                            if r.has_bg {
                                draw_order.push((r.away, r.entity_id, bg_i));
                                bg_i += 1;
                            }
                        }
                        draw_order.sort_unstable_by(|a, b| {
                            b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1))
                        });
                        let spans = &slot.entity_spans;
                        if Self::pack_indirect_glyph_groups(
                            frame_data,
                            draw_order.iter().map(|&(_, _, bi)| spans[bi]),
                            &mut cmds,
                            &mut tex_runs,
                            &mut groups,
                        ) && let Some(&(_, cmd_offset, cmd_count)) = groups.first()
                        {
                            if cmd_count == 1 {
                                let cmd = cmds[0];
                                pass.draw_indexed_instances(
                                    bg_pipe,
                                    bg_push,
                                    cmd[0],
                                    cmd[2],
                                    cmd[3] as i32,
                                    cmd[4],
                                    cmd[1],
                                );
                            } else {
                                pass.draw_indexed_indirect(
                                    bg_pipe,
                                    bg_push,
                                    frame_data.buffer(),
                                    cmd_offset,
                                    cmd_count,
                                );
                            }
                            self.stats.draws += 1;
                        }
                    }
                }
            }
            if over_len > 0 {
                draw_order.clear();
                draw_order.extend(runs[here_len..].iter().enumerate().map(|(stable_i, &idx)| {
                    let r = &self.display_texts[idx];
                    (r.away, r.entity_id, stable_i)
                }));
                if draw_order.len() > 1 {
                    draw_order
                        .sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                }
                let spans = &slot.over_entity_spans;
                if Self::pack_indirect_glyph_groups(
                    frame_data,
                    draw_order.iter().map(|&(_, _, si)| spans[si]),
                    &mut cmds,
                    &mut tex_runs,
                    &mut groups,
                ) && !groups.is_empty()
                {
                    let push =
                        model_push([lightmap, 0, 0, signs], display_fog, &view.view_projection);
                    let kind = if groups.len() == 1 {
                        let (tex, cmd_offset, cmd_count) = groups[0];
                        DeferredTextKind::IndirectSingle {
                            cmd_buf: frame_data.buffer(),
                            tex,
                            cmd_offset,
                            cmd_count,
                        }
                    } else {
                        DeferredTextKind::Indirect {
                            cmd_buf: frame_data.buffer(),
                            groups: groups.clone(),
                        }
                    };
                    self.over_displays = Some(DeferredTextDraw {
                        slot_idx,
                        push,
                        kind,
                    });
                }
            }
            self.indirect_cmds = cmds;
            self.glyph_draw_order = draw_order;
            self.glyph_tex_runs = tex_runs;
            self.glyph_groups = groups;
            self.display_run_indices = runs;
            return;
        }
        if all_single_page {
            // Stable entity-id ordering keeps `display_glyph_buf` resident across frames even
            // when walking entities swap distance order; MDI commands enforce exact back-to-front
            // draw order with 20 bytes/entity instead of rewriting megabytes of glyph vertices.
            let texts = &self.display_texts;
            if here_len > 1 {
                runs[..here_len].sort_unstable_by_key(|&i| texts[i].entity_id);
            }
            if over_len > 1 {
                runs[here_len..].sort_unstable_by_key(|&i| texts[i].entity_id);
            }
            for (&idx, record) in runs
                .iter()
                .zip(sign_bytes.as_chunks_mut::<SIGN_BYTES>().0.iter_mut())
            {
                let r = &self.display_texts[idx];
                write_sign_record(
                    record,
                    &r.transform,
                    pack_sign_light(record_light(r.light.0, r.light.1), lightmap_rgb),
                    0,
                );
            }
            let mut h1 = mix_u64(self.display_rev, (total_glyphs as u64) | (1u64 << 62));
            let mut h2 = mix_u64(here_glyphs as u64, over_glyphs as u64);
            for t in textures {
                h1 = mix_u64(h1, u64::from(t));
            }
            for &idx in &runs {
                let r = &self.display_texts[idx];
                let ptr = r.glyphs_ptr as u64;
                let len = u64::from(r.glyphs_len);
                h1 = mix_u64(h1, ptr ^ (u64::from(r.see_through) << 63));
                h2 = mix_u64(h2, len ^ (u64::from(r.entity_id as u32) << 32));
            }
            let key = (h1 | 1, h2, total_glyphs as u32);
            let Some(slot) = self
                .display_glyph_buf
                .ensure(&self.gpu, slot_idx, total_glyphs)
            else {
                self.display_run_indices = runs;
                return;
            };
            if slot.key != key {
                let glyph_bytes = slot.buf.as_mut_slice(total_glyphs * GLYPH_RECORD_BYTES);
                let mut out = glyph_bytes
                    .as_chunks_mut::<GLYPH_RECORD_BYTES>()
                    .0
                    .iter_mut();
                slot.runs.clear();
                slot.over_runs.clear();
                slot.entity_spans.clear();
                slot.over_entity_spans.clear();
                slot.entity_spans.reserve(here_len);
                slot.over_entity_spans.reserve(over_len);
                let mut glyph_idx = 0u32;
                for (n, &idx) in runs[..here_len].iter().enumerate() {
                    let run = &self.display_texts[idx];
                    let glyphs = &self.display_laid_arena[run.slot as usize].glyphs;
                    let tex = textures[run.single_page.expect("checked single page") as usize];
                    let count = glyphs.len() as u32;
                    let n = n as u32;
                    for (g, record) in glyphs.iter().zip(&mut out) {
                        write_glyph(record, g, n);
                    }
                    slot.entity_spans.push((tex, glyph_idx, count));
                    glyph_idx += count;
                }
                for (n, &idx) in runs[here_len..].iter().enumerate() {
                    let run = &self.display_texts[idx];
                    let glyphs = &self.display_laid_arena[run.slot as usize].glyphs;
                    let tex = textures[run.single_page.expect("checked single page") as usize];
                    let count = glyphs.len() as u32;
                    let n = (here_len + n) as u32;
                    for (g, record) in glyphs.iter().zip(&mut out) {
                        write_glyph(record, g, n);
                    }
                    slot.over_entity_spans.push((tex, glyph_idx, count));
                    glyph_idx += count;
                }
                slot.key = key;
            }
            let mut cmds = std::mem::take(&mut self.indirect_cmds);
            let mut draw_order = std::mem::take(&mut self.glyph_draw_order);
            let mut tex_runs = std::mem::take(&mut self.glyph_tex_runs);
            let mut groups = std::mem::take(&mut self.glyph_groups);
            if here_len > 0 {
                draw_order.clear();
                draw_order.extend(runs[..here_len].iter().enumerate().map(|(stable_i, &idx)| {
                    let r = &self.display_texts[idx];
                    (r.away, r.entity_id, stable_i)
                }));
                if draw_order.len() > 1 {
                    draw_order
                        .sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                }
                let spans = &slot.entity_spans;
                if Self::pack_indirect_glyph_groups(
                    frame_data,
                    draw_order.iter().map(|&(_, _, si)| spans[si]),
                    &mut cmds,
                    &mut tex_runs,
                    &mut groups,
                ) {
                    let mut push =
                        model_push([lightmap, 0, 0, signs], display_fog, &view.view_projection);
                    // SAFETY: shared quad index buffer covers 1 quad (6 indices); slot buffer
                    // holds cached 48-byte glyph records; indirect commands are in `FrameData`.
                    unsafe {
                        pass.bind_index_buffer(indices.0, indices.1);
                        pass.bind_vertex_buffer(slot.buf.raw(), 0);
                        for (i, &(tex, cmd_offset, cmd_count)) in groups.iter().enumerate() {
                            let p: &[u8] = if i == 0 {
                                push[4..8].copy_from_slice(&tex.to_ne_bytes());
                                &push
                            } else {
                                pass.push_constants_at(4, &tex.to_ne_bytes());
                                &[]
                            };
                            pass.draw_indexed_indirect(
                                PipelineId::SignText.index(),
                                p,
                                frame_data.buffer(),
                                cmd_offset,
                                cmd_count,
                            );
                            self.stats.draws += 1;
                        }
                    }
                }
            }
            if over_len > 0 {
                draw_order.clear();
                draw_order.extend(runs[here_len..].iter().enumerate().map(|(stable_i, &idx)| {
                    let r = &self.display_texts[idx];
                    (r.away, r.entity_id, stable_i)
                }));
                if draw_order.len() > 1 {
                    draw_order
                        .sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                }
                let spans = &slot.over_entity_spans;
                if Self::pack_indirect_glyph_groups(
                    frame_data,
                    draw_order.iter().map(|&(_, _, si)| spans[si]),
                    &mut cmds,
                    &mut tex_runs,
                    &mut groups,
                ) && !groups.is_empty()
                {
                    let push =
                        model_push([lightmap, 0, 0, signs], display_fog, &view.view_projection);
                    let kind = if groups.len() == 1 {
                        let (tex, cmd_offset, cmd_count) = groups[0];
                        DeferredTextKind::IndirectSingle {
                            cmd_buf: frame_data.buffer(),
                            tex,
                            cmd_offset,
                            cmd_count,
                        }
                    } else {
                        DeferredTextKind::Indirect {
                            cmd_buf: frame_data.buffer(),
                            groups: groups.clone(),
                        }
                    };
                    self.over_displays = Some(DeferredTextDraw {
                        slot_idx,
                        push,
                        kind,
                    });
                }
            }
            self.indirect_cmds = cmds;
            self.glyph_draw_order = draw_order;
            self.glyph_tex_runs = tex_runs;
            self.glyph_groups = groups;
            self.display_run_indices = runs;
            return;
        }
        let texts = &self.display_texts;
        if here_len > 1 {
            runs[..here_len].sort_unstable_by(|&a, &b| {
                texts[b]
                    .away
                    .total_cmp(&texts[a].away)
                    .then_with(|| texts[a].entity_id.cmp(&texts[b].entity_id))
            });
        }
        if over_len > 1 {
            runs[here_len..].sort_unstable_by(|&a, &b| {
                texts[b]
                    .away
                    .total_cmp(&texts[a].away)
                    .then_with(|| texts[a].entity_id.cmp(&texts[b].entity_id))
            });
        }
        for (&idx, record) in runs
            .iter()
            .zip(sign_bytes.as_chunks_mut::<SIGN_BYTES>().0.iter_mut())
        {
            let r = &self.display_texts[idx];
            write_sign_record(
                record,
                &r.transform,
                pack_sign_light(record_light(r.light.0, r.light.1), lightmap_rgb),
                0,
            );
        }
        let mut h1 = mix_u64(self.display_rev, total_glyphs as u64);
        let mut h2 = mix_u64(here_glyphs as u64, over_glyphs as u64);
        for t in textures {
            h1 = mix_u64(h1, u64::from(t));
        }
        for &idx in &runs {
            let r = &self.display_texts[idx];
            let ptr = r.glyphs_ptr as u64;
            let len = u64::from(r.glyphs_len);
            h1 = mix_u64(h1, ptr ^ (u64::from(r.see_through) << 63));
            h2 = mix_u64(h2, len);
        }
        let key = (h1 | 1, h2, total_glyphs as u32);
        let Some(slot) = self
            .display_glyph_buf
            .ensure(&self.gpu, slot_idx, total_glyphs)
        else {
            self.display_run_indices = runs;
            return;
        };
        if slot.key != key {
            let glyph_bytes = slot.buf.as_mut_slice(total_glyphs * GLYPH_RECORD_BYTES);
            let mut out = glyph_bytes
                .as_chunks_mut::<GLYPH_RECORD_BYTES>()
                .0
                .iter_mut();
            let page = |g: &[u32; GLYPH_WORDS]| textures[g[GLYPH_PAGE] as usize];
            slot.runs.clear();
            slot.over_runs.clear();
            let mut glyph_idx = 0u32;
            for (n, &idx) in runs[..here_len].iter().enumerate() {
                let run = &self.display_texts[idx];
                let glyphs = &self.display_laid_arena[run.slot as usize].glyphs;
                let n = n as u32;
                if let Some(p) = run.single_page {
                    let tex = textures[p as usize];
                    let count = glyphs.len() as u32;
                    for (g, record) in glyphs.iter().zip(&mut out) {
                        write_glyph(record, g, n);
                    }
                    push_glyph_tex_span(&mut slot.runs, tex, glyph_idx, count);
                    glyph_idx += count;
                } else {
                    for g in glyphs.iter() {
                        if let Some(record) = out.next() {
                            let tex = page(g);
                            write_glyph(record, g, n);
                            push_glyph_tex_run(&mut slot.runs, tex, glyph_idx);
                            glyph_idx += 1;
                        }
                    }
                }
            }
            for (n, &idx) in runs[here_len..].iter().enumerate() {
                let run = &self.display_texts[idx];
                let glyphs = &self.display_laid_arena[run.slot as usize].glyphs;
                let n = (here_len + n) as u32;
                if let Some(p) = run.single_page {
                    let tex = textures[p as usize];
                    let count = glyphs.len() as u32;
                    for (g, record) in glyphs.iter().zip(&mut out) {
                        write_glyph(record, g, n);
                    }
                    push_glyph_tex_span(&mut slot.over_runs, tex, glyph_idx, count);
                    glyph_idx += count;
                } else {
                    for g in glyphs.iter() {
                        if let Some(record) = out.next() {
                            let tex = page(g);
                            write_glyph(record, g, n);
                            push_glyph_tex_run(&mut slot.over_runs, tex, glyph_idx);
                            glyph_idx += 1;
                        }
                    }
                }
            }
            slot.key = key;
        }
        if !slot.runs.is_empty() {
            let mut push = model_push([lightmap, 0, 0, signs], display_fog, &view.view_projection);
            // SAFETY: shared quad index buffer covers 1 quad (6 indices); slot buffer holds
            // the frame's cached per-instance 48-byte glyph records.
            unsafe {
                pass.bind_index_buffer(indices.0, indices.1);
                pass.bind_vertex_buffer(slot.buf.raw(), 0);
                for (i, &(tex, start, count)) in slot.runs.iter().enumerate() {
                    let p: &[u8] = if i == 0 {
                        push[4..8].copy_from_slice(&tex.to_ne_bytes());
                        &push
                    } else {
                        pass.push_constants_at(4, &tex.to_ne_bytes());
                        &[]
                    };
                    pass.draw_indexed_instances(
                        PipelineId::SignText.index(),
                        p,
                        6,
                        0,
                        0,
                        start,
                        count,
                    );
                    self.stats.draws += 1;
                }
            }
        }
        if !slot.over_runs.is_empty() {
            let push = model_push([lightmap, 0, 0, signs], display_fog, &view.view_projection);
            self.over_displays = Some(DeferredTextDraw {
                slot_idx,
                push,
                kind: DeferredTextKind::Flat,
            });
        }
        self.display_run_indices = runs;
    }

    /// Writes the frame's pieces of shadows; their draw's push constants and how many
    /// there are, if any.
    fn write_shadows(
        &mut self,
        frame_data: &mut FrameData,
        [world, matrix]: [u32; 2],
        fog: &Fog,
        view_projection: &[f32; 16],
    ) -> Option<([u8; MODEL_PUSH_BYTES], u32)> {
        let picture = self.shadow_picture?;
        let room = (frame_data.capacity() - frame_data.used()).saturating_sub(RESERVED)
            / u64::from(SHADOW.bytes());
        let count = self.shadows.len().min(room as usize);
        self.stats.overflowed += (self.shadows.len() - count) as u64;
        if count == 0 {
            return None;
        }
        let (first, bytes) = frame_data.alloc(count as u32 * SHADOW.words(), 4)?;
        for (s, record) in self
            .shadows
            .iter()
            .zip(bytes.as_chunks_mut::<SHADOW_BYTES>().0)
        {
            write_shadow(record, s);
        }
        self.stats.shadows = count as u32;
        let push = model_push(
            [world, matrix, first, picture.index()],
            fog,
            view_projection,
        );
        Some((push, count as u32))
    }

    /// Draws the names that were gathered, but for those seen through walls, which are
    /// left for [`Self::draw_over`]: where they are not behind something, those are drawn
    /// whole here too.
    ///
    /// # Safety
    /// As [`Self::draw`].
    unsafe fn draw_names(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
    ) {
        if self.name_runs.is_empty() {
            return;
        }
        // From back to front: what is nearer lies over what is farther. `gather_players`
        // emits runs nearest-first, so when no other entities interleaved and distances are
        // non-decreasing (with matching tie-break), a linear reverse avoids an O(N log N) sort.
        if self.name_runs.len() > 1 {
            if self
                .name_runs
                .windows(2)
                .all(|w| w[0].away < w[1].away || (w[0].away == w[1].away && w[0].id >= w[1].id))
            {
                self.name_runs.reverse();
            } else {
                self.name_runs.sort_unstable_by(|a, b| {
                    b.away.total_cmp(&a.away).then_with(|| a.id.cmp(&b.id))
                });
            }
        }
        // The nearest are drawn when not all can be: a name takes two records and its
        // glyphs twice at most. Fuse room budgeting with glyph/page accounting in 1 reverse pass.
        let room = (frame_data.capacity() - frame_data.used())
            .saturating_sub(RESERVED)
            .min(GLYPH_BYTES);
        let mut taken = 0;
        let mut kept = 0;
        let (mut here, mut over) = (0u64, 0u64);
        let mut seen_through = 0;
        let mut max_glyphs = 0u16;
        let mut any_obfuscated = false;
        let mut all_single_page = self.indirect;
        for run in self.name_runs.iter().rev() {
            let (solid, sheer) = (u64::from(run.solid_len), u64::from(run.sheer_len));
            taken += 2 * u64::from(SIGN.bytes()) + (solid + sheer) * u64::from(GLYPH.bytes());
            if taken > room {
                break;
            }
            kept += 1;
            max_glyphs = max_glyphs.max(run.solid_len).max(run.sheer_len);
            let discrete = run.discrete();
            if discrete {
                here += sheer;
            } else {
                here += solid;
                over += sheer;
                seen_through += 1;
            }
            if run.obfuscated() {
                any_obfuscated = true;
                all_single_page = false;
            } else if all_single_page {
                if discrete {
                    all_single_page &= run.sheer_page_opt().is_some();
                } else {
                    all_single_page &=
                        run.solid_page_opt().is_some() && run.sheer_page_opt().is_some();
                }
            }
        }
        let dropped = self.name_runs.len() - kept;
        if dropped > 0 {
            self.stats.overflowed += dropped as u64;
            self.name_runs.drain(..dropped);
        }
        if kept == 0 {
            return;
        }
        let total_glyphs = (here + over) as usize;
        if total_glyphs == 0 {
            self.stats.names = kept as u32;
            return;
        }
        let name_fog = if fog.colour[3] > 0.0 {
            let fog_start = fog.environmental[0].min(fog.render_distance[0]);
            // `self.name_runs` is sorted back-to-front so index 0 is the farthest name.
            let max_dist = self.name_runs[0].away.sqrt()
                + (f32::from(max_glyphs) * 16.0 + 32.0) * 0.025 * self.nametag_style.scale;
            if max_dist < fog_start {
                &Fog::NONE
            } else {
                fog
            }
        } else {
            fog
        };
        let lightmap = lightmap.index();
        let slot_idx = frame_data.slot();
        let records = (kept + seen_through) as u32;
        let Some((signs, bytes)) = frame_data.alloc(records * SIGN.words(), 4) else {
            return;
        };
        let textures = self.pages.textures();
        let lightmap_rgb = &self.lightmap_rgb;
        let name_basis = self.name_basis.0;
        if all_single_page {
            // Stable layout order keeps `name_glyph_buf` resident across frames even when
            // moving players swap distance order, while seeding the layout from initial
            // back-to-front order collapses hundreds of MDI commands into ~1-10.
            let mut stable = std::mem::take(&mut self.glyph_stable);
            stable.clear();
            stable.extend(0..kept);
            let mut stable_pos = std::mem::take(&mut self.glyph_stable_pos);
            let mut over_stable_pos = std::mem::take(&mut self.glyph_over_pos);
            // Zero-`FastMap` steady-frame fast path: when back-to-front `name_runs` already
            // matches `name_stable_ids`, `stable` is `0..kept`. Otherwise look up dense
            // `Named::stable_rank` directly in `named_arena` (0 `FastMap` probes even when
            // walking players swap distance order every frame).
            let ids_exact = kept == self.name_stable_ids.len()
                && self
                    .name_runs
                    .iter()
                    .zip(&self.name_stable_ids)
                    .all(|(r, &(id, line))| r.id == id && r.line == line);
            if !ids_exact {
                let rank_gen = self.name_rank_gen;
                let mut rank_valid = rank_gen != 0 && self.name_rank_count <= kept + 32;
                if rank_valid {
                    stable_pos.clear();
                    stable_pos.reserve(kept);
                    for r in &self.name_runs {
                        let (g, rank) =
                            self.named_arena[r.slot as usize].stable_rank[usize::from(r.line)];
                        if g != rank_gen {
                            rank_valid = false;
                            break;
                        }
                        stable_pos.push(rank as usize);
                    }
                }
                if !rank_valid {
                    let next_gen = self.name_rank_gen.wrapping_add(1);
                    let next_gen = if next_gen == 0 {
                        for entry in &mut self.named_arena {
                            entry.stable_rank = [(0, 0); 2];
                        }
                        1
                    } else {
                        next_gen
                    };
                    self.name_rank_gen = next_gen;
                    self.name_rank_count = kept;
                    self.name_stable_ids.clear();
                    self.name_stable_ids.reserve(kept);
                    for (rank, run) in self.name_runs.iter().enumerate() {
                        self.named_arena[run.slot as usize].stable_rank[usize::from(run.line)] =
                            (next_gen, rank as u32);
                        self.name_stable_ids.push((run.id, run.line));
                    }
                } else if kept > 1 {
                    stable.sort_unstable_by_key(|&i| stable_pos[i]);
                }
            }
            let all_sign_records = bytes.as_chunks_mut::<SIGN_BYTES>().0;
            let (here_records, over_records) = all_sign_records.split_at_mut(kept);
            stable_pos.resize(kept, 0);
            over_stable_pos.resize(kept, 0);
            let mut sign_template: [u32; 14] = [
                name_basis[0][0].to_bits(),
                name_basis[0][1].to_bits(),
                name_basis[0][2].to_bits(),
                0,
                name_basis[1][0].to_bits(),
                name_basis[1][1].to_bits(),
                name_basis[1][2].to_bits(),
                0,
                name_basis[2][0].to_bits(),
                name_basis[2][1].to_bits(),
                name_basis[2][2].to_bits(),
                0,
                0,
                0,
            ];
            let mut h1 = mix_u64(self.named_rev, (total_glyphs as u64) | (1u64 << 62));
            let mut h2 = mix_u64(here, over);
            for t in textures {
                h1 = mix_u64(h1, u64::from(t));
            }
            let mut over_n = 0usize;
            for (si, &ri) in stable.iter().enumerate() {
                stable_pos[ri] = si;
                let run = &self.name_runs[ri];
                let discrete = run.discrete();
                let tag =
                    u64::from(run.slot) | (u64::from(run.line) << 32) | (u64::from(discrete) << 40);
                let lens = u64::from(run.solid_len) | (u64::from(run.sheer_len) << 16);
                h1 = mix_u64(h1, tag);
                h2 = mix_u64(h2, lens);
                let (block, sky) = run.light;
                let light = if discrete {
                    record_light(block, sky)
                } else {
                    record_light(block.max(nametag::EMISSION), sky.max(nametag::EMISSION))
                };
                write_sign_record_template(
                    &mut here_records[si],
                    &mut sign_template,
                    run.origin,
                    pack_sign_light(light, lightmap_rgb),
                );
                if !discrete {
                    over_stable_pos[ri] = over_n;
                    write_sign_record_template(
                        &mut over_records[over_n],
                        &mut sign_template,
                        run.origin,
                        UNLIT,
                    );
                    over_n += 1;
                }
            }
            let key = (h1 | 1, h2, total_glyphs as u32);
            let Some(slot) = self
                .name_glyph_buf
                .ensure(&self.gpu, slot_idx, total_glyphs)
            else {
                self.glyph_stable = stable;
                self.glyph_stable_pos = stable_pos;
                self.glyph_over_pos = over_stable_pos;
                return;
            };
            if slot.key != key {
                let glyph_bytes = slot.buf.as_mut_slice(total_glyphs * GLYPH_RECORD_BYTES);
                let mut out = glyph_bytes
                    .as_chunks_mut::<GLYPH_RECORD_BYTES>()
                    .0
                    .iter_mut();
                slot.runs.clear();
                slot.over_runs.clear();
                slot.entity_spans.clear();
                slot.over_entity_spans.clear();
                slot.entity_spans.resize(kept, (0, 0, 0));
                slot.over_entity_spans.reserve(seen_through);
                let mut here_idx = 0u32;
                // Pack Region 1 (`here` opaque text) FRONT-TO-BACK (nearest first) so
                // `NameTagOpaque[NoFog]` maximizes Early-Z rejection, while keeping
                // `entity_spans[si]` indexed by `si` for back-to-front MDI when sneaking.
                for (si, &ri) in stable.iter().enumerate().rev() {
                    let run = &self.name_runs[ri];
                    let g = self.named_arena[run.slot as usize].lines[usize::from(run.line)]
                        .as_ref()
                        .expect("name line present");
                    let (glyphs, p) = if run.discrete() {
                        (&g.sheer, g.sheer_page.expect("checked single page"))
                    } else {
                        (&g.solid, g.solid_page.expect("checked single page"))
                    };
                    let tex = textures[p as usize];
                    let count = glyphs.len() as u32;
                    for (glyph, record) in glyphs.iter().zip(&mut out) {
                        write_glyph(record, glyph, si as u32);
                    }
                    slot.entity_spans[si] = (tex, here_idx, count);
                    push_glyph_tex_span(&mut slot.runs, tex, here_idx, count);
                    here_idx += count;
                }
                let mut over_idx = here_idx;
                let mut number = kept as u32;
                for &ri in &stable {
                    let run = &self.name_runs[ri];
                    if run.discrete() {
                        continue;
                    }
                    let g = self.named_arena[run.slot as usize].lines[usize::from(run.line)]
                        .as_ref()
                        .expect("name line present");
                    let tex = textures[g.sheer_page.expect("checked single page") as usize];
                    let count = g.sheer.len() as u32;
                    for (glyph, record) in g.sheer.iter().zip(&mut out) {
                        write_glyph(record, glyph, number);
                    }
                    slot.over_entity_spans.push((tex, over_idx, count));
                    push_glyph_tex_span(&mut slot.over_runs, tex, over_idx, count);
                    over_idx += count;
                    number += 1;
                }
                slot.key = key;
            }
            self.stats.names = kept as u32;
            self.stats.glyphs += (here + over) as u32;
            let mut cmds = std::mem::take(&mut self.indirect_cmds);
            let mut tex_runs = std::mem::take(&mut self.glyph_tex_runs);
            let mut groups = std::mem::take(&mut self.glyph_groups);
            if here > 0 {
                if seen_through == kept {
                    // Every `here` nametag is non-sneaking opaque text (`Depth::TestAndWrite`):
                    // drawing in contiguous cached buffer order collapses up to hundreds of
                    // indirect commands into one instanced draw per glyph page, and uses
                    // `Blend::Opaque` on binary-alpha pages.
                    // SAFETY: shared quad index buffer covers 1 quad (6 indices); slot buffer
                    // holds cached 48-byte glyph records.
                    let name_fog_free = fog.colour[3] <= 0.0 || std::ptr::eq(name_fog, &Fog::NONE);
                    unsafe {
                        pass.bind_index_buffer(indices.0, indices.1);
                        pass.bind_vertex_buffer(slot.buf.raw(), 0);
                        let mut push =
                            model_push([lightmap, 0, 0, signs], name_fog, &view.view_projection);
                        for (i, &(tex, start, count)) in slot.runs.iter().enumerate() {
                            let pipeline = if self.pages.page_binary_alpha(tex) {
                                if name_fog_free {
                                    PipelineId::NameTagOpaqueNoFog
                                } else {
                                    PipelineId::NameTagOpaque
                                }
                            } else {
                                PipelineId::NameTag
                            };
                            let p: &[u8] = if i == 0 {
                                push[4..8].copy_from_slice(&tex.to_ne_bytes());
                                &push
                            } else {
                                pass.push_constants_at(4, &tex.to_ne_bytes());
                                &[]
                            };
                            pass.draw_indexed_instances(pipeline.index(), p, 6, 0, 0, start, count);
                            self.stats.draws += 1;
                        }
                    }
                } else {
                    let spans = &slot.entity_spans;
                    if Self::pack_indirect_glyph_groups(
                        frame_data,
                        (0..kept).map(|ri| spans[stable_pos[ri]]),
                        &mut cmds,
                        &mut tex_runs,
                        &mut groups,
                    ) {
                        // SAFETY: shared quad index buffer covers 1 quad (6 indices); slot buffer
                        // holds cached 48-byte glyph records; indirect commands are in `FrameData`.
                        unsafe {
                            pass.bind_index_buffer(indices.0, indices.1);
                            pass.bind_vertex_buffer(slot.buf.raw(), 0);
                            let mut push = model_push(
                                [lightmap, 0, 0, signs],
                                name_fog,
                                &view.view_projection,
                            );
                            for (i, &(tex, cmd_offset, cmd_count)) in groups.iter().enumerate() {
                                let p: &[u8] = if i == 0 {
                                    push[4..8].copy_from_slice(&tex.to_ne_bytes());
                                    &push
                                } else {
                                    pass.push_constants_at(4, &tex.to_ne_bytes());
                                    &[]
                                };
                                pass.draw_indexed_indirect(
                                    PipelineId::NameTag.index(),
                                    p,
                                    frame_data.buffer(),
                                    cmd_offset,
                                    cmd_count,
                                );
                                self.stats.draws += 1;
                            }
                        }
                    }
                }
            }
            if over > 0 {
                let clear = Fog {
                    colour: [0.0; 4],
                    ..*fog
                };
                if ids_exact && !slot.over_runs.is_empty() {
                    self.over = Some(DeferredTextDraw {
                        slot_idx,
                        push: model_push([lightmap, 0, 0, signs], &clear, &view.view_projection),
                        kind: DeferredTextKind::Flat,
                    });
                } else {
                    let spans = &slot.over_entity_spans;
                    let runs_ref = &self.name_runs;
                    if Self::pack_indirect_glyph_groups(
                        frame_data,
                        (0..kept)
                            .filter(|&ri| !runs_ref[ri].discrete())
                            .map(|ri| spans[over_stable_pos[ri]]),
                        &mut cmds,
                        &mut tex_runs,
                        &mut groups,
                    ) && !groups.is_empty()
                    {
                        let kind = if groups.len() == 1 {
                            let (tex, cmd_offset, cmd_count) = groups[0];
                            DeferredTextKind::IndirectSingle {
                                cmd_buf: frame_data.buffer(),
                                tex,
                                cmd_offset,
                                cmd_count,
                            }
                        } else {
                            DeferredTextKind::Indirect {
                                cmd_buf: frame_data.buffer(),
                                groups: groups.clone(),
                            }
                        };
                        self.over = Some(DeferredTextDraw {
                            slot_idx,
                            push: model_push(
                                [lightmap, 0, 0, signs],
                                &clear,
                                &view.view_projection,
                            ),
                            kind,
                        });
                    }
                }
            }
            self.indirect_cmds = cmds;
            self.glyph_tex_runs = tex_runs;
            self.glyph_groups = groups;
            self.glyph_stable = stable;
            self.glyph_stable_pos = stable_pos;
            self.glyph_over_pos = over_stable_pos;
            return;
        }
        let mut sign_records = bytes.as_chunks_mut::<SIGN_BYTES>().0.iter_mut();
        for run in &self.name_runs {
            let (block, sky) = run.light;
            let light = if run.discrete() {
                record_light(block, sky)
            } else {
                record_light(block.max(nametag::EMISSION), sky.max(nametag::EMISSION))
            };
            if let Some(record) = sign_records.next() {
                let xf = nametag::affine_from_basis(&name_basis, run.origin);
                write_sign_record(record, &xf, pack_sign_light(light, lightmap_rgb), 0);
            }
        }
        for run in self.name_runs.iter().filter(|r| !r.discrete()) {
            if let Some(record) = sign_records.next() {
                let xf = nametag::affine_from_basis(&name_basis, run.origin);
                write_sign_record(record, &xf, UNLIT, 0);
            }
        }
        let mut h1 = mix_u64(self.named_rev, total_glyphs as u64);
        let mut h2 = mix_u64(here, over);
        for t in textures {
            h1 = mix_u64(h1, u64::from(t));
        }
        if !any_obfuscated {
            for run in &self.name_runs {
                let tag = u64::from(run.slot)
                    | (u64::from(run.line) << 32)
                    | (u64::from(run.discrete()) << 40);
                let lens = u64::from(run.solid_len) | (u64::from(run.sheer_len) << 16);
                h1 = mix_u64(h1, tag);
                h2 = mix_u64(h2, lens);
            }
        }
        let key = if any_obfuscated {
            (0, 0, 0)
        } else {
            (h1 | 1, h2, total_glyphs as u32)
        };
        let Some(slot) = self
            .name_glyph_buf
            .ensure(&self.gpu, slot_idx, total_glyphs)
        else {
            return;
        };
        if any_obfuscated || slot.key != key {
            let bytes = slot.buf.as_mut_slice(total_glyphs * GLYPH_RECORD_BYTES);
            let mut out = bytes.as_chunks_mut::<GLYPH_RECORD_BYTES>().0.iter_mut();
            let page = |glyph: &[u32; GLYPH_WORDS]| textures[glyph[GLYPH_PAGE] as usize];
            slot.runs.clear();
            let mut here_idx = 0u32;
            for (n, run) in self.name_runs.iter().enumerate() {
                let g = self.named_arena[run.slot as usize].lines[usize::from(run.line)]
                    .as_ref()
                    .expect("name line present");
                let (glyphs, single) = if run.discrete() {
                    (&g.sheer, g.sheer_page)
                } else {
                    (&g.solid, g.solid_page)
                };
                let n = n as u32;
                if let Some(p) = single {
                    let tex = textures[p as usize];
                    let count = glyphs.len() as u32;
                    for (glyph, record) in glyphs.iter().zip(&mut out) {
                        write_glyph(record, glyph, n);
                    }
                    push_glyph_tex_span(&mut slot.runs, tex, here_idx, count);
                    here_idx += count;
                } else {
                    for (glyph, record) in glyphs.iter().zip(&mut out) {
                        let tex = page(glyph);
                        write_glyph(record, glyph, n);
                        push_glyph_tex_run(&mut slot.runs, tex, here_idx);
                        here_idx += 1;
                    }
                }
            }
            slot.over_runs.clear();
            let mut over_idx = here_idx;
            let seen_through = self.name_runs.iter().filter(|r| !r.discrete());
            for (number, run) in (kept as u32..).zip(seen_through) {
                let g = self.named_arena[run.slot as usize].lines[usize::from(run.line)]
                    .as_ref()
                    .expect("name line present");
                if let Some(p) = g.sheer_page {
                    let tex = textures[p as usize];
                    let count = g.sheer.len() as u32;
                    for (glyph, record) in g.sheer.iter().zip(&mut out) {
                        write_glyph(record, glyph, number);
                    }
                    push_glyph_tex_span(&mut slot.over_runs, tex, over_idx, count);
                    over_idx += count;
                } else {
                    for (glyph, record) in g.sheer.iter().zip(&mut out) {
                        let tex = page(glyph);
                        write_glyph(record, glyph, number);
                        push_glyph_tex_run(&mut slot.over_runs, tex, over_idx);
                        over_idx += 1;
                    }
                }
            }
            slot.key = key;
        }
        self.stats.names = kept as u32;
        self.stats.glyphs += (here + over) as u32;
        if !slot.runs.is_empty() {
            // SAFETY: shared quad index buffer covers 1 quad (6 indices); slot buffer holds
            // the frame's cached per-instance 48-byte glyph records.
            unsafe {
                pass.bind_index_buffer(indices.0, indices.1);
                pass.bind_vertex_buffer(slot.buf.raw(), 0);
                let mut push = model_push([lightmap, 0, 0, signs], name_fog, &view.view_projection);
                for (i, &(tex, start, count)) in slot.runs.iter().enumerate() {
                    let p: &[u8] = if i == 0 {
                        push[4..8].copy_from_slice(&tex.to_ne_bytes());
                        &push
                    } else {
                        pass.push_constants_at(4, &tex.to_ne_bytes());
                        &[]
                    };
                    pass.draw_indexed_instances(
                        PipelineId::NameTag.index(),
                        p,
                        6,
                        0,
                        0,
                        start,
                        count,
                    );
                    self.stats.draws += 1;
                }
            }
        }
        if !slot.over_runs.is_empty() {
            // No fog lies over what is seen through everything.
            let clear = Fog {
                colour: [0.0; 4],
                ..*fog
            };
            self.over = Some(DeferredTextDraw {
                slot_idx,
                push: model_push([lightmap, 0, 0, signs], &clear, &view.view_projection),
                kind: DeferredTextKind::Flat,
            });
        }
    }

    /// Draws the text that was gathered: the outlines, then the text over them.
    ///
    /// # Safety
    /// As [`Self::draw`].
    unsafe fn draw_signs(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        fog: &Fog,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
    ) {
        if self.runs.is_empty() {
            return;
        }
        let record = u64::from(GLYPH.bytes());
        let room = GLYPH_BYTES / record;
        let mut total_all = 0u64;
        let mut max_away = 0.0f64;
        for run in &self.runs {
            total_all += u64::from(run.glyph_len);
            if run.away > max_away {
                max_away = run.away;
            }
        }
        let (kept, glyphs) = if total_all <= room {
            // All signs fit: sort in a camera-invariant order (`outlined` first, then arena
            // slot & side) so the persistent instanced glyph buffer hits 100% across frames.
            if self.runs.len() > 1
                && !self.runs.windows(2).all(|w| {
                    (!w[0].outlined, w[0].slot, w[0].back) <= (!w[1].outlined, w[1].slot, w[1].back)
                })
            {
                self.runs
                    .sort_unstable_by_key(|r| (!r.outlined, r.slot, r.back));
            }
            (self.runs.len(), total_all)
        } else {
            // Overflow: keep the nearest signs, then place outlined ones first.
            self.runs.sort_unstable_by(|a, b| a.away.total_cmp(&b.away));
            let (mut kept, mut glyphs) = (0, 0u64);
            max_away = 0.0;
            for run in &self.runs {
                let count = u64::from(run.glyph_len);
                if glyphs + count > room {
                    break;
                }
                glyphs += count;
                if run.away > max_away {
                    max_away = run.away;
                }
                kept += 1;
            }
            self.stats.overflowed += (self.runs.len() - kept) as u64;
            self.runs.truncate(kept);
            self.runs.sort_by_key(|r| !r.outlined);
            (kept, glyphs)
        };
        if glyphs == 0 {
            return;
        }
        let sign_fog = if fog.colour[3] > 0.0 {
            let fog_start = fog.environmental[0].min(fog.render_distance[0]);
            if (max_away as f32).sqrt() + 2.0 < fog_start {
                &Fog::NONE
            } else {
                fog
            }
        } else {
            fog
        };
        let lightmap = lightmap.index();
        let slot_idx = frame_data.slot();
        let Some((signs, bytes)) = frame_data.alloc(kept as u32 * SIGN.words(), 4) else {
            return;
        };
        let lightmap_rgb = &self.lightmap_rgb;
        let textures = self.pages.textures();
        let mut any_obfuscated = false;
        let mut outlined = 0usize;
        let mut h1 = mix_u64(self.sign_rev, glyphs);
        let mut h2 = kept as u64;
        for t in textures {
            h1 = mix_u64(h1, u64::from(t));
        }
        for (run, record) in self.runs.iter().zip(bytes.as_chunks_mut::<SIGN_BYTES>().0) {
            write_sign(record, run, lightmap_rgb);
            if run.outlined {
                outlined += usize::from(run.glyph_len);
            }
            if run.obfuscated {
                any_obfuscated = true;
            } else if !any_obfuscated {
                let tag = u64::from(run.slot)
                    | (u64::from(run.back) << 32)
                    | (u64::from(run.outlined) << 33);
                h1 = mix_u64(h1, tag);
                h2 = mix_u64(h2, u64::from(run.glyph_len));
            }
        }
        h2 = mix_u64(h2, outlined as u64);
        let key = if any_obfuscated {
            (0, 0, 0)
        } else {
            (h1 | 1, h2, glyphs as u32)
        };
        let total_glyphs = glyphs as usize;
        let Some(slot) = self
            .sign_glyph_buf
            .ensure(&self.gpu, slot_idx, total_glyphs)
        else {
            return;
        };
        if any_obfuscated || slot.key != key {
            let bytes = slot.buf.as_mut_slice(total_glyphs * GLYPH_RECORD_BYTES);
            let mut records = bytes.as_chunks_mut::<GLYPH_RECORD_BYTES>().0.iter_mut();
            slot.runs.clear();
            let mut glyph_idx = 0u32;
            let sign_arena = &self.sign_arena;
            for (n, run) in self.runs.iter().enumerate() {
                let Some(side) = sign_arena
                    .get(run.slot as usize)
                    .and_then(|s| s.sides[usize::from(run.back)].as_deref())
                else {
                    continue;
                };
                if let Some(p) = side.single_page {
                    let tex = textures[p as usize];
                    let count = side.glyphs.len() as u32;
                    for (glyph, out) in side.glyphs.iter().zip(&mut records) {
                        write_glyph(out, glyph, n as u32);
                    }
                    push_glyph_tex_span(&mut slot.runs, tex, glyph_idx, count);
                    glyph_idx += count;
                } else {
                    for (glyph, out) in side.glyphs.iter().zip(&mut records) {
                        let tex = textures[glyph[GLYPH_PAGE] as usize];
                        write_glyph(out, glyph, n as u32);
                        push_glyph_tex_run(&mut slot.runs, tex, glyph_idx);
                        glyph_idx += 1;
                    }
                }
            }
            slot.key = key;
        }
        self.stats.texts = kept as u32;
        self.stats.glyphs = glyphs as u32;
        let sign_fog_free = fog.colour[3] <= 0.0 || std::ptr::eq(sign_fog, &Fog::NONE);
        // The text lies over the outlines: it is drawn nearer.
        // SAFETY: shared quad index buffer covers at least 8 quads (48 indices for outlines,
        // 6 indices for text); slot buffer holds the frame's cached per-instance 48-byte glyphs.
        unsafe {
            pass.bind_index_buffer(indices.0, indices.1);
            pass.bind_vertex_buffer(slot.buf.raw(), 0);
            let mut push = model_push([lightmap, 0, 0, signs], sign_fog, &view.view_projection);
            let mut last_tex: Option<u32> = None;
            if outlined > 0 {
                let outlined_u32 = outlined as u32;
                for &(tex, start, count) in &slot.runs {
                    if start >= outlined_u32 {
                        break;
                    }
                    let take = count.min(outlined_u32 - start);
                    let pipeline = match (self.pages.page_binary_alpha(tex), sign_fog_free) {
                        (true, true) => PipelineId::SignOutlineOpaqueNoFog,
                        (true, false) => PipelineId::SignOutlineOpaque,
                        (false, true) => PipelineId::SignOutlineNoFog,
                        (false, false) => PipelineId::SignOutline,
                    };
                    let p: &[u8] = match last_tex {
                        None => {
                            push[4..8].copy_from_slice(&tex.to_ne_bytes());
                            last_tex = Some(tex);
                            &push
                        }
                        Some(prev) if prev == tex => &[],
                        Some(_) => {
                            pass.push_constants_at(4, &tex.to_ne_bytes());
                            last_tex = Some(tex);
                            &[]
                        }
                    };
                    pass.draw_indexed_instances(pipeline.index(), p, 48, 0, 0, start, take);
                    self.stats.draws += 1;
                }
            }
            for &(tex, start, count) in &slot.runs {
                let pipeline = match (self.pages.page_binary_alpha(tex), sign_fog_free) {
                    (true, true) => PipelineId::SignTextOpaqueNoFog,
                    (true, false) => PipelineId::SignTextOpaque,
                    (false, true) => PipelineId::SignTextNoFog,
                    (false, false) => PipelineId::SignText,
                };
                let p: &[u8] = match last_tex {
                    None => {
                        push[4..8].copy_from_slice(&tex.to_ne_bytes());
                        last_tex = Some(tex);
                        &push
                    }
                    Some(prev) if prev == tex => &[],
                    Some(_) => {
                        pass.push_constants_at(4, &tex.to_ne_bytes());
                        last_tex = Some(tex);
                        &[]
                    }
                };
                pass.draw_indexed_instances(pipeline.index(), p, 6, 0, 0, start, count);
                self.stats.draws += 1;
            }
        }
    }
}

/// Appends glyph `index` with font page `tex` into a run list of consecutive same-texture
/// glyphs so `sign_vert.glsl` and `sign_text.frag` read a uniform texture per draw.
#[inline]
fn push_glyph_tex_run(runs: &mut Vec<(u32, u32, u32)>, tex: u32, index: u32) {
    push_glyph_tex_span(runs, tex, index, 1);
}

#[inline]
fn push_glyph_tex_span(runs: &mut Vec<(u32, u32, u32)>, tex: u32, index: u32, count: u32) {
    if count == 0 {
        return;
    }
    if let Some(last) = runs.last_mut()
        && last.0 == tex
        && last.1 + last.2 == index
    {
        last.2 += count;
    } else {
        runs.push((tex, index, count));
    }
}

/// Returns `Some(page)` if `glyphs` is non-empty and every glyph uses the same font page.
fn single_glyph_page(glyphs: &[[u32; GLYPH_WORDS]]) -> Option<u32> {
    let first = glyphs.first()?[GLYPH_PAGE];
    glyphs
        .iter()
        .all(|g| g[GLYPH_PAGE] == first)
        .then_some(first)
}

/// Builds vanilla's two angled first-person fire overlay quads
/// (`ScreenEffectRenderer.renderFire`) in camera-relative world space, scaled uniformly
/// towards the eye so they project identically to `z = -0.5` while depth-testing in front
/// of held items without clipping the near plane (`0.05`).
fn build_fire_quads(
    from_view: Affine,
    [u0, v0, u1, v1]: [f32; 4],
    fire_height: f32,
    fire_opacity: f32,
    texture: TextureId,
) -> [LitQuad; 2] {
    // Uniform scale around the eye preserves exact screen-space projection while keeping
    // all four corners at z in [-0.232, -0.162] (in front of held items, well past 0.05).
    const EYE_SCALE: f32 = 0.4;
    // Vanilla's `translate(±0.24, -0.3, 0)` at full height; Low Fire lowers it.
    let y = -0.3 - (1.0 - fire_height.clamp(0.0, 1.0)) * 0.45;
    // Truncated, so that 0.9 is vanilla's colour `-436207617` (`0xE5FFFFFF`).
    let alpha = (fire_opacity.clamp(0.0, 1.0) * 255.0) as u32;
    let colour = (alpha << 24) | 0x00FF_FFFF;
    let fullbright = record_light(15, 15) as u16;
    let local = [
        [-0.5, -0.5, -0.5],
        [0.5, -0.5, -0.5],
        [0.5, 0.5, -0.5],
        [-0.5, 0.5, -0.5],
    ];
    let uvs = [[u1, v1], [u0, v1], [u0, v0], [u1, v0]];
    [1.0f32, -1.0].map(|side| {
        let m = from_view
            .scale([EYE_SCALE; 3])
            .translate([side * 0.24, y, 0.0])
            .rotate_y((-side * 10.0).to_radians());
        LitQuad {
            corners: local.map(|p| m.point(p)),
            uvs,
            colours: [colour; 4],
            lights: [fullbright; 4],
            texture,
        }
    })
}

/// Whether a text with this transform is seen from its front, with the camera at the
/// origin.
fn faces_camera(transform: &Affine) -> bool {
    transform.0.iter().map(|row| -row[3] * row[2]).sum::<f32>() > 0.0
}

/// Lays out a side's text and makes its records.
fn lay_out(side: &mut Side, hanging: bool, font: &Font, pages: &mut GlyphPages, random: &mut u64) {
    let mut pick = |below: usize| next_random(random, below);
    let layout = sign::layout(&side.text, hanging, font, &mut pick);
    // What changes every frame does not wait for its pictures.
    (side.glyphs, side.newest) = sign::records(&layout.text, pages, font, layout.obfuscated);
    side.single_page = single_glyph_page(&side.glyphs);
    side.obfuscated = layout.obfuscated;
}

/// Lays out a line over a head and makes its records.
fn lay_out_name(
    glyphs: &mut NameGlyphs,
    offset: i32,
    font: &Font,
    pages: &mut GlyphPages,
    random: &mut u64,
    style: &nametag::NametagStyle,
) {
    let mut pick = |below: usize| next_random(random, below);
    let laid = nametag::layout(&glyphs.line, offset, font, &mut pick, style);
    // What changes every frame does not wait for its pictures.
    let (solid, a) = sign::records(&laid.solid, pages, font, laid.obfuscated);
    let (sheer, b) = sign::records(&laid.sheer, pages, font, laid.obfuscated);
    glyphs.solid_page = single_glyph_page(&solid);
    glyphs.sheer_page = single_glyph_page(&sheer);
    glyphs.solid = solid.into();
    glyphs.sheer = sheer.into();
    glyphs.newest = a.and(b);
    glyphs.obfuscated = laid.obfuscated;
}

/// Where a block entity is from the camera, and its light.
#[derive(Clone, Copy)]
struct Placed {
    origin: [f32; 3],
    light: u32,
}

/// Bytes of a sign's and a glyph's record.
const SIGN_BYTES: usize = SIGN.bytes() as usize;
const GLYPH_RECORD_BYTES: usize = GLYPH.bytes() as usize;

#[inline]
fn pack_light_rgb(light: u32, lightmap_rgb: &[u32; 256]) -> u32 {
    let block = ((light >> 4) & 0xF) as usize;
    let sky = ((light >> 12) & 0xF) as usize;
    let flags = (light >> 16) & 0xFF;
    lightmap_rgb[(sky << 4) | block] | (flags << 24)
}

#[inline]
fn pack_sign_light(light: u32, lightmap_rgb: &[u32; 256]) -> u32 {
    if (light & UNLIT) != 0 {
        UNLIT
    } else {
        pack_light_rgb(light, lightmap_rgb)
    }
}

fn write_sign(bytes: &mut [u8; SIGN_BYTES], run: &SignRun, lightmap_rgb: &[u32; 256]) {
    write_sign_record(
        bytes,
        &run.transform,
        pack_sign_light(run.light, lightmap_rgb),
        run.outline,
    );
}

/// A text's record: where it is, its light and the colour of what surrounds its glyphs.
/// Assembled on the stack and copied in one contiguous burst for WC/BAR frame buffers.
#[inline]
fn write_sign_record(bytes: &mut [u8; SIGN_BYTES], transform: &Affine, light: u32, outline: u32) {
    const _: () = {
        assert!(SIGN.offset("row_x") == 0);
        assert!(SIGN.offset("light") == 12);
        assert!(SIGN.offset("outline") == 13);
        assert!(SIGN_BYTES == 56);
    };
    let t = &transform.0;
    let words: [u32; 14] = [
        t[0][0].to_bits(),
        t[0][1].to_bits(),
        t[0][2].to_bits(),
        t[0][3].to_bits(),
        t[1][0].to_bits(),
        t[1][1].to_bits(),
        t[1][2].to_bits(),
        t[1][3].to_bits(),
        t[2][0].to_bits(),
        t[2][1].to_bits(),
        t[2][2].to_bits(),
        t[2][3].to_bits(),
        light,
        outline,
    ];
    #[cfg(target_endian = "little")]
    // SAFETY: `[u32; 14]` and `[u8; 56]` have identical size and native byte order.
    unsafe {
        std::ptr::copy_nonoverlapping(words.as_ptr().cast::<u8>(), bytes.as_mut_ptr(), SIGN_BYTES);
    }
    #[cfg(not(target_endian = "little"))]
    {
        let mut buf = [0u8; SIGN_BYTES];
        for (dst, w) in buf.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *dst = w.to_ne_bytes();
        }
        *bytes = buf;
    }
}

/// Writes a 56-byte `SIGN` record by patching `(origin, light)` into a pre-packed billboard
/// basis template (`outline == 0`), avoiding repeated 3×3 basis packing across hundreds of names.
#[inline]
fn write_sign_record_template(
    bytes: &mut [u8; SIGN_BYTES],
    template: &mut [u32; 14],
    origin: [f32; 3],
    light: u32,
) {
    template[3] = origin[0].to_bits();
    template[7] = origin[1].to_bits();
    template[11] = origin[2].to_bits();
    template[12] = light;
    #[cfg(target_endian = "little")]
    // SAFETY: `[u32; 14]` and `[u8; 56]` have identical size and native byte order.
    unsafe {
        std::ptr::copy_nonoverlapping(
            template.as_ptr().cast::<u8>(),
            bytes.as_mut_ptr(),
            SIGN_BYTES,
        );
    }
    #[cfg(not(target_endian = "little"))]
    {
        let mut buf = [0u8; SIGN_BYTES];
        for (dst, w) in buf.as_chunks_mut::<4>().0.iter_mut().zip(*template) {
            *dst = w.to_ne_bytes();
        }
        *bytes = buf;
    }
}

/// Bytes of the record of a shadow's piece.
const SHADOW_BYTES: usize = SHADOW.bytes() as usize;

#[inline]
fn write_shadow(bytes: &mut [u8; SHADOW_BYTES], s: &ShadowRun) {
    const _: () = {
        assert!(SHADOW.offset("origin") == 0);
        assert!(SHADOW.offset("radius") == 3);
        assert!(SHADOW.offset("box") == 4);
        assert!(SHADOW.offset("height") == 8);
        assert!(SHADOW.offset("alpha") == 9);
        assert!(SHADOW_BYTES == 40);
    };
    let words: [u32; 10] = [
        s.origin[0].to_bits(),
        s.origin[1].to_bits(),
        s.origin[2].to_bits(),
        s.radius.to_bits(),
        s.piece.edges[0].to_bits(),
        s.piece.edges[1].to_bits(),
        s.piece.edges[2].to_bits(),
        s.piece.edges[3].to_bits(),
        s.piece.height.to_bits(),
        s.piece.alpha.to_bits(),
    ];
    #[cfg(target_endian = "little")]
    // SAFETY: `[u32; 10]` and `[u8; 40]` have identical size and native byte order.
    unsafe {
        std::ptr::copy_nonoverlapping(
            words.as_ptr().cast::<u8>(),
            bytes.as_mut_ptr(),
            SHADOW_BYTES,
        );
    }
    #[cfg(not(target_endian = "little"))]
    {
        let mut buf = [0u8; SHADOW_BYTES];
        for (dst, w) in buf.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *dst = w.to_ne_bytes();
        }
        *bytes = buf;
    }
}

#[inline]
fn write_glyph(bytes: &mut [u8; GLYPH_RECORD_BYTES], record: &[u32; GLYPH_WORDS], sign: u32) {
    const SIGN_NUMBER: usize = GLYPH.offset("sign") as usize;
    let mut words = *record;
    words[SIGN_NUMBER] = sign;
    #[cfg(target_endian = "little")]
    // SAFETY: `[u32; GLYPH_WORDS]` and `[u8; GLYPH_RECORD_BYTES]` have identical size and byte order.
    unsafe {
        std::ptr::copy_nonoverlapping(
            words.as_ptr().cast::<u8>(),
            bytes.as_mut_ptr(),
            GLYPH_RECORD_BYTES,
        );
    }
    #[cfg(not(target_endian = "little"))]
    {
        let mut buf = [0u8; GLYPH_RECORD_BYTES];
        for (out, word) in buf.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *out = word.to_ne_bytes();
        }
        *bytes = buf;
    }
}

/// The word of a glyph's record that holds its page's number until it is written into a
/// GPU vertex buffer ([`sign::records`]).
const GLYPH_PAGE: usize = GLYPH.offset("sign") as usize;

/// Bytes of one part's record.
const PART_BYTES: usize = MODEL_PART.bytes() as usize;
const LIT_QUAD_BYTES: usize = LIT_QUAD.bytes() as usize;
const LINE_BYTES: usize = LINE.bytes() as usize;
/// Bit 19 of `MODEL_PART.light`: `overlay >> 8` holds a packed 12+12-bit UV scroll offset.
const LIGHT_UV_SCROLL: u32 = 1 << 19;

fn write_lit_quad(bytes: &mut [u8], q: &LitQuad) {
    let mut put = |word: usize, value: [u8; 4]| {
        bytes[word * 4..word * 4 + 4].copy_from_slice(&value);
    };
    let pos = LIT_QUAD.offset("a") as usize;
    for (ci, corner) in q.corners.iter().enumerate() {
        for (ai, c) in corner.iter().enumerate() {
            put(pos + ci * 3 + ai, c.to_ne_bytes());
        }
    }
    let uvs = LIT_QUAD.offset("uv_a") as usize;
    for (ci, uv) in q.uvs.iter().enumerate() {
        put(uvs + ci * 2, uv[0].to_ne_bytes());
        put(uvs + ci * 2 + 1, uv[1].to_ne_bytes());
    }
    let cols = LIT_QUAD.offset("col_a") as usize;
    for (ci, col) in q.colours.iter().enumerate() {
        put(cols + ci, col.to_ne_bytes());
    }
    let ab = u32::from(q.lights[0]) | (u32::from(q.lights[1]) << 16);
    let cd = u32::from(q.lights[2]) | (u32::from(q.lights[3]) << 16);
    put(LIT_QUAD.offset("light_ab") as usize, ab.to_ne_bytes());
    put(LIT_QUAD.offset("light_cd") as usize, cd.to_ne_bytes());
    put(
        LIT_QUAD.offset("texture") as usize,
        q.texture.index().to_ne_bytes(),
    );
}

fn write_world_line(bytes: &mut [u8], l: &WorldLine) {
    let mut put = |word: usize, value: [u8; 4]| {
        bytes[word * 4..word * 4 + 4].copy_from_slice(&value);
    };
    let from = LINE.offset("from") as usize;
    for (i, c) in l.from.iter().enumerate() {
        put(from + i, c.to_ne_bytes());
    }
    put(LINE.offset("width") as usize, l.width.to_ne_bytes());
    let to = LINE.offset("to") as usize;
    for (i, c) in l.to.iter().enumerate() {
        put(to + i, c.to_ne_bytes());
    }
    put(LINE.offset("colour") as usize, l.colour.to_ne_bytes());
}

/// The record of a glint: its picture, its strength and where the picture is read
/// (`decal`: by the corners' places in the model, so large; 0: by their texture
/// coordinates).
fn write_glint(
    bytes: &mut [u8],
    picture: TextureId,
    strength: f32,
    (row_u, row_v): ([f32; 3], [f32; 3]),
    decal: f32,
) {
    let mut put = |field: &str, words: &[[u8; 4]]| {
        let at = GLINT.offset(field) as usize * 4;
        for (i, w) in words.iter().enumerate() {
            bytes[at + i * 4..at + i * 4 + 4].copy_from_slice(w);
        }
    };
    put("texture", &[picture.index().to_ne_bytes()]);
    put("strength", &[strength.to_ne_bytes()]);
    put("row_u", &row_u.map(f32::to_ne_bytes));
    put("row_v", &row_v.map(f32::to_ne_bytes));
    put("decal", &[decal.to_ne_bytes()]);
}

/// A part's record; `glints` are the word offsets of the records of the glints
/// ([`GLINTS`]), 0 for one that is not there. Packed on the stack and copied in one
/// contiguous 64-byte write so WC/BAR buffers burst a full cache line.
#[inline]
fn write_part(
    bytes: &mut [u8; PART_BYTES],
    i: &Instance,
    glints: [u32; GLINTS.len()],
    lightmap_rgb: &[u32; 256],
) {
    const ROWS: usize = MODEL_PART.offset("row_x") as usize;
    const OVERLAY: usize = MODEL_PART.offset("overlay") as usize;
    const LIGHT: usize = MODEL_PART.offset("light") as usize;
    const COLOUR: usize = MODEL_PART.offset("colour") as usize;
    const TEXTURE: usize = MODEL_PART.offset("texture") as usize;
    const _: () = {
        assert!(ROWS == 0);
        assert!(LIGHT == 12);
        assert!(COLOUR == 13);
        assert!(TEXTURE == 14);
        assert!(OVERLAY == 15);
        assert!(PART_BYTES == 64);
    };
    let (raw_light, overlay_hi) = if let Some(bits) = i.glint.scroll_bits() {
        (i.light | LIGHT_UV_SCROLL, bits)
    } else {
        (i.light, i.glint.record().map_or(0, |n| glints[n]))
    };
    let light = pack_light_rgb(raw_light, lightmap_rgb);
    let t = &i.transform.0;
    let words: [u32; 16] = [
        t[0][0].to_bits(),
        t[0][1].to_bits(),
        t[0][2].to_bits(),
        t[0][3].to_bits(),
        t[1][0].to_bits(),
        t[1][1].to_bits(),
        t[1][2].to_bits(),
        t[1][3].to_bits(),
        t[2][0].to_bits(),
        t[2][1].to_bits(),
        t[2][2].to_bits(),
        t[2][3].to_bits(),
        light,
        i.colour,
        i.texture.index(),
        u32::from(i.hurt) | overlay_hi << 8,
    ];
    #[cfg(target_endian = "little")]
    // SAFETY: `[u32; 16]` and `[u8; 64]` have identical size (64 bytes) and native byte order.
    unsafe {
        std::ptr::copy_nonoverlapping(words.as_ptr().cast::<u8>(), bytes.as_mut_ptr(), PART_BYTES);
    }
    #[cfg(not(target_endian = "little"))]
    {
        let mut buf = [0u8; PART_BYTES];
        for (dst, w) in buf.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *dst = w.to_ne_bytes();
        }
        *bytes = buf;
    }
}

/// Packs a `MODEL_PART` record from raw fields in one contiguous 64-byte write (bursting
/// a full cache line into WC/BAR `FrameData`).
#[inline]
fn write_part_raw(
    bytes: &mut [u8; PART_BYTES],
    t: &[[f32; 4]; 3],
    light: u32,
    colour: u32,
    texture: u32,
    overlay: u32,
) {
    #[cfg(target_endian = "little")]
    {
        #[repr(C)]
        struct RawModelPart {
            m: [[f32; 4]; 3],
            meta: [u32; 4],
        }
        const _: () = assert!(std::mem::size_of::<RawModelPart>() == PART_BYTES);
        let raw = RawModelPart {
            m: *t,
            meta: [light, colour, texture, overlay],
        };
        // SAFETY: `RawModelPart` is `#[repr(C)]`, 64 bytes with no padding, native little-endian.
        unsafe {
            std::ptr::copy_nonoverlapping(
                (&raw as *const RawModelPart).cast::<u8>(),
                bytes.as_mut_ptr(),
                PART_BYTES,
            );
        }
    }
    #[cfg(not(target_endian = "little"))]
    {
        let words: [u32; 16] = [
            t[0][0].to_bits(),
            t[0][1].to_bits(),
            t[0][2].to_bits(),
            t[0][3].to_bits(),
            t[1][0].to_bits(),
            t[1][1].to_bits(),
            t[1][2].to_bits(),
            t[1][3].to_bits(),
            t[2][0].to_bits(),
            t[2][1].to_bits(),
            t[2][2].to_bits(),
            t[2][3].to_bits(),
            light,
            colour,
            texture,
            overlay,
        ];
        let mut buf = [0u8; PART_BYTES];
        for (dst, w) in buf.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *dst = w.to_ne_bytes();
        }
        *bytes = buf;
    }
}

/// Specialization of [`write_part`] when no instance in the frame uses a glint record.
#[inline]
fn write_part_prepacked(bytes: &mut [u8; PART_BYTES], i: &Instance, light: u32, overlay_hi: u32) {
    write_part_raw(
        bytes,
        &i.transform.0,
        light,
        i.colour,
        i.texture.index(),
        u32::from(i.hurt) | (overlay_hi << 8),
    );
}

/// The push constants of a frame's models, or of its signs' text: the four words the
/// vertex stage reads, the fog, and the camera's view-projection matrix.
pub(crate) fn model_push(
    words: [u32; 4],
    fog: &Fog,
    view_projection: &[f32; 16],
) -> [u8; MODEL_PUSH_BYTES] {
    let mut push = [0u8; MODEL_PUSH_BYTES];
    let mut put = |at: usize, word: [u8; 4]| push[at..at + 4].copy_from_slice(&word);
    for (i, word) in words.into_iter().enumerate() {
        put(i * 4, word.to_ne_bytes());
    }
    for (i, c) in fog.colour.iter().enumerate() {
        put(PUSH_FOG_COLOUR + i * 4, c.to_ne_bytes());
    }
    let [environmental, render_distance] = fog.lines();
    for i in 0..2 {
        put(
            PUSH_FOG_ENVIRONMENTAL + i * 4,
            environmental[i].to_ne_bytes(),
        );
        put(
            PUSH_FOG_RENDER_DISTANCE + i * 4,
            render_distance[i].to_ne_bytes(),
        );
    }
    for (i, c) in view_projection.iter().enumerate() {
        put(PUSH_VIEW_PROJECTION + i * 4, c.to_ne_bytes());
    }
    push
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On the fixed texture table a chest's or a shulker box's picture is asked for by
    /// its path and put by it when it is made: it must come back to where it was missed,
    /// or its block is never drawn. Every picture the other tables make at once is one
    /// that some place asks for.
    #[test]
    fn a_picture_made_on_demand_is_put_where_it_was_asked_for() {
        for chest in CHESTS {
            for row in 0..2 {
                for half in 0..HALVES.len() {
                    let path = chest_picture_path(chest, row, half);
                    assert!(
                        chest_picture_places(&path).contains(&(chest_index(chest), row, half)),
                        "{path}"
                    );
                }
            }
        }
        for i in 0..=DYES.len() {
            assert_eq!(shulker_picture_place(&shulker_picture_path(i)), Some(i));
        }
        assert!(chest_picture_places("chest/normal_lef").is_empty());
        assert_eq!(shulker_picture_place("shulker/shulker_"), None);
        assert_eq!(shulker_picture_place("shulker/spark"), None);
        for path in eager_texture_paths() {
            let asked = !chest_picture_places(&path).is_empty()
                || shulker_picture_place(&path).is_some()
                || SKULLS.iter().any(|&s| skull_texture(s) == path)
                || (0..DEFAULT_SKINS).any(|i| default_path(i) == path)
                || path == "banner/banner_base"
                || path == "banner/base";
            assert!(
                asked,
                "{path}: made at once elsewhere, never asked for here"
            );
        }
    }

    /// Through a spyglass, in first person only, glowing text keeps its outline at any
    /// distance (AbstractSignRenderer.java:90).
    #[test]
    fn a_spyglass_shows_glowing_texts_outline_from_afar() {
        let mut frame = Frame::new(
            std::time::Instant::now(),
            Arc::new(ruthenium_sim::environment::Environment::default()),
            Arc::from("minecraft:overworld"),
        );
        let far = 17.0 * 17.0;
        assert!(scope_sign_outline_visible(15.0 * 15.0, &frame));
        assert!(!scope_sign_outline_visible(far, &frame));
        frame.player.first_person.scoping = true;
        assert!(scope_sign_outline_visible(far, &frame));
        frame.hud.first_person = false;
        assert!(!scope_sign_outline_visible(far, &frame));
    }

    #[test]
    fn a_faint_item_is_blended_at_its_strength() {
        let part = |layer, colour| Instance {
            batch: (layer, 0, 0),
            quads: 1,
            transform: Affine::IDENTITY,
            light: 0,
            colour,
            texture: TextureId::MISSING,
            hurt: false,
            glint: Glint::None,
            source: 0,
        };
        let mut parts = [
            part(SOLID, 0xFF20_4060),
            part(CUTOUT, 0x80FF_FFFF),
            part(CUTOUT_FACES, 0xFFFF_FFFF),
            part(SKIN, 0xFFFF_FFFF),
            part(ITEM_SORTED, 0xFFFF_FFFF),
        ];
        extra_items_fade(&mut parts, 0.4);
        let got: Vec<(u8, u32)> = parts.iter().map(|p| (p.batch.0, p.colour)).collect();
        assert_eq!(
            got,
            [
                (ITEM_SORTED, 0x6620_4060),
                (ITEM_SORTED, 0x33FF_FFFF),
                (SKIN_SORTED, 0x66FF_FFFF),
                (SKIN_SORTED, 0x66FF_FFFF),
                (ITEM_SORTED, 0x66FF_FFFF),
            ]
        );
    }

    #[test]
    fn the_models_fog_is_pushed_as_lines() {
        let fog = Fog {
            colour: [0.1, 0.2, 0.3, 1.0],
            environmental: [4.0, 5.0],
            render_distance: [6.0, 8.0],
            sky_end: 0.0,
        };
        let vp = [0.0f32; 16];
        let push = model_push([1, 2, 3, 4], &fog, &vp);
        let float = |at: usize| f32::from_ne_bytes(push[at..at + 4].try_into().unwrap());
        assert_eq!(push[12..16], 4u32.to_ne_bytes());
        assert_eq!(
            [float(16), float(20), float(24), float(28)],
            [0.1, 0.2, 0.3, 1.0]
        );
        // From 4 to 5 blocks, and from 6 to 8: fog.glsl's scale and bias.
        assert_eq!([float(32), float(36)], [1.0, -4.0]);
        assert_eq!([float(40), float(44)], [0.5, -3.0]);
        // No fog leaves every pixel as it is.
        let none = model_push([0; 4], &Fog::NONE, &vp);
        assert!(none[32..48].iter().all(|&b| b == 0));
    }

    /// What is written with `style`: a glyph five wide from its line's top and eight high,
    /// with its picture there, and what follows it.
    fn written(style: Style, color: u32, shadow: bool, scale: f32, letters: usize) -> Vec<Quad> {
        let mut pen = Pen {
            at: [100.0, 50.0],
            scale,
            x: 0.0,
            color,
            shadow,
            before: None,
            bars: Vec::new(),
        };
        let mut out = Vec::new();
        for _ in 0..letters {
            pen.put(
                &Glyph::MISSING,
                style,
                Some((9, [0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 1.0, 1.0])),
                &mut out,
            );
        }
        out.append(&mut pen.bars);
        out
    }

    fn places(quads: &[Quad]) -> Vec<([f32; 4], u32)> {
        quads.iter().map(|q| (q.rect, q.color)).collect()
    }

    const RED: u32 = 0xFFFF_0000;
    const DARK_RED: u32 = 0xFF3F_0000;

    #[test]
    fn a_huds_glyphs_stand_over_their_shadows() {
        let plain = Style::default();
        let q = written(plain, RED, true, 1.0, 2);
        assert_eq!(
            places(&q),
            [
                ([101.0, 51.0, 106.0, 59.0], DARK_RED),
                ([100.0, 50.0, 105.0, 58.0], RED),
                ([107.0, 51.0, 112.0, 59.0], DARK_RED),
                ([106.0, 50.0, 111.0, 58.0], RED),
            ]
        );
        assert!(q.iter().all(|q| q.slant == [0.0; 2] && q.texture == 9));
        // As much larger as the text is, all of it.
        let q = written(plain, RED, false, 4.0, 2);
        assert_eq!(
            places(&q),
            [
                ([100.0, 50.0, 120.0, 82.0], RED),
                ([124.0, 50.0, 144.0, 82.0], RED),
            ]
        );
        // A style's colour takes the text's alpha; its own shadow shows either way.
        let coloured = Style {
            color: Some(0x00FF00),
            shadow: Some(0x8000_00FF),
            ..plain
        };
        let q = written(coloured, 0x8000_0000, false, 1.0, 1);
        assert_eq!([q[0].color, q[1].color], [0x4000_00FF, 0x8000_FF00]);
        let q = written(coloured, 0xFF00_0000, true, 1.0, 1);
        assert_eq!(q[0].color, 0x8000_00FF);
        let none = Style {
            shadow: Some(0),
            ..plain
        };
        assert_eq!(written(none, RED, true, 1.0, 1).len(), 1);
        // Less than a tenth is not seen.
        assert_eq!(written(plain, 0x1AFF_FFFF, true, 1.0, 1).len(), 2);
        assert!(written(plain, 0x19FF_FFFF, true, 1.0, 1).is_empty());
    }

    #[test]
    fn a_text_is_cut_to_its_rectangle_and_nothing_before_it() {
        let mut q = written(Style::default(), RED, false, 1.0, 3);
        let all = places(&q);
        assert_eq!(all[0].0, [100.0, 50.0, 105.0, 58.0]);
        // The first is before the text; of the text's two, one is cut and one outside.
        cut_from(&mut q, 1, [108, 0, 111, 100]);
        assert_eq!(places(&q), [all[0], ([108.0, 50.0, 111.0, 58.0], RED)]);
    }

    #[test]
    fn a_huds_bold_glyphs_are_drawn_twice_and_slanted_ones_lean() {
        let bold = Style {
            bold: true,
            italic: true,
            ..Style::default()
        };
        let q = written(bold, RED, true, 2.0, 2);
        assert_eq!(q.len(), 8);
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
        // Both shadows, then both copies, a tenth larger on every side.
        assert!(near(q[0].rect, [101.8, 51.8, 112.2, 68.2]), "{:?}", q[0]);
        assert!(near(q[1].rect, [103.8, 51.8, 114.2, 68.2]));
        assert!(near(q[2].rect, [99.8, 49.8, 110.2, 66.2]));
        assert!(near(q[3].rect, [101.8, 49.8, 112.2, 66.2]));
        // The next is seven on: bold is one wider.
        assert!(near(q[6].rect, [113.8, 49.8, 124.2, 66.2]));
        let colours: Vec<u32> = q[..4].iter().map(|q| q.color).collect();
        assert_eq!(colours, [DARK_RED, DARK_RED, RED, RED]);
        // One to the right at the top, as far to the left at the bottom: twice as large.
        assert!(q.iter().all(|q| q.slant == [2.0, -2.0]));
    }

    #[test]
    fn a_huds_lines_lie_over_all_that_was_written() {
        let lined = Style {
            underlined: true,
            strikethrough: true,
            ..Style::default()
        };
        let q = written(lined, RED, true, 1.0, 2);
        assert_eq!(q.len(), 4 + 8);
        assert!(q[4..].iter().all(|q| q.texture == NO_TEXTURE));
        // The first begins a little before its glyph; each over its shadow.
        assert_eq!(
            places(&q[4..8]),
            [
                ([100.0, 54.5, 107.0, 55.5], DARK_RED),
                ([99.0, 53.5, 106.0, 54.5], RED),
                ([100.0, 59.0, 107.0, 60.0], DARK_RED),
                ([99.0, 58.0, 106.0, 59.0], RED),
            ]
        );
        assert_eq!(q[9].rect, [106.0, 53.5, 112.0, 54.5]);
    }

    #[test]
    fn faces_are_cut_out_of_skins() {
        let face = |hat, flipped| HudFace {
            skin: Arc::new(SkinSource::Player {
                id: 0,
                textures: None,
            }),
            x: 10.0,
            y: 20.0,
            size: 8.0,
            hat,
            flipped,
            at: 0,
            color: 0x80FF_FFFF,
        };
        let q: Vec<Quad> = face_quads(&face(true, false), TextureId::MISSING).collect();
        assert_eq!(q.len(), 2);
        // (Tinted as the face says: the spectator menu's fade them.)
        assert!(q.iter().all(|q| q.rect == [10.0, 20.0, 18.0, 28.0]
            && q.texture == 0
            && q.color == 0x80FF_FFFF));
        assert_eq!(q[0].uv, [0.125, 0.125, 0.25, 0.25]);
        assert_eq!(q[1].uv, [0.625, 0.125, 0.75, 0.25]);
        let q: Vec<Quad> = face_quads(&face(false, true), TextureId::MISSING).collect();
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].uv, [0.125, 0.25, 0.25, 0.125]);
        // A skin that is a cell of a page (the third of its second row): the face is
        // read in the cell, from the page's slot.
        let cell = TextureId::MISSING.cell(10, false);
        let q: Vec<Quad> = face_quads(&face(false, false), cell).collect();
        assert_eq!(q[0].texture, 0);
        assert_eq!(q[0].uv, [0.265625, 0.140625, 0.28125, 0.15625]);
    }

    #[test]
    fn texts_and_faces_are_drawn_between_the_huds_quads() {
        let mut layout = HudLayout::new();
        for x in 0..3 {
            layout.over.fill(x, 0, x + 1, 1, 0xFF00_0000);
        }
        let face = |at| HudFace {
            skin: Arc::new(SkinSource::Player {
                id: 0,
                textures: None,
            }),
            x: 0.0,
            y: 0.0,
            size: 8.0,
            hat: false,
            flipped: false,
            at,
            color: 0xFFFF_FFFF,
        };
        layout.faces = vec![face(0), face(2), face(3)];
        let mut out = Vec::new();
        let mut at = Vec::new();
        weave(&layout, false, &mut out, |piece, out| {
            assert!(matches!(piece, Woven::Face(_)));
            at.push(out.len());
        });
        assert_eq!((at, out.len()), (vec![0, 2, 3], 3));
        // Under the items: the quads there alone, the faces being over them.
        layout.under.fill(0, 0, 1, 1, 0xFF00_0000);
        out.clear();
        weave(&layout, true, &mut out, |_, _| panic!());
        assert_eq!(out.len(), 1);
        // Nothing between them: the quads alone.
        layout.faces.clear();
        out.clear();
        weave(&layout, false, &mut out, |_, _| panic!());
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn a_texts_shadow_is_a_quarter_as_bright() {
        assert_eq!(shadow_colour(0xFFFF_FFFF), 0xFF3F_3F3F);
        assert_eq!(shadow_colour(0x80FF_8004), 0x803F_2001);
        assert_eq!(shadow_colour(0xFF00_0000), 0xFF00_0000);
    }

    #[test]
    fn colours_and_lights_are_packed_as_the_shader_unpacks_them() {
        // Orange: red first, in the low byte.
        assert_eq!(
            record_colour(0xF9801D).to_le_bytes(),
            [0xF9, 0x80, 0x1D, 0xFF]
        );
        assert_eq!(record_light(15, 7) & 0xFF, 240);
        assert_eq!(record_light(15, 7) >> 8, 112);
    }

    #[test]
    fn a_part_is_written_where_the_shader_reads_it() {
        let i = Instance {
            batch: (SOLID, 0, 0),
            quads: 1,
            transform: Affine(std::array::from_fn(|r| {
                std::array::from_fn(|c| (r * 4 + c) as f32)
            })),
            light: 0x70F0,
            colour: 0xFF12_3456,
            texture: TextureId::MISSING,
            hurt: true,
            glint: Glint::Item,
            source: 0,
        };
        let mut lm = [0u32; 256];
        lm[(7 << 4) | 15] = 0x00AB_CDEF;
        let mut bytes = [0xAAu8; PART_BYTES];
        write_part(&mut bytes, &i, [5, 9, 11, 13, 17, 19, 23], &lm);
        let word = |n: usize| u32::from_ne_bytes(bytes[n * 4..n * 4 + 4].try_into().unwrap());
        for n in 0..12 {
            assert_eq!(f32::from_bits(word(n)), n as f32);
        }
        assert_eq!((word(12), word(13)), (0x00AB_CDEF, 0xFF12_3456));
        assert_eq!(word(14), TextureId::MISSING.index());
        // Hurt, and under the glint of items.
        assert_eq!(word(15), 1 | 9 << 8);
        // Each glint names its own record; none names none.
        let overlay = |glint| {
            let mut bytes = [0u8; PART_BYTES];
            write_part(
                &mut bytes,
                &Instance { glint, ..i },
                [5, 9, 11, 13, 17, 19, 23],
                &lm,
            );
            u32::from_ne_bytes(bytes[60..64].try_into().unwrap()) >> 8
        };
        let all = [
            Glint::None,
            Glint::Armour,
            Glint::Entity,
            Glint::SpecialGui,
            Glint::SpecialNear,
            Glint::Special,
            Glint::Shield,
        ];
        assert_eq!(all.map(overlay), [0, 5, 11, 13, 17, 19, 23]);
    }

    #[test]
    fn a_sign_and_its_glyphs_are_written_where_the_shader_reads_them() {
        let run = SignRun {
            slot: 0,
            back: false,
            outlined: false,
            obfuscated: false,
            glyph_len: 0,
            outline: 0xFF01_0203,
            transform: Affine(std::array::from_fn(|r| {
                std::array::from_fn(|c| (r * 4 + c) as f32)
            })),
            light: 0x70F0,
            away: 0.0,
        };
        let mut lm = [0u32; 256];
        lm[(7 << 4) | 15] = 0x0011_2233;
        let mut bytes = [0xAAu8; SIGN_BYTES];
        write_sign(&mut bytes, &run, &lm);
        let word = |b: &[u8], n: usize| u32::from_ne_bytes(b[n * 4..n * 4 + 4].try_into().unwrap());
        for n in 0..12 {
            assert_eq!(f32::from_bits(word(&bytes, n)), n as f32);
        }
        assert_eq!(
            (word(&bytes, 12), word(&bytes, 13)),
            (0x0011_2233, 0xFF01_0203)
        );
        // The sign's number replaces the staged page index in word 11.
        let record: [u32; GLYPH_WORDS] = std::array::from_fn(|i| i as u32);
        let mut out = [0xAAu8; GLYPH_RECORD_BYTES];
        write_glyph(&mut out, &record, 77);
        for n in 0..11 {
            assert_eq!(word(&out, n), n as u32);
        }
        assert_eq!(word(&out, 11), 77);
    }

    #[test]
    fn an_item_is_placed_in_a_hand_as_its_model_says() {
        let transform = ItemTransform {
            rotation: [0.0, -90.0, 55.0],
            translation: [0.25, 0.5, 0.0],
            scale: [2.0; 3],
        };
        let hand = Affine::IDENTITY;
        // Without a say: about its middle only.
        assert_eq!(place_item(hand, None, false).point([0.5; 3]), [0.0; 3]);
        // Its middle goes where it is moved to, whatever its turn and size.
        let right = place_item(hand, Some(transform), false);
        let left = place_item(hand, Some(transform), true);
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5);
        assert!(close(right.point([0.5; 3]), [0.25, 0.5, 0.0]));
        assert!(close(left.point([0.5; 3]), [-0.25, 0.5, 0.0]));
        // A left hand's is the right hand's seen in a mirror: a point of the model on
        // the other side of its middle lands across.
        let (p, mirrored) = ([0.75, 0.25, 0.625], [0.25, 0.25, 0.625]);
        let (r, l) = (right.point(p), left.point(mirrored));
        assert!(close(l, [-r[0], r[1], r[2]]), "{r:?} {l:?}");
        // Turned about its middle and twice as large: a quarter turn about y takes what
        // lies along the model's x to z.
        let turned = ItemTransform {
            rotation: [0.0, -90.0, 0.0],
            ..transform
        };
        let along_x = place_item(hand, Some(turned), false).point([1.0, 0.5, 0.5]);
        assert!(close(along_x, [0.25, 0.5, 1.0]), "{along_x:?}");
    }

    #[test]
    fn tints_colour_by_the_stack() {
        let tints = [
            Tint::Constant(1),
            Tint::Dye(2),
            Tint::Potion(3),
            Tint::Default(4),
            Tint::Custom(1, 5),
            Tint::Firework(6),
        ];
        let plain = Components::default();
        let colours = |c: &Components| [-1, 0, 1, 2, 3, 6].map(|i| tint_colour(&tints, i, c));
        assert_eq!(colours(&plain), [0xFF_FFFF, 1, 2, 3, 4, 0xFF_FFFF]);
        let own = |c: &Components| [4, 5].map(|i| tint_colour(&tints, i, c));
        assert_eq!(own(&plain), [5, 6]);
        let custom = Components {
            custom_model_data: Some(Arc::new(ruthenium_sim::item::CustomModelData {
                colors: vec![9, -1],
                ..Default::default()
            })),
            firework_color: Some(7),
            ..Components::default()
        };
        assert_eq!(own(&custom), [0xFF_FFFF, 7]);
        let dyed = Components {
            dyed_color: Some(0x12_3456),
            potion_color: Some(0x65_4321),
            ..Components::default()
        };
        assert_eq!(
            colours(&dyed),
            [0xFF_FFFF, 1, 0x12_3456, 0x65_4321, 4, 0xFF_FFFF]
        );
    }

    #[test]
    fn an_items_model_is_written_as_the_models_are() {
        let mesh = ItemMesh {
            quads: vec![ruthenium_assets::item::ItemQuad {
                positions: [
                    [0.0, 1.0, 2.0],
                    [3.0, 4.0, 5.0],
                    [6.0, 7.0, 8.0],
                    [9.0, 10.0, 11.0],
                ],
                uvs: [[0.25, 0.5], [0.75, 1.0], [0.0, 0.0], [1.0, 1.0]],
                direction: 0,
            }],
            ..ItemMesh::default()
        };
        let bytes = item_vertices(&mesh);
        assert_eq!(bytes.len(), 4 * VERTEX_BYTES);
        let second = &bytes[VERTEX_BYTES..2 * VERTEX_BYTES];
        let float = |n: usize| f32::from_le_bytes(second[n * 4..n * 4 + 4].try_into().unwrap());
        assert_eq!([0, 1, 2, 3, 4].map(float), [3.0, 4.0, 5.0, 0.75, 1.0]);
        // Facing down.
        assert_eq!(second[20..], [0, 0x81, 0, 0]);
    }

    /// Only what has not been drawn for a while goes, the longest unseen first, and no
    /// more of it than is asked for. The clock may wrap around.
    #[test]
    fn items_long_unseen_make_room() {
        let now = 50;
        let ago = |frames: u32| 50u32.wrapping_sub(frames);
        let held = [
            (1, ago(0), 100),
            (2, ago(ITEM_IDLE_FRAMES), 100),
            (3, ago(9000), 100),
            (4, ago(ITEM_IDLE_FRAMES - 1), 100),
            (5, ago(500), 100),
        ];
        let gone = |enough| items_to_let_go(held.into_iter(), now, enough);
        assert_eq!(gone(1000), [3, 5, 2]);
        assert_eq!(gone(101), [3, 5]);
        assert_eq!(gone(100), [3]);
        assert!(items_to_let_go(held[..1].iter().copied(), now, 1000).is_empty());
    }

    #[test]
    fn the_glint_moves_and_is_turned_and_scaled() {
        let (u, v) = glint_rows(0, 0.5, 8.0);
        let (sin, cos) = 0.174_532_92_f32.sin_cos();
        assert_eq!(u, [cos * 8.0, -sin * 8.0, 0.0]);
        assert_eq!(v, [sin * 8.0, cos * 8.0, 0.0]);
        // Four times as fast as the clock: along once in 27.5 s, up once in 7.5.
        let (u, v) = glint_rows(13_750, 0.5, 1.0);
        assert_eq!(u[2], -0.5);
        assert!((v[2] - 25_000.0 / 30_000.0).abs() < 1e-6);
        // Glint Speed: twice as fast at 100%, and still at 0%.
        assert_eq!(glint_rows(6_875, 1.0, 1.0).0[2], -0.5);
        let still = glint_rows(123_456, 0.0, 1.0);
        assert_eq!((still.0[2], still.1[2]), (0.0, 0.0));
        // Armour's from its own picture, the others from the items'.
        assert_eq!(GLINTS.map(|g| g.0), [0, 1, 1, 1, 1, 1, 1]);
        // A shield's picture is an eighth of its atlas each way, a quarter in from the
        // left and half down: the glint is read an eighth as fast along it, from where
        // the atlas's coordinates of its corner are.
        let rows = ([2.0, 4.0, 0.5], [-4.0, 2.0, 0.25]);
        let (u, v) = glint_rows_within(rows, [0.25, 0.5, 0.375, 0.625]);
        assert_eq!(u, [0.25, 0.5, 3.0]);
        assert_eq!(v, [-0.5, 0.25, 0.25]);
        // The whole atlas: as it was.
        assert_eq!(glint_rows_within(rows, [0.0, 0.0, 1.0, 1.0]), rows);
        // The options' defaults are the game's.
        let options = GlintOptions::default();
        assert_eq!(
            (options.strength, options.speed, options.gui),
            (0.75, 0.5, true)
        );
    }

    /// The game's own `setSheetedDecalUv` for corners of each face of a model, as
    /// `putBakedQuadWithGlint` calls it under a GUI item's pose, at each of the three
    /// sizes (a private tool, FoilGolden.java, printed them).
    #[test]
    fn a_compass_glints_by_where_its_faces_are() {
        const DOWN: [f32; 3] = [0.0, -1.0, 0.0];
        const UP: [f32; 3] = [0.0, 1.0, 0.0];
        const NORTH: [f32; 3] = [0.0, 0.0, -1.0];
        const SOUTH: [f32; 3] = [0.0, 0.0, 1.0];
        const WEST: [f32; 3] = [-1.0, 0.0, 0.0];
        const EAST: [f32; 3] = [1.0, 0.0, 0.0];
        let p = [0.25, 0.5, 0.75];
        // (direction, the record's size, what the game gave for `p`.)
        let golden = [
            (DOWN, Glint::Special, [0.001_953_1, -0.005_859_4]),
            (UP, Glint::Special, [0.001_953_1, 0.005_859_4]),
            (NORTH, Glint::Special, [-0.001_953_1, -0.003_906_3]),
            (SOUTH, Glint::Special, [0.001_953_1, -0.003_906_3]),
            (WEST, Glint::Special, [-0.005_859_4, -0.003_906_3]),
            (EAST, Glint::Special, [0.005_859_4, -0.003_906_3]),
            (DOWN, Glint::SpecialGui, [0.003_906_3, -0.011_718_8]),
            (UP, Glint::SpecialGui, [0.003_906_3, 0.011_718_8]),
            (NORTH, Glint::SpecialGui, [-0.003_906_3, -0.007_812_5]),
            (SOUTH, Glint::SpecialGui, [0.003_906_3, -0.007_812_5]),
            (WEST, Glint::SpecialGui, [-0.011_718_8, -0.007_812_5]),
            (EAST, Glint::SpecialGui, [0.011_718_8, -0.007_812_5]),
            (DOWN, Glint::SpecialNear, [0.002_604_2, -0.007_812_5]),
            (UP, Glint::SpecialNear, [0.002_604_2, 0.007_812_5]),
            (NORTH, Glint::SpecialNear, [-0.002_604_2, -0.005_208_3]),
            (SOUTH, Glint::SpecialNear, [0.002_604_2, -0.005_208_3]),
            (WEST, Glint::SpecialNear, [-0.007_812_5, -0.005_208_3]),
            (EAST, Glint::SpecialNear, [0.007_812_5, -0.005_208_3]),
        ];
        for (normal, glint, want) in golden {
            let (_, scale, decal) = GLINTS[glint.record().unwrap()];
            let got = decal_uv(p, normal).map(|c| c * decal);
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() < 1e-7, "{normal:?} {glint:?}: {got:?}");
            }
            // The picture then lies as large as over any item's own model.
            assert_eq!(scale, 8.0);
        }
        // The others are read by the texture coordinates.
        assert_eq!([0, 1, 2].map(|n| GLINTS[n].2), [0.0; 3]);
        // Compasses and the clock, and nothing else.
        let named = |name| Components {
            name,
            ..Components::default()
        };
        assert!(special_foil(&named("minecraft:compass")));
        assert!(special_foil(&named("minecraft:recovery_compass")));
        assert!(special_foil(&named("minecraft:clock")));
        assert!(!special_foil(&named("minecraft:diamond_sword")));
    }

    #[test]
    fn a_glint_is_written_where_the_shader_reads_it() {
        let mut bytes = vec![0xAAu8; GLINT.bytes() as usize];
        let rows = ([1.0, 2.0, 3.0], [4.0, 5.0, 6.0]);
        write_glint(&mut bytes, TextureId::MISSING, 0.6, rows, 0.25);
        let word = |n: usize| u32::from_ne_bytes(bytes[n * 4..n * 4 + 4].try_into().unwrap());
        // Its picture, how strong it is, then where it is read along and up.
        assert_eq!(word(0), TextureId::MISSING.index());
        assert_eq!(f32::from_bits(word(1)), 0.6);
        let rest = [2, 3, 4, 5, 6, 7, 8].map(|n| f32::from_bits(word(n)));
        assert_eq!(rest, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 0.25]);
        assert_eq!(bytes.len(), 36);
    }

    #[test]
    fn a_shadows_piece_is_written_where_the_shader_reads_it() {
        let run = ShadowRun {
            origin: [1.0, 2.0, 3.0],
            radius: 4.0,
            piece: Piece {
                edges: [5.0, 6.0, 7.0, 8.0],
                height: 9.0,
                alpha: 10.0,
            },
        };
        let mut bytes = [0xAAu8; SHADOW_BYTES];
        write_shadow(&mut bytes, &run);
        // The origin, the radius, the edges, the height and the alpha, a word each.
        for (n, word) in bytes.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(f32::from_ne_bytes(*word), (n + 1) as f32);
        }
        assert_eq!(SHADOW_BYTES, 40);
    }

    #[test]
    fn a_name_is_written_as_a_text_in_no_light_or_in_its_own() {
        let transform = Affine(std::array::from_fn(|r| {
            std::array::from_fn(|c| (r * 4 + c) as f32)
        }));
        let mut bytes = [0xAAu8; SIGN_BYTES];
        write_sign_record(&mut bytes, &transform, UNLIT, 0);
        let word = |n: usize| u32::from_ne_bytes(bytes[n * 4..n * 4 + 4].try_into().unwrap());
        assert_eq!((word(12), word(13)), (0x8000_0000, 0));
        // No light a block can have sets that bit.
        assert_eq!(record_light(15, 15) & UNLIT, 0);
        let glsl = include_str!("../../../ruthenium-shaders/glsl/include/sign_light.glsl");
        assert!(glsl.contains("const uint SIGN_UNLIT = 0x80000000u;"));
    }

    #[test]
    fn the_seen_through_are_drawn_from_back_to_front() {
        let part = |over: u32| Instance {
            batch: (SKIN_SORTED, over, 7 * over),
            quads: 6,
            transform: Affine::IDENTITY,
            light: 0,
            colour: WHITE,
            texture: TextureId::MISSING,
            hurt: false,
            glint: Glint::None,
            source: 0,
        };
        let mut instances = vec![part(0), part(1), part(0), part(1), part(0), part(1)];
        let mut sorted = vec![(4.0, 0..2), (9.0, 2..4), (1.0, 4..6)];
        order(&mut sorted, &mut instances);
        let places: Vec<u32> = instances.iter().map(|i| i.batch.1).collect();
        assert_eq!(places, [2, 3, 0, 1, 4, 5]);
    }

    /// A picture over a mob's own on the same faces (an undyed layer over a glinting one)
    /// is drawn after it only by its place: else whatever the draws are grouped by decides.
    #[test]
    fn an_overlay_is_drawn_after_what_it_lies_on_by_its_place() {
        let part = |place: u32, glint: Glint| Instance {
            batch: (CUTOUT_FACES, place, 12),
            quads: 6,
            transform: Affine::IDENTITY,
            light: 0,
            colour: WHITE,
            texture: TextureId::MISSING,
            hurt: false,
            glint,
            source: 0,
        };
        let overlay_last = |place: u32| {
            let instances = [part(0, Glint::Armour), part(place, Glint::None)];
            let mut work = DrawOrder::default();
            draw_order(&instances, &mut work, true);
            let at = |n: usize| work.next[work.of[n] as usize];
            at(0) < at(1)
        };
        assert!(overlay_last(1));
        assert!(!overlay_last(0));
    }

    /// The order's cursors are good for one pass over the parts it was made from: the pass
    /// gives every part one place, each run holding its own batch's parts.
    #[test]
    fn parts_are_placed_once_in_their_runs() {
        let part = |place: u32| Instance {
            batch: (CUTOUT_FACES, place, 12),
            quads: 6,
            transform: Affine::IDENTITY,
            light: 0,
            colour: WHITE,
            texture: TextureId::MISSING,
            hurt: false,
            glint: Glint::None,
            source: 0,
        };
        let instances = [part(2), part(0), part(1), part(0), part(2), part(2)];
        let mut work = DrawOrder::default();
        draw_order(&instances, &mut work, true);
        let mut drawn = vec![9; 2];
        work.scatter(instances.len(), &mut drawn);
        assert_eq!(drawn, [1, 3, 2, 0, 4, 5]);
        let runs: Vec<(u32, u32)> = work.runs.iter().map(|r| (r.1, r.2)).collect();
        assert_eq!(runs, [(0, 2), (2, 1), (3, 3)]);
    }

    /// A second pass with the cursors the first used up would place parts past the end of
    /// the list; so would an order made from a longer list. Both stop instead.
    #[test]
    #[should_panic]
    fn a_second_pass_over_used_cursors_stops() {
        let part = |place: u32| Instance {
            batch: (CUTOUT_FACES, place, 12),
            quads: 6,
            transform: Affine::IDENTITY,
            light: 0,
            colour: WHITE,
            texture: TextureId::MISSING,
            hurt: false,
            glint: Glint::None,
            source: 0,
        };
        let instances = [part(0), part(1), part(1)];
        let mut work = DrawOrder::default();
        draw_order(&instances, &mut work, true);
        let mut drawn = Vec::new();
        work.scatter(instances.len(), &mut drawn);
        work.scatter(instances.len(), &mut drawn);
    }

    #[test]
    #[should_panic(expected = "another list's")]
    fn an_order_made_from_another_list_stops() {
        let part = |place: u32| Instance {
            batch: (CUTOUT_FACES, place, 12),
            quads: 6,
            transform: Affine::IDENTITY,
            light: 0,
            colour: WHITE,
            texture: TextureId::MISSING,
            hurt: false,
            glint: Glint::None,
            source: 0,
        };
        let instances = [part(0), part(1), part(1)];
        let mut work = DrawOrder::default();
        draw_order(&instances, &mut work, true);
        work.scatter(2, &mut Vec::new());
    }

    /// Two heads of one item with other data are two items on an armour stand's head.
    #[test]
    fn a_stands_head_is_told_apart_by_all_its_data() {
        let head = |count: i32| Stack {
            item: 5,
            count,
            ..Stack::default()
        };
        let key = HeldSlotKey::from_stack(&head(1));
        assert!(key.matches(&head(1)));
        assert!(!key.matches(&head(2)));
        let mut other = head(1);
        Arc::make_mut(&mut other.patch).removed.push(3);
        assert!(!key.matches(&other));
        assert!(WornSlotKey::from_stack(&head(1)).matches(&other));
    }

    /// What is kept of a section's block entities is not taken for those of a new list:
    /// the list comes with the section's mesh, frames after the column.
    #[test]
    fn a_sections_block_entities_are_made_again_for_another_list() {
        let mut world = crate::terrain::testing::World::new(&[(0, 0)]);
        world.publish();
        let column = world.level.column(0, 0).unwrap().clone();
        let made = |list: &SectionEntities| CachedSection {
            epoch: 1,
            column: Arc::downgrade(&column),
            cross_chunk: false,
            terrain_stamp: 0,
            christmas: false,
            incomplete: false,
            list: list.into(),
            skins_rev: None,
            static_parts: Vec::new(),
            static_blocks: Vec::new(),
            banners: Vec::new(),
            banner_patterns: Vec::new(),
            signs: Vec::new(),
            enchants: Vec::new(),
            player_skulls: Vec::new(),
            ends: Vec::new(),
            specials: Vec::new(),
        };
        let (before, after) = ([([1, 2, 3], 7)], [([1, 2, 3], 7), ([4, 2, 3], 7)]);
        assert!(made(&before).made_from(&column, &before));
        assert!(!made(&before).made_from(&column, &after));
        assert!(!made(&before).made_from(&Arc::new((*column).clone()), &before));
    }

    #[test]
    fn a_lid_or_cracks_concern_the_sections_they_are_drawn_in_alone() {
        let lid = |pos| {
            [ruthenium_sim::block_entity::LidRecord {
                pos,
                old: 0.0,
                now: 0.5,
            }]
        };
        let key = [-1, 4, 2];
        // In the section, and where the other half of a chest in it would be.
        for pos in [[-16, 64, 32], [-1, 79, 47], [0, 70, 40], [-17, 70, 40]] {
            assert!(has_open_lid(key, &lid(pos)), "{pos:?}");
        }
        for pos in [[-5, 70, 31], [-5, 70, 48]] {
            assert!(has_open_lid(key, &lid(pos)), "{pos:?}");
        }
        for pos in [[-5, 63, 40], [-5, 80, 40], [1, 70, 40], [-5, 70, 49]] {
            assert!(!has_open_lid(key, &lid(pos)), "{pos:?}");
        }
        assert!(!has_open_lid(key, &[]));

        // A chest at -5, 70, 40.
        let list = [([11, 6, 8], 7)];
        assert!(has_breaking(key, &list, &[([-5, 70, 40], 3)]));
        assert!(has_breaking(
            key,
            &list,
            &[([90, 1, 5], 0), ([-5, 70, 40], 3)]
        ));
        // The stone beside it, and the same place in the sections around.
        for pos in [[-6, 70, 40], [11, 70, 40], [-5, 86, 40], [-5, 70, 24]] {
            assert!(!has_breaking(key, &list, &[(pos, 3)]), "{pos:?}");
        }
        assert!(!has_breaking(key, &[], &[([-5, 70, 40], 3)]));
    }

    #[test]
    fn parts_are_drawn_by_layer_place_vertices_and_quad_and_else_as_gathered() {
        let part = |layer: u8, place: u32, source: u32, quad: u32, colour: u32| Instance {
            batch: (layer, place, quad),
            quads: 6,
            transform: Affine::IDENTITY,
            light: 0,
            colour,
            texture: TextureId::MISSING,
            hurt: false,
            glint: Glint::None,
            source,
        };
        let instances = vec![
            part(SKIN, 0, 0, 12, 0),
            part(PATTERN, 0, 0, 40, 1),
            part(SOLID, 0, 3, 0, 2),
            part(PATTERN, 0, 0, 40, 3),
            part(SOLID, 0, 0, 90, 4),
            part(SKIN_SORTED, 2, 0, 12, 5),
            part(SKIN_SORTED, 1, 0, 99, 6),
            part(SOLID, 0, 0, 7, 7),
            part(PATTERN, 0, 0, 40, 8),
        ];
        let scatter = |instances: &[Instance], work: &mut DrawOrder, drawn: &mut Vec<u32>| {
            draw_order(instances, work, true);
            drawn.clear();
            drawn.resize(instances.len(), 0);
            for (n, &number) in work.of.iter().enumerate() {
                let at = &mut work.next[number as usize];
                drawn[*at as usize] = n as u32;
                *at += 1;
            }
        };
        let mut drawn = vec![77u32];
        let mut work = DrawOrder::default();
        // (Twice: what the first left in its working room does not show in the second.)
        scatter(&instances[..4], &mut work, &mut drawn);
        scatter(&instances, &mut work, &mut drawn);
        let order: Vec<u32> = drawn
            .iter()
            .map(|&p| instances[p as usize].colour)
            .collect();
        assert_eq!(order, [7, 4, 2, 1, 3, 8, 0, 6, 5]);
        // The same order as a stable sort of the parts by what they are batched by.
        let mut sorted: Vec<&Instance> = instances.iter().collect();
        sorted.sort_by_key(|i| (i.batch.0, i.batch.1, i.source, i.batch.2));
        let sorted: Vec<u32> = sorted.iter().map(|i| i.colour).collect();
        assert_eq!(order, sorted);
        let key_of = |i: &Instance| -> BatchKey {
            let layer = i.batch.0;
            let group_tex = matches!(layer, SOLID | CUTOUT | CUTOUT_FACES | ARMOUR | SKIN);
            let tex_group = if group_tex {
                u64::from(i.texture.index())
            } else {
                0
            };
            (
                (u64::from(layer) << 56)
                    | (u64::from(i.batch.1 & 0xFF_FFFF) << 32)
                    | (tex_group & 0xFF_FFFF),
                (u64::from(i.source) << 32) | u64::from(i.batch.2),
            )
        };
        let key = key_of(&instances[drawn[2] as usize]);
        assert_eq!(
            (batch_layer(key), batch_source(key), batch_first_quad(key)),
            (SOLID, 3, 0)
        );
        // Those of one draw have the same batch, and only those.
        assert_eq!(
            key_of(&instances[drawn[3] as usize]),
            key_of(&instances[drawn[4] as usize])
        );
        assert_ne!(
            key_of(&instances[drawn[2] as usize]),
            key_of(&instances[drawn[3] as usize])
        );
        // Many parts of many batches, gathered in no order: as a sort has them.
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut pick = |below: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            ((state >> 33) % below) as u32
        };
        let many: Vec<Instance> = (0..5000)
            .map(|n| part(pick(13) as u8, pick(3) * pick(40), pick(4), pick(60) * 6, n))
            .collect();
        scatter(&many, &mut work, &mut drawn);
        let mut keys: Vec<(BatchKey, u32)> = many
            .iter()
            .enumerate()
            .map(|(n, i)| (key_of(i), n as u32))
            .collect();
        keys.sort_unstable();
        let expected: Vec<u32> = keys.into_iter().map(|(_, n)| n).collect();
        assert_eq!(drawn, expected);
        scatter(&[], &mut work, &mut drawn);
        assert!(drawn.is_empty());
        assert!(work.runs.is_empty());
    }

    #[test]
    fn a_display_text_is_laid_out_again_only_when_what_it_shows_changed() {
        use ruthenium_sim::entity::look::DisplaySub;
        let state = |line_width| {
            Arc::new(DisplayState::new(DisplaySub::Text {
                text: nbt::Tag::String("Hello".into()),
                line_width,
                background: 0x4000_0000,
                prev_background: 0x4000_0000,
                opacity: -1,
                prev_opacity: -1,
                flags: 0,
            }))
        };
        let shown = state(200);
        let laid = |obfuscated| LaidDisplayText {
            state: shown.clone(),
            background: 0x4000_0000,
            opacity: 255,
            has_bg: false,
            size: [29.0, 9.0],
            single_page: None,
            text_single_page: None,
            glyphs: Vec::new().into(),
            newest: sign::Needs::default(),
            obfuscated,
            light_cache: None,
        };
        assert!(laid(false).shows(&shown, 0x4000_0000, 255));
        // Its ground or its opacity on the way to another; its data changed (another
        // state, even one that is the same); characters that change every frame.
        assert!(!laid(false).shows(&shown, 0x3000_0000, 255));
        assert!(!laid(false).shows(&shown, 0x4000_0000, 254));
        assert!(!laid(false).shows(&state(100), 0x4000_0000, 255));
        assert!(!laid(false).shows(&state(200), 0x4000_0000, 255));
        assert!(!laid(true).shows(&shown, 0x4000_0000, 255));
    }

    #[test]
    fn skins_have_their_layers() {
        let look = |blended| Look {
            body: TextureId::MISSING,
            cape: None,
            slim: false,
            blended,
            visible_layers: 0xFF,
            opaque_inners: 0,
        };
        assert_eq!(skin_layer(&look(false)), SKIN);
        assert_eq!(skin_layer(&look(true)), SKIN_SORTED);
        let head = Kind::Skull {
            skull: Skull::Player,
            wall: false,
        };
        assert!(is_nearer(head, CUTOUT_FACES) && !is_nearer(head, SKIN));
        assert!(!is_nearer(Kind::Shulker(None), CUTOUT_FACES));
    }

    #[test]
    fn a_text_is_drawn_from_its_front_only() {
        let i = Affine::IDENTITY;
        // Facing the positive z, in front of the camera and behind it.
        assert!(!faces_camera(&i.translate([0.0, 0.0, 5.0])));
        assert!(faces_camera(&i.translate([0.0, 0.0, -5.0])));
        assert!(faces_camera(
            &i.translate([3.0, 1.0, -5.0]).scale([0.01, -0.01, 0.01])
        ));
        let back = i.translate([0.0, 0.0, -5.0]).rotate_y(std::f32::consts::PI);
        assert!(!faces_camera(&back));
    }

    #[test]
    fn a_banners_patterns_are_read_again_only_when_its_data_is_another() {
        use std::cell::Cell;
        let mut kept = FastMap::default();
        let (asked, read) = (Cell::new(0), Cell::new(0));
        let layer = |n: u32| vec![(TextureId::MISSING, n)];
        let ask = |kept: &mut FastMap<[i32; 3], Patterns>,
                   pos: [i32; 3],
                   stamp: (u64, u64),
                   tag: &Option<Arc<nbt::Tag>>,
                   n: u32| {
            let found = kept_patterns(
                kept,
                pos,
                stamp,
                || {
                    asked.set(asked.get() + 1);
                    tag.clone()
                },
                |_| {
                    read.set(read.get() + 1);
                    layer(n)
                },
            );
            (found.to_vec(), asked.get(), read.get())
        };
        let data = |s: &str| Some(Arc::new(nbt::Tag::String(s.into())));
        let (here, first) = ([1, 2, 3], data("a"));
        assert_eq!(ask(&mut kept, here, (1, 1), &first, 7), (layer(7), 1, 1));
        // The chunk's block entities are as they were: nothing is looked for.
        assert_eq!(ask(&mut kept, here, (1, 1), &first, 8), (layer(7), 1, 1));
        // Another of them changed: the banner's data is looked for, and is the same.
        assert_eq!(ask(&mut kept, here, (1, 2), &first, 8), (layer(7), 2, 1));
        assert_eq!(ask(&mut kept, here, (1, 2), &first, 8), (layer(7), 2, 1));
        // Its own changed (data alike is another all the same), or its chunk came again.
        let second = data("a");
        assert_eq!(ask(&mut kept, here, (1, 3), &second, 9), (layer(9), 3, 2));
        assert_eq!(ask(&mut kept, here, (2, 3), &second, 5), (layer(9), 4, 2));
        // The banner's data is gone, and stays gone.
        assert_eq!(ask(&mut kept, here, (2, 4), &None, 5), (Vec::new(), 5, 2));
        assert_eq!(ask(&mut kept, here, (2, 5), &None, 5), (Vec::new(), 6, 2));
        assert_eq!(ask(&mut kept, here, (2, 6), &first, 4), (layer(4), 7, 3));
        // Another banner has its own.
        assert_eq!(
            ask(&mut kept, [9, 2, 3], (2, 6), &second, 6),
            (layer(6), 8, 4)
        );
        assert_eq!(ask(&mut kept, here, (2, 6), &first, 0), (layer(4), 8, 4));
        // No more are kept than may be: those there are make room.
        for x in 0..KEPT_PATTERNS as i32 {
            ask(&mut kept, [x, 0, 100], (0, 0), &None, 0);
        }
        assert!(kept.len() <= KEPT_PATTERNS && !kept.contains_key(&here));
    }

    #[test]
    fn patterns_are_read_from_a_banners_data() {
        let mut first = nbt::Compound::new();
        first.put("pattern", nbt::Tag::String("minecraft:creeper".into()));
        first.put("color", nbt::Tag::String("red".into()));
        let mut own = nbt::Compound::new();
        own.put("asset_id", nbt::Tag::String("minecraft:globe".into()));
        let mut second = nbt::Compound::new();
        second.put("pattern", nbt::Tag::Compound(own));
        second.put("color", nbt::Tag::String("black".into()));
        let mut broken = nbt::Compound::new();
        broken.put("pattern", nbt::Tag::String("minecraft:flow".into()));
        let mut banner = nbt::Compound::new();
        banner.put(
            "patterns",
            nbt::Tag::List(
                [first, second, broken]
                    .into_iter()
                    .map(nbt::Tag::Compound)
                    .collect(),
            ),
        );
        let tag = nbt::Tag::Compound(banner);
        let read: Vec<_> = listed_patterns(&tag).collect();
        assert_eq!(read, [("minecraft:creeper", 14), ("minecraft:globe", 15)]);
        assert_eq!(pattern_texture("minecraft:creeper"), "banner/creeper");
        assert_eq!(pattern_texture("custom:flag"), "custom:banner/flag");
    }

    #[test]
    fn christmas_is_three_days_in_december() {
        let day =
            |days: u64| is_christmas(UNIX_EPOCH + std::time::Duration::from_secs(days * 86_400));
        // 23 to 27 December 2026, and 24 December of a leap year.
        let of_2026 = 20_810;
        assert_eq!(
            [0, 1, 2, 3, 4].map(|d| day(of_2026 + d)),
            [false, true, true, true, false]
        );
        assert!(day(20_081) && !day(20_080));
        assert!(!day(0));
    }

    #[test]
    fn special_items_are_drawn_with_the_block_entities_models() {
        let name = ruthenium_assets::item::Name(0);
        let parts = |special| {
            special_parts(special)
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
        };
        let chest = |half, openness| Special::Chest {
            texture: name,
            half,
            openness,
        };
        assert_eq!(
            parts(chest(ChestHalf::Single, 0.0)),
            [(Model::Chest, Pose::Rest)]
        );
        assert_eq!(parts(chest(ChestHalf::Right, 0.0))[0].0, Model::ChestRight);
        // An item's lid turns by its openness as it is (`ChestModel.setupAnim`).
        let [(Model::ChestLeft, Pose::Chest(eased))] = parts(chest(ChestHalf::Left, 0.5))[..]
        else {
            panic!()
        };
        let shut = 1.0 - eased;
        assert!((1.0 - shut * shut * shut - 0.5).abs() < 1e-6, "{eased}");
        assert_eq!(
            parts(Special::ShulkerBox {
                texture: name,
                openness: 0.25
            }),
            [(Model::Shulker, Pose::Shulker(0.25))]
        );
        assert_eq!(
            parts(Special::Banner {
                colour: 3,
                wall: false
            }),
            [
                (Model::StandingBanner, Pose::Rest),
                (Model::StandingFlag, Pose::Flag(0.0))
            ]
        );
        assert_eq!(
            parts(Special::Banner {
                colour: 3,
                wall: true
            }),
            [
                (Model::WallBanner, Pose::Rest),
                (Model::WallFlag, Pose::Flag(0.0))
            ]
        );
        assert_eq!(
            parts(Special::Head {
                kind: HeadKind::Piglin,
                texture: None,
                animation: 3.0
            }),
            [(Model::Skull(Skull::Piglin), Pose::Skull(3.0))]
        );
        assert_eq!(
            parts(Special::PlayerHead),
            [(Model::Skull(Skull::Player), Pose::Skull(0.0))]
        );
        assert_eq!(parts(Special::Shield), [(Model::Shield, Pose::Rest)]);
        assert_eq!(
            parts(Special::EndCube {
                effect: EndCubeEffect::Portal
            }),
            [(Model::EndCube, Pose::Rest)]
        );
        assert!(parts(Special::Other).is_empty());
        // Each kind of head is its own skull, with its picture where the skulls' are.
        for (kind, skull) in [
            (HeadKind::Skeleton, Skull::Skeleton),
            (HeadKind::WitherSkeleton, Skull::WitherSkeleton),
            (HeadKind::Player, Skull::Player),
            (HeadKind::Zombie, Skull::Zombie),
            (HeadKind::Creeper, Skull::Creeper),
            (HeadKind::Piglin, Skull::Piglin),
            (HeadKind::Dragon, Skull::Dragon),
        ] {
            assert_eq!(skull_of(kind), skull);
            assert_eq!(SKULLS[skull as usize], skull);
        }
    }

    #[test]
    fn remaining_special_models_pose_and_emit_expected_parts() {
        use ruthenium_prepare::exporters::{ModelFace, ModelPart as LayerPart};
        let empty = LayerPart {
            position: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            faces: Vec::new(),
            children: Vec::new(),
        };
        let quad = ModelFace {
            normal: [0.0, 0.0, 1.0],
            corners: [[0.0; 5]; 4],
        };
        let leaf = LayerPart {
            faces: vec![quad],
            ..empty.clone()
        };
        let mut layers: std::collections::BTreeMap<String, LayerPart> = Model::ALL
            .into_iter()
            .map(|m| (m.layer().to_owned(), empty.clone()))
            .collect();
        layers.insert(CONDUIT_LAYER.to_owned(), leaf.clone());
        layers.insert(BELL_LAYER.to_owned(), leaf.clone());
        layers.insert(
            DECORATED_POT_BASE_LAYER.to_owned(),
            LayerPart {
                children: vec![
                    ("neck".into(), leaf.clone()),
                    ("top".into(), leaf.clone()),
                    ("bottom".into(), leaf.clone()),
                ],
                ..empty.clone()
            },
        );
        layers.insert(
            DECORATED_POT_SIDES_LAYER.to_owned(),
            LayerPart {
                children: vec![
                    ("back".into(), leaf.clone()),
                    ("left".into(), leaf.clone()),
                    ("right".into(), leaf.clone()),
                    ("front".into(), leaf.clone()),
                ],
                ..empty.clone()
            },
        );
        for pose in [
            CopperGolemPose::Standing,
            CopperGolemPose::Sitting,
            CopperGolemPose::Running,
            CopperGolemPose::Star,
        ] {
            // Standing layer starts with root y = 24.0 (`CopperGolemModel.createBodyLayer`);
            // `CopperGolemStatueModel.setupAnim` must zero y and set zRot = PI.
            layers.insert(
                copper_golem_statue_layer(pose).to_owned(),
                LayerPart {
                    position: [0.0, 24.0, 0.0],
                    children: vec![("body".into(), leaf.clone())],
                    ..empty.clone()
                },
            );
        }
        layers.insert(
            book::LAYER.to_owned(),
            LayerPart {
                children: vec![
                    ("left_lid".into(), leaf.clone()),
                    ("right_lid".into(), leaf.clone()),
                    ("left_pages".into(), leaf.clone()),
                    ("right_pages".into(), leaf.clone()),
                    ("flip_page1".into(), leaf.clone()),
                    ("flip_page2".into(), leaf.clone()),
                ],
                ..empty.clone()
            },
        );
        let set = ModelSet::new(&layers.into_iter().collect()).unwrap();

        let mut out = Vec::new();
        draw_special_parts(&set, Special::Conduit, &mut out);
        assert_eq!(out.len(), 1);

        out.clear();
        draw_special_parts(&set, Special::Bell, &mut out);
        assert_eq!(out.len(), 1);

        out.clear();
        draw_special_parts(&set, Special::DecoratedPot, &mut out);
        assert_eq!(out.len(), 7); // 3 base + 4 sides

        // Copper golem statue: root y zeroed (not 24/16 = 1.5!) and rotated by PI about z.
        for pose in [
            CopperGolemPose::Standing,
            CopperGolemPose::Sitting,
            CopperGolemPose::Running,
            CopperGolemPose::Star,
        ] {
            out.clear();
            draw_special_parts(
                &set,
                Special::CopperGolemStatue {
                    texture: ruthenium_assets::item::Name(0),
                    pose,
                },
                &mut out,
            );
            assert_eq!(out.len(), 1, "{pose:?}");
            // Root translation is (0, 0, 0) and zRot = PI => x' = -x, y' = -y, z' = z.
            assert!(out[0].transform.0[1][3].abs() < 1e-6, "{pose:?}");
            assert!((out[0].transform.0[0][0] + 1.0).abs() < 1e-5, "{pose:?}");
            assert!((out[0].transform.0[1][1] + 1.0).abs() < 1e-5, "{pose:?}");
        }

        // Book: open_angle in degrees converts to radians and moves left_pages off spine.
        out.clear();
        draw_special_parts(
            &set,
            Special::Book {
                open_angle: 90.0,
                page1: 0.25,
                page2: 0.75,
            },
            &mut out,
        );
        assert_eq!(out.len(), 6);
        let expected_off = ruthenium_javamath::mth::sin(f64::from(90.0 * BOOK_DEGREES)) / 16.0;
        assert!((out[2].transform.0[0][3] - expected_off).abs() < 1e-5);

        // End cube: 6 outward faces spanning [0, 1]^3.
        out.clear();
        draw_special_parts(
            &set,
            Special::EndCube {
                effect: EndCubeEffect::Gateway,
            },
            &mut out,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].quads, 6);
        let first = out[0].first_quad as usize;
        // Its first two faces are its bottom and its top, all that shows of a portal:
        // where `TheEndPortalRenderer` has its `BOTTOM` and `TOP`.
        let slab = place::transform(Kind::EndPortal, 0).then_inner(out[0].transform);
        for (face, height) in set.quads()[first..first + 2].iter().zip([0.375, 0.75]) {
            for [x, y, z, ..] in face.corners {
                let p = slab.point([x / 16.0, y / 16.0, z / 16.0]);
                assert!((p[1] - height).abs() < 1e-6, "{p:?}");
            }
        }
        let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for f in &set.quads()[first..first + 6] {
            for [x, y, z, ..] in f.corners {
                for i in 0..3 {
                    let c = [x, y, z][i] / 16.0;
                    min[i] = min[i].min(c);
                    max[i] = max[i].max(c);
                }
            }
        }
        assert_eq!((min, max), ([0.0; 3], [1.0; 3]));
    }

    #[test]
    fn decorated_pot_sherds_decode_from_pot_decorations_patch() {
        use ruthenium_protocol::wire::{write_bool, write_varint};
        let write_template =
            |w: &mut Vec<u8>, item: ItemRegistry, added: &[(i32, &[u8])], removed: &[i32]| {
                write_varint(w, item.id() as i32);
                write_varint(w, 1); // count
                write_varint(w, added.len() as i32);
                write_varint(w, removed.len() as i32);
                for &(k, data) in added {
                    write_varint(w, k);
                    w.extend_from_slice(data);
                }
                for &k in removed {
                    write_varint(w, k);
                }
            };
        let mut w = Vec::new();
        // back: angler pottery sherd (default pattern)
        write_bool(&mut w, true);
        write_template(&mut w, ItemRegistry::AnglerPotterySherd, &[], &[]);
        // left: brick with explicit `provides_pottery_pattern` override -> index 21 (skull)
        write_bool(&mut w, true);
        let mut pat_bytes = Vec::new();
        write_varint(&mut pat_bytes, 21);
        write_template(
            &mut w,
            ItemRegistry::Brick,
            &[(
                DataComponentType::ProvidesPotteryPattern.id() as i32,
                &pat_bytes,
            )],
            &[],
        );
        // right: sherd whose `provides_pottery_pattern` was removed -> blank
        write_bool(&mut w, true);
        write_template(
            &mut w,
            ItemRegistry::BurnPotterySherd,
            &[],
            &[DataComponentType::ProvidesPotteryPattern.id() as i32],
        );
        // front: absent -> blank
        write_bool(&mut w, false);

        let mut stack = Stack::default();
        Arc::make_mut(&mut stack.patch).added.push((
            DataComponentType::PotDecorations.id() as i32,
            Component::Other {
                kind: DataComponentType::PotDecorations.id() as i32,
                data: w,
            },
        ));
        assert_eq!(
            pot_decorations(&stack),
            [Some("angler"), Some("skull"), None, None]
        );
        // Empty patch -> all 4 sides blank.
        assert_eq!(pot_decorations(&Stack::default()), [None; 4]);
    }

    #[test]
    fn custom_special_textures_merge_for_lazy_upload_without_overwriting_existing() {
        let mut waiting = HashMap::new();
        waiting.insert(
            "copper_golem/copper_golem".to_owned(),
            SkyImage {
                width: 1,
                height: 1,
                rgba: vec![1, 2, 3, 255],
            },
        );
        let mut uploaded = FastMap::default();
        uploaded.insert("chest/normal".to_owned(), TextureId::MISSING);
        let mk_img = |argb: u32| ruthenium_assets::Image {
            width: 1,
            height: 1,
            pixels: vec![argb],
        };
        merge_special_textures(
            &mut waiting,
            &uploaded,
            vec![
                ("chest/normal".to_owned(), mk_img(0xFFFF_0000)),
                ("copper_golem/copper_golem".to_owned(), mk_img(0xFF00_FF00)),
                ("mypack:boss/skull".to_owned(), mk_img(0xFF11_2233)),
            ],
        );
        // Already-uploaded texture is not duplicated into waiting.
        assert!(!waiting.contains_key("chest/normal"));
        // Existing waiting texture keeps its original pixels.
        assert_eq!(waiting["copper_golem/copper_golem"].rgba, [1, 2, 3, 255]);
        // New custom head texture override is queued for lazy upload with RGBA bytes.
        assert_eq!(waiting["mypack:boss/skull"].rgba, [0x11, 0x22, 0x33, 0xFF]);
    }

    #[test]
    fn every_chest_has_its_pictures() {
        let paths = texture_paths();
        for p in [
            "chest/normal",
            "chest/trapped_left",
            "chest/christmas_right",
            "chest/copper_oxidized_left",
            "chest/ender",
            "shulker/shulker_light_gray",
            "player/slim/steve",
            "conduit/base",
            "bell/bell_body",
            "end_portal/end_portal",
            "../environment/end_sky",
            "decorated_pot/decorated_pot_base",
            "decorated_pot/decorated_pot_side",
            "decorated_pot/angler_pottery_pattern",
            "decorated_pot/snort_pottery_pattern",
            "conduit/cage",
            "conduit/wind_vertical",
            "conduit/open_eye",
            "beacon/beacon_beam",
        ] {
            assert!(paths.iter().any(|q| q == p), "{p}");
        }
        assert!(!paths.iter().any(|p| p == "chest/ender_left"));
        // 22 chests, 17 shulker boxes, 7 skulls, 18 skins (one of which a skull has),
        // the trident, the enchanting table's book, conduit, an active conduit's five and
        // the beacon's beam, bell, end portal's two, 2+23 decorated pot textures, the
        // other entities', and the boats' and minecarts'.
        let vehicles = vehicles::texture_paths().count();
        assert_eq!(
            paths.len(),
            22 + 17 + 7 + 17 + 1 + 1 + 1 + 6 + 1 + 2 + 2 + 23 + entities::TEXTURES.len() + vehicles
        );
        assert!(paths.iter().any(|p| p == "chest_boat/pale_oak"));
        assert!(paths.iter().any(|p| p == TRIDENT));
        assert!(paths.iter().any(|p| p == book::TEXTURE));
    }

    #[test]
    fn first_person_fire_quads_lower_with_fire_height_and_apply_opacity() {
        let uv = [0.25, 0.5, 0.5, 0.75];
        let full = build_fire_quads(Affine::IDENTITY, uv, 1.0, 0.9, TextureId::MISSING);
        let low = build_fire_quads(Affine::IDENTITY, uv, 0.0, 0.5, TextureId::MISSING);
        // Opacity packs into the high alpha byte (0.9 -> 229, vanilla's 0xE5FFFFFF; 0.5 ->
        // 127) with white RGB.
        assert_eq!(full[0].colours, [0xE5FF_FFFF; 4]);
        assert_eq!(low[0].colours, [0x7FFF_FFFF; 4]);
        // Fullbright (15, 15) on every corner.
        assert_eq!(full[0].lights, [0xF0F0; 4]);
        // Every corner sits strictly in front of held items and well past NEAR_PLANE (0.05).
        for q in full.iter().chain(&low) {
            for c in q.corners {
                assert!(c[2] < -0.1 && c[2] > -0.3, "{c:?}");
            }
        }
        // Lower fire_height shifts every corner strictly downward by 0.45 * 0.4 = 0.18.
        for (a, b) in full[0].corners.iter().zip(low[0].corners) {
            assert!((a[0] - b[0]).abs() < 1e-6);
            assert!(((a[1] - b[1]) - 0.18).abs() < 1e-5, "{a:?} vs {b:?}");
            assert!((a[2] - b[2]).abs() < 1e-6);
        }
        // Vanilla defaults on OverlayTweaks.
        let def = OverlayTweaks::default();
        assert_eq!(
            (
                def.fire_height,
                def.fire_opacity,
                def.shield_offset,
                def.totem_scale
            ),
            (1.0, 0.9, 0.0, 1.0)
        );
    }

    /// Those the plan has are drawn without their entry's pose, which then is as old as
    /// the last time it was asked for. (A plan made anew from such poses had everyone
    /// face where they once did, for a frame.)
    #[test]
    fn a_pose_left_alone_is_brought_to_this_frame() {
        use crate::block_entity::avatar::tests::{cape_model, entity, record};
        let models = cape_model();
        let (e, mut r) = (entity(), record());
        let mut revs = 0;
        let fresh = |r: &AvatarRecord, motion: f32| {
            let (body, y_rot, x_rot, at, speed) = Figure::standing_angles(&e, r, motion, None);
            Figure::build_standing_unbobbed(&e, r, body, y_rot, x_rot, at, speed, None).0
        };
        let mut entry = PlayerCacheEntry::default();
        settle_pose(
            &mut entry, &models, &mut revs, &e, &r, false, 1.0, 1.0, None,
        );
        assert_eq!(entry.pose_rev, 1);
        let first = entry.pose.as_ref().unwrap().local_stand;
        assert!(affine_bits_eq(&first, &fresh(&r, 1.0)));
        // Turned since, while the plan drew it.
        r.body_rot = (80.0, 100.0);
        r.head_rot = (80.0, 100.0);
        for (motion, rev) in [(0.25, 2), (0.75, 3), (0.75, 3)] {
            settle_pose(
                &mut entry, &models, &mut revs, &e, &r, false, 1.0, motion, None,
            );
            let now = entry.pose.as_ref().unwrap().local_stand;
            assert!(affine_bits_eq(&now, &fresh(&r, motion)), "at {motion}");
            assert!(!affine_bits_eq(&now, &first));
            assert_eq!(entry.pose_rev, rev, "a new one only when it moved");
        }
    }

    /// The limbs the plan is given for a player, and its cape's place beside them.
    fn planned(
        entry: &mut PlayerCacheEntry,
        models: &ModelSet,
        revs: &mut u64,
        (e, r): (&EntityRecord, &AvatarRecord),
        at: Moment,
    ) -> ([Affine; 6], Figure) {
        settle_pose(
            entry, models, revs, e, r, false, at.partial, at.motion, None,
        );
        let here = avatar::position(e, at.motion);
        let from = std::array::from_fn(|i| (here[i] - at.camera[i]) as f32);
        let pose = entry.pose.as_ref().unwrap();
        let stand = add_world_translation(pose.local_stand, from);
        let (bx, bz) = avatar::Limbs::arm_bob(r.age as f32 + at.partial);
        let ((sx, cx), (sz, cz)) = (bx.sin_cos(), bz.sin_cos());
        let bob = (bx, bz, sx, cx, sz, cz);
        let (right, left) =
            compute_player_arms(stand, pose, r, pose.arm_rest(models, false), bob, None);
        let [head, body, right_leg, left_leg] =
            (pose.non_arm_limbs).map(|limb| add_world_translation(limb, from));
        let limbs = [head, body, right, left, right_leg, left_leg];
        (limbs, Figure::of_cape(r, stand, pose.body, here, at.motion))
    }

    /// The same as [`BlockEntityRenderer::add_player_parts`] has them.
    fn part_by_part(
        models: &ModelSet,
        (e, r): (&EntityRecord, &AvatarRecord),
        at: Moment,
        parts: &mut Vec<PartDraw>,
    ) -> ([Affine; 6], Figure) {
        let figure = Figure::new_with_cape(e, r, at, true, None);
        let mut limbs = [None; 7];
        parts.clear();
        models.draw_humanoid_cached(
            Model::Player,
            figure.transform,
            parts,
            &mut limbs,
            |limb, layer_bit, m| figure.place_fast(limb, layer_bit, 0x7F, m),
        );
        (std::array::from_fn(|i| limbs[i + 1].unwrap()), figure)
    }

    fn cape_place(models: &ModelSet, figure: &Figure, parts: &mut Vec<PartDraw>) -> Affine {
        parts.clear();
        models.draw_quads_by(Model::Cape, parts, |name, m| figure.place_cape(name, m));
        assert_eq!(parts.len(), 1);
        figure.cape_transform().then_inner(parts[0].transform)
    }

    /// One in the plan stands, swings its arms and trails its cape as one who is drawn
    /// part by part, whatever its entry was last posed for.
    #[test]
    fn a_player_in_the_plan_moves_as_one_drawn_by_parts() {
        use crate::block_entity::avatar::tests::{entity, player_model, record};
        use ruthenium_sim::avatar::{ArmPose, Chest};
        let models = player_model();
        assert!(models.player_overlays_direct(false) && models.armour_matches_player(false));
        let (mut entry, mut revs, mut parts) = (PlayerCacheEntry::default(), 0, Vec::new());
        let close = |a: Affine, b: Affine, what: &str| {
            for (a, b) in a.0.as_flattened().iter().zip(b.0.as_flattened()) {
                assert!((a - b).abs() < 2e-6, "{what}: {a} and {b}");
            }
        };
        let whack = |off_hand, kind| {
            let duration = 6;
            Some(Swing {
                off_hand,
                kind,
                duration,
            })
        };
        let swings = [None, whack(false, 1), None, whack(true, 1), whack(false, 2)];
        let (mut swung, mut stooped) = (0, 0);
        for n in 0..240 {
            let (mut e, mut r) = (entity(), record());
            r.age = 100 + n / 4;
            e.old_position = [8.0, 64.0, -3.0];
            e.position = [8.2, 64.1, -3.1];
            r.cloak = ([7.6, 63.9, -2.8], [7.8, 64.2, -2.9]);
            // Turning, walking, or neither.
            if n / 12 % 3 != 0 {
                r.body_rot = (n as f32, n as f32 + 20.0);
                r.head_rot = (n as f32 + 10.0, n as f32 + 40.0);
            }
            if n % 4 != 0 {
                r.walk_speed = (0.4, 0.7);
                r.walk_position = n as f32 * 0.7;
            }
            if n / 16 % 3 == 1 {
                e.pose = ruthenium_sim::entity::pose::CROUCHING;
                stooped += 1;
            }
            if n / 32 % 4 == 3 {
                e.vehicle = Some(9);
                r.vehicle_body = Some((5.0, 9.0));
            }
            r.chest = [Chest::Bare, Chest::Armour][n as usize / 8 % 2];
            r.left_handed = n / 40 % 2 == 1;
            r.right_arm = [ArmPose::Empty, ArmPose::Item, ArmPose::Block][n as usize / 5 % 3];
            r.swing = swings[n as usize / 7 % 5];
            r.swing_progress = [(0.1, 0.3), (0.0, 0.5), (0.5, 0.0)][n as usize % 3];
            swung += i32::from(r.swing.is_some());
            let at = Moment {
                partial: (n % 4) as f32 / 4.0,
                motion: (n % 5) as f32 / 5.0,
                camera: [3.0, 65.0, 1.0],
            };
            let (limbs, cape) = planned(&mut entry, &models, &mut revs, (&e, &r), at);
            let (want, whole) = part_by_part(&models, (&e, &r), at, &mut parts);
            for (i, (got, want)) in limbs.into_iter().zip(want).enumerate() {
                close(got, want, &format!("limb {i} at {n}"));
            }
            assert_eq!(cape.cape, whole.cape, "at {n}");
            let want = cape_place(&models, &whole, &mut parts);
            close(
                cape_place(&models, &cape, &mut parts),
                want,
                &format!("cape at {n}"),
            );
        }
        assert!(swung > 100 && stooped > 60);
    }

    /// A player whose skin or armour changed is drawn beside the plan until its key is
    /// made anew: a plan made in that frame must not have it as well.
    #[test]
    fn a_plan_leaves_out_who_is_drawn_beside_it() {
        use crate::block_entity::avatar::tests::record;
        let mut r = record();
        let look = Look {
            body: TextureId::MISSING,
            cape: Some(TextureId::MISSING),
            slim: false,
            blended: false,
            visible_layers: 0x7F,
            opaque_inners: 0,
        };
        let key = |worn_rev| PlayerAppearanceKey {
            body: look.body,
            slim: look.slim,
            spectator: false,
            parts_mask: 0x7F,
            opaque_inners: 0,
            hurt: false,
            worn_rev,
            held_rev: [0; 2],
        };
        let mut entry = PlayerCacheEntry {
            skin: Some((Arc::clone(&r.skin), 3, look)),
            worn_rev: 8,
            ..PlayerCacheEntry::default()
        };
        assert!(entry.look_of(&key(8), &r, 3, true).is_some());
        assert!(entry.look_of(&key(0), &r, 3, false).is_some());
        // Armour put on, taken off or looked up again; the skins loaded again.
        assert!(entry.look_of(&key(0), &r, 3, true).is_none());
        assert!(entry.look_of(&key(8), &r, 3, false).is_none());
        assert!(entry.look_of(&key(7), &r, 3, true).is_none());
        assert!(entry.look_of(&key(8), &r, 4, true).is_none());
        // Another skin, of which nothing is there yet.
        r.skin = record().skin;
        assert!(entry.look_of(&key(8), &r, 3, true).is_none());
        entry.skin = None;
        assert!(entry.look_of(&key(8), &r, 3, true).is_none());
    }

    /// The plan stays as it is for a tool that only wore a little, not for one that is
    /// drawn otherwise.
    #[test]
    fn a_worn_tool_is_drawn_as_it_was() {
        let part = CachedHeldPart {
            batch: (CUTOUT, 0, 7),
            quads: 6,
            local: Affine::IDENTITY,
            light_flags: 0,
            colour: WHITE,
            texture: TextureId::MISSING,
            glint: Glint::None,
            source: 1,
        };
        let held = |count: i32, parts: Vec<CachedHeldPart>| CachedHeldHand {
            slot: HeldSlotKey::from_stack(&Stack {
                item: 5,
                count,
                ..Stack::default()
            }),
            cast: false,
            left: false,
            left_handed: false,
            glint_active: false,
            glint_item_ready: false,
            assets_rev: 0,
            skins_rev: None,
            atlases: (None, None),
            local_time: None,
            block_animated: 0,
            plan_local: parts.first().map(|p| p.local),
            parts,
        };
        let old = held(1, vec![part]);
        assert!(old.draws_as(&held(2, vec![part])));
        let enchanted = CachedHeldPart {
            glint: Glint::Item,
            ..part
        };
        let other = CachedHeldPart { source: 2, ..part };
        let moved = CachedHeldPart {
            local: Affine::IDENTITY.translate([0.0, 1.0, 0.0]),
            ..part
        };
        for parts in [vec![enchanted], vec![other], vec![moved], vec![part; 2]] {
            assert!(!old.draws_as(&held(1, parts)));
        }
    }

    #[test]
    #[ignore = "a timing: run it alone in a release build, with --nocapture"]
    fn time_players_with_capes() {
        use crate::block_entity::avatar::tests::{entity, player_model, record};
        let models = player_model();
        let instance = |batch, quads, transform| Instance {
            batch,
            quads,
            transform,
            light: 0,
            colour: WHITE,
            texture: TextureId::MISSING,
            hurt: false,
            glint: Glint::None,
            source: 0,
        };
        for count in [30, 100, 400] {
            let players: Vec<_> = (0..count)
                .map(|n| {
                    let (mut e, mut r) = (entity(), record());
                    e.position[0] = f64::from(n);
                    r.body_rot = (n as f32, n as f32 + 20.0);
                    r.head_rot = r.body_rot;
                    r.walk_speed = (0.4, 0.7);
                    (e, r)
                })
                .collect();
            let mut entries: Vec<_> = players
                .iter()
                .map(|_| PlayerCacheEntry::default())
                .collect();
            let (mut revs, mut frame) = (0, 0);
            let (mut parts, mut instances) = (Vec::new(), Vec::new());
            let mut order = DrawOrder::default();
            let mut median = |beside_plan: bool| {
                let mut times: Vec<_> = (0..601)
                    .map(|_| {
                        frame += 1;
                        let at = Moment {
                            partial: (frame % 16) as f32 / 16.0,
                            motion: (frame % 16) as f32 / 16.0,
                            camera: [0.0; 3],
                        };
                        let from = std::time::Instant::now();
                        instances.clear();
                        for ((e, r), entry) in players.iter().zip(&mut entries) {
                            let figure = if beside_plan {
                                let (limbs, cape) = planned(entry, &models, &mut revs, (e, r), at);
                                std::hint::black_box(limbs);
                                cape
                            } else {
                                let (limbs, whole) = part_by_part(&models, (e, r), at, &mut parts);
                                instances.extend((parts.iter()).map(|p| {
                                    let batch = (SKIN, u32::from(p.over), p.first_quad);
                                    instance(batch, p.quads, p.transform)
                                }));
                                for piece in 0..4 {
                                    for p in models.direct_armour_parts(false, piece) {
                                        let limb = limbs[usize::from(p.cached_limb) - 1];
                                        let batch = (ARMOUR, piece as u32, p.first_quad);
                                        instances.push(instance(batch, p.quads, limb));
                                    }
                                }
                                whole
                            };
                            let place = cape_place(&models, &figure, &mut parts);
                            let batch = (SOLID, 0, parts[0].first_quad);
                            instances.push(instance(batch, parts[0].quads, place));
                        }
                        std::hint::black_box(draw_order(&instances, &mut order, false));
                        from.elapsed()
                    })
                    .collect();
                times.sort_unstable();
                times[300]
            };
            let (before, after) = (median(false), median(true));
            println!("{count} players with capes: {before:?} part by part, {after:?} in the plan");
        }
    }

    /// What the pictures read on first sight cost, from the player's own game
    /// (`RUTHENIUM_GAME_DIR`). The pack is opened anew each time, so that no page of the
    /// jar is mapped yet, and the threads have had time to go to sleep.
    #[test]
    #[ignore = "a timing: run it alone in a release build, with --nocapture"]
    fn time_pictures_read_on_first_sight() {
        use ruthenium_assets::{Pack, Resources};
        use std::time::{Duration, Instant};
        let Some(dir) = std::env::var_os("RUTHENIUM_GAME_DIR").map(std::path::PathBuf::from) else {
            eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
            return;
        };
        let time = |what: &str, work: &dyn Fn(&Arc<Resources>)| {
            let mut times: Vec<_> = (0..51)
                .map(|_| {
                    let pack = Pack::vanilla(
                        &dir.join("versions/26.3/client.jar"),
                        &dir.join("assets/indexes/34.json"),
                        &dir.join("assets/objects"),
                    )
                    .expect("vanilla pack");
                    let resources = Arc::new(Resources::new(vec![pack]));
                    std::thread::sleep(Duration::from_millis(50));
                    let from = Instant::now();
                    work(&resources);
                    from.elapsed()
                })
                .collect();
            times.sort_unstable();
            println!(
                "{what}: median {:?}, least {:?}, most {:?}",
                times[25], times[0], times[50]
            );
        };
        let read = |resources: &Resources, path: &str| {
            std::hint::black_box(entity_picture(resources, path, 16384)).expect(path);
        };
        let crowd = [
            "zombie/zombie",
            "skeleton/skeleton",
            "creeper/creeper",
            "spider/spider",
            "spider/spider_eyes",
            "enderman/enderman",
            "enderman/enderman_eyes",
            "witch/witch",
            "cow/cow_temperate",
            "pig/pig_temperate",
            "chicken/chicken_temperate",
            "sheep/sheep",
            "sheep/sheep_wool",
            "villager/villager",
            "equipment/humanoid/iron",
            "equipment/humanoid_leggings/iron",
        ];
        time("a zombie", &|r| read(r, crowd[0]));
        time("a crowd's 16", &|r| crowd.iter().for_each(|p| read(r, p)));
        time("the paintings' atlas", &|r| {
            std::hint::black_box(painting_atlas(r, 16384)).expect("paintings");
        });
        time("asking a thread for it", &|r| {
            let _ = std::hint::black_box(PaintingsBuild::default().poll(r, 16384));
        });
    }

    /// A paintings' atlas being built when the packs are replaced never turns up among the
    /// new packs' pictures, and one that can't be built is said to be none.
    #[test]
    fn a_paintings_atlas_of_the_packs_before_is_thrown_away() {
        use ruthenium_assets::{Image, Pack, Resources};
        let dir = std::env::temp_dir().join(format!("ruthenium-paintings-{}", std::process::id()));
        let packs = |name: &str, colour: u32| {
            let root = dir.join(name);
            let assets = root.join("assets/minecraft");
            std::fs::create_dir_all(assets.join("atlases")).unwrap();
            std::fs::create_dir_all(assets.join("textures/painting")).unwrap();
            std::fs::write(
                assets.join("atlases/paintings.json"),
                r#"{"sources": [{"type": "directory", "source": "painting", "prefix": ""}]}"#,
            )
            .unwrap();
            let mut picture = Image::new(16, 16);
            (0..256).for_each(|i| picture.set(i % 16, i / 16, colour));
            std::fs::write(
                assets.join("textures/painting/kebab.png"),
                picture.encode_png(),
            )
            .unwrap();
            std::fs::write(
                root.join("pack.mcmeta"),
                r#"{"pack": {"description": "", "min_format": 88, "max_format": 88}}"#,
            )
            .unwrap();
            Arc::new(Resources::new(vec![Pack::open(&root).unwrap()]))
        };
        let built = |build: &mut PaintingsBuild, packs: &Arc<Resources>, max_side: u32| loop {
            if let Poll::Ready(done) = build.poll(packs, max_side) {
                return done;
            }
            std::thread::yield_now();
        };
        let kebab = |paintings: &PaintingAssets| {
            let atlas = &paintings.atlas;
            let uv = paintings.sprites["minecraft:kebab"];
            let x = (uv[0] * atlas.width as f32) as usize;
            let y = (uv[1] * atlas.height as f32) as usize;
            let at = (y * atlas.width as usize + x) * 4;
            <[u8; 4]>::try_from(&atlas.rgba[at..at + 4]).unwrap()
        };
        let red = packs("red", 0xFFFF_0000);
        let blue = packs("blue", 0xFF00_00FF);

        let mut build = PaintingsBuild::default();
        let _ = build.poll(&red, 1024);
        build = PaintingsBuild::default();
        let paintings = built(&mut build, &blue, 1024).expect("the new packs' atlas");
        assert_eq!(kebab(&paintings), [0, 0, 255, 255]);
        // Taken, it is built again only when it is asked for again.
        assert!(build.0.is_none());
        let paintings = built(&mut build, &red, 1024).expect("the old packs' atlas");
        assert_eq!(kebab(&paintings), [255, 0, 0, 255]);
        assert!(built(&mut build, &red, 8).is_none(), "nothing fits");
        // So is one whose thread broke off: nothing waits for it for ever.
        let mut broken = PaintingsBuild(Some(channel().1));
        assert!(matches!(broken.poll(&red, 1024), Poll::Ready(None)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn player_plan_part_and_affine_match_plan_ssbo_gpu_layout() {
        assert_eq!(std::mem::size_of::<PlayerPlanPart>(), 16);
        assert_eq!(std::mem::size_of::<Affine>(), 48);
        let p = PlayerPlanPart {
            limb_idx: 0x1234_5678,
            player_idx: 0x01AB,
            flags: 0x0002, // bit 1 -> LIGHT_NEARER (0x1000_0000)
            colour: 0xDEAD_BEEF,
            texture: 0x0000_0042,
        };
        #[cfg(target_endian = "little")]
        {
            // SAFETY: `PlayerPlanPart` is `#[repr(C)]`, 16 bytes, no padding.
            let words: [u32; 4] = unsafe { std::mem::transmute(p) };
            assert_eq!(words[0], 0x1234_5678);
            assert_eq!(words[1] & 0xFFFF, 0x01AB);
            assert_eq!(words[1] >> 16, 0x0002);
            assert_eq!(((words[1] >> 16) & 2) << 27, 0x1000_0000);
            assert_eq!(words[2], 0xDEAD_BEEF);
            assert_eq!(words[3], 0x0000_0042);

            let a = Affine([
                [1.0, 2.0, 3.0, 4.0],
                [5.0, 6.0, 7.0, 8.0],
                [9.0, 10.0, 11.0, 12.0],
            ]);
            // SAFETY: `Affine` wraps `[[f32; 4]; 3]` = 48 contiguous bytes.
            let floats: [f32; 12] = unsafe { std::mem::transmute(a) };
            assert_eq!(
                floats,
                [
                    1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0
                ]
            );
        }
    }

    #[test]
    fn crowd_player_plan_layers_resolve_to_plan_ssbo_pipelines_with_full_fog() {
        // Full-fog PLAN_SSBO push layout: standard 112-byte `model_push` + 8 bytes (`limbs_base`, `lights_base`).
        assert_eq!(MODEL_PUSH_BYTES, 112);
        assert_eq!(MODEL_PUSH_BYTES + 8, 120);

        // Every layer & glint combination allowed by `run_plan_ok` in `rebuild_player_plan_or_emit`
        // (matching `crowd` mannequins: skins, outer layers, dyed/trimmed/glinted armour, held items, shields).
        let cases = [
            // SOLID (body opaque inners, opaque held items, shields)
            (PipelineId::ModelSolid, true, false),
            (PipelineId::ModelSolid, false, false),
            (PipelineId::ModelSolid, true, true),
            (PipelineId::ModelSolid, false, true),
            // CUTOUT (cutout held items, sealed leggings)
            (PipelineId::ModelCutout, true, false),
            (PipelineId::ModelCutout, false, false),
            (PipelineId::ModelCutout, true, true),
            (PipelineId::ModelCutout, false, true),
            // ARMOUR (2-pass: ModelCutout front + ModelCutoutBacks back, with/without glint)
            (PipelineId::ModelCutoutBacks, true, false),
            (PipelineId::ModelCutoutBacks, false, false),
            (PipelineId::ModelCutoutBacks, true, true),
            (PipelineId::ModelCutoutBacks, false, true),
            // CUTOUT_FACES (backface-culled cutout)
            (PipelineId::ModelCutoutFaces, true, false),
            (PipelineId::ModelCutoutFaces, false, false),
            // SKIN (translucent 2-sided)
            (PipelineId::ModelTranslucent, true, false),
            (PipelineId::ModelTranslucent, false, false),
            // SKIN_SORTED (translucent front-only, uniform & mixed texture)
            (PipelineId::ModelTranslucentFront, true, false),
            (PipelineId::ModelTranslucentFront, false, false),
        ];
        for (base, same_tex, has_glint) in cases {
            let specialised = match (base, same_tex, has_glint) {
                (PipelineId::ModelSolid, true, false) => PipelineId::ModelSolidPlain,
                (PipelineId::ModelSolid, false, false) => PipelineId::ModelSolidMixedPlain,
                (PipelineId::ModelSolid, true, true) => PipelineId::ModelSolidGlint,
                (PipelineId::ModelSolid, false, true) => PipelineId::ModelSolidMixedGlint,
                (PipelineId::ModelCutout, true, false) => PipelineId::ModelCutoutPlain,
                (PipelineId::ModelCutout, false, false) => PipelineId::ModelCutoutMixedPlain,
                (PipelineId::ModelCutout, true, true) => PipelineId::ModelCutoutGlint,
                (PipelineId::ModelCutout, false, true) => PipelineId::ModelCutoutMixedGlint,
                (PipelineId::ModelCutoutBacks, true, false) => PipelineId::ModelCutoutBacksPlain,
                (PipelineId::ModelCutoutBacks, false, false) => {
                    PipelineId::ModelCutoutBacksMixedPlain
                }
                (PipelineId::ModelCutoutBacks, true, true) => PipelineId::ModelCutoutBacksGlint,
                (PipelineId::ModelCutoutBacks, false, true) => {
                    PipelineId::ModelCutoutBacksMixedGlint
                }
                (PipelineId::ModelCutoutFaces, true, false) => PipelineId::ModelCutoutFacesPlain,
                (PipelineId::ModelCutoutFaces, false, false) => {
                    PipelineId::ModelCutoutFacesMixedPlain
                }
                (PipelineId::ModelTranslucent, true, false) => {
                    PipelineId::ModelTranslucentUniformPlain
                }
                (PipelineId::ModelTranslucent, false, false) => PipelineId::ModelTranslucentPlain,
                (PipelineId::ModelTranslucentFront, true, false) => {
                    PipelineId::ModelTranslucentFrontPlain
                }
                (PipelineId::ModelTranslucentFront, false, false) => {
                    PipelineId::ModelTranslucentFrontMixedPlain
                }
                _ => unreachable!(),
            };
            assert!(
                specialised.plan().is_some(),
                "expected PLAN_SSBO pipeline for ({base:?}, same_tex={same_tex}, has_glint={has_glint}) -> {specialised:?}"
            );
        }
    }
}
