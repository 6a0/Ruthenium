//! Ruthenium's HUD modules ("mods"): small readouts drawn over the game's own HUD, in its
//! units and its font.
//!
//! - [`module`]: what a module is (a name, what it may show and when, its settings, and
//!   how it draws itself from a read-only [`HudCtx`]), and the modules there are.
//! - [`place`]: where a module stands: one of nine anchors on the screen, an offset from
//!   it and a size factor, so that it keeps its place when the window or the GUI scale
//!   changes.
//! - [`profile`]: every module's state (shown or not, its placement, its settings) and
//!   the TOML file it is kept in.
//! - [`layout`]: a frame's modules laid out into the HUD's lists.
//! - [`snap`] and [`editor`]: the HUD editor: dragging with snapping, resizing, nudging,
//!   undo and redo.
//!
//! Modules read; they never act. Nothing here reaches the network, the input or the
//! game's state, so a module cannot automate anything. (One mode has something sent:
//! while Ping is in its Precise mode, the client tells the session, which sends the
//! game's own ping request each tick, as vanilla does while its network charts show;
//! see `ruthenium_sim::precise_ping`.) What a module may show is its
//! [`Policy`] and its [`DataReq`]: see [`module::hidden`].

#![forbid(unsafe_code)]

pub mod colour;
pub mod editor;
pub mod layout;
pub mod module;
mod modules;
pub mod place;
pub mod profile;
pub mod snap;

pub use editor::{Align, Editor};
pub use layout::{Layout, Placed, View, interface_parts, lay_out};
pub use module::Hits;
pub use module::{
    Category, DataReq, Equipment, Fps, Gate, Hidden, HudCtx, HudModule, KeyNames, Keys, Kind,
    MODULES, Measure, Nourishment, Painter, Policy, ServerPolicy, SettingDef, StatusEffect,
    ToggleState, Whereabouts, draw_preview,
};
pub use module::{ClockLocale, DateOrder, JoinedServer, LocalTime, search_modules};
pub use module::{ShownWhen, module_conditions, module_note, setting_conditions, setting_shown};
pub use modules::container_preview::container_preview_style;
pub use modules::hitboxes::{HitboxStyle, hitbox_style};
pub use modules::hits::{hit_marker_style, hit_sounds};
pub use modules::info::{server_icon_pixels, server_icon_wanted};
pub use modules::interface::chat_keep;
pub use modules::nametags::{NametagStyle, NickHide, nametag_style, nick_hider};
pub use modules::overlays::{
    HitColourStyle, OverlayTweaks, VANILLA_HIT_COLOUR, hit_colour_style, overlay_tweaks,
};
pub use modules::precise_ping_on;
pub use modules::readouts::{MemoryUse, MemoryWanted, readout_memory_wanted};
pub use modules::saturation::saturation_style;
pub use modules::trackpad::Trackpad;
pub use modules::view;
pub use modules::world_look::{WorldLook, WorldWeather, world_look};
pub use modules::{OverlayStyle, block_overlay_style, crosshair_style};
pub use place::{Anchor, Placement, Rect};
pub use profile::{ModuleState, ParseError, Profile};
