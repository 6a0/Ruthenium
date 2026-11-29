//! Running Ruthenium's own Java exporters against the imported client jar,
//! and reading what they write.
//!
//! The exporter bundle (`ruthenium-exporters.jar`, built by `cargo xtask
//! exporters`) holds only original `dev/ruthenium/` classes and ships next to
//! the Ruthenium executable. Its output goes to `<cache>/versions/<id>/exports`.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::datagen::{StepError, run_logged};
use crate::hash::sha256_file;
use crate::import::Imported;
use crate::java::Java;
use crate::step;

mod animations;
mod creative;
mod tooltip;
pub use animations::{
    AnimChannelData, AnimInterp, AnimTarget, AnimationDef, Animations, KeyframeData,
    read_animations,
};
pub use creative::{
    CreativeEntryData, CreativeTabData, CreativeTabsData, PaintingData, read_creative_tabs,
};
pub use tooltip::{
    TooltipAttributeData, TooltipData, TooltipEffectData, TooltipPotionData, read_tooltip_data,
};

pub const BUNDLE_NAME: &str = "ruthenium-exporters.jar";
const MAIN_CLASS: &str = "dev.ruthenium.exporters.Main";
pub const ENTITY_DIMENSIONS: &str = "entity_dimensions.bin";
pub const BLOCK_PHYSICS: &str = "block_physics.bin";
pub const ITEM_CLASSES: &str = "item_classes.bin";
pub const BLOCK_BEHAVIOUR: &str = "block_behaviour.bin";
pub const BLOCK_RENDER: &str = "block_render.bin";
pub const MODEL_LAYERS: &str = "model_layers.bin";
pub const ANIMATIONS: &str = "animations.bin";
pub const BLOCK_SOUNDS: &str = "block_sounds.bin";
pub const CREATIVE_TABS: &str = "creative_tabs.bin";
pub const TOOLTIP: &str = "tooltip.bin";

/// The exporter bundle: `explicit`, then `RUTHENIUM_EXPORTERS`, then next to
/// the executable, then `../java/` from it (`target/java/` in a dev build).
pub fn find_bundle(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p.to_owned());
    }
    if let Some(p) = std::env::var_os("RUTHENIUM_EXPORTERS").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [
        dir.join(BUNDLE_NAME),
        dir.parent()?.join("java").join(BUNDLE_NAME),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

pub fn exports_dir(imported: &Imported) -> PathBuf {
    imported.dir.join("exports")
}

fn key(imported: &Imported, bundle: &Path) -> Result<String, StepError> {
    let bundle_hash = sha256_file(bundle)?;
    Ok(step::key(&["exporters-v1", &imported.key(), &bundle_hash]))
}

/// Whether the exports for this import and bundle already exist.
pub fn is_current(imported: &Imported, bundle: &Path) -> bool {
    key(imported, bundle).is_ok_and(|k| step::is_current(&exports_dir(imported), &k))
}

/// Runs the exporters unless their output for these inputs already exists.
pub fn run(java: &Java, imported: &Imported, bundle: &Path) -> Result<(PathBuf, bool), StepError> {
    let out = exports_dir(imported);
    let bundle = std::path::absolute(bundle)?;
    let key = key(imported, &bundle)?;
    let ran = step::run(&out, &key, |tmp| {
        let mut class_path = imported.class_path();
        class_path.push(bundle.clone());
        let class_path = std::env::join_paths(class_path)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        run_logged(
            Command::new(&java.path)
                .arg("-cp")
                .arg(class_path)
                .arg(MAIN_CLASS)
                .arg(tmp),
            imported,
            "exporters",
        )?;
        for file in [
            ENTITY_DIMENSIONS,
            BLOCK_PHYSICS,
            ITEM_CLASSES,
            BLOCK_BEHAVIOUR,
            BLOCK_RENDER,
            MODEL_LAYERS,
            ANIMATIONS,
            BLOCK_SOUNDS,
            CREATIVE_TABS,
            TOOLTIP,
        ] {
            let expected = tmp.join(file);
            if !expected.is_file() {
                return Err(StepError::MissingOutput(expected));
            }
        }
        Ok(())
    })?;
    Ok((out, ran))
}

/// What the exporter knows of an entity type (`entity_dimensions` v3).
#[derive(Debug, Clone, PartialEq)]
pub struct EntityTypeData {
    /// Network (registry) id.
    pub id: u32,
    /// e.g. `minecraft:player`.
    pub key: String,
    /// The type's default size (`EntityType.getDimensions`).
    pub width: f32,
    pub height: f32,
    pub eye_height: f32,
    /// The size ignores the entity's scale.
    pub fixed: bool,
    /// Ticks between the server's position updates (`EntityType.updateInterval`),
    /// `i32::MAX` for none.
    pub update_interval: i32,
    /// The simple names of the type's class and its superclasses up to `Entity`,
    /// nearest first; empty if the exporter couldn't tell the class.
    pub classes: Vec<String>,
    /// The synched-data fields those classes declare: `Class.FIELD`, the id and the
    /// serializer's id.
    pub fields: Vec<(String, u8, u8)>,
    /// The nearest static `BABY_DIMENSIONS` of those classes: width, height, fixed.
    pub baby: Option<(f32, f32, bool)>,
    /// The default size's passenger attachment points (where the n-th passenger sits),
    /// unrotated.
    pub passenger_points: Vec<[f64; 3]>,
    /// Its vehicle attachment points (where it sits on what it rides).
    pub vehicle_points: Vec<[f64; 3]>,
    /// A living type's default attributes (`DefaultAttributes`): key and base value.
    pub attributes: Vec<(String, f64)>,
}

impl EntityTypeData {
    /// Whether the type's class is or extends `class` (a simple name).
    pub fn is(&self, class: &str) -> bool {
        self.classes.iter().any(|c| c == class)
    }

    /// The id of the synched-data field `name` (`Class.FIELD`).
    pub fn field(&self, name: &str) -> Option<u8> {
        self.fields.iter().find(|f| f.0 == name).map(|f| f.1)
    }

    /// The id of the nearest class's field called `field` (just the field's name).
    pub fn nearest_field(&self, field: &str) -> Option<u8> {
        self.classes
            .iter()
            .find_map(|c| self.field(&format!("{c}.{field}")))
    }
}

/// Reads export files: `RTHX`, u32 version, name, then the payload. All
/// little-endian; strings are a u16 length and UTF-8.
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn open(bytes: &'a [u8], name: &str, version: u32) -> Result<Self, String> {
        let mut r = Reader { bytes, pos: 0 };
        if r.take(4)? != b"RTHX" {
            return Err("not a Ruthenium export file".into());
        }
        let v = r.u32()?;
        let n = r.string()?;
        if n != name || v != version {
            return Err(format!("expected {name} v{version}, found {n} v{v}"));
        }
        Ok(r)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.bytes.len());
        let end = end.ok_or_else(|| format!("truncated at byte {}", self.pos))?;
        let s = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }

    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }

    fn f64(&mut self) -> Result<f64, String> {
        let lo = u64::from(self.u32()?);
        let hi = u64::from(self.u32()?);
        Ok(f64::from_bits(lo | hi << 32))
    }

    fn string(&mut self) -> Result<String, String> {
        let len = u16::from_le_bytes(self.take(2)?.try_into().expect("2 bytes"));
        String::from_utf8(self.take(len.into())?.to_vec()).map_err(|e| e.to_string())
    }

    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().expect("2 bytes"),
        ))
    }

    /// A u16 count and that many `(name, value)` string pairs.
    fn fields(&mut self) -> Result<Vec<(String, String)>, String> {
        let n = self.u16()?;
        (0..n)
            .map(|_| Ok((self.string()?, self.string()?)))
            .collect()
    }

    /// A table of shapes: a count, then each shape's coordinates and cells.
    fn shapes(&mut self) -> Result<Vec<ShapeData>, String> {
        let n = self.u32()? as usize;
        let mut shapes = Vec::with_capacity(n.min(1 << 16));
        for _ in 0..n {
            let mut coords: [Vec<f64>; 3] = Default::default();
            for axis in &mut coords {
                let len = self.u32()? as usize;
                if len == 0 || len > 1024 {
                    return Err(format!("bad coordinate count {len}"));
                }
                *axis = (0..len).map(|_| self.f64()).collect::<Result<_, _>>()?;
            }
            let cells = (coords[0].len() - 1) * (coords[1].len() - 1) * (coords[2].len() - 1);
            let packed = self.take(cells.div_ceil(8))?;
            let full = (0..cells)
                .map(|i| packed[i / 8] >> (i % 8) & 1 != 0)
                .collect();
            shapes.push(ShapeData { coords, full });
        }
        Ok(shapes)
    }

    fn finish(&self) -> Result<(), String> {
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(format!("{} trailing bytes", self.bytes.len() - self.pos))
        }
    }
}

/// Parses `entity_dimensions.bin`.
pub fn read_entity_types(bytes: &[u8]) -> Result<Vec<EntityTypeData>, String> {
    let mut r = Reader::open(bytes, "entity_dimensions", 3)?;
    let count = r.u32()?;
    let mut out = Vec::with_capacity(count.min(4096) as usize);
    for _ in 0..count {
        let id = r.u32()?;
        let key = r.string()?;
        let (width, height, eye_height) = (r.f32()?, r.f32()?, r.f32()?);
        let fixed = r.u8()? != 0;
        let update_interval = r.u32()? as i32;
        let n = r.u8()?;
        let mut classes = Vec::with_capacity(n.into());
        for _ in 0..n {
            classes.push(r.string()?);
        }
        let n = r.u32()?;
        let mut fields = Vec::with_capacity(n.min(256) as usize);
        for _ in 0..n {
            fields.push((r.string()?, r.u8()?, r.u8()?));
        }
        let baby = match r.u8()? {
            0 => None,
            _ => Some((r.f32()?, r.f32()?, r.u8()? != 0)),
        };
        let mut points = || -> Result<Vec<[f64; 3]>, String> {
            let n = r.u8()?;
            (0..n).map(|_| Ok([r.f64()?, r.f64()?, r.f64()?])).collect()
        };
        let passenger_points = points()?;
        let vehicle_points = points()?;
        let attributes = match r.u8()? {
            0 => Vec::new(),
            _ => {
                let n = r.u32()?;
                (0..n)
                    .map(|_| Ok((r.string()?, r.f64()?)))
                    .collect::<Result<_, String>>()?
            }
        };
        out.push(EntityTypeData {
            id,
            key,
            width,
            height,
            eye_height,
            fixed,
            update_interval,
            classes,
            fields,
            baby,
            passenger_points,
            vehicle_points,
            attributes,
        });
    }
    r.finish()?;
    Ok(out)
}

/// A collision shape as the game stores it: the coordinates of its grid on each axis
/// (one more than the cells) and which cells are full.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeData {
    /// x, y and z coordinates.
    pub coords: [Vec<f64>; 3],
    /// Full cells, x outermost and z innermost.
    pub full: Vec<bool>,
}

/// How a block's position offsets its shape (`BlockBehaviour.OffsetType`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffsetData {
    pub vertical: bool,
    pub max_horizontal: f32,
    pub max_vertical: f32,
    /// The block moves its collision shape by the offset.
    pub collision: bool,
    /// The block moves its outline shape by the offset (short grass, for one, doesn't).
    pub outline: bool,
}

/// A block state's physics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatePhysics {
    /// Index into [`BlockPhysics::shapes`]; 0 is the empty shape.
    pub shape: u32,
    pub flags: u8,
    pub friction: f32,
    pub speed_factor: f32,
    pub jump_factor: f32,
    /// `BlockBehaviour.bounceRestitution` (slime blocks and beds bounce).
    pub bounce: f32,
    /// The state's fluid (`getFluidState`): bits 0-2 the type (`FLUID_*`), bit 3
    /// falling, bits 4-7 the amount.
    pub fluid: u8,
    /// `isFaceSturdy` at the origin, one bit per `Direction` ordinal (down, up, north,
    /// south, west, east).
    pub sturdy: u8,
    pub offset: Option<OffsetData>,
    /// Index into [`BlockPhysics::shapes`] of the outline shape (`getShape`, what the
    /// crosshair picks).
    pub outline: u32,
    /// Index of the interaction shape (`getInteractionShape`), which can change the
    /// face a pick reports.
    pub interaction_shape: u32,
    /// Whether the block's class overrides `useWithoutItem` ([`Self::USE_WITHOUT_ITEM`])
    /// and `useItemOn` ([`Self::USE_ITEM_ON`]).
    pub interaction: u8,
    /// How hard the block is to break (`getDestroySpeed`); -1 for blocks that can't be
    /// broken.
    pub destroy_time: f32,
    /// How much sky and block light the state takes away (`getLightDampening`).
    pub light_dampening: u8,
    /// How much light the state gives off (`getLightEmission`).
    pub light_emission: u8,
    /// `useShapeForLightOcclusion`.
    pub light_shape: bool,
    /// Indices into [`BlockPhysics::shapes`] of the state's light occlusion faces, one
    /// per `Direction` in ordinal order (`LightEngine.getOcclusionShape`): empty unless
    /// it occludes and uses its shape for light.
    pub occlusion: [u32; 6],
}

impl StatePhysics {
    pub const USE_WITHOUT_ITEM: u8 = 1;
    pub const USE_ITEM_ON: u8 = 2;

    pub const LARGE_SHAPE: u8 = 1;
    pub const DYNAMIC_SHAPE: u8 = 2;
    /// The shape depends on who collides (liquids, powder snow, scaffolding, moving
    /// pistons).
    pub const CONTEXT_SHAPE: u8 = 4;
    pub const OFFSET: u8 = 8;
    /// `isSuffocating` at the origin, for blocks with a rule of their own (blocks on the
    /// default rule are flagged `SUFFOCATES_BY_TAG` in `block_behaviour`).
    pub const SUFFOCATING: u8 = 16;
    /// The block is an `IceBlock` (ice, frosted ice).
    pub const ICE: u8 = 32;
    /// `requiresCorrectToolForDrops`.
    pub const REQUIRES_TOOL: u8 = 64;
    /// A `GameMasterBlock` (command, structure and jigsaw blocks...).
    pub const GAME_MASTER: u8 = 128;

    pub const FLUID_NONE: u8 = 0;
    pub const FLUID_WATER: u8 = 1;
    pub const FLUID_FLOWING_WATER: u8 = 2;
    pub const FLUID_LAVA: u8 = 3;
    pub const FLUID_FLOWING_LAVA: u8 = 4;
}

/// `block_physics.bin`: every block state's collision shape and movement factors.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockPhysics {
    pub shapes: Vec<ShapeData>,
    pub states: Vec<StatePhysics>,
}

/// Parses `block_physics.bin`.
pub fn read_block_physics(bytes: &[u8]) -> Result<BlockPhysics, String> {
    let mut r = Reader::open(bytes, "block_physics", 8)?;
    let shapes = r.shapes()?;
    let n = r.u32()? as usize;
    let mut states = Vec::with_capacity(n.min(1 << 17));
    for _ in 0..n {
        let shape = r.u32()?;
        if shape as usize >= shapes.len() {
            return Err(format!("shape {shape} out of range"));
        }
        let flags = r.u8()?;
        let (friction, speed_factor, jump_factor) = (r.f32()?, r.f32()?, r.f32()?);
        let bounce = r.f32()?;
        let (fluid, sturdy) = (r.u8()?, r.u8()?);
        if fluid & 7 > StatePhysics::FLUID_FLOWING_LAVA {
            return Err(format!("bad fluid {fluid}"));
        }
        let offset = if flags & StatePhysics::OFFSET != 0 {
            let vertical = r.u8()? == 2;
            let (max_horizontal, max_vertical) = (r.f32()?, r.f32()?);
            let moved = r.u8()?;
            Some(OffsetData {
                vertical,
                max_horizontal,
                max_vertical,
                collision: moved & 1 != 0,
                outline: moved & 2 != 0,
            })
        } else {
            None
        };
        let outline = r.u32()?;
        if outline as usize >= shapes.len() {
            return Err(format!("outline shape {outline} out of range"));
        }
        let interaction_shape = r.u32()?;
        if interaction_shape as usize >= shapes.len() {
            return Err(format!(
                "interaction shape {interaction_shape} out of range"
            ));
        }
        let interaction = r.u8()?;
        let destroy_time = r.f32()?;
        let light_dampening = r.u8()?;
        let light_emission = r.u8()?;
        let light_shape = r.u8()? != 0;
        let mut occlusion = [0; 6];
        for face in &mut occlusion {
            *face = r.u32()?;
            if *face as usize >= shapes.len() {
                return Err(format!("occlusion shape {face} out of range"));
            }
        }
        states.push(StatePhysics {
            shape,
            flags,
            friction,
            speed_factor,
            jump_factor,
            bounce,
            fluid,
            sturdy,
            offset,
            outline,
            interaction_shape,
            interaction,
            destroy_time,
            light_dampening,
            light_emission,
            light_shape,
            occlusion,
        });
    }
    r.finish()?;
    Ok(BlockPhysics { shapes, states })
}

/// What the exporter knows of an item's class (`item_classes` v2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemClassData {
    /// Network (registry) id.
    pub id: u32,
    /// e.g. `minecraft:bow`.
    pub key: String,
    /// The simple names of the item's class and its superclasses up to `Item`,
    /// nearest first.
    pub classes: Vec<String>,
    /// [`Self::USE`], [`Self::USE_ON`], [`Self::INTERACT_LIVING_ENTITY`],
    /// [`Self::RELEASE_USING`] (a class below `Item` declares the method) and
    /// [`Self::BLOCK_ITEM`].
    pub flags: u8,
    /// The block a `BlockItem` places (a block registry id).
    pub block: Option<u32>,
    /// The instance fields the item's classes declare below `Item`: `Class.field`
    /// and the value as the exporter writes it.
    pub fields: Vec<(String, String)>,
}

impl ItemClassData {
    pub const USE: u8 = 1;
    pub const USE_ON: u8 = 2;
    pub const INTERACT_LIVING_ENTITY: u8 = 4;
    pub const RELEASE_USING: u8 = 8;
    pub const BLOCK_ITEM: u8 = 16;

    /// Whether the item's class is or extends `class` (a simple name).
    pub fn is(&self, class: &str) -> bool {
        self.classes.iter().any(|c| c == class)
    }

    /// A field's value (`Class.field`).
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Parses `item_classes.bin`.
pub fn read_item_classes(bytes: &[u8]) -> Result<Vec<ItemClassData>, String> {
    let mut r = Reader::open(bytes, "item_classes", 2)?;
    let count = r.u32()?;
    let mut out = Vec::with_capacity(count.min(8192) as usize);
    for _ in 0..count {
        let id = r.u32()?;
        let key = r.string()?;
        let n = r.u8()?;
        let classes = (0..n).map(|_| r.string()).collect::<Result<_, _>>()?;
        let flags = r.u8()?;
        let block = if flags & ItemClassData::BLOCK_ITEM != 0 {
            Some(r.u32()?)
        } else {
            None
        };
        let fields = r.fields()?;
        out.push(ItemClassData {
            id,
            key,
            classes,
            flags,
            block,
            fields,
        });
    }
    r.finish()?;
    Ok(out)
}

/// What placing and using blocks needs of a block (`block_behaviour` v1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockBehaviourData {
    /// e.g. `minecraft:oak_door`.
    pub key: String,
    /// The simple names of the block's class and its superclasses up to
    /// `BlockBehaviour`, nearest first.
    pub classes: Vec<String>,
    /// For each behaviour (in [`BlockBehaviours::behaviours`] order), the index in
    /// [`Self::classes`] of the class that declares it ([`Self::NONE`]: none does).
    pub declared: Vec<u8>,
    /// `asItem` (an item registry id; air's is 0).
    pub item: u32,
    /// Fire's ignite and burn odds for the block (0: it doesn't burn).
    pub ignite_odds: u8,
    pub burn_odds: u8,
    /// The instance fields the block's classes declare below `Block`: `Class.field`
    /// and the value as the exporter writes it.
    pub fields: Vec<(String, String)>,
}

impl BlockBehaviourData {
    /// No class of the block declares the behaviour (only optional ones).
    pub const NONE: u8 = 255;

    /// Whether the block's class is or extends `class` (a simple name).
    pub fn is(&self, class: &str) -> bool {
        self.classes.iter().any(|c| c == class)
    }

    /// A field's value (`Class.field`).
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// A block state's flags and supporting faces (`block_behaviour` v4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StateBehaviour {
    /// [`Self::REPLACEABLE`] and the other flags.
    pub flags: u32,
    /// The note block instrument the state gives (`instrument()`, an index in
    /// [`BlockBehaviours::instruments`]).
    pub instrument: u8,
    /// For each `Direction` (ordinal order) three bits: `isFaceSturdy` with full,
    /// centre and rigid support.
    pub support: u32,
    /// `getSignal` and `getDirectSignal` towards each direction (signal sources only).
    pub signal: [u8; 6],
    pub direct_signal: [u8; 6],
}

impl StateBehaviour {
    /// `canBeReplaced()`: the state's `replaceable` property.
    pub const REPLACEABLE: u32 = 1;
    /// `isSolid()` (the legacy flag).
    pub const SOLID: u32 = 2;
    pub const SIGNAL_SOURCE: u32 = 8;
    /// `isRedstoneConductor` at the origin of an empty level.
    pub const REDSTONE_CONDUCTOR: u32 = 16;
    /// `isCollisionShapeFullBlock`.
    pub const COLLISION_FULL_BLOCK: u32 = 32;
    pub const BLOCK_ENTITY: u32 = 64;
    /// `liquid()`.
    pub const LIQUID: u32 = 128;
    pub const SOLID_RENDER: u32 = 256;
    pub const CAN_OCCLUDE: u32 = 512;
    pub const IGNITED_BY_LAVA: u32 = 1024;
    pub const AIR: u32 = 2048;
    pub const RANDOMLY_TICKING: u32 = 4096;
    pub const ANALOG_OUTPUT: u32 = 8192;
    /// Suffocates by the default rule: in the `causes_suffocation` tag with a full
    /// collision shape (the tag is the server's, so it isn't known when exporting).
    pub const SUFFOCATES_BY_TAG: u32 = 16384;
    /// Bits 15 to 17 of the flags: `getPistonPushReaction()` (`PushReaction`'s ordinal:
    /// push-pull, push, popped, immoveable, ignore-entity).
    pub const PUSH_REACTION_SHIFT: u32 = 15;

    /// `getPistonPushReaction()`: 0 push-pull, 1 push only, 2 popped, 3 immoveable,
    /// 4 ignore-entity.
    pub fn push_reaction(&self) -> u8 {
        (self.flags >> Self::PUSH_REACTION_SHIFT & 7) as u8
    }

    /// `isFaceSturdy` for a direction's face (ordinal) and support type (0 full,
    /// 1 centre, 2 rigid).
    pub fn sturdy(&self, direction: usize, support: usize) -> bool {
        self.support >> (direction * 3 + support) & 1 != 0
    }
}

/// `block_behaviour.bin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockBehaviours {
    /// The note block instruments in order: name (`harp`), and whether it plays from
    /// above a note block (mob heads).
    pub instruments: Vec<(String, bool)>,
    /// The behaviours each block lists the declaring class of, in order
    /// (`getStateForPlacement`, `updateShape`...).
    pub behaviours: Vec<String>,
    pub blocks: Vec<BlockBehaviourData>,
    pub states: Vec<StateBehaviour>,
}

/// Parses `block_behaviour.bin`.
pub fn read_block_behaviour(bytes: &[u8]) -> Result<BlockBehaviours, String> {
    let mut r = Reader::open(bytes, "block_behaviour", 4)?;
    let n = r.u8()?;
    let instruments = (0..n)
        .map(|_| Ok((r.string()?, r.u8()? != 0)))
        .collect::<Result<Vec<_>, String>>()?;
    let m = r.u8()?;
    let behaviours: Vec<String> = (0..m).map(|_| r.string()).collect::<Result<_, _>>()?;
    let n = r.u32()?;
    let mut blocks = Vec::with_capacity(n.min(1 << 13) as usize);
    for _ in 0..n {
        let key = r.string()?;
        let c = r.u8()?;
        let classes: Vec<String> = (0..c).map(|_| r.string()).collect::<Result<_, _>>()?;
        let declared: Vec<u8> = (0..m).map(|_| r.u8()).collect::<Result<_, _>>()?;
        if let Some(d) = declared
            .iter()
            .find(|&&d| d != BlockBehaviourData::NONE && usize::from(d) >= classes.len())
        {
            return Err(format!("{key}: declaring class {d} out of range"));
        }
        let item = r.u32()?;
        let (ignite_odds, burn_odds) = (r.u8()?, r.u8()?);
        let fields = r.fields()?;
        blocks.push(BlockBehaviourData {
            key,
            classes,
            declared,
            item,
            ignite_odds,
            burn_odds,
            fields,
        });
    }
    let n = r.u32()?;
    let mut states = Vec::with_capacity(n.min(1 << 17) as usize);
    for _ in 0..n {
        let flags = r.u32()?;
        let instrument = r.u8()?;
        if usize::from(instrument) >= instruments.len() {
            return Err(format!("instrument {instrument} out of range"));
        }
        let support = r.u32()?;
        let mut s = StateBehaviour {
            flags,
            instrument,
            support,
            ..StateBehaviour::default()
        };
        if flags & StateBehaviour::SIGNAL_SOURCE != 0 {
            for v in &mut s.signal {
                *v = r.u8()?;
            }
            for v in &mut s.direct_signal {
                *v = r.u8()?;
            }
        }
        states.push(s);
    }
    r.finish()?;
    Ok(BlockBehaviours {
        instruments,
        behaviours,
        blocks,
        states,
    })
}

/// The rule by which a block leaves out faces against particular neighbours
/// (`skipRendering`), by the class that decides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SkipRule {
    #[default]
    None,
    /// Against a neighbour of the same block (glass, ice, slime, powder snow).
    SameBlock,
    /// Leaves against leaves, when leaves are drawn opaque (the graphics setting).
    Leaves,
    /// Bars and panes: against the same block, or bars of another kind that connect
    /// back; vertically always, sideways where both connect.
    Bars,
    /// Mangrove roots above and below each other.
    MangroveRoots,
    /// A liquid against the same fluid.
    SameFluid,
}

/// What a tinted face's colour comes from in a world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldTint {
    /// 0xAARRGGBB, as the game gives it.
    Constant(u32),
    Grass,
    Foliage,
    DryFoliage,
    Water,
}

/// One tint layer of a block state (a model's `tintindex` picks one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TintLayer {
    /// The colour outside a world (0xAARRGGBB); `None`: the grass colour map's
    /// default.
    pub hand: Option<u32>,
    pub world: WorldTint,
    /// How far above the block the biomes are read (-1: the upper half of a double
    /// plant reads at its lower half).
    pub dy: i8,
}

/// What drawing a block state needs beyond its model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRender {
    pub flags: u8,
    pub skip: SkipRule,
    /// Indices into [`BlockRender::shapes`] of the state's face occlusion shapes, one
    /// per `Direction` in ordinal order (`getFaceOcclusionShape`).
    pub occlusion: [u32; 6],
    pub tints: Vec<TintLayer>,
    /// Where, from the block, the position lies whose seed picks the state's model
    /// variants (`getSeed`: the lower half of a door or a double plant, a bed's head).
    pub seed_offset: [i8; 3],
}

impl StateRender {
    /// Drawn from its model (`RenderShape.MODEL`).
    pub const MODEL: u8 = 1;
    /// `emissiveRendering`: drawn at full light.
    pub const EMISSIVE: u8 = 2;
    /// A `LeavesBlock`.
    pub const LEAVES: u8 = 4;
    /// `getShadeBrightness` is 0.2 (else 1): the state darkens the corners of faces
    /// beside it under smooth lighting.
    pub const DARK: u8 = 8;
}

/// `block_render.bin`: what drawing every block state needs beyond its model.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockRender {
    pub shapes: Vec<ShapeData>,
    pub states: Vec<StateRender>,
}

/// Parses `block_render.bin`.
pub fn read_block_render(bytes: &[u8]) -> Result<BlockRender, String> {
    let mut r = Reader::open(bytes, "block_render", 2)?;
    let shapes = r.shapes()?;
    let n = r.u32()? as usize;
    let mut states = Vec::with_capacity(n.min(1 << 17));
    for _ in 0..n {
        let flags = r.u8()?;
        let skip = match r.u8()? {
            0 => SkipRule::None,
            1 => SkipRule::SameBlock,
            2 => SkipRule::Leaves,
            3 => SkipRule::Bars,
            4 => SkipRule::MangroveRoots,
            5 => SkipRule::SameFluid,
            other => return Err(format!("unknown skip rule {other}")),
        };
        let mut occlusion = [0; 6];
        for face in &mut occlusion {
            *face = r.u32()?;
            if *face as usize >= shapes.len() {
                return Err(format!("occlusion shape {face} out of range"));
            }
        }
        let layers = r.u8()?;
        let mut tints = Vec::with_capacity(usize::from(layers));
        for _ in 0..layers {
            let (default, colour) = (r.u8()? != 0, r.u32()?);
            let (kind, constant) = (r.u8()?, r.u32()?);
            let dy = r.u8()? as i8;
            tints.push(TintLayer {
                hand: (!default).then_some(colour),
                world: match kind {
                    0 => WorldTint::Constant(constant),
                    1 => WorldTint::Grass,
                    2 => WorldTint::Foliage,
                    3 => WorldTint::DryFoliage,
                    4 => WorldTint::Water,
                    other => return Err(format!("unknown tint source {other}")),
                },
                dy,
            });
        }
        let seed_offset = [r.u8()? as i8, r.u8()? as i8, r.u8()? as i8];
        states.push(StateRender {
            flags,
            skip,
            occlusion,
            tints,
            seed_offset,
        });
    }
    r.finish()?;
    Ok(BlockRender { shapes, states })
}

/// One face of a cube of a model part.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelFace {
    pub normal: [f32; 3],
    /// Four corners: position in sixteenths of a block, then u and v from 0 to 1.
    pub corners: [[f32; 5]; 4],
}

/// A part of a model (`ModelPart`): its initial pose, its faces and the parts it carries.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPart {
    /// In sixteenths of a block.
    pub position: [f32; 3],
    /// Radians about x, y and z.
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
    /// The faces of all its cubes, in order.
    pub faces: Vec<ModelFace>,
    /// By name, in the names' order.
    pub children: Vec<(String, ModelPart)>,
}

impl ModelPart {
    pub fn child(&self, name: &str) -> Option<&ModelPart> {
        let i = self
            .children
            .binary_search_by(|(n, _)| n.as_str().cmp(name))
            .ok()?;
        Some(&self.children[i].1)
    }
}

/// `model_layers.bin`: the geometry of every entity and block entity model layer.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelLayers {
    /// By name (`minecraft:chest#main`), in the names' order.
    layers: Vec<(String, ModelPart)>,
}

impl ModelLayers {
    pub fn get(&self, name: &str) -> Option<&ModelPart> {
        let i = self
            .layers
            .binary_search_by(|(n, _)| n.as_str().cmp(name))
            .ok()?;
        Some(&self.layers[i].1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &ModelPart)> {
        self.layers.iter().map(|(n, p)| (n.as_str(), p))
    }
}

/// Of layers by their names, in any order.
impl FromIterator<(String, ModelPart)> for ModelLayers {
    fn from_iter<T: IntoIterator<Item = (String, ModelPart)>>(layers: T) -> ModelLayers {
        let mut layers: Vec<_> = layers.into_iter().collect();
        layers.sort_by(|a, b| a.0.cmp(&b.0));
        ModelLayers { layers }
    }
}

/// Parts inside parts at most: the game's models stay far below, a broken file must not
/// overflow the stack.
const MAX_PART_DEPTH: usize = 64;

fn model_part(r: &mut Reader<'_>, depth: usize) -> Result<ModelPart, String> {
    if depth > MAX_PART_DEPTH {
        return Err("model parts nested too deeply".to_owned());
    }
    let mut triple = || -> Result<[f32; 3], String> { Ok([r.f32()?, r.f32()?, r.f32()?]) };
    let (position, rotation, scale) = (triple()?, triple()?, triple()?);
    let mut faces = Vec::new();
    for _ in 0..r.u32()? {
        for _ in 0..r.u8()? {
            let normal = [r.f32()?, r.f32()?, r.f32()?];
            let mut corners = [[0.0; 5]; 4];
            for value in corners.as_flattened_mut() {
                *value = r.f32()?;
            }
            faces.push(ModelFace { normal, corners });
        }
    }
    let mut children: Vec<(String, ModelPart)> = Vec::new();
    for _ in 0..r.u32()? {
        let name = r.string()?;
        if children.last().is_some_and(|(last, _)| *last >= name) {
            return Err(format!("model part {name} out of order"));
        }
        children.push((name, model_part(r, depth + 1)?));
    }
    Ok(ModelPart {
        position,
        rotation,
        scale,
        faces,
        children,
    })
}

/// Parses `model_layers.bin`.
pub fn read_model_layers(bytes: &[u8]) -> Result<ModelLayers, String> {
    let mut r = Reader::open(bytes, "model_layers", 1)?;
    let mut layers: Vec<(String, ModelPart)> = Vec::new();
    for _ in 0..r.u32()? {
        let name = r.string()?;
        if layers.last().is_some_and(|(last, _)| *last >= name) {
            return Err(format!("model layer {name} out of order"));
        }
        layers.push((name, model_part(&mut r, 0)?));
    }
    r.finish()?;
    Ok(ModelLayers { layers })
}

/// One of the game's `SoundType`s: what a block sounds like.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundTypeData {
    pub volume: f32,
    pub pitch: f32,
    pub break_sound: String,
    pub step: String,
    pub place: String,
    pub hit: String,
    pub fall: String,
}

/// `block_sounds` v1: the sound types, and each block state's, by state id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockSoundsData {
    pub types: Vec<SoundTypeData>,
    pub states: Vec<u32>,
}

/// Parses `block_sounds.bin`.
pub fn read_block_sounds(bytes: &[u8]) -> Result<BlockSoundsData, String> {
    let mut r = Reader::open(bytes, "block_sounds", 1)?;
    let n = r.u32()? as usize;
    let mut types = Vec::with_capacity(n.min(4096));
    for _ in 0..n {
        types.push(SoundTypeData {
            volume: r.f32()?,
            pitch: r.f32()?,
            break_sound: r.string()?,
            step: r.string()?,
            place: r.string()?,
            hit: r.string()?,
            fall: r.string()?,
        });
    }
    let n = r.u32()? as usize;
    let mut states = Vec::with_capacity(n.min(1 << 20));
    for _ in 0..n {
        let t = r.u32()?;
        if t as usize >= types.len() {
            return Err(format!("sound type {t} of {}", types.len()));
        }
        states.push(t);
    }
    r.finish()?;
    Ok(BlockSoundsData { types, states })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_block_sounds() {
        let mut b = b"RTHX".to_vec();
        b.extend(1u32.to_le_bytes());
        string(&mut b, "block_sounds");
        b.extend(1u32.to_le_bytes());
        b.extend(1.0f32.to_le_bytes());
        b.extend(0.8f32.to_le_bytes());
        for s in ["b", "s", "p", "h", "f"] {
            string(&mut b, s);
        }
        b.extend(2u32.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        let d = read_block_sounds(&b).unwrap();
        assert_eq!((d.types.len(), d.states.as_slice()), (1, &[0, 0][..]));
        assert_eq!((d.types[0].pitch, d.types[0].fall.as_str()), (0.8, "f"));
        // A state naming a type that isn't there.
        let n = b.len();
        b[n - 4] = 1;
        assert!(read_block_sounds(&b).is_err());
    }

    /// A part with `faces` faces in one cube, without its children.
    fn part(out: &mut Vec<u8>, x: f32, faces: u8) {
        for f in [x, 0.0, 0.0, 0.0, 0.5, 0.0, 1.0, 1.0, 1.0] {
            out.extend(f.to_le_bytes());
        }
        out.extend(1u32.to_le_bytes());
        out.push(faces);
        for face in 0..faces {
            for i in 0..23u8 {
                out.extend(f32::from(face * 23 + i).to_le_bytes());
            }
        }
    }

    #[test]
    fn reads_model_layers() {
        let mut b = b"RTHX".to_vec();
        b.extend(1u32.to_le_bytes());
        string(&mut b, "model_layers");
        b.extend(1u32.to_le_bytes());
        string(&mut b, "example:box#main");
        part(&mut b, 0.0, 0);
        b.extend(2u32.to_le_bytes());
        let first_child = b.len();
        string(&mut b, "bottom");
        part(&mut b, 1.0, 2);
        b.extend(0u32.to_le_bytes());
        string(&mut b, "lid");
        part(&mut b, 2.0, 1);
        b.extend(0u32.to_le_bytes());
        let layers = read_model_layers(&b).unwrap();
        assert_eq!(layers.iter().count(), 1);
        let root = layers.get("example:box#main").unwrap();
        assert!(layers.get("example:box#other").is_none() && root.faces.is_empty());
        assert_eq!((root.rotation, root.scale), ([0.0, 0.5, 0.0], [1.0; 3]));
        let bottom = root.child("bottom").unwrap();
        assert_eq!((bottom.position[0], bottom.faces.len()), (1.0, 2));
        assert_eq!(bottom.faces[1].normal, [23.0, 24.0, 25.0]);
        assert_eq!(bottom.faces[0].corners[0], [3.0, 4.0, 5.0, 6.0, 7.0]);
        assert_eq!(bottom.faces[1].corners[3], [41.0, 42.0, 43.0, 44.0, 45.0]);
        assert_eq!(root.child("lid").unwrap().faces.len(), 1);
        assert!(root.child("lock").is_none());
        // Cut short, longer than it says, or with parts out of order: errors.
        assert!(read_model_layers(&b[..b.len() - 1]).is_err());
        let mut bad = b.clone();
        bad.push(0);
        assert!(read_model_layers(&bad).is_err());
        let mut bad = b.clone();
        bad[first_child + 2] = b'z';
        assert!(read_model_layers(&bad).is_err());
    }

    fn string(out: &mut Vec<u8>, s: &str) {
        out.extend((s.len() as u16).to_le_bytes());
        out.extend(s.as_bytes());
    }

    #[test]
    fn reads_block_render() {
        let mut b = b"RTHX".to_vec();
        b.extend(2u32.to_le_bytes());
        string(&mut b, "block_render");
        // Two shapes: the empty one (a single empty cell) and the full block.
        b.extend(2u32.to_le_bytes());
        for full in [0u8, 1] {
            for _ in 0..3 {
                b.extend(2u32.to_le_bytes());
                b.extend(0f64.to_le_bytes());
                b.extend(1f64.to_le_bytes());
            }
            b.push(full);
        }
        b.extend(2u32.to_le_bytes());
        // A plain cube.
        b.push(StateRender::MODEL | StateRender::DARK);
        b.push(0);
        for _ in 0..6 {
            b.extend(1u32.to_le_bytes());
        }
        b.push(0);
        b.extend([0, 0, 0]);
        // The upper half of a double plant: no faces, and a grass tint read one below.
        b.push(StateRender::MODEL | StateRender::LEAVES);
        b.push(2);
        for _ in 0..6 {
            b.extend(0u32.to_le_bytes());
        }
        b.push(2);
        b.push(1);
        b.extend(0u32.to_le_bytes());
        b.push(1);
        b.extend(0u32.to_le_bytes());
        b.push(0xFF);
        b.push(0);
        b.extend(0xFF9E_D1DCu32.to_le_bytes());
        b.push(0);
        b.extend(0xFF20_8030u32.to_le_bytes());
        b.push(0);
        b.extend([0, 0xFF, 0]);
        let r = read_block_render(&b).unwrap();
        assert_eq!(r.shapes.len(), 2);
        assert_eq!(r.shapes[1].full, vec![true]);
        assert_eq!(r.states[0].occlusion, [1; 6]);
        assert_eq!(r.states[0].flags, StateRender::MODEL | StateRender::DARK);
        assert_eq!(r.states[0].skip, SkipRule::None);
        assert!(r.states[0].tints.is_empty());
        assert_eq!(r.states[1].skip, SkipRule::Leaves);
        assert_eq!(r.states[0].seed_offset, [0, 0, 0]);
        assert_eq!(r.states[1].seed_offset, [0, -1, 0]);
        assert_eq!(
            r.states[1].tints,
            vec![
                TintLayer {
                    hand: None,
                    world: WorldTint::Grass,
                    dy: -1
                },
                TintLayer {
                    hand: Some(0xFF9E_D1DC),
                    world: WorldTint::Constant(0xFF20_8030),
                    dy: 0
                },
            ]
        );
        // An unknown rule, and bytes left over, are errors.
        let mut bad = b.clone();
        bad.push(0);
        assert!(read_block_render(&bad).is_err());
        assert!(read_block_render(&b[..b.len() - 1]).is_err());
    }

    #[test]
    fn reads_item_classes() {
        let mut b = b"RTHX".to_vec();
        b.extend(2u32.to_le_bytes());
        string(&mut b, "item_classes");
        b.extend(2u32.to_le_bytes());
        b.extend(9u32.to_le_bytes());
        string(&mut b, "example:bow");
        b.push(3);
        for c in ["BowItem", "ProjectileWeaponItem", "Item"] {
            string(&mut b, c);
        }
        b.push(ItemClassData::USE | ItemClassData::RELEASE_USING);
        b.extend(0u16.to_le_bytes());
        b.extend(10u32.to_le_bytes());
        string(&mut b, "example:torch");
        b.push(2);
        for c in ["StandingAndWallBlockItem", "BlockItem"] {
            string(&mut b, c);
        }
        b.push(ItemClassData::USE_ON | ItemClassData::BLOCK_ITEM);
        b.extend(7u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        string(&mut b, "StandingAndWallBlockItem.wallBlock");
        string(&mut b, "example:wall_torch");
        let items = read_item_classes(&b).unwrap();
        assert_eq!(items[0].key, "example:bow");
        assert!(items[0].is("ProjectileWeaponItem") && !items[0].is("BlockItem"));
        assert_eq!((items[0].flags, items[0].block), (9, None));
        assert_eq!(items[1].block, Some(7));
        assert_eq!(
            items[1].field("StandingAndWallBlockItem.wallBlock"),
            Some("example:wall_torch")
        );
        assert!(read_item_classes(&b[..b.len() - 1]).is_err());
    }

    #[test]
    fn reads_block_behaviour() {
        let mut b = b"RTHX".to_vec();
        b.extend(4u32.to_le_bytes());
        string(&mut b, "block_behaviour");
        b.push(2);
        string(&mut b, "harp");
        b.push(0);
        string(&mut b, "zombie");
        b.push(1);
        b.push(2);
        string(&mut b, "getStateForPlacement");
        string(&mut b, "useWithoutItem");
        b.extend(1u32.to_le_bytes());
        string(&mut b, "example:door");
        b.push(3);
        for c in ["DoorBlock", "Block", "BlockBehaviour"] {
            string(&mut b, c);
        }
        b.extend([0, 0]);
        b.extend(5u32.to_le_bytes());
        b.extend([5, 20]);
        b.extend(1u16.to_le_bytes());
        string(&mut b, "DoorBlock.type");
        string(&mut b, "BlockSetType[name=oak]");
        b.extend(2u32.to_le_bytes());
        b.extend(StateBehaviour::REPLACEABLE.to_le_bytes());
        b.push(0);
        b.extend(0u32.to_le_bytes());
        b.extend(
            (StateBehaviour::SIGNAL_SOURCE | 3 << StateBehaviour::PUSH_REACTION_SHIFT)
                .to_le_bytes(),
        );
        b.push(1);
        b.extend((1u32 << 5).to_le_bytes());
        b.extend([15, 15, 15, 15, 15, 15, 0, 15, 0, 0, 0, 0]);
        let data = read_block_behaviour(&b).unwrap();
        assert_eq!(data.behaviours, ["getStateForPlacement", "useWithoutItem"]);
        assert_eq!(data.instruments[1], ("zombie".to_owned(), true));
        assert_eq!(data.states[1].instrument, 1);
        let door = &data.blocks[0];
        assert!(door.is("DoorBlock") && door.field("DoorBlock.type").is_some());
        assert_eq!((door.item, door.ignite_odds, door.burn_odds), (5, 5, 20));
        assert_eq!(data.states[0].flags, StateBehaviour::REPLACEABLE);
        assert!(data.states[1].sturdy(1, 2) && !data.states[1].sturdy(1, 0));
        assert_eq!(data.states[1].direct_signal[1], 15);
        assert_eq!(
            (
                data.states[0].push_reaction(),
                data.states[1].push_reaction()
            ),
            (0, 3)
        );
        assert!(read_block_behaviour(&b[..b.len() - 1]).is_err());
    }

    #[test]
    fn reads_entity_types() {
        let mut b = b"RTHX".to_vec();
        b.extend(3u32.to_le_bytes());
        string(&mut b, "entity_dimensions");
        b.extend(1u32.to_le_bytes());
        b.extend(7u32.to_le_bytes());
        string(&mut b, "example:thing");
        for f in [0.5f32, 1.25, 1.0] {
            b.extend(f.to_bits().to_le_bytes());
        }
        b.push(1);
        b.extend(3u32.to_le_bytes());
        b.push(2);
        string(&mut b, "Thing");
        string(&mut b, "Entity");
        b.extend(1u32.to_le_bytes());
        string(&mut b, "Entity.DATA_POSE");
        b.extend([6, 20]);
        b.push(1);
        for f in [0.25f32, 0.5] {
            b.extend(f.to_bits().to_le_bytes());
        }
        b.push(0);
        // One passenger point, no vehicle point.
        b.push(1);
        for v in [0.0f64, 1.5, -0.25] {
            b.extend(v.to_bits().to_le_bytes());
        }
        b.push(0);
        // Default attributes: one.
        b.push(1);
        b.extend(1u32.to_le_bytes());
        string(&mut b, "minecraft:step_height");
        b.extend(1.0f64.to_bits().to_le_bytes());
        let types = read_entity_types(&b).unwrap();
        assert_eq!(
            types,
            [EntityTypeData {
                id: 7,
                key: "example:thing".into(),
                width: 0.5,
                height: 1.25,
                eye_height: 1.0,
                fixed: true,
                update_interval: 3,
                classes: vec!["Thing".into(), "Entity".into()],
                fields: vec![("Entity.DATA_POSE".into(), 6, 20)],
                baby: Some((0.25, 0.5, false)),
                passenger_points: vec![[0.0, 1.5, -0.25]],
                vehicle_points: Vec::new(),
                attributes: vec![("minecraft:step_height".into(), 1.0)],
            }]
        );
        assert!(types[0].is("Entity") && !types[0].is("LivingEntity"));
        assert_eq!(types[0].nearest_field("DATA_POSE"), Some(6));
        assert!(read_entity_types(&b[..b.len() - 1]).is_err());
        let mut extra = b.clone();
        extra.push(0);
        assert!(read_entity_types(&extra).is_err());
    }
}
