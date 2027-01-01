//! Item models: what each item definition (`items/*.json`) draws for a stack, as 26.3
//! resolves it (`client/renderer/item/**`), and the models' quads (`models/item/**`,
//! block models, and the flat models the game makes of an item's pictures).
//!
//! A definition is a tree: models at its leaves, and above them choices by what the
//! stack is and what its holder does. [`ItemModels::resolve`] walks it for one stack and
//! gives the leaves to draw.

use std::borrow::Cow;
use std::collections::HashMap;
use std::rc::Rc;

use serde_json::Value;

use crate::atlas::{Atlas, Sprite};
use crate::id::Id;
use crate::image::{Image, alpha};
use crate::limits::Limits;
use crate::model::{
    BakedQuad, Element, Face, Layer, Material, ModelFiles, ModelRotation, RawModel,
    TransparencyCache, Vec3, bake_elements_with, bake_quad_with, parse_model_limited,
};
use crate::resources::Resources;

/// How a model is placed where it is shown (`ItemTransform`): turned by `rotation`
/// (degrees about x, y and z), moved by `translation` (blocks) and scaled.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemTransform {
    pub rotation: [f32; 3],
    pub translation: [f32; 3],
    pub scale: [f32; 3],
}

fn finite_f32(v: &Value, default: f32) -> f32 {
    v.as_f64()
        .map(|f| f as f32)
        .filter(|f| f.is_finite())
        .unwrap_or(default)
}

fn floats(v: Option<&Value>, default: [f32; 3]) -> [f32; 3] {
    match v.and_then(Value::as_array) {
        Some(a) if a.len() == 3 => std::array::from_fn(|i| finite_f32(&a[i], default[i])),
        _ => default,
    }
}

/// A model file's `display`: the places it names, each with its transform. A file that
/// places the right hand and not the left places the left as the right.
pub(crate) fn parse_display(v: Option<&Value>) -> Vec<(String, ItemTransform)> {
    let Some(map) = v.and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut out: Vec<(String, ItemTransform)> = map
        .iter()
        .filter(|(_, t)| t.is_object())
        .map(|(place, t)| {
            let translation = floats(t.get("translation"), [0.0; 3]);
            let scale = floats(t.get("scale"), [1.0; 3]);
            let transform = ItemTransform {
                rotation: floats(t.get("rotation"), [0.0; 3]).map(|c| c.clamp(-3600.0, 3600.0)),
                // Sixteenths, and never farther than five blocks or larger than four times.
                translation: translation.map(|c| (c * 0.0625).clamp(-5.0, 5.0)),
                scale: scale.map(|c| c.clamp(-4.0, 4.0)),
            };
            (place.clone(), transform)
        })
        .collect();
    for (left, right) in [
        ("thirdperson_lefthand", "thirdperson_righthand"),
        ("firstperson_lefthand", "firstperson_righthand"),
    ] {
        if !out.iter().any(|(p, _)| p == left)
            && let Some(t) = out.iter().find(|(p, _)| p == right).map(|(_, t)| *t)
        {
            out.push((left.to_owned(), t));
        }
    }
    out
}

/// A transformation a definition gives its models: rows of a matrix, the last column
/// what it moves by.
pub type Transformation = [[f32; 4]; 3];

pub const NO_TRANSFORMATION: Transformation = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

fn compose(a: &Transformation, b: &Transformation) -> Transformation {
    std::array::from_fn(|r| {
        std::array::from_fn(|c| {
            let moved = if c == 3 { a[r][3] } else { 0.0 };
            a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c] + moved
        })
    })
}

/// A rotation as a matrix: a quaternion (x, y, z, w), or an axis and an angle in radians.
fn rotation(v: Option<&Value>) -> Transformation {
    let q = match v {
        Some(Value::Array(a)) if a.len() == 4 => {
            let q: [f32; 4] = std::array::from_fn(|i| finite_f32(&a[i], 0.0));
            let n = q.iter().map(|c| c * c).sum::<f32>().sqrt();
            if n > 0.0 && n.is_finite() {
                q.map(|c| c / n)
            } else {
                return NO_TRANSFORMATION;
            }
        }
        Some(Value::Object(o)) => {
            let axis = floats(o.get("axis"), [0.0, 1.0, 0.0]);
            let angle = o.get("angle").map_or(0.0, |a| finite_f32(a, 0.0));
            let n = axis.iter().map(|c| c * c).sum::<f32>().sqrt();
            if n == 0.0 || !n.is_finite() {
                return NO_TRANSFORMATION;
            }
            let (s, c) = (angle / 2.0).sin_cos();
            [axis[0] / n * s, axis[1] / n * s, axis[2] / n * s, c]
        }
        _ => return NO_TRANSFORMATION,
    };
    let [x, y, z, w] = q;
    [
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
    ]
}

/// A definition's `transformation`: sixteen numbers, a matrix by rows, or its parts (a
/// translation, a rotation, a scale and another rotation, done from the last).
/// Entries are kept finite and bounded so extreme scales cannot cause full-screen overdraw.
fn parse_transformation(v: &Value) -> Option<Transformation> {
    let m = match v {
        Value::Array(a) if a.len() == 16 => {
            let mut m = [[0.0f32; 4]; 3];
            for r in 0..3 {
                for c in 0..4 {
                    let val = a[r * 4 + c].as_f64()? as f32;
                    if !val.is_finite() {
                        return None;
                    }
                    m[r][c] = val.clamp(-1024.0, 1024.0);
                }
            }
            m
        }
        Value::Object(o) => {
            let t = floats(o.get("translation"), [0.0; 3]).map(|c| c.clamp(-1024.0, 1024.0));
            let s = floats(o.get("scale"), [1.0; 3]).map(|c| c.clamp(-16.0, 16.0));
            let moved = [
                [1.0, 0.0, 0.0, t[0]],
                [0.0, 1.0, 0.0, t[1]],
                [0.0, 0.0, 1.0, t[2]],
            ];
            let scaled = [
                [s[0], 0.0, 0.0, 0.0],
                [0.0, s[1], 0.0, 0.0],
                [0.0, 0.0, s[2], 0.0],
            ];
            let left = compose(&moved, &rotation(o.get("left_rotation")));
            compose(&compose(&left, &scaled), &rotation(o.get("right_rotation")))
        }
        _ => return None,
    };
    m.iter().flatten().all(|x| x.is_finite()).then_some(m)
}

/// One quad of an item's model.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemQuad {
    /// The corners in the model's space (a block spans 0 to 1), in the order they are
    /// drawn.
    pub positions: [Vec3; 4],
    /// Their texture coordinates, 0 to 1 over the atlas.
    pub uvs: [[f32; 2]; 4],
    /// The direction it faces (a `Direction` ordinal).
    pub direction: u8,
}

/// Quads of a model that are drawn alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// Their pictures are in the block atlas; else in the items'.
    pub block_atlas: bool,
    /// Some of what they show is seen through.
    pub translucent: bool,
    /// Every texel sampled by this run's quads is fully opaque (alpha == 255), so it can
    /// draw on a single-sided `SOLID` pipeline without alpha-test `discard`.
    pub opaque: bool,
    /// The tint that colours them, or -1.
    pub tint_index: i32,
    pub first: u32,
    pub count: u32,
}

/// A model's quads, and how it is held.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ItemMesh {
    pub quads: Vec<ItemQuad>,
    pub runs: Vec<Run>,
    /// In a right hand and in a left one, seen from outside.
    pub hands: [Option<ItemTransform>; 2],
    /// In a right hand and in a left one, seen by the one who holds it.
    pub first_person: [Option<ItemTransform>; 2],
    /// On a head.
    pub head: Option<ItemTransform>,
    /// Lying on the ground, or thrown.
    pub ground: Option<ItemTransform>,
    /// In a slot of a GUI.
    pub gui: Option<ItemTransform>,
    /// In an item frame or an item display (`fixed`).
    pub fixed: Option<ItemTransform>,
    /// On a shelf (`on_shelf`).
    pub on_shelf: Option<ItemTransform>,
    /// How a GUI lights it (`gui_light`, the first of the model and its parents that
    /// says): from the side, as a block, unless from the front, as a flat picture.
    pub gui_side_lit: bool,
    /// Bitmask of animated block-atlas sprite indices referenced by `block_atlas` runs.
    pub block_animated: u128,
}

/// What colours the quads of one tint index (`ItemTintSource`). Colours are 0xRRGGBB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tint {
    Constant(u32),
    /// The stack's dye, or this.
    Dye(u32),
    /// The colour of the stack's potion, or this.
    Potion(u32),
    /// The colour of this number in the stack's `custom_model_data`, or this.
    Custom(usize, u32),
    /// The mean of the colours of the stack's firework star, or this.
    Firework(u32),
    /// One that is not known here: this.
    Default(u32),
}

/// A model the game draws by code of its own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Special {
    Shield,
    Trident,
    /// A chest (`ChestSpecialRenderer`): the model of a chest or of one of a double
    /// chest's halves, with its picture, its lid as open as `openness` (0 shut, 1 open).
    Chest {
        texture: Name,
        half: ChestHalf,
        openness: f32,
    },
    /// A shulker box (`ShulkerBoxSpecialRenderer`), its lid as open as `openness`.
    ShulkerBox {
        texture: Name,
        openness: f32,
    },
    /// A banner (`BannerSpecialRenderer`) with its ground of the dye `colour` (0 to 15, in
    /// `DyeColor`'s order) and the stack's patterns, standing or on a wall.
    Banner {
        colour: u8,
        wall: bool,
    },
    /// A mob's head (`SkullSpecialRenderer`), with another picture than its kind's if it
    /// says, its jaw or ears moved as at `animation` ticks.
    Head {
        kind: HeadKind,
        texture: Option<Name>,
        animation: f32,
    },
    /// A player's head with the skin of the stack's profile (`PlayerHeadSpecialRenderer`).
    PlayerHead,
    /// A conduit's shell (`ConduitSpecialRenderer`).
    Conduit,
    /// A decorated pot (`DecoratedPotSpecialRenderer`), its sides from the stack's
    /// `pot_decorations` component.
    DecoratedPot,
    /// A copper golem statue (`CopperGolemStatueSpecialRenderer`).
    CopperGolemStatue {
        texture: Name,
        pose: CopperGolemPose,
    },
    /// A bell (`BellSpecialRenderer`).
    Bell,
    /// An enchanting table's book (`BookSpecialRenderer`): `open_angle` in degrees,
    /// `page1` and `page2` how far each loose leaf has turned.
    Book {
        open_angle: f32,
        page1: f32,
        page2: f32,
    },
    /// An end portal or end gateway cube (`EndCubeSpecialRenderer`).
    EndCube {
        effect: EndCubeEffect,
    },
    /// One the game would not read.
    Other,
}

/// A picture a special model names, as its path below `textures/entity` (`chest/normal`;
/// another namespace's with it in front, `ns:chest/x`) or its full texture id when outside
/// `textures/entity/`: read with [`ItemModels::name`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Name(pub u32);

/// Which chest's model a chest is drawn with (`ChestType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChestHalf {
    Single,
    Left,
    Right,
}

/// The kinds of heads (`SkullBlock.Types`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadKind {
    Skeleton,
    WitherSkeleton,
    Player,
    Zombie,
    Creeper,
    Piglin,
    Dragon,
}

/// The poses of a copper golem statue (`CopperGolemStatueBlock.Pose`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CopperGolemPose {
    Standing,
    Sitting,
    Running,
    Star,
}

/// Which effect an end cube draws (`EndCubeSpecialRenderer.Type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EndCubeEffect {
    Portal,
    Gateway,
}

/// A wall-clock date and time for `local_time` select properties (`LocalTime.java`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u8,
    /// 1 to 31.
    pub day: u8,
    /// 0 (Sunday) to 6 (Saturday).
    pub weekday: u8,
    /// 0 to 23.
    pub hour: u8,
    /// 0 to 59.
    pub minute: u8,
    /// 0 to 60.
    pub second: u8,
    /// Seconds local time is ahead of UTC (negative west of Greenwich).
    pub utc_offset: i32,
}

/// The dyes' names, in `DyeColor`'s order.
const DYE_NAMES: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// A question with two answers (`ConditionalItemModelProperty`).
#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    UsingItem,
    Broken,
    Damaged,
    HasComponent {
        component: String,
        ignore_default: bool,
    },
    /// The flag of this number in the stack's `custom_model_data`.
    Custom(usize),
    /// A stack in the bundle is picked out.
    BundleSelected,
    /// Its holder has a line out with this very rod.
    FishingRodCast,
    /// The local player's selected stack, and the one on the cursor.
    Selected,
    Carried,
    /// Shown in a GUI with Shift held.
    ExtendedView,
    /// One whose answer is not known here: it is not so.
    Never,
}

/// A question with named answers (`SelectItemModelProperty`).
#[derive(Debug, Clone, PartialEq)]
pub enum Select {
    DisplayContext,
    MainHand,
    ChargeType,
    TrimMaterial,
    BlockState(String),
    /// `LocalTime`: formats the player's local time (shifted to `tz_offset` seconds east
    /// of UTC if a `time_zone` was given) with an ICU `SimpleDateFormat` `pattern`.
    LocalTime {
        pattern: String,
        tz_offset: Option<i32>,
    },
    /// The text of this number in the stack's `custom_model_data`.
    Custom(usize),
    /// The dimension it is seen in (`minecraft:overworld`).
    Dimension,
    /// What the living thing that has it is (`minecraft:player`).
    EntityType,
    /// One whose answer is not known here: no case is taken.
    Unknown,
}

/// A question with a number for an answer (`RangeSelectItemModelProperty`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Range {
    UseDuration {
        remaining: bool,
    },
    UseCycle {
        period: f32,
    },
    CrossbowPull,
    Damage {
        normalize: bool,
    },
    Count {
        normalize: bool,
    },
    /// The number of this number in the stack's `custom_model_data`.
    Custom(usize),
    BundleFullness,
    /// How much of its holder's cooldown for it is left, 1 to 0.
    Cooldown,
    Needle(Needle),
    /// One whose answer is not known here: nothing.
    Unknown,
}

/// A needle (`NeedleDirectionHelper`): a compass's or a clock's, how far round it is, 0
/// to 1. It swings, so each has a state of its own, which goes by its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Needle {
    /// From 0, each one's its own among a pack's definitions.
    pub index: u32,
    /// It swings towards where it points, or is there at once.
    pub wobble: bool,
    pub to: NeedleTo,
}

/// What a needle goes by (`CompassAngleState.CompassTarget`, `Time.TimeSource`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeedleTo {
    /// A compass that points nowhere.
    Nowhere,
    Lodestone,
    Spawn,
    /// Where its holder died last.
    Recovery,
    /// A clock that shows anything.
    RandomTime,
    Daytime,
    MoonPhase,
}

/// A definition, or a part of one.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Empty,
    Model {
        mesh: u32,
        tints: Vec<Tint>,
        transformation: Transformation,
    },
    Special {
        special: Special,
        /// The model whose placing it takes.
        base: u32,
        transformation: Transformation,
    },
    /// The stack picked out in a bundle, drawn as it would be in the bundle's place.
    BundleItem,
    Composite(Vec<Node>),
    Condition {
        property: Condition,
        on_true: Box<Node>,
        on_false: Box<Node>,
    },
    Select {
        property: Select,
        cases: Vec<Node>,
        /// Which of the cases each answer takes. (Packs have thousands of them.)
        when: HashMap<String, u32>,
        fallback: Box<Node>,
    },
    Range {
        property: Range,
        scale: f32,
        /// By their thresholds, lowest first.
        entries: Vec<(f32, Node)>,
        fallback: Box<Node>,
    },
}

/// What of a stack and its holder a definition asks about.
pub struct Held<'a> {
    /// Where it is shown (`thirdperson_righthand`).
    pub context: &'a str,
    /// Its holder's main hand is the left one.
    pub left_handed: bool,
    /// Its holder is using this very stack.
    pub using: bool,
    /// For how many ticks, and how many are left.
    pub use_ticks: i32,
    pub use_remaining: i32,
    /// Its damage and the most it takes, if it takes any.
    pub damage: Option<(i32, i32)>,
    /// How many there are, and how many there can be.
    pub count: (i32, i32),
    /// What a crossbow is loaded with: `none`, `arrow` or `rocket`.
    pub charge: &'a str,
    /// The ticks a crossbow takes to load.
    pub charge_ticks: f32,
    /// The key of its trim's material (`minecraft:gold`).
    pub trim_material: Option<&'a str>,
    /// The properties it gives the block it places.
    pub block_state: &'a [(String, String)],
    /// Whether it has a component of this name; with `true`, one that is not its
    /// item's own.
    pub has_component: &'a dyn Fn(&str, bool) -> bool,
    /// The player's local wall-clock time, for `local_time` select properties.
    pub local_time: Option<LocalTime>,
    /// Its `custom_model_data`.
    pub custom: CustomModelData<'a>,
    /// How full a bundle is, and whether a stack in it is picked out.
    pub bundle_fullness: f32,
    pub bundle_selected: bool,
    /// Its holder has a line out with it.
    pub cast: bool,
    /// The local player has it selected, or on the cursor.
    pub selected: bool,
    pub carried: bool,
    /// Shift is held.
    pub shift: bool,
    /// How much of its holder's cooldown for it is left.
    pub cooldown: f32,
    /// The dimension, and the kind of the living thing that has it.
    pub dimension: Option<&'a str>,
    pub entity_type: Option<&'a str>,
    /// How far round a needle is; without one, no one has the stack.
    pub needle: Option<&'a dyn Fn(Needle) -> f32>,
}

/// What a stack says of itself for its definition to read (`CustomModelData`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CustomModelData<'a> {
    pub floats: &'a [f32],
    pub flags: &'a [bool],
    pub strings: &'a [String],
    /// 0xRRGGBB.
    pub colors: &'a [i32],
}

impl std::fmt::Debug for Held<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held")
            .field("context", &self.context)
            .field("using", &self.using)
            .field("use_ticks", &self.use_ticks)
            .field("damage", &self.damage)
            .field("charge", &self.charge)
            .finish_non_exhaustive()
    }
}

/// A leaf of a definition to draw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drawn<'a> {
    Model {
        mesh: u32,
        tints: &'a [Tint],
        transformation: &'a Transformation,
    },
    Special {
        special: Special,
        base: u32,
        transformation: &'a Transformation,
    },
    /// The stack picked out in the bundle.
    BundleItem,
}

impl Node {
    /// Gives each leaf that is drawn for `held` to `out`, in order, stopping once `left`
    /// resolved models have been emitted.
    fn resolve<'a>(&'a self, held: &Held<'_>, left: &mut usize, out: &mut dyn FnMut(Drawn<'a>)) {
        if *left == 0 {
            return;
        }
        match self {
            Node::Empty => {}
            Node::Model {
                mesh,
                tints,
                transformation,
            } => {
                *left -= 1;
                out(Drawn::Model {
                    mesh: *mesh,
                    tints,
                    transformation,
                });
            }
            Node::Special {
                special,
                base,
                transformation,
            } => {
                *left -= 1;
                out(Drawn::Special {
                    special: *special,
                    base: *base,
                    transformation,
                });
            }
            Node::BundleItem => {
                *left -= 1;
                out(Drawn::BundleItem);
            }
            Node::Composite(nodes) => {
                for n in nodes {
                    if *left == 0 {
                        break;
                    }
                    n.resolve(held, left, out);
                }
            }
            Node::Condition {
                property,
                on_true,
                on_false,
            } => {
                let holds = match property {
                    Condition::UsingItem => held.using,
                    Condition::Broken => held.damage.is_some_and(|(d, max)| d >= max - 1),
                    Condition::Damaged => held.damage.is_some_and(|(d, _)| d > 0),
                    Condition::HasComponent {
                        component,
                        ignore_default,
                    } => (held.has_component)(component, *ignore_default),
                    Condition::Custom(i) => held.custom.flags.get(*i) == Some(&true),
                    Condition::BundleSelected => held.bundle_selected,
                    Condition::FishingRodCast => held.cast,
                    Condition::Selected => held.selected,
                    Condition::Carried => held.carried,
                    Condition::ExtendedView => held.shift && held.context == "gui",
                    Condition::Never => false,
                };
                if holds { on_true } else { on_false }.resolve(held, left, out);
            }
            Node::Select {
                property,
                cases,
                when,
                fallback,
            } => {
                let value: Option<Cow<'_, str>> = match property {
                    Select::DisplayContext => Some(Cow::Borrowed(held.context)),
                    Select::MainHand => Some(Cow::Borrowed(if held.left_handed {
                        "left"
                    } else {
                        "right"
                    })),
                    Select::ChargeType => Some(Cow::Borrowed(held.charge)),
                    Select::TrimMaterial => held.trim_material.map(Cow::Borrowed),
                    Select::BlockState(name) => held
                        .block_state
                        .iter()
                        .find(|(k, _)| k == name)
                        .map(|(_, v)| Cow::Borrowed(v.as_str())),
                    Select::LocalTime { pattern, tz_offset } => held
                        .local_time
                        .map(|dt| Cow::Owned(format_local_time(pattern, dt, *tz_offset))),
                    Select::Custom(i) => held
                        .custom
                        .strings
                        .get(*i)
                        .map(|s| Cow::Borrowed(s.as_str())),
                    Select::Dimension => held.dimension.map(Cow::Borrowed),
                    Select::EntityType => held.entity_type.map(Cow::Borrowed),
                    Select::Unknown => None,
                };
                let chosen = value
                    .and_then(|v| when.get(&*v))
                    .and_then(|&i| cases.get(i as usize));
                chosen.unwrap_or(fallback).resolve(held, left, out);
            }
            Node::Range {
                property,
                scale,
                entries,
                fallback,
            } => {
                let value = match *property {
                    Range::UseDuration { remaining } if held.using => {
                        (if remaining {
                            held.use_remaining
                        } else {
                            held.use_ticks
                        }) as f32
                    }
                    Range::UseCycle { period } if held.using => held.use_remaining as f32 % period,
                    Range::CrossbowPull if held.using && held.charge == "none" => {
                        held.use_ticks as f32 / held.charge_ticks
                    }
                    Range::Damage { normalize } => match (held.damage, normalize) {
                        (Some((d, max)), true) => (d as f32 / max as f32).clamp(0.0, 1.0),
                        (Some((d, max)), false) => d.clamp(0, max) as f32,
                        (None, _) => 0.0,
                    },
                    Range::Count { normalize } => {
                        let (count, max) = held.count;
                        if normalize {
                            (count as f32 / max as f32).clamp(0.0, 1.0)
                        } else {
                            count.clamp(0, max) as f32
                        }
                    }
                    Range::Custom(i) => held.custom.floats.get(i).copied().unwrap_or(0.0),
                    Range::BundleFullness => held.bundle_fullness,
                    Range::Cooldown => held.cooldown,
                    Range::Needle(needle) => held.needle.map_or(0.0, |ask| ask(needle)),
                    _ => 0.0,
                } * scale;
                // The last entry that is not over the value.
                let chosen = entries
                    .partition_point(|(threshold, _)| *threshold <= value)
                    .checked_sub(1)
                    .map(|i| &entries[i].1);
                chosen
                    .filter(|_| !value.is_nan())
                    .unwrap_or(fallback)
                    .resolve(held, left, out);
            }
        }
    }

    /// What of the world beyond the stack itself the definition asks about.
    fn asks(&self, asks: &mut Asks) {
        match self {
            Node::Empty | Node::Model { .. } | Node::Special { .. } | Node::BundleItem => {}
            Node::Composite(nodes) => nodes.iter().for_each(|n| n.asks(asks)),
            Node::Condition {
                property,
                on_true,
                on_false,
            } => {
                asks.cast |= matches!(property, Condition::FishingRodCast);
                asks.live |= matches!(
                    property,
                    Condition::Selected | Condition::Carried | Condition::ExtendedView
                );
                on_true.asks(asks);
                on_false.asks(asks);
            }
            Node::Select {
                property,
                cases,
                fallback,
                ..
            } => {
                asks.local_time |= matches!(property, Select::LocalTime { .. });
                asks.live |= matches!(property, Select::Dimension | Select::EntityType);
                cases.iter().for_each(|n| n.asks(asks));
                fallback.asks(asks);
            }
            Node::Range {
                property,
                entries,
                fallback,
                ..
            } => {
                asks.live |= matches!(property, Range::Cooldown | Range::Needle(_));
                entries.iter().for_each(|(_, n)| n.asks(asks));
                fallback.asks(asks);
            }
        }
    }
}

/// What a definition asks about that a drawing of it kept from an earlier frame would
/// not follow.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Asks {
    /// The wall clock.
    local_time: bool,
    /// Whether its holder has a line out with it.
    cast: bool,
    /// Its holder or the level otherwise: where a needle points, a cooldown.
    live: bool,
}

/// Every item definition and the models they draw.
#[derive(Debug, Default)]
pub struct ItemModels {
    definitions: HashMap<String, Node>,
    /// What each definition asks about, for those that ask about anything.
    asks: HashMap<String, Asks>,
    /// How many needles they have ([`Needle::index`]).
    needles: u32,
    /// How much farther a hand sinks to change to or from each item than usual
    /// (`swap_animation_scale`), for those that say.
    swap_scales: HashMap<String, f32>,
    meshes: Vec<ItemMesh>,
    /// Item frame block models (`item_frame`, `item_frame_map`, `glow_item_frame`,
    /// `glow_item_frame_map`), baked into `meshes` when present in the pack.
    pub frame_meshes: [Option<u32>; 4],
    /// Maximum models resolved per item stack ([`Limits::item_resolved_models`]).
    max_resolved: usize,
    /// What went wrong on the way, for the log.
    pub warnings: Vec<String>,
    /// The pictures special models name ([`Name`]).
    names: Vec<String>,
    /// Pictures referenced by special item models (head texture overrides, custom chests,
    /// shulker boxes, copper golem statues), decoded from the pack stack so the renderer
    /// can upload any picture not already preloaded.
    special_textures: Vec<(String, Image)>,
}

/// At most this many distinct special-model textures are decoded during item baking so an
/// untrusted pack cannot exhaust memory or texture slots.
const MAX_SPECIAL_TEXTURES: usize = 256;
/// Maximum side length for special-model textures loaded during item baking.
const MAX_SPECIAL_TEXTURE_SIDE: u32 = 4096;

/// The parent of the models the game makes of an item's pictures.
const GENERATED: &str = "minecraft:builtin/generated";
/// The pictures such a model is made of, in order.
const LAYERS: [&str; 5] = ["layer0", "layer1", "layer2", "layer3", "layer4"];
/// What a grass tint is where the colour map has nothing (`GrassColor`'s default).
const NO_GRASS: u32 = 0xFF_00FF;

/// A flat picture's quads, shared by every model that shows it.
type FlatQuads = Option<(Rc<Vec<BakedQuad>>, bool)>;

struct Baker<'a> {
    files: &'a dyn ModelFiles,
    blocks: &'a Atlas,
    items: &'a Atlas,
    grass: Option<&'a Image>,
    raw: HashMap<Id, Option<Rc<RawModel>>>,
    baked: HashMap<Id, u32>,
    meshes: Vec<ItemMesh>,
    warnings: Vec<String>,
    limits: Limits,
    /// Quads baked so far, against [`Limits::baked_quads`].
    quads: usize,
    /// Definition nodes read so far, and how deep the one being read is.
    nodes: usize,
    depth: usize,
    /// A flat picture's quads, by its atlas, sprite and layer: each picture is looked
    /// through once, however many models show it. `None`: more quads than may be baked.
    flat: HashMap<(usize, usize, i32), FlatQuads>,
    transparency: TransparencyCache,
    /// The needles met so far.
    needles: u32,
    /// The pictures special models name, each once ([`Name`]).
    names: Vec<String>,
    named: HashMap<String, u32>,
    /// `(key, resource_id)` pairs for special-model textures to load from [`Resources`].
    special_files: Vec<(String, Id)>,
}

fn colour(v: Option<&Value>, default: u32) -> u32 {
    match v {
        Some(Value::Array(a)) if a.len() == 3 => a.iter().fold(0, |rgb, c| {
            rgb << 8 | (c.as_f64().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).floor() as u32
        }),
        Some(n) => n.as_i64().map_or(default, |c| c as u32 & 0xFF_FFFF),
        None => default,
    }
}

fn kind(v: &Value, key: &str) -> String {
    let name = v.get(key).and_then(Value::as_str).unwrap_or("");
    name.strip_prefix("minecraft:").unwrap_or(name).to_owned()
}

/// What each of the definitions asks about, for those that ask about anything.
fn asks(definitions: &HashMap<String, Node>) -> HashMap<String, Asks> {
    definitions
        .iter()
        .filter_map(|(id, node)| {
            let mut asks = Asks::default();
            node.asks(&mut asks);
            (asks != Asks::default()).then(|| (id.clone(), asks))
        })
        .collect()
}

impl<'a> Baker<'a> {
    fn new(
        files: &'a dyn ModelFiles,
        blocks: &'a Atlas,
        items: &'a Atlas,
        grass: Option<&'a Image>,
    ) -> Baker<'a> {
        Baker {
            files,
            blocks,
            items,
            grass,
            raw: HashMap::new(),
            baked: HashMap::new(),
            meshes: Vec::new(),
            warnings: Vec::new(),
            limits: files.limits(),
            quads: 0,
            nodes: 0,
            depth: 0,
            flat: HashMap::new(),
            transparency: TransparencyCache::default(),
            needles: 0,
            names: Vec::new(),
            named: HashMap::new(),
            special_files: Vec::new(),
        }
    }

    fn bake_definition(
        &mut self,
        id: &str,
        text: &str,
        out: &mut HashMap<String, Node>,
        swap_scales: &mut HashMap<String, f32>,
    ) {
        let file = serde_json::from_str::<Value>(text).ok();
        if let Some(scale) = file
            .as_ref()
            .and_then(|v| v.get("swap_animation_scale")?.as_f64())
            .map(|s| s as f32)
            .filter(|s| s.is_finite())
        {
            swap_scales.insert(id.to_owned(), scale.clamp(-16.0, 16.0));
        }
        let root = file.and_then(|v| v.get("model").cloned());
        match root {
            Some(model) => {
                let node = self.node(&model, &NO_TRANSFORMATION);
                out.insert(id.to_owned(), node);
            }
            None => self.warn(format!("item {id}: not a definition")),
        }
    }

    fn warn(&mut self, text: String) {
        if self.warnings.len() < 200 {
            self.warnings.push(text);
        }
    }

    fn raw(&mut self, id: &Id) -> Option<Rc<RawModel>> {
        if let Some(m) = self.raw.get(id) {
            return m.clone();
        }
        let (max, textures) = (self.limits.model_elements, self.limits.model_textures);
        let model = match self
            .files
            .model(id)
            .map(|text| parse_model_limited(&text, max, textures))
        {
            Some(Ok(m)) => Some(Rc::new(m)),
            Some(Err(e)) => {
                self.warn(format!("model {id}: {e}"));
                None
            }
            None => {
                self.warn(format!("model {id} is missing"));
                None
            }
        };
        self.raw.insert(id.clone(), model.clone());
        model
    }

    /// A sprite and the atlas it is of: the items', the blocks', or the missing one.
    fn sprite(&self, id: &Id) -> (&'a Atlas, &'a Sprite, bool) {
        let (items, blocks) = (self.items, self.blocks);
        match (items.sprite(id), blocks.sprite(id)) {
            (Some(s), _) => (items, s, true),
            (None, Some(s)) => (blocks, s, true),
            (None, None) => (items, items.missing(), false),
        }
    }

    /// Bakes a model, once. A model that is missing or broken is an empty one.
    fn mesh(&mut self, id: &Id) -> u32 {
        if let Some(&i) = self.baked.get(id) {
            return i;
        }
        // The model and its parents, the model first, up to the one the game makes
        // flat models from.
        let mut chain: Vec<Rc<RawModel>> = Vec::new();
        let mut generated = false;
        let mut next = Some(id.clone());
        let mut seen = Vec::new();
        while let Some(at) = next.take() {
            if at.to_string() == GENERATED {
                generated = true;
                break;
            }
            if seen.contains(&at) {
                self.warn(format!("model {id}: its parents form a loop at {at}"));
                break;
            }
            if seen.len() > self.limits.model_parents {
                self.warn(format!(
                    "model {id}: more parents than a model may have ({})",
                    self.limits.model_parents
                ));
                break;
            }
            let Some(model) = self.raw(&at) else {
                break;
            };
            next.clone_from(&model.parent);
            chain.push(model);
            seen.push(at);
        }
        let resolved = crate::model::resolve_slots(&chain);
        let mut missing: Vec<String> = Vec::new();
        // Each quad with the atlas it is of.
        let mut quads: Vec<(BakedQuad, &Atlas)> = Vec::new();
        if generated {
            for (layer, slot) in LAYERS.iter().enumerate() {
                let Some(&(sprite_id, _)) = resolved.get(slot) else {
                    break;
                };
                let (atlas, sprite, found) = self.sprite(sprite_id);
                if !found {
                    missing.push(sprite_id.to_string());
                }
                let before = quads.len();
                let key = (
                    std::ptr::from_ref(atlas) as usize,
                    std::ptr::from_ref(sprite) as usize,
                    layer as i32,
                );
                let left = self
                    .limits
                    .baked_quads
                    .saturating_sub(self.quads)
                    .min(self.limits.item_mesh_quads.saturating_sub(quads.len()));
                let flat = match self.flat.get(&key) {
                    // (Baked for another mesh, which may have had more room left.)
                    Some(Some((f, opaque))) if f.len() <= left => Some((f.clone(), *opaque)),
                    Some(_) => None,
                    None => {
                        let f = flat_layer(atlas, sprite, layer as i32, left, &|| {
                            self.files.cancelled()
                        })
                        .map(|(q, opaque)| (Rc::new(q), opaque));
                        // A failure with less room than a whole mesh's says nothing of
                        // the next mesh, which may fit the layer.
                        if f.is_some() || left >= self.limits.item_mesh_quads {
                            self.flat.insert(key, f.clone());
                        }
                        f
                    }
                };
                let Some((flat, all_opaque)) = flat else {
                    self.warn(format!(
                        "model {id}: {sprite_id} has more edges than may be baked ({left})"
                    ));
                    break;
                };
                quads.extend(flat.iter().map(|q| (q.clone(), atlas)));
                // All of a picture's quads are drawn as the picture is.
                for (q, _) in &mut quads[before..] {
                    q.layer = if sprite.transparency.translucent {
                        Layer::Translucent
                    } else if all_opaque {
                        Layer::Solid
                    } else {
                        Layer::Cutout
                    };
                }
            }
        } else if let Some(elements) = chain.iter().find_map(|m| m.elements.as_deref()) {
            // A model of elements takes all its pictures from one atlas (the game refuses
            // one that does not): the atlas of the first picture a face asks for.
            let (items_atlas, blocks_atlas, files) = (self.items, self.blocks, self.files);
            let of: std::cell::Cell<Option<&Atlas>> = std::cell::Cell::new(None);
            let unknown = std::cell::RefCell::new(&mut missing);
            let material = |slot: &str| {
                let slot = slot.strip_prefix('#').unwrap_or(slot);
                let found = resolved.get(slot).map(|&(id, force)| {
                    let s = match (items_atlas.sprite(id), blocks_atlas.sprite(id)) {
                        (Some(s), _) => (items_atlas, s, true),
                        (None, Some(s)) => (blocks_atlas, s, true),
                        (None, None) => (items_atlas, items_atlas.missing(), false),
                    };
                    (id, force, s)
                });
                let (atlas, sprite, force_translucent) = match found {
                    Some((_, force, (atlas, sprite, true))) => (atlas, sprite, force),
                    other => {
                        unknown.borrow_mut().push(match other {
                            Some((id, ..)) => id.to_string(),
                            None => format!("#{slot}"),
                        });
                        let atlas = of.get().unwrap_or(items_atlas);
                        (atlas, atlas.missing(), false)
                    }
                };
                if of.get().is_none() {
                    of.set(Some(atlas));
                }
                Material {
                    atlas,
                    sprite,
                    force_translucent,
                }
            };
            let groups = bake_elements_with(
                elements,
                ModelRotation::default(),
                &material,
                &mut self.transparency,
                &|| files.cancelled(),
            );
            let atlas = of.get().unwrap_or(items_atlas);
            // As `QuadCollection.getAll` lists them.
            quads.extend(groups.into_iter().flatten().map(|q| (q, atlas)));
        }
        let quads = if quads.len() > self.limits.item_mesh_quads {
            self.warn(format!(
                "model {id}: {} quads is more than an item model may have ({})",
                quads.len(),
                self.limits.item_mesh_quads
            ));
            Vec::new()
        } else if self.quads.saturating_add(quads.len()) > self.limits.baked_quads {
            self.warn(format!(
                "model {id}: the models have more quads than may be baked ({})",
                self.limits.baked_quads
            ));
            Vec::new()
        } else {
            self.quads += quads.len();
            quads
        };
        let mesh = self.finish(&chain, quads);
        missing.sort();
        missing.dedup();
        if !missing.is_empty() {
            self.warn(format!("model {id}: no texture for {}", missing.join(", ")));
        }
        let index = self.meshes.len() as u32;
        self.meshes.push(mesh);
        self.baked.insert(id.clone(), index);
        index
    }

    /// A model's quads put in runs, with its placing from the models of `chain`.
    fn finish(&self, chain: &[Rc<RawModel>], quads: Vec<(BakedQuad, &Atlas)>) -> ItemMesh {
        let mut block_animated = 0u128;
        let mut keyed: Vec<((bool, bool, bool, i32), ItemQuad)> = quads
            .into_iter()
            .map(|(q, atlas)| {
                let in_blocks = std::ptr::eq(atlas, self.blocks);
                if in_blocks && let Some(i) = q.animated_sprite {
                    block_animated |= crate::anim_bit(usize::from(i));
                }
                let size = [atlas.width as f32, atlas.height as f32];
                (
                    (
                        in_blocks,
                        q.layer == Layer::Translucent,
                        q.layer == Layer::Solid,
                        q.tint_index,
                    ),
                    ItemQuad {
                        positions: q.positions(),
                        uvs: q.uvs().map(|uv| [uv[0] / size[0], uv[1] / size[1]]),
                        direction: q.direction,
                    },
                )
            })
            .collect();
        keyed.sort_by_key(|(key, _)| *key);
        let mut mesh = ItemMesh {
            quads: Vec::with_capacity(keyed.len()),
            block_animated,
            ..ItemMesh::default()
        };
        for (key, quad) in keyed {
            match mesh.runs.last_mut() {
                Some(run)
                    if (run.block_atlas, run.translucent, run.opaque, run.tint_index) == key =>
                {
                    run.count += 1;
                }
                _ => mesh.runs.push(Run {
                    block_atlas: key.0,
                    translucent: key.1,
                    opaque: key.2,
                    tint_index: key.3,
                    first: mesh.quads.len() as u32,
                    count: 1,
                }),
            }
            mesh.quads.push(quad);
        }
        // Each place from the first of the model and its parents that names it.
        let place = |name: &str| {
            chain
                .iter()
                .find_map(|m| m.display.iter().find(|(p, _)| p == name).map(|(_, t)| *t))
        };
        mesh.hands = [
            place("thirdperson_righthand"),
            place("thirdperson_lefthand"),
        ];
        mesh.first_person = [
            place("firstperson_righthand"),
            place("firstperson_lefthand"),
        ];
        mesh.head = place("head");
        mesh.ground = place("ground");
        mesh.gui = place("gui");
        mesh.fixed = place("fixed");
        mesh.on_shelf = place("on_shelf");
        mesh.gui_side_lit = chain.iter().find_map(|m| m.gui_side_lit).unwrap_or(true);
        mesh
    }

    /// A special model (`SpecialModelRenderers`' codecs): what one says that the game
    /// would not read is [`Special::Other`].
    fn special(&mut self, m: &Value) -> Special {
        let number = |key: &str| match m.get(key) {
            None => Some(0.0),
            Some(n) => {
                let v = n.as_f64()? as f32;
                v.is_finite().then_some(v)
            }
        };
        let required_number = |key: &str| {
            let v = m.get(key)?.as_f64()? as f32;
            v.is_finite().then_some(v)
        };
        let picture = |b: &mut Self, key: &str, folder: &str| {
            let id = Id::parse(m.get(key)?.as_str()?)?;
            let path = if id.namespace() == "minecraft" {
                format!("{folder}{}", id.path())
            } else {
                format!("{}:{folder}{}", id.namespace(), id.path())
            };
            let file = Id::parse(&format!(
                "{}:textures/entity/{folder}{}.png",
                id.namespace(),
                id.path()
            ))?;
            Some(b.name_with_file(path, file))
        };
        let full_picture = |b: &mut Self, key: &str| {
            let id = Id::parse(m.get(key)?.as_str()?)?;
            let path = match id
                .path()
                .strip_prefix("textures/entity/")
                .and_then(|p| p.strip_suffix(".png"))
            {
                Some(sub) if id.namespace() == "minecraft" => sub.to_owned(),
                Some(sub) => format!("{}:{sub}", id.namespace()),
                None => id.to_string(),
            };
            Some(b.name_with_file(path, id))
        };
        let special = match kind(m, "type").as_str() {
            "shield" => Some(Special::Shield),
            "trident" => Some(Special::Trident),
            "chest" => (|| {
                let half = match m.get("chest_type").map(Value::as_str) {
                    None | Some(Some("single")) => ChestHalf::Single,
                    Some(Some("left")) => ChestHalf::Left,
                    Some(Some("right")) => ChestHalf::Right,
                    _ => return None,
                };
                Some(Special::Chest {
                    texture: picture(self, "texture", "chest/")?,
                    half,
                    openness: number("openness")?,
                })
            })(),
            "shulker_box" => (|| {
                Some(Special::ShulkerBox {
                    texture: picture(self, "texture", "shulker/")?,
                    openness: number("openness")?,
                })
            })(),
            "banner" => (|| {
                let colour = m.get("color")?.as_str()?;
                let wall = match m.get("attachment").map(Value::as_str) {
                    None | Some(Some("ground")) => false,
                    Some(Some("wall")) => true,
                    _ => return None,
                };
                Some(Special::Banner {
                    colour: DYE_NAMES.iter().position(|d| *d == colour)? as u8,
                    wall,
                })
            })(),
            "head" => (|| {
                let kind = match m.get("kind")?.as_str()? {
                    "skeleton" => HeadKind::Skeleton,
                    "wither_skeleton" => HeadKind::WitherSkeleton,
                    "player" => HeadKind::Player,
                    "zombie" => HeadKind::Zombie,
                    "creeper" => HeadKind::Creeper,
                    "piglin" => HeadKind::Piglin,
                    "dragon" => HeadKind::Dragon,
                    _ => return None,
                };
                let texture = match m.get("texture") {
                    None => None,
                    Some(_) => Some(picture(self, "texture", "")?),
                };
                Some(Special::Head {
                    kind,
                    texture,
                    animation: number("animation")?,
                })
            })(),
            "player_head" => Some(Special::PlayerHead),
            "conduit" => Some(Special::Conduit),
            "decorated_pot" => Some(Special::DecoratedPot),
            "copper_golem_statue" => (|| {
                let pose = match m.get("pose")?.as_str()? {
                    "standing" => CopperGolemPose::Standing,
                    "sitting" => CopperGolemPose::Sitting,
                    "running" => CopperGolemPose::Running,
                    "star" => CopperGolemPose::Star,
                    _ => return None,
                };
                Some(Special::CopperGolemStatue {
                    texture: full_picture(self, "texture")?,
                    pose,
                })
            })(),
            "bell" => Some(Special::Bell),
            "book" => (|| {
                Some(Special::Book {
                    open_angle: required_number("open_angle")?,
                    page1: required_number("page1")?,
                    page2: required_number("page2")?,
                })
            })(),
            "end_cube" => (|| {
                let effect = match m.get("effect")?.as_str()? {
                    "portal" => EndCubeEffect::Portal,
                    "gateway" => EndCubeEffect::Gateway,
                    _ => return None,
                };
                Some(Special::EndCube { effect })
            })(),
            _ => None,
        };
        special.unwrap_or(Special::Other)
    }

    /// The picture `path` as a [`Name`], kept once, remembering its resource `file` so
    /// [`ItemModels::bake`] can decode custom textures from the pack stack.
    fn name_with_file(&mut self, path: String, file: Id) -> Name {
        if let Some(&i) = self.named.get(&path) {
            return Name(i);
        }
        let i = self.names.len() as u32;
        self.names.push(path.clone());
        self.named.insert(path.clone(), i);
        if self.special_files.len() < MAX_SPECIAL_TEXTURES {
            self.special_files.push((path, file));
        }
        Name(i)
    }

    fn tint(&self, v: &Value) -> Tint {
        let default = colour(v.get("default"), 0xFF_FFFF);
        match kind(v, "type").as_str() {
            "constant" => Tint::Constant(colour(v.get("value"), 0xFF_FFFF)),
            "dye" => Tint::Dye(default),
            "potion" => Tint::Potion(default),
            "custom_model_data" => match index(v) {
                Some(i) => Tint::Custom(i, default),
                None => Tint::Default(default),
            },
            "firework" => Tint::Firework(default),
            "grass" => {
                let number = |key: &str| v.get(key).and_then(Value::as_f64).unwrap_or(0.0);
                Tint::Constant(grass(self.grass, number("temperature"), number("downfall")))
            }
            _ => Tint::Default(default),
        }
    }

    /// A definition's node, no deeper than [`Limits::item_model_depth`] and no more of them
    /// than [`Limits::item_model_nodes`]: past either, nothing is drawn.
    fn node(&mut self, v: &Value, parent: &Transformation) -> Node {
        if self.files.cancelled() {
            return Node::Empty;
        }
        if self.depth >= self.limits.item_model_depth {
            self.warn(format!(
                "an item definition nests deeper than {}",
                self.limits.item_model_depth
            ));
            return Node::Empty;
        }
        if self.nodes >= self.limits.item_model_nodes {
            self.warn(format!(
                "the item definitions have more than {} nodes",
                self.limits.item_model_nodes
            ));
            return Node::Empty;
        }
        self.depth += 1;
        self.nodes += 1;
        let node = self.node_within(v, parent);
        self.depth -= 1;
        node
    }

    /// A needle of a `range_dispatch`, if it says what it goes by.
    fn needle(&mut self, v: &Value, to: Option<NeedleTo>) -> Range {
        let Some(to) = to else {
            return Range::Unknown;
        };
        let index = self.needles;
        self.needles += 1;
        Range::Needle(Needle {
            index,
            wobble: v.get("wobble").and_then(Value::as_bool).unwrap_or(true),
            to,
        })
    }

    fn node_within(&mut self, v: &Value, parent: &Transformation) -> Node {
        let transformation = match v.get("transformation").and_then(parse_transformation) {
            Some(own) => compose(parent, &own),
            None => *parent,
        };
        let child = |b: &mut Self, key: &str| match v.get(key) {
            Some(model) => b.node(model, &transformation),
            None => Node::Empty,
        };
        let model = |b: &mut Self, key: &str| {
            let id = v.get(key).and_then(Value::as_str).and_then(Id::parse);
            id.map(|id| b.mesh(&id))
        };
        match kind(v, "type").as_str() {
            "model" => match model(self, "model") {
                Some(mesh) => Node::Model {
                    mesh,
                    tints: v
                        .get("tints")
                        .and_then(Value::as_array)
                        .map_or(&[][..], Vec::as_slice)
                        .iter()
                        .map(|t| self.tint(t))
                        .collect(),
                    transformation,
                },
                None => Node::Empty,
            },
            "special" => match model(self, "base") {
                Some(base) => Node::Special {
                    special: v.get("model").map_or(Special::Other, |m| self.special(m)),
                    base,
                    transformation,
                },
                None => Node::Empty,
            },
            "bundle/selected_item" => Node::BundleItem,
            "composite" => Node::Composite(
                v.get("models")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice)
                    .iter()
                    .take(self.limits.item_resolved_models)
                    .map(|m| self.node(m, &transformation))
                    .collect(),
            ),
            "condition" => Node::Condition {
                property: match kind(v, "property").as_str() {
                    "using_item" => Condition::UsingItem,
                    "broken" => Condition::Broken,
                    "damaged" => Condition::Damaged,
                    "has_component" => Condition::HasComponent {
                        component: v
                            .get("component")
                            .and_then(Value::as_str)
                            .map(|c| {
                                if c.contains(':') {
                                    c.to_owned()
                                } else {
                                    format!("minecraft:{c}")
                                }
                            })
                            .unwrap_or_default(),
                        ignore_default: v
                            .get("ignore_default")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    },
                    "custom_model_data" => index(v).map_or(Condition::Never, Condition::Custom),
                    "bundle/has_selected_item" => Condition::BundleSelected,
                    "fishing_rod/cast" => Condition::FishingRodCast,
                    "selected" => Condition::Selected,
                    "carried" => Condition::Carried,
                    "extended_view" => Condition::ExtendedView,
                    _ => Condition::Never,
                },
                on_true: Box::new(child(self, "on_true")),
                on_false: Box::new(child(self, "on_false")),
            },
            "select" => {
                let property = kind(v, "property");
                // (Names of things may leave their namespace out.)
                let named = matches!(
                    property.as_str(),
                    "trim_material" | "context_dimension" | "context_entity_type"
                );
                let mut when = HashMap::new();
                let cases: Vec<Node> = v
                    .get("cases")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice)
                    .iter()
                    .filter_map(|case| {
                        let answers = match case.get("when")? {
                            Value::String(s) => vec![s.clone()],
                            Value::Array(a) => a
                                .iter()
                                .take(256)
                                .filter_map(|s| Some(s.as_str()?.to_owned()))
                                .collect(),
                            _ => return None,
                        };
                        let model = case.get("model")?;
                        Some((answers, self.node(model, &transformation)))
                    })
                    .enumerate()
                    .map(|(i, (answers, node))| {
                        // (An answer two cases have takes the last of them.)
                        for a in answers {
                            let a = if named && !a.contains(':') {
                                format!("minecraft:{a}")
                            } else {
                                a
                            };
                            when.insert(a, i as u32);
                        }
                        node
                    })
                    .collect();
                Node::Select {
                    property: match property.as_str() {
                        "display_context" => Select::DisplayContext,
                        "main_hand" => Select::MainHand,
                        "charge_type" => Select::ChargeType,
                        "trim_material" => Select::TrimMaterial,
                        "block_state" => Select::BlockState(
                            v.get("block_state_property")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                        ),
                        "local_time" => parse_local_time_select(v),
                        "custom_model_data" => index(v).map_or(Select::Unknown, Select::Custom),
                        "context_dimension" => Select::Dimension,
                        "context_entity_type" => Select::EntityType,
                        _ => Select::Unknown,
                    },
                    cases,
                    when,
                    fallback: Box::new(child(self, "fallback")),
                }
            }
            "range_dispatch" => {
                let flag = |key: &str| v.get(key).and_then(Value::as_bool);
                let mut entries: Vec<(f32, Node)> = v
                    .get("entries")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice)
                    .iter()
                    .filter_map(|e| {
                        let threshold = e.get("threshold")?.as_f64()? as f32;
                        Some((threshold, self.node(e.get("model")?, &transformation)))
                    })
                    .collect();
                entries.sort_by(|a, b| a.0.total_cmp(&b.0));
                Node::Range {
                    property: match kind(v, "property").as_str() {
                        "use_duration" => Range::UseDuration {
                            remaining: flag("remaining").unwrap_or(false),
                        },
                        "use_cycle" => Range::UseCycle {
                            period: v.get("period").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                        },
                        "crossbow/pull" => Range::CrossbowPull,
                        "damage" => Range::Damage {
                            normalize: flag("normalize").unwrap_or(true),
                        },
                        "count" => Range::Count {
                            normalize: flag("normalize").unwrap_or(true),
                        },
                        "custom_model_data" => index(v).map_or(Range::Unknown, Range::Custom),
                        "bundle/fullness" => Range::BundleFullness,
                        "cooldown" => Range::Cooldown,
                        "compass" => self.needle(
                            v,
                            match v.get("target").and_then(Value::as_str) {
                                Some("none") => Some(NeedleTo::Nowhere),
                                Some("lodestone") => Some(NeedleTo::Lodestone),
                                Some("spawn") => Some(NeedleTo::Spawn),
                                Some("recovery") => Some(NeedleTo::Recovery),
                                _ => None,
                            },
                        ),
                        "time" => self.needle(
                            v,
                            match v.get("source").and_then(Value::as_str) {
                                Some("random") => Some(NeedleTo::RandomTime),
                                Some("daytime") => Some(NeedleTo::Daytime),
                                Some("moon_phase") => Some(NeedleTo::MoonPhase),
                                _ => None,
                            },
                        ),
                        _ => Range::Unknown,
                    },
                    scale: v.get("scale").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                    entries,
                    fallback: Box::new(child(self, "fallback")),
                }
            }
            _ => Node::Empty,
        }
    }
}

/// Which value of the stack's `custom_model_data` is meant: the first unless it says;
/// none if it says nonsense.
fn index(v: &Value) -> Option<usize> {
    match v.get("index") {
        None => Some(0),
        Some(i) => i.as_i64().and_then(|i| usize::try_from(i).ok()),
    }
}

/// Parses a `local_time` select property (`LocalTime.java`): requires a valid `pattern`,
/// optional string `locale`, and optional valid `time_zone`. Anything invalid becomes
/// [`Select::Unknown`].
fn parse_local_time_select(v: &Value) -> Select {
    let Some(pattern) = v.get("pattern").and_then(Value::as_str) else {
        return Select::Unknown;
    };
    if !validate_time_pattern(pattern) {
        return Select::Unknown;
    }
    if let Some(locale) = v.get("locale")
        && !locale.is_string()
    {
        return Select::Unknown;
    }
    let tz_offset = match v.get("time_zone") {
        None => None,
        Some(tz) => {
            let Some(offset) = tz.as_str().and_then(parse_time_zone) else {
                return Select::Unknown;
            };
            Some(offset)
        }
    };
    Select::LocalTime {
        pattern: pattern.to_owned(),
        tz_offset,
    }
}

/// Returns whether `pattern` is a syntactically valid ICU `SimpleDateFormat` pattern
/// accepted by [`format_local_time`]: quotes must be balanced and every unquoted ASCII
/// letter must be a known pattern symbol.
fn validate_time_pattern(pattern: &str) -> bool {
    let mut in_quote = false;
    for ch in pattern.chars() {
        if ch == '\'' {
            in_quote = !in_quote;
        } else if !in_quote
            && ch.is_ascii_alphabetic()
            && !matches!(
                ch,
                'y' | 'Y'
                    | 'u'
                    | 'M'
                    | 'L'
                    | 'd'
                    | 'D'
                    | 'H'
                    | 'k'
                    | 'h'
                    | 'K'
                    | 'm'
                    | 's'
                    | 'S'
                    | 'a'
                    | 'E'
                    | 'e'
                    | 'c'
                    | 'Q'
                    | 'q'
                    | 'G'
                    | 'Z'
                    | 'X'
                    | 'x'
                    | 'O'
            )
        {
            return false;
        }
    }
    !in_quote
}

/// Parses UTC/GMT and fixed-offset timezone IDs (`UTC`, `GMT`, `Z`, `Etc/GMT±N`,
/// `UTC±HH:MM`, `GMT±HH`, `±HH:MM`, `±HHMM`) into seconds east of UTC.
fn parse_time_zone(s: &str) -> Option<i32> {
    if matches!(
        s,
        "UTC"
            | "GMT"
            | "UT"
            | "Z"
            | "Etc/UTC"
            | "Etc/GMT"
            | "Etc/GMT0"
            | "Etc/GMT+0"
            | "Etc/GMT-0"
            | "Etc/Universal"
            | "Etc/Zulu"
            | "Universal"
            | "Zulu"
    ) {
        return Some(0);
    }
    if let Some(rest) = s.strip_prefix("Etc/GMT") {
        // POSIX/IANA `Etc/GMT+N` is N hours WEST of Greenwich (inverted sign).
        let (sign, digits) = match rest.as_bytes().first()? {
            b'+' => (-1, &rest[1..]),
            b'-' => (1, &rest[1..]),
            _ => return None,
        };
        let hours: i32 = digits.parse().ok()?;
        return (0..=14).contains(&hours).then_some(sign * hours * 3600);
    }
    let rest = s
        .strip_prefix("UTC")
        .or_else(|| s.strip_prefix("GMT"))
        .or_else(|| s.strip_prefix("UT"))
        .unwrap_or(s);
    let (sign, body) = match rest.as_bytes().first()? {
        b'+' => (1, &rest[1..]),
        b'-' => (-1, &rest[1..]),
        _ => return None,
    };
    let (h, m, sec) = if body.contains(':') {
        let mut parts = body.split(':');
        let h: i32 = parts.next()?.parse().ok()?;
        let m: i32 = parts.next()?.parse().ok()?;
        let sec: i32 = match parts.next() {
            None => 0,
            Some(s) if parts.next().is_none() => s.parse().ok()?,
            Some(_) => return None,
        };
        (h, m, sec)
    } else if body.bytes().all(|b| b.is_ascii_digit()) {
        match body.len() {
            1 | 2 => (body.parse().ok()?, 0, 0),
            4 => (body[..2].parse().ok()?, body[2..].parse().ok()?, 0),
            6 => (
                body[..2].parse().ok()?,
                body[2..4].parse().ok()?,
                body[4..].parse().ok()?,
            ),
            _ => return None,
        }
    } else {
        return None;
    };
    if h > 18 || m >= 60 || sec >= 60 {
        return None;
    }
    let total = h * 3600 + m * 60 + sec;
    (total <= 18 * 3600).then_some(sign * total)
}

fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = (y + i64::from(m <= 2)) as i32;
    (year, m as u8, d as u8)
}

/// Shifts `dt` from its own `utc_offset` to `target_offset` seconds east of UTC.
fn shift_local_time(dt: LocalTime, target_offset: i32) -> LocalTime {
    let delta = i64::from(target_offset) - i64::from(dt.utc_offset);
    if delta == 0 {
        return dt;
    }
    let days = days_from_civil(dt.year, dt.month, dt.day);
    let secs = days * 86_400
        + i64::from(dt.hour) * 3600
        + i64::from(dt.minute) * 60
        + i64::from(dt.second)
        + delta;
    let new_days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(new_days);
    LocalTime {
        year,
        month,
        day,
        weekday: (new_days + 4).rem_euclid(7) as u8,
        hour: (rem / 3600) as u8,
        minute: ((rem % 3600) / 60) as u8,
        second: (rem % 60) as u8,
        utc_offset: target_offset,
    }
}

/// Formats `dt` (shifted to `tz_offset` if set) using an ICU `SimpleDateFormat` `pattern`
/// (`LocalTime.java`).
pub fn format_local_time(pattern: &str, dt: LocalTime, tz_offset: Option<i32>) -> String {
    use std::fmt::Write as _;

    const MONTHS_SHORT: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    const MONTHS_FULL: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const MONTHS_NARROW: [&str; 12] = ["J", "F", "M", "A", "M", "J", "J", "A", "S", "O", "N", "D"];
    const DAYS_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const DAYS_FULL: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const DAYS_NARROW: [&str; 7] = ["S", "M", "T", "W", "T", "F", "S"];
    const QUARTERS_FULL: [&str; 4] = ["1st quarter", "2nd quarter", "3rd quarter", "4th quarter"];

    let dt = match tz_offset {
        Some(off) => shift_local_time(dt, off),
        None => dt,
    };
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\'' {
            if chars.peek() == Some(&'\'') {
                chars.next();
                out.push('\'');
                continue;
            }
            while let Some(lit) = chars.next() {
                if lit == '\'' {
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                        out.push('\'');
                    } else {
                        break;
                    }
                } else {
                    out.push(lit);
                }
            }
            continue;
        }
        if !ch.is_ascii_alphabetic() {
            out.push(ch);
            continue;
        }
        let mut count = 1usize;
        while chars.peek() == Some(&ch) {
            chars.next();
            count += 1;
        }
        let month_idx = usize::from(dt.month.saturating_sub(1).min(11));
        let day_idx = usize::from(dt.weekday.min(6));
        match ch {
            'y' | 'Y' | 'u' => {
                if count == 2 {
                    let _ = write!(out, "{:02}", dt.year.rem_euclid(100));
                } else if dt.year < 0 {
                    let _ = write!(out, "-{:0width$}", dt.year.unsigned_abs(), width = count);
                } else {
                    let _ = write!(out, "{:0width$}", dt.year, width = count);
                }
            }
            'M' | 'L' => match count {
                1 => {
                    let _ = write!(out, "{}", dt.month);
                }
                2 => {
                    let _ = write!(out, "{:02}", dt.month);
                }
                3 => out.push_str(MONTHS_SHORT[month_idx]),
                4 => out.push_str(MONTHS_FULL[month_idx]),
                _ => out.push_str(MONTHS_NARROW[month_idx]),
            },
            'd' => {
                let _ = write!(out, "{:0width$}", dt.day, width = count);
            }
            'D' => {
                let doy =
                    days_from_civil(dt.year, dt.month, dt.day) - days_from_civil(dt.year, 1, 1) + 1;
                let _ = write!(out, "{doy:0count$}");
            }
            'H' => {
                let _ = write!(out, "{:0width$}", dt.hour, width = count);
            }
            'k' => {
                let h = if dt.hour == 0 { 24 } else { dt.hour };
                let _ = write!(out, "{h:0count$}");
            }
            'h' => {
                let h = match dt.hour % 12 {
                    0 => 12,
                    h => h,
                };
                let _ = write!(out, "{h:0count$}");
            }
            'K' => {
                let _ = write!(out, "{:0width$}", dt.hour % 12, width = count);
            }
            'm' => {
                let _ = write!(out, "{:0width$}", dt.minute, width = count);
            }
            's' => {
                let _ = write!(out, "{:0width$}", dt.second, width = count);
            }
            'S' => {
                for _ in 0..count {
                    out.push('0');
                }
            }
            'a' => out.push_str(if dt.hour < 12 { "AM" } else { "PM" }),
            'E' => match count {
                1..=3 => out.push_str(DAYS_SHORT[day_idx]),
                4 => out.push_str(DAYS_FULL[day_idx]),
                _ => out.push_str(DAYS_NARROW[day_idx]),
            },
            'e' | 'c' => match count {
                1 => {
                    let _ = write!(out, "{}", dt.weekday + 1);
                }
                2 => {
                    let _ = write!(out, "{:02}", dt.weekday + 1);
                }
                3 => out.push_str(DAYS_SHORT[day_idx]),
                4 => out.push_str(DAYS_FULL[day_idx]),
                _ => out.push_str(DAYS_NARROW[day_idx]),
            },
            'Q' | 'q' => {
                let q = month_idx / 3;
                match count {
                    1 => {
                        let _ = write!(out, "{}", q + 1);
                    }
                    2 => {
                        let _ = write!(out, "{:02}", q + 1);
                    }
                    3 => {
                        let _ = write!(out, "Q{}", q + 1);
                    }
                    _ => out.push_str(QUARTERS_FULL[q]),
                }
            }
            'G' => out.push_str(if dt.year > 0 { "AD" } else { "BC" }),
            'Z' | 'X' | 'x' | 'O' => {
                let off = dt.utc_offset;
                let sign = if off < 0 { '-' } else { '+' };
                let abs = off.unsigned_abs();
                let oh = abs / 3600;
                let om = (abs % 3600) / 60;
                match ch {
                    'Z' => match count {
                        1..=3 => {
                            let _ = write!(out, "{sign}{oh:02}{om:02}");
                        }
                        4 => {
                            let _ = write!(out, "GMT{sign}{oh:02}:{om:02}");
                        }
                        _ if off == 0 => out.push('Z'),
                        _ => {
                            let _ = write!(out, "{sign}{oh:02}:{om:02}");
                        }
                    },
                    'X' if off == 0 => out.push('Z'),
                    'X' | 'x' => match count {
                        1 => {
                            if om == 0 {
                                let _ = write!(out, "{sign}{oh:02}");
                            } else {
                                let _ = write!(out, "{sign}{oh:02}{om:02}");
                            }
                        }
                        2 => {
                            let _ = write!(out, "{sign}{oh:02}{om:02}");
                        }
                        _ => {
                            let _ = write!(out, "{sign}{oh:02}:{om:02}");
                        }
                    },
                    'O' => {
                        if count < 4 {
                            if om == 0 {
                                let _ = write!(out, "GMT{sign}{oh}");
                            } else {
                                let _ = write!(out, "GMT{sign}{oh}:{om:02}");
                            }
                        } else {
                            let _ = write!(out, "GMT{sign}{oh:02}:{om:02}");
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    out
}

/// `GrassColor.get`: the grass colour map at a temperature and a downfall.
fn grass(map: Option<&Image>, temperature: f64, downfall: f64) -> u32 {
    let downfall = downfall * temperature;
    let x = ((1.0 - temperature) * 255.0) as i32;
    let y = ((1.0 - downfall) * 255.0) as i32;
    let index = y << 8 | x;
    map.and_then(|m| m.pixels.get(usize::try_from(index).ok()?))
        .map_or(NO_GRASS, |c| c & 0xFF_FFFF)
}

/// The flat model the game makes of one of an item's pictures
/// (`ItemModelGenerator.bakeExtrudedSprite`): the picture seen from the front and from
/// behind, a sixteenth of a block apart, and a side for every edge of what it shows.
/// Returns `(quads, all_opaque)`; `None` if it would have more than `max_quads` quads.
fn flat_layer(
    atlas: &Atlas,
    sprite: &Sprite,
    layer: i32,
    max_quads: usize,
    cancelled: &dyn Fn() -> bool,
) -> Option<(Vec<BakedQuad>, bool)> {
    if max_quads < 2 || cancelled() {
        return None;
    }
    let material = Material {
        atlas,
        sprite,
        force_translucent: false,
    };
    let quad = |from: Vec3, to: Vec3, uvs: [f32; 4], direction: u8| {
        let mut faces: [Option<Face>; 6] = Default::default();
        let face = Face {
            cull: None,
            tint_index: layer,
            texture: String::new(),
            uvs: Some(uvs),
            rotation: 0,
        };
        faces[usize::from(direction)] = Some(face.clone());
        let element = Element {
            from,
            to,
            faces,
            rotation: None,
            shade_direction: None,
            light_emission: 0,
        };
        // Skip rect_transparency: the caller overwrites `q.layer` from `sprite.transparency`.
        bake_quad_with(
            &element,
            &face,
            direction,
            &material,
            None,
            None,
            Some(sprite.transparency),
            None,
        )
    };
    const SOUTH: u8 = 3;
    const NORTH: u8 = 2;
    let (width, height) = (sprite.width as i32, sprite.height as i32);
    // Which texels show something, in any of the picture's frames.
    let frames: Vec<(&Image, u32, u32)> = match sprite.animated.and_then(|i| atlas.animated.get(i))
    {
        Some(animated) => {
            let mut seen = Vec::new();
            let mut unique = std::collections::HashSet::new();
            for &(frame, _) in &animated.animation.frames {
                if unique.insert(frame) {
                    seen.push(frame);
                }
            }
            seen.into_iter()
                .map(|frame| {
                    let (fx, fy) = animated.animation.frame_pos(frame);
                    (&animated.levels[0], fx * sprite.width, fy * sprite.height)
                })
                .collect()
        }
        None => vec![(
            &atlas.levels[0],
            sprite.x + sprite.padding,
            sprite.y + sprite.padding,
        )],
    };
    let (x_scale, y_scale) = (16.0 / width as f32, 16.0 / height as f32);
    // Up, down, left, right: where the texel beside lies, and the direction of the side.
    const SIDES: [(i32, i32, u8); 4] = [(0, -1, 1), (0, 1, 0), (-1, 0, 5), (1, 0, 4)];
    let mut sides = std::collections::BTreeSet::new();
    for &(image, ox, oy) in &frames {
        if cancelled() {
            return None;
        }
        let clear = |x: i32, y: i32| {
            x < 0
                || y < 0
                || x >= width
                || y >= height
                || alpha(image.get(ox + x as u32, oy + y as u32)) == 0
        };
        for y in 0..height {
            if y & 15 == 0 && cancelled() {
                return None;
            }
            for x in 0..width {
                if clear(x, y) {
                    continue;
                }
                for (side, (dx, dy, _)) in SIDES.iter().enumerate() {
                    if clear(x + dx, y + dy) {
                        sides.insert((side, x, y));
                    }
                }
                if sides.len() + 2 > max_quads {
                    return None;
                }
            }
        }
    }
    // For non-animated binary-alpha sprites, replace the full 16x16 front/back cutout
    // quads with greedy-merged opaque rects so every fragment is 100% opaque (SOLID, no
    // alpha-test `discard`, full Early-Z) with bit-identical texel coverage.
    let mut greedy_rects: Option<Vec<(i32, i32, i32, i32)>> = None;
    if sprite.animated.is_none()
        && !sprite.transparency.translucent
        && sprite.transparency.transparent
        && width > 0
        && height > 0
        && width <= 128
        && height <= 128
        && let Some(&(image, ox, oy)) = frames.first()
    {
        let cells = (width * height) as usize;
        let mut mask = vec![false; cells];
        let mut binary = true;
        'scan: for y in 0..height {
            for x in 0..width {
                let a = alpha(image.get(ox + x as u32, oy + y as u32));
                if a == 255 {
                    mask[(y * width + x) as usize] = true;
                } else if a != 0 {
                    binary = false;
                    break 'scan;
                }
            }
        }
        if binary {
            let mut rects: Vec<(i32, i32, i32, i32)> = Vec::new();
            let mut used = vec![false; cells];
            let mut too_many = false;
            for y in 0..height {
                for x in 0..width {
                    let idx = (y * width + x) as usize;
                    if !mask[idx] || used[idx] {
                        continue;
                    }
                    let mut x1 = x + 1;
                    while x1 < width {
                        let i = (y * width + x1) as usize;
                        if !mask[i] || used[i] {
                            break;
                        }
                        x1 += 1;
                    }
                    let mut y1 = y + 1;
                    'grow_y: while y1 < height {
                        for gx in x..x1 {
                            let i = (y1 * width + gx) as usize;
                            if !mask[i] || used[i] {
                                break 'grow_y;
                            }
                        }
                        y1 += 1;
                    }
                    for gy in y..y1 {
                        for gx in x..x1 {
                            used[(gy * width + gx) as usize] = true;
                        }
                    }
                    rects.push((x, y, x1, y1));
                    if rects.len() > 32 {
                        too_many = true;
                        break;
                    }
                }
                if too_many {
                    break;
                }
            }
            if !too_many && !rects.is_empty() && rects.len() * 2 + sides.len() <= max_quads {
                greedy_rects = Some(rects);
            }
        }
    }
    let (mut out, all_opaque) = if let Some(rects) = greedy_rects {
        let mut out = Vec::with_capacity(rects.len() * 2 + sides.len());
        for (x0, y0, x1, y1) in rects {
            let fx0 = x0 as f32 * x_scale;
            let fx1 = x1 as f32 * x_scale;
            let fy0 = 16.0 - y1 as f32 * y_scale;
            let fy1 = 16.0 - y0 as f32 * y_scale;
            let (u0, v0) = (x0 as f32 * x_scale, y0 as f32 * y_scale);
            let (u1, v1) = (x1 as f32 * x_scale, y1 as f32 * y_scale);
            out.push(quad(
                [fx0, fy0, 7.5],
                [fx1, fy1, 8.5],
                [u0, v0, u1, v1],
                SOUTH,
            ));
            out.push(quad(
                [fx0, fy0, 7.5],
                [fx1, fy1, 8.5],
                [u1, v0, u0, v1],
                NORTH,
            ));
        }
        (out, true)
    } else {
        let mut out = Vec::with_capacity(2 + sides.len());
        out.push(quad(
            [0.0, 0.0, 7.5],
            [16.0, 16.0, 8.5],
            [0.0, 0.0, 16.0, 16.0],
            SOUTH,
        ));
        out.push(quad(
            [0.0, 0.0, 7.5],
            [16.0, 16.0, 8.5],
            [16.0, 0.0, 0.0, 16.0],
            NORTH,
        ));
        (
            out,
            !sprite.transparency.transparent && !sprite.transparency.translucent,
        )
    };
    for (step, (side, x, y)) in sides.into_iter().enumerate() {
        if step & 255 == 0 && cancelled() {
            return None;
        }
        let (x, y) = (x as f32, y as f32);
        let across = side < 2;
        let (u0, u1) = (x + 0.1, x + 1.0 - 0.1);
        let (v0, v1) = if across {
            (y + 0.1, y + 1.0 - 0.1)
        } else {
            (y + 1.0 - 0.1, y + 0.1)
        };
        let (mut start, mut end) = ([x, y], [x, y]);
        match side {
            0 => end[0] += 1.0,
            1 => {
                end[0] += 1.0;
                start[1] += 1.0;
                end[1] += 1.0;
            }
            2 => end[1] += 1.0,
            _ => {
                start[0] += 1.0;
                end[0] += 1.0;
                end[1] += 1.0;
            }
        }
        let (sx, ex) = (start[0] * x_scale, end[0] * x_scale);
        let (sy, ey) = (16.0 - start[1] * y_scale, 16.0 - end[1] * y_scale);
        let (from, to) = match side {
            0 => ([sx, sy, 7.5], [ex, sy, 8.5]),
            1 => ([sx, ey, 7.5], [ex, ey, 8.5]),
            2 => ([sx, sy, 7.5], [sx, ey, 8.5]),
            _ => ([ex, sy, 7.5], [ex, ey, 8.5]),
        };
        let uvs = [u0 * x_scale, v0 * y_scale, u1 * x_scale, v1 * y_scale];
        out.push(quad(from, to, uvs, SIDES[side].2));
    }
    Some((out, all_opaque))
}

/// Bakes the four fake block-state item frame models (`BlockStateDefinitions`) when the
/// pack contains them: `[item_frame, item_frame_map, glow_item_frame, glow_item_frame_map]`.
fn bake_frame_meshes(baker: &mut Baker<'_>) -> [Option<u32>; 4] {
    const NAMES: [&str; 4] = [
        "block/item_frame",
        "block/item_frame_map",
        "block/glow_item_frame",
        "block/glow_item_frame_map",
    ];
    NAMES.map(|path| {
        let id = Id::minecraft(path)?;
        baker.files.model(&id)?;
        Some(baker.mesh(&id))
    })
}

impl ItemModels {
    /// Bakes every item definition of `resources` and the models they name, with the
    /// sprites of the block and item atlases and the grass colour map.
    /// Streams definitions one file at a time so huge packs don't buffer all JSON in RAM.
    pub fn bake(
        resources: &Resources,
        blocks: &Atlas,
        items: &Atlas,
        grass: Option<&Image>,
    ) -> ItemModels {
        let listed = resources.list("items", |p| p.ends_with(".json"));
        let mut baker = Baker::new(resources, blocks, items, grass);
        let mut out = HashMap::new();
        let mut swap_scales = HashMap::new();
        for (id, r) in &listed {
            if resources.cancelled() {
                baker.warn("the load was cancelled".into());
                break;
            }
            let Some(name) = id
                .path()
                .strip_prefix("items/")
                .and_then(|p| p.strip_suffix(".json"))
            else {
                continue;
            };
            let Ok(text) = r.text() else {
                continue;
            };
            let item_id = format!("{}:{name}", id.namespace());
            baker.bake_definition(&item_id, &text, &mut out, &mut swap_scales);
        }
        let frame_meshes = bake_frame_meshes(&mut baker);
        let special_textures = baker
            .special_files
            .into_iter()
            .filter_map(|(key, file)| {
                if resources.cancelled() {
                    return None;
                }
                let image = resources.get(&file)?.image(MAX_SPECIAL_TEXTURE_SIDE).ok()?;
                Some((key, image))
            })
            .collect();
        ItemModels {
            asks: asks(&out),
            needles: baker.needles,
            definitions: out,
            swap_scales,
            meshes: baker.meshes,
            frame_meshes,
            max_resolved: baker.limits.item_resolved_models,
            warnings: baker.warnings,
            names: baker.names,
            special_textures,
        }
    }

    /// The same, from the definitions' ids (`minecraft:stick`) and texts.
    pub fn bake_from(
        files: &dyn ModelFiles,
        definitions: &[(String, String)],
        blocks: &Atlas,
        items: &Atlas,
        grass: Option<&Image>,
    ) -> ItemModels {
        let mut baker = Baker::new(files, blocks, items, grass);
        let mut out = HashMap::new();
        let mut swap_scales = HashMap::new();
        for (id, text) in definitions {
            if files.cancelled() {
                baker.warn("the load was cancelled".into());
                break;
            }
            baker.bake_definition(id, text, &mut out, &mut swap_scales);
        }
        let frame_meshes = bake_frame_meshes(&mut baker);
        ItemModels {
            asks: asks(&out),
            needles: baker.needles,
            definitions: out,
            swap_scales,
            meshes: baker.meshes,
            frame_meshes,
            max_resolved: baker.limits.item_resolved_models,
            warnings: baker.warnings,
            names: baker.names,
            special_textures: Vec::new(),
        }
    }

    /// What the definition `id` draws for a stack held so, in order.
    pub fn resolve<'a>(&'a self, id: &str, held: &Held<'_>, out: &mut Vec<Drawn<'a>>) {
        self.resolve_each(id, held, &mut |leaf| out.push(leaf));
    }

    /// The same, each leaf given to `each` as it is found.
    pub fn resolve_each<'a>(&'a self, id: &str, held: &Held<'_>, each: &mut dyn FnMut(Drawn<'a>)) {
        if let Some(node) = self.definitions.get(id) {
            let mut left = if self.max_resolved == 0 {
                usize::MAX
            } else {
                self.max_resolved
            };
            node.resolve(held, &mut left, each);
        }
    }

    /// Whether the item definition `id` depends on wall-clock `local_time`.
    pub fn uses_local_time(&self, id: &str) -> bool {
        self.asks.get(id).is_some_and(|a| a.local_time)
    }

    /// Whether what the definition `id` draws goes by who has the stack or by the level (a
    /// compass, a clock): then no drawing of it can be kept.
    pub fn is_live(&self, id: &str) -> bool {
        self.asks.get(id).is_some_and(|a| a.live)
    }

    /// Whether it goes by whether its holder has a line out with it (a fishing rod).
    pub fn asks_cast(&self, id: &str) -> bool {
        self.asks.get(id).is_some_and(|a| a.cast)
    }

    /// How many needles the definitions have: every [`Needle::index`] is below this.
    pub fn needles(&self) -> usize {
        self.needles as usize
    }

    pub fn mesh(&self, index: u32) -> Option<&ItemMesh> {
        self.meshes.get(index as usize)
    }

    /// The picture a special model names: its path below `textures/entity` (or full
    /// texture id when outside `textures/entity/`).
    pub fn name(&self, name: Name) -> &str {
        self.names.get(name.0 as usize).map_or("", String::as_str)
    }

    /// Pictures referenced by special item models, decoded during [`ItemModels::bake`].
    pub fn special_textures(&self) -> &[(String, Image)] {
        &self.special_textures
    }

    /// Takes the decoded special-model textures so the renderer can keep them for lazy
    /// GPU upload without duplicating CPU memory.
    pub fn take_special_textures(&mut self) -> Vec<(String, Image)> {
        std::mem::take(&mut self.special_textures)
    }

    /// `swapAnimationScale` of the definition `id`: 1 unless it says otherwise.
    pub fn swap_scale(&self, id: &str) -> f32 {
        self.swap_scales.get(id).copied().unwrap_or(1.0)
    }

    pub fn len(&self) -> usize {
        self.definitions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.definitions.is_empty()
    }

    /// How many models and quads were baked.
    pub fn counts(&self) -> (usize, usize) {
        (
            self.meshes.len(),
            self.meshes.iter().map(|m| m.quads.len()).sum(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::atlas::{ATLASES, missing_id};
    use crate::image::Transparency;

    fn sprite(x: u32, size: u32, transparent: bool, translucent: bool) -> Sprite {
        Sprite {
            x,
            y: 0,
            padding: 0,
            width: size,
            height: size,
            transparency: Transparency {
                transparent,
                translucent,
            },
            blur: false,
            clamp: false,
            gui: None,
            animated: None,
        }
    }

    fn id(path: &str) -> Id {
        Id::minecraft(path).unwrap()
    }

    /// The blocks: the missing sprite and an opaque `block/a`, 16 texels each in 32 x 16.
    fn blocks() -> Atlas {
        let mut level = Image::new(32, 16);
        level.pixels.fill(0xFF80_8080);
        Atlas {
            def: ATLASES[1],
            width: 32,
            height: 16,
            max_level: 0,
            levels: vec![level],
            sprites: BTreeMap::from([
                (missing_id(), sprite(0, 16, false, false)),
                (id("block/a"), sprite(16, 16, false, false)),
            ]),
            animated: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// The items, 4 texels each in 16 x 4: the missing sprite, `item/dot` (one texel
    /// shown, at x 1 and y 2), `item/bar` (its top row shown) and `item/haze` (all of it
    /// half seen through).
    fn items() -> Atlas {
        let mut level = Image::new(16, 4);
        for y in 0..4 {
            for x in 0..16 {
                let alpha = match x {
                    0..4 => 255,
                    4..8 => u32::from((x, y) == (5, 2)) * 255,
                    8..12 => u32::from(y == 0) * 255,
                    _ => 128,
                };
                level.set(x, y, alpha << 24 | 0x40_4040);
            }
        }
        Atlas {
            def: ATLASES[2],
            width: 16,
            height: 4,
            max_level: 0,
            levels: vec![level],
            sprites: BTreeMap::from([
                (missing_id(), sprite(0, 4, false, false)),
                (id("item/dot"), sprite(4, 4, true, false)),
                (id("item/bar"), sprite(8, 4, true, false)),
                (id("item/haze"), sprite(12, 4, false, true)),
            ]),
            animated: Vec::new(),
            warnings: Vec::new(),
        }
    }

    #[derive(Default)]
    struct Files(HashMap<String, String>);

    impl ModelFiles for Files {
        fn model(&self, id: &Id) -> Option<String> {
            self.0.get(&id.to_string()).cloned()
        }

        fn blockstates(&self, _: &Id) -> Vec<String> {
            Vec::new()
        }
    }

    fn files() -> Files {
        let mut f = Files::default();
        let mut add = |name: &str, text: &str| {
            f.0.insert(format!("minecraft:{name}"), text.to_owned());
        };
        add(
            "item/generated",
            r#"{"parent": "builtin/generated", "display": {
                "thirdperson_righthand": {"rotation": [0, 0, 0], "translation": [0, 3, 1], "scale": [0.55, 0.55, 0.55]},
                "head": {"translation": [0, 200, -90], "scale": [9, -9, 1]}}}"#,
        );
        add(
            "item/handheld",
            r#"{"parent": "item/generated", "display": {
                "thirdperson_righthand": {"rotation": [0, -90, 55]},
                "thirdperson_lefthand": {"rotation": [0, 90, -55]}}}"#,
        );
        add(
            "item/dot",
            r#"{"parent": "item/generated", "textures": {"layer0": "item/dot"}}"#,
        );
        add(
            "item/two",
            r#"{"parent": "item/handheld", "textures": {"layer0": "item/bar", "layer1": "item/haze"}}"#,
        );
        add(
            "block/cube",
            r##"{"textures": {"all": "block/a"},
                "display": {"thirdperson_righthand": {"rotation": [75, 45, 0], "scale": [0.375, 0.375, 0.375]}},
                "elements": [{"from": [0, 0, 0], "to": [16, 8, 16], "faces": {
                    "up": {"texture": "#all", "tintindex": 0},
                    "north": {"texture": "#all"}}}]}"##,
        );
        add("item/loop", r#"{"parent": "item/loop"}"#);
        f
    }

    fn bake(definitions: &[(&str, &str)]) -> ItemModels {
        let definitions: Vec<(String, String)> = definitions
            .iter()
            .map(|(id, text)| ((*id).to_owned(), (*text).to_owned()))
            .collect();
        ItemModels::bake_from(&files(), &definitions, &blocks(), &items(), None)
    }

    fn held<'a>(has: &'a dyn Fn(&str, bool) -> bool) -> Held<'a> {
        Held {
            context: "thirdperson_righthand",
            left_handed: false,
            using: false,
            use_ticks: 0,
            use_remaining: 0,
            damage: None,
            count: (1, 64),
            charge: "none",
            charge_ticks: 25.0,
            trim_material: None,
            block_state: &[],
            has_component: has,
            local_time: None,
            custom: CustomModelData::default(),
            bundle_fullness: 0.0,
            bundle_selected: false,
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

    const NONE: &dyn Fn(&str, bool) -> bool = &|_, _| false;

    fn model(models: &ItemModels, id: &str, held: &Held<'_>) -> Vec<u32> {
        let mut out = Vec::new();
        models.resolve(id, held, &mut out);
        out.iter()
            .map(|d| match d {
                Drawn::Model { mesh, .. } => *mesh,
                Drawn::Special { base, .. } => *base,
                Drawn::BundleItem => u32::MAX,
            })
            .collect()
    }

    /// What packs of servers pick their items' looks by: the stack's own numbers, texts,
    /// flags and colours (`custom_model_data`).
    #[test]
    fn a_stacks_own_data_picks_its_model() {
        let m = |name: &str| format!(r#"{{"type": "model", "model": "item/{name}"}}"#);
        let (dot, cube) = (m("dot"), m("cube"));
        let range = format!(
            r#"{{"model": {{"type": "range_dispatch", "property": "custom_model_data", "index": 1,
                "entries": [{{"threshold": 7, "model": {cube}}}, {{"threshold": 3, "model": {dot}}}],
                "fallback": {{"type": "empty"}}}}}}"#
        );
        let select = format!(
            r#"{{"model": {{"type": "minecraft:select", "property": "minecraft:custom_model_data",
                "cases": [{{"when": ["a", "b"], "model": {cube}}}, {{"when": "b", "model": {dot}}}],
                "fallback": {{"type": "empty"}}}}}}"#
        );
        let flag = format!(
            r#"{{"model": {{"type": "condition", "property": "custom_model_data",
                "on_true": {cube}, "on_false": {dot}}}}}"#
        );
        let wrong = flag.replace(r#""on_true""#, r#""index": -1, "on_true""#);
        let tinted = r#"{"model": {"type": "model", "model": "item/cube", "tints": [
            {"type": "custom_model_data", "index": 2, "default": 5}, {"type": "firework"}]}}"#;
        let models = bake(&[
            ("a:dot", &format!(r#"{{"model": {dot}}}"#)),
            ("a:cube", &format!(r#"{{"model": {cube}}}"#)),
            ("a:range", &range),
            ("a:select", &select),
            ("a:flag", &flag),
            ("a:wrong", &wrong),
            ("a:tinted", tinted),
        ]);
        let plain = held(NONE);
        let one = |id: &str| model(&models, id, &plain);
        let (dot, cube) = (one("a:dot"), one("a:cube"));
        assert_ne!(dot, cube);
        let with = |id: &str, custom: CustomModelData<'_>| {
            let mut held = held(NONE);
            held.custom = custom;
            model(&models, id, &held)
        };
        let floats = |floats: &[f32]| {
            with(
                "a:range",
                CustomModelData {
                    floats,
                    ..Default::default()
                },
            )
        };
        assert!(floats(&[]).is_empty());
        assert!(floats(&[9.0, 2.9]).is_empty());
        assert_eq!(floats(&[0.0, 3.0]), dot);
        assert_eq!(floats(&[0.0, 6.9]), dot);
        assert_eq!(floats(&[0.0, 1e9]), cube);
        assert!(floats(&[0.0, f32::NAN]).is_empty());
        let text = |s: &str| {
            with(
                "a:select",
                CustomModelData {
                    strings: &[s.to_owned()],
                    ..Default::default()
                },
            )
        };
        // (Of two cases with one answer the last is taken.)
        assert_eq!(
            [text("a"), text("b"), text("c")],
            [cube.clone(), dot.clone(), vec![]]
        );
        assert!(one("a:select").is_empty());
        let flags = |id: &str, flags: &[bool]| {
            with(
                id,
                CustomModelData {
                    flags,
                    ..Default::default()
                },
            )
        };
        assert_eq!(flags("a:flag", &[true]), cube);
        assert_eq!(flags("a:flag", &[false, true]), dot);
        assert_eq!(flags("a:flag", &[]), dot);
        assert_eq!(flags("a:wrong", &[true]), dot);
        let mut out = Vec::new();
        models.resolve("a:tinted", &plain, &mut out);
        let Drawn::Model { tints, .. } = out[0] else {
            panic!("{out:?}")
        };
        assert_eq!(tints, [Tint::Custom(2, 5), Tint::Firework(0xFF_FFFF)]);
        // Nothing of it is the world's: its drawings can be kept.
        assert!(!models.is_live("a:range") && !models.asks_cast("a:flag"));
    }

    /// Compasses, clocks, rods and bundles, as the game's own definitions ask.
    #[test]
    fn who_has_it_and_where_pick_a_model() {
        let m = |name: &str| format!(r#"{{"type": "model", "model": "item/{name}"}}"#);
        let (dot, cube) = (m("dot"), m("cube"));
        let needle = |ask: &str| {
            format!(
                r#"{{"type": "range_dispatch", {ask}, "scale": 32,
                    "entries": [{{"threshold": 0, "model": {dot}}}, {{"threshold": 15.5, "model": {cube}}}]}}"#
            )
        };
        let compass = needle(r#""property": "compass", "target": "lodestone""#);
        let clock = format!(
            r#"{{"model": {{"type": "select", "property": "context_dimension", "cases": [
                {{"when": "overworld", "model": {}}}], "fallback": {}}}}}"#,
            needle(r#""property": "time", "source": "daytime", "wobble": false"#),
            needle(r#""property": "time", "source": "random""#),
        );
        let either = |property: &str| {
            format!(
                r#"{{"model": {{"type": "condition", "property": "{property}",
                    "on_true": {cube}, "on_false": {dot}}}}}"#
            )
        };
        let bundle = r#"{"model": {"type": "composite", "models": [
            {"type": "model", "model": "item/dot"}, {"type": "bundle/selected_item"}]}}"#;
        let models = bake(&[
            ("a:dot", &format!(r#"{{"model": {dot}}}"#)),
            ("a:cube", &format!(r#"{{"model": {cube}}}"#)),
            ("a:compass", &format!(r#"{{"model": {compass}}}"#)),
            ("a:clock", &clock),
            ("a:rod", &either("fishing_rod/cast")),
            ("a:open", &either("bundle/has_selected_item")),
            ("a:more", &either("extended_view")),
            ("a:bundle", bundle),
        ]);
        let plain = held(NONE);
        let (dot, cube) = (
            model(&models, "a:dot", &plain),
            model(&models, "a:cube", &plain),
        );
        // Without a holder a needle is at 0.
        assert_eq!(model(&models, "a:compass", &plain), dot);
        let asked = std::cell::RefCell::new(Vec::new());
        let ask = |n: Needle| {
            asked.borrow_mut().push(n);
            0.5
        };
        let mut by = held(NONE);
        by.needle = Some(&ask);
        assert_eq!(model(&models, "a:compass", &by), cube);
        assert_eq!(model(&models, "a:clock", &by), cube);
        by.dimension = Some("minecraft:overworld");
        assert_eq!(model(&models, "a:clock", &by), cube);
        let asked = asked.into_inner();
        assert_eq!(
            [asked[0].to, asked[1].to, asked[2].to],
            [NeedleTo::Lodestone, NeedleTo::RandomTime, NeedleTo::Daytime]
        );
        assert_eq!(
            asked.iter().map(|n| n.wobble).collect::<Vec<_>>(),
            [true, true, false]
        );
        // Each swings for itself.
        let mut numbers: Vec<u32> = asked.iter().map(|n| n.index).collect();
        numbers.sort_unstable();
        assert_eq!((numbers, models.needles()), (vec![0, 1, 2], 3));
        for (id, set) in [
            ("a:rod", (|h| h.cast = true) as fn(&mut Held<'_>)),
            ("a:open", |h| h.bundle_selected = true),
            ("a:more", |h| (h.shift, h.context) = (true, "gui")),
        ] {
            let mut h = held(NONE);
            assert_eq!(model(&models, id, &h), dot, "{id}");
            set(&mut h);
            assert_eq!(model(&models, id, &h), cube, "{id}");
        }
        // (Shift is only asked about in screens.)
        let mut h = held(NONE);
        h.shift = true;
        assert_eq!(model(&models, "a:more", &h), dot);
        assert_eq!(model(&models, "a:bundle", &plain), [dot[0], u32::MAX]);
        // What can't be kept from one frame to the next.
        let live: Vec<bool> = ["a:compass", "a:clock", "a:more", "a:rod", "a:open", "a:dot"]
            .map(|id| models.is_live(id))
            .into();
        assert_eq!(live, [true, true, true, false, false, false]);
        assert!(models.asks_cast("a:rod") && !models.asks_cast("a:open"));
    }

    #[test]
    fn a_picture_becomes_a_flat_model_with_sides_around_what_it_shows() {
        let models = bake(&[(
            "a:dot",
            r#"{"model": {"type": "model", "model": "item/dot"}}"#,
        )]);
        assert!(models.warnings.is_empty(), "{:?}", models.warnings);
        let mesh = models
            .mesh(model(&models, "a:dot", &held(NONE))[0])
            .unwrap();
        // The front, the back, and the four sides of its one texel.
        assert_eq!(mesh.quads.len(), 6);
        assert_eq!(
            mesh.runs,
            [Run {
                block_atlas: false,
                translucent: false,
                opaque: true,
                tint_index: 0,
                first: 0,
                count: 6
            }]
        );
        let (front, back) = (&mesh.quads[0], &mesh.quads[1]);
        assert_eq!((front.direction, back.direction), (3, 2));
        assert!(front.positions.iter().all(|p| p[2] == 8.5 / 16.0));
        assert!(back.positions.iter().all(|p| p[2] == 7.5 / 16.0));
        // Binary-alpha non-animated sprites greedily merge opaque front/back rects tightly
        // around the single opaque texel at (1, 2) of the 4x4 sprite (u: 5/16..6/16, v: 2/4..3/4).
        for quad in [front, back] {
            let us: Vec<f32> = quad.uvs.iter().map(|uv| uv[0]).collect();
            assert!(us.iter().all(|u| *u == 0.3125 || *u == 0.375), "{us:?}");
            assert!(quad.uvs.iter().all(|uv| uv[1] == 0.5 || uv[1] == 0.75));
        }
        // The texel at (1, 2) of four spans x 4 to 8 and y 4 to 8 of sixteen, y from
        // the top; its sides face up, down, east and west, each a sixteenth deep.
        let sides: Vec<u8> = mesh.quads[2..].iter().map(|q| q.direction).collect();
        assert_eq!(sides, [1, 0, 4, 5]);
        for side in &mesh.quads[2..] {
            for p in side.positions {
                assert!(p[0] == 0.25 || p[0] == 0.5, "{p:?}");
                assert!(p[1] == 0.25 || p[1] == 0.5, "{p:?}");
                assert!(p[2] == 7.5 / 16.0 || p[2] == 8.5 / 16.0);
            }
            // They read inside their texel.
            for uv in side.uvs {
                assert!(uv[0] > 0.3125 && uv[0] < 0.375, "{uv:?}");
                assert!(uv[1] > 0.5 && uv[1] < 0.75, "{uv:?}");
            }
        }
        let top = &mesh.quads[2];
        assert!(top.positions.iter().all(|p| p[1] == 0.5));
        let (west, east) = (&mesh.quads[4], &mesh.quads[5]);
        assert!(west.positions.iter().all(|p| p[0] == 0.25));
        assert!(east.positions.iter().all(|p| p[0] == 0.5));
    }

    #[test]
    fn a_model_is_placed_as_the_first_of_its_parents_says() {
        let models = bake(&[
            (
                "a:dot",
                r#"{"model": {"type": "model", "model": "item/dot"}}"#,
            ),
            (
                "a:two",
                r#"{"model": {"type": "model", "model": "item/two"}}"#,
            ),
        ]);
        let dot = models
            .mesh(model(&models, "a:dot", &held(NONE))[0])
            .unwrap();
        // The right hand's place, and the left as the right where only that is named.
        let right = dot.hands[0].unwrap();
        assert_eq!(right.translation, [0.0, 0.1875, 0.0625]);
        assert_eq!((right.rotation, right.scale), ([0.0; 3], [0.55; 3]));
        assert_eq!(dot.hands[1], dot.hands[0]);
        // Never farther than five blocks, nor larger than four times.
        let head = dot.head.unwrap();
        assert_eq!(head.translation, [0.0, 5.0, -5.0]);
        assert_eq!(head.scale, [4.0, -4.0, 1.0]);
        // A child's own places come first, the others are its parents'.
        let two = models
            .mesh(model(&models, "a:two", &held(NONE))[0])
            .unwrap();
        assert_eq!(two.hands[0].unwrap().rotation, [0.0, -90.0, 55.0]);
        assert_eq!(two.hands[0].unwrap().scale, [1.0; 3]);
        assert_eq!(two.hands[1].unwrap().rotation, [0.0, 90.0, -55.0]);
        assert_eq!(two.head, dot.head);
        // Two pictures: each a run of its own tint, the one seen through after the other.
        let runs: Vec<(bool, i32, u32)> = two
            .runs
            .iter()
            .map(|r| (r.translucent, r.tint_index, r.count))
            .collect();
        // The bar: front, back, four sides above, four below and one at each end. The
        // haze: front, back and four sides along each of its edges.
        assert_eq!(runs, [(false, 0, 12), (true, 1, 18)]);
    }

    #[test]
    fn a_model_of_elements_is_of_the_atlas_of_its_pictures() {
        let models = bake(&[(
            "a:cube",
            r#"{"model": {"type": "model", "model": "block/cube", "tints": [
                {"type": "grass", "temperature": 0.5, "downfall": 1.0},
                {"type": "dye", "default": -6265536},
                {"type": "potion", "default": [1.0, 0.5, 0.0]},
                {"type": "constant", "value": 255},
                {"type": "firework", "default": 7}]}}"#,
        )]);
        let mut out = Vec::new();
        models.resolve("a:cube", &held(NONE), &mut out);
        let Drawn::Model { mesh, tints, .. } = out[0] else {
            panic!("{out:?}")
        };
        assert_eq!(
            tints,
            [
                Tint::Constant(NO_GRASS),
                Tint::Dye(0xA0_6540),
                Tint::Potion(0xFF_7F00),
                Tint::Constant(0xFF),
                Tint::Firework(7)
            ]
        );
        let mesh = models.mesh(mesh).unwrap();
        assert_eq!(mesh.quads.len(), 2);
        let runs: Vec<(bool, i32)> = mesh
            .runs
            .iter()
            .map(|r| (r.block_atlas, r.tint_index))
            .collect();
        assert_eq!(runs, [(true, -1), (true, 0)]);
        // The block atlas's second half.
        assert!(
            mesh.quads
                .iter()
                .all(|q| q.uvs.iter().all(|uv| uv[0] >= 0.5))
        );
        assert_eq!(mesh.hands[0].unwrap().scale, [0.375; 3]);
        assert_eq!(mesh.head, None);
    }

    #[test]
    fn grass_is_read_from_its_map() {
        let mut map = Image::new(256, 256);
        // A temperature of a half and a downfall of one: the middle of the middle row.
        map.set(127, 127, 0xFF12_3456);
        assert_eq!(grass(Some(&map), 0.5, 1.0), 0x12_3456);
        assert_eq!(grass(Some(&map), 1.0, 1.0), 0);
        assert_eq!(grass(None, 0.5, 1.0), NO_GRASS);
    }

    #[test]
    fn a_definition_chooses_by_the_stack_and_its_holder() {
        let leaf = |model: &str| format!(r#"{{"type": "model", "model": "{model}"}}"#);
        let (dot, two, cube) = (leaf("item/dot"), leaf("item/two"), leaf("block/cube"));
        let models = bake(&[
            ("a:dot", &format!(r#"{{"model": {dot}}}"#)),
            ("a:two", &format!(r#"{{"model": {two}}}"#)),
            ("a:cube", &format!(r#"{{"model": {cube}}}"#)),
            (
                "a:using",
                &format!(
                    r#"{{"model": {{"type": "condition", "property": "using_item", "on_true": {two}, "on_false": {dot}}}}}"#
                ),
            ),
            (
                "a:broken",
                &format!(
                    r#"{{"model": {{"type": "condition", "property": "minecraft:broken", "on_true": {two}, "on_false": {dot}}}}}"#
                ),
            ),
            (
                "a:has",
                &format!(
                    r#"{{"model": {{"type": "condition", "property": "has_component", "component": "dyed_color", "on_true": {two}, "on_false": {dot}}}}}"#
                ),
            ),
            (
                "a:where",
                &format!(
                    r#"{{"model": {{"type": "select", "property": "display_context", "cases": [
                    {{"when": ["gui", "ground"], "model": {two}}}, {{"when": "head", "model": {cube}}}], "fallback": {dot}}}}}"#
                ),
            ),
            (
                "a:charge",
                &format!(
                    r#"{{"model": {{"type": "select", "property": "charge_type", "cases": [
                    {{"when": "rocket", "model": {two}}}]}}}}"#
                ),
            ),
            (
                "a:pull",
                &format!(
                    r#"{{"model": {{"type": "range_dispatch", "property": "use_duration", "scale": 0.05, "entries": [
                    {{"threshold": 0.9, "model": {cube}}}, {{"threshold": 0.65, "model": {two}}}], "fallback": {dot}}}}}"#
                ),
            ),
            (
                "a:both",
                &format!(
                    r#"{{"model": {{"type": "composite", "models": [{dot}, {{"type": "empty"}}, {cube}]}}}}"#
                ),
            ),
            (
                "a:pile",
                &format!(
                    r#"{{"model": {{"type": "range_dispatch", "property": "count", "normalize": false, "entries": [
                    {{"threshold": 2, "model": {two}}}], "fallback": {dot}}}}}"#
                ),
            ),
        ]);
        let none = held(NONE);
        let of = |id: &str| model(&models, id, &none)[0];
        let (dot, two, cube) = (of("a:dot"), of("a:two"), of("a:cube"));
        let using = |ticks| Held {
            using: true,
            use_ticks: ticks,
            ..held(NONE)
        };
        assert_eq!(model(&models, "a:using", &none), [dot]);
        assert_eq!(model(&models, "a:using", &using(0)), [two]);
        // Broken: one use left of what takes damage.
        let damaged = |d| Held {
            damage: Some((d, 10)),
            ..held(NONE)
        };
        assert_eq!(model(&models, "a:broken", &none), [dot]);
        assert_eq!(model(&models, "a:broken", &damaged(8)), [dot]);
        assert_eq!(model(&models, "a:broken", &damaged(9)), [two]);
        let dyed = |name: &str, _: bool| name == "minecraft:dyed_color";
        assert_eq!(model(&models, "a:has", &none), [dot]);
        assert_eq!(model(&models, "a:has", &held(&dyed)), [two]);
        // A case by one name or by several, else what is left.
        let at = |context| Held {
            context,
            ..held(NONE)
        };
        assert_eq!(model(&models, "a:where", &at("ground")), [two]);
        assert_eq!(model(&models, "a:where", &at("head")), [cube]);
        assert_eq!(model(&models, "a:where", &none), [dot]);
        // Without a case and without anything left: nothing.
        assert_eq!(model(&models, "a:charge", &none), [0u32; 0]);
        let loaded = Held {
            charge: "rocket",
            ..held(NONE)
        };
        assert_eq!(model(&models, "a:charge", &loaded), [two]);
        // The last threshold that is not over the value, whatever order they are in.
        assert_eq!(model(&models, "a:pull", &none), [dot]);
        assert_eq!(model(&models, "a:pull", &using(12)), [dot]);
        assert_eq!(model(&models, "a:pull", &using(13)), [two]);
        assert_eq!(model(&models, "a:pull", &using(17)), [two]);
        assert_eq!(model(&models, "a:pull", &using(18)), [cube]);
        // A value that is just a threshold has reached it.
        let pile = |count| Held {
            count: (count, 64),
            ..held(NONE)
        };
        assert_eq!(model(&models, "a:pile", &pile(1)), [dot]);
        assert_eq!(model(&models, "a:pile", &pile(2)), [two]);
        assert_eq!(model(&models, "a:both", &none), [dot, cube]);
        // What is not a definition, or has none, draws nothing.
        assert_eq!(model(&models, "a:none", &none), [0u32; 0]);
    }

    #[test]
    fn special_models_are_read_as_the_game_reads_them() {
        let special = |model: &str| {
            let definition = format!(
                r#"{{"model": {{"type": "special", "base": "item/dot", "model": {model}}}}}"#
            );
            let models = bake(&[("a:it", &definition)]);
            let mut out = Vec::new();
            models.resolve("a:it", &held(NONE), &mut out);
            let Some(Drawn::Special { special, .. }) = out.first().copied() else {
                panic!("{out:?}")
            };
            let named = move |name: Name| models.name(name).to_owned();
            (special, named)
        };
        let (chest, name) =
            special(r#"{"type": "minecraft:chest", "texture": "minecraft:normal"}"#);
        let Special::Chest {
            texture,
            half: ChestHalf::Single,
            openness: 0.0,
        } = chest
        else {
            panic!("{chest:?}")
        };
        assert_eq!(name(texture), "chest/normal");
        let (chest, name) = special(
            r#"{"type": "chest", "texture": "other:gold", "chest_type": "left", "openness": 0.5}"#,
        );
        let Special::Chest {
            texture,
            half: ChestHalf::Left,
            openness: 0.5,
        } = chest
        else {
            panic!("{chest:?}")
        };
        assert_eq!(name(texture), "other:chest/gold");
        let (shulker, name) =
            special(r#"{"type": "shulker_box", "texture": "shulker_red", "openness": 1}"#);
        let Special::ShulkerBox {
            texture,
            openness: 1.0,
        } = shulker
        else {
            panic!("{shulker:?}")
        };
        assert_eq!(name(texture), "shulker/shulker_red");
        assert_eq!(
            special(r#"{"type": "banner", "color": "red"}"#).0,
            Special::Banner {
                colour: 14,
                wall: false
            }
        );
        assert_eq!(
            special(r#"{"type": "banner", "color": "black", "attachment": "wall"}"#).0,
            Special::Banner {
                colour: 15,
                wall: true
            }
        );
        let (head, name) = special(
            r#"{"type": "head", "kind": "dragon", "texture": "dragon/odd", "animation": 2.5}"#,
        );
        let Special::Head {
            kind: HeadKind::Dragon,
            texture: Some(texture),
            animation: 2.5,
        } = head
        else {
            panic!("{head:?}")
        };
        assert_eq!(name(texture), "dragon/odd");
        assert_eq!(
            special(r#"{"type": "head", "kind": "wither_skeleton"}"#).0,
            Special::Head {
                kind: HeadKind::WitherSkeleton,
                texture: None,
                animation: 0.0
            }
        );
        assert_eq!(special(r#"{"type": "player_head"}"#).0, Special::PlayerHead);
        assert_eq!(special(r#"{"type": "conduit"}"#).0, Special::Conduit);
        assert_eq!(
            special(r#"{"type": "decorated_pot"}"#).0,
            Special::DecoratedPot
        );
        assert_eq!(special(r#"{"type": "bell"}"#).0, Special::Bell);
        assert_eq!(
            special(r#"{"type": "book", "open_angle": 45.0, "page1": 0.25, "page2": 0.75}"#).0,
            Special::Book {
                open_angle: 45.0,
                page1: 0.25,
                page2: 0.75
            }
        );
        assert_eq!(
            special(r#"{"type": "end_cube", "effect": "portal"}"#).0,
            Special::EndCube {
                effect: EndCubeEffect::Portal
            }
        );
        assert_eq!(
            special(r#"{"type": "end_cube", "effect": "gateway"}"#).0,
            Special::EndCube {
                effect: EndCubeEffect::Gateway
            }
        );
        for (pose_name, expected_pose) in [
            ("standing", CopperGolemPose::Standing),
            ("sitting", CopperGolemPose::Sitting),
            ("running", CopperGolemPose::Running),
            ("star", CopperGolemPose::Star),
        ] {
            let (statue, name) = special(&format!(
                r#"{{"type": "copper_golem_statue", "pose": "{pose_name}", "texture": "minecraft:textures/entity/copper_golem/copper_golem_oxidized.png"}}"#
            ));
            let Special::CopperGolemStatue { texture, pose } = statue else {
                panic!("{statue:?}");
            };
            assert_eq!(pose, expected_pose);
            assert_eq!(name(texture), "copper_golem/copper_golem_oxidized");
        }
        // Copper golem statue texture outside `textures/entity/` keeps its full id.
        let (statue, name) = special(
            r#"{"type": "copper_golem_statue", "pose": "star", "texture": "other:textures/statues/bronze.png"}"#,
        );
        let Special::CopperGolemStatue {
            texture,
            pose: CopperGolemPose::Star,
        } = statue
        else {
            panic!("{statue:?}");
        };
        assert_eq!(name(texture), "other:textures/statues/bronze.png");
        // What the game would not read.
        for other in [
            r#"{"type": "chest"}"#,
            r#"{"type": "chest", "texture": "normal", "chest_type": "middle"}"#,
            r#"{"type": "chest", "texture": "normal", "openness": "half"}"#,
            r#"{"type": "shulker_box"}"#,
            r#"{"type": "banner"}"#,
            r#"{"type": "banner", "color": "mauve"}"#,
            r#"{"type": "banner", "color": "red", "attachment": "ceiling"}"#,
            r#"{"type": "head", "kind": "goat"}"#,
            r#"{"type": "head", "kind": "zombie", "texture": 3}"#,
            r#"{"type": "copper_golem_statue", "pose": "dancing", "texture": "minecraft:textures/entity/copper_golem/copper_golem.png"}"#,
            r#"{"type": "copper_golem_statue", "pose": "star"}"#,
            r#"{"type": "book", "open_angle": 10.0, "page1": 0.0}"#,
            r#"{"type": "book", "open_angle": "open", "page1": 0.0, "page2": 0.0}"#,
            r#"{"type": "end_cube"}"#,
            r#"{"type": "end_cube", "effect": "void"}"#,
            r#"{"type": "unknown_special"}"#,
        ] {
            assert_eq!(special(other).0, Special::Other, "{other}");
        }
    }

    #[test]
    fn local_time_select_matches_christmas_and_general_patterns() {
        let chest_def = r#"{"model": {
            "type": "minecraft:select",
            "property": "minecraft:local_time",
            "pattern": "MM-dd",
            "cases": [{
                "when": ["12-24", "12-25", "12-26"],
                "model": {"type": "special", "base": "item/dot",
                    "model": {"type": "chest", "texture": "minecraft:christmas"}}
            }],
            "fallback": {"type": "special", "base": "item/dot",
                "model": {"type": "chest", "texture": "minecraft:normal"}}
        }}"#;
        let utc_def = r#"{"model": {
            "type": "minecraft:select",
            "property": "minecraft:local_time",
            "pattern": "MM-dd",
            "time_zone": "UTC",
            "cases": [{
                "when": ["12-24"],
                "model": {"type": "special", "base": "item/dot",
                    "model": {"type": "chest", "texture": "minecraft:christmas"}}
            }],
            "fallback": {"type": "special", "base": "item/dot",
                "model": {"type": "chest", "texture": "minecraft:normal"}}
        }}"#;
        let bad_pattern = r#"{"model": {
            "type": "minecraft:select",
            "property": "minecraft:local_time",
            "pattern": "MM-'unclosed",
            "cases": [{"when": "12-25", "model": {"type": "model", "model": "item/cube"}}],
            "fallback": {"type": "model", "model": "item/dot"}
        }}"#;
        let bad_tz = r#"{"model": {
            "type": "minecraft:select",
            "property": "minecraft:local_time",
            "pattern": "MM-dd",
            "time_zone": "Not/ATimezone",
            "cases": [{"when": "12-25", "model": {"type": "model", "model": "item/cube"}}],
            "fallback": {"type": "model", "model": "item/dot"}
        }}"#;
        let models = bake(&[
            ("a:chest", chest_def),
            ("a:utc_chest", utc_def),
            ("a:bad_pat", bad_pattern),
            ("a:bad_tz", bad_tz),
        ]);
        let resolve_tex = |id: &str, dt: Option<LocalTime>| {
            let h = Held {
                local_time: dt,
                ..held(NONE)
            };
            let mut out = Vec::new();
            models.resolve(id, &h, &mut out);
            match out[0] {
                Drawn::Special {
                    special: Special::Chest { texture, .. },
                    ..
                } => models.name(texture).to_owned(),
                other => panic!("{other:?}"),
            }
        };
        let mk = |year, month, day, weekday, hour, minute, second, utc_offset| LocalTime {
            year,
            month,
            day,
            weekday,
            hour,
            minute,
            second,
            utc_offset,
        };
        // No local time -> fallback.
        assert_eq!(resolve_tex("a:chest", None), "chest/normal");
        // Dec 23..27 -> Christmas strictly on 24, 25, 26.
        for (day, want) in [
            (23, "chest/normal"),
            (24, "chest/christmas"),
            (25, "chest/christmas"),
            (26, "chest/christmas"),
            (27, "chest/normal"),
        ] {
            let dt = mk(2026, 12, day, 4, 10, 0, 0, 0);
            assert_eq!(resolve_tex("a:chest", Some(dt)), want, "day {day}");
        }
        // Dec 23 22:00 at UTC-05:00 is Dec 24 03:00 in UTC -> matches UTC case!
        let eve_west = mk(2026, 12, 23, 3, 22, 0, 0, -5 * 3600);
        assert_eq!(resolve_tex("a:chest", Some(eve_west)), "chest/normal");
        assert_eq!(
            resolve_tex("a:utc_chest", Some(eve_west)),
            "chest/christmas"
        );
        // Invalid pattern or timezone falls back rather than matching.
        let xmas = Held {
            local_time: Some(mk(2026, 12, 25, 5, 12, 0, 0, 0)),
            ..held(NONE)
        };
        let dot = model(&models, "a:bad_pat", &xmas);
        assert_eq!(dot, model(&models, "a:bad_tz", &xmas));
        assert_eq!(models.mesh(dot[0]).unwrap().quads.len(), 6);
        // General ICU SimpleDateFormat tokens and timezone arithmetic.
        let dt = mk(2024, 3, 1, 5, 15, 7, 9, 2 * 3600);
        assert_eq!(
            format_local_time("yyyy-MM-dd HH:mm:ss 'at' hh:mm a", dt, None),
            "2024-03-01 15:07:09 at 03:07 PM"
        );
        // 2024 is a leap year: Mar 1 is day 61 of the year; Friday = 5 -> e=6.
        assert_eq!(
            format_local_time("yy/M/d D EEEE MMM QQQ G XXX ''", dt, None),
            "24/3/1 61 Friday Mar Q1 AD +02:00 '"
        );
        // Midnight 00:00 -> h=12 AM, K=0, k=24.
        let mid = mk(2026, 1, 1, 4, 0, 0, 0, 0);
        assert_eq!(
            format_local_time("H k h K a ZZZZZ", mid, None),
            "0 24 12 0 AM Z"
        );
        // POSIX Etc/GMT+5 is UTC-05:00: 2026-01-01 02:00 UTC -> 2025-12-31 21:00 (Wed).
        let jan1 = mk(2026, 1, 1, 4, 2, 0, 0, 0);
        assert_eq!(
            format_local_time(
                "yyyy-MM-dd HH:mm EEE OOOO",
                jan1,
                parse_time_zone("Etc/GMT+5")
            ),
            "2025-12-31 21:00 Wed GMT-05:00"
        );
        assert_eq!(parse_time_zone("Etc/GMT-2"), Some(7200));
        assert_eq!(parse_time_zone("UTC+05:30"), Some(5 * 3600 + 1800));
        assert_eq!(parse_time_zone("GMT-0400"), Some(-4 * 3600));
        assert_eq!(parse_time_zone("Mars/Olympus"), None);
    }

    #[test]
    fn custom_head_and_statue_textures_are_loaded_during_bake() {
        let dir = tempfile::tempdir().unwrap();
        let write = |rel: &str, bytes: &[u8]| {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        // Minimal valid 1x1 red PNG.
        let mut png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png, 1, 1);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[255, 0, 0, 255]).unwrap();
        }
        write("pack.mcmeta", br#"{"pack": {"description": "test"}}"#);
        write("assets/minecraft/models/item/base.json", br#"{}"#);
        write(
            "assets/minecraft/items/custom_head.json",
            br#"{"model": {"type": "special", "base": "item/base",
                "model": {"type": "head", "kind": "zombie", "texture": "mypack:boss/skull"}}}"#,
        );
        write(
            "assets/minecraft/items/custom_statue.json",
            br#"{"model": {"type": "special", "base": "item/base",
                "model": {"type": "copper_golem_statue", "pose": "star",
                          "texture": "mypack:textures/statues/bronze.png"}}}"#,
        );
        write("assets/mypack/textures/entity/boss/skull.png", &png);
        write("assets/mypack/textures/statues/bronze.png", &png);
        let pack = crate::Pack::open(dir.path()).unwrap();
        let res = Resources::new(vec![pack]);
        let mut models = ItemModels::bake(&res, &blocks(), &items(), None);
        let mut keys: Vec<String> = models
            .special_textures()
            .iter()
            .map(|(k, img)| {
                assert_eq!((img.width, img.height), (1, 1));
                assert_eq!(img.pixels, [0xFFFF_0000]);
                k.clone()
            })
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            ["mypack:boss/skull", "mypack:textures/statues/bronze.png"]
        );
        let taken = models.take_special_textures();
        assert_eq!(taken.len(), 2);
        assert!(models.special_textures().is_empty());
    }

    #[test]
    fn transformations_reach_the_leaves_one_after_the_other() {
        let models = bake(&[(
            "a:shield",
            r#"{"model": {"type": "condition", "property": "using_item",
                "transformation": {"translation": [1, 2, 3], "scale": [1, -1, -1]},
                "on_false": {"type": "special", "base": "item/dot", "model": {"type": "shield"},
                    "transformation": [1, 0, 0, 10,  0, 1, 0, 20,  0, 0, 1, 30,  0, 0, 0, 1]},
                "on_true": {"type": "special", "base": "item/dot", "model": {"type": "minecraft:trident"}}}}"#,
        )]);
        let mut out = Vec::new();
        models.resolve("a:shield", &held(NONE), &mut out);
        let Drawn::Special {
            special,
            transformation,
            ..
        } = out[0]
        else {
            panic!("{out:?}")
        };
        assert_eq!(special, Special::Shield);
        // Its own first, then its parent's: moved by (10, 20, 30), turned over, moved.
        assert_eq!(
            *transformation,
            [
                [1.0, 0.0, 0.0, 11.0],
                [0.0, -1.0, 0.0, -18.0],
                [0.0, 0.0, -1.0, -27.0]
            ]
        );
        let using = Held {
            using: true,
            ..held(NONE)
        };
        let mut out = Vec::new();
        models.resolve("a:shield", &using, &mut out);
        assert!(matches!(
            out[0],
            Drawn::Special {
                special: Special::Trident,
                transformation: [[1.0, 0.0, 0.0, 1.0], ..],
                ..
            }
        ));
        // A quarter turn about y by its axis and angle, and by its quaternion.
        let half = std::f32::consts::FRAC_PI_2;
        let by_axis = rotation(Some(&serde_json::json!({"axis": [0, 2, 0], "angle": half})));
        let s = (half / 2.0).sin();
        let by_quaternion = rotation(Some(&serde_json::json!([0.0, s, 0.0, s])));
        for r in [by_axis, by_quaternion] {
            assert!(
                (r[0][2] - 1.0).abs() < 1e-6 && (r[2][0] + 1.0).abs() < 1e-6,
                "{r:?}"
            );
            assert!(r[0][0].abs() < 1e-6 && (r[1][1] - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn what_is_missing_or_broken_draws_nothing_and_is_said() {
        let models = bake(&[
            (
                "a:gone",
                r#"{"model": {"type": "model", "model": "item/gone"}}"#,
            ),
            (
                "a:loop",
                r#"{"model": {"type": "model", "model": "item/loop"}}"#,
            ),
            (
                "a:odd",
                r#"{"model": {"type": "something_new", "model": "item/dot"}}"#,
            ),
            ("a:broken", "{"),
        ]);
        let none = held(NONE);
        for id in ["a:gone", "a:loop"] {
            let mesh = models.mesh(model(&models, id, &none)[0]).unwrap();
            assert!(mesh.quads.is_empty(), "{id}");
        }
        assert_eq!(model(&models, "a:odd", &none), [0u32; 0]);
        assert_eq!(model(&models, "a:broken", &none), [0u32; 0]);
        assert_eq!(models.len(), 3);
        let said = models.warnings.join("\n");
        for part in [
            "item/gone is missing",
            "form a loop",
            "a:broken: not a definition",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
    }
}
