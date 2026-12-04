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
//! - [`clicks`]: clicks a second, counted from presses.
//!
//! Modules read; they never act. Nothing here reaches the network, the input or the
//! game's state, so a module cannot automate anything. What a module may show is its
//! [`Policy`] and its [`DataReq`]: see [`module::hidden`].

#![forbid(unsafe_code)]

pub mod clicks;
pub mod colour;
pub mod editor;
pub mod layout;
pub mod module;
mod modules;
pub mod place;
pub mod profile;
pub mod snap;

pub use clicks::Clicks;
pub use editor::Editor;
pub use layout::{Layout, Placed, View, lay_out};
pub use module::{
    Category, DataReq, Equipment, Fps, Gate, Hidden, HudCtx, HudModule, KeyNames, Keys, Kind,
    MODULES, Measure, Painter, Policy, ServerPolicy, SettingDef, StatusEffect, Whereabouts,
};
pub use module::{JoinedServer, LocalTime};
pub use modules::interface::chat_keep;
pub use modules::trackpad::Trackpad;
pub use modules::view;
pub use modules::{OverlayStyle, block_overlay_style, crosshair_style};
pub use place::{Anchor, Placement, Rect};
pub use profile::{ModuleState, ParseError, Profile};
