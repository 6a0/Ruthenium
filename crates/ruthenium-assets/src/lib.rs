//! Game assets, read in place from the imported install and resource packs.
//!
//! - [`zip`]: the client jar and zipped packs, memory-mapped ([`map`]).
//! - [`pack`] + [`resources`]: the pack stack (vanilla at the bottom) with
//!   vanilla's lookup, metadata and filter rules.
//! - [`image`]: PNG decoding to RGBA, as vanilla's loader does it.
//! - [`meta`]: `.mcmeta` sections for sprites.
//! - [`atlas`], [`stitch`], [`mipmap`]: the 12 sprite atlases, laid out
//!   and mip-mapped exactly as 26.3 does, composed on the CPU.
//! - [`font`]: the characters' pictures and the room they take.
//! - [`model`]: every block state's model, baked into quads as 26.3 bakes them.
//! - [`limits`]: how much a pack may make us read and build; a server's pack is hostile
//!   ([`Pack::open_untrusted`]).

pub mod animation;
pub mod atlas;
pub mod font;
pub mod id;
pub mod image;
pub mod item;
pub mod lang;
pub mod limits;
pub mod map;
pub mod meta;
pub mod mipmap;
pub mod model;
pub mod pack;
pub mod pack_meta;
pub mod particle;
pub mod resources;
pub mod skin;
pub mod stitch;
pub mod workers;
pub mod zip;

pub use animation::{AtlasAnimations, anim_bit, anim_mask_contains};
pub use atlas::{ATLASES, Atlas, AtlasDef, AtlasOptions};
pub use font::{Font, FontOptions};
pub use id::Id;
pub use image::Image;
pub use limits::{Budget, Limits};
pub use model::{BakedQuad, BlockModels, Layer, ModelPart, QuadPrebaked};
pub use pack::Pack;
pub use resources::{Resource, Resources};
