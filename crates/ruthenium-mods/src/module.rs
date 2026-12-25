//! What a HUD module is.
//!
//! A module has a stable id (its name in a profile), a name and a line about it for the
//! screens, a default placement, a list of settings, and a way to draw itself from a
//! [`HudCtx`]: a read-only picture of what the client knows. That is all a module gets:
//! it cannot press a key, send a packet or change the game.
//!
//! Whether a module may show is not its own business either ([`hidden`]): the player
//! turned it on, the HUD is not hidden, the server does not forbid it (only modules that
//! are [`Policy::ServerDependent`] can be forbidden; what Ruthenium holds to be unfair is
//! not written at all), and what it needs to know is not withheld (a module that shows
//! where the player is hides when the server reduces the debug information, as the
//! game's own debug screen does).

use ruthenium_sim::hud::{ActiveCooldown, HudEffect, KitCount};
use ruthenium_sim::item::Stack;
use ruthenium_ui::hud::{HudExtras, HudParts, HudSprite, PartPlace, PartsShown};
use ruthenium_ui::modern::{Query, RowWhen, Searched, Symbol};

use crate::place::Placement;

/// Whether servers have a say about a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// It shows the player nothing the game does not show already: always allowed.
    Safe,
    /// A server may turn it off; `default_on` is how it starts where none has said.
    ServerDependent { default_on: bool },
}

/// What a module is about: the screens list the modules of one together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    /// How the game runs: frame rate, latency.
    Performance,
    /// What the player presses.
    Input,
    /// Where the player is, and how the world about it looks: its light, its sky, its
    /// weather.
    World,
    /// The player's own state: effects, armour, what the hands hold.
    Status,
    /// The game's own HUD parts, moved and changed: chat, boss bars, the player list.
    Interface,
    /// How the world is seen: field of view, zoom, crosshair, outline, items.
    View,
    /// Readouts that are not the game's: the server, the time, the session.
    Info,
}

impl Category {
    /// Every category, in the order the screens list them (one without modules has no
    /// lane).
    pub const ALL: &'static [Category] = &[
        Category::Performance,
        Category::Input,
        Category::World,
        Category::Status,
        Category::Interface,
        Category::View,
        Category::Info,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Category::Performance => "Performance",
            Category::Input => "Input",
            Category::World => "World",
            Category::Status => "Status",
            Category::Interface => "Interface",
            Category::View => "View",
            Category::Info => "Info",
        }
    }
}

/// What a module needs to know that a server may withhold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataReq(u8);

impl DataReq {
    /// Nothing a server withholds: the frame rate, the keys, the player's own state.
    pub const NONE: DataReq = DataReq(0);
    /// Where the player is: coordinates, direction, speed, biome.
    pub const WORLD_POSITION: DataReq = DataReq(1);
    /// Light levels.
    pub const LIGHT: DataReq = DataReq(2);

    pub const fn with(self, other: DataReq) -> DataReq {
        DataReq(self.0 | other.0)
    }

    pub const fn needs(self, other: DataReq) -> bool {
        self.0 & other.0 != 0
    }
}

/// The modules a server has turned off or allowed, by id (`ruthenium:policy`).
pub use ruthenium_sim::policy::ServerPolicy;

/// What decides, besides the player, whether modules show.
#[derive(Debug, Clone, Copy)]
pub struct Gate<'a> {
    /// The HUD is hidden (F1).
    pub hud_hidden: bool,
    /// The server reduces the debug information (`reducedDebugInfo`).
    pub reduced_debug_info: bool,
    pub server: &'a ServerPolicy,
}

/// Why a module does not show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hidden {
    /// The player has it off.
    Off,
    HudHidden,
    /// The server does not allow it.
    Server,
    /// The server withholds what it shows.
    ReducedDebugInfo,
}

impl Hidden {
    /// For the editor, under a module that does not show.
    pub fn reason(self) -> &'static str {
        match self {
            Hidden::Off => "Off",
            Hidden::HudHidden => "The HUD is hidden",
            Hidden::Server => "Not allowed on this server",
            Hidden::ReducedDebugInfo => "This server reduces debug info",
        }
    }
}

/// Why `module` does not show, if it does not; see the module docs.
pub fn hidden(module: &dyn HudModule, enabled: bool, gate: &Gate<'_>) -> Option<Hidden> {
    if !enabled {
        return Some(Hidden::Off);
    }
    if let Policy::ServerDependent { default_on } = module.policy() {
        let id = module.id();
        if !gate.server.allows(id) || !(default_on || gate.server.opts_in(id)) {
            return Some(Hidden::Server);
        }
    }
    let needs = module.requires();
    if gate.reduced_debug_info
        && (needs.needs(DataReq::WORLD_POSITION) || needs.needs(DataReq::LIGHT))
    {
        return Some(Hidden::ReducedDebugInfo);
    }
    gate.hud_hidden.then_some(Hidden::HudHidden)
}

/// What a setting is set with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// On (1) or off (0).
    Switch,
    /// One of these: each one's name in a profile and on the screen.
    Choice(&'static [(&'static str, &'static str)]),
    /// A whole number from `min` to `max` in steps of `step`, shown with `suffix`;
    /// the value counts the steps from `min`.
    Slider {
        min: i32,
        max: i32,
        step: i32,
        suffix: &'static str,
    },
    /// A colour: the value is the colour itself, `0xAARRGGBB` (see [`crate::colour`]).
    Colour,
    /// Words of the player's own (a name), at most `max` characters, starting as
    /// `default`. The value says nothing (it is 0): the words are the profile's
    /// ([`crate::profile::ModuleState::text`]).
    Text { default: &'static str, max: usize },
}

impl Kind {
    /// How many values there are.
    pub fn values(&self) -> usize {
        match *self {
            Kind::Switch => 2,
            Kind::Colour => u32::MAX as usize + 1,
            Kind::Choice(options) => options.len(),
            Kind::Slider { min, max, step, .. } => ((max - min) / step.max(1)) as usize + 1,
            Kind::Text { .. } => 1,
        }
    }
}

/// One setting of a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingDef {
    /// Its name in a profile.
    pub key: &'static str,
    pub label: &'static str,
    /// A line saying what it does.
    pub detail: &'static str,
    pub kind: Kind,
    pub default: usize,
}

impl SettingDef {
    pub const fn switch(
        key: &'static str,
        label: &'static str,
        detail: &'static str,
        on: bool,
    ) -> SettingDef {
        SettingDef {
            key,
            label,
            detail,
            kind: Kind::Switch,
            default: on as usize,
        }
    }

    pub const fn choice(
        key: &'static str,
        label: &'static str,
        detail: &'static str,
        options: &'static [(&'static str, &'static str)],
    ) -> SettingDef {
        SettingDef {
            key,
            label,
            detail,
            kind: Kind::Choice(options),
            default: 0,
        }
    }

    /// A colour, starting as `argb` (`0xAARRGGBB`).
    pub const fn colour(
        key: &'static str,
        label: &'static str,
        detail: &'static str,
        argb: u32,
    ) -> SettingDef {
        SettingDef {
            key,
            label,
            detail,
            kind: Kind::Colour,
            default: argb as usize,
        }
    }

    /// Words of the player's own, starting as `default`, at most `max` characters.
    pub const fn text(
        key: &'static str,
        label: &'static str,
        detail: &'static str,
        default: &'static str,
        max: usize,
    ) -> SettingDef {
        SettingDef {
            key,
            label,
            detail,
            kind: Kind::Text { default, max },
            default: 0,
        }
    }
}

/// A setting that means something only while another setting of the same module has
/// some values (a mode's own settings): its row shows on the module's page and in the
/// HUD editor's panel only then. The value it keeps meanwhile is not changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShownWhen {
    /// The setting shown or not, by its key.
    pub setting: &'static str,
    /// The setting it depends on, by its key, and the values of that one it shows with.
    pub on: &'static str,
    pub values: &'static [usize],
}

/// `module`'s [`ShownWhen`]s as conditions on its rows, counted by its settings (an
/// unknown key, which a test rules out, gives none).
pub fn setting_conditions(module: &dyn HudModule) -> Vec<RowWhen> {
    let place = |key: &str| module.settings().iter().position(|s| s.key == key);
    module
        .shown_when()
        .iter()
        .filter_map(|w| {
            Some(RowWhen {
                row: place(w.setting)?,
                on: place(w.on)?,
                values: w.values.to_vec(),
            })
        })
        .collect()
}

/// Every module's [`setting_conditions`], in the order of [`MODULES`]: what Ruthenium
/// Options and the HUD editor's panel are given.
pub fn module_conditions() -> Vec<Vec<RowWhen>> {
    MODULES.iter().map(|m| setting_conditions(*m)).collect()
}

/// Whether `module`'s setting `setting` shows with `values` (one for each of its
/// settings): its conditions hold, and those of the settings they name.
pub fn setting_shown(module: &dyn HudModule, setting: usize, values: &[usize]) -> bool {
    let conditions = setting_conditions(module);
    let mut seen = Vec::new();
    let mut next = vec![setting];
    while let Some(row) = next.pop() {
        if seen.contains(&row) {
            continue;
        }
        seen.push(row);
        for c in conditions.iter().filter(|c| c.row == row) {
            let value = values.get(c.on).copied().unwrap_or(0);
            if !c.values.contains(&value) {
                return false;
            }
            next.push(c.on);
        }
    }
    true
}

/// What a module's slab and page say of it on this server: why it does not show (see
/// [`hidden`]; the player having it off aside), else what of it the server turned off
/// with `values` as they are ([`HudModule::limited`]).
pub fn module_note(module: &dyn HudModule, values: &[usize], gate: &Gate<'_>) -> Option<String> {
    hidden(module, true, gate)
        .map(Hidden::reason)
        .or_else(|| module.limited(values, gate))
        .map(str::to_owned)
}

/// The frame rate over the last second or so.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fps {
    pub average: f32,
    /// The rate of the slowest hundredth of the frames.
    pub low_1: f32,
}

/// The movement and action bindings: whether each is held (a toggled one: on).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Keys {
    pub forward: bool,
    pub left: bool,
    pub back: bool,
    pub right: bool,
    pub jump: bool,
    pub sneak: bool,
    pub sprint: bool,
    pub attack: bool,
    pub use_item: bool,
}

/// What the keys of [`Keys`] are called, as short as the binding's key can be named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyNames {
    pub forward: String,
    pub left: String,
    pub back: String,
    pub right: String,
    pub attack: String,
    pub use_item: String,
}

impl Default for KeyNames {
    /// The default bindings' keys.
    fn default() -> KeyNames {
        KeyNames {
            forward: "W".into(),
            left: "A".into(),
            back: "S".into(),
            right: "D".into(),
            attack: "LMB".into(),
            use_item: "RMB".into(),
        }
    }
}

/// Where the player is, as its last tick left it (what the debug screen shows).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Whereabouts<'a> {
    /// The player's feet.
    pub position: [f64; 3],
    /// Its yaw in degrees, the game's way: 0 looks south (+Z), 90 west.
    pub yaw: f32,
    /// The name of the biome its feet are in, as the player's language has it; `None`
    /// where no chunk is loaded.
    pub biome: Option<&'a str>,
}

/// A moment as the calendar and the clock on the wall have it, in the system's time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u8,
    /// 1 to 31.
    pub day: u8,
    /// 0 (Sunday) to 6.
    pub weekday: u8,
    /// 0 to 23.
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// The order a written date's numbers go in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateOrder {
    YearMonthDay,
    DayMonthYear,
    MonthDayYear,
}

/// How the system's locale writes times and dates (what the Clock's and the Date's
/// Automatic choices follow; vanilla's own dates follow it too), and the month and day
/// names it writes; each `None` where the system does not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClockLocale<'a> {
    pub twelve_hour: Option<bool>,
    pub date_order: Option<DateOrder>,
    /// What stands between a short date's numbers.
    pub date_separator: Option<char>,
    /// From January, and from Sunday.
    pub months: Option<&'a [String; 12]>,
    pub weekdays: Option<&'a [String; 7]>,
}

/// The server the player is on, as its entry in the server list has it (a direct
/// connection's entry is "Minecraft Server", as vanilla names it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinedServer<'a> {
    pub name: &'a str,
    /// As the player typed it.
    pub address: &'a str,
}

/// One of the player's own effects, and its name as the inventory writes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatusEffect<'a> {
    pub effect: HudEffect,
    /// The effect's name, with its level from II to X after it
    /// (`EffectsInInventory.getEffectName`, `EffectsInInventory.java:129`).
    pub name: &'a str,
}

/// What the player wears and holds, as its last tick left it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Equipment<'a> {
    /// Head, chest, legs, feet.
    pub armour: [&'a Stack; 4],
    /// The main hand's, then the off hand's.
    pub hands: [&'a Stack; 2],
    /// How many of what each hand holds the inventory has in all (for a bow or a
    /// crossbow: arrows).
    pub held_counts: [i32; 2],
}

/// The player's movement toggle and live states, for Toggle Status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ToggleState {
    /// Whether sprint is configured as toggle mode in Controls.
    pub sprint_toggle: bool,
    /// Whether sneak is configured as toggle mode in Controls.
    pub sneak_toggle: bool,
    /// Sprint key is currently toggled/held down.
    pub sprint_active: bool,
    /// Sneak key is currently toggled/held down.
    pub sneak_active: bool,
    /// The player is actually sprinting in the world.
    pub sprinting: bool,
    /// The player is actually crouching in the world.
    pub sneaking: bool,
    /// The player is flying (creative / spectator).
    pub flying: bool,
}

/// The player's food and saturation, as the server last set them (`set_health`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nourishment {
    /// 0 to 20.
    pub food: i32,
    /// 0 to the food.
    pub saturation: f32,
}

/// The player's own hits the server took, as the frame's last tick left them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hits {
    pub log: ruthenium_sim::hits::HitLog,
    /// The HUD's tick count then, which the log's ticks are counted by.
    pub ticks: i32,
}

/// What the modules may read. A value that is not known is `None`: its module shows
/// nothing then, except in the editor ([`HudCtx::preview`]).
#[derive(Debug, Clone, Copy)]
pub struct HudCtx<'a> {
    pub fps: Option<Fps>,
    /// The player's own latency as the server's player list has it, in milliseconds.
    pub ping: Option<i32>,
    pub keys: Keys,
    pub key_names: &'a KeyNames,
    /// Where the player is (`None`: not in a world).
    pub place: Option<Whereabouts<'a>>,
    /// How many times closer the Zoom module shows the world, while its key is held.
    pub zoom: Option<f32>,
    /// The local date and time.
    pub clock: Option<LocalTime>,
    /// How the system writes them.
    pub clock_locale: ClockLocale<'a>,
    /// The server the player is on (`None`: not on one).
    pub joined: Option<JoinedServer<'a>>,
    /// How long the player has been on this server: since this session's world first
    /// showed (a transfer is a new session).
    pub playtime: Option<std::time::Duration>,
    /// How long the player has been on this server in all, over every session, as
    /// the client keeps count of it.
    pub playtime_all: Option<std::time::Duration>,
    /// The icon of the server the player is on, as its list entry or its status has it.
    pub server_icon: Option<ruthenium_ui::hud::HudImage>,
    /// The mouse's motion as the Mouse Movement module's pad has it (`None`: not in a
    /// world).
    pub trackpad: Option<&'a crate::Trackpad>,
    /// The player's own effects (none out of a world), in no order.
    pub effects: &'a [StatusEffect<'a>],
    /// The server's ticks a second (`TickRateManager.tickrate`): what an effect's
    /// time left is counted in.
    pub tick_rate: f32,
    /// Partial tick (0..1) for smooth cooldown countdowns.
    pub partial_tick: f32,
    /// What the player wears and holds (`None`: not in a world).
    pub equipment: Option<Equipment<'a>>,
    /// Active item cooldowns on the local player.
    pub cooldowns: &'a [ActiveCooldown],
    /// Counts of the modern PvP kit consumables across the player's inventory.
    pub kit: Option<&'a [KitCount]>,
    /// Sprint/sneak toggle and active movement states (`None`: not in a world).
    pub toggles: Option<ToggleState>,
    /// The food and the saturation, where the game draws the food row (`None`: not in a
    /// world, out of survival and adventure, riding something alive).
    pub nourishment: Option<Nourishment>,
    /// The player's own hits and hurts (`None`: not in a world).
    pub hits: Option<Hits>,
    /// The HUD editor is open: a module with nothing to show shows what it could.
    pub preview: bool,
    /// How large the game's own parts that modules move were last drawn.
    pub hud_parts: PartsShown,
    /// The local time's offset from UTC, in seconds.
    pub utc_offset: i32,
    /// The client's memory, read now and then while the Memory module is on (`None`:
    /// not read).
    pub memory: Option<crate::modules::readouts::MemoryUse>,
    /// The server's ticks a second as measured from its time packets (`None`: not in a
    /// world); its target is [`Self::tick_rate`].
    pub tps: Option<ruthenium_sim::tps::TpsReading>,
    /// The round trips the Precise Ping module's requests measured (`None`: not sent,
    /// or no echo yet).
    pub precise_ping: Option<ruthenium_sim::precise_ping::PingReading>,
    /// The server's resource packs in use, lowest first, each by its description's
    /// first line (empty: none) (`None`: not on a server).
    pub packs: Option<&'a [String]>,
    /// The player's packs in use, lowest first, each by its title (`None`: the game's
    /// own pack, where they put it) (empty: the game's own alone).
    pub local_packs: &'a [Option<String>],
}

impl<'a> HudCtx<'a> {
    /// Nothing known, out of the editor. Tests and stand-ins start from this
    /// (`HudCtx { ping: Some(20), ..HudCtx::empty(&names) }`), so a new field is added
    /// here and where the client fills it, and nowhere else.
    pub fn empty(key_names: &'a KeyNames) -> HudCtx<'a> {
        HudCtx {
            fps: None,
            ping: None,
            keys: Keys::default(),
            key_names,
            place: None,
            zoom: None,
            clock: None,
            clock_locale: ClockLocale::default(),
            joined: None,
            playtime: None,
            playtime_all: None,
            server_icon: None,
            trackpad: None,
            effects: &[],
            tick_rate: 20.0,
            partial_tick: 0.0,
            equipment: None,
            cooldowns: &[],
            kit: None,
            toggles: None,
            nourishment: None,
            hits: None,
            preview: false,
            hud_parts: PartsShown::default(),
            utc_offset: 0,
            memory: None,
            tps: None,
            precise_ping: None,
            packs: None,
            local_packs: &[],
        }
    }
}

/// How wide text is in the HUD's font, in GUI units.
pub trait Measure {
    fn width(&self, text: &str) -> f32;
}

impl Measure for ruthenium_assets::Font {
    fn width(&self, text: &str) -> f32 {
        ruthenium_ui::hud::text_width(self, text) as f32
    }
}

/// What a module draws with: fills and lines of text, from its own top left corner in GUI
/// units at a scale of 1. The layout moves and sizes them to the module's placement.
#[allow(missing_debug_implementations)]
pub struct Painter<'a> {
    pub(crate) measure: &'a dyn Measure,
    pub(crate) out: &'a mut HudExtras,
    /// The module is drawn in Ruthenium's space look: its grounds are rounded slabs of
    /// dark glass and its words are in Nunito (`measure` measures those).
    pub(crate) space: bool,
}

/// The ground under a module's words: half-clear black, as under the chat's lines.
pub(crate) const GROUND: u32 = 0x8000_0000;

/// A module's ground in the space look: deep blue-black glass, a little more opaque than
/// the game's half-clear black so the rounded edge reads; its corners' radius at most.
pub const SPACE_GROUND: u32 = 0xA00C_0F1C;
pub const SPACE_RADIUS: f32 = 3.0;

/// The setting that keeps a module out of the space look (its key in a profile): only
/// modules with one are drawn in it, and only while it and Ruthenium Options' Space
/// Style are on.
pub const SPACE_STYLE: SettingDef = SettingDef::switch(
    "space_style",
    "Space Style",
    "Glass and Ruthenium's font, while Space Style is on in Settings",
    true,
);

/// Whether `module` is drawn in the space look with `values`, the space look being on
/// for the modules (Ruthenium Options' Space Style).
pub fn space_style(module: &dyn HudModule, values: &[usize]) -> bool {
    module
        .settings()
        .iter()
        .position(|s| s.key == SPACE_STYLE.key)
        .is_some_and(|i| values.get(i).is_some_and(|v| *v != 0))
}

/// The height of a line of text's glyphs, and of a line.
pub const GLYPH_HEIGHT: f32 = 8.0;
pub const LINE_HEIGHT: f32 = 9.0;

impl Painter<'_> {
    /// Whether the module is drawn in the space look.
    pub fn space(&self) -> bool {
        self.space
    }

    /// The ground under the module's words from `(x, y)`, `w` by `h`: half-clear black,
    /// as under the chat's lines, or in the space look a slab of dark glass.
    pub fn ground(&mut self, x: f32, y: f32, w: f32, h: f32) {
        if self.space {
            self.slab(x, y, w, h, SPACE_GROUND);
        } else {
            self.fill(x, y, w, h, GROUND);
        }
    }

    /// A rectangle in `color` that is rounded in the space look (a key, a box), with
    /// corners as round as the ground's at most.
    pub fn slab(&mut self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        if self.space {
            let radius = SPACE_RADIUS.min(0.5 * w.min(h));
            self.out.slab(x, y, x + w, y + h, radius, color);
        } else {
            self.fill(x, y, w, h, color);
        }
    }

    /// A rectangle from `(x, y)`, `w` by `h`, in `0xAARRGGBB`.
    pub fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        self.out.fill(x, y, x + w, y + h, color);
    }

    /// Any four corners, filled with `color` and each corner's alpha `alpha` times its,
    /// blended between them: the triangles `0, 1, 2` and `2, 1, 3` (so `0, 1` is one
    /// end and `2, 3` the other; two corners in one place make a triangle).
    pub fn shape(&mut self, corners: [[f32; 2]; 4], color: u32, alpha: [u8; 4]) {
        self.out.shape(corners, color, alpha);
    }

    pub fn text(
        &mut self,
        text: std::fmt::Arguments<'_>,
        x: f32,
        y: f32,
        color: u32,
        shadow: bool,
    ) {
        if self.space {
            self.out.space_text(text, x, y, color, shadow);
        } else {
            self.out.text(text, x, y, color, shadow);
        }
    }

    pub fn width(&self, text: &str) -> f32 {
        self.measure.width(text)
    }

    /// One of the game's sprites over `(x, y)`, `w` by `h`, tinted with `color`
    /// (`0xFFFFFFFF`: as it is).
    pub fn sprite(&mut self, sprite: HudSprite, x: f32, y: f32, w: f32, h: f32, color: u32) {
        self.out.sprite(sprite, x, y, x + w, y + h, color);
    }

    /// A picture of the client's own over `(x, y)`, `w` by `h`, as it is.
    pub fn image(&mut self, image: ruthenium_ui::hud::HudImage, x: f32, y: f32, w: f32, h: f32) {
        self.out.image(image, x, y, x + w, y + h, 0xFFFF_FFFF);
    }

    /// A stack as the hotbar draws it, 16 units square from `(x, y)`: the item, then
    /// over it what `itemDecorations` adds (`GuiGraphicsExtractor.java:930`): how worn
    /// it is, how much of its cooldown is left, and how many there are, or `count`
    /// instead of its own count. Anything
    /// the module drew before its first item is under the items, the rest over them.
    pub fn item(&mut self, stack: &Stack, x: f32, y: f32, count: Option<&str>) {
        if stack.is_empty() {
            return;
        }
        self.out.item(stack, x, y, 1.0);
        // itemBar.
        if let Some((width, colour)) = ruthenium_ui::hud::item_bar(stack) {
            self.fill(x + 2.0, y + 13.0, 13.0, 2.0, 0xFF00_0000);
            self.fill(x + 2.0, y + 13.0, width as f32, 1.0, colour);
        }
        self.out.item_cooldown(stack, x, y);
        // itemCount.
        let own;
        let amount = match count {
            Some(c) => c,
            None if stack.count != 1 => {
                own = stack.count.to_string();
                &own
            }
            None => return,
        };
        let w = self.width(amount);
        self.text(
            format_args!("{amount}"),
            x + 19.0 - 2.0 - w,
            y + 6.0 + 3.0,
            0xFFFF_FFFF,
            true,
        );
    }

    /// The game's own effect icons in the top right corner are not drawn while this
    /// module shows.
    pub fn hide_vanilla_effects(&mut self) {
        self.out.effects_hide_vanilla = true;
    }
}

/// See the module docs.
pub trait HudModule: std::fmt::Debug + Sync {
    /// Its name in profiles and in a server's policy: never changed.
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// A line saying what it shows.
    fn about(&self) -> &'static str;
    fn category(&self) -> Category;
    /// What stands for it on its slab in Ruthenium Options.
    fn symbol(&self) -> Symbol;
    fn policy(&self) -> Policy {
        Policy::Safe
    }
    /// Whether it is on in a new profile: the game's own parts are (they show as the
    /// game shows them until moved, and off hides them), the rest are not.
    fn default_enabled(&self) -> bool {
        false
    }
    fn requires(&self) -> DataReq {
        DataReq::NONE
    }
    /// Whether it draws a part of the HUD where it is placed. A module that changes how
    /// the game draws something of its own (the crosshair, the outline) draws nothing
    /// there: the editor has nothing of it to show or move.
    fn on_hud(&self) -> bool {
        true
    }
    /// Where it stands until it is moved.
    fn default_placement(&self) -> Placement;
    fn settings(&self) -> &'static [SettingDef] {
        &[]
    }
    /// Pictures of setting `setting`'s choices as they would be drawn with `values` (its
    /// values now), one a choice: the units each fills about a middle one, as the HUD
    /// draws them. A setting with pictures is shown as tiles of them, not words.
    fn pictures(&self, _setting: usize, _values: &[usize]) -> Option<Vec<Vec<[i32; 2]>>> {
        None
    }
    /// Its settings that show only while another of its settings has some values; see
    /// [`ShownWhen`].
    fn shown_when(&self) -> &'static [ShownWhen] {
        &[]
    }
    /// What of it the server has turned off, with `values` as they are, while it still
    /// shows (a mode of it: Ping's Precise): the line its page and its slab show. A
    /// module the server turns off whole says so by [`hidden`] instead.
    fn limited(&self, _values: &[usize], _gate: &Gate<'_>) -> Option<&'static str> {
        None
    }
    /// Draws itself with `values` (one for each of its settings) and says how large it
    /// is; `None` (having drawn nothing) while it has nothing to show.
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]>;
    /// A module that is one of the game's own HUD parts says in `parts` how the game is
    /// to draw that part, with `values`, at `place` (`None`: where the game puts it,
    /// as large, the module being where it starts). Called each frame the module shows,
    /// before [`Self::draw`]; other modules have nothing to say.
    fn place_part(
        &self,
        _cx: &HudCtx<'_>,
        _values: &[usize],
        _place: Option<PartPlace>,
        _parts: &mut HudParts,
    ) {
    }
    /// A module that is one of the game's own HUD parts says in `parts` that the part is
    /// not drawn: called each frame the player has the module off.
    fn interface_hide_part(&self, _parts: &mut HudParts) {}
    /// Where the game drew its part last (its top left corner), for a module that is
    /// one of them and stands where it starts: a part whose place in the game is not a
    /// fixed one from a corner or an edge (the sidebar's depends on its lines) is
    /// outlined there in the editor and picked up from there.
    fn interface_part_origin(&self, _cx: &HudCtx<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// Draws `module` at its natural size with `cx` and `values` into `out`, returning
/// its size in GUI units (or `None` when it is not on the HUD or has nothing to show);
/// in the space look where `space` (the modules' Space Style) and its own say so.
pub fn draw_preview(
    module: &dyn HudModule,
    cx: &HudCtx<'_>,
    values: &[usize],
    measure: &dyn Measure,
    space: bool,
    out: &mut HudExtras,
) -> Option<[f32; 2]> {
    if !module.on_hud() {
        return None;
    }
    let space = space && space_style(module, values);
    module.draw(
        cx,
        values,
        &mut Painter {
            measure,
            out,
            space,
        },
    )
}

/// Every module there is, in the order they are drawn and listed. A module's place here
/// is not kept anywhere (profiles name modules by id), so new ones go where they fit.
pub static MODULES: &[&dyn HudModule] = &[
    &crate::modules::FpsCounter,
    &crate::modules::Ping,
    &crate::modules::Keystrokes,
    &crate::modules::toggle::ToggleStatus,
    &crate::modules::Coordinates,
    &crate::modules::world_look::Fullbright,
    &crate::modules::world_look::TimeChanger,
    &crate::modules::world_look::WeatherChanger,
    &crate::modules::view::FovChanger,
    &crate::modules::view::Zoom,
    &crate::modules::view::ItemPhysics,
    &crate::modules::view::Capes,
    &crate::modules::overlays::Overlays,
    &crate::modules::overlays::HitColour,
    &crate::modules::hitboxes::Hitboxes,
    &crate::modules::interface::Chat,
    &crate::modules::interface::BossBar,
    &crate::modules::interface::PlayerList,
    &crate::modules::interface::Scoreboard,
    &crate::modules::interface_extra::ActionBar,
    &crate::modules::interface_extra::Titles,
    &crate::modules::container_preview::ContainerPreview,
    &crate::modules::info::ServerAddress,
    &crate::modules::info::Clock,
    &crate::modules::info::Date,
    &crate::modules::info::Playtime,
    &crate::modules::trackpad::MouseMovement,
    &crate::modules::PotionEffects,
    &crate::modules::ArmourStatus,
    &crate::modules::saturation::Saturation,
    &crate::modules::combat::ItemCooldowns,
    &crate::modules::combat::KitCounter,
    &crate::modules::hits::ComboCounter,
    &crate::modules::Crosshair,
    &crate::modules::hits::HitIndicator,
    &crate::modules::BlockOverlay,
    &crate::modules::readouts::Memory,
    &crate::modules::readouts::Tps,
    &crate::modules::readouts::ResourcePacks,
    &crate::modules::nametags::Nametags,
    &crate::modules::nametags::NickHider,
];

/// The module with this id, by its place in [`MODULES`].
pub fn by_id(id: &str) -> Option<usize> {
    MODULES.iter().position(|m| m.id() == id)
}

/// The modules a search finds, by their places in [`MODULES`], the best matches first
/// and otherwise in that order; every module when nothing is typed. Matched and ranked
/// as Ruthenium Options' search ranks them ([`Query`]): by the name, the id, the
/// category's name, the settings' labels and the line about the module. (The HUD
/// editor's search.)
pub fn search_modules(typed: &str) -> Vec<usize> {
    let Some(query) = Query::new(typed) else {
        return (0..MODULES.len()).collect();
    };
    let mut found: Vec<(u8, usize)> = MODULES
        .iter()
        .enumerate()
        .filter_map(|(i, m)| {
            let searched = Searched {
                name: m.name(),
                id: m.id(),
                category: m.category().name(),
                about: m.about(),
            };
            let labels = m.settings().iter().map(|s| s.label);
            query.rank(searched, labels).map(|r| (r.tier(), i))
        })
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Every character six units wide, as the game's digits are.
    pub(crate) struct Sixes;

    impl Measure for Sixes {
        fn width(&self, text: &str) -> f32 {
            6.0 * text.chars().count() as f32
        }
    }

    /// A module a server may turn off that shows where the player is.
    #[derive(Debug)]
    struct StandIn;

    impl HudModule for StandIn {
        fn id(&self) -> &'static str {
            "stand_in"
        }
        fn name(&self) -> &'static str {
            "Stand-in"
        }
        fn about(&self) -> &'static str {
            ""
        }
        fn category(&self) -> Category {
            Category::Performance
        }
        fn symbol(&self) -> Symbol {
            Symbol::Gauge
        }
        fn policy(&self) -> Policy {
            Policy::ServerDependent { default_on: true }
        }
        fn requires(&self) -> DataReq {
            DataReq::WORLD_POSITION
        }
        fn default_placement(&self) -> Placement {
            Placement::new(crate::Anchor::TopLeft, 0.0, 0.0)
        }
        fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
            None
        }
    }

    #[test]
    fn a_search_finds_modules_by_name_id_category_and_settings() {
        let found =
            |q: &str| -> Vec<&str> { search_modules(q).iter().map(|&i| MODULES[i].id()).collect() };
        assert_eq!(
            found(""),
            MODULES.iter().map(|m| m.id()).collect::<Vec<_>>()
        );
        assert_eq!(found("  ").len(), MODULES.len());
        // A part of the name, in any case; every word has to be found.
        assert!(found("NICK").contains(&"nick_hider"));
        assert!(found("nick  hid").contains(&"nick_hider"));
        assert!(!found("nick qq").contains(&"nick_hider"));
        // The id, spaces and underscores aside.
        assert_eq!(found("nick_hider"), ["nick_hider"]);
        assert_eq!(found("nickhider"), ["nick_hider"]);
        // The category's name, and a setting's.
        let c = MODULES[by_id("coordinates").unwrap()];
        assert!(found(c.category().name()).contains(&"coordinates"));
        let setting = c.settings().last().unwrap().label;
        assert!(found(&setting.to_uppercase()).contains(&"coordinates"));
        // Names before settings: "colour" finds Hit Colour first, though modules with a
        // Text Colour setting come before it in the list.
        let colour = found("colour");
        assert_eq!(colour[0], "hit_colour", "{colour:?}");
        assert!(colour.len() > 2, "{colour:?}");
        // Nothing has this.
        assert!(found("qqqq").is_empty());
    }

    #[test]
    fn a_module_shows_when_the_player_the_server_and_the_hud_let_it() {
        let open = ServerPolicy::default();
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server: &open,
        };
        let fps = MODULES[by_id("fps").unwrap()];
        assert_eq!(hidden(fps, true, &gate), None);
        assert_eq!(hidden(fps, false, &gate), Some(Hidden::Off));
        let f1 = Gate {
            hud_hidden: true,
            ..gate
        };
        assert_eq!(hidden(fps, true, &f1), Some(Hidden::HudHidden));
        // A server cannot turn a safe module off, and less debug information hides only
        // what shows where the player is.
        let strict = ServerPolicy::disabling(&["fps", "stand_in", "coordinates"]);
        let forbidding = Gate {
            server: &strict,
            ..gate
        };
        assert_eq!(hidden(fps, true, &forbidding), None);
        assert_eq!(hidden(&StandIn, true, &forbidding), Some(Hidden::Server));
        let reduced = Gate {
            reduced_debug_info: true,
            ..gate
        };
        assert_eq!(hidden(fps, true, &reduced), None);
        assert_eq!(
            hidden(&StandIn, true, &reduced),
            Some(Hidden::ReducedDebugInfo)
        );
        assert_eq!(hidden(&StandIn, true, &gate), None);
        // The coordinates are the player's own: no server turns them off, but they hide
        // with the debug screen's.
        let coordinates = MODULES[by_id("coordinates").unwrap()];
        assert_eq!(hidden(coordinates, true, &forbidding), None);
        assert_eq!(
            hidden(coordinates, true, &reduced),
            Some(Hidden::ReducedDebugInfo)
        );
    }

    #[test]
    fn every_condition_names_its_own_settings_and_their_values() {
        for m in MODULES {
            let settings = m.settings();
            for w in m.shown_when() {
                let on = settings.iter().find(|s| s.key == w.on);
                let on = on.unwrap_or_else(|| panic!("{}: no setting {}", m.id(), w.on));
                assert!(
                    settings.iter().any(|s| s.key == w.setting) && w.setting != w.on,
                    "{}: {} shown by {}",
                    m.id(),
                    w.setting,
                    w.on
                );
                assert!(
                    !w.values.is_empty() && w.values.iter().all(|&v| v < on.kind.values()),
                    "{}: {:?} for {}",
                    m.id(),
                    w.values,
                    w.on
                );
            }
            assert_eq!(
                setting_conditions(*m).len(),
                m.shown_when().len(),
                "{}",
                m.id()
            );
        }
        assert_eq!(module_conditions().len(), MODULES.len());
    }

    #[test]
    fn pings_precise_rows_show_only_in_its_precise_mode_and_the_server_s_no_is_said() {
        let ping = MODULES[by_id("ping").unwrap()];
        let key = |k: &str| ping.settings().iter().position(|s| s.key == k).unwrap();
        let (mode, show, jitter) = (key("mode"), key("show"), key("jitter"));
        let mut values: Vec<usize> = ping.settings().iter().map(|s| s.default).collect();
        let rows = |values: &[usize]| {
            (0..values.len())
                .filter(|&i| setting_shown(ping, i, values))
                .collect::<Vec<_>>()
        };
        // (And Space Style, the last.)
        let last = values.len() - 1;
        assert_eq!(rows(&values), (0..=mode).chain([last]).collect::<Vec<_>>());
        values[mode] = 1;
        assert_eq!(rows(&values), (0..values.len()).collect::<Vec<_>>());
        assert_eq!(
            setting_conditions(ping),
            [
                RowWhen {
                    row: show,
                    on: mode,
                    values: vec![1]
                },
                RowWhen {
                    row: jitter,
                    on: mode,
                    values: vec![1]
                },
            ]
        );
        // A server that turns the mode off: said on its page while the mode is chosen,
        // the module still showing the player list's number.
        let open = ServerPolicy::default();
        let strict = ServerPolicy::disabling(&["precise_ping"]);
        let gate = |server| Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server,
        };
        assert_eq!(module_note(ping, &values, &gate(&open)), None);
        assert_eq!(
            module_note(ping, &values, &gate(&strict)).as_deref(),
            Some("Precise mode not allowed on this server")
        );
        assert_eq!(hidden(ping, true, &gate(&strict)), None);
        values[mode] = 0;
        assert_eq!(module_note(ping, &values, &gate(&strict)), None);
        // A module the server turns off says that, as before.
        assert_eq!(
            module_note(
                &StandIn,
                &[],
                &gate(&ServerPolicy::disabling(&["stand_in"]))
            )
            .as_deref(),
            Some(Hidden::Server.reason())
        );
    }

    /// A module that is off until a server allows it.
    #[derive(Debug)]
    struct OptIn;

    impl HudModule for OptIn {
        fn id(&self) -> &'static str {
            "opt_in"
        }
        fn name(&self) -> &'static str {
            "Opt-in"
        }
        fn about(&self) -> &'static str {
            ""
        }
        fn category(&self) -> Category {
            Category::Performance
        }
        fn symbol(&self) -> Symbol {
            Symbol::Gauge
        }
        fn policy(&self) -> Policy {
            Policy::ServerDependent { default_on: false }
        }
        fn default_placement(&self) -> Placement {
            Placement::new(crate::Anchor::TopLeft, 0.0, 0.0)
        }
        fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
            None
        }
    }

    #[test]
    fn a_server_turns_off_all_it_may_or_allows_what_waits_for_it() {
        let gate = |server| Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server,
        };
        let fps = MODULES[by_id("fps").unwrap()];
        let open = ServerPolicy::default();
        assert_eq!(hidden(&OptIn, true, &gate(&open)), Some(Hidden::Server));
        assert_eq!(hidden(&StandIn, true, &gate(&open)), None);
        let allowing = ServerPolicy::read(br#"{"version":1,"allow":["opt_in"]}"#).unwrap();
        assert_eq!(hidden(&OptIn, true, &gate(&allowing)), None);
        assert_eq!(hidden(&OptIn, false, &gate(&allowing)), Some(Hidden::Off));
        // Turning off wins over allowing; "*" is every module a server may turn off,
        // and no safe one.
        let both = ServerPolicy::read(br#"{"version":1,"allow":["opt_in"],"disable":["opt_in"]}"#)
            .unwrap();
        assert_eq!(hidden(&OptIn, true, &gate(&both)), Some(Hidden::Server));
        let all =
            ServerPolicy::read(br#"{"version":1,"disable":["*"],"allow":["opt_in"]}"#).unwrap();
        assert_eq!(hidden(&StandIn, true, &gate(&all)), Some(Hidden::Server));
        assert_eq!(hidden(&OptIn, true, &gate(&all)), Some(Hidden::Server));
        assert_eq!(hidden(fps, true, &gate(&all)), None);
    }

    #[test]
    fn modules_have_ids_of_their_own_and_settings_that_start_within_range() {
        for (i, m) in MODULES.iter().enumerate() {
            assert_eq!(by_id(m.id()), Some(i), "{} is not another's id", m.id());
            assert!(
                m.id().chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{} can be a bare TOML key",
                m.id()
            );
            let settings = m.settings();
            for (j, s) in settings.iter().enumerate() {
                assert!(s.default < s.kind.values(), "{}.{}", m.id(), s.key);
                assert!(
                    !["enabled", "place"].contains(&s.key)
                        && settings[..j].iter().all(|o| o.key != s.key),
                    "{}.{} is a key of its own",
                    m.id(),
                    s.key
                );
            }
        }
        let slider = Kind::Slider {
            min: 10,
            max: 100,
            step: 5,
            suffix: "%",
        };
        assert_eq!(slider.values(), 19);
    }
}
