//! Ruthenium's HUD modules in the client: the profile and the file it is kept in, what
//! the modules read (the frame rate, the player's latency, the keys held),
//! the HUD editor's screen, and Ruthenium Options: the window with the modules' slabs
//! and their settings.
//!
//! Every frame over a world the modules are laid out into the HUD's lists through
//! [`Renderer::hud_extras`]. The editor is a screen over the world like the chat: the
//! keys are let go and the mouse is free. Edit HUD on Ruthenium Options opens it, and
//! Escape closes it; the profile is saved a moment after a change, when the editor
//! closes and when the client ends.
//!
//! The editor has a panel at one side ([`HudPanel`]): with nothing selected, every
//! module under a search; with one, its switch and settings, as Ruthenium Options has
//! them; with several, buttons that line them up and spread them out. What is changed
//! there is a step of the editor's undo. Its grid and whether the panel shows are the
//! player's, kept in the settings ([`crate::settings::HudEditorOptions`]).
//!
//! Right Shift, while no binding is on that key, opens Ruthenium Options from the world
//! (as its button on the Game Menu does from there) and from the title, and closes it
//! again, and closes the editor too.

use std::path::{Path, PathBuf};
use std::time::Instant;

use ruthenium_mods::HudModule;
use ruthenium_mods::module::by_id;
use ruthenium_mods::place::{SCALE_FINE_STEP, SCALE_STEP};
use ruthenium_mods::view::{self as view_mods, ZoomState};
use ruthenium_mods::{
    Align, Category, Editor, Equipment, Fps, Gate, HudCtx, KeyNames, Kind, Layout, MODULES,
    ModuleState, ParseError, Profile, ServerPolicy, StatusEffect, View, Whereabouts, lay_out,
    search_modules,
};
use ruthenium_mods::{JoinedServer, LocalTime, Trackpad};
use ruthenium_protocol::text::Lang;
use ruthenium_render::Renderer;
use ruthenium_sim::input::Key;
use ruthenium_sim::keybinds::{Action, key_display};
use ruthenium_ui::modern::{
    Arrange, ControlSpec, Ease, GRID_SIZES, HubEvent, HubKey, HubScreen, HubSpec, HubTab,
    HudEditorBar, HudEditorButton, HudPanel, HudPanelEvent, HudPanelSpec, Key as MenuKey,
    ModuleSpec, PanelModule, SectionSpec, SettingSpec, SettingsEvent, ShapeList, SlabPreview,
    Symbol, UiScale,
};
use ruthenium_ui::scale::GuiScale;
use ruthenium_ui::text::{GlyphAtlas, TextList};

mod editor_menu;
mod profiles;
pub use profiles::profile_stem_ok;

use crate::settings::{Trouble, recover, write_over};

use super::{
    Menu, SAVE_AFTER, SCANCODE_A, SCANCODE_BACKSPACE, SCANCODE_DELETE, SCANCODE_DOWN, SCANCODE_END,
    SCANCODE_ESCAPE, SCANCODE_HOME, SCANCODE_KP_ENTER, SCANCODE_LEFT, SCANCODE_PAGE_DOWN,
    SCANCODE_PAGE_UP, SCANCODE_RETURN, SCANCODE_RIGHT, SCANCODE_SPACE, SCANCODE_TAB, SCANCODE_UP,
    Screen,
};

/// SDL scancodes: the editor's own key, undo and redo, reset, search, the grid and the
/// panel; Alt and Control.
#[cfg(test)]
const SCANCODE_RIGHT_SHIFT: u32 = 229;
const SCANCODE_R: u32 = 21;
/// Ruthenium Options' search: Ctrl+F finds it, Ctrl+A (`SCANCODE_A`, the menu's) selects
/// its words, Ctrl+V pastes. In the HUD editor Ctrl+A selects every module, Ctrl+F the
/// panel's search, G the grid and H the panel.
const SCANCODE_F: u32 = 9;
const SCANCODE_G: u32 = 10;
const SCANCODE_H: u32 = 11;
const SCANCODE_V: u32 = 25;
const SCANCODE_Y: u32 = 28;
const SCANCODE_Z: u32 = 29;
const ALT: [u32; 2] = [226, 230];
const CTRL: [u32; 2] = [224, 228];
const SHIFT: [u32; 2] = [225, 229];

/// Whether `scancode` is one of SDL's modifier keys (Left/Right Ctrl, Shift, Alt, GUI).
/// When Ruthenium Options or the HUD editor is bound to a modifier key (by default Right
/// Shift), holding it for chords like Shift+wheel or Shift+Tab must not close the window;
/// only a solo tap (press + release with no other key, wheel, click, or text) closes it.
fn is_modifier_scancode(scancode: u32) -> bool {
    (224..=231).contains(&scancode)
}

/// Measures text at [`HubScreen`]'s preview scale so module previews lay out their boxes
/// for the exact Nunito glyphs rendered on each slab.
struct PreviewMeasure<'a>(&'a ruthenium_ui::text::Fonts);

impl ruthenium_mods::Measure for PreviewMeasure<'_> {
    fn width(&self, text: &str) -> f32 {
        HubScreen::preview_measure(self.0, text)
    }
}

/// As [`PreviewMeasure`] measures, for the HUD: its words are measured every frame, and
/// shaped only when they change.
struct HudMeasure<'a>(
    &'a ruthenium_ui::text::Fonts,
    &'a ruthenium_ui::text::LineCache,
);

impl ruthenium_mods::Measure for HudMeasure<'_> {
    fn width(&self, text: &str) -> f32 {
        self.1.shape(self.0, text, HubScreen::preview_style()).width
    }
}

/// How near, in pixels, a dragged module's lines come to another's before they meet.
const SNAP_PIXELS: f32 = 8.0;
/// How much of the editor's card shows while modules are dragged, and how fast it fades.
const BAR_DRAGGED: f32 = 0.2;
const BAR_FADE_TAU: f32 = 0.06;
/// A choice of more options than this is set with a slider: its row has no room for
/// them side by side.
const SEGMENTS: usize = 4;
/// How long the local time's offset from UTC is taken to stay what it was.
const UTC_OFFSET_ASKED: std::time::Duration = std::time::Duration::from_secs(10);

/// A biome's name in words: its translation (`biome.<namespace>.<path>`), else its
/// path's last part with capitals (`dark_forest`: Dark Forest).
fn biome_name(id: &str, lang: Option<&dyn Lang>) -> String {
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    let key = format!("biome.{namespace}.{}", path.replace('/', "."));
    if let Some(name) = lang.and_then(|l| l.get(&key)) {
        return name.to_owned();
    }
    let last = path.rsplit('/').next().unwrap_or(path);
    last.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// How long the player has been on the server: from the first frame in the world of
/// session `number` (`since` keeps it), `None` before that and once another session
/// has begun.
fn playtime_frame(
    since: &mut Option<(u64, Instant)>,
    number: u64,
    in_world: bool,
    now: Instant,
) -> Option<std::time::Duration> {
    if in_world && since.is_none_or(|(known, _)| known != number) {
        *since = Some((number, now));
    }
    since
        .filter(|(known, _)| *known == number)
        .map(|(_, start)| now - start)
}

/// An effect's name as the inventory writes it (`EffectsInInventory.getEffectName`,
/// `EffectsInInventory.java:129`): its translation (`effect.minecraft.<name>`), and for
/// a level from II to X that level's (`enchantment.level.<n>`) after a space. Without a
/// translation, the name's words with capitals and the level in Roman numerals.
fn effects_name(id: i32, amplifier: i32, lang: Option<&dyn Lang>) -> String {
    let path = ruthenium_ui::hud::effect_name(id).unwrap_or("unknown");
    let mut name = lang
        .and_then(|l| l.get(&format!("effect.minecraft.{path}")))
        .map_or_else(|| biome_name(path, None), str::to_owned);
    if (1..=9).contains(&amplifier) {
        const ROMAN: [&str; 9] = ["II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"];
        let level = lang
            .and_then(|l| l.get(&format!("enchantment.level.{}", amplifier + 1)))
            .unwrap_or(ROMAN[amplifier as usize - 1]);
        name.push(' ');
        name.push_str(level);
    }
    name
}

/// Where the HUD profiles are kept under the data folder.
pub fn hud_profiles_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("config").join("profiles")
}

/// Where the default HUD profile is kept under the data folder.
#[cfg(test)]
pub fn hud_profile_path(data_dir: &Path) -> PathBuf {
    hud_profiles_dir(data_dir).join("default.toml")
}

/// See the module docs.
/// How often an open module page's preview is drawn anew.
const PREVIEW_EVERY: std::time::Duration = std::time::Duration::from_millis(250);

/// Cached non-HUD mod configuration and vanilla interface `HudParts`, refreshed only when
/// the profile, server policy, session, HUD visibility, or relevant settings change.
#[derive(Debug, Default)]
struct ModsSyncCache {
    valid: bool,
    session_number: u64,
    session_ptr: usize,
    profile_rev: u64,
    server_ptr: usize,
    hud_hidden: bool,
    reduced_debug_info: bool,
    debug_hitboxes: bool,
    text_background_bits: u32,
    nick_own: String,
    nick_renamed: String,
    any_custom_hud: bool,
    want_clock: bool,
    want_server_icon: bool,
    want_memory: Option<ruthenium_mods::MemoryWanted>,
    precise_ping: bool,
    parts_key: Option<(u32, i32)>,
    interface_parts: ruthenium_ui::hud::HudParts,
}

#[derive(Debug)]

pub(super) struct Mods {
    pub(super) profile: Profile,
    /// The profile's file (`None`: nothing is read or written).
    path: Option<PathBuf>,
    /// What the file holds (or would hold): saving is skipped when nothing changed.
    saved: Profile,
    /// What was wrong with the file, until the player is told.
    trouble: Option<Trouble>,
    /// The file is broken and a copy of it is kept: the next save goes over it.
    over_broken: bool,
    /// When the profile last changed, while that change may not be saved.
    changed: Option<Instant>,
    editor: Editor,
    /// The module whose page last had its preview drawn anew, and when.
    preview_at: Option<(usize, Instant)>,
    /// Where the last frame laid the modules out.
    layout: Layout,
    /// The editor's card and panel, while the editor is open.
    bar: Option<HudEditorBar>,
    panel: Option<HudPanel>,
    /// What the panel shows of each module (its switch, settings and words): what
    /// changes elsewhere (an undo, the right button) is shown anew. And the selection it
    /// shows.
    panel_seen: Vec<ModuleState>,
    panel_selection: Vec<usize>,
    /// The panel is to pick its side again (the selection changed, or a drag ended),
    /// once nothing is being dragged; modules were dragged or selected last frame.
    panel_follow: bool,
    panel_busy: bool,
    /// The left button went down on the panel: it goes up there too.
    panel_pressed: bool,
    /// The editor's menu, while it is open (the right button, the menu key).
    context: Option<editor_menu::EditorMenu>,
    /// How much of the card shows: it fades while modules are dragged.
    bar_fade: Ease,
    /// The GUI's size in its units, as the last frame had it.
    gui: [f32; 2],
    /// A module's words being set on a form from the editor, the module as it was: the
    /// editor comes back when the form closes, and the change is a step of its own.
    editor_text: Option<ModuleState>,
    /// Ruthenium Options, while it is open.
    hub: Option<HubScreen>,
    /// A modifier-only close binding (such as Right Shift) pressed while Ruthenium Options
    /// is open, awaiting an uninterrupted release to close it.
    hub_close_armed: Option<u32>,
    /// A modifier-only close binding pressed while the HUD editor is open, awaiting an
    /// uninterrupted release to close it.
    editor_close_armed: Option<u32>,
    /// The server policy and `reducedDebugInfo` flag that the open `hub` currently shows.
    hub_policy_seen: Option<(std::sync::Arc<ServerPolicy>, bool)>,
    /// Its key opened it from the world (not its button on the Game Menu): it closes
    /// into the world.
    hub_over_world: bool,
    /// It was opened from the title (no world): it closes back there, and Edit HUD
    /// can't be pressed. Set where it is opened, kept while a form stands over it.
    pub(super) hub_from_title: bool,
    /// Its search's words while a form over it has the screen (it comes back with them).
    hub_query: String,
    /// The window's pixel and window sizes, as the last frame had them.
    sizes: Option<((u32, u32), (u32, u32))>,
    /// Wheel notches not yet made a step of.
    wheel: f32,
    fps: Option<Fps>,
    names: KeyNames,
    /// What the server says of the modules (`ruthenium:policy`), as the session's last
    /// frame had it; nothing off away from a server.
    pub(super) server: std::sync::Arc<ServerPolicy>,
    /// The last biome the player stood in, by its id, and its name in words.
    biome: Option<(String, String)>,
    /// The Zoom module's zoom, and when the last frame was.
    zoom: ZoomState,
    zoom_at: Option<Instant>,
    /// The local time's offset from UTC (seconds), and when it was last asked.
    utc_offset: Option<(Instant, i32)>,
    /// Mouse Movement's dot, and when it was last stepped.
    trackpad: Trackpad,
    trackpad_last: Option<Instant>,
    /// The session (by its number) whose world first showed then: Playtime counts from
    /// there.
    playtime_since: Option<(u64, Instant)>,
    /// All the time on each server, kept in its file.
    playtime_book: super::playtime::PlaytimeBook,
    /// The icon of the server the player is on.
    server_icon: super::server_icon::ServerIcon,
    /// The favicons shown for profiles without an item, while Ruthenium Options is open.
    favicons: profiles::Favicons,
    /// Effects' names in words by their id and level.
    effects_names: Vec<(i32, i32, String)>,
    /// The language `effects_names` and `biome` are in.
    names_lang: Option<std::sync::Arc<std::collections::HashMap<String, String>>>,
    /// What the readouts show that is read now and then (the memory).
    readouts: super::readouts::Readouts,
    /// The name the server knows the player by (its profile's, from the login), which
    /// Nick Hider shows as another; and the one the server's player list renamed it to
    /// since, if any (empty: none).
    nick_own: String,
    nick_renamed: String,
    /// The folder the profiles are kept in; the one in use and the one the player chose
    /// (their files' names); whether the choice is kept in the settings.
    profiles: profiles::ProfileDir,
    stem: String,
    chosen: String,
    remember: bool,
    /// The server the profile in use was last chosen for (`Some(None)`: away from one).
    server_for: Option<Option<String>>,
    /// The profiles' files, in the order Ruthenium Options shows them.
    listed: Vec<String>,
    /// The items an icon can be, named, and stacks of them to draw.
    items: Option<profiles::ItemList>,
    /// Items were handed to the renderer to draw over the menu.
    icons_sent: bool,
    /// The modules in the space look this frame: their slabs and words in window
    /// pixels, for the renderer.
    /// The space look's slabs and words: the modules', then the top layer's.
    space_shapes: [Vec<ruthenium_ui::modern::Shape>; 2],
    space_text: [TextList; 2],
    /// The space look's words as they were shaped, from one frame to the next.
    space_lines: ruthenium_ui::text::LineCache,
    /// Dirty-tracked cache of non-HUD mod styles and interface `HudParts`.
    sync_cache: ModsSyncCache,
    /// Last `(session_number, session_ptr, profile_rev, server_ptr)` for which `fov_causes`
    /// was sent to the session, avoiding locking `session.input` every frame.
    fov_causes_sent: Option<(u64, usize, u64, usize)>,
    /// Next timestamp at which `playtime_book.frame` should run when no custom HUD is enabled.
    playtime_poll_at: Option<Instant>,
}

impl Mods {
    /// The default profile, kept nowhere.
    pub(super) fn new() -> Mods {
        Mods {
            profile: Profile::default(),
            path: None,
            saved: Profile::default(),
            trouble: None,
            over_broken: false,
            changed: None,
            editor: Editor::new(),
            preview_at: None,
            layout: Layout::default(),
            bar: None,
            panel: None,
            panel_seen: Vec::new(),
            panel_selection: Vec::new(),
            panel_follow: false,
            panel_busy: false,
            panel_pressed: false,
            context: None,
            bar_fade: Ease { value: 1.0 },
            gui: [1.0, 1.0],
            editor_text: None,
            hub: None,
            hub_close_armed: None,
            editor_close_armed: None,
            hub_policy_seen: None,
            hub_over_world: false,
            hub_from_title: false,
            hub_query: String::new(),
            sizes: None,
            wheel: 0.0,
            fps: None,
            names: KeyNames::default(),
            server: Default::default(),
            biome: None,
            zoom: ZoomState::default(),
            zoom_at: None,
            utc_offset: None,
            trackpad: Trackpad::new(),
            trackpad_last: None,
            playtime_since: None,
            playtime_book: super::playtime::PlaytimeBook::default(),
            server_icon: super::server_icon::ServerIcon::default(),
            favicons: profiles::Favicons::default(),
            effects_names: Vec::new(),
            space_shapes: [Vec::new(), Vec::new()],
            space_text: [TextList::new(), TextList::new()],
            space_lines: ruthenium_ui::text::LineCache::new(),
            sync_cache: ModsSyncCache::default(),
            fov_causes_sent: None,
            playtime_poll_at: None,
            names_lang: None,
            readouts: super::readouts::Readouts::default(),
            nick_own: String::new(),
            nick_renamed: String::new(),
            profiles: profiles::ProfileDir::default(),
            stem: ruthenium_mods::profile::DEFAULT_STEM.into(),
            chosen: ruthenium_mods::profile::DEFAULT_STEM.into(),
            remember: false,
            server_for: None,
            listed: Vec::new(),
            items: None,
            icons_sent: false,
        }
    }

    /// The server knows the player by `name` (`LoginFinished`'s profile): the name Nick
    /// Hider hides.
    pub(super) fn nick_logged_in(&mut self, name: String) {
        self.nick_own = name;
        self.nick_renamed.clear();
    }

    /// The server's player list renamed the player to `name`: Nick Hider hides that one
    /// as well.
    pub(super) fn nick_renamed(&mut self, name: String) {
        self.nick_renamed = name;
    }

    /// Biomes and effects are named in `lang` from now on: another one (chosen, or a
    /// server's packs') has them named again.
    fn name_in(&mut self, lang: Option<std::sync::Arc<std::collections::HashMap<String, String>>>) {
        let same = match (&lang, &self.names_lang) {
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.effects_names.clear();
            self.biome = None;
            self.names_lang = lang;
        }
    }

    /// Names the biome `id`, unless it is the one named last.
    fn name_biome(&mut self, id: &str) {
        if self.biome.as_ref().is_none_or(|(known, _)| known != id) {
            let lang = self.names_lang.as_deref().map(|l| l as &dyn Lang);
            self.biome = Some((id.to_owned(), biome_name(id, lang)));
        }
    }

    /// `text` with the player's own name in it shown as Nick Hider has it (for what the
    /// menus write themselves, such as the death screen's cause).
    pub(super) fn nick_text(&self, text: String) -> String {
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server: &self.server,
        };
        let names = [self.nick_own.as_str(), self.nick_renamed.as_str()];
        let swap = ruthenium_mods::nick_hider(&self.profile, &gate)
            .and_then(|n| ruthenium_protocol::text::nick::NickSwap::of(&names, n.name));
        match swap {
            Some(swap) => swap.apply_str(&text),
            None => text,
        }
    }

    /// Reads the profile in `path` and keeps it there. A missing file gives the default
    /// profile. A broken one is kept as `<name>_broken`, and gives what was saved before it,
    /// or else the default. A newer version's file, or one that cannot be read, is left
    /// alone: the default profile is used and not written.
    fn load(&mut self, path: Option<PathBuf>) {
        self.trouble = None;
        let mut broken = |p: &Path, why: &str| {
            let (before, trouble) = recover(p, |t| Profile::parse(t).ok());
            let then = if before.is_some() {
                "using the HUD saved before"
            } else {
                "using the default HUD"
            };
            eprintln!("[ruthenium] {}: {why}; {then}", p.display());
            self.trouble = Some(trouble);
            (before.unwrap_or_default(), true)
        };
        let (profile, keep) = match &path {
            None => (Profile::default(), false),
            Some(p) => match std::fs::read_to_string(p) {
                Ok(text) if text.trim().is_empty() => broken(p, "it is empty"),
                Ok(text) => match Profile::parse(&text) {
                    Ok(profile) => (profile, true),
                    Err(e @ ParseError::Newer(_)) => {
                        eprintln!(
                            "[ruthenium] {}: {e}; it is left as it is, and changes to the HUD \
                             are not saved",
                            p.display()
                        );
                        (Profile::default(), false)
                    }
                    Err(e) => broken(p, &e.to_string()),
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Profile::default(), true),
                // (Not text.)
                Err(e) if e.kind() == std::io::ErrorKind::InvalidData => broken(p, &e.to_string()),
                Err(e) => {
                    eprintln!(
                        "[ruthenium] could not read {}: {e}; changes to the HUD are not saved",
                        p.display()
                    );
                    (Profile::default(), false)
                }
            },
        };
        self.over_broken = matches!(self.trouble, Some(Trouble::Damaged { kept: true, .. }));
        self.path = path.filter(|_| keep);
        self.saved = profile.clone();
        self.profile = profile;
        self.changed = None;
    }

    /// What to tell the player of a damaged file, once.
    pub(super) fn take_trouble(&mut self) -> Option<(String, String)> {
        let name = self.path.as_ref()?.file_name()?.to_string_lossy();
        Some(self.trouble.take()?.told("HUD profile", &name))
    }

    /// Draws the editor's card and panel, lit where the pointer (UI units) is, with the
    /// modules' symbols' texture; both fade while modules are dragged, and the card waits
    /// while a colour picker shows. What a slider dragged on the panel changed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_hud_editor(
        &mut self,
        pointer: Option<(f32, f32)>,
        dt: f32,
        (atlas, fonts): (Option<&GlyphAtlas>, &ruthenium_ui::text::Fonts),
        symbols: Option<u32>,
        shapes: &mut ShapeList,
        text: &mut TextList,
    ) -> Option<HudPanelEvent> {
        let (Some(bar), Some(panel)) = (&mut self.bar, &mut self.panel) else {
            return None;
        };
        let busy = self.editor.dragging() || self.editor.selecting();
        let e = panel.pointer(pointer.filter(|_| !busy));
        panel.update(dt, busy, fonts);
        let faded = if busy { BAR_DRAGGED } else { 1.0 };
        self.bar_fade.step(faded, dt, BAR_FADE_TAU, BAR_FADE_TAU);
        bar.avoid((!panel.hidden()).then(|| panel.rect()), fonts);
        let hit = pointer
            .filter(|&(x, y)| !busy && !panel.covers(x, y))
            .and_then(|(x, y)| bar.hit(x, y));
        bar.states.hover(hit);
        bar.states.update(dt);
        // (Under a colour picker the card would only show through: it waits.)
        if panel.picker().is_none() {
            let from = (shapes.shapes().len(), text.quads().len());
            bar.draw(shapes, text, atlas);
            shapes.fade_from(from.0, self.bar_fade.value);
            text.fade_from(from.1, self.bar_fade.value);
        }
        panel.draw(shapes, text, atlas, symbols);
        if let Some(c) = &mut self.context {
            c.menu.pointer(pointer);
            c.menu.update(dt);
            c.menu.draw(shapes, text, atlas);
        }
        e
    }

    /// Draws Ruthenium Options, the pointer (UI units) followed, with the logo's and the
    /// symbols' textures: what a slider dragged under it changed.
    pub(super) fn draw_hub(
        &mut self,
        pointer: Option<(f32, f32)>,
        dt: f32,
        (atlas, fonts): (Option<&GlyphAtlas>, &ruthenium_ui::text::Fonts),
        (logo, symbols): (Option<u32>, Option<u32>),
        shapes: &mut ShapeList,
        text: &mut TextList,
    ) -> Option<HubEvent> {
        let hub = self.hub.as_mut()?;
        let e = hub.pointer(pointer);
        hub.update(dt);
        hub.prepare(fonts);
        hub.draw(shapes, text, atlas, logo, symbols);
        e
    }

    /// Writes the profile if it changed since it was read or last saved.
    fn save(&mut self) {
        self.changed = None;
        if self.profile == self.saved {
            return;
        }
        let Some(path) = &self.path else {
            self.saved = self.profile.clone();
            return;
        };
        match write_over(path, &self.profile.to_toml(), !self.over_broken) {
            Ok(()) => {
                self.saved = self.profile.clone();
                self.over_broken = false;
            }
            Err(e) => eprintln!("[ruthenium] could not save {}: {e}", path.display()),
        }
    }
}

/// What Ruthenium Options opens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubView {
    Modules,
    Settings,
    /// A module's settings.
    Module(usize),
    /// The Profiles tab.
    Profiles,
    /// Development: the Modules tab as it would be with eighty modules in six
    /// categories (the ones there are, and stand-ins that do nothing).
    Crowd,
}

impl HubView {
    /// `modules`, `settings`, `profiles`, `crowd`, or a module's id.
    pub fn parse(s: &str) -> Option<HubView> {
        match s {
            "modules" => Some(HubView::Modules),
            "settings" => Some(HubView::Settings),
            "profiles" => Some(HubView::Profiles),
            "crowd" => Some(HubView::Crowd),
            id => by_id(id).map(HubView::Module),
        }
    }
}

/// How the system writes times and dates, for the Clock and the Date.
fn clock_locale(l: &ruthenium_platform::ClockLocale) -> ruthenium_mods::ClockLocale<'_> {
    use ruthenium_mods::DateOrder as To;
    use ruthenium_platform::DateOrder as From;
    ruthenium_mods::ClockLocale {
        twelve_hour: l.twelve_hour,
        date_order: l.date_order.map(|o| match o {
            From::YearMonthDay => To::YearMonthDay,
            From::DayMonthYear => To::DayMonthYear,
            From::MonthDayYear => To::MonthDayYear,
        }),
        date_separator: l.date_separator,
        months: l.months.as_ref(),
        weekdays: l.weekdays.as_ref(),
    }
}

/// A module's setting as a row shows it (`text`: its words, for one that is words).
fn setting_spec(def: &ruthenium_mods::SettingDef, value: usize, text: &str) -> SettingSpec {
    let control = match def.kind {
        Kind::Switch => ControlSpec::Switch,
        Kind::Choice(options) => {
            let names = options.iter().map(|o| o.1.to_owned()).collect();
            if options.len() > SEGMENTS {
                ControlSpec::Slider(names)
            } else {
                ControlSpec::Choice(names)
            }
        }
        Kind::Slider {
            min, step, suffix, ..
        } => ControlSpec::Slider(
            (0..def.kind.values())
                .map(|k| format!("{}{suffix}", min + k as i32 * step.max(1)))
                .collect(),
        ),
        // (A swatch: the colour picker sets it.)
        Kind::Colour => ControlSpec::Colour,
        // (A button with the words on it: a form sets them.)
        Kind::Text { .. } => ControlSpec::Button {
            label: text.to_owned(),
            enabled: true,
        },
    };
    SettingSpec {
        label: def.label.into(),
        detail: def.detail.into(),
        control,
        value,
        tooltip: None,
    }
}

/// A module's settings as its pages show them: a choice the module pictures
/// ([`ruthenium_mods::HudModule::pictures`]) as tiles of its pictures, with the chosen
/// one's name for the line under its label.
fn module_setting_specs(module: &dyn HudModule, state: &ModuleState) -> Vec<SettingSpec> {
    let settings = module.settings().iter().zip(&state.values).enumerate();
    settings
        .map(|(k, (def, &value))| {
            let mut spec = setting_spec(def, value, state.text(k));
            if let (Kind::Choice(options), Some(pictures)) =
                (def.kind, module.pictures(k, &state.values))
                && pictures.len() == options.len()
            {
                if def.detail.is_empty() {
                    spec.detail = options.get(value).map_or("", |o| o.1).to_owned();
                }
                let names = options.iter().map(|o| o.1.to_owned());
                spec.control = ControlSpec::Pictures(names.zip(pictures).collect());
            }
            spec
        })
        .collect()
}

/// Whether a module has a setting it pictures (its page is made again as it changes).
fn has_pictures(module: &dyn HudModule) -> bool {
    let values: Vec<usize> = module.settings().iter().map(|s| s.default).collect();
    (0..values.len()).any(|k| module.pictures(k, &values).is_some())
}

/// The place of the grid's size `size` (GUI pixels) in [`GRID_SIZES`] (8's, for one
/// it cannot have).
fn grid_place(size: u32) -> usize {
    GRID_SIZES.iter().position(|&s| s == size).unwrap_or(1)
}

/// Development: fills `spec` up to eighty modules in six categories with stand-ins.
fn crowd(spec: &mut HubSpec) {
    for name in ["Player", "Combat", "World", "Interface"] {
        spec.categories.push(name.to_owned());
    }
    let categories = spec.categories.len();
    for k in spec.modules.len()..80 {
        spec.modules.push(ModuleSpec {
            name: format!("Module {}", k + 1),
            id: format!("stand_in_{}", k + 1),
            symbol: Symbol::ALL[k % Symbol::ALL.len()],
            preview: None,
            about: "A stand-in to see the window full".into(),
            category: k % categories,
            enabled: k % 5 == 0,
            note: (k % 17 == 0).then(|| "Not allowed on this server".to_owned()),
            settings: (0..k % 4)
                .map(|j| SettingSpec {
                    label: format!("Setting {}", j + 1),
                    detail: String::new(),
                    control: ControlSpec::Switch,
                    value: 0,
                    tooltip: None,
                })
                .collect(),
        });
    }
}

/// The rows of Ruthenium Options' Settings tab.
const EDIT_ROW: usize = 0;
const GRID_ROW: usize = 1;
const GRID_SIZE_ROW: usize = 2;
const SPACE_ROW: usize = 3;
const UPDATE_ROW: usize = 4;
const LAN_ROW: usize = 5;

/// A key's name as short as a key of the Keystrokes module has room for: mouse buttons
/// by their letters, a name of several words by its initials (`Left Shift`: `LS`,
/// `Keypad 4`: `K4`), a longer word by its first three letters.
fn short_name(key: Key, system: Option<&str>) -> String {
    match key {
        Key::Mouse(1) => return "LMB".into(),
        Key::Mouse(2) => return "MMB".into(),
        Key::Mouse(3) => return "RMB".into(),
        Key::Mouse(n) => return format!("M{n}"),
        k if k.is_unbound() => return "-".into(),
        Key::Keyboard(_) => {}
    }
    // (Where the layout has no name for a letter or a digit: the US layout's.)
    let us = match key {
        Key::Keyboard(v @ 4..=29) => Some(char::from(b'A' + (v - 4) as u8)),
        Key::Keyboard(v @ 30..=38) => Some(char::from(b'1' + (v - 30) as u8)),
        Key::Keyboard(39) => Some('0'),
        _ => None,
    };
    if let (None, Some(c)) = (system.filter(|s| !s.is_empty()), us) {
        return c.to_string();
    }
    let name = key_display(key, system, None);
    if name.chars().count() <= 3 {
        return name;
    }
    let words: Vec<&str> = name.split_whitespace().collect();
    if words.len() < 2 {
        return name.chars().take(3).collect();
    }
    words
        .iter()
        .map(|w| {
            if w.chars().all(|c| c.is_ascii_digit()) {
                (*w).to_owned()
            } else {
                w.chars().take(1).flat_map(char::to_uppercase).collect()
            }
        })
        .collect::<String>()
        .chars()
        .take(3)
        .collect()
}

impl Menu {
    /// Keeps the HUD profile in `path` (`None`: nowhere), and has what it holds.
    pub fn set_hud_profile(&mut self, path: Option<PathBuf>) {
        let m = &mut self.mods;
        m.profiles = profiles::ProfileDir::new(
            path.as_ref()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf),
        );
        let stem = path
            .as_ref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .filter(|s| profile_stem_ok(s))
            .unwrap_or(ruthenium_mods::profile::DEFAULT_STEM)
            .to_owned();
        m.stem = stem.clone();
        m.chosen = stem;
        m.remember = false;
        m.server_for = None;
        m.load(path);
    }

    /// Keeps all the time on each server in `path` (`None`: in memory only).
    pub fn set_playtime_path(&mut self, path: Option<PathBuf>) {
        self.mods.playtime_book = super::playtime::PlaytimeBook::new(path);
    }

    /// Writes the time the session has added to its server's (`end`: the session is
    /// over, and counts no more).
    pub(super) fn playtime_save(&mut self, end: bool) {
        let m = &mut self.mods;
        let Some(session) = m.playtime_book.session() else {
            return;
        };
        let played = m
            .playtime_since
            .filter(|(known, _)| *known == session)
            .map(|(_, start)| start.elapsed());
        if end {
            m.playtime_book.end(played);
        } else if let Some(played) = played {
            m.playtime_book.save(played);
        }
    }

    /// Waits until the time played is written: the client closes.
    pub(super) fn playtime_finish(&mut self) {
        self.mods.playtime_book.finish();
    }

    /// The frame rate over the last second or so, for the modules that show it.
    pub fn set_fps(&mut self, average: f32, low_1: f32) {
        self.mods.fps = Some(Fps { average, low_1 });
    }

    /// Whether any HUD module or open screen currently wants 1 Hz live FPS statistics.
    pub fn wants_fps(&self) -> bool {
        if matches!(self.screen, Screen::HudEditor | Screen::Hub) {
            return true;
        }
        static FPS_INDEX: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
        let idx = *FPS_INDEX.get_or_init(|| ruthenium_mods::module::by_id("fps"));
        idx.is_some_and(|i| self.mods.profile.state(i).enabled)
    }

    /// The modules that change the camera, every frame before the world's turn: the Zoom
    /// module follows its key (held in the world, with no screen open) and has the mouse
    /// turn as it zooms; the FOV Changer's shares of the causes go to the game thread.
    pub(super) fn zoom_frame(&mut self, in_world: bool, now: Instant) {
        let seconds = self
            .mods
            .zoom_at
            .replace(now)
            .map_or(0.0, |t| (now - t).as_secs_f32());
        let m = &mut self.mods;
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server: &m.server,
        };
        let held = in_world && self.game.zoom_held();
        m.zoom
            .frame(held, view_mods::zoom_config(&m.profile, &gate), seconds);
        self.game
            .zoom_set_turn(m.zoom.turn_scale(), m.zoom.cinematic());
        if let Some(s) = &self.session {
            let key = (
                self.packs.session_number,
                std::ptr::from_ref(s) as usize,
                m.profile.revision(),
                std::sync::Arc::as_ptr(&m.server) as usize,
            );
            if m.fov_causes_sent != Some(key) {
                let causes = view_mods::fov_change(&m.profile, &gate).map(|c| {
                    ruthenium_sim::fov::FovCauses {
                        flying: c.shares.flying,
                        sprint: c.shares.sprint,
                        speed: c.shares.speed,
                        bow: c.shares.bow,
                        spyglass: c.shares.spyglass,
                    }
                });
                s.fov_set_causes(causes);
                m.fov_causes_sent = Some(key);
            }
        } else {
            m.fov_causes_sent = None;
        }
    }

    /// The wheel in the world: the Zoom module's while its key is held (if it takes the
    /// wheel), else the hotbar's. True if the zoom took it.
    pub(super) fn zoom_wheel(&mut self, notches: f32) -> bool {
        self.mods.zoom.wheel(notches)
    }

    /// The field of view the camera starts from, in degrees: the FOV Changer's own,
    /// else the game's FOV option.
    pub(super) fn fov_degrees(&self) -> f32 {
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server: &self.mods.server,
        };
        view_mods::fov_change(&self.mods.profile, &gate)
            .and_then(|c| c.degrees)
            .unwrap_or(self.settings.settings.game.fov) as f32
    }

    /// What the field of view is divided by for the Zoom module (1: not zoomed).
    pub(super) fn zoom_divisor(&self) -> f32 {
        self.mods.zoom.divisor()
    }

    /// Saves the HUD profile if it changed.
    pub(super) fn mods_save(&mut self) {
        self.mods.save();
    }

    /// The window lost the focus: a module held goes back where it was picked up.
    pub(super) fn mods_cancel(&mut self) {
        let m = &mut self.mods;
        m.hub_close_armed = None;
        m.editor_close_armed = None;
        m.editor.cancel(&mut m.profile);
        if let Some(bar) = &mut m.bar {
            bar.states.cancel();
        }
        if let Some(panel) = &mut m.panel {
            panel.cancel();
        }
        m.panel_pressed = false;
        if let Some(hub) = &mut m.hub {
            hub.cancel();
        }
    }

    /// The window's size changed: the editor's card and Ruthenium Options are laid out
    /// again.
    pub(super) fn mods_layout(&mut self) {
        let Some(scale) = self.scale else { return };
        if let Some(bar) = &mut self.mods.bar {
            bar.layout(scale, &self.fonts);
        }
        if let Some(panel) = &mut self.mods.panel {
            panel.layout(scale, &self.fonts);
            self.mods.panel_follow = true;
        }
        if let Some(hub) = &mut self.mods.hub {
            hub.layout(scale, &self.fonts);
        }
    }

    /// Reduced motion was turned on or off.
    pub(super) fn mods_motion(&mut self, still: bool) {
        if let Some(bar) = &mut self.mods.bar {
            bar.states.set_reduce_motion(still);
        }
        if let Some(panel) = &mut self.mods.panel {
            panel.set_reduce_motion(still);
        }
        if let Some(hub) = &mut self.mods.hub {
            hub.set_reduce_motion(still);
        }
    }

    /// The bindings changed, or what the keyboard's layout calls its keys: the names the
    /// Keystrokes module shows follow.
    pub(super) fn mods_keys_changed(&mut self) {
        let binds = self.binds();
        let name = |a: Action| {
            let key = binds.get(a);
            let system = match key {
                Key::Keyboard(v) => self.keys.system_name(v),
                Key::Mouse(_) => None,
            };
            short_name(key, system.as_deref())
        };
        let names = KeyNames {
            forward: name(Action::Forward),
            left: name(Action::Left),
            back: name(Action::Back),
            right: name(Action::Right),
            attack: name(Action::Attack),
            use_item: name(Action::Use),
        };
        self.mods.names = names;
    }

    /// Whether the current session's server has `reducedDebugInfo` enabled.
    fn reduced_debug_info(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.scene().frame().is_some_and(|f| f.hud.reduced_debug_info))
    }

    /// The open module's page shows its preview live: drawn anew as the page opens and
    /// then [`PREVIEW_EVERY`] (what it shows, a frame rate, worn armour, changes while
    /// the window is open).
    pub(super) fn refresh_open_preview(&mut self) {
        let Some(m) = self.mods.hub.as_ref().and_then(HubScreen::shown_module) else {
            self.mods.preview_at = None;
            return;
        };
        let now = Instant::now();
        if self
            .mods
            .preview_at
            .is_some_and(|(at_m, at)| at_m == m && now.duration_since(at) < PREVIEW_EVERY)
        {
            return;
        }
        self.mods.preview_at = Some((m, now));
        let preview = self.module_preview(m);
        if let Some(hub) = &mut self.mods.hub {
            hub.set_module_preview(m, preview, &self.fonts);
        }
    }

    /// Builds a module page's preview for HUD module `i` using live context where
    /// available and sample data (`HudCtx::preview`) otherwise. Non-HUD modules return `None`.
    pub(super) fn module_preview(&self, i: usize) -> Option<SlabPreview> {
        let module = *MODULES.get(i)?;
        if !module.on_hud() {
            return None;
        }
        let state = self.mods.profile.state(i);
        let frame = self.session.as_ref().and_then(|s| s.scene().frame());
        let local = ruthenium_platform::local_now();
        let clock = local.map(|t| LocalTime {
            year: t.year,
            month: t.month,
            day: t.day,
            weekday: t.weekday,
            hour: t.hour,
            minute: t.minute,
            second: t.second,
        });
        let utc_offset = self
            .mods
            .utc_offset
            .map_or_else(|| local.map_or(0, |t| t.utc_offset), |(_, o)| o);
        let joined = (!self.leaving && !self.server_address.is_empty()).then_some(JoinedServer {
            name: &self.server_name,
            address: &self.server_address,
        });
        let biome = frame.as_ref().and_then(|f| {
            let id = f.hud.biome?;
            Some(f.environment.biomes.get(usize::from(id))?.id.as_str())
        });
        let place = frame.as_ref().map(|f| Whereabouts {
            position: f.player.position,
            yaw: f.player.y_rot,
            biome: biome.and(self.mods.biome.as_ref().map(|(_, name)| name.as_str())),
        });
        let effects: Vec<StatusEffect<'_>> = frame.as_ref().map_or_else(Vec::new, |f| {
            f.hud
                .effects
                .iter()
                .map(|&effect| StatusEffect {
                    effect,
                    name: self
                        .mods
                        .effects_names
                        .iter()
                        .find(|(id, amp, _)| (*id, *amp) == (effect.id, effect.amplifier))
                        .map_or("", |(.., n)| n.as_str()),
                })
                .collect()
        });
        let equipment = frame.as_ref().map(|f| {
            let h = &f.hud;
            let selected = usize::try_from(h.selected).unwrap_or(0).min(8);
            Equipment {
                armour: [&h.armour[0], &h.armour[1], &h.armour[2], &h.armour[3]],
                hands: [&h.slots[selected], &h.slots[ruthenium_sim::hud::OFF_HAND]],
                held_counts: h.held_counts,
            }
        });
        let keys = self.game.mod_keys();
        let toggles = frame.as_ref().map(|f| {
            let (sprint_toggle, sneak_toggle) = self.game.toggle_modes();
            ruthenium_mods::ToggleState {
                sprint_toggle,
                sneak_toggle,
                sprint_active: keys.sprint,
                sneak_active: keys.sneak,
                sprinting: f.player.sprinting,
                sneaking: f.player.pose == ruthenium_sim::player::Pose::Crouching,
                flying: f.player.flying,
            }
        });
        let playtime = self
            .mods
            .playtime_since
            .filter(|(known, _)| *known == self.packs.session_number)
            .map(|(_, start)| start.elapsed());
        let cx = HudCtx {
            fps: self.mods.fps,
            ping: frame.as_ref().and_then(|f| f.hud.ping),
            keys,
            key_names: &self.mods.names,
            place,
            zoom: self.mods.zoom.shown(),
            clock,
            clock_locale: clock_locale(ruthenium_platform::clock_locale()),
            joined,
            playtime,
            playtime_all: None,
            server_icon: None,
            // Leave trackpad None so Mouse Movement always displays its sample dot & trail.
            trackpad: None,
            effects: &effects,
            tick_rate: frame.as_ref().map_or(20.0, |f| f.hud.tick_rate),
            partial_tick: 0.0,
            equipment,
            cooldowns: frame
                .as_ref()
                .map_or(&[][..], |f| f.hud.active_cooldowns.as_slice()),
            kit: frame.as_ref().map(|f| f.hud.kit.as_slice()),
            toggles,
            nourishment: frame
                .as_ref()
                .filter(|f| f.hud.survival && !f.hud.vehicle_hearts)
                .map(|f| ruthenium_mods::Nourishment {
                    food: f.hud.food,
                    saturation: f.hud.saturation,
                }),
            hits: frame.as_ref().map(|f| ruthenium_mods::Hits {
                log: f.hud.hits,
                ticks: f.hud.ticks,
            }),
            preview: true,
            // Default PartsShown so interface modules always render their sample sketches.
            hud_parts: Default::default(),
            utc_offset,
            memory: None,
            tps: frame.as_ref().map(|f| f.hud.tps),
            precise_ping: frame.as_ref().and_then(|f| f.hud.precise_ping),
            packs: (!self.leaving && self.session.is_some())
                .then_some(self.packs.readout_names.as_slice()),
            local_packs: if self.leaving {
                &[]
            } else {
                self.packs.readout_local.as_slice()
            },
        };
        let mut out = ruthenium_ui::hud::HudExtras::new();
        let size = ruthenium_mods::draw_preview(
            module,
            &cx,
            &state.values,
            &PreviewMeasure(&self.fonts),
            self.settings.settings.mods_space,
            &mut out,
        )?;
        SlabPreview::from_extras(size, &out)
    }

    /// Recomputes every module's policy note and updates the open Ruthenium Options window
    /// in place without resetting scrolling, active tab, search query, or row focus.
    fn refresh_hub_notes(&mut self, reduced_debug_info: bool) {
        if self.mods.hub.is_none() {
            return;
        }
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info,
            server: &self.mods.server,
        };
        let notes: Vec<Option<String>> = MODULES
            .iter()
            .enumerate()
            .map(|(i, module)| {
                let state = self.mods.profile.state(i);
                ruthenium_mods::module_note(*module, &state.values, &gate)
            })
            .collect();
        if let Some(hub) = &mut self.mods.hub {
            hub.set_module_notes(&notes, &self.fonts);
        }
        self.mods.hub_policy_seen = Some((self.mods.server.clone(), reduced_debug_info));
    }

    /// Live-updates the open Ruthenium Options window whenever the server policy or
    /// `reducedDebugInfo` changes.
    pub(super) fn sync_hub_policy(&mut self) {
        if self.mods.hub.is_none() {
            return;
        }
        let reduced_debug_info = self.reduced_debug_info();
        let same = self.mods.hub_policy_seen.as_ref().is_some_and(|(s, r)| {
            std::sync::Arc::ptr_eq(s, &self.mods.server) && *r == reduced_debug_info
        });
        if !same {
            self.refresh_hub_notes(reduced_debug_info);
        }
    }

    /// What Ruthenium Options shows: every module under its category, as the profile
    /// has it and with what keeps it hidden on this server; the settings that are not
    /// a module's; and what this is.
    pub(super) fn hub_spec(&self) -> HubSpec {
        let reduced_debug_info = self.reduced_debug_info();
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info,
            server: &self.mods.server,
        };
        let modules = MODULES
            .iter()
            .enumerate()
            .map(|(i, module)| {
                let state = self.mods.profile.state(i);
                let category = module.category();
                ModuleSpec {
                    name: module.name().into(),
                    id: module.id().into(),
                    symbol: module.symbol(),
                    preview: self.module_preview(i),
                    about: module.about().into(),
                    category: Category::ALL
                        .iter()
                        .position(|c| *c == category)
                        .unwrap_or(0),
                    enabled: state.enabled,
                    note: ruthenium_mods::module_note(*module, &state.values, &gate),
                    settings: module_setting_specs(*module, state),
                }
            })
            .collect();
        let kept = match self.mods.profiles.dir() {
            Some(dir) if self.mods.path.is_some() => dir.display().to_string(),
            _ => "Not kept in files: they last until Ruthenium closes".to_owned(),
        };
        let (profiles, _) = self.profile_specs();
        let grid_options = self.settings.settings.hud_editor;
        let mut hud_settings = vec![SettingSpec {
            label: "HUD Editor".into(),
            detail: "Move and resize what the modules show".into(),
            control: ControlSpec::Button {
                label: "Edit HUD".into(),
                enabled: !self.mods.hub_from_title,
            },
            value: 0,
            tooltip: None,
        }];
        hud_settings.extend(ruthenium_ui::modern::hud_panel::grid_setting_specs(
            grid_options.grid,
            grid_place(grid_options.grid_size),
        ));
        hud_settings.push(SettingSpec {
            label: "Space Style".into(),
            detail: "Modules on dark glass in Ruthenium's font; each can opt out".into(),
            control: ControlSpec::Switch,
            value: usize::from(self.settings.settings.mods_space),
            tooltip: None,
        });
        HubSpec {
            categories: Category::ALL.iter().map(|c| c.name().to_owned()).collect(),
            modules,
            colour_presets: ruthenium_mods::colour::PRESETS
                .iter()
                .map(|&(name, c)| (name.to_owned(), c))
                .collect(),
            recent_colours: self.settings.settings.recent_colours.clone(),
            profiles,
            profiles_kept: self.mods.profiles.kept() && self.mods.path.is_some(),
            items: self
                .mods
                .items
                .as_ref()
                .map(|i| i.list.clone())
                .unwrap_or_default(),
            held_item: self.held_item(),
            settings: vec![
                SectionSpec {
                    title: "HUD".into(),
                    settings: hud_settings,
                },
                SectionSpec {
                    title: "Updates".into(),
                    settings: vec![SettingSpec {
                        label: "Update on Restart".into(),
                        detail: "Install a downloaded version the next time Ruthenium starts"
                            .into(),
                        control: ControlSpec::Switch,
                        value: usize::from(self.settings.settings.update_on_restart),
                        tooltip: None,
                    }],
                },
                SectionSpec {
                    title: "Multiplayer".into(),
                    settings: vec![SettingSpec {
                        label: "Look for LAN Games".into(),
                        detail: "Show games open to your local network in the server list".into(),
                        control: ControlSpec::Switch,
                        value: usize::from(self.settings.settings.look_for_lan),
                        tooltip: None,
                    }],
                },
            ],
            footer: vec![
                format!(
                    "Ruthenium {} \u{b7} HUD profiles: {kept}",
                    env!("CARGO_PKG_VERSION")
                ),
                crate::DISCLAIMER.into(),
            ],
        }
    }

    /// How the Crosshair module has the crosshair drawn (`None`: as the game draws it).
    pub(super) fn crosshair_style(&self) -> Option<ruthenium_ui::hud::CrosshairStyle> {
        let gate = Gate {
            hud_hidden: !self.hud,
            reduced_debug_info: false,
            server: &self.mods.server,
        };
        ruthenium_mods::crosshair_style(&self.mods.profile, &gate)
    }

    /// How the Saturation module marks the food row (`None`: the game's row as it is).
    pub(super) fn saturation_style(&self) -> Option<ruthenium_ui::hud::SaturationStyle> {
        let gate = Gate {
            hud_hidden: !self.hud,
            reduced_debug_info: false,
            server: &self.mods.server,
        };
        ruthenium_mods::saturation_style(&self.mods.profile, &gate)
    }

    /// How the Container Preview module shows what container items hold in their
    /// tooltips (`None`: as the game does).
    pub(super) fn container_preview_style(
        &self,
    ) -> Option<ruthenium_ui::hud::ContainerPreviewStyle> {
        let gate = Gate {
            hud_hidden: !self.hud,
            reduced_debug_info: false,
            server: &self.mods.server,
        };
        ruthenium_mods::container_preview_style(&self.mods.profile, &gate, self.shift_held())
    }

    /// How the Hit Indicator module marks the player's hits (`None`: it is off).
    pub(super) fn hit_marker_style(&self) -> Option<ruthenium_ui::hud::HitMarkerStyle> {
        let gate = Gate {
            hud_hidden: !self.hud,
            reduced_debug_info: false,
            server: &self.mods.server,
        };
        ruthenium_mods::hit_marker_style(&self.mods.profile, &gate)
    }

    /// Opens Ruthenium Options over the world, from where its key was pressed: the keys
    /// are let go and the mouse is free, and it closes into the world again.
    pub(super) fn open_hub_over_world(&mut self, scale: UiScale) {
        self.game.release(self.session.as_ref());
        if let Some(s) = &self.session {
            s.pause();
        }
        self.pause = None;
        self.mods.hub_from_title = false;
        self.open_hub(scale, HubView::Modules);
        self.mods.hub_over_world = true;
    }

    /// Opens Ruthenium Options over the title, from its button or its key.
    pub(super) fn open_hub_from_title(&mut self, scale: UiScale) {
        self.mods.hub_from_title = true;
        self.open_hub(scale, HubView::Modules);
    }

    /// Opens Ruthenium Options over the Game Menu.
    pub(super) fn open_hub(&mut self, scale: UiScale, view: HubView) {
        self.ensure_items();
        self.mods.listed = self.profile_specs().1;
        self.want_favicons();
        let mut spec = self.hub_spec();
        if view == HubView::Crowd {
            crowd(&mut spec);
        }
        let mut hub = HubScreen::new(scale, &self.fonts, spec);
        hub.set_module_conditions(ruthenium_mods::module_conditions());
        hub.set_reduce_motion(self.settings.settings.reduce_motion);
        // (Out of a world there is no HUD to edit.)
        hub.set_edit_hud(!self.mods.hub_from_title);
        match view {
            HubView::Modules | HubView::Crowd => {}
            HubView::Settings => hub.show_tab(HubTab::Settings),
            HubView::Module(m) => hub.open_module(Some(m), &self.fonts),
            HubView::Profiles => hub.show_tab(HubTab::Profiles),
        }
        let reduced_debug_info = self.reduced_debug_info();
        self.transition.change_screen();
        self.mods.hub = Some(hub);
        self.mods.hub_close_armed = None;
        self.mods.hub_policy_seen = Some((self.mods.server.clone(), reduced_debug_info));
        self.mods.hub_over_world = false;
        self.screen = Screen::Hub;
    }

    /// Ruthenium Options closes: into the world if its key opened it there, back to the
    /// title out of a session, else back to the Game Menu.
    fn close_hub(&mut self) {
        if self.mods.hub_over_world {
            self.enter_game();
            return;
        }
        self.hub_gone();
        self.transition.change_screen();
        self.screen = if self.mods.hub_from_title {
            Screen::Title
        } else {
            Screen::Paused
        };
    }

    /// Ruthenium Options is put away (it closed, or another screen took its place), and
    /// the profile saved.
    pub(super) fn hub_gone(&mut self) {
        self.mods.hub_close_armed = None;
        self.mods.hub_policy_seen = None;
        // (A colour picker open as it goes: its colour counts as picked.)
        let used = self.mods.hub.as_mut().and_then(HubScreen::close_picker);
        if let Some(HubEvent::ColourUsed(c)) = used {
            self.colour_used(c);
        }
        if self.mods.hub.take().is_some() {
            self.mods.save();
        }
    }

    /// The client quits: a colour picker still open (on Ruthenium Options or the HUD
    /// editor's panel) counts as picked, as when its window goes.
    pub(super) fn mods_pickers_quit(&mut self) {
        let hub = self.mods.hub.as_mut().and_then(HubScreen::close_picker);
        if let Some(HubEvent::ColourUsed(c)) = hub {
            self.colour_used(c);
        }
        let panel = self.mods.panel.as_mut().and_then(HudPanel::close_picker);
        if let Some(HudPanelEvent::ColourUsed(c)) = panel {
            self.colour_used(c);
        }
    }

    /// A colour was picked: first among the colours picked last, in the client's
    /// settings.
    fn colour_used(&mut self, colour: u32) {
        ruthenium_ui::modern::colour_picker::remember(
            &mut self.settings.settings.recent_colours,
            colour,
        );
        self.settings.save();
    }

    /// What the player did on Ruthenium Options.
    pub(super) fn hub_event(&mut self, e: HubEvent) {
        match e {
            // (The crowd's stand-ins are no modules.)
            HubEvent::Enabled { module, .. } | HubEvent::ModuleSetting { module, .. }
                if module >= MODULES.len() => {}
            HubEvent::Enabled { module, on } => {
                self.mods.profile.state_mut(module).enabled = on;
                self.mods.changed = Some(Instant::now());
            }
            HubEvent::ModuleSetting {
                module,
                setting,
                value,
            } => {
                let Some(def) = MODULES[module].settings().get(setting) else {
                    return;
                };
                let value = value.min(def.kind.values().saturating_sub(1));
                self.mods.profile.state_mut(module).values[setting] = value;
                self.mods.changed = Some(Instant::now());
                let preview = self.module_preview(module);
                // (Its pictures are of its settings as they are now, and the chosen one
                // names itself.)
                let pictured = has_pictures(MODULES[module]);
                let state = self.mods.profile.state(module);
                let settings = pictured.then(|| module_setting_specs(MODULES[module], state));
                if let Some(hub) = &mut self.mods.hub {
                    hub.set_module_preview(module, preview, &self.fonts);
                    if let Some(settings) = settings {
                        hub.set_module_settings(module, settings, &self.fonts);
                    }
                }
                let reduced_debug_info = self.reduced_debug_info();
                self.refresh_hub_notes(reduced_debug_info);
            }
            HubEvent::EditHud | HubEvent::Setting(SettingsEvent::Pressed { setting: EDIT_ROW })
                if !self.mods.hub_from_title =>
            {
                self.open_hud_editor();
            }
            HubEvent::EditHud => {}
            HubEvent::ColourUsed(c) => self.colour_used(c),
            HubEvent::Setting(SettingsEvent::Changed {
                setting: GRID_ROW,
                value,
            }) => self.hud_editor_grid(Some(value != 0), None),
            HubEvent::Setting(SettingsEvent::Changed {
                setting: GRID_SIZE_ROW,
                value,
            }) => self.hud_editor_grid(None, Some(value)),
            HubEvent::Setting(SettingsEvent::Changed {
                setting: SPACE_ROW,
                value,
            }) => self.mods_space_set(value != 0),
            HubEvent::Setting(SettingsEvent::Changed {
                setting: UPDATE_ROW,
                value,
            }) => {
                self.settings.settings.update_on_restart = value != 0;
                self.settings.save();
            }
            HubEvent::Setting(SettingsEvent::Changed {
                setting: LAN_ROW,
                value,
            }) => self.look_for_lan(value != 0),
            HubEvent::Setting(_) | HubEvent::Turned => {}
            HubEvent::Done => self.close_hub(),
            HubEvent::ModulePressed { module, setting } => self.mod_text_open(module, setting),
            HubEvent::ResetModule(module) if module < MODULES.len() => {
                if self.mods.profile.reset_settings(module) {
                    self.mods.changed = Some(Instant::now());
                }
                let state = self.mods.profile.state(module);
                let settings = module_setting_specs(MODULES[module], state);
                let preview = self.module_preview(module);
                if let Some(hub) = &mut self.mods.hub {
                    hub.set_module_settings(module, settings, &self.fonts);
                    hub.set_module_preview(module, preview, &self.fonts);
                }
                let reduced_debug_info = self.reduced_debug_info();
                self.refresh_hub_notes(reduced_debug_info);
            }
            HubEvent::ResetModule(_) => {}
            HubEvent::Profile(a) => self.profile_action(a),
        }
    }

    /// A key went down or up on Ruthenium Options (`nav`: what Tab makes of it; `shift`
    /// and `shortcut`: those keys are held, for the search field).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn hub_key(
        &mut self,
        scancode: u32,
        down: bool,
        repeat: bool,
        nav: Option<MenuKey>,
        shift: bool,
        shortcut: bool,
        clipboard: &dyn super::Clipboard,
    ) {
        // Its own key closes it, whatever shows in it. When bound to a modifier key
        // (Right Shift by default), arm on down and close on release only if no other
        // key, wheel, click, or text arrived in between — so Right Shift+wheel,
        // Right Shift+Tab, and uppercase typing keep the window open.
        if self.options_key(scancode) {
            if is_modifier_scancode(scancode) {
                if down && !repeat {
                    self.mods.hub_close_armed = Some(scancode);
                } else if !down && self.mods.hub_close_armed.take() == Some(scancode) {
                    self.close_hub();
                }
            } else if down && !repeat {
                self.close_hub();
            }
            return;
        }
        if down {
            self.mods.hub_close_armed = None;
        }
        // (A script's keys come without the shortcut flag: Control held counts too.)
        let shortcut = shortcut || self.held_any(&CTRL);
        let Some(hub) = &mut self.mods.hub else {
            return;
        };
        match scancode {
            SCANCODE_F if shortcut => {
                if down {
                    hub.find(&self.fonts);
                }
                return;
            }
            SCANCODE_A if shortcut && hub.editing_value() => {
                if down {
                    hub.select_all_value(&self.fonts);
                }
                return;
            }
            SCANCODE_A if shortcut && hub.searching() => {
                if down {
                    hub.find(&self.fonts);
                }
                return;
            }
            SCANCODE_V if shortcut && hub.typing() => {
                if down && let Some(text) = clipboard.get() {
                    let line = text.lines().next().unwrap_or_default().to_owned();
                    hub.text_input(&line, &self.fonts);
                }
                return;
            }
            // (Space types a space into a search or a value: its text comes on its own.)
            SCANCODE_SPACE if hub.typing() => return,
            _ => {}
        }
        let key = match scancode {
            SCANCODE_ESCAPE if !repeat => HubKey::Back,
            SCANCODE_LEFT => HubKey::Left,
            SCANCODE_RIGHT => HubKey::Right,
            SCANCODE_UP => HubKey::Up,
            SCANCODE_DOWN => HubKey::Down,
            SCANCODE_PAGE_UP => HubKey::TabLeft,
            SCANCODE_PAGE_DOWN => HubKey::TabRight,
            SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => HubKey::Activate,
            SCANCODE_BACKSPACE => HubKey::Erase,
            SCANCODE_DELETE => HubKey::Delete,
            SCANCODE_HOME => HubKey::Home,
            SCANCODE_END => HubKey::End,
            _ => match nav {
                Some(MenuKey::Next) => HubKey::Next,
                Some(MenuKey::Previous) => HubKey::Previous,
                _ => return,
            },
        };
        let Some(hub) = &mut self.mods.hub else {
            return;
        };
        if let Some(e) = hub.key_with(key, down, (shift, shortcut), &self.fonts) {
            self.hub_event(e);
        }
    }

    /// The left button went down or up on Ruthenium Options, the pointer at `(ux, uy)`
    /// in UI units.
    pub(super) fn hub_button(&mut self, down: bool, ux: f32, uy: f32) {
        self.mods.hub_close_armed = None;
        let shift = self.held_any(&SHIFT);
        let Some(hub) = &mut self.mods.hub else {
            return;
        };
        let e = if down {
            hub.mouse_down_with(ux, uy, shift)
        } else {
            hub.mouse_up(ux, uy, &self.fonts)
        };
        if let Some(e) = e {
            if !down {
                self.clicks += 1;
            }
            self.hub_event(e);
        }
    }

    /// Another mouse button went down or up on Ruthenium Options: cancels a pending
    /// modifier-only close tap (e.g. Right Shift + right-click).
    pub(super) fn hub_other_button(&mut self) {
        self.mods.hub_close_armed = None;
    }

    /// Typed text on Ruthenium Options: for a picker's field or the search.
    pub(super) fn hub_text(&mut self, text: &str) {
        self.mods.hub_close_armed = None;
        let e = self
            .mods
            .hub
            .as_mut()
            .and_then(|h| h.text_input(text, &self.fonts));
        if let Some(e) = e {
            self.hub_event(e);
        }
    }

    /// Whether Ruthenium Options wants typed text (a picker's field, the search, or the
    /// lanes, where typing starts a search).
    pub(super) fn hub_wants_text(&self) -> bool {
        matches!(self.screen, Screen::Hub)
            && self.mods.hub.as_ref().is_some_and(HubScreen::wants_text)
    }

    /// The wheel on Ruthenium Options: `notches` up, `sideways` to the right.
    pub(super) fn hub_wheel(&mut self, notches: f32, sideways: f32) {
        self.mods.hub_close_armed = None;
        let shift = self.held_any(&SHIFT);
        if let Some(hub) = &mut self.mods.hub {
            hub.wheel(notches, sideways, shift);
        }
    }

    /// Whether `scancode` is Ruthenium Options' key: its binding (Right Shift at
    /// first), while none of the game's own bindings is on that key too.
    pub(super) fn options_key(&self, scancode: u32) -> bool {
        self.ruthenium_key(Action::RutheniumOptions, scancode)
    }

    /// Whether `scancode` is the HUD editor's key, likewise (none at first).
    pub(super) fn hud_editor_key_is(&self, scancode: u32) -> bool {
        self.ruthenium_key(Action::HudEditor, scancode)
    }

    /// Whether `scancode` is one of Ruthenium's own keys, `action`'s, and none of the
    /// game's is on it: that key is the game's then. (The debug keys' own count only
    /// with F3 held: they leave it free.)
    fn ruthenium_key(&self, action: Action, scancode: u32) -> bool {
        use ruthenium_sim::keybinds::Category;
        let key = Key::scancode(scancode);
        let binds = self.binds();
        let games = |a: &Action| match a.category() {
            Category::Ruthenium => false,
            Category::Debug => matches!(a, Action::DebugOverlay | Action::DebugModifier),
            _ => true,
        };
        binds.get(action) == key && !binds.on(key).any(|a| games(&a))
    }

    /// Opens the HUD editor over the world: the keys are let go and the mouse is free.
    pub(super) fn open_hud_editor(&mut self) {
        let Some(scale) = self.scale else { return };
        self.hub_gone();
        self.pause = None;
        self.game.release(self.session.as_ref());
        let still = self.settings.settings.reduce_motion;
        let mut bar = HudEditorBar::new(scale, &self.fonts);
        bar.states.set_reduce_motion(still);
        self.mods.bar = Some(bar);
        self.mods.editor = Editor::new();
        let options = self.settings.settings.hud_editor;
        self.mods
            .editor
            .set_grid(options.grid.then_some(options.grid_size as f32));
        let spec = HudPanelSpec {
            modules: (0..MODULES.len())
                .map(|i| self.hud_editor_module(i))
                .collect(),
            colour_presets: ruthenium_mods::colour::PRESETS
                .iter()
                .map(|&(name, c)| (name.to_owned(), c))
                .collect(),
            recent_colours: self.settings.settings.recent_colours.clone(),
            grid: options.grid,
            grid_size: grid_place(options.grid_size),
        };
        let mut panel = HudPanel::new(scale, &self.fonts, spec, !options.panel);
        panel.set_module_conditions(ruthenium_mods::module_conditions());
        panel.set_reduce_motion(still);
        let m = &mut self.mods;
        m.panel = Some(panel);
        m.panel_seen = (0..MODULES.len())
            .map(|i| m.profile.state(i).clone())
            .collect();
        m.panel_selection.clear();
        m.panel_follow = true;
        m.panel_busy = false;
        m.panel_pressed = false;
        m.context = None;
        m.bar_fade = Ease { value: 1.0 };
        m.editor_text = None;
        m.editor_close_armed = None;
        m.wheel = 0.0;
        self.screen = Screen::HudEditor;
    }

    /// Back in the editor as it was, from the form that set a module's words.
    fn hud_editor_back(&mut self) {
        self.pause = None;
        self.game.release(self.session.as_ref());
        self.screen = Screen::HudEditor;
    }

    /// Module `i` as the editor's panel shows it: as the profile has it, and what keeps
    /// it hidden on this server.
    fn hud_editor_module(&self, i: usize) -> PanelModule {
        let reduced_debug_info = self
            .session
            .as_ref()
            .is_some_and(|s| s.scene().frame().is_some_and(|f| f.hud.reduced_debug_info));
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info,
            server: &self.mods.server,
        };
        let module = MODULES[i];
        let state = self.mods.profile.state(i);
        PanelModule {
            name: module.name().into(),
            symbol: module.symbol(),
            category: module.category().name().into(),
            about: module.about().into(),
            enabled: state.enabled,
            note: ruthenium_mods::module_note(module, &state.values, &gate),
            settings: module_setting_specs(module, state),
        }
    }

    /// Closes the editor and saves the profile; a module held goes back where it was
    /// picked up.
    fn close_hud_editor(&mut self) {
        self.hud_editor_gone();
        self.enter_game();
    }

    /// The editor's state is put away (it closed, or another screen took its place). A
    /// colour picker open as it goes counts as picked.
    pub(super) fn hud_editor_gone(&mut self) {
        let used = self.mods.panel.as_mut().and_then(HudPanel::close_picker);
        if let Some(HudPanelEvent::ColourUsed(c)) = used {
            self.colour_used(c);
        }
        let m = &mut self.mods;
        m.editor.cancel(&mut m.profile);
        m.bar = None;
        m.panel = None;
        m.panel_pressed = false;
        m.context = None;
        m.editor_text = None;
        m.editor_close_armed = None;
        m.save();
    }

    pub(super) fn held_any(&self, scancodes: &[u32]) -> bool {
        let held = self.keys.physical();
        scancodes.iter().any(|k| held.contains(&Key::scancode(*k)))
    }

    /// Where the pointer is for the editor, in GUI units: nowhere while it is off the
    /// window or over the card or the panel (unless modules are held or a marquee
    /// drawn: they follow the pointer there too).
    fn hud_editor_point(&self) -> Option<[f32; 2]> {
        let (x, y) = self.mouse?;
        let (pixel, window) = self.mods.sizes?;
        let busy = self.mods.editor.dragging() || self.mods.editor.selecting();
        if !busy && let Some(scale) = self.scale {
            let (ux, uy) = scale.from_window(x, y, window, pixel);
            let card = self.mods.bar.as_ref().is_some_and(|b| b.covers(ux, uy));
            let panel = self.mods.panel.as_ref().is_some_and(|p| p.covers(ux, uy));
            let menu = self
                .mods
                .context
                .as_ref()
                .is_some_and(|c| c.menu.covers(ux, uy));
            if card || panel || menu {
                return None;
            }
        }
        let gui = GuiScale::new(
            pixel.0,
            pixel.1,
            self.settings.settings.game.gui_scale,
            self.settings.settings.force_unicode_font,
        );
        let (gx, gy) = gui.to_gui(f64::from(x), f64::from(y), window);
        Some([gx as f32, gy as f32])
    }

    /// A key went down or up in the editor. While the editor's menu is open, the keys
    /// that move along it are its own. While the panel's search or a module's rows have
    /// the focus, or a colour picker shows, the keys are theirs (Escape leaves the
    /// search or the rows, or closes the picker). Else, as it goes down: Ruthenium
    /// Options' key closes the editor, Escape lets go of the selection and then closes
    /// it, Tab, Enter, Space, + and - and the menu key do what [`editor_menu`] says,
    /// the arrows nudge the selected modules (further with Shift; by the grid's
    /// lines while it is on), Ctrl+Z takes a step back and Ctrl+Y or Ctrl+Shift+Z does it
    /// again, R puts the selected modules back where they stand by default, Ctrl+A
    /// selects every module shown, Ctrl+F goes to the search, G turns the grid on or
    /// off and H shows or hides the panel.
    pub(super) fn hud_editor_key(
        &mut self,
        scancode: u32,
        down: bool,
        repeat: bool,
        shift: bool,
        shortcut: bool,
    ) {
        let own_key = self.options_key(scancode) || self.hud_editor_key_is(scancode);
        if own_key && is_modifier_scancode(scancode) {
            if down && !repeat {
                self.mods.editor_close_armed = Some(scancode);
            } else if !down && self.mods.editor_close_armed.take() == Some(scancode) {
                self.close_hud_editor();
            }
            return;
        }
        if down && !own_key {
            self.mods.editor_close_armed = None;
        }
        if !own_key && self.hud_editor_menu_key(scancode, down, repeat, shift) {
            return;
        }
        if let Some(panel) = self.mods.panel.as_mut().filter(|p| p.wants_keys())
            && !own_key
        {
            let key = match scancode {
                SCANCODE_ESCAPE if !repeat => HubKey::Back,
                SCANCODE_LEFT => HubKey::Left,
                SCANCODE_RIGHT => HubKey::Right,
                SCANCODE_UP => HubKey::Up,
                SCANCODE_DOWN => HubKey::Down,
                SCANCODE_RETURN | SCANCODE_KP_ENTER if !repeat => HubKey::Activate,
                // (Typing a space in the search is a space.)
                SCANCODE_SPACE if !repeat && !panel.searching() => HubKey::Activate,
                SCANCODE_BACKSPACE => HubKey::Erase,
                SCANCODE_DELETE => HubKey::Delete,
                SCANCODE_HOME => HubKey::Home,
                SCANCODE_END => HubKey::End,
                SCANCODE_TAB if shift => HubKey::Previous,
                SCANCODE_TAB => HubKey::Next,
                _ => return,
            };
            if let Some(e) = panel.key(key, down, &self.fonts) {
                self.hud_editor_panel_event(e);
            }
            return;
        }
        if !down {
            return;
        }
        if !repeat && own_key {
            self.close_hud_editor();
            return;
        }
        // Escape lets go of the selection first.
        if !repeat && scancode == SCANCODE_ESCAPE {
            if self.mods.editor.selection().is_empty() {
                self.close_hud_editor();
            } else {
                self.mods.editor.select(&[]);
            }
            return;
        }
        if self.hud_editor_more_keys(scancode, repeat, shift, shortcut) {
            return;
        }
        match scancode {
            SCANCODE_F if shortcut && !repeat => return self.hud_editor_search(),
            SCANCODE_A if shortcut && !repeat => {
                let m = &mut self.mods;
                m.editor.select_all(&m.layout);
                return;
            }
            SCANCODE_G if !shortcut && !repeat => {
                let on = !self.settings.settings.hud_editor.grid;
                return self.hud_editor_grid(Some(on), None);
            }
            SCANCODE_H if !shortcut && !repeat => {
                let Some(panel) = &mut self.mods.panel else {
                    return;
                };
                let shown = panel.hidden();
                panel.set_hidden(!shown);
                return self.hud_editor_panel_event(HudPanelEvent::Shown(shown));
            }
            _ => {}
        }
        let m = &mut self.mods;
        let way = match scancode {
            SCANCODE_Z if shortcut && shift => {
                m.editor.redo(&mut m.profile);
                None
            }
            SCANCODE_Z if shortcut => {
                m.editor.undo(&mut m.profile);
                None
            }
            SCANCODE_Y if shortcut => {
                m.editor.redo(&mut m.profile);
                None
            }
            SCANCODE_R if !repeat && !shortcut => {
                m.editor.reset(&mut m.profile);
                None
            }
            SCANCODE_LEFT => Some([-1.0, 0.0]),
            SCANCODE_RIGHT => Some([1.0, 0.0]),
            SCANCODE_UP => Some([0.0, -1.0]),
            SCANCODE_DOWN => Some([0.0, 1.0]),
            _ => return,
        };
        if let Some(way) = way {
            m.editor.nudge_toward(way, shift, &m.layout, &mut m.profile);
        }
        m.changed = Some(Instant::now());
    }

    /// Ctrl+F: nothing selected, and the panel (shown) lists the modules under its
    /// search, which has the focus.
    fn hud_editor_search(&mut self) {
        let m = &mut self.mods;
        let Some(panel) = &mut m.panel else { return };
        m.editor.select(&[]);
        m.panel_selection.clear();
        panel.show_list(&self.fonts);
        let shown = panel.hidden();
        panel.focus_search();
        if shown {
            self.hud_editor_panel_event(HudPanelEvent::Shown(true));
        }
    }

    /// The grid turned on or off, or its lines set so far apart (by the place in
    /// [`GRID_SIZES`]): kept in the settings, and the editor's drags and the panel follow.
    /// The modules' Space Style (Ruthenium Options' Settings tab) turned on or off: kept,
    /// and the modules' previews drawn anew.
    fn mods_space_set(&mut self, on: bool) {
        if self.settings.settings.mods_space == on {
            return;
        }
        self.settings.settings.mods_space = on;
        self.settings.save();
        if self.mods.hub.is_some() {
            for module in 0..MODULES.len() {
                let preview = self.module_preview(module);
                if let Some(hub) = &mut self.mods.hub {
                    hub.set_module_preview(module, preview, &self.fonts);
                }
            }
        }
        if let Some(hub) = &mut self.mods.hub {
            hub.set_setting(SPACE_ROW, usize::from(on));
        }
    }

    fn hud_editor_grid(&mut self, on: Option<bool>, size: Option<usize>) {
        let options = &mut self.settings.settings.hud_editor;
        if let Some(on) = on {
            options.grid = on;
        }
        if let Some(k) = size {
            options.grid_size = GRID_SIZES[k.min(GRID_SIZES.len() - 1)];
        }
        let options = *options;
        self.settings.save();
        self.mods
            .editor
            .set_grid(options.grid.then_some(options.grid_size as f32));
        if let Some(panel) = &mut self.mods.panel {
            panel.set_grid(options.grid, grid_place(options.grid_size));
        }
        if let Some(hub) = &mut self.mods.hub {
            hub.set_setting(GRID_ROW, usize::from(options.grid));
            hub.set_setting(GRID_SIZE_ROW, grid_place(options.grid_size));
        }
    }

    /// What the player did on the editor's panel.
    pub(super) fn hud_editor_panel_event(&mut self, e: HudPanelEvent) {
        let m = &mut self.mods;
        match e {
            HudPanelEvent::Search => {
                let Some(panel) = &mut m.panel else { return };
                let query = panel.query();
                panel.set_found(search_modules(query));
            }
            HudPanelEvent::Select(module) => m.editor.select(&[module]),
            HudPanelEvent::Back => m.editor.select(&[]),
            HudPanelEvent::Enabled { module, on } => {
                if module >= MODULES.len() {
                    return;
                }
                let before = m.profile.state(module).clone();
                m.profile.state_mut(module).enabled = on;
                m.editor.changed(module, None, before, &m.profile);
                m.changed = Some(Instant::now());
            }
            HudPanelEvent::Setting {
                module,
                setting,
                value,
            } => {
                let Some(def) = MODULES.get(module).and_then(|d| d.settings().get(setting)) else {
                    return;
                };
                let value = value.min(def.kind.values().saturating_sub(1));
                let before = m.profile.state(module).clone();
                m.profile.state_mut(module).values[setting] = value;
                m.editor.changed(module, Some(setting), before, &m.profile);
                m.changed = Some(Instant::now());
            }
            HudPanelEvent::Pressed { module, setting } => self.hud_editor_words(module, setting),
            HudPanelEvent::Arrange(a) => {
                let (editor, layout, profile) = (&mut m.editor, &m.layout, &mut m.profile);
                match a {
                    Arrange::Left => editor.align(Align::Left, layout, profile),
                    Arrange::Centre => editor.align(Align::Centre, layout, profile),
                    Arrange::Right => editor.align(Align::Right, layout, profile),
                    Arrange::Top => editor.align(Align::Top, layout, profile),
                    Arrange::Middle => editor.align(Align::Middle, layout, profile),
                    Arrange::Bottom => editor.align(Align::Bottom, layout, profile),
                    Arrange::Across => editor.distribute(true, layout, profile),
                    Arrange::Down => editor.distribute(false, layout, profile),
                }
                m.changed = Some(Instant::now());
            }
            HudPanelEvent::Grid(on) => self.hud_editor_grid(Some(on), None),
            HudPanelEvent::GridSize(k) => self.hud_editor_grid(None, Some(k)),
            HudPanelEvent::Shown(on) => {
                self.settings.settings.hud_editor.panel = on;
                self.settings.save();
            }
            HudPanelEvent::ColourUsed(c) => {
                m.editor.seal();
                self.colour_used(c);
                if let Some(panel) = &mut self.mods.panel {
                    panel.set_recent_colours(&self.settings.settings.recent_colours);
                }
            }
            HudPanelEvent::Turned => m.editor.seal(),
        }
    }

    /// A module's words, from the editor's panel: set on the form Ruthenium Options
    /// sets them on, which comes back to the editor.
    fn hud_editor_words(&mut self, module: usize, setting: usize) {
        if module >= MODULES.len() {
            return;
        }
        let before = self.mods.profile.state(module).clone();
        self.mod_text_open(module, setting);
        if matches!(
            self.screen,
            Screen::Form(super::FormKind::ModuleText { .. }, ..)
        ) {
            self.mods.editor_text = Some(before);
        }
    }

    /// The wheel in the editor: over the panel, it scrolls it; else the module under the
    /// pointer (else the selected ones) grows or shrinks a step a notch, a finer one with
    /// Control.
    pub(super) fn hud_editor_wheel(&mut self, notches: f32) {
        self.mods.editor_close_armed = None;
        // (The menu goes, and the wheel does nothing else.)
        if self.mods.context.take().is_some() {
            return;
        }
        let over_panel = self.hud_editor_pointer().is_some_and(|(x, y)| {
            let busy = self.mods.editor.dragging() || self.mods.editor.selecting();
            !busy && self.mods.panel.as_ref().is_some_and(|p| p.covers(x, y))
        });
        if over_panel {
            if let Some(panel) = &mut self.mods.panel {
                panel.wheel(notches);
            }
            return;
        }
        let point = self.hud_editor_point();
        let step = if self.held_any(&CTRL) {
            SCALE_FINE_STEP
        } else {
            SCALE_STEP
        };
        let m = &mut self.mods;
        m.wheel += notches;
        let whole = m.wheel.trunc();
        if whole == 0.0 {
            return;
        }
        m.wheel -= whole;
        m.editor
            .scale(point, whole * step, &m.layout, &mut m.profile);
        m.changed = Some(Instant::now());
    }

    /// A mouse button (SDL's numbering) went down or up in the editor, the pointer at
    /// `(ux, uy)` in UI units: the left one presses the panel's controls and the card's
    /// pills, picks modules up (Shift: adds them to the selection or takes them away)
    /// and draws a marquee from empty space; the right one opens the editor's menu
    /// ([`editor_menu`]). While the menu is open, the left button is its own.
    pub(super) fn hud_editor_button(
        &mut self,
        button: u8,
        down: bool,
        ux: f32,
        uy: f32,
        shift: bool,
    ) {
        self.mods.editor_close_armed = None;
        if button == 1 && self.hud_editor_menu_button(down, ux, uy) {
            return;
        }
        let point = self.hud_editor_point();
        let add = shift || self.held_any(&SHIFT);
        let m = &mut self.mods;
        let busy = m.editor.dragging() || m.editor.selecting();
        let hit = m.bar.as_ref().and_then(|b| b.hit(ux, uy));
        match (button, down) {
            (1, true) => {
                if let Some(panel) = m.panel.as_mut().filter(|p| !busy && p.covers(ux, uy)) {
                    m.panel_pressed = true;
                    if let Some(e) = panel.mouse_down(ux, uy) {
                        self.hud_editor_panel_event(e);
                    }
                    return;
                }
                if let Some(panel) = &mut m.panel {
                    panel.blur();
                }
                if let Some(bar) = &mut m.bar {
                    bar.states.mouse_down(hit);
                }
                if let Some(point) = point {
                    m.editor.pointer_down(point, add, &m.profile, &m.layout);
                }
            }
            (1, false) => {
                if std::mem::take(&mut m.panel_pressed) {
                    let e = m
                        .panel
                        .as_mut()
                        .and_then(|p| p.mouse_up(ux, uy, &self.fonts));
                    if let Some(e) = e {
                        self.clicks += 1;
                        self.hud_editor_panel_event(e);
                    }
                    // (A slider dragged is one step.)
                    self.mods.editor.seal();
                    return;
                }
                m.editor.pointer_up(&m.profile);
                m.changed = Some(Instant::now());
                let pressed = m
                    .bar
                    .as_mut()
                    .and_then(|b| b.states.mouse_up(hit).and_then(|i| b.button(i)));
                match pressed {
                    Some(HudEditorButton::ResetAll) => {
                        m.editor.reset_all(&mut m.profile);
                        self.clicks += 1;
                    }
                    Some(HudEditorButton::Done) => {
                        self.clicks += 1;
                        self.close_hud_editor();
                    }
                    None => {}
                }
            }
            // The menu, for the module under the pointer or the editor's own (not over
            // the card or the panel).
            (3, true) if point.is_some() => {
                m.context = None;
                self.hud_editor_menu_open(Some((ux, uy)), point);
            }
            _ => {}
        }
    }

    /// Typed text in the editor: for the panel's search or a colour picker's hex field.
    pub(super) fn hud_editor_text(&mut self, text: &str) {
        self.mods.editor_close_armed = None;
        let e = self
            .mods
            .panel
            .as_mut()
            .and_then(|p| p.text(text, &self.fonts));
        if let Some(e) = e {
            self.hud_editor_panel_event(e);
        }
    }

    /// Whether the editor wants typed text (the panel's search has the focus, or a
    /// colour picker's hex field).
    pub(super) fn hud_editor_wants_text(&self) -> bool {
        matches!(self.screen, Screen::HudEditor)
            && self.mods.panel.as_ref().is_some_and(HudPanel::wants_text)
    }

    /// The pointer in UI units as the last frame's sizes have it, for a button that
    /// comes without them.
    pub(super) fn hud_editor_pointer(&self) -> Option<(f32, f32)> {
        let (x, y) = self.mouse?;
        let (pixel, window) = self.mods.sizes?;
        Some(self.scale?.from_window(x, y, window, pixel))
    }

    /// The panel shows what changed elsewhere (an undo, the right button) and what is
    /// selected, and stands away from it.
    fn hud_editor_sync(&mut self) {
        if self.mods.panel.is_none() {
            return;
        }
        for i in 0..MODULES.len().min(self.mods.panel_seen.len()) {
            let (now, seen) = (self.mods.profile.state(i), &self.mods.panel_seen[i]);
            if now.enabled == seen.enabled && now.values == seen.values && now.texts == seen.texts {
                continue;
            }
            let module = self.hud_editor_module(i);
            self.mods.panel_seen[i] = self.mods.profile.state(i).clone();
            if let Some(panel) = &mut self.mods.panel {
                panel.sync_module(i, module, &self.fonts);
            }
        }
        let m = &mut self.mods;
        let Some(panel) = &mut m.panel else { return };
        if m.editor.selection() != m.panel_selection.as_slice() {
            m.panel_selection = m.editor.selection().to_vec();
            match *m.panel_selection.as_slice() {
                [] => panel.show_list(&self.fonts),
                [one] => panel.show_module(one, &self.fonts),
                ref many => {
                    let spread = m.editor.can_distribute(&m.layout);
                    panel.show_group(many.len(), spread, &self.fonts);
                }
            }
            m.panel_follow = true;
        }
        // (The side and tab place are picked again once a drag ends, never in the middle of one.)
        let busy = m.editor.dragging() || m.editor.selecting();
        if m.panel_busy && !busy {
            m.panel_follow = true;
        }
        m.panel_busy = busy;
        if !busy {
            self.hud_editor_sync_tab();
        }
        let m = &mut self.mods;
        let Some(panel) = &mut m.panel else { return };
        if !m.panel_follow || busy {
            return;
        }
        m.panel_follow = false;
        let Some(scale) = self.scale else { return };
        let (kx, ky) = (scale.width / m.gui[0], scale.height / m.gui[1]);
        if m.panel_selection.is_empty() {
            // Nothing selected: the side where it hides fewer modules.
            let r = panel.rect();
            let under = |x0: f32| {
                let (x0, x1) = (x0 / kx, (x0 + r.w) / kx);
                let p = m.layout.placed.iter().filter(|p| p.hidden.is_none());
                p.filter(|p| p.rect.x < x1 && p.rect.x + p.rect.w > x0)
                    .count()
            };
            let (left, right) = (under(r.y), under(scale.width - r.y - r.w));
            let at = if right > left { scale.width } else { 0.0 };
            panel.follow(Some((at, 0.5 * scale.height)));
            return;
        }
        let mut bounds: Option<[f32; 4]> = None;
        for p in &m.layout.placed {
            if !m.panel_selection.contains(&p.module) {
                continue;
            }
            let r = p.rect;
            let [x0, y0, x1, y1] = bounds.get_or_insert([r.x, r.y, r.x + r.w, r.y + r.h]);
            *x0 = x0.min(r.x);
            *y0 = y0.min(r.y);
            *x1 = x1.max(r.x + r.w);
            *y1 = y1.max(r.y + r.h);
        }
        if let Some([x0, y0, x1, y1]) = bounds {
            panel.follow(Some((0.5 * (x0 + x1) * kx, 0.5 * (y0 + y1) * ky)));
        }
    }

    /// Tells the editor's panel where every module stands (in UI units) so its hidden
    /// tab stays clear of them, never in the middle of a drag.
    fn hud_editor_sync_tab(&mut self) {
        let Some(scale) = self.scale else { return };
        let m = &mut self.mods;
        if m.editor.dragging() || m.editor.selecting() {
            return;
        }
        let Some(panel) = &mut m.panel else { return };
        let (kx, ky) = (scale.width / m.gui[0], scale.height / m.gui[1]);
        let boxes: Vec<ruthenium_ui::modern::Rect> = m
            .layout
            .placed
            .iter()
            .map(|p| ruthenium_ui::modern::Rect {
                x: p.rect.x * kx,
                y: p.rect.y * ky,
                w: p.rect.w * kx,
                h: p.rect.h * ky,
            })
            .collect();
        panel.set_tab_avoid(&boxes);
    }

    /// Before the frame's modules are laid out: the editor's state is put away if
    /// another screen took its place, the profile is saved a moment after it changed,
    /// and a module held follows the pointer. Returns the screen the modules stand on.
    fn mods_before_frame(&mut self, pixel_size: (u32, u32), window_size: (u32, u32)) -> View {
        self.profile_for_server();
        self.sync_hub_policy();
        if self.mods.hub.is_some() {
            let held = self.held_item();
            if let Some(hub) = &mut self.mods.hub {
                hub.set_held_item(held);
            }
        }
        self.mods.sizes = Some((pixel_size, window_size));
        let editing = matches!(self.screen, Screen::HudEditor);
        // (A container, the death screen, the session's end; not the form for a
        // module's words, which comes back to the editor.)
        let words = self.mods.editor_text.is_some()
            && matches!(
                self.screen,
                Screen::Form(super::FormKind::ModuleText { .. }, ..)
            );
        if !editing && !words && self.mods.bar.is_some() {
            self.hud_editor_gone();
        }
        if !self.mods.editor.dragging()
            && self.mods.changed.is_some_and(|t| t.elapsed() >= SAVE_AFTER)
        {
            self.mods.save();
        }
        let gui_scale = self.settings.settings.game.gui_scale;
        let gui = GuiScale::new(
            pixel_size.0,
            pixel_size.1,
            gui_scale,
            self.settings.settings.force_unicode_font,
        );
        let px = gui.scale.max(1) as f32;
        self.mods.gui = [gui.width.max(1) as f32, gui.height.max(1) as f32];
        if editing {
            let point = self.hud_editor_point();
            let free = self.held_any(&ALT);
            let reach = (SNAP_PIXELS / px).max(1.5);
            let m = &mut self.mods;
            m.editor
                .pointer_moved(point, free, reach, &m.layout, &mut m.profile);
            self.hud_editor_sync();
        }
        View {
            screen: [gui.width as f32, gui.height as f32],
            px,
            editing,
        }
    }

    /// The frame's modules: laid out into the HUD's lists where the profile places
    /// them, with the editor's marks over them while it is open.
    pub(super) fn mods_frame(
        &mut self,
        renderer: &mut Renderer,
        pixel_size: (u32, u32),
        window_size: (u32, u32),
        frame: Option<std::sync::Arc<ruthenium_sim::scene::Frame>>,
        now: Instant,
    ) {
        let view = self.mods_before_frame(pixel_size, window_size);
        self.profile_favicons_frame(renderer);
        let frame = if self.session.is_some() {
            if let Some(f) = frame.as_ref()
                && !std::sync::Arc::ptr_eq(&self.mods.server, &f.hud.server_policy)
            {
                self.mods.server = f.hud.server_policy.clone();
            }
            self.sync_hub_policy();
            frame
        } else {
            self.mods.server_icon.forget(renderer);
            self.mods.sync_cache.valid = false;
            if *self.mods.server != ServerPolicy::default() {
                self.mods.server = Default::default();
            }
            self.sync_hub_policy();
            return;
        };
        let Some(session) = &self.session else {
            return;
        };
        let (ping, reduced_debug_info) = frame
            .as_ref()
            .map_or((None, false), |f| (f.hud.ping, f.hud.reduced_debug_info));
        let hud_hidden = !self.hud;
        let text_background = self.settings.settings.chat.background_opacity(0.25);
        let debug_hitboxes = self.debug_hitboxes_shown(reduced_debug_info);
        let session_ptr = std::ptr::from_ref(session) as usize;
        let profile_rev = self.mods.profile.revision();
        let server_ptr = std::sync::Arc::as_ptr(&self.mods.server) as usize;
        let text_bg_bits = text_background.to_bits();
        let sync_hit = self.mods.sync_cache.valid
            && self.mods.sync_cache.session_number == self.packs.session_number
            && self.mods.sync_cache.session_ptr == session_ptr
            && self.mods.sync_cache.profile_rev == profile_rev
            && self.mods.sync_cache.server_ptr == server_ptr
            && self.mods.sync_cache.hud_hidden == hud_hidden
            && self.mods.sync_cache.reduced_debug_info == reduced_debug_info
            && self.mods.sync_cache.debug_hitboxes == debug_hitboxes
            && self.mods.sync_cache.text_background_bits == text_bg_bits
            && self.mods.sync_cache.nick_own == self.mods.nick_own
            && self.mods.sync_cache.nick_renamed == self.mods.nick_renamed;
        if !sync_hit {
            let profile = &self.mods.profile;
            let world_gate = Gate {
                hud_hidden: false,
                reduced_debug_info,
                server: &self.mods.server,
            };
            let item_physics = view_mods::item_physics_on(
                profile,
                &Gate {
                    hud_hidden: false,
                    reduced_debug_info: false,
                    server: &self.mods.server,
                },
            );
            renderer.set_cape_physics(view_mods::cape_config(profile, &world_gate).map(|c| {
                ruthenium_render::CapePhysics {
                    stiffness: c.stiffness,
                    flutter: c.flutter,
                }
            }));
            renderer.item_physics_set(item_physics);
            renderer.item_physics_tumble_set(view_mods::item_physics_tumble(profile));
            let overlay = ruthenium_mods::block_overlay_style(profile, &world_gate).map(|o| {
                ruthenium_render::BlockOverlay {
                    outline: o.outline,
                    width: o.width,
                    fill: o.fill,
                    through: o.through,
                }
            });
            renderer.set_block_overlay(overlay);
            let fp_overlays = ruthenium_mods::overlay_tweaks(profile, &world_gate)
                .map(|t| ruthenium_render::OverlayTweaks {
                    fire_height: t.fire_height,
                    fire_opacity: t.fire_opacity,
                    shield_offset: t.shield_offset,
                    totem_scale: t.totem_scale,
                })
                .unwrap_or_default();
            renderer.set_overlay_tweaks(fp_overlays);
            let hit_colour = ruthenium_mods::hit_colour_style(profile, &world_gate);
            renderer.set_hit_colour(
                hit_colour.map_or(ruthenium_mods::VANILLA_HIT_COLOUR, |h| h.colour),
                hit_colour.is_some_and(|h| h.armour),
            );
            let hitbox_style = ruthenium_mods::hitbox_style(profile, &world_gate)
                .map(|h| ruthenium_render::HitboxStyle {
                    colour: h.colour,
                    width: h.width,
                    boxes: h.boxes,
                    eye_line: h.eye_line,
                    look_vector: h.look_vector,
                    category_colours: h.category_colours,
                    player_colour: h.player_colour,
                    projectile_colour: h.projectile_colour,
                    crystal_colour: h.crystal_colour,
                    item_colour: h.item_colour,
                })
                // (F3 + B's, as vanilla draws them.)
                .or_else(|| debug_hitboxes.then(ruthenium_render::HitboxStyle::default));
            renderer.set_hitbox_style(hitbox_style);
            renderer.view_set_fluid_fov_share(
                view_mods::fov_change(profile, &world_gate).map_or(1.0, |c| c.shares.fluid),
            );
            let world_look = ruthenium_mods::world_look(profile, &world_gate);
            renderer.set_look_overrides(ruthenium_render::LookOverrides {
                fullbright: world_look.fullbright,
                time_of_day: world_look.time_of_day,
                time_runs: world_look.time_runs,
            });
            renderer.nametag_set_text_background(text_background);
            let nametags = ruthenium_mods::nametag_style(profile, &world_gate);
            let vanilla = || ruthenium_render::NametagStyle {
                background: text_background,
                ..Default::default()
            };
            renderer.nametag_set_style(nametags.map_or_else(vanilla, |n| {
                ruthenium_render::NametagStyle {
                    background: n.background,
                    shadow: n.shadow,
                    scale: n.scale,
                    own: n.own,
                }
            }));
            let nick = ruthenium_mods::nick_hider(profile, &world_gate);
            let names = [self.mods.nick_own.as_str(), self.mods.nick_renamed.as_str()];
            renderer.nick_set(nick.map(|n| (&names[..], n.name)));
            let (messages, stack) = ruthenium_mods::chat_keep(profile);
            let precise_ping = ruthenium_mods::precise_ping_on(profile);
            let prev_precise = self.mods.sync_cache.valid
                && self.mods.sync_cache.session_ptr == session_ptr
                && self.mods.sync_cache.precise_ping;
            session.sync_mod_options(ruthenium_sim::session::ModOptions {
                weather_goal: world_look.weather.map(|w| w.levels()),
                weather_strikes: world_look.weather_strikes,
                chat_keep: ruthenium_sim::hud_text::ChatKeep { messages, stack },
                nick_default_skin: nick.is_some_and(|n| n.default_skin),
                hud_hidden,
                precise_ping,
                precise_ping_clock: (precise_ping && !prev_precise)
                    .then(ruthenium_platform::nano_time),
                hit_sounds: ruthenium_mods::hit_sounds(profile, &world_gate),
            });
            let on = |id: &str| by_id(id).is_some_and(|i| profile.state(i).enabled);
            let c = &mut self.mods.sync_cache;
            c.valid = true;
            c.session_number = self.packs.session_number;
            c.session_ptr = session_ptr;
            c.profile_rev = profile_rev;
            c.server_ptr = server_ptr;
            c.hud_hidden = hud_hidden;
            c.reduced_debug_info = reduced_debug_info;
            c.debug_hitboxes = debug_hitboxes;
            c.text_background_bits = text_bg_bits;
            c.nick_own.clone_from(&self.mods.nick_own);
            c.nick_renamed.clone_from(&self.mods.nick_renamed);
            c.any_custom_hud = profile.any_custom_hud_enabled();
            c.want_clock = on("clock") || on("date");
            c.want_server_icon = ruthenium_mods::server_icon_wanted(profile);
            c.want_memory = ruthenium_mods::readout_memory_wanted(profile);
            c.precise_ping = precise_ping;
            c.parts_key = None;
        }
        // (Asked again now and then: a change of the clocks shows within a while.)
        let utc_offset = match self.mods.utc_offset {
            Some((at, offset)) if now.duration_since(at) < UTC_OFFSET_ASKED => offset,
            _ => {
                let offset = ruthenium_platform::local_now().map_or(0, |t| t.utc_offset);
                self.mods.utc_offset = Some((now, offset));
                offset
            }
        };
        // Playtime: from the first frame in this session's world (a new join or a
        // transfer starts again).
        let playtime = playtime_frame(
            &mut self.mods.playtime_since,
            self.packs.session_number,
            frame.is_some(),
            now,
        );
        // Fast path when no custom HUD module is enabled and the HUD editor is closed:
        // skip `HudCtx` construction, `lay_out`, `space_layer`, `LineCache`, and per-frame
        // `PlaytimeBook` map lookups (ticking periodic playtime saves at 1 Hz instead).
        if !view.editing && !self.mods.sync_cache.any_custom_hud {
            self.mods.server_icon.rest(renderer);
            if !self.leaving
                && self.mods.playtime_poll_at.is_none_or(|t| {
                    now.saturating_duration_since(t) >= std::time::Duration::from_secs(1)
                })
            {
                self.mods.playtime_poll_at = Some(now);
                let number = self.packs.session_number;
                self.mods
                    .playtime_book
                    .frame(number, &self.server_address, playtime);
            }
            let parts_key = (view.px.to_bits(), utc_offset);
            if self.mods.sync_cache.parts_key != Some(parts_key) {
                let gate = Gate {
                    hud_hidden,
                    reduced_debug_info,
                    server: &self.mods.server,
                };
                let parts =
                    ruthenium_mods::interface_parts(&self.mods.profile, &gate, view.px, utc_offset);
                self.mods.sync_cache.interface_parts = parts;
                self.mods.sync_cache.parts_key = Some(parts_key);
            }
            // (Every frame: what is laid out for a frame is drawn in that frame alone.)
            let parts = self.mods.sync_cache.interface_parts;
            renderer.hud_extras(|_, extras| extras.parts = parts);
            return;
        }
        // All the time on this server, while the session lasts.
        let number = self.packs.session_number;
        let playtime_all = if self.leaving {
            None
        } else {
            self.mods
                .playtime_book
                .frame(number, &self.server_address, playtime)
        };
        // The biome and each level of an effect are named once, in the language in use.
        let biome = frame.as_ref().and_then(|f| {
            let id = f.hud.biome?;
            Some(f.environment.biomes.get(usize::from(id))?.id.as_str())
        });
        let effects = frame.as_ref().map_or(&[][..], |f| &f.hud.effects[..]);
        if biome.is_some() || !effects.is_empty() {
            let lang = self.joiner.as_mut().map(|j| j.server_lang());
            let m = &mut self.mods;
            m.name_in(lang);
            if let Some(id) = biome {
                m.name_biome(id);
            }
            for e in effects {
                if !m
                    .effects_names
                    .iter()
                    .any(|(id, amp, _)| (*id, *amp) == (e.id, e.amplifier))
                {
                    let lang = m.names_lang.as_deref().map(|l| l as &dyn Lang);
                    let name = effects_name(e.id, e.amplifier, lang);
                    m.effects_names.push((e.id, e.amplifier, name));
                }
            }
        }
        let hud_parts = renderer.hud_parts_shown();
        let keys = self.game.mod_keys();
        // Mouse Movement's pad, with the motion the camera turned by since the last frame.
        let motion = self.game.trackpad_take();
        let dt = self
            .mods
            .trackpad_last
            .map_or(0.0, |t| (now - t).as_secs_f32());
        self.mods.trackpad_last = Some(now);
        self.mods.trackpad.frame(&self.mods.profile, motion, dt);
        // The server's icon: its list entry's, else its status's.
        let want_icon = !self.leaving && self.mods.sync_cache.want_server_icon;
        let (servers, servers_path) = (&self.servers, &self.servers_path);
        let (name, address) = super::server_icon::server_icon_target(
            &self.server_name,
            &self.server_address,
            &self.connected_to,
            self.transferred,
        );
        let pixels = ruthenium_mods::server_icon_pixels(&self.mods.profile, view.px);
        let server_icon = self
            .mods
            .server_icon
            .frame(renderer, number, address, pixels, want_icon, || {
                crate::servers::listed_icon(
                    servers.as_ref().map(|s| &s.list),
                    servers_path.as_deref(),
                    name,
                    address,
                )
            })
            .map(|texture| ruthenium_ui::hud::HudImage { texture });
        // The local time, only for the modules that show it.
        let clock = (view.editing || self.mods.sync_cache.want_clock)
            .then(ruthenium_platform::local_now)
            .flatten()
            .map(|t| LocalTime {
                year: t.year,
                month: t.month,
                day: t.day,
                weekday: t.weekday,
                hour: t.hour,
                minute: t.minute,
                second: t.second,
            });
        // The client's memory, now and then while the Memory module is on.
        let memory = self
            .mods
            .readouts
            .memory(now, self.mods.sync_cache.want_memory, |gpu| {
                Some(ruthenium_mods::MemoryUse {
                    resident: ruthenium_platform::resident_bytes()?,
                    system: ruthenium_platform::system_ram_bytes(),
                    gpu: gpu.then(|| renderer.gpu().memory_report().allocated()),
                })
            });
        // The server list's entry, as the player typed its address.
        let joined = (!self.leaving).then_some(JoinedServer {
            name: &self.server_name,
            address: &self.server_address,
        });
        let Mods {
            profile,
            layout,
            editor,
            names,
            server,
            fps,
            biome: biome_named,
            zoom,
            trackpad,
            effects_names,
            space_shapes,
            space_text,
            space_lines,
            ..
        } = &mut self.mods;
        let effects: Vec<StatusEffect<'_>> = frame.as_ref().map_or_else(Vec::new, |f| {
            f.hud
                .effects
                .iter()
                .map(|&effect| StatusEffect {
                    effect,
                    name: effects_names
                        .iter()
                        .find(|(id, amp, _)| (*id, *amp) == (effect.id, effect.amplifier))
                        .map_or("", |(.., n)| n.as_str()),
                })
                .collect()
        });
        let equipment = frame.as_ref().map(|f| {
            let h = &f.hud;
            let selected = usize::try_from(h.selected).unwrap_or(0).min(8);
            Equipment {
                armour: [&h.armour[0], &h.armour[1], &h.armour[2], &h.armour[3]],
                hands: [&h.slots[selected], &h.slots[ruthenium_sim::hud::OFF_HAND]],
                held_counts: h.held_counts,
            }
        });
        let place = frame.as_ref().map(|f| Whereabouts {
            position: f.player.position,
            yaw: f.player.y_rot,
            biome: biome.and(biome_named.as_ref().map(|(_, name)| name.as_str())),
        });
        let toggles = frame.as_ref().map(|f| {
            let (sprint_toggle, sneak_toggle) = self.game.toggle_modes();
            ruthenium_mods::ToggleState {
                sprint_toggle,
                sneak_toggle,
                sprint_active: keys.sprint,
                sneak_active: keys.sneak,
                sprinting: f.player.sprinting,
                sneaking: f.player.pose == ruthenium_sim::player::Pose::Crouching,
                flying: f.player.flying,
            }
        });
        let cx = HudCtx {
            fps: *fps,
            ping,
            keys,
            key_names: names,
            place,
            zoom: zoom.shown(),
            clock,
            joined,
            playtime,
            playtime_all,
            server_icon,
            trackpad: frame.is_some().then_some(&*trackpad),
            effects: &effects,
            tick_rate: frame.as_ref().map_or(20.0, |f| f.hud.tick_rate),
            partial_tick: frame.as_ref().map_or(0.0, |f| f.partial_tick(now)),
            equipment,
            cooldowns: frame
                .as_ref()
                .map_or(&[][..], |f| f.hud.active_cooldowns.as_slice()),
            kit: frame.as_ref().map(|f| f.hud.kit.as_slice()),
            toggles,
            nourishment: frame
                .as_ref()
                .filter(|f| f.hud.survival && !f.hud.vehicle_hearts)
                .map(|f| ruthenium_mods::Nourishment {
                    food: f.hud.food,
                    saturation: f.hud.saturation,
                }),
            hits: frame.as_ref().map(|f| ruthenium_mods::Hits {
                log: f.hud.hits,
                ticks: f.hud.ticks,
            }),
            preview: view.editing,
            hud_parts,
            utc_offset,
            clock_locale: clock_locale(ruthenium_platform::clock_locale()),
            memory,
            tps: frame.as_ref().map(|f| f.hud.tps),
            precise_ping: frame.as_ref().and_then(|f| f.hud.precise_ping),
            packs: (!self.leaving).then_some(self.packs.readout_names.as_slice()),
            local_packs: if self.leaving {
                &[]
            } else {
                self.packs.readout_local.as_slice()
            },
        };
        let gate = Gate {
            hud_hidden,
            reduced_debug_info,
            server,
        };
        // The space look (with the menus' glyphs: until they are there, the game's).
        let glyphs = match &self.atlas {
            super::Atlas::Ready { atlas, texture, .. } => Some((atlas, *texture)),
            _ => None,
        };
        let nunito = HudMeasure(&self.fonts, space_lines);
        let space = (self.settings.settings.mods_space && glyphs.is_some())
            .then_some(&nunito as &dyn ruthenium_mods::Measure);
        let fonts = &self.fonts;
        renderer.hud_extras(|font, extras| {
            lay_out(profile, &cx, &gate, view, font, space, extras, layout);
            // (The editor's label is in the space look too.)
            if view.editing {
                let measure = space.unwrap_or(font);
                editor.draw(layout, view.px, measure, space.is_some(), extras);
            }
            if let Some((atlas, _)) = glyphs {
                space_layer(
                    extras,
                    view.px,
                    (fonts, space_lines),
                    atlas,
                    space_shapes,
                    space_text,
                );
            }
        });
        space_lines.end_frame();
        let mut missing = Vec::new();
        if let Some((_, texture)) = glyphs {
            let [shapes, top_shapes] = &*space_shapes;
            let [words, top_words] = &mut *space_text;
            renderer.hud_space(
                [shapes, top_shapes],
                [words.quads(), top_words.quads()],
                texture,
            );
            missing = words.take_missing();
            missing.extend(top_words.take_missing());
        }
        if view.editing {
            self.hud_editor_sync_tab();
        }
        self.take_in_glyphs(missing);
    }
}

/// Nunito's size, in GUI units, for the modules' words in the space look: as
/// [`HubScreen::preview_measure`] measures them, so its caps are about as high as the
/// game's font's (7 units); and their baseline under the top of their line.
const SPACE_TEXT_SIZE: f32 = 10.0;
const SPACE_BASELINE: f32 = 7.0;
/// A slab at least this high (GUI units) has a faint rim, as the menus' glass does.
const SPACE_RIM_FROM: f32 = 6.0;

/// `0xAARRGGBB` as straight-alpha RGBA.
fn rgba(c: u32) -> [f32; 4] {
    [16, 8, 0, 24].map(|shift| ((c >> shift) & 0xFF) as f32 / 255.0)
}

/// The modules' slabs and words in the space look, laid out in `extras` in GUI units,
/// as shapes and glyphs in window pixels (`px` to a GUI unit): the modules' into
/// `shapes[0]` and `text[0]`, the top layer's into the others. The words are shaped
/// only if `lines` has not kept them from the frame before.
fn space_layer(
    extras: &ruthenium_ui::hud::HudExtras,
    px: f32,
    (fonts, lines): (&ruthenium_ui::text::Fonts, &ruthenium_ui::text::LineCache),
    atlas: &GlyphAtlas,
    shapes: &mut [Vec<ruthenium_ui::modern::Shape>; 2],
    text: &mut [TextList; 2],
) {
    use ruthenium_ui::modern::Shape;
    use ruthenium_ui::text::{TextStyle, Weight};
    for (s, t) in shapes.iter_mut().zip(text.iter_mut()) {
        s.clear();
        t.clear();
    }
    let [top_slab, top_text] = extras.space_top();
    for (i, s) in extras.slabs().iter().enumerate() {
        let shapes = &mut shapes[usize::from(i >= top_slab)];
        let fill = rgba(s.color);
        let slab = Shape {
            rect: s.rect.map(|v| v * px),
            fill,
            radius: s.radius * px,
            glass: false,
            highlight: 0.0,
            refraction: 0.0,
            bevel: 0.0,
            image: None,
            ring: 0.0,
            paint: None,
            clip: ruthenium_ui::Clip::NONE,
        };
        shapes.push(slab);
        if s.rect[3] - s.rect[1] >= SPACE_RIM_FROM {
            shapes.push(Shape {
                fill: [1.0, 1.0, 1.0, 0.1 * fill[3]],
                ring: (0.5 * px).max(1.0),
                ..slab
            });
        }
    }
    for (i, t) in extras.space_texts().iter().enumerate() {
        let text = &mut text[usize::from(i >= top_text)];
        let style = TextStyle {
            size: SPACE_TEXT_SIZE * t.scale * px,
            weight: Weight::SEMIBOLD,
            tracking: 0.0,
        };
        let line = lines.shape(fonts, &t.text, style);
        let (x, y) = (t.x * px, (t.y + SPACE_BASELINE * t.scale) * px);
        let colour = rgba(t.color);
        if t.shadow {
            let off = (0.75 * t.scale * px).max(1.0);
            let shadow = [0.0, 0.0, 0.0, 0.55 * colour[3]];
            text.line(atlas, &line, x + off, y + off, shadow);
        }
        text.line(atlas, &line, x, y, colour);
    }
}

/// A module's words ([`Kind::Text`]: Nick Hider's name) are set in a small form over the
/// veiled world; Ruthenium Options is put away while it shows, and comes back on the
/// module's page when it closes.
impl Menu {
    /// Opens the form for setting `setting` of module `module`, if that is words.
    pub(super) fn mod_text_open(&mut self, module: usize, setting: usize) {
        let Some(scale) = self.scale else { return };
        let Some(m) = MODULES.get(module) else { return };
        let Some(def) = m.settings().get(setting) else {
            return;
        };
        let Kind::Text { default, max } = def.kind else {
            return;
        };
        self.mods.editor_text = None;
        let over_world = self.mods.hub_over_world;
        let value = self.mods.profile.state(module).text(setting).to_owned();
        self.hub_keep_query();
        self.hub_gone();
        let spec = ruthenium_ui::modern::FormSpec {
            title: m.name().into(),
            message: vec![def.detail.into()],
            centre: Default::default(),
            code: None,
            fields: vec![ruthenium_ui::modern::Field {
                label: def.label.into(),
                value,
                max,
                hint: default.into(),
            }],
            buttons: vec![
                super::button("Done", ruthenium_ui::modern::Action::Confirm),
                super::button("Cancel", ruthenium_ui::modern::Action::Cancel),
            ],
        };
        let form = ruthenium_ui::modern::FormScreen::new(scale, &self.fonts, spec);
        self.transition.change_screen();
        self.screen = Screen::Form(
            super::FormKind::ModuleText {
                module,
                setting,
                over_world,
            },
            Box::new(form),
            ruthenium_net::server_list::PackStatus::Prompt,
        );
    }

    /// The form for a module's words closed, with them (`Some`) when Done was pressed:
    /// nothing at all is the words it starts with. Ruthenium Options comes back on the
    /// module's page, or the editor if the form was opened from there (the change a step
    /// of its undo).
    pub(super) fn mod_text_done(
        &mut self,
        module: usize,
        setting: usize,
        over_world: bool,
        text: Option<String>,
    ) {
        let def = MODULES.get(module).and_then(|m| m.settings().get(setting));
        if let (Some(text), Some(Kind::Text { default, max })) = (text, def.map(|d| d.kind)) {
            let text = ruthenium_mods::profile::text_clean(&text, max)
                .unwrap_or_else(|| default.to_owned());
            let state = self.mods.profile.state_mut(module);
            if state.texts[setting] != text {
                state.texts[setting] = text;
                self.mods.changed = Some(Instant::now());
            }
        }
        if let Some(before) = self.mods.editor_text.take() {
            let m = &mut self.mods;
            m.editor.changed(module, Some(setting), before, &m.profile);
            m.editor.seal();
            self.hud_editor_back();
            return;
        }
        let Some(scale) = self.scale else { return };
        self.open_hub(scale, HubView::Module(module));
        self.mods.hub_over_world = over_world;
        self.hub_restore_query();
    }

    /// Ruthenium Options' search is kept while a form takes the window's place.
    pub(super) fn hub_keep_query(&mut self) {
        self.mods.hub_query = self
            .mods
            .hub
            .as_ref()
            .map(|h| h.query().to_owned())
            .unwrap_or_default();
    }

    /// Ruthenium Options came back after a form: its search as it was.
    pub(super) fn hub_restore_query(&mut self) {
        let words = std::mem::take(&mut self.mods.hub_query);
        if let Some(hub) = &mut self.mods.hub
            && !words.is_empty()
        {
            hub.set_query(&words, &self.fonts);
        }
    }
}

#[cfg(test)]
mod tests {
    use ruthenium_mods::{Anchor, Measure, Placement};
    use ruthenium_ui::hud::HudExtras;
    use ruthenium_ui::modern::Action as Button;
    use ruthenium_ui::text::Fonts;

    #[test]
    fn the_space_looks_top_layer_comes_apart_from_the_modules() {
        use ruthenium_ui::text::GlyphAtlas;
        let fonts = Fonts::new(&ruthenium_ui::modern::WEIGHTS);
        let atlas = GlyphAtlas::new(1024);
        let mut extras = HudExtras::new();
        // A module's ground and words, then the editor's label over them.
        extras.slab(0.0, 0.0, 40.0, 10.0, 3.0, 0xA00C_0F1C);
        extras.space_text(format_args!("12 ms"), 2.0, 2.0, 0x40FF_FFFF, false);
        extras.begin_space_top();
        extras.slab(0.0, 8.0, 40.0, 18.0, 3.0, 0xE80C_0F1C);
        extras.space_text(format_args!("Ping"), 2.0, 10.0, 0xFFFF_FFFF, false);
        let mut shapes = [Vec::new(), Vec::new()];
        let mut text = [TextList::new(), TextList::new()];
        let lines = ruthenium_ui::text::LineCache::new();
        space_layer(
            &extras,
            2.0,
            (&fonts, &lines),
            &atlas,
            &mut shapes,
            &mut text,
        );
        // Each slab with its rim, in pixels, in its own layer.
        assert_eq!(shapes.each_ref().map(Vec::len), [2, 2]);
        assert_eq!(shapes[0][0].rect, [0.0, 0.0, 80.0, 20.0]);
        assert_eq!(shapes[1][0].rect, [0.0, 16.0, 80.0, 36.0]);
        // Each line in its own (the atlas has none of their glyphs yet: asked for).
        let [low, top] = text.each_mut().map(TextList::take_missing);
        assert!(!low.is_empty() && !top.is_empty());
        assert_ne!(low, top);
        // Nothing on the top layer: all in the first.
        let mut extras = HudExtras::new();
        extras.slab(0.0, 0.0, 40.0, 10.0, 3.0, 0xA00C_0F1C);
        space_layer(
            &extras,
            2.0,
            (&fonts, &lines),
            &atlas,
            &mut shapes,
            &mut text,
        );
        assert_eq!(shapes.each_ref().map(Vec::len), [2, 0]);
    }

    use super::super::SCANCODE_TAB;
    use super::*;
    use crate::account::Accounts;
    use crate::settings::SettingsFile;

    struct NoClipboard;

    impl super::super::Clipboard for NoClipboard {
        fn get(&self) -> Option<String> {
            None
        }

        fn set(&self, _: &str) {}
    }

    /// Six units a character, as the game's font is for most.
    struct Sixes;

    impl Measure for Sixes {
        fn width(&self, text: &str) -> f32 {
            6.0 * text.chars().count() as f32
        }
    }

    const SIZE: (u32, u32) = (1920, 1080);

    #[test]
    fn playtime_counts_from_the_world_of_each_session() {
        use std::time::Duration;
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut since = None;
        // Joining: nothing until the world shows.
        assert_eq!(playtime_frame(&mut since, 1, false, at(0)), None);
        assert_eq!(
            playtime_frame(&mut since, 1, true, at(5)),
            Some(Duration::ZERO)
        );
        assert_eq!(
            playtime_frame(&mut since, 1, true, at(65)),
            Some(Duration::from_secs(60))
        );
        // A screen over the world, or a respawn's moment without a world, still counts.
        assert_eq!(
            playtime_frame(&mut since, 1, false, at(70)),
            Some(Duration::from_secs(65))
        );
        // A new join (or a transfer) is a new session: from its own world again.
        assert_eq!(playtime_frame(&mut since, 2, false, at(80)), None);
        assert_eq!(
            playtime_frame(&mut since, 2, true, at(90)),
            Some(Duration::ZERO)
        );
        assert_eq!(
            playtime_frame(&mut since, 2, true, at(93)),
            Some(Duration::from_secs(3))
        );
    }

    #[test]
    fn effects_are_named_with_their_level_as_the_inventory_names_them() {
        let lang: std::collections::HashMap<String, String> = [
            ("effect.minecraft.speed", "Vitesse"),
            ("enchantment.level.2", "II"),
            ("enchantment.level.10", "X"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let named = |id, amplifier| effects_name(id, amplifier, Some(&lang));
        // Level I is not written, nor anything past X.
        assert_eq!(named(0, 0), "Vitesse");
        assert_eq!(named(0, 1), "Vitesse II");
        assert_eq!(named(0, 9), "Vitesse X");
        assert_eq!(named(0, 10), "Vitesse");
        // Without a translation: the name's words, the level in Roman numerals.
        assert_eq!(named(15, 2), "Night Vision III");
        assert_eq!(effects_name(9, 3, None), "Regeneration IV");
        assert_eq!(effects_name(400, 0, None), "Unknown");
    }

    #[test]
    fn biomes_are_named_by_the_language_else_by_their_path() {
        let lang: std::collections::HashMap<String, String> = [
            ("biome.minecraft.dark_forest", "Dark Forest"),
            ("biome.terralith.cave.deep_caves", "Deep Caves"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into();
        let named = |id| biome_name(id, Some(&lang));
        assert_eq!(named("minecraft:dark_forest"), "Dark Forest");
        assert_eq!(named("terralith:cave/deep_caves"), "Deep Caves");
        assert_eq!(named("minecraft:the_void"), "The Void");
        assert_eq!(named("eden:ash/glowing__fields"), "Glowing Fields");
        assert_eq!(biome_name("plains", None), "Plains");
    }

    /// Another language, with the player standing where they were: named again in it.
    #[test]
    fn the_biome_is_named_again_in_another_language() {
        let lang = |name: &str| {
            let words = [("biome.minecraft.plains".to_owned(), name.to_owned())];
            Some(std::sync::Arc::new(std::collections::HashMap::from(words)))
        };
        let shown = |m: &Mods| m.biome.as_ref().map(|(_, name)| name.clone());
        let mut m = Mods::new();
        m.name_in(lang("Plains"));
        m.name_biome("minecraft:plains");
        m.effects_names.push((0, 0, "Speed".into()));
        assert_eq!(shown(&m).as_deref(), Some("Plains"));
        // The same one: nothing is named again.
        m.name_in(m.names_lang.clone());
        assert_eq!(m.effects_names.len(), 1);
        m.name_in(lang("Ebene"));
        assert!(m.effects_names.is_empty());
        m.name_biome("minecraft:plains");
        assert_eq!(shown(&m).as_deref(), Some("Ebene"));
    }

    /// A frame of the editor without a renderer: the pointer is followed, then the
    /// modules are laid out on the GUI of a 1920 by 1080 window (480 by 270 units).
    fn frame(m: &mut Menu) {
        let view = m.mods_before_frame(SIZE, SIZE);
        assert_eq!((view.screen, view.px), ([480.0, 270.0], 4.0));
        let names = KeyNames::default();
        let cx = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        let server = ServerPolicy::default();
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server: &server,
        };
        let mut out = HudExtras::new();
        let view = View {
            editing: true,
            ..view
        };
        let mods = &mut m.mods;
        lay_out(
            &mods.profile,
            &cx,
            &gate,
            view,
            &Sixes,
            None,
            &mut out,
            &mut mods.layout,
        );
    }

    /// The pointer goes to a place in GUI units, and a frame follows.
    fn point(m: &mut Menu, x: f32, y: f32) {
        m.mouse_moved(4.0 * x, 4.0 * y, 0.0, 0.0);
        frame(m);
    }

    fn left(m: &mut Menu, down: bool) {
        let (ux, uy) = m.hud_editor_pointer().unwrap();
        m.hud_editor_button(1, down, ux, uy, false);
    }

    fn menu() -> Menu {
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout(SIZE);
        m.screen = Screen::Game;
        m
    }

    fn key(m: &mut Menu, code: u32, shift: bool, shortcut: bool) {
        m.key(code, true, false, shift, shortcut, &NoClipboard);
        m.key(code, false, false, shift, shortcut, &NoClipboard);
    }

    /// The editor's card and panel drawn, a second on, nothing to draw them with.
    fn draw(m: &mut Menu) -> Option<HudPanelEvent> {
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        let pointer = m.hud_editor_pointer();
        m.mods
            .draw_hud_editor(pointer, 1.0, (None, &m.fonts), None, &mut shapes, &mut text)
    }

    /// A click at `r`'s middle (UI units).
    fn click_ui(m: &mut Menu, r: ruthenium_ui::modern::Rect) {
        let (x, y) = (r.x + 0.5 * r.w, r.y + 0.5 * r.h);
        m.hud_editor_button(1, true, x, y, false);
        m.hud_editor_button(1, false, x, y, false);
    }

    fn panel(m: &Menu) -> &HudPanel {
        m.mods.panel.as_ref().unwrap()
    }

    #[test]
    fn the_panel_searches_the_modules_and_has_the_typing_until_escape() {
        let mut m = menu();
        let fps = by_id("fps").unwrap();
        m.open_hud_editor();
        frame(&mut m);
        assert!(!panel(&m).hidden() && panel(&m).module().is_none());
        assert_eq!(
            panel(&m).found().len(),
            MODULES.len(),
            "every module, on and off"
        );
        // Ctrl+F: the search has the focus and the typing.
        key(&mut m, SCANCODE_F, false, true);
        assert!(panel(&m).searching() && m.wants_text_input());
        m.text_input("fps");
        let found = panel(&m).found().to_vec();
        assert!(found.contains(&fps) && found.len() < MODULES.len());
        assert_eq!(found, search_modules("fps"));
        // The editor's letters type: no grid, nothing reset.
        key(&mut m, SCANCODE_G, false, false);
        assert!(!m.settings.settings.hud_editor.grid && m.mods.editor.grid().is_none());
        // Enter selects the first found, and the panel shows it.
        let first = found[0];
        key(&mut m, SCANCODE_RETURN, false, false);
        assert_eq!(m.mods.editor.selected(), Some(first));
        frame(&mut m);
        assert_eq!(panel(&m).module(), Some(first));
        assert!(!m.wants_text_input());
        // Ctrl+F again: nothing selected, the list; the first Escape leaves the search,
        // the second closes the editor.
        key(&mut m, SCANCODE_F, false, true);
        assert!(m.mods.editor.selection().is_empty() && panel(&m).searching());
        frame(&mut m);
        assert!(panel(&m).module().is_none());
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::HudEditor) && !panel(&m).searching());
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::Game));
        // A click on a row of the list selects its module; one on its switch turns it on.
        m.open_hud_editor();
        frame(&mut m);
        let k = panel(&m).found().iter().position(|&i| i == fps).unwrap();
        let switch = panel(&m).row_switch_rect(k);
        click_ui(&mut m, switch);
        assert!(m.mods.profile.state(fps).enabled);
        assert!(m.mods.editor.selection().is_empty());
        let row = panel(&m).row_rect(k);
        click_ui(&mut m, row);
        assert_eq!(m.mods.editor.selected(), Some(fps));
        assert_eq!(m.take_clicks(), 2);
        // A step back turns it off again.
        key(&mut m, SCANCODE_Z, false, true);
        assert!(!m.mods.profile.state(fps).enabled);
    }

    #[test]
    fn a_module_s_rows_on_the_panel_change_it_as_steps_of_the_undo() {
        let mut m = menu();
        // A module with a setting of a few values.
        let few = |d: &ruthenium_mods::SettingDef| {
            !matches!(d.kind, Kind::Colour) && (3..100).contains(&d.kind.values())
        };
        let fps = MODULES
            .iter()
            .position(|d| d.settings().iter().any(few))
            .unwrap();
        m.open_hud_editor();
        frame(&mut m);
        m.hud_editor_panel_event(HudPanelEvent::Select(fps));
        frame(&mut m);
        assert_eq!(panel(&m).module(), Some(fps));
        // Its Show switch.
        let show = panel(&m).rows().unwrap().row_rect(0);
        click_ui(&mut m, show);
        assert!(m.mods.profile.state(fps).enabled);
        // A setting changed twice before the button goes up is one step.
        let (k, def) = MODULES[fps]
            .settings()
            .iter()
            .enumerate()
            .find(|(_, d)| few(d))
            .unwrap();
        let was = m.mods.profile.state(fps).values[k];
        let other = |v: usize| (v + 1) % def.kind.values();
        let (a, b) = (other(was), other(other(was)));
        for value in [a, b] {
            m.hud_editor_panel_event(HudPanelEvent::Setting {
                module: fps,
                setting: k,
                value,
            });
        }
        m.mods.panel_pressed = true;
        m.hud_editor_button(1, false, 0.0, 0.0, false);
        assert_eq!(m.mods.profile.state(fps).values[k], b);
        key(&mut m, SCANCODE_Z, false, true);
        assert_eq!(m.mods.profile.state(fps).values[k], was);
        assert!(m.mods.profile.state(fps).enabled);
        // The panel shows what the steps back did, and the right button's switch.
        frame(&mut m);
        let rows = panel(&m).rows().unwrap();
        assert_eq!(rows.value(k + 1), Some(was));
        key(&mut m, SCANCODE_Z, false, true);
        frame(&mut m);
        assert_eq!(panel(&m).rows().unwrap().value(0), Some(0));
        // Values past the end are kept in range.
        m.hud_editor_panel_event(HudPanelEvent::Setting {
            module: fps,
            setting: k,
            value: 999,
        });
        assert_eq!(m.mods.profile.state(fps).values[k], def.kind.values() - 1);
        // Back to the list: nothing selected.
        m.hud_editor_panel_event(HudPanelEvent::Back);
        frame(&mut m);
        assert!(m.mods.editor.selection().is_empty() && panel(&m).module().is_none());
    }

    #[test]
    fn several_selected_line_up_from_the_panel_and_it_keeps_away_from_them() {
        let mut m = menu();
        m.open_hud_editor();
        frame(&mut m);
        let ids: Vec<usize> = m
            .mods
            .layout
            .placed
            .iter()
            .take(3)
            .map(|p| p.module)
            .collect();
        assert_eq!(ids.len(), 3);
        key(&mut m, SCANCODE_ESCAPE, false, false);
        // The others off, and out of the way.
        for i in 0..MODULES.len() {
            let state = m.mods.profile.state_mut(i);
            state.enabled = false;
            state.placement = Placement::new(Anchor::BottomLeft, 0.0, 0.0);
        }
        for (k, &i) in ids.iter().enumerate() {
            let state = m.mods.profile.state_mut(i);
            state.enabled = true;
            state.placement = Placement::new(
                Anchor::TopRight,
                -10.0 - 30.0 * k as f32,
                100.0 + 30.0 * k as f32,
            );
        }
        // (A frame in the world first, as the editor opens after one.)
        frame(&mut m);
        m.open_hud_editor();
        frame(&mut m);
        // They stand at the right: the panel goes left, where it hides fewer.
        draw(&mut m);
        assert_eq!(
            panel(&m).side(),
            ruthenium_ui::modern::hud_panel::Side::Left
        );
        // Shift+click adds to what is selected.
        let rect = |m: &Menu, i: usize| {
            let p = m.mods.layout.placed.iter().find(|p| p.module == i).unwrap();
            p.rect
        };
        let r0 = rect(&m, ids[0]);
        point(&mut m, r0.x + 2.0, r0.y + 2.0);
        left(&mut m, true);
        left(&mut m, false);
        m.key(SHIFT[0], true, false, true, false, &NoClipboard);
        let r1 = rect(&m, ids[1]);
        point(&mut m, r1.x + 2.0, r1.y + 2.0);
        left(&mut m, true);
        left(&mut m, false);
        m.key(SHIFT[0], false, false, false, false, &NoClipboard);
        assert_eq!(m.mods.editor.selection(), &ids[..2]);
        // The panel lines them up, and on the left: they stand on the right.
        frame(&mut m);
        for _ in 0..3 {
            draw(&mut m);
        }
        assert_eq!(
            panel(&m).side(),
            ruthenium_ui::modern::hud_panel::Side::Left
        );
        m.hud_editor_panel_event(HudPanelEvent::Arrange(Arrange::Right));
        frame(&mut m);
        let (a, b) = (rect(&m, ids[0]), rect(&m, ids[1]));
        assert!((a.x + a.w - (b.x + b.w)).abs() < 1e-3, "{a:?} {b:?}");
        // Ctrl+A: every module shown; three can spread out.
        key(&mut m, SCANCODE_A, false, true);
        assert_eq!(m.mods.editor.selection().len(), m.mods.layout.placed.len());
        frame(&mut m);
        assert!(panel(&m).module().is_none());
        // Each is one step back.
        key(&mut m, SCANCODE_Z, false, true);
        frame(&mut m);
        let (a, b) = (rect(&m, ids[0]), rect(&m, ids[1]));
        assert!((a.x + a.w - (b.x + b.w)).abs() > 1.0);
    }

    #[test]
    fn the_editor_works_without_a_mouse() {
        let mut m = menu();
        let fps = by_id("fps").unwrap();
        m.mods.profile.state_mut(fps).enabled = true;
        m.open_hud_editor();
        frame(&mut m);
        // Tab and Shift+Tab go through the modules one by one.
        key(&mut m, SCANCODE_TAB, false, false);
        let first = m.mods.editor.selected().unwrap();
        key(&mut m, SCANCODE_TAB, false, false);
        assert_ne!(m.mods.editor.selected(), Some(first));
        key(&mut m, SCANCODE_TAB, true, false);
        assert_eq!(m.mods.editor.selected(), Some(first));
        m.mods.editor.select(&[fps]);
        frame(&mut m);
        // + and - make it larger and smaller, as one step back.
        let scale = |m: &Menu| m.mods.profile.state(fps).placement.scale;
        key(&mut m, 46, false, false);
        key(&mut m, 46, false, false);
        assert!((scale(&m) - 1.1).abs() < 1e-4, "{}", scale(&m));
        key(&mut m, 45, false, false);
        assert!((scale(&m) - 1.05).abs() < 1e-4);
        key(&mut m, SCANCODE_Z, false, true);
        assert_eq!(scale(&m), 1.0);
        // Space hides it and shows it again.
        key(&mut m, SCANCODE_SPACE, false, false);
        assert!(!m.mods.profile.state(fps).enabled);
        key(&mut m, SCANCODE_SPACE, false, false);
        assert!(m.mods.profile.state(fps).enabled);
        // Enter: its rows on the panel take the keys (the panel shown); Enter on Show
        // hides it, Down goes on to its settings.
        m.hud_editor_panel_event(HudPanelEvent::Shown(false));
        m.mods.panel.as_mut().unwrap().set_hidden(true);
        key(&mut m, SCANCODE_RETURN, false, false);
        assert!(panel(&m).rows_focused() && !panel(&m).hidden());
        assert_eq!(panel(&m).module(), Some(fps));
        assert!(m.settings.settings.hud_editor.panel);
        key(&mut m, SCANCODE_RETURN, false, false);
        assert!(!m.mods.profile.state(fps).enabled);
        key(&mut m, SCANCODE_DOWN, false, false);
        assert_eq!(panel(&m).rows().unwrap().focused(), Some(1));
        // Escape leaves the rows, then lets go of the module, then closes the editor.
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(!panel(&m).rows_focused() && m.mods.editor.selected() == Some(fps));
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::HudEditor) && m.mods.editor.selection().is_empty());
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(!matches!(m.screen, Screen::HudEditor));
    }

    #[test]
    fn the_right_button_and_the_menu_key_open_the_editor_s_menu() {
        use editor_menu::EditorItem;
        let mut m = menu();
        let fps = by_id("fps").unwrap();
        m.mods.profile.state_mut(fps).enabled = true;
        m.open_hud_editor();
        frame(&mut m);
        // On a module: what can be done to it, its key beside each.
        point(&mut m, 10.0, 8.0);
        m.other_mouse_button(3, true);
        let c = m.mods.context.as_ref().unwrap();
        assert_eq!(m.mods.editor.selected(), Some(fps));
        assert_eq!(
            c.items,
            [
                EditorItem::Toggle,
                EditorItem::Settings,
                EditorItem::Larger,
                EditorItem::Smaller,
                EditorItem::Reset
            ]
        );
        // Larger, by the pointer.
        let row = c.menu.row_rect(2);
        click_ui(&mut m, row);
        assert!(m.mods.context.is_none());
        assert!((m.mods.profile.state(fps).placement.scale - 1.05).abs() < 1e-4);
        // A press off the menu closes it and does nothing else.
        m.other_mouse_button(3, true);
        let r = m.mods.context.as_ref().unwrap().menu.rect();
        m.hud_editor_button(1, true, r.x - 20.0, r.y, false);
        m.hud_editor_button(1, false, r.x - 20.0, r.y, false);
        assert!(m.mods.context.is_none() && !m.mods.editor.dragging());
        assert_eq!(m.mods.editor.selected(), Some(fps));
        // Shift+F10 with it selected: the same menu, its first row focused; Escape
        // closes the menu, not the editor.
        key(&mut m, 67, true, false);
        let c = m.mods.context.as_ref().unwrap();
        assert_eq!(
            (c.items[0], c.menu.focused()),
            (EditorItem::Toggle, Some(0))
        );
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(m.mods.context.is_none() && matches!(m.screen, Screen::HudEditor));
        assert_eq!(m.mods.editor.selected(), Some(fps));
        // Nothing selected, the menu key: the editor's own; Down and Enter turn the grid
        // on.
        key(&mut m, SCANCODE_ESCAPE, false, false);
        key(&mut m, 101, false, false);
        let c = m.mods.context.as_ref().unwrap();
        assert_eq!(
            c.items[..3],
            [EditorItem::SelectAll, EditorItem::Grid, EditorItem::Panel]
        );
        key(&mut m, SCANCODE_DOWN, false, false);
        key(&mut m, SCANCODE_RETURN, false, false);
        assert!(m.mods.context.is_none() && m.settings.settings.hud_editor.grid);
        // The wheel closes it too; Undo there takes the step back.
        key(&mut m, 101, false, false);
        m.hud_editor_wheel(1.0);
        assert!(m.mods.context.is_none());
        key(&mut m, 101, false, false);
        let undo = m
            .mods
            .context
            .as_ref()
            .unwrap()
            .items
            .iter()
            .position(|i| *i == EditorItem::Undo)
            .unwrap();
        for _ in 0..undo {
            key(&mut m, SCANCODE_DOWN, false, false);
        }
        key(&mut m, SCANCODE_RETURN, false, false);
        assert_eq!(m.mods.profile.state(fps).placement.scale, 1.0);
        // Drawn over the rest.
        key(&mut m, 101, false, false);
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        let pointer = m.hud_editor_pointer();
        m.mods
            .draw_hud_editor(pointer, 1.0, (None, &m.fonts), None, &mut shapes, &mut text);
        let menu = m.mods.context.as_ref().unwrap().menu.rect();
        let last = shapes.shapes().last().unwrap().rect;
        assert!(last[0] >= menu.x * m.scale.unwrap().px - 1.0);
    }

    #[test]
    fn the_hud_editor_s_key_opens_and_closes_it_once_bound() {
        let mut m = menu();
        // Unbound at first: nothing. (H is F3+H's too, which leaves it free.)
        assert!(!m.hud_editor_key_is(SCANCODE_H));
        m.settings
            .settings
            .keys
            .set(Action::HudEditor, Key::scancode(SCANCODE_H));
        m.key(SCANCODE_H, true, false, false, false, &NoClipboard);
        m.key(SCANCODE_H, false, false, false, false, &NoClipboard);
        assert!(matches!(m.screen, Screen::HudEditor));
        key(&mut m, SCANCODE_H, false, false);
        assert!(matches!(m.screen, Screen::Game));
        // A game's binding on the same key: the key is the game's.
        m.settings
            .settings
            .keys
            .set(Action::Inventory, Key::scancode(SCANCODE_H));
        assert!(!m.hud_editor_key_is(SCANCODE_H));
        // Ruthenium Options' key can move too (to K, which nothing else has).
        const SCANCODE_K: u32 = 14;
        m.settings
            .settings
            .keys
            .set(Action::RutheniumOptions, Key::scancode(SCANCODE_K));
        assert!(m.options_key(SCANCODE_K) && !m.options_key(SCANCODE_RIGHT_SHIFT));
        key(&mut m, SCANCODE_K, false, false);
        assert!(matches!(m.screen, Screen::Hub));
        key(&mut m, SCANCODE_K, false, false);
        assert!(matches!(m.screen, Screen::Game));
        // G is the game's (Quick Actions): not there.
        m.settings
            .settings
            .keys
            .set(Action::RutheniumOptions, Key::scancode(SCANCODE_G));
        assert!(!m.options_key(SCANCODE_G));
    }

    #[test]
    fn every_module_s_rows_fit_the_panel() {
        let mut m = menu();
        m.open_hud_editor();
        let mut cut = Vec::new();
        for (i, module) in MODULES.iter().enumerate() {
            let fonts = &m.fonts;
            let panel = m.mods.panel.as_mut().unwrap();
            panel.show_module(i, fonts);
            let rows = panel.rows().unwrap();
            cut.extend(
                rows.cut_off()
                    .iter()
                    .map(|l| format!("{}: {l}", module.name())),
            );
        }
        assert_eq!(cut, Vec::<String>::new());
    }

    #[test]
    fn g_turns_the_grid_on_and_h_hides_the_panel_both_kept_for_the_next_time() {
        let mut m = menu();
        let fps = by_id("fps").unwrap();
        m.mods.profile.state_mut(fps).enabled = true;
        m.open_hud_editor();
        frame(&mut m);
        key(&mut m, SCANCODE_G, false, false);
        assert!(m.settings.settings.hud_editor.grid);
        assert_eq!(m.mods.editor.grid(), Some(8.0));
        assert_eq!(panel(&m).grid_rows().value(0), Some(1));
        // The panel's size row: 16 apart.
        m.hud_editor_panel_event(HudPanelEvent::GridSize(2));
        assert_eq!(m.settings.settings.hud_editor.grid_size, 16);
        assert_eq!(m.mods.editor.grid(), Some(16.0));
        // Arrows go by the grid's lines.
        m.mods.editor.select(&[fps]);
        frame(&mut m);
        key(&mut m, SCANCODE_RIGHT, false, false);
        frame(&mut m);
        let p = m
            .mods
            .layout
            .placed
            .iter()
            .find(|p| p.module == fps)
            .unwrap();
        assert_eq!(p.rect.x % 16.0, 0.0, "{:?}", p.rect);
        key(&mut m, SCANCODE_H, false, false);
        assert!(panel(&m).hidden() && !m.settings.settings.hud_editor.panel);
        // Closed and opened again: as they were left.
        key(&mut m, SCANCODE_ESCAPE, false, false);
        m.open_hud_editor();
        assert!(panel(&m).hidden() && m.mods.editor.grid() == Some(16.0));
        // Ctrl+F shows it again.
        key(&mut m, SCANCODE_F, false, true);
        assert!(!panel(&m).hidden() && m.settings.settings.hud_editor.panel);
    }

    #[test]
    fn words_set_from_the_panel_come_back_to_the_editor_as_a_step() {
        let mut m = menu();
        let (module, setting) = MODULES
            .iter()
            .enumerate()
            .find_map(|(i, d)| {
                let k = d
                    .settings()
                    .iter()
                    .position(|s| matches!(s.kind, Kind::Text { .. }))?;
                Some((i, k))
            })
            .unwrap();
        m.open_hud_editor();
        frame(&mut m);
        m.hud_editor_panel_event(HudPanelEvent::Select(module));
        frame(&mut m);
        m.hud_editor_panel_event(HudPanelEvent::Pressed { module, setting });
        assert!(matches!(
            m.screen,
            Screen::Form(super::super::FormKind::ModuleText { .. }, ..)
        ));
        // The editor waits behind the form.
        frame(&mut m);
        assert!(m.mods.bar.is_some() && m.mods.panel.is_some());
        let was = m.mods.profile.state(module).text(setting).to_owned();
        m.mod_text_done(module, setting, false, Some("Someone".into()));
        assert!(matches!(m.screen, Screen::HudEditor) && m.mods.hub.is_none());
        assert_eq!(m.mods.profile.state(module).text(setting), "Someone");
        assert_eq!(m.mods.editor.selected(), Some(module));
        key(&mut m, SCANCODE_Z, false, true);
        assert_eq!(m.mods.profile.state(module).text(setting), was);
        // From Ruthenium Options, the form goes back there.
        key(&mut m, SCANCODE_ESCAPE, false, false);
        m.mod_text_open(module, setting);
        m.mod_text_done(module, setting, false, None);
        assert!(matches!(m.screen, Screen::Hub));
    }

    #[test]
    fn the_view_modules_reach_the_camera_through_the_menu() {
        let mut m = menu();
        let zoom = by_id("zoom").unwrap();
        let fov = by_id("fov").unwrap();
        // Off: the game's field of view, and the zoom's key and the wheel do nothing.
        m.settings.settings.game.fov = 80;
        assert_eq!((m.fov_degrees(), m.zoom_divisor()), (80.0, 1.0));
        key(&mut m, 6, false, false);
        m.key(6, true, false, false, false, &NoClipboard);
        m.game_frame(&|| None);
        assert_eq!(m.zoom_divisor(), 1.0);
        assert!(!m.zoom_wheel(1.0));
        m.key(6, false, false, false, false, &NoClipboard);
        // On (without the glide): four times while its key is held, the wheel its own.
        m.mods.profile.state_mut(zoom).enabled = true;
        m.mods.profile.state_mut(zoom).values[4] = 0;
        m.game_frame(&|| None);
        assert_eq!(m.zoom_divisor(), 1.0);
        m.key(6, true, false, false, false, &NoClipboard);
        m.game_frame(&|| None);
        assert_eq!(m.zoom_divisor(), 4.0);
        m.wheel(1.0, (0.0, 1.0));
        m.game_frame(&|| None);
        assert_eq!(m.zoom_divisor(), 5.0);
        // A screen over the world lets go of it.
        m.open_hud_editor();
        m.game_frame(&|| None);
        assert_eq!(m.zoom_divisor(), 1.0);
        m.enter_game();
        m.key(6, false, false, false, false, &NoClipboard);
        m.game_frame(&|| None);
        // Not on a server that turns it off.
        m.mods.server = std::sync::Arc::new(ServerPolicy::disabling(&["zoom"]));
        m.key(6, true, false, false, false, &NoClipboard);
        m.game_frame(&|| None);
        assert_eq!(m.zoom_divisor(), 1.0);
        // The FOV Changer's own field of view, within the game's range.
        m.mods.profile.state_mut(fov).enabled = true;
        assert_eq!(m.fov_degrees(), 80.0);
        m.mods.profile.state_mut(fov).values[0] = 1;
        m.mods.profile.state_mut(fov).values[1] = 80;
        assert_eq!(m.fov_degrees(), 110.0);
    }

    #[test]
    fn keys_are_named_as_short_as_a_key_has_room_for() {
        let short = |key, system| short_name(key, system);
        assert_eq!(short(Key::Keyboard(26), Some("W")), "W");
        assert_eq!(short(Key::Keyboard(225), Some("Left Shift")), "LS");
        assert_eq!(short(Key::Keyboard(92), Some("Keypad 4")), "K4");
        assert_eq!(short(Key::Keyboard(44), Some("Space")), "Spa");
        assert_eq!(short(Key::Keyboard(82), Some("Up")), "Up");
        assert_eq!(short(Key::Keyboard(300), None), "K30");
        assert_eq!(short(Key::Keyboard(7), None), "D");
        assert_eq!(short(Key::Keyboard(39), Some("")), "0");
        assert_eq!(short(Key::Mouse(1), None), "LMB");
        assert_eq!(short(Key::Mouse(3), None), "RMB");
        assert_eq!(short(Key::Mouse(2), None), "MMB");
        assert_eq!(short(Key::Mouse(5), None), "M5");
        assert_eq!(short(Key::UNBOUND, None), "-");
        // The Keystrokes module's follow the bindings.
        let mut m = menu();
        assert_eq!(m.mods.names, KeyNames::default());
        m.set_key_names(Box::new(|v| (v == 9).then(|| "f".to_owned())));
        m.settings
            .settings
            .keys
            .set(Action::Forward, Key::scancode(9));
        m.settings.settings.keys.set(Action::Use, Key::Mouse(4));
        m.mods_keys_changed();
        assert_eq!(
            (
                m.mods.names.forward.as_str(),
                m.mods.names.use_item.as_str()
            ),
            ("F", "M4")
        );
    }

    #[test]
    fn the_profile_is_read_and_written_and_a_newer_file_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let path = hud_profile_path(tmp.path());
        let mut mods = Mods::new();
        // No file: the default profile, and no file until something changes.
        mods.load(Some(path.clone()));
        assert_eq!(mods.profile, Profile::default());
        mods.save();
        assert!(!path.exists());
        mods.profile.state_mut(0).enabled = true;
        mods.save();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(Profile::parse(&text).as_ref(), Ok(&mods.profile));
        let mut again = Mods::new();
        again.load(Some(path.clone()));
        assert!(again.profile.state(0).enabled);
        // A newer version's file is not written over, whatever changes.
        let newer = "schema = 99\n[hud.fps]\nenabled = true\nshape = \"round\"\n";
        std::fs::write(&path, newer).unwrap();
        let mut mods = Mods::new();
        mods.load(Some(path.clone()));
        assert_eq!(mods.profile, Profile::default());
        mods.profile.state_mut(1).enabled = true;
        mods.save();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
        // A broken one gives the defaults, and is kept beside the next one written.
        std::fs::write(&path, "[hud\n").unwrap();
        let mut mods = Mods::new();
        mods.load(Some(path.clone()));
        mods.profile.state_mut(1).enabled = true;
        mods.save();
        assert!(Profile::parse(&std::fs::read_to_string(&path).unwrap()).is_ok());
        let read = |name: &str| std::fs::read_to_string(path.with_file_name(name)).unwrap();
        assert_eq!(read("default.toml_broken"), "[hud\n");
        let told = mods.take_trouble().unwrap().1;
        assert!(told.contains("default.toml_broken"), "{told}");
        assert_eq!(mods.take_trouble(), None);
        // Later saves leave that copy, and a broken file gives the profile before it.
        mods.profile.state_mut(2).enabled = true;
        mods.save();
        mods.profile.state_mut(3).enabled = true;
        mods.save();
        assert_eq!(read("default.toml_broken"), "[hud\n");
        std::fs::write(&path, "").unwrap();
        let mut mods = Mods::new();
        mods.load(Some(path.clone()));
        let on = |i| mods.profile.state(i).enabled;
        assert!(on(1) && on(2) && !on(3), "the one saved before");
        let before = read("default.toml_old");
        mods.profile.state_mut(4).enabled = true;
        mods.save();
        assert_eq!(read("default.toml_old"), before);
    }

    #[test]
    fn the_editor_opens_over_the_world_and_keeps_what_was_done_in_it() {
        let tmp = tempfile::tempdir().unwrap();
        let path = hud_profile_path(tmp.path());
        let mut m = menu();
        m.set_hud_profile(Some(path.clone()));
        let fps = ruthenium_mods::module::by_id("fps").unwrap();
        // It opens over the world: the mouse is free, and the world's keys are let go.
        assert!(m.wants_mouse_grab());
        m.open_hud_editor();
        assert!(matches!(m.screen, Screen::HudEditor) && !m.wants_mouse_grab());
        assert!(!m.in_world() && m.mods.bar.is_some());
        frame(&mut m);
        // (Zoom's text is off until asked for: nothing of it to place.)
        let on_hud = MODULES
            .iter()
            .filter(|m| m.on_hud() && m.id() != "zoom")
            .count();
        assert_eq!(m.mods.layout.placed.len(), on_hud);
        // The right button opens the menu for the module under the pointer: its first
        // row shows it (it is off at first).
        point(&mut m, 10.0, 8.0);
        m.other_mouse_button(3, true);
        m.other_mouse_button(3, false);
        let row = m.mods.context.as_ref().unwrap().menu.row_rect(0);
        click_ui(&mut m, row);
        assert!(m.mods.profile.state(fps).enabled && m.mods.context.is_none());
        // Picked up six units into it and let go near the lower left corner: it is
        // placed from there. ("240 FPS" is 48 by 12.)
        left(&mut m, true);
        point(&mut m, 60.0, 250.0);
        assert!(m.mods.editor.dragging());
        left(&mut m, false);
        let placed = m.mods.profile.state(fps).placement;
        assert_eq!(
            (placed.anchor, placed.offset),
            (Anchor::BottomLeft, [54.0, -12.0])
        );
        // A unit from the left edge it meets the edge, unless Alt is held.
        left(&mut m, true);
        point(&mut m, 7.0, 250.0);
        assert_eq!(m.mods.profile.state(fps).placement.offset, [0.0, -12.0]);
        m.key(ALT[0], true, false, false, false, &NoClipboard);
        point(&mut m, 7.5, 250.0);
        m.key(ALT[0], false, false, false, false, &NoClipboard);
        assert_eq!(m.mods.profile.state(fps).placement.offset, [1.5, -12.0]);
        point(&mut m, 60.0, 250.0);
        left(&mut m, false);
        // The arrows nudge it, Shift ten times as far; the wheel over it makes it
        // larger, a finer step with Control held.
        frame(&mut m);
        key(&mut m, SCANCODE_LEFT, false, false);
        key(&mut m, SCANCODE_UP, true, false);
        assert_eq!(m.mods.profile.state(fps).placement.offset, [53.0, -22.0]);
        frame(&mut m);
        m.wheel(1.0, (0.0, 1.0));
        assert_eq!(m.mods.profile.state(fps).placement.scale, 1.05);
        m.key(CTRL[0], true, false, false, false, &NoClipboard);
        m.wheel(-2.0, (0.0, -2.0));
        m.key(CTRL[0], false, false, false, false, &NoClipboard);
        assert_eq!(m.mods.profile.state(fps).placement.scale, 1.03);
        // Steps back and again: the wheel's turns are one, the nudges another.
        key(&mut m, SCANCODE_Z, false, true);
        assert_eq!(m.mods.profile.state(fps).placement.scale, 1.0);
        key(&mut m, SCANCODE_Z, false, true);
        assert_eq!(m.mods.profile.state(fps).placement.offset, [54.0, -12.0]);
        key(&mut m, SCANCODE_Y, false, true);
        key(&mut m, SCANCODE_Z, true, true);
        let placed = m.mods.profile.state(fps).placement;
        assert_eq!((placed.offset, placed.scale), ([53.0, -22.0], 1.03));
        // R puts the selected module back where it stands by default.
        key(&mut m, SCANCODE_R, false, false);
        assert_eq!(
            m.mods.profile.state(fps).placement,
            MODULES[fps].default_placement()
        );
        key(&mut m, SCANCODE_Z, false, true);
        let kept = m.mods.profile.clone();
        // Escape lets go of the selection, then closes it: back in the world, the
        // profile in its file.
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::HudEditor) && m.mods.editor.selection().is_empty());
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::Game) && m.mods.bar.is_none());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(Profile::parse(&text), Ok(kept));
        // Ruthenium Options' key closes it too, unless a binding is on that key.
        m.open_hud_editor();
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(matches!(m.screen, Screen::Game));
        m.settings
            .settings
            .keys
            .set(Action::Sneak, Key::scancode(SCANCODE_RIGHT_SHIFT));
        m.open_hud_editor();
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(matches!(m.screen, Screen::HudEditor));
    }

    #[test]
    fn right_shift_opens_ruthenium_options_over_the_world_and_closes_it_into_it() {
        let tmp = tempfile::tempdir().unwrap();
        let path = hud_profile_path(tmp.path());
        let mut m = menu();
        m.set_hud_profile(Some(path.clone()));
        // From the world: the window, the mouse free, the world veiled as under the Game
        // Menu, and no Game Menu behind it.
        assert!(m.wants_mouse_grab());
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(matches!(m.screen, Screen::Hub) && !m.wants_mouse_grab());
        assert!(m.game_menu_open() && m.pause.is_none() && !m.in_world());
        assert_eq!(m.mods.hub.as_ref().unwrap().tab(), HubTab::Modules);
        // The key again closes it into the world, whatever shows in it; what was changed
        // is in the file.
        m.hub_event(HubEvent::Enabled {
            module: 0,
            on: true,
        });
        m.mods.hub.as_mut().unwrap().open_module(Some(0), &m.fonts);
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(matches!(m.screen, Screen::Game) && m.mods.hub.is_none());
        assert!(m.wants_mouse_grab());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(Profile::parse(&text).unwrap().state(0).enabled);
        // Opened so, Escape and Done go to the world too, not to the Game Menu.
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::Game) && m.mods.hub.is_none());
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        let done = m.mods.hub.as_ref().unwrap().done_rect();
        m.hub_button(true, done.x + 4.0, done.y + 4.0);
        m.hub_button(false, done.x + 4.0, done.y + 4.0);
        assert!(matches!(m.screen, Screen::Game));
        // From the Game Menu's button it goes back to the Game Menu, by the key too.
        m.pause();
        m.act(Button::Settings, None, &NoClipboard);
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(matches!(m.screen, Screen::Paused) && m.mods.hub.is_none());
        m.enter_game();
        // A held key does not open it again and again, and a key let go does nothing.
        m.key(SCANCODE_RIGHT_SHIFT, true, true, false, false, &NoClipboard);
        m.key(
            SCANCODE_RIGHT_SHIFT,
            false,
            false,
            false,
            false,
            &NoClipboard,
        );
        assert!(matches!(m.screen, Screen::Game));
        // With a binding on Right Shift the key is the binding's: in the world, and in
        // the window.
        m.settings
            .settings
            .keys
            .set(Action::Sneak, Key::scancode(SCANCODE_RIGHT_SHIFT));
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(matches!(m.screen, Screen::Game));
        m.pause();
        m.act(Button::Settings, None, &NoClipboard);
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(matches!(m.screen, Screen::Hub));
    }

    #[test]
    fn the_card_takes_the_presses_on_it_and_a_drag_under_way_ends_with_the_editor() {
        let mut m = menu();
        let fps = ruthenium_mods::module::by_id("fps").unwrap();
        m.open_hud_editor();
        m.mods.profile.state_mut(fps).placement = Placement::new(Anchor::Centre, 0.0, 0.0);
        frame(&mut m);
        // The module stands under the card: a press there is the card's.
        point(&mut m, 240.0, 135.0);
        assert_eq!(m.hud_editor_point(), None);
        left(&mut m, true);
        left(&mut m, false);
        assert_eq!(m.mods.editor.selected(), None);
        m.other_mouse_button(3, true);
        assert!(!m.mods.profile.state(fps).enabled && m.mods.context.is_none());
        // Reset All: back where it stands by default, in one step.
        let bar = m.mods.bar.as_ref().unwrap();
        let (reset, done) = (bar.button_rect(0), bar.button_rect(1));
        m.hud_editor_button(1, true, reset.x + 1.0, reset.y + 1.0, false);
        m.hud_editor_button(1, false, reset.x + 1.0, reset.y + 1.0, false);
        assert_eq!(m.mods.profile, Profile::default());
        assert_eq!(m.take_clicks(), 1);
        // A module held when the window loses the focus goes back.
        frame(&mut m);
        point(&mut m, 10.0, 8.0);
        left(&mut m, true);
        point(&mut m, 200.0, 40.0);
        assert_ne!(m.mods.profile, Profile::default());
        m.focus(false);
        assert_eq!(m.mods.profile, Profile::default());
        assert!(!m.mods.editor.dragging());
        // So does one held when another screen takes the editor's place.
        frame(&mut m);
        point(&mut m, 10.0, 8.0);
        left(&mut m, true);
        point(&mut m, 200.0, 40.0);
        m.container_opened();
        frame(&mut m);
        assert_eq!(m.mods.profile, Profile::default());
        assert!(m.mods.bar.is_none());
        // Done closes it.
        m.screen = Screen::Game;
        m.open_hud_editor();
        m.hud_editor_button(1, true, done.x + 1.0, done.y + 1.0, false);
        m.hud_editor_button(1, false, done.x + 1.0, done.y + 1.0, false);
        assert!(matches!(m.screen, Screen::Game));
    }

    #[test]
    fn pings_precise_rows_show_in_its_precise_mode_on_its_page_and_the_panel() {
        let mut m = menu();
        let ping = by_id("ping").unwrap();
        let key_of = |k: &str| MODULES[ping].settings().iter().position(|s| s.key == k);
        let [mode, show, jitter] = ["mode", "show", "jitter"].map(|k| key_of(k).unwrap());
        // (Rows count Show first.)
        let shown = |rows: &ruthenium_ui::modern::SettingsScreen| {
            [mode, show, jitter].map(|k| rows.row_shown(k + 1))
        };
        m.screen = Screen::Paused;
        m.act(Button::Settings, None, &NoClipboard);
        let (hub, fonts) = (m.mods.hub.as_mut().unwrap(), &m.fonts);
        hub.open_module(Some(ping), fonts);
        let rows = |m: &Menu| m.mods.hub.as_ref().unwrap().module_rows().unwrap().clone();
        assert_eq!(shown(&rows(&m)), [true, false, false]);
        // The mode's row by the keys (the first Down comes to the switch), Right: Precise.
        for _ in 0..mode + 2 {
            key(&mut m, SCANCODE_DOWN, false, false);
        }
        key(&mut m, SCANCODE_RIGHT, false, false);
        assert_eq!(m.mods.profile.state(ping).values[mode], 1);
        assert_eq!(shown(&rows(&m)), [true, true, true]);
        // The editor's panel, the same; and back to the player list's number, changed
        // elsewhere (an undo), they go again.
        m.hub_gone();
        m.open_hud_editor();
        m.mods.editor.select(&[ping]);
        frame(&mut m);
        assert_eq!(shown(panel(&m).rows().unwrap()), [true, true, true]);
        m.hud_editor_panel_event(HudPanelEvent::Setting {
            module: ping,
            setting: mode,
            value: 0,
        });
        frame(&mut m);
        assert_eq!(shown(panel(&m).rows().unwrap()), [true, false, false]);
    }

    #[test]
    fn ruthenium_options_has_the_modules_as_slabs_and_their_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let path = hud_profile_path(tmp.path());
        let mut m = menu();
        m.set_hud_profile(Some(path.clone()));
        m.screen = Screen::Paused;
        m.act(Button::Settings, None, &NoClipboard);
        assert!(matches!(m.screen, Screen::Hub) && m.game_menu_open());
        // Every module under its category, with its settings, on as it starts (the
        // game's own parts are); nothing keeps one hidden.
        let spec = m.hub_spec();
        assert_eq!(spec.modules.len(), MODULES.len());
        for (module, shown) in MODULES.iter().zip(&spec.modules) {
            assert_eq!(spec.categories[shown.category], module.category().name());
            assert_eq!(shown.name, module.name());
            assert_eq!(shown.settings.len(), module.settings().len());
            assert_eq!(
                (shown.enabled, &shown.note),
                (module.default_enabled(), &None)
            );
        }
        let on: Vec<&str> = MODULES
            .iter()
            .zip(&spec.modules)
            .filter(|(_, shown)| shown.enabled)
            .map(|(m, _)| m.name())
            .collect();
        assert_eq!(
            on,
            [
                "Chat",
                "Boss Bar",
                "Player List",
                "Scoreboard",
                "Action Bar",
                "Titles"
            ]
        );
        let click = |m: &mut Menu, x: f32, y: f32| {
            m.hub_button(true, x, y);
            m.hub_button(false, x, y);
        };
        // A click on a slab's switch turns its module on.
        let hub = m.mods.hub.as_ref().unwrap();
        let (switch, slab) = (hub.switch_rect(1), hub.slab_rect(0));
        click(&mut m, switch.x + 0.5 * switch.w, switch.y + 0.5 * switch.h);
        assert!(m.mods.profile.state(1).enabled);
        assert_eq!(m.take_clicks(), 1);
        assert!(m.hub_spec().modules[1].enabled);
        // One anywhere else on a slab opens its settings.
        click(&mut m, slab.x + 8.0, slab.y + 8.0);
        assert_eq!(m.mods.hub.as_ref().unwrap().open(), Some(0));
        assert!(!m.mods.profile.state(0).enabled);
        let colour = MODULES[0]
            .settings()
            .iter()
            .position(|s| s.key == "color")
            .unwrap();
        // Its colour's row, by the keys (the first Down comes to the switch): the
        // picker. A preset clicked there is the module's colour at once; typed into the
        // hex field, another.
        for _ in 0..colour + 2 {
            key(&mut m, SCANCODE_DOWN, false, false);
        }
        key(&mut m, SCANCODE_RETURN, false, false);
        let picker = m.mods.hub.as_ref().unwrap().picker().unwrap();
        let gold = ruthenium_mods::colour::PRESETS
            .iter()
            .position(|p| p.0 == "Gold")
            .unwrap();
        let r = picker.preset_rect(gold);
        click(&mut m, r.x + 4.0, r.y + 4.0);
        assert_eq!(m.mods.profile.state(0).values[colour], 0xFFFF_AA00);
        assert!(!m.wants_text_input());
        // (The click left the focus on the presets; the hex field is before them.)
        key(&mut m, SCANCODE_TAB, true, false);
        assert!(m.wants_text_input());
        m.text_input("55fFfF");
        assert_eq!(m.mods.profile.state(0).values[colour], 0xFF55_FFFF);
        key(&mut m, SCANCODE_BACKSPACE, false, false);
        assert_eq!(m.mods.profile.state(0).values[colour], 0xFF55_FFFF);
        // Escape closes it, not the module's page: the colour is the first of those
        // picked last, in the client's settings.
        key(&mut m, SCANCODE_ESCAPE, false, false);
        let hub = m.mods.hub.as_ref().unwrap();
        assert!(hub.picker().is_none() && hub.open() == Some(0));
        assert_eq!(m.settings.settings.recent_colours, [0xFF55_FFFF]);
        assert!(m.hub_spec().recent_colours == [0xFF55_FFFF] && !m.wants_text_input());
        m.hub_event(HubEvent::Enabled {
            module: 0,
            on: true,
        });
        // Escape goes back to the slabs, then to the Game Menu: the profile is in its
        // file.
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::Hub));
        assert_eq!(m.mods.hub.as_ref().unwrap().open(), None);
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::Paused) && m.mods.hub.is_none());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(Profile::parse(&text).as_ref(), Ok(&m.mods.profile));
        assert!(m.mods.profile.state(0).enabled);
        // Edit HUD: the window goes, the editor comes; from the Settings tab's row too.
        for row in [false, true] {
            m.screen = Screen::Paused;
            m.act(Button::Settings, None, &NoClipboard);
            if row {
                m.hub_event(HubEvent::Setting(SettingsEvent::Pressed {
                    setting: EDIT_ROW,
                }));
            } else {
                let edit = m.mods.hub.as_ref().unwrap().edit_rect();
                click(&mut m, edit.x + 4.0, edit.y + 4.0);
            }
            assert!(matches!(m.screen, Screen::HudEditor));
            assert!(m.mods.hub.is_none() && m.pause.is_none());
        }
        // The world takes the player back from it: nothing of it stays.
        m.screen = Screen::Paused;
        m.act(Button::Settings, None, &NoClipboard);
        m.enter_game();
        assert!(matches!(m.screen, Screen::Game) && m.mods.hub.is_none());
        // The words fit at every menu size: on the slabs, and on every module's rows.
        let fonts = Fonts::new(&ruthenium_ui::modern::WEIGHTS);
        for factor in [0.9, 1.0, 1.15, 1.3] {
            let scale = UiScale::sized(1600, 900, factor);
            let mut hub = HubScreen::new(scale, &fonts, m.hub_spec());
            assert!(hub.cut_off().is_empty(), "{:?}", hub.cut_off());
            for i in 0..MODULES.len() {
                hub.open_module(Some(i), &fonts);
                assert!(hub.cut_off().is_empty(), "{:?}", hub.cut_off());
            }
        }
        // What it opens on, for pictures.
        assert_eq!(HubView::parse("settings"), Some(HubView::Settings));
        assert_eq!(HubView::parse("info"), None);
        assert_eq!(HubView::parse("keystrokes"), Some(HubView::Module(2)));
        assert_eq!(HubView::parse("nothing"), None);
    }

    #[test]
    fn a_name_setting_is_typed_in_a_form_and_comes_back_to_its_page() {
        let tmp = tempfile::tempdir().unwrap();
        let path = hud_profile_path(tmp.path());
        let mut m = menu();
        m.set_hud_profile(Some(path.clone()));
        let nick = by_id("nick_hider").unwrap();
        let scale = m.scale.unwrap();
        m.open_hub_over_world(scale);
        m.open_hub(scale, HubView::Module(nick));
        m.mods.hub_over_world = true;
        // Its row shows the name; Return on it (the first Down comes to the switch)
        // opens the form over the world, with the name in it.
        assert!(matches!(
            &m.hub_spec().modules[nick].settings[0].control,
            ruthenium_ui::modern::ControlSpec::Button { label, enabled: true } if label == "You"
        ));
        for _ in 0..2 {
            key(&mut m, SCANCODE_DOWN, false, false);
        }
        key(&mut m, SCANCODE_RETURN, false, false);
        let Screen::Form(
            super::super::FormKind::ModuleText {
                module,
                setting,
                over_world,
            },
            form,
            _,
        ) = &m.screen
        else {
            panic!("no form");
        };
        assert_eq!((*module, *setting, *over_world), (nick, 0, true));
        assert_eq!(form.field(0).value(), "You");
        assert!(m.game_menu_open() && m.mods.hub.is_none() && m.wants_text_input());
        for _ in 0..3 {
            key(&mut m, SCANCODE_BACKSPACE, false, false);
        }
        m.text_input("Ghost");
        // Cancel keeps the name; the window comes back on the module's page.
        m.act(Button::Cancel, None, &NoClipboard);
        assert!(matches!(m.screen, Screen::Hub) && m.mods.hub_over_world);
        assert_eq!(m.mods.hub.as_ref().unwrap().open(), Some(nick));
        assert_eq!(m.mods.profile.state(nick).text(0), "You");
        // Done keeps what was typed (cleaned); nothing typed is the name it starts with.
        for (typed, kept) in [("  Ghost  ", "Ghost"), ("", "You")] {
            m.mod_text_open(nick, 0);
            for _ in 0..8 {
                key(&mut m, SCANCODE_BACKSPACE, false, false);
            }
            m.text_input(typed);
            m.mods.changed = None;
            m.act(Button::Confirm, None, &NoClipboard);
            assert!(matches!(m.screen, Screen::Hub));
            assert_eq!(m.mods.hub.as_ref().unwrap().open(), Some(nick));
            assert_eq!(m.mods.profile.state(nick).text(0), kept);
            // (Saved a moment later, as any change.)
            assert!(m.mods.changed.is_some());
        }
        // Escape there goes back to the slabs, then into the world: the name is in the
        // file.
        m.mod_text_open(nick, 0);
        m.text_input("!");
        m.act(Button::Confirm, None, &NoClipboard);
        key(&mut m, SCANCODE_ESCAPE, false, false);
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::Game));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("name = \"You!\"\n"), "{text}");
        // What the menus write themselves (the death screen's cause) shows the name too,
        // while the module is on.
        m.mods.nick_logged_in("Dev".into());
        assert_eq!(
            m.mods.nick_text("Dev was slain by dev".into()),
            "Dev was slain by dev"
        );
        m.mods.profile.state_mut(nick).enabled = true;
        assert_eq!(
            m.mods.nick_text("Dev was slain by dev".into()),
            "You! was slain by You!"
        );
    }

    #[test]
    fn the_time_played_is_in_its_file_once_the_client_closes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = crate::menu::playtime_path(tmp.path());
        let mut m = menu();
        m.set_playtime_path(Some(path.clone()));
        let played = std::time::Duration::from_secs(7);
        m.mods.playtime_since = Some((1, Instant::now().checked_sub(played).unwrap()));
        let book = &mut m.mods.playtime_book;
        book.frame(1, "mc.example.org", Some(std::time::Duration::ZERO));
        m.save_at_exit();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"mc.example.org\" = 7"), "{text}");
    }

    #[test]
    fn a_colour_picker_open_as_the_window_goes_counts_as_picked() {
        let tmp = tempfile::tempdir().unwrap();
        let path = hud_profile_path(tmp.path());
        let mut m = menu();
        m.set_hud_profile(Some(path.clone()));
        m.screen = Screen::Paused;
        m.act(Button::Settings, None, &NoClipboard);
        let slab = m.mods.hub.as_ref().unwrap().slab_rect(0);
        m.hub_button(true, slab.x + 8.0, slab.y + 8.0);
        m.hub_button(false, slab.x + 8.0, slab.y + 8.0);
        let colour = MODULES[0]
            .settings()
            .iter()
            .position(|s| s.key == "color")
            .unwrap();
        for _ in 0..colour + 2 {
            key(&mut m, SCANCODE_DOWN, false, false);
        }
        key(&mut m, SCANCODE_RETURN, false, false);
        // Down the square from its top left corner (white): a grey.
        key(&mut m, SCANCODE_DOWN, false, false);
        let grey = m.mods.profile.state(0).values[colour] as u32;
        assert!(m.mods.hub.as_ref().unwrap().picker().is_some() && grey != 0xFFFF_FFFF);
        // Right Shift puts the window away with the picker on it.
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(m.mods.hub.is_none());
        assert_eq!(m.settings.settings.recent_colours, [grey]);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(Profile::parse(&text).as_ref(), Ok(&m.mods.profile));
        // So does quitting the client with it open.
        m.screen = Screen::Paused;
        m.act(Button::Settings, None, &NoClipboard);
        let slab = m.mods.hub.as_ref().unwrap().slab_rect(0);
        m.hub_button(true, slab.x + 8.0, slab.y + 8.0);
        m.hub_button(false, slab.x + 8.0, slab.y + 8.0);
        for _ in 0..colour + 2 {
            key(&mut m, SCANCODE_DOWN, false, false);
        }
        key(&mut m, SCANCODE_RETURN, false, false);
        assert!(m.mods.hub.as_ref().unwrap().picker().is_some());
        key(&mut m, SCANCODE_DOWN, false, false);
        let darker = m.mods.profile.state(0).values[colour] as u32;
        assert_ne!(darker, grey);
        m.save_at_exit();
        assert_eq!(m.settings.settings.recent_colours, [darker, grey]);
    }

    #[test]
    fn ruthenium_options_opens_from_the_title_and_closes_back_to_it() {
        let mut m = menu();
        m.screen = Screen::Title;
        m.act(Button::RutheniumOptions, None, &NoClipboard);
        assert!(matches!(m.screen, Screen::Hub) && !m.game_menu_open());
        // No world: Edit HUD and the Settings tab's row do nothing.
        let edit = m.mods.hub.as_ref().unwrap().edit_rect();
        m.hub_button(true, edit.x + 4.0, edit.y + 4.0);
        m.hub_button(false, edit.x + 4.0, edit.y + 4.0);
        m.hub_event(HubEvent::Setting(SettingsEvent::Pressed {
            setting: EDIT_ROW,
        }));
        assert!(matches!(m.screen, Screen::Hub) && m.mods.bar.is_none());
        assert!(matches!(
            &m.hub_spec().settings[0].settings[0].control,
            ruthenium_ui::modern::ControlSpec::Button { enabled: false, .. }
        ));
        // Escape (and Done) go back to the title.
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::Title) && m.mods.hub.is_none());
        // Its key opens it there and closes it again; a module's words typed in a form
        // come back to it, and it still closes to the title.
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(matches!(m.screen, Screen::Hub));
        let nick = by_id("nick_hider").unwrap();
        m.mod_text_open(nick, 0);
        assert!(!m.game_menu_open());
        m.act(Button::Cancel, None, &NoClipboard);
        assert!(matches!(m.screen, Screen::Hub) && m.mods.hub_from_title);
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(matches!(m.screen, Screen::Title) && m.mods.hub.is_none());
        // From the Game Menu, Edit HUD works again and it goes back there.
        m.screen = Screen::Paused;
        m.act(Button::Settings, None, &NoClipboard);
        assert!(m.game_menu_open() && !m.mods.hub_from_title);
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::Paused));
        m.act(Button::Settings, None, &NoClipboard);
        let edit = m.mods.hub.as_ref().unwrap().edit_rect();
        m.hub_button(true, edit.x + 4.0, edit.y + 4.0);
        m.hub_button(false, edit.x + 4.0, edit.y + 4.0);
        assert!(matches!(m.screen, Screen::HudEditor));
    }

    #[test]
    fn ruthenium_options_searches_its_modules_through_the_menus_keys_and_typing() {
        let mut m = menu();
        m.screen = Screen::Paused;
        m.act(Button::Settings, None, &NoClipboard);
        fn hub(m: &Menu) -> &HubScreen {
            m.mods.hub.as_ref().unwrap()
        }
        // Over the lanes the window wants typed text: typing starts a search.
        assert!(matches!(m.screen, Screen::Hub) && m.wants_text_input());
        let ping = by_id("ping").unwrap();
        m.text_input("pin");
        assert!(hub(&m).searching() && hub(&m).query() == "pin");
        assert_eq!(hub(&m).shown_modules().first(), Some(&ping));
        // Space types a space; it does not press what has the focus.
        key(&mut m, SCANCODE_SPACE, false, false);
        m.text_input(" ");
        assert_eq!((hub(&m).query(), hub(&m).open()), ("pin ", None));
        // Return opens the first found; Escape comes back to the search as it was.
        key(&mut m, SCANCODE_RETURN, false, false);
        assert_eq!(hub(&m).open(), Some(ping));
        assert!(!m.wants_text_input());
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert_eq!((hub(&m).open(), hub(&m).query()), (None, "pin "));
        // Ctrl+F: the field, its words selected (typing replaces them); Ctrl+A too.
        key(&mut m, SCANCODE_F, false, true);
        m.text_input("nick");
        assert_eq!(hub(&m).query(), "nick");
        key(&mut m, SCANCODE_A, false, true);
        key(&mut m, SCANCODE_BACKSPACE, false, false);
        assert!(hub(&m).query().is_empty() && hub(&m).searching());
        assert_eq!(hub(&m).shown_modules().len(), MODULES.len());
        // Escape leaves the empty field, then closes the window.
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::Hub) && !hub(&m).searching());
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert!(matches!(m.screen, Screen::Paused) && m.mods.hub.is_none());
        // Opened again: a new search. Control held (as a script holds it) and F find it;
        // Right Shift still closes the window while the field has the keys.
        m.act(Button::Settings, None, &NoClipboard);
        assert!(hub(&m).query().is_empty());
        m.key(224, true, false, false, false, &NoClipboard);
        key(&mut m, SCANCODE_F, false, false);
        m.key(224, false, false, false, false, &NoClipboard);
        assert!(hub(&m).searching());
        // A module's words set in a form: the window comes back with the search.
        let nick = by_id("nick_hider").unwrap();
        m.text_input("nick hider");
        key(&mut m, SCANCODE_RETURN, false, false);
        assert_eq!(hub(&m).open(), Some(nick));
        for _ in 0..2 {
            key(&mut m, SCANCODE_DOWN, false, false);
        }
        key(&mut m, SCANCODE_RETURN, false, false);
        assert!(matches!(m.screen, Screen::Form(..)));
        m.act(Button::Cancel, None, &NoClipboard);
        assert_eq!(
            (hub(&m).open(), hub(&m).query()),
            (Some(nick), "nick hider")
        );
        key(&mut m, SCANCODE_ESCAPE, false, false);
        assert_eq!(hub(&m).shown_modules(), [nick]);
        key(&mut m, SCANCODE_F, false, true);
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(m.mods.hub.is_none());
    }

    #[test]
    fn the_search_finds_among_eighty_modules_and_fits_at_every_menu_size() {
        let m = menu();
        let fonts = Fonts::new(&ruthenium_ui::modern::WEIGHTS);
        let mut spec = m.hub_spec();
        crowd(&mut spec);
        let with = |label: &str| {
            spec.modules
                .iter()
                .enumerate()
                .filter(|(_, module)| module.settings.iter().any(|s| s.label == label))
                .map(|(i, _)| i)
                .collect::<Vec<_>>()
        };
        let named: Vec<usize> = (0..spec.modules.len())
            .filter(|&i| spec.modules[i].name.starts_with("Module 7"))
            .collect();
        assert!(with("Setting 3").len() > 3 && named.len() > 5);
        for factor in [0.9, 1.0, 1.15, 1.3] {
            for (w, h) in [(1600, 900), (1024, 768)] {
                let scale = UiScale::sized(w, h, factor);
                let mut hub = HubScreen::new(scale, &fonts, spec.clone());
                hub.set_query("setting 3", &fonts);
                let mut found = hub.shown_modules();
                found.sort_unstable();
                assert_eq!(found, with("Setting 3"));
                assert!(hub.cut_off().is_empty(), "{:?}", hub.cut_off());
                // Names before settings: the stand-ins named so, in their order.
                hub.set_query("module 7", &fonts);
                let mut found = hub.shown_modules();
                found.sort_unstable();
                assert_eq!(found, named);
                hub.set_query("", &fonts);
                assert_eq!(hub.shown_modules().len(), 80);
            }
        }
    }

    #[test]
    fn ctrl_f_works_from_the_settings_tab_which_says_the_version_and_the_disclaimer() {
        let mut m = menu();
        // Under the Settings tab's rows: the version and where profiles are kept, then
        // the disclaimer (the Minecraft Usage Guidelines' About screen).
        let spec = m.hub_spec();
        assert!(spec.footer[0].starts_with(concat!("Ruthenium ", env!("CARGO_PKG_VERSION"))));
        assert!(
            spec.footer[0].contains("HUD profiles: "),
            "{}",
            spec.footer[0]
        );
        assert_eq!(spec.footer[1], crate::DISCLAIMER);

        // Open on the Settings tab: Ctrl+F turns to Modules, focuses search, and enables text input.
        m.screen = Screen::Paused;
        let scale = m.scale.unwrap();
        m.open_hub(scale, HubView::Settings);
        assert_eq!(m.mods.hub.as_ref().unwrap().tab(), HubTab::Settings);
        assert!(!m.wants_text_input());
        key(&mut m, SCANCODE_F, false, true);
        let hub = m.mods.hub.as_ref().unwrap();
        assert_eq!(hub.tab(), HubTab::Modules);
        assert!(hub.searching() && m.wants_text_input());
        m.text_input("ping");
        assert_eq!(
            m.mods.hub.as_ref().unwrap().shown_modules().first(),
            by_id("ping").as_ref()
        );

        // Open a module, switch to Settings via Page Down, then press Ctrl+F with physical Ctrl held.
        let ping = by_id("ping").unwrap();
        m.mods
            .hub
            .as_mut()
            .unwrap()
            .open_module(Some(ping), &m.fonts);
        for _ in 0..3 {
            key(&mut m, SCANCODE_PAGE_DOWN, false, false);
        }
        assert_eq!(m.mods.hub.as_ref().unwrap().tab(), HubTab::Settings);
        assert!(!m.wants_text_input());
        m.key(CTRL[0], true, false, false, false, &NoClipboard);
        key(&mut m, SCANCODE_F, false, false);
        m.key(CTRL[0], false, false, false, false, &NoClipboard);
        let hub = m.mods.hub.as_ref().unwrap();
        assert_eq!(hub.tab(), HubTab::Modules);
        assert!(hub.open().is_none() && hub.searching() && m.wants_text_input());
        // Typing replaces the selected query ("ping").
        m.text_input("fps");
        assert_eq!(m.mods.hub.as_ref().unwrap().query(), "fps");

        // In a narrow window where the search field lives over the lanes (not in the header),
        // Ctrl+F from the Settings tab still turns to Modules and focuses the field.
        m.settings.settings.menu_size = crate::settings::MenuSize::Larger;
        m.layout((1024, 768));
        m.mods.hub.as_mut().unwrap().show_tab(HubTab::Settings);
        assert!(!m.wants_text_input());
        key(&mut m, SCANCODE_F, false, true);
        let hub = m.mods.hub.as_ref().unwrap();
        assert_eq!(hub.tab(), HubTab::Modules);
        assert!(hub.searching() && m.wants_text_input());
    }

    /// Space in the item picker's search is a letter of it, and picks nothing.
    #[test]
    fn space_types_into_the_item_pickers_search() {
        let mut m = menu();
        let scale = m.scale.unwrap();
        m.open_hub(scale, HubView::Profiles);
        let mut spec = m.hub_spec();
        let item = |id, name: &str| ruthenium_ui::modern::PickerItem {
            id,
            key: name.to_lowercase().replace(' ', "_"),
            name: name.into(),
        };
        spec.items = std::sync::Arc::new(vec![item(1, "Stone"), item(2, "Diamond Sword")]);
        let mut hub = HubScreen::new(scale, &m.fonts, spec);
        hub.show_tab(HubTab::Profiles);
        hub.open_profile(Some(0), &m.fonts);
        // (The name's row, then the icon's.)
        for k in [HubKey::Down, HubKey::Down] {
            hub.key(k, true, &m.fonts);
        }
        hub.key(HubKey::Activate, true, &m.fonts);
        hub.key(HubKey::Activate, false, &m.fonts);
        assert!(hub.item_picker().is_some() && hub.typing());
        m.mods.hub = Some(hub);
        fn picker(m: &Menu) -> Option<&ruthenium_ui::modern::ItemPicker> {
            m.mods.hub.as_ref().unwrap().item_picker()
        }
        // Enter before anything is typed picks nothing either.
        key(&mut m, SCANCODE_RETURN, false, false);
        assert!(picker(&m).is_some());
        m.text_input("diamond");
        key(&mut m, SCANCODE_SPACE, false, false);
        m.text_input(" ");
        m.text_input("sword");
        assert_eq!(picker(&m).unwrap().query(), "diamond sword");
        assert_eq!(picker(&m).unwrap().found(), [2]);
        // On the grid, Space picks as Enter does.
        key(&mut m, SCANCODE_DOWN, false, false);
        assert!(!m.mods.hub.as_ref().unwrap().typing());
        key(&mut m, SCANCODE_SPACE, false, false);
        assert!(picker(&m).is_none());
    }

    #[test]
    fn settings_tab_has_grid_rows_that_update_persist_and_sync_with_the_editor() {
        let tmp = tempfile::tempdir().unwrap();
        let settings_path = SettingsFile::path_in(tmp.path());
        let mut m = Menu::new(
            None,
            Accounts::disabled(),
            SettingsFile::load(settings_path.clone()),
        );
        m.layout(SIZE);
        m.screen = Screen::Paused;
        let scale = m.scale.unwrap();
        m.open_hub(scale, HubView::Settings);

        // The Settings tab's HUD section has HUD Editor, Grid and Grid Size matching the
        // HUD editor panel's rows, then the modules' Space Style.
        let spec = m.hub_spec();
        assert_eq!(spec.settings.len(), 3);
        assert_eq!(spec.settings[0].title, "HUD");
        let rows = &spec.settings[0].settings;
        assert_eq!(rows.len(), 4);
        assert_eq!(
            (rows[SPACE_ROW].label.as_str(), rows[SPACE_ROW].value),
            ("Space Style", 1)
        );
        assert_eq!(rows[EDIT_ROW].label, "HUD Editor");
        assert_eq!(
            rows[GRID_ROW..=GRID_SIZE_ROW],
            ruthenium_ui::modern::hud_panel::grid_setting_specs(false, 1)
        );

        let click_hub = |m: &mut Menu, r: ruthenium_ui::modern::Rect| {
            let (x, y) = (r.x + 0.5 * r.w, r.y + 0.5 * r.h);
            m.hub_button(true, x, y);
            m.hub_button(false, x, y);
        };
        let hub = m.mods.hub.as_ref().unwrap();
        assert_eq!(hub.settings().value(GRID_ROW), Some(0));
        assert_eq!(hub.settings().value(GRID_SIZE_ROW), Some(1));

        // Toggle Grid on by clicking its row on the Settings tab.
        let grid_row = hub.settings().row_rect(GRID_ROW);
        click_hub(&mut m, grid_row);
        assert!(m.settings.settings.hud_editor.grid);
        assert_eq!(
            m.mods.hub.as_ref().unwrap().settings().value(GRID_ROW),
            Some(1)
        );

        // Change Grid Size to 32 (index 3) via keyboard navigation on the Settings tab.
        // Clicking the Grid row focused it; Down moves to Grid Size, Right steps 8 -> 16 -> 32.
        key(&mut m, SCANCODE_DOWN, false, false);
        key(&mut m, SCANCODE_RIGHT, false, false);
        key(&mut m, SCANCODE_RIGHT, false, false);
        assert_eq!(m.settings.settings.hud_editor.grid_size, 32);
        assert_eq!(
            m.mods.hub.as_ref().unwrap().settings().value(GRID_SIZE_ROW),
            Some(3)
        );

        // Persisted to client.toml on disk.
        let saved = std::fs::read_to_string(&settings_path).unwrap();
        let parsed = crate::settings::Settings::parse(&saved).unwrap();
        assert!(parsed.hud_editor.grid);
        assert_eq!(parsed.hud_editor.grid_size, 32);

        // Opening the HUD editor uses the same Grid state and size.
        m.open_hud_editor();
        assert_eq!(m.mods.editor.grid(), Some(32.0));
        assert_eq!(panel(&m).grid_rows().value(0), Some(1));
        assert_eq!(panel(&m).grid_rows().value(1), Some(3));

        // Changing Grid in the HUD editor stays in sync when reopening Settings.
        key(&mut m, SCANCODE_G, false, false);
        m.hud_editor_panel_event(HudPanelEvent::GridSize(0));
        assert!(!m.settings.settings.hud_editor.grid);
        assert_eq!(m.settings.settings.hud_editor.grid_size, 4);
        m.close_hud_editor();
        m.open_hub(scale, HubView::Settings);
        let hub = m.mods.hub.as_ref().unwrap();
        assert_eq!(hub.settings().value(GRID_ROW), Some(0));
        assert_eq!(hub.settings().value(GRID_SIZE_ROW), Some(0));
        let saved = std::fs::read_to_string(&settings_path).unwrap();
        let parsed = crate::settings::Settings::parse(&saved).unwrap();
        assert!(!parsed.hud_editor.grid);
        assert_eq!(parsed.hud_editor.grid_size, 4);

        // Space Style: on at first, the previews' grounds rounded slabs; clicked off, it is
        // kept and the previews are the game's look again.
        let fps = by_id("fps").unwrap();
        let rounded = |m: &Menu| {
            let preview = m.module_preview(fps).unwrap();
            preview.fills.iter().any(|f| f.radius > 0.0)
        };
        assert_eq!(hub.settings().value(SPACE_ROW), Some(1));
        assert!(rounded(&m));
        let space_row = m.mods.hub.as_ref().unwrap().settings().row_rect(SPACE_ROW);
        click_hub(&mut m, space_row);
        assert!(!m.settings.settings.mods_space);
        assert_eq!(
            m.mods.hub.as_ref().unwrap().settings().value(SPACE_ROW),
            Some(0)
        );
        assert!(!rounded(&m));
        let saved = std::fs::read_to_string(&settings_path).unwrap();
        assert!(!crate::settings::Settings::parse(&saved).unwrap().mods_space);
        // Update on Restart, under its own heading, is kept too.
        assert_eq!(spec.settings[1].settings[0].label, "Update on Restart");
        let hub = m.mods.hub.as_ref().unwrap();
        assert_eq!(hub.settings().value(UPDATE_ROW), Some(1));
        let update_row = hub.settings().row_rect(UPDATE_ROW);
        click_hub(&mut m, update_row);
        let saved = std::fs::read_to_string(&settings_path).unwrap();
        let parsed = crate::settings::Settings::parse(&saved).unwrap();
        assert!(!parsed.update_on_restart && !parsed.mods_space);
        // So is Look for LAN Games.
        assert_eq!(spec.settings[2].settings[0].label, "Look for LAN Games");
        // (It is below the others: scrolled to, and back.)
        let looks = m.settings.settings.look_for_lan;
        let wheel = |m: &mut Menu, notches: f32| {
            let hub = m.mods.hub.as_mut().unwrap();
            hub.wheel(notches, 0.0, false);
            hub.update(5.0);
        };
        wheel(&mut m, -50.0);
        let lan_row = m.mods.hub.as_ref().unwrap().settings().row_rect(LAN_ROW);
        click_hub(&mut m, lan_row);
        wheel(&mut m, 50.0);
        let saved = std::fs::read_to_string(&settings_path).unwrap();
        let parsed = crate::settings::Settings::parse(&saved).unwrap();
        assert_eq!(parsed.look_for_lan, !looks);
        // A module's own Space Style off keeps it in the game's look with the switch on.
        click_hub(&mut m, space_row);
        assert!(m.settings.settings.mods_space && rounded(&m));
        let k = MODULES[fps].settings().len() - 1;
        assert_eq!(MODULES[fps].settings()[k].key, "space_style");
        m.mods.profile.state_mut(fps).values[k] = 0;
        assert!(!rounded(&m));
    }

    #[test]
    fn hidden_panel_tab_avoids_top_edge_modules_and_does_not_jump_mid_drag() {
        let mut m = menu();
        let fps = by_id("fps").unwrap();
        // Put every module near the bottom-left except FPS at TopRight, so the right-side
        // tab has FPS directly under its default top spot.
        for i in 0..MODULES.len() {
            let state = m.mods.profile.state_mut(i);
            state.enabled = false;
            state.placement = Placement::new(Anchor::BottomLeft, 4.0, -4.0);
        }
        let fps_state = m.mods.profile.state_mut(fps);
        fps_state.enabled = true;
        fps_state.placement = Placement::new(Anchor::TopRight, -4.0, 4.0);

        m.open_hud_editor();
        // Hide the panel to its tab.
        key(&mut m, SCANCODE_H, false, false);
        assert!(panel(&m).hidden());
        frame(&mut m);
        draw(&mut m);
        frame(&mut m);
        draw(&mut m);

        let scale = m.scale.unwrap();
        let (kx, ky) = (scale.width / m.mods.gui[0], scale.height / m.mods.gui[1]);
        let fps_ui = {
            let r = m
                .mods
                .layout
                .placed
                .iter()
                .find(|p| p.module == fps)
                .unwrap()
                .rect;
            ruthenium_ui::modern::Rect {
                x: r.x * kx,
                y: r.y * ky,
                w: r.w * kx,
                h: r.h * ky,
            }
        };
        let tab = panel(&m).tab_rect();
        let overlaps = |a: ruthenium_ui::modern::Rect, b: ruthenium_ui::modern::Rect| {
            a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
        };
        assert!(!overlaps(tab, fps_ui), "tab {tab:?} covered {fps_ui:?}");
        assert!(tab.y >= fps_ui.y + fps_ui.h, "{tab:?} vs {fps_ui:?}");

        // Move FPS away from the top edge: the tab returns to its default top position.
        m.mods.profile.state_mut(fps).placement = Placement::new(Anchor::Bottom, 0.0, -20.0);
        frame(&mut m);
        frame(&mut m);
        let default_y = panel(&m).tab_rect().y;
        assert!((default_y - 24.0).abs() < 1e-3, "{default_y}");

        // Drag FPS back up to the top-right edge: the tab must not jump mid-drag, and
        // moves out of the way once the drag finishes.
        let r = m
            .mods
            .layout
            .placed
            .iter()
            .find(|p| p.module == fps)
            .unwrap()
            .rect;
        point(&mut m, r.x + 2.0, r.y + 2.0);
        left(&mut m, true);
        point(&mut m, 470.0, 6.0);
        assert!(m.mods.editor.dragging());
        frame(&mut m);
        assert_eq!(
            panel(&m).tab_rect().y,
            default_y,
            "tab must stay put while dragging"
        );
        left(&mut m, false);
        assert!(!m.mods.editor.dragging());
        frame(&mut m);
        frame(&mut m);
        let fps_after = {
            let r = m
                .mods
                .layout
                .placed
                .iter()
                .find(|p| p.module == fps)
                .unwrap()
                .rect;
            ruthenium_ui::modern::Rect {
                x: r.x * kx,
                y: r.y * ky,
                w: r.w * kx,
                h: r.h * ky,
            }
        };
        let tab_after = panel(&m).tab_rect();
        assert!(
            !overlaps(tab_after, fps_after),
            "tab {tab_after:?} should clear {fps_after:?} after drag ends"
        );
    }

    /// `Shift to Show` in Container Preview: exercises `Menu::key` -> `shift_held()` ->
    /// `container_preview_style()` -> `hud_options()` (used by `hud_params()`) and
    /// `dialog_draw_frame()` (used by `dialog_frame()`) across a container screen,
    /// the creative inventory, and a dialog item tooltip.
    #[test]
    fn container_preview_shift_to_show_passes_shift_held_through_menu_screens() {
        use std::sync::Arc;

        use ruthenium_assets::font::Glyph;
        use ruthenium_assets::meta::GuiScaling;
        use ruthenium_protocol::nbt::{Compound, Tag};
        use ruthenium_sim::item::Stack;
        use ruthenium_sim::menu::creative::CreativeView;
        use ruthenium_sim::session::{ContainerView, ItemTooltip};
        use ruthenium_ui::draw::SpriteInfo;
        use ruthenium_ui::hud::dialog::{DialogItem, DialogLayers};
        use ruthenium_ui::hud::{
            ContainerDraw, ContainerPreviewStyle, HudLayout, HudMemory, HudSprites,
        };

        let cp = by_id("container_preview").unwrap();
        let shift_setting = MODULES[cp]
            .settings()
            .iter()
            .position(|s| s.key == "shift")
            .unwrap();
        let set_preview = |m: &mut Menu, enabled: bool, shift_to_show: bool| {
            let s = m.mods.profile.state_mut(cp);
            s.enabled = enabled;
            s.values[shift_setting] = usize::from(shift_to_show);
        };
        let key_ev = |m: &mut Menu, code: u32, down: bool| {
            m.key(code, down, false, down, false, &NoClipboard);
        };

        let font = ruthenium_assets::Font::of_glyphs((' '..='~').map(|c| {
            (
                c,
                Glyph {
                    advance: 6.0,
                    ..Glyph::MISSING
                },
            )
        }));
        // Distinguish the slot sprite by its UV x coordinate.
        let sprites = HudSprites::with(7, |id| SpriteInfo {
            uv: [
                f32::from(u8::from(id.path() == "container/slot")),
                0.0,
                1.0,
                1.0,
            ],
            width: 18,
            height: 18,
            scaling: GuiScaling::Stretch,
        });

        let held = |count| Stack {
            identity: 1,
            item: 1,
            count,
            ..Stack::empty()
        };
        let mut box_slots = vec![Stack::empty(); 27];
        box_slots[0] = held(64);
        let line = |s: &str| Arc::new(Tag::String(s.into()));
        let tooltip = Arc::new(ItemTooltip {
            slot: 9,
            lines: vec![line("Shulker Box"), line("64 x Stone")],
            contents: Some(Arc::new(ruthenium_sim::tooltip::Contents {
                slots: box_slots,
                columns: 9,
                lines: 1..2,
                ..Default::default()
            })),
            ..Default::default()
        });
        let container_view = |kind: ruthenium_sim::menu::Kind, creative: Option<CreativeView>| {
            let menu = ruthenium_sim::menu::Menu::new(kind, 1);
            let (image_width, image_height) = ruthenium_sim::menu::screen::image_size(kind);
            let mut stacks = vec![Stack::empty(); menu.slots.len().max(10)];
            stacks[9] = held(1);
            let mut slots: Vec<_> = menu.slots.iter().map(|s| (s.x, s.y, s.rule)).collect();
            if slots.len() <= 9 {
                slots = (0..10)
                    .map(|i| (9 + i * 18, 18, ruthenium_sim::menu::Rule::Plain))
                    .collect();
            }
            ContainerView {
                serial: 1,
                kind,
                title: Some(line("Title")),
                image_width,
                image_height,
                slots,
                stacks,
                carried: Stack::empty(),
                tooltip: Some(tooltip.clone()),
                recipe_book: None,
                screen: ruthenium_sim::menu::screen::View {
                    left: 0,
                    top: 0,
                    hovered: None,
                    quick_craft: None,
                },
                data: Vec::new(),
                cooldowns: vec![Default::default(); menu.slots.len().max(10)],
                creative: creative.map(Arc::new),
                station: None,
                work: None,
            }
        };
        let render_container = |v: &ContainerView, preview: Option<ContainerPreviewStyle>| {
            let corner = ((400 - v.image_width) / 2, (300 - v.image_height) / 2);
            let mouse = (corner.0 + v.slots[9].0 + 1, corner.1 + v.slots[9].1 + 1);
            let (mut layout, mut front) = (HudLayout::default(), HudLayout::default());
            let d = ContainerDraw {
                view: v,
                width: 400,
                height: 300,
                mouse,
                background: Some(3),
                recipe_book_background: None,
                partial: 0.0,
                alt_font: None,
                preview,
                map_pictures: None,
                gui_banner_pictures: None,
            };
            layout.container(
                &sprites,
                &font,
                &(),
                &mut HudMemory::default(),
                &d,
                &mut Vec::new(),
                &mut front,
            );
            let slots_drawn = front
                .under
                .quads()
                .iter()
                .filter(|q| q.uv[0] == 1.0)
                .count();
            let has_item_list = front.texts().iter().any(|t| {
                t.line
                    .as_ref()
                    .map(|l| l.chars.iter().map(|(c, _)| *c).collect::<String>())
                    .unwrap_or_else(|| t.text.clone())
                    == "64 x Stone"
            });
            (slots_drawn, has_item_list)
        };

        // 1. Container screen & Creative inventory via `Menu::hud_options()` (used by `hud_params`).
        let inventory_view = container_view(ruthenium_sim::menu::Kind::Inventory, None);
        let creative_view = container_view(
            ruthenium_sim::menu::Kind::Creative,
            Some(CreativeView {
                tabs: Vec::new(),
                selected: None,
                background: "creative_inventory/tab_items".into(),
                title: None,
                scroller: None,
                search: None,
                inventory_tab: false,
            }),
        );

        let mut m = menu();
        m.container_opened();
        assert!(matches!(m.screen, Screen::Container));
        set_preview(&mut m, true, true);

        // Shift up: suppressed -> falls back to the game's item list on both screens.
        assert!(!m.shift_held());
        assert_eq!(m.hud_options().container_preview, None);
        assert_eq!(
            render_container(&inventory_view, m.hud_options().container_preview),
            (0, true)
        );
        assert_eq!(
            render_container(&creative_view, m.hud_options().container_preview),
            (0, true)
        );

        // Left Shift down: preview slots shown, game's item list suppressed; and the options
        // the last frame kept are not used again for it, nor for a hidden HUD.
        let kept = (m.hud_options_key(), m.compute_hud_options());
        m.hud_options_cache = Some(kept);
        assert_eq!(m.hud_options().container_preview, None);
        key_ev(&mut m, SHIFT[0], true);
        let shown = m.hud_options_key();
        m.hud = !m.hud;
        assert_ne!(m.hud_options_key(), shown);
        m.hud = !m.hud;
        assert!(m.shift_held());
        assert_eq!(
            m.hud_options().container_preview,
            Some(ContainerPreviewStyle::default())
        );
        assert_eq!(
            render_container(&inventory_view, m.hud_options().container_preview),
            (27, false)
        );
        assert_eq!(
            render_container(&creative_view, m.hud_options().container_preview),
            (27, false)
        );

        // Right Shift also held, Left Shift released: Shift still held -> preview stays on.
        key_ev(&mut m, SHIFT[1], true);
        assert!(matches!(m.screen, Screen::Container));
        key_ev(&mut m, SHIFT[0], false);
        assert!(m.shift_held());
        assert_eq!(
            m.hud_options().container_preview,
            Some(ContainerPreviewStyle::default())
        );

        // Right Shift released: suppressed again -> falls back to game's item list.
        key_ev(&mut m, SHIFT[1], false);
        assert!(!m.shift_held());
        assert_eq!(m.hud_options().container_preview, None);
        assert_eq!(
            render_container(&inventory_view, m.hud_options().container_preview),
            (0, true)
        );

        // Losing window focus while Shift is held releases Shift and suppresses preview.
        key_ev(&mut m, SHIFT[0], true);
        assert!(m.hud_options().container_preview.is_some());
        m.focus(false);
        assert!(!m.shift_held());
        assert_eq!(m.hud_options().container_preview, None);

        // Shift-to-Show disabled: Shift state does not hide the preview.
        set_preview(&mut m, true, false);
        assert!(!m.shift_held());
        assert_eq!(
            m.hud_options().container_preview,
            Some(ContainerPreviewStyle::default())
        );
        assert_eq!(
            render_container(&inventory_view, m.hud_options().container_preview),
            (27, false)
        );
        assert_eq!(
            render_container(&creative_view, m.hud_options().container_preview),
            (27, false)
        );
        key_ev(&mut m, SHIFT[0], true);
        assert_eq!(
            m.hud_options().container_preview,
            Some(ContainerPreviewStyle::default())
        );
        key_ev(&mut m, SHIFT[0], false);

        // Module disabled: holding Shift does not enable preview.
        set_preview(&mut m, false, true);
        key_ev(&mut m, SHIFT[0], true);
        assert_eq!(m.hud_options().container_preview, None);
        key_ev(&mut m, SHIFT[0], false);

        // 2. Dialog path via `Menu::dialog_draw_frame()` (body of `Menu::dialog_frame()`).
        let dialog_tag = Tag::Compound({
            let mut item = Compound::new();
            item.put("id", Tag::String("minecraft:shulker_box".into()));
            let mut body = Compound::new();
            body.put("type", Tag::String("minecraft:item".into()));
            body.put("item", Tag::Compound(item));
            body.put("show_tooltip", Tag::Byte(1));
            let mut root = Compound::new();
            root.put("type", Tag::String("notice".into()));
            root.put("title", Tag::String("Box".into()));
            root.put("body", Tag::List(vec![Tag::Compound(body)]));
            root
        });
        let dialog = Arc::new(ruthenium_protocol::dialog::Dialog::from_tag(&dialog_tag).unwrap());
        let mut dm = menu();
        dm.settings.settings.game.gui_scale = 1;
        dm.container.sizes = Some(((400, 300), (400, 300)));
        dm.dialog_test_show_items(
            dialog,
            vec![DialogItem {
                stack: held(1),
                tooltip: Some(tooltip.clone()),
            }],
            false,
        );
        assert!(matches!(dm.screen, Screen::Dialog));
        // Locate the rendered dialog item so we hover directly over it.
        let mut layers = DialogLayers::default();
        let draw_dialog = |m: &mut Menu, layers: &mut DialogLayers| {
            let mut frame = ruthenium_render::DialogFrame {
                sprites: &sprites,
                font: &font,
                lang: &(),
                background: Some(3),
                book_texture: None,
                nick: None,
                layers,
                advancement_textures: Default::default(),
            };
            m.dialog_draw_frame((400, 300), &mut frame);
            let slots = layers
                .layers()
                .iter()
                .flat_map(|l| l.layout.under.quads().iter().chain(l.layout.over.quads()))
                .filter(|q| q.uv[0] == 1.0)
                .count();
            let has_item_list = layers
                .layers()
                .iter()
                .flat_map(|l| l.layout.texts().iter())
                .any(|t| {
                    t.line
                        .as_ref()
                        .map(|l| l.chars.iter().map(|(c, _)| *c).collect::<String>())
                        .unwrap_or_else(|| t.text.clone())
                        == "64 x Stone"
                });
            (slots, has_item_list)
        };
        draw_dialog(&mut dm, &mut layers);
        let item_pos = layers
            .layers()
            .iter()
            .flat_map(|l| l.layout.items.iter())
            .next()
            .map(|i| (i.x as f32 + 1.0, i.y as f32 + 1.0))
            .expect("dialog item laid out");
        dm.mouse = Some(item_pos);

        // Shift-to-Show enabled on Dialog: suppressed with Shift up, shown with Shift held.
        set_preview(&mut dm, true, true);
        assert_eq!(draw_dialog(&mut dm, &mut layers), (0, true));
        key_ev(&mut dm, SHIFT[0], true);
        assert_eq!(draw_dialog(&mut dm, &mut layers), (27, false));
        key_ev(&mut dm, SHIFT[0], false);
        assert_eq!(draw_dialog(&mut dm, &mut layers), (0, true));
        // Right Shift also works on Dialog.
        key_ev(&mut dm, SHIFT[1], true);
        assert!(matches!(dm.screen, Screen::Dialog));
        assert_eq!(draw_dialog(&mut dm, &mut layers), (27, false));
        key_ev(&mut dm, SHIFT[1], false);

        // Shift-to-Show disabled on Dialog: shown regardless of Shift state.
        set_preview(&mut dm, true, false);
        assert_eq!(draw_dialog(&mut dm, &mut layers), (27, false));
        key_ev(&mut dm, SHIFT[0], true);
        assert_eq!(draw_dialog(&mut dm, &mut layers), (27, false));
        key_ev(&mut dm, SHIFT[0], false);
    }

    #[test]
    fn hud_editor_drags_and_group_drags_snap_to_vanilla_hud_parts_and_alt_frees() {
        use ruthenium_ui::hud::{PartsShown, VanillaParts};

        let mut m = menu();
        m.open_hud_editor();
        // Hide the panel so it does not intercept clicks on the screen edges.
        if let Some(panel) = &mut m.mods.panel {
            panel.set_hidden(true);
        }
        let fps = by_id("fps").unwrap();
        let ping = by_id("ping").unwrap();
        m.mods.profile.state_mut(fps).placement = ruthenium_mods::place::Placement::new(
            ruthenium_mods::place::Anchor::TopLeft,
            20.0,
            20.0,
        );
        m.mods.profile.state_mut(ping).placement = ruthenium_mods::place::Placement::new(
            ruthenium_mods::place::Anchor::TopLeft,
            90.0,
            20.0,
        );

        let vanilla = VanillaParts {
            hotbar: Some([149.0, 248.0, 182.0, 22.0]),
            health: Some([149.0, 231.0, 81.0, 9.0]),
            ..VanillaParts::default()
        };
        let frame_vanilla = |m: &mut Menu| -> HudExtras {
            let view = m.mods_before_frame(SIZE, SIZE);
            let names = KeyNames::default();
            let cx = HudCtx {
                preview: true,
                hud_parts: PartsShown {
                    vanilla,
                    ..PartsShown::default()
                },
                ..HudCtx::empty(&names)
            };
            let server = ServerPolicy::default();
            let gate = Gate {
                hud_hidden: false,
                reduced_debug_info: false,
                server: &server,
            };
            let mut out = HudExtras::new();
            let view = View {
                editing: true,
                ..view
            };
            let mods = &mut m.mods;
            lay_out(
                &mods.profile,
                &cx,
                &gate,
                view,
                &Sixes,
                None,
                &mut out,
                &mut mods.layout,
            );
            // Keep only the two modules under test so unrelated preview boxes don't compete
            // with the vanilla HUD snap lines at the same coordinates.
            mods.layout
                .placed
                .retain(|p| p.module == fps || p.module == ping);
            mods.editor
                .draw(&mods.layout, view.px, &Sixes, false, &mut out);
            out
        };
        let move_to = |m: &mut Menu, x: f32, y: f32| -> HudExtras {
            m.mouse_moved(4.0 * x, 4.0 * y, 0.0, 0.0);
            frame_vanilla(m)
        };

        frame_vanilla(&mut m);
        assert_eq!(m.mods.layout.snap_targets.len(), 2);

        // Clicking on the hotbar selects nothing (vanilla HUD parts are not selectable).
        move_to(&mut m, 180.0, 255.0);
        left(&mut m, true);
        left(&mut m, false);
        assert!(m.mods.editor.selection().is_empty());

        // Drag FPS near the hotbar's left edge (149) and health's top edge (231).
        let fps_rect = |m: &Menu| {
            m.mods
                .layout
                .placed
                .iter()
                .find(|p| p.module == fps)
                .unwrap()
                .rect
        };
        let r0 = fps_rect(&m);
        move_to(&mut m, r0.x + 1.0, r0.y + 1.0);
        left(&mut m, true);
        // Move so left = 150.5 (1.5 from hotbar left 149) and top = 232.0 (1.0 from health top 231,
        // clear of Chat's default bottom edge at 230).
        let out = move_to(&mut m, 150.5 + 1.0, 232.0 + 1.0);
        let r1 = fps_rect(&m);
        assert_eq!((r1.x, r1.y), (149.0, 231.0));
        // Magenta guides (0xFFFF_55FF) are drawn.
        assert_eq!(
            out.quads()
                .iter()
                .filter(|q| q.color == 0xFFFF_55FF)
                .count(),
            2
        );

        // Holding Alt bypasses vanilla HUD snapping and clears guides.
        m.key(ALT[0], true, false, false, false, &NoClipboard);
        let out = move_to(&mut m, 150.5 + 1.0, 232.0 + 1.0);
        let r_free = fps_rect(&m);
        assert_eq!((r_free.x, r_free.y), (150.5, 232.0));
        assert_eq!(
            out.quads()
                .iter()
                .filter(|q| q.color == 0xFFFF_55FF)
                .count(),
            0
        );
        m.key(ALT[0], false, false, false, false, &NoClipboard);
        left(&mut m, false);

        // Group drag (FPS + Ping): snap the group box's horizontal middle to health's middle (189.5).
        m.mods.profile.state_mut(fps).placement = ruthenium_mods::place::Placement::new(
            ruthenium_mods::place::Anchor::TopLeft,
            20.0,
            20.0,
        );
        m.mods.profile.state_mut(ping).placement = ruthenium_mods::place::Placement::new(
            ruthenium_mods::place::Anchor::TopLeft,
            90.0,
            20.0,
        );
        frame_vanilla(&mut m);
        m.mods.editor.select(&[fps, ping]);
        let r_fps = fps_rect(&m);
        let r_ping = m
            .mods
            .layout
            .placed
            .iter()
            .find(|p| p.module == ping)
            .unwrap()
            .rect;
        let group_w = r_ping.right() - r_fps.x;
        // Grab at fps top-left + (1, 1). Target group centre = 189.5 => target group x = 189.5 - 0.5 * group_w.
        move_to(&mut m, r_fps.x + 1.0, r_fps.y + 1.0);
        left(&mut m, true);
        let target_x = 189.5 - 0.5 * group_w;
        let out = move_to(&mut m, target_x + 1.0 + 1.0, 120.0);
        let new_fps = fps_rect(&m);
        let new_ping = m
            .mods
            .layout
            .placed
            .iter()
            .find(|p| p.module == ping)
            .unwrap()
            .rect;
        let new_centre = 0.5 * (new_fps.x + new_ping.right());
        assert!((new_centre - 189.5).abs() <= 0.25, "centre={new_centre}");
        assert!(out.quads().iter().any(|q| q.color == 0xFFFF_55FF));
        left(&mut m, false);
    }

    #[test]
    fn input_script_modifiers_and_chords_drive_hud_editor_and_hub() {
        use crate::input_script::{InputScript, ScriptModifiers, Step};
        use std::time::{Duration, Instant};

        // Runs a parsed `--input` script through the exact modifier/key/text/pointer path
        // that `client.rs` uses when dispatching scripted steps to `Menu`.
        fn run_script(m: &mut Menu, script: &str) {
            let mut s = InputScript::parse(script).expect("valid --input script");
            let mut mods = ScriptModifiers::default();
            let mut ptr = (0.0f32, 0.0f32);
            let t = Instant::now();
            // Arm the script, then advance far enough to execute all steps in order.
            assert!(s.due(t, true).is_empty() || !script.is_empty());
            let mut all = s.due(t, true);
            all.extend(s.due(t + Duration::from_secs(60), true));
            for step in all {
                match step {
                    Step::Key {
                        scancode,
                        down,
                        mods: explicit,
                    } => {
                        let (shift, shortcut) = mods.key(scancode, down, explicit);
                        m.key(scancode, down, false, shift, shortcut, &NoClipboard);
                    }
                    Step::Button {
                        button: 1,
                        down,
                        mods: explicit,
                    } => {
                        let shift = mods.click_shift(explicit);
                        let (ux, uy) = m.scale.unwrap().from_window(ptr.0, ptr.1, SIZE, SIZE);
                        m.hud_editor_button(1, down, ux, uy, shift);
                    }
                    Step::Button { button, down, .. } => m.other_mouse_button(button, down),
                    Step::Move(x, y) => {
                        let (dx, dy) = (x - ptr.0, y - ptr.1);
                        ptr = (x, y);
                        m.mouse_moved(x, y, dx, dy);
                    }
                    Step::Text(text) => m.text_input(&text),
                    Step::Wheel(notches) => m.wheel(notches, (0.0, notches)),
                    Step::Shot | Step::Size(..) => {}
                }
            }
        }

        // 1. HUD Editor: Ctrl+A (chord), Ctrl+F (chord), held Ctrl+A / Ctrl+Z / Ctrl+Shift+Z,
        // Shift+Tab, Shift+Right (10-unit nudge), and Shift+click multi-select.
        let mut m = menu();
        m.open_hud_editor();
        frame(&mut m);
        let on_hud = m.mods.layout.placed.len();
        assert!(on_hud > 2);

        // Chord `ctrl+a` selects every module laid out.
        run_script(&mut m, "ctrl+a@10");
        assert_eq!(m.mods.editor.selection().len(), on_hud);

        // Chord `ctrl+f` clears the selection and focuses the panel's search field.
        run_script(&mut m, "ctrl+f@10 type=fps@0");
        assert!(m.mods.editor.selection().is_empty());
        assert!(panel(&m).searching());
        assert_eq!(panel(&m).query(), "fps");

        // Leave search with Escape, then test held `hold=ctrl` + `key.keyboard.a+` + `up=ctrl`.
        run_script(
            &mut m,
            "key.keyboard.escape+@10 key.keyboard.escape-@0 hold=ctrl@10 key.keyboard.a+@10 key.keyboard.a-@0 up=ctrl@10",
        );
        assert!(!panel(&m).searching());
        assert_eq!(m.mods.editor.selection().len(), on_hud);

        // Select one module with Tab, then Shift+Tab wraps backwards, then Shift+Right nudges 10 units,
        // then Ctrl+Z undoes and Ctrl+Shift+Z redoes.
        run_script(&mut m, "key.keyboard.escape+@10 key.keyboard.escape-@0");
        assert!(m.mods.editor.selection().is_empty());
        run_script(&mut m, "key.keyboard.tab+@10 key.keyboard.tab-@0");
        let first = m.mods.editor.selected().expect("first module selected");
        run_script(&mut m, "shift+tab@10");
        let last = m.mods.editor.selected().expect("wrapped to last module");
        assert_ne!(first, last);
        // Move `fps` to a clear interior spot so a 10-unit Shift+Right nudge isn't clamped.
        let fps = by_id("fps").unwrap();
        m.mods.profile.state_mut(fps).placement = ruthenium_mods::place::Placement::new(
            ruthenium_mods::place::Anchor::TopLeft,
            40.0,
            40.0,
        );
        frame(&mut m);
        m.mods.editor.select(&[fps]);
        let before_x = m
            .mods
            .layout
            .placed
            .iter()
            .find(|p| p.module == fps)
            .unwrap()
            .rect
            .x;
        run_script(&mut m, "shift+right@10");
        frame(&mut m);
        let after_x = m
            .mods
            .layout
            .placed
            .iter()
            .find(|p| p.module == fps)
            .unwrap()
            .rect
            .x;
        assert_eq!(after_x, before_x + 10.0);
        run_script(&mut m, "ctrl+z@10");
        frame(&mut m);
        let undone_x = m
            .mods
            .layout
            .placed
            .iter()
            .find(|p| p.module == fps)
            .unwrap()
            .rect
            .x;
        assert_eq!(undone_x, before_x);
        run_script(&mut m, "ctrl+shift+z@10");
        frame(&mut m);
        let redone_x = m
            .mods
            .layout
            .placed
            .iter()
            .find(|p| p.module == fps)
            .unwrap()
            .rect
            .x;
        assert_eq!(redone_x, after_x);

        // Shift+click via chord `shift+key.mouse.left+` adds a second (topmost) module.
        let top = m
            .mods
            .layout
            .placed
            .last()
            .expect("at least one module")
            .module;
        assert_ne!(top, fps);
        m.mods.profile.state_mut(top).placement = ruthenium_mods::place::Placement::new(
            ruthenium_mods::place::Anchor::TopLeft,
            220.0,
            180.0,
        );
        if let Some(p) = &mut m.mods.panel {
            p.set_hidden(true);
        }
        frame(&mut m);
        let pr = m
            .mods
            .layout
            .placed
            .iter()
            .find(|p| p.module == top)
            .unwrap()
            .rect;
        let script = format!(
            "move={},{}@10 shift+key.mouse.left+@10 shift+key.mouse.left-@0",
            4.0 * (pr.x + 2.0),
            4.0 * (pr.y + 2.0)
        );
        run_script(&mut m, &script);
        assert_eq!(m.mods.editor.selection(), &[fps, top]);

        // 2. Hub (Ruthenium Options): Ctrl+F focuses search, typing fills it, Ctrl+A selects
        // all text in the search field so typing replaces it.
        let mut h = menu();
        h.open_hub(h.scale.unwrap(), HubView::Settings);
        assert!(matches!(h.screen, Screen::Hub));
        run_script(&mut h, "ctrl+f@10 type=ping@0");
        let hub = h.mods.hub.as_ref().expect("hub open");
        assert!(hub.searching());
        assert_eq!(hub.query(), "ping");
        run_script(&mut h, "ctrl+a@10 type=fps@0");
        let hub = h.mods.hub.as_ref().expect("hub open");
        assert_eq!(hub.query(), "fps");
    }

    #[test]
    fn right_shift_chords_keep_options_open_while_solo_tap_closes() {
        let mut m = menu();
        // Open Ruthenium Options from the world with Right Shift down; releasing that
        // opening press must NOT immediately close the window.
        m.key(SCANCODE_RIGHT_SHIFT, true, false, true, false, &NoClipboard);
        assert!(matches!(m.screen, Screen::Hub) && m.mods.hub_over_world);
        m.key(
            SCANCODE_RIGHT_SHIFT,
            false,
            false,
            false,
            false,
            &NoClipboard,
        );
        assert!(matches!(m.screen, Screen::Hub));

        // Find a category lane that scrolls (Interface has 7+ modules, or open Crowd).
        let scale = m.scale.unwrap();
        m.open_hub(scale, HubView::Crowd);
        m.mods.hub_over_world = true;
        let slab0 = m.mods.hub.as_ref().unwrap().slab_rect(0);
        let pointer = (slab0.x + 20.0, slab0.y + 40.0);
        m.mods.hub.as_mut().unwrap().pointer(Some(pointer));
        assert_eq!(m.mods.hub.as_ref().unwrap().lane_scroll(0), 0.0);

        // 1. Hold Right Shift + wheel -> turns the lane; releasing Right Shift keeps Hub open!
        m.key(SCANCODE_RIGHT_SHIFT, true, false, true, false, &NoClipboard);
        assert!(matches!(m.screen, Screen::Hub));
        // Key repeats while holding Right Shift must not close the window either.
        m.key(SCANCODE_RIGHT_SHIFT, true, true, true, false, &NoClipboard);
        assert!(matches!(m.screen, Screen::Hub));
        m.wheel(-1.0, (0.0, -1.0));
        m.mods.hub.as_mut().unwrap().update(10.0);
        let after_rshift = m.mods.hub.as_ref().unwrap().lane_scroll(0);
        assert!(after_rshift > 0.0, "Right Shift+wheel should turn the lane");
        m.key(
            SCANCODE_RIGHT_SHIFT,
            false,
            false,
            false,
            false,
            &NoClipboard,
        );
        assert!(
            matches!(m.screen, Screen::Hub),
            "releasing Right Shift after Shift+wheel must keep window open"
        );

        // 2. Hold Left Shift + wheel -> also turns the lane!
        m.key(SHIFT[0], true, false, true, false, &NoClipboard);
        m.wheel(-1.0, (0.0, -1.0));
        m.mods.hub.as_mut().unwrap().update(10.0);
        assert!(m.mods.hub.as_ref().unwrap().lane_scroll(0) > after_rshift);
        m.key(SHIFT[0], false, false, false, false, &NoClipboard);
        assert!(matches!(m.screen, Screen::Hub));

        // 3. Hold Right Shift + Tab (Shift+Tab) -> keeps window open on release!
        m.key(SCANCODE_RIGHT_SHIFT, true, false, true, false, &NoClipboard);
        m.key(SCANCODE_TAB, true, false, true, false, &NoClipboard);
        m.key(SCANCODE_TAB, false, false, true, false, &NoClipboard);
        m.key(
            SCANCODE_RIGHT_SHIFT,
            false,
            false,
            false,
            false,
            &NoClipboard,
        );
        assert!(matches!(m.screen, Screen::Hub));

        // 4. Solo Right Shift tap (with repeats ignored) cleanly closes into the world.
        m.key(SCANCODE_RIGHT_SHIFT, true, false, true, false, &NoClipboard);
        assert!(matches!(m.screen, Screen::Hub));
        m.key(SCANCODE_RIGHT_SHIFT, true, true, true, false, &NoClipboard);
        assert!(matches!(m.screen, Screen::Hub));
        m.key(
            SCANCODE_RIGHT_SHIFT,
            false,
            false,
            false,
            false,
            &NoClipboard,
        );
        assert!(matches!(m.screen, Screen::Game) && m.mods.hub.is_none());

        // 5. Same care in HUD Editor: Right Shift + arrow nudge stays open; solo tap closes.
        m.open_hud_editor();
        let fps = by_id("fps").unwrap();
        m.mods.profile.state_mut(fps).enabled = true;
        frame(&mut m);
        m.mods.editor.select(&[fps]);
        let before_x = m.mods.profile.state(fps).placement.offset[0];
        m.key(SCANCODE_RIGHT_SHIFT, true, false, true, false, &NoClipboard);
        m.key(SCANCODE_RIGHT, true, false, true, false, &NoClipboard);
        m.key(SCANCODE_RIGHT, false, false, true, false, &NoClipboard);
        m.key(
            SCANCODE_RIGHT_SHIFT,
            false,
            false,
            false,
            false,
            &NoClipboard,
        );
        assert!(matches!(m.screen, Screen::HudEditor));
        assert!(m.mods.profile.state(fps).placement.offset[0] > before_x);
        // Solo Right Shift tap closes HUD Editor.
        key(&mut m, SCANCODE_RIGHT_SHIFT, false, false);
        assert!(matches!(m.screen, Screen::Game));
    }

    /// The Crosshair's and the Hit Indicator's Shape are tiles of pictures, the chosen
    /// one named under the label; a change to the gap draws them again.
    #[test]
    fn shapes_are_pictured_and_follow_the_other_settings() {
        let mut m = menu();
        let marker = by_id("hit_indicator").unwrap();
        let spec = m.hub_spec();
        let shape = &spec.modules[marker].settings[0];
        let ControlSpec::Pictures(pictures) = &shape.control else {
            panic!("{:?}", shape.control)
        };
        let names: Vec<&str> = pictures.iter().map(|p| p.0.as_str()).collect();
        assert_eq!(names, ["X", "Plus", "Circle", "Diamond"]);
        assert_eq!(shape.detail, "X");
        let crosshair = by_id("crosshair").unwrap();
        assert!(matches!(
            spec.modules[crosshair].settings[0].control,
            ControlSpec::Pictures(_)
        ));
        // Other choices are words still.
        assert!(matches!(
            spec.modules[marker].settings.last().unwrap().control,
            ControlSpec::Choice(_)
        ));
        let scale = m.scale.unwrap();
        m.open_hub(scale, HubView::Module(marker));
        let reach = |m: &Menu| {
            let rows = m.mods.hub.as_ref().unwrap().module_rows().unwrap();
            rows.pictures(1)
                .iter()
                .flatten()
                .map(|[x, _]| x.abs())
                .max()
        };
        let before = reach(&m);
        m.hub_event(HubEvent::ModuleSetting {
            module: marker,
            setting: 1,
            value: 5,
        });
        assert_eq!(reach(&m), before.map(|r| r + 3), "gap 2 to 5");
        m.hub_event(HubEvent::ModuleSetting {
            module: marker,
            setting: 0,
            value: 2,
        });
        let rows = m.mods.hub.as_ref().unwrap().module_rows().unwrap();
        assert_eq!(rows.value(1), Some(2));
        let specs = module_setting_specs(MODULES[marker], m.mods.profile.state(marker));
        assert_eq!(specs[0].detail, "Circle");
    }

    #[test]
    fn reset_puts_a_modules_settings_back_and_its_page_shows_them() {
        let mut m = menu();
        let tags = by_id("nametags").unwrap();
        let defaults: Vec<usize> = MODULES[tags].settings().iter().map(|s| s.default).collect();
        let state = m.mods.profile.state_mut(tags);
        state.enabled = true;
        state.values = vec![1, 0, 1, 2];
        let scale = m.scale.unwrap();
        m.open_hub(scale, HubView::Module(tags));
        m.mods.changed = None;
        m.hub_event(HubEvent::ResetModule(tags));
        // Its settings are the defaults; it stays on.
        let state = m.mods.profile.state(tags);
        assert_eq!(state.values, defaults);
        assert!(state.enabled && m.mods.changed.is_some());
        // Its page shows them (row 0 is its switch).
        let rows = m.mods.hub.as_ref().unwrap().module_rows().unwrap();
        for (k, &v) in defaults.iter().enumerate() {
            assert_eq!(rows.value(k + 1), Some(v), "{k}");
        }
        assert_eq!(m.mods.hub.as_ref().unwrap().open(), Some(tags));
        // Nothing left to put back: nothing to save.
        m.mods.changed = None;
        m.hub_event(HubEvent::ResetModule(tags));
        assert!(m.mods.changed.is_none());
    }

    #[test]
    fn slabs_keep_symbols_and_hud_modules_preview_on_their_page() {
        let mut m = menu();
        m.set_fps(144.0, 110.0);
        let spec = m.hub_spec();
        assert_eq!(spec.modules.len(), MODULES.len());

        let mut with_preview = 0;
        let mut without_preview = 0;
        for (i, module) in MODULES.iter().enumerate() {
            let preview = &spec.modules[i].preview;
            // (Zoom's text is off until asked for: no preview until then.)
            if module.id() == "zoom" {
                continue;
            }
            if module.on_hud() {
                let p = preview
                    .as_ref()
                    .unwrap_or_else(|| panic!("HUD module {} should have a preview", module.id()));
                assert!(p.size[0] > 0.0 && p.size[1] > 0.0, "{}", module.id());
                assert!(
                    !p.fills.is_empty()
                        || !p.texts.is_empty()
                        || !p.items.is_empty()
                        || !p.images.is_empty(),
                    "{}",
                    module.id()
                );
                with_preview += 1;
            } else {
                assert!(
                    preview.is_none(),
                    "non-HUD module {} should keep its symbol",
                    module.id()
                );
                without_preview += 1;
            }
        }
        assert!(with_preview > 15 && without_preview > 5);

        // Across menu sizes and resolutions: the slabs show symbols only, and a HUD
        // module's page shows its preview in a well over its rows; nothing is cut off.
        for factor in [0.9, 1.0, 1.15, 1.3] {
            for (w, h) in [(1600, 900), (1024, 768)] {
                let scale = UiScale::sized(w, h, factor);
                let mut hub = HubScreen::new(scale, &m.fonts, spec.clone());
                assert!(hub.cut_off().is_empty(), "{:?}", hub.cut_off());
                assert!(hub.icons().is_empty());
                let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
                hub.draw(&mut shapes, &mut text, None, Some(3), Some(4));
                let symbols = shapes
                    .shapes()
                    .iter()
                    .filter(|sh| sh.image.is_some_and(|i| i.texture == 4))
                    .count();
                assert!(symbols > 0);
                for (i, module) in MODULES.iter().enumerate() {
                    hub.open_module(Some(i), &m.fonts);
                    let well = hub.preview_rect();
                    let shows = module.on_hud() && module.id() != "zoom";
                    assert_eq!(well.is_some(), shows, "{}", module.id());
                    if let Some(well) = well {
                        let rows = hub.module_rows().unwrap().frame().unwrap();
                        assert!(well.y + well.h <= rows.y, "{}", module.id());
                    }
                }
            }
        }

        // Changing a module's setting while Hub is open refreshes its preview live.
        let fps = by_id("fps").unwrap();
        let lows_idx = MODULES[fps]
            .settings()
            .iter()
            .position(|s| s.key == "lows")
            .unwrap();
        let scale = m.scale.unwrap();
        m.open_hub(scale, HubView::Modules);
        let before = m.module_preview(fps).unwrap();
        assert_eq!(before.texts[0].text, "144 FPS");
        m.hub_event(HubEvent::ModuleSetting {
            module: fps,
            setting: lows_idx,
            value: 1,
        });
        let after = m.module_preview(fps).unwrap();
        assert!(after.texts[0].text.contains("1%"), "{:?}", after.texts);
    }

    #[test]
    fn server_policy_changes_live_update_open_ruthenium_options() {
        let mut m = menu();
        let zoom = by_id("zoom").unwrap();
        let ping = by_id("ping").unwrap();
        let ping_mode = MODULES[ping]
            .settings()
            .iter()
            .position(|s| s.key == "mode")
            .unwrap();

        // 1. Open on Modules lanes with an active search query: policy change updates
        // Zoom's slab note without resetting search query or tab.
        let scale = m.scale.unwrap();
        m.open_hub(scale, HubView::Modules);
        m.mods.hub.as_mut().unwrap().set_query("zoom", &m.fonts);
        assert_eq!(m.mods.hub.as_ref().unwrap().module_note(zoom), None);

        m.mods.server = std::sync::Arc::new(ServerPolicy::disabling(&["zoom"]));
        m.mods_before_frame(SIZE, SIZE);
        {
            let hub = m.mods.hub.as_ref().unwrap();
            assert_eq!(hub.tab(), HubTab::Modules);
            assert_eq!(hub.query(), "zoom");
            assert_eq!(hub.module_note(zoom), Some("Not allowed on this server"));
        }

        // Policy reset clears the note live.
        m.mods.server = std::sync::Arc::new(ServerPolicy::default());
        m.mods_before_frame(SIZE, SIZE);
        assert_eq!(m.mods.hub.as_ref().unwrap().module_note(zoom), None);
        assert_eq!(m.mods.hub.as_ref().unwrap().query(), "zoom");

        // 2. Open Zoom's settings page and focus a row: policy change updates the notice
        // banner live without losing row focus or leaving the page.
        m.mods
            .hub
            .as_mut()
            .unwrap()
            .open_module(Some(zoom), &m.fonts);
        key(&mut m, SCANCODE_DOWN, false, false);
        key(&mut m, SCANCODE_DOWN, false, false);
        assert_eq!(
            m.mods
                .hub
                .as_ref()
                .unwrap()
                .module_rows()
                .unwrap()
                .focused(),
            Some(1)
        );
        assert_eq!(m.mods.hub.as_ref().unwrap().detail_note(), None);

        m.mods.server = std::sync::Arc::new(ServerPolicy::disabling(&["zoom"]));
        m.mods_before_frame(SIZE, SIZE);
        {
            let hub = m.mods.hub.as_ref().unwrap();
            assert_eq!(hub.open(), Some(zoom));
            assert_eq!(hub.module_rows().unwrap().focused(), Some(1));
            assert_eq!(hub.detail_note(), Some("Not allowed on this server"));
            assert_eq!(hub.module_note(zoom), Some("Not allowed on this server"));
        }

        // 3. Open Ping's settings page in Precise mode: disabling `precise_ping` updates
        // the notice banner and slab live while keeping row focus; toggling Mode updates
        // the notice immediately too.
        m.mods.server = std::sync::Arc::new(ServerPolicy::default());
        m.mods_before_frame(SIZE, SIZE);
        m.mods
            .hub
            .as_mut()
            .unwrap()
            .open_module(Some(ping), &m.fonts);
        m.hub_event(HubEvent::ModuleSetting {
            module: ping,
            setting: ping_mode,
            value: 1,
        });
        key(&mut m, SCANCODE_DOWN, false, false);
        assert_eq!(
            m.mods
                .hub
                .as_ref()
                .unwrap()
                .module_rows()
                .unwrap()
                .focused(),
            Some(0)
        );
        assert_eq!(m.mods.hub.as_ref().unwrap().detail_note(), None);

        m.mods.server = std::sync::Arc::new(ServerPolicy::disabling(&["precise_ping"]));
        m.mods_before_frame(SIZE, SIZE);
        {
            let hub = m.mods.hub.as_ref().unwrap();
            assert_eq!(hub.open(), Some(ping));
            assert_eq!(hub.module_rows().unwrap().focused(), Some(0));
            assert_eq!(
                hub.detail_note(),
                Some("Precise mode not allowed on this server")
            );
            assert_eq!(
                hub.module_note(ping),
                Some("Precise mode not allowed on this server")
            );
        }

        // Switching Mode back to Player List while policy still disallows precise_ping
        // clears the notice; switching back to Precise restores it.
        m.hub_event(HubEvent::ModuleSetting {
            module: ping,
            setting: ping_mode,
            value: 0,
        });
        assert_eq!(m.mods.hub.as_ref().unwrap().detail_note(), None);
        m.hub_event(HubEvent::ModuleSetting {
            module: ping,
            setting: ping_mode,
            value: 1,
        });
        assert_eq!(
            m.mods.hub.as_ref().unwrap().detail_note(),
            Some("Precise mode not allowed on this server")
        );

        // Server allows precise_ping again: notice clears while keeping focus on Ping.
        m.mods.server = std::sync::Arc::new(ServerPolicy::default());
        m.mods_before_frame(SIZE, SIZE);
        {
            let hub = m.mods.hub.as_ref().unwrap();
            assert_eq!(hub.open(), Some(ping));
            assert_eq!(hub.module_rows().unwrap().focused(), Some(0));
            assert_eq!(hub.detail_note(), None);
        }
    }
}
