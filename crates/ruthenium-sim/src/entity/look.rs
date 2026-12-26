//! What drawing needs of the entities that are neither avatars nor mobs: dropped and
//! thrown items, firework rockets, arrows, tridents, experience orbs, primed TNT,
//! falling blocks, end crystals and wind charges (the renderers `EntityRenderers`
//! gives their types). Each keeps what the server's entity data says of its kind and
//! what its own tick counts on the client.
//!
//! None of it feeds back into the player's physics or into what the client sends.

use ruthenium_data::v26_3::registries::{Block, Item};
use ruthenium_javamath::mth;
use ruthenium_prepare::exporters::EntityTypeData;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::play::{AddEntity, DataValue};

use std::sync::Arc;

use super::vehicle_look::{BoatLook, CartKind, MinecartLook, Wood};
use crate::avatar::ElytraAnim;
use crate::item::{Items, Stack};

/// `Entity.DATA_SHARED_FLAGS_ID`'s bits that drawing reads.
pub mod shared {
    pub const ON_FIRE: u8 = 1;
    pub const INVISIBLE: u8 = 1 << 5;
    pub const GLOWING: u8 = 1 << 6;
}

/// How an arrow's picture is chosen (`TippableArrowRenderer`, `SpectralArrowRenderer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tip {
    Plain,
    /// One with an effect's colour (`Arrow.getColor() > 0`).
    Tipped,
    Spectral,
}

/// How a type is drawn, and which fields of its entity data say how.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Item {
        stack: Option<u8>,
    },
    /// `ThrownItemRenderer`: the stack, or the item its class throws.
    Thrown {
        stack: Option<u8>,
        default: &'static str,
        scale: f32,
        bright: bool,
    },
    Firework {
        stack: Option<u8>,
        angled: Option<u8>,
        attached: Option<u8>,
    },
    Arrow {
        colour: Option<u8>,
        spectral: bool,
    },
    Trident {
        foil: Option<u8>,
    },
    Orb {
        value: Option<u8>,
    },
    Tnt {
        fuse: Option<u8>,
        state: Option<u8>,
    },
    FallingBlock {
        start: Option<u8>,
    },
    EndCrystal {
        beam: Option<u8>,
        bottom: Option<u8>,
    },
    WindCharge,
    /// `LlamaSpitRenderer` and `ShulkerBulletRenderer`: turned as the entity is.
    LlamaSpit,
    ShulkerBullet,
    /// `LeashKnotRenderer`.
    LeashKnot,
    /// `ArmorStandRenderer`: its flags, and how its six parts are turned ([`Stand::poses`]).
    ArmorStand {
        flags: Option<u8>,
        poses: [Option<u8>; 6],
    },
    /// `FishingHookRenderer`: hooked entity id + 1, biting flag.
    FishingHook {
        hooked: Option<u8>,
        biting: Option<u8>,
    },
    /// `ItemFrameRenderer`: direction, framed item, 8-step rotation, glow flag.
    ItemFrame {
        direction: Option<u8>,
        item: Option<u8>,
        rotation: Option<u8>,
        glow: bool,
    },
    /// `PaintingRenderer`: horizontal direction and painting variant.
    Painting {
        direction: Option<u8>,
        variant: Option<u8>,
    },
    /// `DisplayRenderer`: shared display fields plus block/item/text sub-kind fields.
    Display {
        fields: DisplayFields,
        sub: DisplaySubKind,
    },
    /// `BoatRenderer` and `RaftRenderer`: the wood, whether it carries a chest, the hurt
    /// fields, `DATA_ID_PADDLE_LEFT` and `_RIGHT`, and `DATA_ID_BUBBLE_TIME`.
    Boat {
        wood: Wood,
        chest: bool,
        hurt: HurtFields,
        paddles: [Option<u8>; 2],
        bubble: Option<u8>,
    },
    /// `MinecartRenderer` and `TntMinecartRenderer`: which one, the hurt fields,
    /// `DATA_ID_CUSTOM_DISPLAY_BLOCK`, `DATA_ID_DISPLAY_OFFSET` and a furnace's
    /// `DATA_ID_FUEL`.
    Minecart {
        cart: CartKind,
        hurt: HurtFields,
        block: Option<u8>,
        offset: Option<u8>,
        fuel: Option<u8>,
    },
}

/// `VehicleEntity`'s `DATA_ID_HURT`, `DATA_ID_HURTDIR` and `DATA_ID_DAMAGE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HurtFields {
    pub time: Option<u8>,
    pub dir: Option<u8>,
    pub damage: Option<u8>,
}

impl HurtFields {
    fn of(d: &EntityTypeData) -> HurtFields {
        HurtFields {
            time: d.field("VehicleEntity.DATA_ID_HURT"),
            dir: d.field("VehicleEntity.DATA_ID_HURTDIR"),
            damage: d.field("VehicleEntity.DATA_ID_DAMAGE"),
        }
    }

    /// One field, if it is one of these.
    fn set(&self, hurt: &mut super::vehicle_look::Hurt, field: u8, value: &DataValue) {
        let is = |f: Option<u8>| f == Some(field);
        match value {
            DataValue::Int(v) if is(self.time) => hurt.time = *v,
            DataValue::Int(v) if is(self.dir) => hurt.dir = *v,
            DataValue::Float(v) if is(self.damage) => hurt.damage = *v,
            _ => {}
        }
    }
}

/// Synched-data field ids of `Display` (`Display.java:46-66`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DisplayFields {
    pub start_delta: Option<u8>,
    pub interp_duration: Option<u8>,
    pub pos_rot_duration: Option<u8>,
    pub translation: Option<u8>,
    pub scale: Option<u8>,
    pub left_rot: Option<u8>,
    pub right_rot: Option<u8>,
    pub billboard: Option<u8>,
    pub brightness: Option<u8>,
    pub view_range: Option<u8>,
    pub shadow_radius: Option<u8>,
    pub shadow_strength: Option<u8>,
    pub width: Option<u8>,
    pub height: Option<u8>,
    pub glow_color: Option<u8>,
}

/// Subclass synched-data field ids of `BlockDisplay`, `ItemDisplay`, `TextDisplay`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisplaySubKind {
    Block {
        state: Option<u8>,
    },
    Item {
        stack: Option<u8>,
        display: Option<u8>,
    },
    Text {
        text: Option<u8>,
        line_width: Option<u8>,
        background: Option<u8>,
        opacity: Option<u8>,
        flags: Option<u8>,
    },
}

/// Decomposed display transformation (`com.mojang.math.Transformation`):
/// `M = Translate(translation) * Rotate(left_rot) * Scale(scale) * Rotate(right_rot)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayTransform {
    pub translation: [f32; 3],
    pub left_rot: [f32; 4],
    pub scale: [f32; 3],
    pub right_rot: [f32; 4],
}

impl Default for DisplayTransform {
    fn default() -> DisplayTransform {
        DisplayTransform {
            translation: [0.0; 3],
            left_rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            right_rot: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

fn quat_slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let b = if dot < 0.0 {
        dot = -dot;
        [-b[0], -b[1], -b[2], -b[3]]
    } else {
        b
    };
    let (s0, s1) = if dot > 0.9995 {
        (1.0 - t, t)
    } else {
        let theta = dot.clamp(-1.0, 1.0).acos();
        let sin = theta.sin();
        (((1.0 - t) * theta).sin() / sin, (t * theta).sin() / sin)
    };
    let q = [
        a[0] * s0 + b[0] * s1,
        a[1] * s0 + b[1] * s1,
        a[2] * s0 + b[2] * s1,
        a[3] * s0 + b[3] * s1,
    ];
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if n > 1.0e-6 {
        q.map(|c| c / n)
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

fn quat_mat3([x, y, z, w]: [f32; 4]) -> [[f32; 3]; 3] {
    let n = (x * x + y * y + z * z + w * w).sqrt();
    let [x, y, z, w] = if n > 1.0e-6 {
        [x / n, y / n, z / n, w / n]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

impl DisplayTransform {
    /// `Transformation.slerp`: linear translation & scale, spherical quaternion lerp.
    pub fn slerp(&self, other: &DisplayTransform, t: f32) -> DisplayTransform {
        if t >= 1.0 || self == other {
            return *other;
        }
        if t <= 0.0 {
            return *self;
        }
        DisplayTransform {
            translation: std::array::from_fn(|i| {
                mth::lerp(t, self.translation[i], other.translation[i])
            }),
            left_rot: quat_slerp(self.left_rot, other.left_rot, t),
            scale: std::array::from_fn(|i| mth::lerp(t, self.scale[i], other.scale[i])),
            right_rot: quat_slerp(self.right_rot, other.right_rot, t),
        }
    }

    /// 3x4 affine matrix `Translate * LeftRot * Scale * RightRot`.
    pub fn matrix(&self) -> [[f32; 4]; 3] {
        const ID: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
        if self.left_rot == ID && self.right_rot == ID {
            return [
                [self.scale[0], 0.0, 0.0, self.translation[0]],
                [0.0, self.scale[1], 0.0, self.translation[1]],
                [0.0, 0.0, self.scale[2], self.translation[2]],
            ];
        }
        let l = quat_mat3(self.left_rot);
        let r = quat_mat3(self.right_rot);
        // `ls = l * diag(scale)`
        let ls: [[f32; 3]; 3] =
            std::array::from_fn(|row| std::array::from_fn(|col| l[row][col] * self.scale[col]));
        // `m = ls * r`, plus translation in column 3.
        std::array::from_fn(|row| {
            [
                ls[row][0] * r[0][0] + ls[row][1] * r[1][0] + ls[row][2] * r[2][0],
                ls[row][0] * r[0][1] + ls[row][1] * r[1][1] + ls[row][2] * r[2][1],
                ls[row][0] * r[0][2] + ls[row][1] * r[1][2] + ls[row][2] * r[2][2],
                self.translation[row],
            ]
        })
    }
}

/// Text display style flag bits (`Display.TextDisplay`, `Display.java:672-676`).
pub mod text_display {
    pub const SHADOW: u8 = 1;
    pub const SEE_THROUGH: u8 = 2;
    pub const DEFAULT_BACKGROUND: u8 = 4;
    pub const ALIGN_LEFT: u8 = 8;
    pub const ALIGN_RIGHT: u8 = 16;
    /// Default background colour (`0x40000000`).
    pub const DEFAULT_BG: i32 = 0x4000_0000;
}

/// Sub-state of a display entity (`BlockDisplay`, `ItemDisplay`, `TextDisplay`).
#[derive(Debug, Clone, PartialEq)]
pub enum DisplaySub {
    Block {
        state: u32,
    },
    Item {
        stack: Stack,
        /// `ItemDisplayContext` ordinal (0..=9).
        display: u8,
    },
    Text {
        text: Tag,
        line_width: i32,
        /// Current & previous ARGB background colours (for sRGB lerp interpolation).
        background: i32,
        prev_background: i32,
        /// Current & previous signed opacity bytes (`-1` = 255).
        opacity: i8,
        prev_opacity: i8,
        flags: u8,
    },
}

/// Client-side state of a display entity (`Display.java`).
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayState {
    /// Raw synched fields waiting for the next `tick()` commit.
    pub raw_start_delta: i32,
    pub raw_interp_duration: i32,
    pub raw_pos_rot_duration: i32,
    pub raw_xform: DisplayTransform,
    pub raw_shadow_radius: f32,
    pub raw_shadow_strength: f32,
    /// `0=FIXED, 1=VERTICAL, 2=HORIZONTAL, 3=CENTER`.
    pub billboard: u8,
    /// Packed `(block << 4) | (sky << 20)`, or `-1` for none.
    pub brightness: i32,
    pub view_range: f32,
    pub width: f32,
    pub height: f32,
    pub glow_color: i32,
    /// Interpolation state machine (`Display.java:98-182`).
    pub interp_start_tick: i64,
    pub interp_duration: i32,
    pub has_state: bool,
    pub dirty_start: bool,
    pub dirty_duration: bool,
    pub dirty_state: bool,
    pub prev_xform: DisplayTransform,
    pub cur_xform: DisplayTransform,
    pub prev_shadow_radius: f32,
    pub cur_shadow_radius: f32,
    pub prev_shadow_strength: f32,
    pub cur_shadow_strength: f32,
    /// Raw text background/opacity before `tick()` commits them into `sub`.
    pub raw_text_bg: i32,
    pub raw_text_opacity: i8,
    pub sub: DisplaySub,
}

/// `ARGB.srgbLerp` for `TextDisplay` background colour interpolation.
pub fn argb_lerp(t: f32, a: i32, b: i32) -> i32 {
    let ch = |shift: u32| -> u32 {
        let ca = ((a as u32) >> shift) & 0xFF;
        let cb = ((b as u32) >> shift) & 0xFF;
        let v = ca as i32 + (t * (cb as i32 - ca as i32) as f32).floor() as i32;
        (v.clamp(0, 255) as u32) << shift
    };
    (ch(24) | ch(16) | ch(8) | ch(0)) as i32
}

impl DisplayState {
    /// A display entity as it is before any of its data has come.
    pub fn new(sub: DisplaySub) -> DisplayState {
        DisplayState {
            raw_start_delta: 0,
            raw_interp_duration: 0,
            raw_pos_rot_duration: 0,
            raw_xform: DisplayTransform::default(),
            raw_shadow_radius: 0.0,
            raw_shadow_strength: 1.0,
            billboard: 0,
            brightness: -1,
            view_range: 1.0,
            width: 0.0,
            height: 0.0,
            glow_color: -1,
            interp_start_tick: i64::from(i32::MIN),
            interp_duration: 0,
            has_state: false,
            dirty_start: false,
            dirty_duration: false,
            dirty_state: true,
            prev_xform: DisplayTransform::default(),
            cur_xform: DisplayTransform::default(),
            prev_shadow_radius: 0.0,
            cur_shadow_radius: 0.0,
            prev_shadow_strength: 1.0,
            cur_shadow_strength: 1.0,
            raw_text_bg: text_display::DEFAULT_BG,
            raw_text_opacity: -1,
            sub,
        }
    }

    /// `Display.tick` interpolation commit (`Display.java:155-182`).
    pub fn tick(&mut self, tick_count: i32) {
        // How far the change before has got, by its own start and duration
        // (`lastProgress`, which is of the last frame drawn): what is shown now is where
        // the next one starts.
        let p = self.progress(tick_count, 0.0);
        if self.dirty_start {
            self.dirty_start = false;
            self.interp_start_tick = i64::from(tick_count) + i64::from(self.raw_start_delta);
        }
        if self.dirty_duration {
            self.dirty_duration = false;
            self.interp_duration = self.raw_interp_duration;
        }
        if self.dirty_state {
            self.dirty_state = false;
            let interpolate = self.interp_duration != 0;
            if interpolate && self.has_state {
                self.prev_xform = self.prev_xform.slerp(&self.cur_xform, p);
                self.prev_shadow_radius =
                    mth::lerp(p, self.prev_shadow_radius, self.cur_shadow_radius);
                self.prev_shadow_strength =
                    mth::lerp(p, self.prev_shadow_strength, self.cur_shadow_strength);
                if let DisplaySub::Text {
                    background,
                    prev_background,
                    opacity,
                    prev_opacity,
                    ..
                } = &mut self.sub
                {
                    *prev_background = argb_lerp(p, *prev_background, *background);
                    *background = self.raw_text_bg;
                    let cur_op = i32::from(*prev_opacity)
                        + (p * (i32::from(*opacity) - i32::from(*prev_opacity)) as f32).floor()
                            as i32;
                    *prev_opacity = cur_op as i8;
                    *opacity = self.raw_text_opacity;
                }
            } else {
                self.prev_xform = self.raw_xform;
                self.prev_shadow_radius = self.raw_shadow_radius;
                self.prev_shadow_strength = self.raw_shadow_strength;
                if let DisplaySub::Text {
                    background,
                    prev_background,
                    opacity,
                    prev_opacity,
                    ..
                } = &mut self.sub
                {
                    *prev_background = self.raw_text_bg;
                    *background = self.raw_text_bg;
                    *prev_opacity = self.raw_text_opacity;
                    *opacity = self.raw_text_opacity;
                }
            }
            self.cur_xform = self.raw_xform;
            self.cur_shadow_radius = self.raw_shadow_radius;
            self.cur_shadow_strength = self.raw_shadow_strength;
            self.has_state = true;
        }
    }

    /// `Display.calculateInterpolationProgress` (`Display.java:368-379`).
    pub fn progress(&self, tick_count: i32, partial: f32) -> f32 {
        if self.interp_duration <= 0 {
            1.0
        } else {
            let elapsed = (i64::from(tick_count) - self.interp_start_tick) as f32 + partial;
            (elapsed / self.interp_duration as f32).clamp(0.0, 1.0)
        }
    }
}

/// An armour stand as drawing needs it (`ArmorStandRenderState`).
#[derive(Debug, Clone, PartialEq)]
pub struct Stand {
    /// `CLIENT_FLAG_SMALL`, `SHOW_ARMS`, not `NO_BASEPLATE`, and `MARKER`.
    pub small: bool,
    pub arms: bool,
    pub plate: bool,
    pub marker: bool,
    /// How its head, body, left arm, right arm, left leg and right leg are turned, in
    /// degrees about x, y and z.
    pub poses: [[f32; 3]; 6],
    /// What its main hand and its other hand hold.
    pub held: [Stack; 2],
    /// What it wears on its head, chest, legs and feet.
    pub worn: [Stack; 4],
    /// The game time it was last struck at (`lastHit`): it wobbles for a moment after.
    pub last_hit: i64,
    /// Elytra wing animation angles (`ElytraAnimationState`).
    pub elytra: ElytraAnim,
}

/// The places of [`Stand::poses`].
pub mod stand {
    pub const HEAD: usize = 0;
    pub const BODY: usize = 1;
    pub const LEFT_ARM: usize = 2;
    pub const RIGHT_ARM: usize = 3;
    pub const LEFT_LEG: usize = 4;
    pub const RIGHT_LEG: usize = 5;
}

impl Default for Stand {
    /// `ArmorStand`'s own poses (`DEFAULT_HEAD_POSE` and the rest), with a base plate
    /// and nothing on it.
    fn default() -> Stand {
        Stand {
            small: false,
            arms: false,
            plate: true,
            marker: false,
            poses: [
                [0.0; 3],
                [0.0; 3],
                [-10.0, 0.0, -10.0],
                [-15.0, 0.0, 10.0],
                [-1.0, 0.0, -1.0],
                [1.0, 0.0, 1.0],
            ],
            held: Default::default(),
            worn: Default::default(),
            last_hit: i64::MIN / 2,
            elytra: ElytraAnim::resting(),
        }
    }
}

impl Kind {
    /// A type's kind, as `EntityRenderers` gives it a renderer.
    pub(crate) fn of(d: &EntityTypeData) -> Option<Kind> {
        let thrown = |default, scale, bright| {
            let stack = d
                .field("ThrowableItemProjectile.DATA_ITEM_STACK")
                .or(d.field("EyeOfEnder.DATA_ITEM_STACK"))
                .or(d.field("Fireball.DATA_ITEM_STACK"));
            Some(Kind::Thrown {
                stack,
                default,
                scale,
                bright,
            })
        };
        match d.key.strip_prefix("minecraft:")? {
            "item" => Some(Kind::Item {
                stack: d.field("ItemEntity.DATA_ITEM"),
            }),
            "egg" => thrown("minecraft:egg", 1.0, false),
            "ender_pearl" => thrown("minecraft:ender_pearl", 1.0, false),
            "experience_bottle" => thrown("minecraft:experience_bottle", 1.0, false),
            "snowball" => thrown("minecraft:snowball", 1.0, false),
            "splash_potion" => thrown("minecraft:splash_potion", 1.0, false),
            "lingering_potion" => thrown("minecraft:lingering_potion", 1.0, false),
            "eye_of_ender" => thrown("minecraft:ender_eye", 1.0, true),
            "fireball" => thrown("minecraft:fire_charge", 3.0, true),
            "small_fireball" => thrown("minecraft:fire_charge", 0.75, true),
            "firework_rocket" => Some(Kind::Firework {
                stack: d.field("FireworkRocketEntity.DATA_ID_FIREWORKS_ITEM"),
                angled: d.field("FireworkRocketEntity.DATA_SHOT_AT_ANGLE"),
                attached: d.field("FireworkRocketEntity.DATA_ATTACHED_TO_TARGET"),
            }),
            "arrow" => Some(Kind::Arrow {
                colour: d.field("Arrow.ID_EFFECT_COLOR"),
                spectral: false,
            }),
            "spectral_arrow" => Some(Kind::Arrow {
                colour: None,
                spectral: true,
            }),
            "trident" => Some(Kind::Trident {
                foil: d.field("ThrownTrident.ID_FOIL"),
            }),
            "experience_orb" => Some(Kind::Orb {
                value: d.field("ExperienceOrb.DATA_VALUE"),
            }),
            "tnt" => Some(Kind::Tnt {
                fuse: d.field("PrimedTnt.DATA_FUSE_ID"),
                state: d.field("PrimedTnt.DATA_BLOCK_STATE_ID"),
            }),
            "falling_block" => Some(Kind::FallingBlock {
                start: d.field("FallingBlockEntity.DATA_START_POS"),
            }),
            "end_crystal" => Some(Kind::EndCrystal {
                beam: d.field("EndCrystal.DATA_BEAM_TARGET"),
                bottom: d.field("EndCrystal.DATA_SHOW_BOTTOM"),
            }),
            "wind_charge" | "breeze_wind_charge" => Some(Kind::WindCharge),
            "llama_spit" => Some(Kind::LlamaSpit),
            "shulker_bullet" => Some(Kind::ShulkerBullet),
            "leash_knot" => Some(Kind::LeashKnot),
            "armor_stand" => Some(Kind::ArmorStand {
                flags: d.field("ArmorStand.DATA_CLIENT_FLAGS"),
                poses: [
                    "ArmorStand.DATA_HEAD_POSE",
                    "ArmorStand.DATA_BODY_POSE",
                    "ArmorStand.DATA_LEFT_ARM_POSE",
                    "ArmorStand.DATA_RIGHT_ARM_POSE",
                    "ArmorStand.DATA_LEFT_LEG_POSE",
                    "ArmorStand.DATA_RIGHT_LEG_POSE",
                ]
                .map(|name| d.field(name)),
            }),
            "fishing_bobber" => Some(Kind::FishingHook {
                hooked: d.field("FishingHook.DATA_HOOKED_ENTITY"),
                biting: d.field("FishingHook.DATA_BITING"),
            }),
            "item_frame" | "glow_item_frame" => Some(Kind::ItemFrame {
                direction: d.field("HangingEntity.DATA_DIRECTION"),
                item: d.field("ItemFrame.DATA_ITEM"),
                rotation: d.field("ItemFrame.DATA_ROTATION"),
                glow: d.key == "minecraft:glow_item_frame",
            }),
            "painting" => Some(Kind::Painting {
                direction: d.field("HangingEntity.DATA_DIRECTION"),
                variant: d.field("Painting.DATA_PAINTING_VARIANT_ID"),
            }),
            "block_display" | "item_display" | "text_display" => {
                let fields = DisplayFields {
                    start_delta: d
                        .field("Display.DATA_TRANSFORMATION_INTERPOLATION_START_DELTA_TICKS_ID"),
                    interp_duration: d
                        .field("Display.DATA_TRANSFORMATION_INTERPOLATION_DURATION_ID"),
                    pos_rot_duration: d.field("Display.DATA_POS_ROT_INTERPOLATION_DURATION_ID"),
                    translation: d.field("Display.DATA_TRANSLATION_ID"),
                    scale: d.field("Display.DATA_SCALE_ID"),
                    left_rot: d.field("Display.DATA_LEFT_ROTATION_ID"),
                    right_rot: d.field("Display.DATA_RIGHT_ROTATION_ID"),
                    billboard: d.field("Display.DATA_BILLBOARD_RENDER_CONSTRAINTS_ID"),
                    brightness: d.field("Display.DATA_BRIGHTNESS_OVERRIDE_ID"),
                    view_range: d.field("Display.DATA_VIEW_RANGE_ID"),
                    shadow_radius: d.field("Display.DATA_SHADOW_RADIUS_ID"),
                    shadow_strength: d.field("Display.DATA_SHADOW_STRENGTH_ID"),
                    width: d.field("Display.DATA_WIDTH_ID"),
                    height: d.field("Display.DATA_HEIGHT_ID"),
                    glow_color: d.field("Display.DATA_GLOW_COLOR_OVERRIDE_ID"),
                };
                let sub = match d.key.as_str() {
                    "minecraft:block_display" => DisplaySubKind::Block {
                        state: d.field("BlockDisplay.DATA_BLOCK_STATE_ID"),
                    },
                    "minecraft:item_display" => DisplaySubKind::Item {
                        stack: d.field("ItemDisplay.DATA_ITEM_STACK_ID"),
                        display: d.field("ItemDisplay.DATA_ITEM_DISPLAY_ID"),
                    },
                    _ => DisplaySubKind::Text {
                        text: d.field("TextDisplay.DATA_TEXT_ID"),
                        line_width: d.field("TextDisplay.DATA_LINE_WIDTH_ID"),
                        background: d.field("TextDisplay.DATA_BACKGROUND_COLOR_ID"),
                        opacity: d.field("TextDisplay.DATA_TEXT_OPACITY_ID"),
                        flags: d.field("TextDisplay.DATA_STYLE_FLAGS_ID"),
                    },
                };
                Some(Kind::Display { fields, sub })
            }
            _ if d.is("AbstractBoat") => {
                let (wood, chest) = Wood::of(&d.key)?;
                Some(Kind::Boat {
                    wood,
                    chest,
                    hurt: HurtFields::of(d),
                    paddles: [
                        d.field("AbstractBoat.DATA_ID_PADDLE_LEFT"),
                        d.field("AbstractBoat.DATA_ID_PADDLE_RIGHT"),
                    ],
                    bubble: d.field("AbstractBoat.DATA_ID_BUBBLE_TIME"),
                })
            }
            _ if d.is("AbstractMinecart") => Some(Kind::Minecart {
                cart: CartKind::of(&d.key)?,
                hurt: HurtFields::of(d),
                block: d.field("AbstractMinecart.DATA_ID_CUSTOM_DISPLAY_BLOCK"),
                offset: d.field("AbstractMinecart.DATA_ID_DISPLAY_OFFSET"),
                fuel: d.field("MinecartFurnace.DATA_ID_FUEL"),
            }),
            _ => None,
        }
    }
}

/// What one such entity looks like now.
#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    /// A dropped item (`ItemEntity`): its stack, and where in its bobbing it began
    /// (`bobOffs`).
    Item {
        stack: Stack,
        bob: f32,
    },
    /// An item turned to the camera, this large, in full block light or the level's.
    Thrown {
        stack: Stack,
        scale: f32,
        bright: bool,
    },
    /// A firework rocket: its stack, whether it was shot from a crossbow, and whether
    /// it is the one that carries a gliding entity (which is not drawn).
    Firework {
        stack: Stack,
        angled: bool,
        attached: bool,
    },
    /// An arrow; the ticks it still shakes for after it struck (`shakeTime`).
    Arrow {
        tip: Tip,
        shake: i32,
    },
    Trident {
        foil: bool,
    },
    /// An experience orb: which of its eleven pictures (`ExperienceOrb.getIcon`).
    Orb {
        icon: u8,
    },
    /// Primed TNT: the ticks until it goes off, and the block it is drawn as.
    Tnt {
        fuse: i32,
        state: u32,
    },
    /// A falling block: its state, and where it began to fall.
    FallingBlock {
        state: u32,
        start: [i32; 3],
    },
    /// An end crystal: its own count of ticks (`EndCrystal.time`), whether its slab is
    /// shown, and the block its beam goes to.
    EndCrystal {
        time: i32,
        bottom: bool,
        beam: Option<[i32; 3]>,
    },
    WindCharge,
    /// Llama spit and a shulker bullet: drawn as the entity is turned (and, a bullet, by
    /// its age).
    LlamaSpit,
    ShulkerBullet,
    /// The knot of the leashes on a fence.
    LeashKnot,
    /// An armour stand. (Shared, not copied, each time a frame takes it.)
    ArmorStand(Arc<Stand>),
    /// A fishing bobber: its casting player's entity id, the entity it hooked, and
    /// whether a fish is biting.
    FishingHook {
        owner: i32,
        hooked: Option<i32>,
        biting: bool,
    },
    /// An item frame or glow item frame: its block position, facing direction (0..=5),
    /// framed stack, 8-step rotation, and glow flag.
    ItemFrame {
        block_pos: [i32; 3],
        direction: u8,
        item: Stack,
        rotation: u8,
        glow: bool,
    },
    /// A painting: its block position, horizontal direction (2..=5), dimensions in blocks
    /// (1..=16), and variant sprite asset id (`PaintingVariant.assetId`).
    Painting {
        block_pos: [i32; 3],
        direction: u8,
        width: i32,
        height: i32,
        asset_id: String,
    },
    /// A block, item, or text display entity.
    Display(Arc<DisplayState>),
    /// A boat, chest boat, raft or chest raft.
    Boat(BoatLook),
    /// A minecart of any kind. (Boxed: it carries the rails around it.)
    Minecart(Box<MinecartLook>),
}

/// `PrimedTnt.DEFAULT_FUSE_TIME`.
const DEFAULT_FUSE: i32 = 80;

/// `ExperienceOrb.getIcon`.
pub fn orb_icon(value: i32) -> u8 {
    const STEPS: [i32; 10] = [3, 7, 17, 37, 73, 149, 307, 617, 1237, 2477];
    STEPS.iter().filter(|s| value >= **s).count() as u8
}

/// A float as Java's `Random.nextFloat` makes them (24 bits), from bits that stand for
/// the entity's own random numbers: the client makes those up for each entity, so
/// nothing the server knows depends on them.
fn unit_float(bits: u128) -> f32 {
    (bits as u32 >> 8) as f32 / (1 << 24) as f32
}

impl Look {
    /// As the entity is when the add packet made it (its constructor and
    /// `recreateFromPacket`), before any of its data came.
    pub(crate) fn new(kind: &Kind, p: &AddEntity) -> Look {
        match *kind {
            Kind::Item { .. } => Look::Item {
                stack: Stack::empty(),
                bob: unit_float(p.uuid) * std::f32::consts::PI * 2.0,
            },
            Kind::Thrown { scale, bright, .. } => Look::Thrown {
                stack: Stack::empty(),
                scale,
                bright,
            },
            Kind::Firework { .. } => Look::Firework {
                stack: Stack::empty(),
                angled: false,
                attached: false,
            },
            Kind::Arrow { spectral, .. } => Look::Arrow {
                tip: if spectral { Tip::Spectral } else { Tip::Plain },
                shake: 0,
            },
            Kind::Trident { .. } => Look::Trident { foil: false },
            Kind::Orb { .. } => Look::Orb { icon: 0 },
            Kind::Tnt { .. } => Look::Tnt {
                fuse: DEFAULT_FUSE,
                state: Block::from_name("minecraft:tnt").map_or(0, |b| b.default_state().id()),
            },
            // `FallingBlockEntity.recreateFromPacket`.
            Kind::FallingBlock { .. } => Look::FallingBlock {
                state: u32::try_from(p.data).unwrap_or(0),
                start: p.position.map(|c| c.floor() as i32),
            },
            Kind::EndCrystal { .. } => Look::EndCrystal {
                time: ((p.uuid >> 32) as u32 % 100_000) as i32,
                bottom: true,
                beam: None,
            },
            Kind::WindCharge => Look::WindCharge,
            Kind::LlamaSpit => Look::LlamaSpit,
            Kind::ShulkerBullet => Look::ShulkerBullet,
            Kind::LeashKnot => Look::LeashKnot,
            Kind::ArmorStand { .. } => Look::ArmorStand(Arc::default()),
            Kind::FishingHook { .. } => Look::FishingHook {
                owner: p.data,
                hooked: None,
                biting: false,
            },
            Kind::ItemFrame { glow, .. } => Look::ItemFrame {
                block_pos: p.position.map(|c| c.floor() as i32),
                direction: u8::try_from(p.data).ok().filter(|d| *d < 6).unwrap_or(3),
                item: Stack::empty(),
                rotation: 0,
                glow,
            },
            Kind::Painting { .. } => Look::Painting {
                block_pos: p.position.map(|c| c.floor() as i32),
                direction: u8::try_from(p.data)
                    .ok()
                    .filter(|d| (2..6).contains(d))
                    .unwrap_or(3),
                width: 1,
                height: 1,
                asset_id: String::new(),
            },
            Kind::Display { sub, .. } => {
                let sub = match sub {
                    DisplaySubKind::Block { .. } => DisplaySub::Block { state: 0 },
                    DisplaySubKind::Item { .. } => DisplaySub::Item {
                        stack: Stack::empty(),
                        display: 0,
                    },
                    DisplaySubKind::Text { .. } => DisplaySub::Text {
                        text: Tag::String(String::new()),
                        line_width: 200,
                        background: text_display::DEFAULT_BG,
                        prev_background: text_display::DEFAULT_BG,
                        opacity: -1,
                        prev_opacity: -1,
                        flags: 0,
                    },
                };
                Look::Display(Arc::new(DisplayState::new(sub)))
            }
            Kind::Boat { wood, chest, .. } => Look::Boat(BoatLook::new(wood, chest)),
            Kind::Minecart { cart, .. } => Look::Minecart(Box::new(MinecartLook::new(cart))),
        }
    }

    /// The defaults an entity has before its synched data arrives: the stack a thrown
    /// item or rocket has (`getDefaultItem`), or a painting's default variant
    /// (`VariantUtils.getAny` = entry 0 of `minecraft:painting_variant`).
    pub(crate) fn set_default_stack(&mut self, kind: &Kind, items: &Items) {
        if let Look::Painting {
            width,
            height,
            asset_id,
            ..
        } = self
        {
            if let Some(info) = items
                .tooltip
                .registries
                .paintings
                .first()
                .and_then(Option::as_ref)
            {
                *width = info.width.clamp(1, 16);
                *height = info.height.clamp(1, 16);
                *asset_id = info.asset_id.clone();
            }
            return;
        }
        let name = match kind {
            Kind::Thrown { default, .. } => default,
            Kind::Firework { .. } => "minecraft:firework_rocket",
            _ => return,
        };
        if let (Look::Thrown { stack, .. } | Look::Firework { stack, .. }, Some(item)) =
            (self, Item::from_name(name))
        {
            *stack = items.new_stack(item.id() as i32, 1);
        }
    }

    /// One field of the entity's data, if it is one of its kind's.
    pub(crate) fn set_data(&mut self, kind: &Kind, field: u8, value: &DataValue, items: &Items) {
        let is = |f: &Option<u8>| *f == Some(field);
        match (self, kind, value) {
            (
                Look::Boat(b),
                Kind::Boat {
                    hurt,
                    paddles,
                    bubble,
                    ..
                },
                _,
            ) => match value {
                DataValue::Boolean(on) if is(&paddles[0]) => b.paddles[0] = *on,
                DataValue::Boolean(on) if is(&paddles[1]) => b.paddles[1] = *on,
                DataValue::Int(t) if is(bubble) => b.bubble_time = *t,
                _ => hurt.set(&mut b.hurt, field, value),
            },
            (
                Look::Minecart(m),
                Kind::Minecart {
                    hurt,
                    block,
                    offset,
                    fuel,
                    ..
                },
                _,
            ) => match value {
                // (`OPTIONAL_BLOCK_STATE` writes none as 0, air's id.)
                DataValue::BlockState(s) if is(block) => {
                    m.custom_block = u32::try_from(*s).ok().filter(|s| *s != 0);
                }
                DataValue::Int(o) if is(offset) => m.offset = *o,
                DataValue::Boolean(f) if is(fuel) => m.fuel = *f,
                _ => hurt.set(&mut m.hurt, field, value),
            },
            (Look::Item { stack, .. }, Kind::Item { stack: f }, DataValue::Item(s))
            | (Look::Thrown { stack, .. }, Kind::Thrown { stack: f, .. }, DataValue::Item(s))
            | (Look::Firework { stack, .. }, Kind::Firework { stack: f, .. }, DataValue::Item(s))
                if is(f) =>
            {
                *stack = items.stack(s);
            }
            (
                Look::Firework { angled, .. },
                Kind::Firework { angled: f, .. },
                DataValue::Boolean(b),
            ) if is(f) => *angled = *b,
            (
                Look::Firework { attached, .. },
                Kind::Firework { attached: f, .. },
                DataValue::OptionalUnsignedInt(id),
            ) if is(f) => *attached = id.is_some(),
            (
                Look::Arrow { tip, .. },
                Kind::Arrow {
                    colour: f,
                    spectral: false,
                },
                DataValue::Int(c),
            ) if is(f) => *tip = if *c > 0 { Tip::Tipped } else { Tip::Plain },
            (Look::Trident { foil }, Kind::Trident { foil: f }, DataValue::Boolean(b)) if is(f) => {
                *foil = *b;
            }
            (Look::Orb { icon }, Kind::Orb { value: f }, DataValue::Int(v)) if is(f) => {
                *icon = orb_icon(*v);
            }
            (Look::Tnt { fuse, .. }, Kind::Tnt { fuse: f, .. }, DataValue::Int(v)) if is(f) => {
                *fuse = *v;
            }
            (Look::Tnt { state, .. }, Kind::Tnt { state: f, .. }, DataValue::BlockState(s))
                if is(f) =>
            {
                *state = u32::try_from(*s).unwrap_or(0);
            }
            (
                Look::FallingBlock { start, .. },
                Kind::FallingBlock { start: f },
                DataValue::BlockPos(p),
            ) if is(f) => *start = *p,
            (
                Look::EndCrystal { beam, .. },
                Kind::EndCrystal { beam: f, .. },
                DataValue::OptionalBlockPos(p),
            ) if is(f) => *beam = *p,
            (
                Look::EndCrystal { bottom, .. },
                Kind::EndCrystal { bottom: f, .. },
                DataValue::Boolean(b),
            ) if is(f) => *bottom = *b,
            (Look::ArmorStand(stand), Kind::ArmorStand { flags, .. }, DataValue::Byte(b))
                if is(flags) =>
            {
                let s = Arc::make_mut(stand);
                s.small = b & 1 != 0;
                s.arms = b & 4 != 0;
                s.plate = b & 8 == 0;
                s.marker = b & 16 != 0;
            }
            (Look::ArmorStand(stand), Kind::ArmorStand { poses, .. }, DataValue::Rotations(r)) => {
                if let Some(part) = poses.iter().position(is) {
                    Arc::make_mut(stand).poses[part] = *r;
                }
            }
            (
                Look::FishingHook { hooked, .. },
                Kind::FishingHook { hooked: f, .. },
                DataValue::Int(v),
            ) if is(f) => {
                *hooked = (*v > 0).then_some(*v - 1);
            }
            (
                Look::FishingHook { biting, .. },
                Kind::FishingHook { biting: f, .. },
                DataValue::Boolean(b),
            ) if is(f) => {
                *biting = *b;
            }
            (
                Look::ItemFrame { direction, .. },
                Kind::ItemFrame { direction: f, .. },
                DataValue::Id(d),
            ) if is(f) => {
                if let Ok(d) = u8::try_from(*d)
                    && d < 6
                {
                    *direction = d;
                }
            }
            (Look::ItemFrame { item, .. }, Kind::ItemFrame { item: f, .. }, DataValue::Item(s))
                if is(f) =>
            {
                *item = items.stack(s);
            }
            (
                Look::ItemFrame { rotation, .. },
                Kind::ItemFrame { rotation: f, .. },
                DataValue::Int(r),
            ) if is(f) => {
                *rotation = r.rem_euclid(8) as u8;
            }
            (
                Look::Painting { direction, .. },
                Kind::Painting { direction: f, .. },
                DataValue::Id(d),
            ) if is(f) => {
                if let Ok(d) = u8::try_from(*d)
                    && (2..6).contains(&d)
                {
                    *direction = d;
                }
            }
            (
                Look::Painting {
                    width,
                    height,
                    asset_id,
                    ..
                },
                Kind::Painting { variant: f, .. },
                DataValue::Id(idx),
            ) if is(f) => {
                if let Ok(i) = usize::try_from(*idx)
                    && let Some(Some(info)) = items.tooltip.registries.paintings.get(i)
                {
                    *width = info.width.clamp(1, 16);
                    *height = info.height.clamp(1, 16);
                    *asset_id = info.asset_id.clone();
                }
            }
            (
                Look::Painting {
                    width,
                    height,
                    asset_id,
                    ..
                },
                Kind::Painting { variant: f, .. },
                DataValue::PaintingVariant {
                    width: w,
                    height: h,
                    asset_id: id,
                },
            ) if is(f) => {
                *width = (*w).clamp(1, 16);
                *height = (*h).clamp(1, 16);
                *asset_id = id.clone();
            }
            (Look::Display(state), Kind::Display { fields, sub }, value) => {
                let d = Arc::make_mut(state);
                match value {
                    DataValue::Int(v) if is(&fields.start_delta) => {
                        d.raw_start_delta = *v;
                        d.dirty_start = true;
                    }
                    DataValue::Int(v) if is(&fields.interp_duration) => {
                        d.raw_interp_duration = *v;
                        d.dirty_duration = true;
                    }
                    DataValue::Int(v) if is(&fields.pos_rot_duration) => {
                        d.raw_pos_rot_duration = *v;
                    }
                    DataValue::Vector3(v) if is(&fields.translation) => {
                        d.raw_xform.translation = *v;
                        d.dirty_state = true;
                    }
                    DataValue::Vector3(v) if is(&fields.scale) => {
                        d.raw_xform.scale = *v;
                        d.dirty_state = true;
                    }
                    DataValue::Quaternion(q) if is(&fields.left_rot) => {
                        d.raw_xform.left_rot = *q;
                        d.dirty_state = true;
                    }
                    DataValue::Quaternion(q) if is(&fields.right_rot) => {
                        d.raw_xform.right_rot = *q;
                        d.dirty_state = true;
                    }
                    DataValue::Byte(b) if is(&fields.billboard) => {
                        d.billboard = (*b as u8).min(3);
                        d.dirty_state = true;
                    }
                    DataValue::Int(v) if is(&fields.brightness) => {
                        d.brightness = *v;
                        d.dirty_state = true;
                    }
                    DataValue::Float(v) if is(&fields.view_range) => d.view_range = *v,
                    DataValue::Float(v) if is(&fields.shadow_radius) => {
                        d.raw_shadow_radius = *v;
                        d.dirty_state = true;
                    }
                    DataValue::Float(v) if is(&fields.shadow_strength) => {
                        d.raw_shadow_strength = *v;
                        d.dirty_state = true;
                    }
                    DataValue::Float(v) if is(&fields.width) => d.width = *v,
                    DataValue::Float(v) if is(&fields.height) => d.height = *v,
                    DataValue::Int(v) if is(&fields.glow_color) => d.glow_color = *v,
                    _ => match (&mut d.sub, sub, value) {
                        (
                            DisplaySub::Block { state },
                            DisplaySubKind::Block { state: f },
                            DataValue::BlockState(s),
                        ) if is(f) => {
                            *state = u32::try_from(*s).unwrap_or(0);
                            d.dirty_state = true;
                        }
                        (
                            DisplaySub::Item { stack, .. },
                            DisplaySubKind::Item { stack: f, .. },
                            DataValue::Item(s),
                        ) if is(f) => {
                            *stack = items.stack(s);
                            d.dirty_state = true;
                        }
                        (
                            DisplaySub::Item { display, .. },
                            DisplaySubKind::Item { display: f, .. },
                            DataValue::Byte(b),
                        ) if is(f) => {
                            *display = *b as u8;
                            d.dirty_state = true;
                        }
                        (
                            DisplaySub::Text { text, .. },
                            DisplaySubKind::Text { text: f, .. },
                            DataValue::Component(tag),
                        ) if is(f) => {
                            *text = tag.clone();
                            d.dirty_state = true;
                        }
                        (
                            DisplaySub::Text { line_width, .. },
                            DisplaySubKind::Text { line_width: f, .. },
                            DataValue::Int(w),
                        ) if is(f) => {
                            *line_width = *w;
                            d.dirty_state = true;
                        }
                        (
                            DisplaySub::Text { .. },
                            DisplaySubKind::Text { background: f, .. },
                            DataValue::Int(bg),
                        ) if is(f) => {
                            d.raw_text_bg = *bg;
                            d.dirty_state = true;
                        }
                        (
                            DisplaySub::Text { .. },
                            DisplaySubKind::Text { opacity: f, .. },
                            DataValue::Byte(op),
                        ) if is(f) => {
                            d.raw_text_opacity = *op;
                            d.dirty_state = true;
                        }
                        (
                            DisplaySub::Text { flags, .. },
                            DisplaySubKind::Text { flags: f, .. },
                            DataValue::Byte(fl),
                        ) if is(f) => {
                            *flags = *fl as u8;
                            d.dirty_state = true;
                        }
                        _ => {}
                    },
                }
            }
            _ => {}
        }
    }

    /// `handleSetEquipment` for one that shows what it holds and wears (an armour
    /// stand): slot 0 and 1 are its hands, 2 to 5 its feet, legs, chest and head.
    pub(crate) fn set_equipment(&mut self, slot: u8, stack: Stack) {
        if let Look::ArmorStand(stand) = self {
            let s = Arc::make_mut(stand);
            match slot {
                0 | 1 => s.held[usize::from(slot)] = stack,
                2..=5 => s.worn[usize::from(5 - slot)] = stack,
                _ => {}
            }
        }
    }

    /// `handleEntityEvent` for a minecart: a TNT minecart's fuse is lit (70).
    pub(crate) fn minecart_event(&mut self, event: u8) {
        if let Look::Minecart(m) = self {
            m.entity_event(event);
        }
    }

    /// `animateHurt` for a boat or minecart (`handleHurtAnimation`).
    pub(crate) fn vehicle_hurt(&mut self) {
        match self {
            Look::Boat(b) => b.animate_hurt(),
            Look::Minecart(m) => m.animate_hurt(),
            _ => {}
        }
    }

    /// `ArmorStand.handleEntityEvent` 32: it was struck now.
    pub(crate) fn struck(&mut self, game_time: i64) {
        if let Look::ArmorStand(stand) = self {
            Arc::make_mut(stand).last_hit = game_time;
        }
    }

    /// The kind's own count in its entity's tick (`EndCrystal.tick`, `PrimedTnt.tick`,
    /// `AbstractArrow.tick`, `Display.tick`).
    pub(crate) fn tick(&mut self, tick_count: i32) {
        match self {
            Look::EndCrystal { time, .. } => *time = time.wrapping_add(1),
            Look::Tnt { fuse, .. } => *fuse = fuse.wrapping_sub(1),
            Look::Arrow { shake, .. } if *shake > 0 => *shake -= 1,
            // (A boat's tick waits for its status: [`BoatLook::tick`].)
            Look::Minecart(m) => m.tick(),
            Look::ArmorStand(stand) => {
                if !stand.worn[1].is_empty() || stand.elytra.rot != stand.elytra.old {
                    Arc::make_mut(stand).elytra.tick(false, false, [0.0; 3]);
                }
            }
            Look::Display(state)
                if state.dirty_start || state.dirty_duration || state.dirty_state =>
            {
                Arc::make_mut(state).tick(tick_count);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orbs_grow_with_their_worth() {
        let icons = [
            0, 2, 3, 6, 7, 17, 36, 37, 73, 149, 307, 617, 1237, 2476, 2477, 9000,
        ]
        .map(orb_icon);
        assert_eq!(icons, [0, 0, 1, 1, 2, 3, 3, 4, 5, 6, 7, 8, 9, 9, 10, 10]);
    }

    #[test]
    fn made_up_floats_are_below_one() {
        assert_eq!(unit_float(0), 0.0);
        assert!(unit_float(u128::MAX) < 1.0);
    }

    fn data(key: &str, fields: &[(&str, u8)]) -> EntityTypeData {
        EntityTypeData {
            id: 0,
            key: key.into(),
            width: 0.5,
            height: 0.5,
            eye_height: 0.4,
            fixed: false,
            update_interval: 20,
            classes: Vec::new(),
            fields: fields
                .iter()
                .map(|(n, id)| ((*n).to_owned(), *id, 0))
                .collect(),
            baby: None,
            passenger_points: Vec::new(),
            vehicle_points: Vec::new(),
            attributes: Vec::new(),
        }
    }

    fn added(data: i32, position: [f64; 3]) -> AddEntity {
        AddEntity {
            entity_id: 7,
            uuid: 0x1234_5678_9abc_def0_1122_3344_5566_7788,
            entity_type: 0,
            position,
            movement: [0.0; 3],
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data,
        }
    }

    #[test]
    fn boats_and_minecarts_take_their_data() {
        let vehicle = |key: &str, class: &str, extra: &[(&str, u8)]| {
            let mut d = data(
                key,
                &[
                    ("VehicleEntity.DATA_ID_HURT", 8),
                    ("VehicleEntity.DATA_ID_HURTDIR", 9),
                    ("VehicleEntity.DATA_ID_DAMAGE", 10),
                ],
            );
            d.fields
                .extend(extra.iter().map(|(n, id)| ((*n).to_owned(), *id, 0)));
            d.classes = vec![class.to_owned(), "VehicleEntity".to_owned()];
            d
        };
        let boat = vehicle(
            "minecraft:cherry_chest_boat",
            "AbstractBoat",
            &[
                ("AbstractBoat.DATA_ID_PADDLE_LEFT", 11),
                ("AbstractBoat.DATA_ID_PADDLE_RIGHT", 12),
                ("AbstractBoat.DATA_ID_BUBBLE_TIME", 13),
            ],
        );
        let (_, look) = after(
            &boat,
            &added(0, [0.0; 3]),
            &[
                (8, DataValue::Int(7)),
                (9, DataValue::Int(-1)),
                (10, DataValue::Float(12.5)),
                (12, DataValue::Boolean(true)),
                (13, DataValue::Int(40)),
            ],
        );
        let Look::Boat(b) = look else {
            panic!("{look:?}")
        };
        assert_eq!((b.wood, b.chest), (Wood::Cherry, true));
        assert_eq!((b.hurt.time, b.hurt.dir, b.hurt.damage), (7, -1, 12.5));
        assert_eq!((b.paddles, b.bubble_time), ([false, true], 40));

        let furnace = vehicle(
            "minecraft:furnace_minecart",
            "AbstractMinecart",
            &[
                ("AbstractMinecart.DATA_ID_CUSTOM_DISPLAY_BLOCK", 11),
                ("AbstractMinecart.DATA_ID_DISPLAY_OFFSET", 12),
                ("MinecartFurnace.DATA_ID_FUEL", 13),
            ],
        );
        let stone = Block::Stone.default_state().id();
        let (new, look) = after(
            &furnace,
            &added(0, [0.0; 3]),
            &[
                (13, DataValue::Boolean(true)),
                (12, DataValue::Int(-3)),
                (11, DataValue::BlockState(stone as i32)),
                (8, DataValue::Int(10)),
            ],
        );
        let (Look::Minecart(new), Look::Minecart(m)) = (new, look) else {
            panic!()
        };
        assert_eq!(
            (new.kind, new.offset, new.custom_block),
            (CartKind::Furnace, 6, None)
        );
        assert_eq!((m.fuel, m.offset, m.custom_block), (true, -3, Some(stone)));
        assert_eq!(m.hurt.time, 10);
        // Told none (air), it shows its own block again.
        let mut m = *m;
        m.custom_block = Some(stone);
        let items = Items::new(&[], &std::collections::HashMap::new());
        let kind = Kind::of(&furnace).unwrap();
        let mut look = Look::Minecart(Box::new(m));
        look.set_data(&kind, 11, &DataValue::BlockState(0), &items);
        let Look::Minecart(m) = look else { panic!() };
        assert_eq!(m.custom_block, None);
        // Not every minecart-like type has a look: one the renderers don't know.
        assert!(Kind::of(&vehicle("minecraft:boat", "AbstractBoat", &[])).is_none());
    }

    /// A kind, a look new from its add packet, and that look after the data.
    fn after(d: &EntityTypeData, p: &AddEntity, values: &[(u8, DataValue)]) -> (Look, Look) {
        let items = Items::new(&[], &std::collections::HashMap::new());
        let kind = Kind::of(d).expect("the type has a look");
        let new = Look::new(&kind, p);
        let mut look = new.clone();
        for (field, v) in values {
            look.set_data(&kind, *field, v, &items);
        }
        (new, look)
    }

    #[test]
    fn each_type_has_the_look_its_renderer_draws() {
        let kind = |key: &str| Kind::of(&data(key, &[]));
        assert!(matches!(kind("minecraft:item"), Some(Kind::Item { .. })));
        for (key, item, large, lit) in [
            ("minecraft:snowball", "minecraft:snowball", 1.0, false),
            ("minecraft:ender_pearl", "minecraft:ender_pearl", 1.0, false),
            ("minecraft:eye_of_ender", "minecraft:ender_eye", 1.0, true),
            ("minecraft:fireball", "minecraft:fire_charge", 3.0, true),
            (
                "minecraft:small_fireball",
                "minecraft:fire_charge",
                0.75,
                true,
            ),
        ] {
            let Some(Kind::Thrown {
                default,
                scale,
                bright,
                ..
            }) = kind(key)
            else {
                panic!("{key}");
            };
            assert_eq!((default, scale, bright), (item, large, lit), "{key}");
        }
        assert!(matches!(
            kind("minecraft:spectral_arrow"),
            Some(Kind::Arrow { spectral: true, .. })
        ));
        assert_eq!(kind("minecraft:breeze_wind_charge"), Some(Kind::WindCharge));
        assert_eq!(kind("minecraft:llama_spit"), Some(Kind::LlamaSpit));
        assert_eq!(kind("minecraft:shulker_bullet"), Some(Kind::ShulkerBullet));
        // Mobs and avatars have none.
        assert_eq!(kind("minecraft:zombie"), None);
        assert_eq!(kind("minecraft:player"), None);
    }

    #[test]
    fn an_arrow_is_tipped_by_a_colour_above_none() {
        let d = data("minecraft:arrow", &[("Arrow.ID_EFFECT_COLOR", 11)]);
        let tip = |colour| match after(&d, &added(0, [0.0; 3]), &[(11, DataValue::Int(colour))]).1 {
            Look::Arrow { tip, .. } => tip,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            [tip(-1), tip(0), tip(1), tip(0xFF_0000)],
            [Tip::Plain, Tip::Plain, Tip::Tipped, Tip::Tipped]
        );
        // Another field of the same kind of value is not its colour.
        let (new, same) = after(&d, &added(0, [0.0; 3]), &[(12, DataValue::Int(5))]);
        assert_eq!(new, same);
        // A spectral arrow stays one.
        let d = data("minecraft:spectral_arrow", &[]);
        let (new, _) = after(&d, &added(0, [0.0; 3]), &[]);
        assert_eq!(
            new,
            Look::Arrow {
                tip: Tip::Spectral,
                shake: 0
            }
        );
    }

    #[test]
    fn the_data_of_each_kind_sets_its_look() {
        let p = added(0, [0.0; 3]);
        let d = data("minecraft:trident", &[("ThrownTrident.ID_FOIL", 12)]);
        assert_eq!(
            after(&d, &p, &[(12, DataValue::Boolean(true))]),
            (Look::Trident { foil: false }, Look::Trident { foil: true })
        );
        let d = data(
            "minecraft:experience_orb",
            &[("ExperienceOrb.DATA_VALUE", 8)],
        );
        assert_eq!(
            after(&d, &p, &[(8, DataValue::Int(40))]),
            (Look::Orb { icon: 0 }, Look::Orb { icon: 4 })
        );
        let d = data(
            "minecraft:end_crystal",
            &[
                ("EndCrystal.DATA_BEAM_TARGET", 8),
                ("EndCrystal.DATA_SHOW_BOTTOM", 9),
            ],
        );
        let (new, look) = after(
            &d,
            &p,
            &[
                (8, DataValue::OptionalBlockPos(Some([1, 2, 3]))),
                (9, DataValue::Boolean(false)),
            ],
        );
        let Look::EndCrystal { time, bottom, beam } = new else {
            panic!("{new:?}");
        };
        assert!((0..100_000).contains(&time) && bottom && beam.is_none());
        assert_eq!(
            look,
            Look::EndCrystal {
                time,
                bottom: false,
                beam: Some([1, 2, 3])
            }
        );
        let d = data(
            "minecraft:firework_rocket",
            &[
                ("FireworkRocketEntity.DATA_ATTACHED_TO_TARGET", 9),
                ("FireworkRocketEntity.DATA_SHOT_AT_ANGLE", 10),
            ],
        );
        let (_, look) = after(
            &d,
            &p,
            &[
                (9, DataValue::OptionalUnsignedInt(Some(4))),
                (10, DataValue::Boolean(true)),
            ],
        );
        assert!(matches!(
            look,
            Look::Firework {
                angled: true,
                attached: true,
                ..
            }
        ));
    }

    #[test]
    fn tnt_and_falling_blocks_start_as_their_packets_and_classes_say() {
        let d = data(
            "minecraft:tnt",
            &[
                ("PrimedTnt.DATA_FUSE_ID", 8),
                ("PrimedTnt.DATA_BLOCK_STATE_ID", 9),
            ],
        );
        let tnt = Block::from_name("minecraft:tnt")
            .unwrap()
            .default_state()
            .id();
        let (new, mut look) = after(
            &d,
            &added(0, [0.0; 3]),
            &[(8, DataValue::Int(30)), (9, DataValue::BlockState(1))],
        );
        assert_eq!(
            new,
            Look::Tnt {
                fuse: 80,
                state: tnt
            }
        );
        assert_eq!(look, Look::Tnt { fuse: 30, state: 1 });
        // Its own tick counts the fuse down.
        look.tick(1);
        assert_eq!(look, Look::Tnt { fuse: 29, state: 1 });
        // A falling block is the state its add packet names, and began where it was.
        let d = data(
            "minecraft:falling_block",
            &[("FallingBlockEntity.DATA_START_POS", 8)],
        );
        let (new, look) = after(
            &d,
            &added(77, [-0.5, 64.2, 3.9]),
            &[(8, DataValue::BlockPos([5, 6, 7]))],
        );
        assert_eq!(
            new,
            Look::FallingBlock {
                state: 77,
                start: [-1, 64, 3]
            }
        );
        assert_eq!(
            look,
            Look::FallingBlock {
                state: 77,
                start: [5, 6, 7]
            }
        );
    }

    #[test]
    fn an_armour_stand_is_as_its_flags_poses_and_slots_say() {
        let d = data(
            "minecraft:armor_stand",
            &[
                ("ArmorStand.DATA_CLIENT_FLAGS", 15),
                ("ArmorStand.DATA_HEAD_POSE", 16),
                ("ArmorStand.DATA_BODY_POSE", 17),
                ("ArmorStand.DATA_LEFT_ARM_POSE", 18),
                ("ArmorStand.DATA_RIGHT_ARM_POSE", 19),
                ("ArmorStand.DATA_LEFT_LEG_POSE", 20),
                ("ArmorStand.DATA_RIGHT_LEG_POSE", 21),
            ],
        );
        let (new, mut look) = after(
            &d,
            &added(0, [0.0; 3]),
            &[
                (15, DataValue::Byte(1 | 4 | 8)),
                (16, DataValue::Rotations([10.0, 20.0, 30.0])),
                (21, DataValue::Rotations([-5.0, 0.0, 5.0])),
                // (Not one of its fields.)
                (22, DataValue::Rotations([1.0, 1.0, 1.0])),
            ],
        );
        let Look::ArmorStand(rest) = &new else {
            panic!("{new:?}");
        };
        assert_eq!(**rest, Stand::default());
        assert!(rest.plate && !rest.small && !rest.arms && !rest.marker);
        assert_eq!(rest.poses[stand::RIGHT_ARM], [-15.0, 0.0, 10.0]);
        assert_eq!(rest.poses[stand::LEFT_LEG], [-1.0, 0.0, -1.0]);
        let one = |n: i32| Stack {
            identity: 1,
            item: n,
            count: 1,
            ..Stack::empty()
        };
        // The hands, then the feet, legs, chest and head.
        for slot in 0..6 {
            look.set_equipment(slot, one(i32::from(slot) + 1));
        }
        look.set_equipment(7, one(99));
        look.struck(1234);
        let Look::ArmorStand(s) = &look else {
            panic!("{look:?}");
        };
        assert!(s.small && s.arms && !s.plate && !s.marker);
        assert_eq!(s.poses[stand::HEAD], [10.0, 20.0, 30.0]);
        assert_eq!(s.poses[stand::RIGHT_LEG], [-5.0, 0.0, 5.0]);
        assert_eq!(s.poses[stand::BODY], [0.0; 3]);
        assert_eq!(s.held.each_ref().map(|s| s.item), [1, 2]);
        assert_eq!(s.worn.each_ref().map(|s| s.item), [6, 5, 4, 3]);
        assert_eq!(s.last_hit, 1234);
        // The one a frame took earlier is not changed under it.
        assert_eq!(**rest, Stand::default());
    }

    #[test]
    fn a_crystal_and_an_arrow_count_their_own_ticks() {
        let mut crystal = Look::EndCrystal {
            time: 5,
            bottom: true,
            beam: None,
        };
        crystal.tick(1);
        assert!(matches!(crystal, Look::EndCrystal { time: 6, .. }));
        let mut arrow = Look::Arrow {
            tip: Tip::Plain,
            shake: 1,
        };
        arrow.tick(1);
        arrow.tick(1);
        assert_eq!(
            arrow,
            Look::Arrow {
                tip: Tip::Plain,
                shake: 0
            }
        );
    }

    #[test]
    fn item_frame_and_fishing_hook_data_updates() {
        let p = added(3, [1.5, 64.5, 2.5]); // dir=3 (South) / owner=3
        let d = data(
            "minecraft:glow_item_frame",
            &[
                ("ItemFrame.DATA_ITEM", 8),
                ("ItemFrame.DATA_ROTATION", 9),
                ("HangingEntity.DATA_DIRECTION", 10),
            ],
        );
        let (new, look) = after(&d, &p, &[(9, DataValue::Int(11)), (10, DataValue::Id(4))]);
        assert!(matches!(
            new,
            Look::ItemFrame {
                glow: true,
                direction: 3,
                rotation: 0,
                ..
            }
        ));
        assert!(matches!(
            look,
            Look::ItemFrame {
                glow: true,
                direction: 4,
                rotation: 3, // 11 % 8 == 3
                ..
            }
        ));

        let d = data(
            "minecraft:fishing_bobber",
            &[
                ("FishingHook.DATA_HOOKED_ENTITY", 8),
                ("FishingHook.DATA_BITING", 9),
            ],
        );
        let (new, look) = after(
            &d,
            &p,
            &[(8, DataValue::Int(42)), (9, DataValue::Boolean(true))],
        );
        assert_eq!(
            new,
            Look::FishingHook {
                owner: 3,
                hooked: None,
                biting: false,
            }
        );
        assert_eq!(
            look,
            Look::FishingHook {
                owner: 3,
                hooked: Some(41), // entity id + 1 encoding
                biting: true,
            }
        );
    }

    #[test]
    fn display_state_interpolates_transform_and_colours() {
        let a = DisplayTransform {
            translation: [0.0, 0.0, 0.0],
            left_rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            right_rot: [0.0, 0.0, 0.0, 1.0],
        };
        let b = DisplayTransform {
            translation: [2.0, 4.0, -2.0],
            left_rot: [
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
            ],
            scale: [3.0, 1.0, 1.0],
            right_rot: [0.0, 0.0, 0.0, 1.0],
        };
        let mid = a.slerp(&b, 0.5);
        assert!((mid.translation[0] - 1.0).abs() < 1e-5);
        assert!((mid.translation[1] - 2.0).abs() < 1e-5);
        assert!((mid.scale[0] - 2.0).abs() < 1e-5);
        let m = mid.matrix();
        assert!((m[0][3] - 1.0).abs() < 1e-5);
        assert!((m[1][3] - 2.0).abs() < 1e-5);
        assert!((m[2][3] + 1.0).abs() < 1e-5);
        // Colour lerp halfway between transparent black and opaque white.
        assert_eq!(argb_lerp(0.5, 0x0000_0000, -1), 0x7F7F_7F7F);

        let mut st = DisplayState::new(DisplaySub::Block { state: 1 });
        st.tick(1); // initial commit
        st.raw_interp_duration = 4;
        st.raw_start_delta = 0;
        st.raw_xform = b;
        st.dirty_start = true;
        st.dirty_duration = true;
        st.dirty_state = true;
        st.tick(10);
        assert_eq!(st.interp_start_tick, 10);
        assert!((st.progress(12, 0.0) - 0.5).abs() < 1e-5);
        assert!((st.progress(14, 0.0) - 1.0).abs() < 1e-5);
    }

    /// A change that comes with its own start goes on from what is shown: the end of the
    /// change before it, or where that had got to.
    #[test]
    fn a_displays_next_change_starts_from_what_is_shown() {
        let sized = |scale: f32| DisplayTransform {
            scale: [scale; 3],
            ..DisplayTransform::default()
        };
        let change = |st: &mut DisplayState, scale: f32, shadow: f32, at: i32| {
            st.raw_interp_duration = 4;
            st.raw_xform = sized(scale);
            st.raw_shadow_radius = shadow;
            st.dirty_start = true;
            st.dirty_duration = true;
            st.dirty_state = true;
            st.tick(at);
        };
        let shown = |st: &DisplayState, at: i32| {
            let p = st.progress(at, 0.0);
            st.prev_xform.slerp(&st.cur_xform, p).scale[0]
        };
        let mut st = DisplayState::new(DisplaySub::Block { state: 1 });
        st.tick(1);
        // The first change starts from what a display is before any.
        change(&mut st, 2.0, 1.0, 10);
        assert_eq!(shown(&st, 10), 1.0);
        assert_eq!(shown(&st, 14), 2.0);
        // Back again, long after that one ended: from 2, not from 1.
        change(&mut st, 1.0, 0.0, 30);
        assert_eq!(shown(&st, 30), 2.0);
        assert_eq!(st.prev_shadow_radius, 1.0);
        assert_eq!(shown(&st, 32), 1.5);
        // And turned round half way there.
        change(&mut st, 2.0, 1.0, 32);
        assert_eq!(shown(&st, 32), 1.5);
        assert_eq!(st.prev_shadow_radius, 0.5);
        assert_eq!(shown(&st, 36), 2.0);
    }

    #[test]
    fn elytra_anim_smooths_toward_crouch_and_glide() {
        let mut anim = crate::avatar::ElytraAnim::resting();
        let rest = anim.rot;
        anim.tick(false, true, [0.0; 3]);
        assert!(anim.rot[0] > rest[0], "crouching pitches wings up");
        assert!(anim.rot[2] < rest[2], "crouching spreads wings wider");
        let mid = anim.at(0.5);
        assert!((mid[0] - (anim.old[0] + anim.rot[0]) * 0.5).abs() < 1e-6);

        let mut glide = crate::avatar::ElytraAnim::resting();
        for _ in 0..20 {
            glide.tick(true, false, [1.0, 0.0, 0.0]);
        }
        assert!(
            (glide.rot[2] + std::f32::consts::FRAC_PI_2).abs() < 0.01,
            "level gliding approaches -90 deg roll: {}",
            glide.rot[2]
        );
    }

    #[test]
    fn painting_data_updates_from_registry_and_inline_variant() {
        let d = data(
            "minecraft:painting",
            &[
                ("HangingEntity.DATA_DIRECTION", 8),
                ("Painting.DATA_PAINTING_VARIANT_ID", 9),
            ],
        );
        let kind = Kind::of(&d).expect("painting kind");
        let p = added(2, [4.0, 65.0, -3.0]); // dir=2 (North)
        let mut look = Look::new(&kind, &p);
        let mut items = Items::default();
        Arc::make_mut(&mut items.tooltip.registries).paintings = vec![
            Some(crate::tooltip::PaintingInfo {
                title: None,
                author: None,
                width: 1,
                height: 1,
                asset_id: "minecraft:kebab".to_owned(),
            }),
            Some(crate::tooltip::PaintingInfo {
                title: None,
                author: None,
                width: 4,
                height: 3,
                asset_id: "minecraft:donkey_kong".to_owned(),
            }),
        ];
        look.set_default_stack(&kind, &items);
        assert_eq!(
            look,
            Look::Painting {
                block_pos: [4, 65, -3],
                direction: 2,
                width: 1,
                height: 1,
                asset_id: "minecraft:kebab".to_owned(),
            }
        );
        look.set_data(&kind, 8, &DataValue::Id(5), &items); // East
        look.set_data(&kind, 9, &DataValue::Id(1), &items); // donkey_kong
        assert_eq!(
            look,
            Look::Painting {
                block_pos: [4, 65, -3],
                direction: 5,
                width: 4,
                height: 3,
                asset_id: "minecraft:donkey_kong".to_owned(),
            }
        );
        look.set_data(
            &kind,
            9,
            &DataValue::PaintingVariant {
                width: 2,
                height: 2,
                asset_id: "minecraft:void".to_owned(),
            },
            &items,
        );
        assert_eq!(
            look,
            Look::Painting {
                block_pos: [4, 65, -3],
                direction: 5,
                width: 2,
                height: 2,
                asset_id: "minecraft:void".to_owned(),
            }
        );
    }
}
