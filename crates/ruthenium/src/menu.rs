//! Ruthenium's out-of-game menus: the title screen, the server list and its forms, the
//! accounts and signing in, the settings, and joining a server (connecting, the code of
//! conduct, and why a session ended). Lays them out for the window, prepares the glyph atlas and the logo in the background and
//! uploads them, routes input to the screen showing, and builds each frame's shapes and
//! text.

use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::Instant;

use ruthenium_gpu::{Arrival, TextureDesc, TextureId};
use ruthenium_net::server_list::{MAX_ADDRESS, MAX_NAME, PackStatus, ServerEntry};
use ruthenium_platform::Window;

/// Where copied text goes and pasted text comes from.
pub trait Clipboard {
    fn get(&self) -> Option<String>;
    fn set(&self, text: &str);
}

impl Clipboard for Window {
    fn get(&self) -> Option<String> {
        self.clipboard_text()
    }

    fn set(&self, text: &str) {
        self.set_clipboard_text(text);
    }
}
use ruthenium_render::{GuiFrame, Renderer};
use ruthenium_ui::logo::Logo;
use ruthenium_ui::modern::form::ScrollKey;
use ruthenium_ui::modern::servers::IconHit;
use ruthenium_ui::modern::{
    AccountView, AccountsScreen, Action, BedScreen, ButtonStates, Centre, Ease, EditKey, Field,
    FormButton, FormScreen, FormSpec, Key, MenuTransition, OptionsSpec, OptionsWindow, PauseScreen,
    Presence, SettingsEvent, SetupButton, SetupScreen, ShapeList, Symbol, SymbolSheet, TitleScreen,
    UiScale, WEIGHTS,
};
use ruthenium_ui::scale::GuiScale;
use ruthenium_ui::text::{
    ATLAS_SIZE, FaceId, Fonts, GlyphAtlas, MAX_ATLAS_SIZE, Rendered, TextList, TextStyle,
};

use ruthenium_ui::face::Face;
use ruthenium_ui::hud::toast::SystemToastId;

use ruthenium_net::connection::Stage as NetStage;
use ruthenium_sim::chat_abilities::ChatAbilities;
use ruthenium_sim::session::{Session, SessionEvent, Transfer};

use crate::account::{AccountStatus, Accounts, Stage, failure_lines};
use crate::ingame::InGame;
use crate::join::Joiner;
use crate::route::RoutePlayer;
use crate::servers::{Selected, Servers, valid_address};
use crate::settings::{GAME, QualityPreset, QualityTier, Row, Settings, SettingsFile, rows_of};
use chat::{ChatHistory, ChatMethod, ChatOutcome, ChatScreen, Drafts, ExitReason};

pub use mods::HubView;

type HudOptionsKey = (u64, u64, [bool; 4], usize);

mod advancements;
mod book;
mod chat;
mod chat_click;
mod closing;
mod command;
mod container;
mod debug_keys;
mod debug_screen;
mod dialog;
mod game_mode_switcher;
mod keys;
mod language;
mod mods;
mod now_playing;
mod packs;
mod packs_screen;
mod playtime;
mod readouts;
mod server_icon;
mod setup;
pub use dialog::dialog_summary;
pub use mods::{hud_profiles_dir, profile_stem_ok};
pub use packs::{prompt_lines, toast_lines};
pub use playtime::{playtime_path, server_key};
pub use setup::Offer as SetupOffer;

/// Side of the logo texture's top level.
const LOGO_SIZE: u32 = 512;
/// Side of the window icon.
pub const ICON_SIZE: u32 = 256;

/// SDL scancodes the menus use.
const SCANCODE_A: u32 = 4;
const SCANCODE_C: u32 = 6;
const SCANCODE_V: u32 = 25;
const SCANCODE_X: u32 = 27;
const SCANCODE_F: u32 = 9;
const SCANCODE_RETURN: u32 = 40;
const SCANCODE_ESCAPE: u32 = 41;
const SCANCODE_BACKSPACE: u32 = 42;
const SCANCODE_TAB: u32 = 43;
const SCANCODE_SPACE: u32 = 44;
const SCANCODE_F5: u32 = 62;
const SCANCODE_HOME: u32 = 74;
const SCANCODE_PAGE_UP: u32 = 75;
const SCANCODE_DELETE: u32 = 76;
const SCANCODE_END: u32 = 77;
const SCANCODE_PAGE_DOWN: u32 = 78;
const SCANCODE_RIGHT: u32 = 79;
const SCANCODE_LEFT: u32 = 80;
const SCANCODE_DOWN: u32 = 81;
const SCANCODE_UP: u32 = 82;
const SCANCODE_KP_ENTER: u32 = 88;
/// The longest step the menus' motion takes in one frame (after a stall or a hidden window).
const MAX_STEP: f32 = 0.1;
/// Time constant of the menus' fade-in once their text and logo are on the GPU.
const APPEAR_TAU: f32 = 0.09;
/// The title's buttons coming in after the setup.
const TITLE_REVEAL_TAU: f32 = 0.16;
/// Settings are saved once they have stayed put this long (a slider being dragged
/// changes many times), on leaving the Settings screen, and at exit.
const SAVE_AFTER: std::time::Duration = std::time::Duration::from_millis(500);

/// Letter pairs Nunito joins into one glyph (its `liga` feature), which the characters
/// one by one never produce.
const LIGATURES: &str = "ff fi fl ffi ffl";

/// Every printable ASCII character: what the menus' text uses for now.
const ASCII: &str = " !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~";

/// Vanilla's default name for a server added without one (`selectServer.defaultName`).
const DEFAULT_NAME: &str = "Minecraft Server";

/// What the background thread prepares.
struct Prepared {
    atlas: GlyphAtlas,
    logo: Logo,
    symbols: SymbolSheet,
    icon: Vec<u8>,
    ms: f64,
}

enum Atlas {
    Building(JoinHandle<Prepared>),
    /// Built; the textures wait for room in the upload ring.
    Upload {
        atlas: GlyphAtlas,
        logo: Logo,
        symbols: SymbolSheet,
        atlas_texture: Option<TextureId>,
        logo_texture: Option<TextureId>,
        symbols_texture: Option<TextureId>,
    },
    Ready {
        atlas: GlyphAtlas,
        texture: TextureId,
        logo: TextureId,
        /// The modules' symbols (a [`SymbolSheet`]).
        symbols: TextureId,
    },
    Failed,
}

/// Glyphs on their way into the atlas: rendered on a thread, put in a copy of the atlas,
/// uploaded, and swapped in once the GPU has them.
#[derive(Debug, Default)]
enum AtlasWork {
    #[default]
    Idle,
    Rendering(JoinHandle<Rendered>),
    Patching(Vec<ruthenium_ui::text::GlyphPatch>),
    Growing(JoinHandle<GlyphAtlas>),
    Uploading(GlyphAtlas, Option<TextureId>),
}

/// The title's account chip for `status`.
fn chip(status: &AccountStatus) -> String {
    match status {
        AccountStatus::None => "Sign in".into(),
        AccountStatus::Checking(n) => format!("Signing in as {n}..."),
        AccountStatus::SignedIn {
            name,
            may_play_online: true,
        } => name.clone(),
        AccountStatus::SignedIn { name, .. } => format!("{name}: multiplayer is off"),
        AccountStatus::Failed { name, reason } => format!("{name}: {reason}"),
    }
}

/// An account's face, on its way to the GPU.
#[derive(Debug, Default)]
enum FaceTexture {
    #[default]
    None,
    /// Waiting for room in the upload ring, or for the menus that show it.
    Pending(Face),
    Ready(TextureId, Face),
}

impl FaceTexture {
    /// Nothing shows it for now: the texture to let go.
    fn rest(&mut self) -> Option<TextureId> {
        match std::mem::take(self) {
            FaceTexture::Ready(t, face) => {
                *self = FaceTexture::Pending(face);
                Some(t)
            }
            other => {
                *self = other;
                None
            }
        }
    }
}

/// The Accounts screen's line under the account in use.
fn detail(status: &AccountStatus) -> (String, Presence) {
    match status {
        AccountStatus::None => ("Not signed in".into(), Presence::SignedOut),
        AccountStatus::Checking(_) => ("Signing in...".into(), Presence::Checking),
        AccountStatus::SignedIn {
            may_play_online: true,
            ..
        } => ("Signed in".into(), Presence::SignedIn),
        AccountStatus::SignedIn { .. } => (
            "Signed in; multiplayer is turned off for this account".into(),
            Presence::Problem,
        ),
        AccountStatus::Failed { reason, .. } => {
            let mut c = reason.chars();
            let line = c.next().map_or_else(String::new, |f| {
                f.to_uppercase().chain(c).collect::<String>()
            });
            (line, Presence::Problem)
        }
    }
}

/// A sign-in page's address as people type it: no scheme, no `www.`.
fn short_url(url: &str) -> &str {
    let u = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    u.strip_prefix("www.").unwrap_or(u).trim_end_matches('/')
}

/// The sign-in screen for `stage`.
fn sign_in_spec(stage: &Stage) -> FormSpec {
    let lines = |l: &[&str]| l.iter().map(|&s| s.to_owned()).collect::<Vec<_>>();
    let (title, message, code, buttons) = match stage {
        Stage::Starting { device: false } | Stage::Browser { .. } => (
            "Sign in with Microsoft",
            lines(&[
                "Continue in the browser window that opened.",
                "Ruthenium never sees your password.",
            ]),
            None,
            vec![
                button("Open Again", Action::OpenPage),
                button("Use a Code", Action::UseCode),
                button("Cancel", Action::Cancel),
            ],
        ),
        Stage::Starting { device: true } => (
            "Sign in with a code",
            lines(&["Getting a code from Microsoft..."]),
            None,
            vec![button("Cancel", Action::Cancel)],
        ),
        Stage::Device(c) => (
            "Sign in with a code",
            vec![
                format!("On any device, go to {}", short_url(&c.verification_uri)),
                "and enter this code:".into(),
            ],
            Some(c.user_code.clone()),
            vec![
                button("Open Page", Action::OpenPage),
                button("Copy Code", Action::CopyCode),
                button("Cancel", Action::Cancel),
            ],
        ),
        Stage::Failed { error, .. } => (
            "Couldn't sign in",
            failure_lines(error),
            None,
            vec![
                button("Try Again", Action::Confirm),
                button("Back", Action::Cancel),
            ],
        ),
    };
    FormSpec {
        title: title.into(),
        message,
        centre: Default::default(),
        code,
        fields: Vec::new(),
        buttons,
    }
}

/// Which form is showing, and what it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FormKind {
    Add,
    Edit(usize),
    Direct,
    Delete(usize),
    /// Signing in a new account (the form follows the sign-in's stage).
    SignIn,
    /// Confirming that account `i` (in the Accounts list) signs out.
    SignOut(usize),
    /// Joining a server: where the connection is, and Cancel.
    Connecting,
    /// The server's code of conduct, to accept or decline.
    CodeOfConduct,
    /// The server's resource packs, to accept or decline (`PackConfirmScreen`).
    PackPrompt,
    /// Configured, the level loading, and Disconnect.
    Playing,
    /// Why the session ended.
    Disconnected,
    /// The death screen: Respawn (Spectate World in hardcore) and Title Screen, working
    /// 20 ticks after it opened.
    Died,
    /// The death screen's Title Screen, confirmed (`DeathScreen.TitleConfirmScreen`).
    QuitConfirm,
    /// Why the chat is restricted (`RestrictionsScreen`), over the chat screen.
    Restrictions,
    /// A module's words (its setting `setting`), from Ruthenium Options, which comes
    /// back when it closes (into the world when its key opened it there).
    ModuleText {
        module: usize,
        setting: usize,
        over_world: bool,
    },
    /// A HUD profile's name or servers (the profile by its place on Ruthenium Options'
    /// Profiles tab), which comes back as `ModuleText`'s does.
    ProfileText {
        profile: usize,
        field: ProfileField,
        over_world: bool,
    },
}

/// What of a HUD profile a form sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileField {
    Name,
    Servers,
}

impl FormKind {
    /// The screen the form goes back to.
    fn parent(self) -> Screen {
        match self {
            FormKind::SignIn | FormKind::SignOut(_) => Screen::Accounts,
            _ => Screen::Servers,
        }
    }
}

/// How long a respawn in the same level may take before the level loading form says so.
const RESPAWN_FORM_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

/// The death screen's state, and its quit confirmation's.
#[derive(Debug, Clone)]
struct DeathForm {
    title: &'static str,
    /// The cause, if there is one, then the score.
    lines: Vec<String>,
    hardcore: bool,
    /// The buttons work (20 ticks after the screen opened).
    ready: bool,
    /// Respawn was pressed (`button.active = false`).
    respawn_pressed: bool,
    /// The quit confirmation's buttons work (20 ticks after it opened).
    quit_ready: bool,
}

/// A section of the Options window's symbol, by its name in [`GAME`].
fn section_symbol(name: &str) -> Symbol {
    match name {
        "Video" => Symbol::Display,
        "Sound" => Symbol::Sound,
        "Controls" => Symbol::Keys,
        "Chat" => Symbol::Chat,
        "Accessibility" => Symbol::Person,
        "Skin" => Symbol::Skin,
        "Language" => Symbol::Language,
        "Resources" => Symbol::Packs,
        _ => Symbol::Globe,
    }
}

/// Form button indices.
const CONFIRM: usize = 0;
const CYCLE: usize = 0;

enum Screen {
    Title,
    /// The first-run setup: the game files are prepared before anything else ([`setup`]).
    Setup,
    Servers,
    Accounts,
    Settings,
    Form(FormKind, Box<FormScreen>, PackStatus),
    /// In the world, no screen open: the mouse turns the camera.
    Game,
    /// The Game Menu over the world.
    Paused,
    /// The chat screen over the world.
    Chat(Box<ChatScreen>),
    /// A container screen over the world (the session runs it).
    Container,
    /// F3 + F4's game mode switcher over the world.
    GameModeSwitcher(Box<ruthenium_sim::game_mode_switcher::GameModeSwitcher>),
    /// A server's dialog over the world, or a screen it opened ([`dialog`]).
    Dialog,
    /// A handheld book screen (`BookViewScreen`, `BookEditScreen`, `BookSignScreen`; [`book`]).
    Book,
    /// A command block minecart's screen (`MinecartCommandBlockEditScreen`; [`command`]).
    Command,
    /// The advancements screen (`AdvancementsScreen`; [`advancements`]).
    Advancements,
    /// The HUD editor over the world ([`mods`]).
    HudEditor,
    /// Ruthenium Options over the Game Menu's veil ([`mods`]).
    Hub,
    /// The Language screen, from MC Options ([`language`]).
    Language,
    /// F3 + F6's debug options over the world ([`debug_screen`]).
    DebugOptions,
    /// Respawn was pressed and the server answered: the level loads again under the
    /// death screen's veil as it goes, with nothing to click, until the player is in
    /// the world (vanilla's level loading screen, a split second).
    Respawning,
}

/// Where the Settings screen was opened from (it shows the same settings from both).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsOf {
    /// The title screen.
    Title,
    /// MC Options on the Game Menu.
    Game,
}

/// Development: what of the Game Menu to show for a screenshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShownMenu {
    /// The menu, so far come (0 to 1).
    Coming(f32),
    /// Ruthenium Options, on this tab or module.
    RutheniumOptions(HubView),
    /// MC Options, on this page.
    GameOptions(usize),
}

impl ShownMenu {
    pub fn parse(s: &str) -> Option<ShownMenu> {
        match s {
            "ruthenium" => Some(ShownMenu::RutheniumOptions(HubView::Modules)),
            _ if s.starts_with("ruthenium:") => {
                HubView::parse(&s["ruthenium:".len()..]).map(ShownMenu::RutheniumOptions)
            }
            "mc" => Some(ShownMenu::GameOptions(0)),
            _ if s.starts_with("mc:") => {
                let page: usize = s["mc:".len()..].parse().ok()?;
                (page < GAME.len()).then_some(ShownMenu::GameOptions(page))
            }
            _ => {
                let share: f32 = s.parse().ok()?;
                (0.0..=1.0)
                    .contains(&share)
                    .then_some(ShownMenu::Coming(share))
            }
        }
    }
}

/// Last-synced main-loop options sent to [`Session::sync_frame_options`], avoiding 13
/// per-frame mutex locks and `Arc<HashMap>` clones when nothing changed.
#[derive(PartialEq)]
struct SessionSyncKey {
    session_number: u64,
    session_ptr: usize,
    screen_open: bool,
    portal_screen: ruthenium_sim::session::PortalScreen,
    bed_screen_keys: Option<ruthenium_sim::player::Keys>,
    fov_effects: u32,
    particles: (ruthenium_protocol::packets::ParticleStatus, bool),
    weather: (u32, bool),
    operator_items_tab: bool,
    sprint_window: u32,
    auto_jump: bool,
    only_show_secure_chat: bool,
    chat_visibility: ruthenium_protocol::packets::ChatVisibility,
    chat_delay_bits: u64,
    advanced_tooltips: bool,
    tooltip_details: bool,
    lang_ptr: usize,
}

/// See the module docs.
pub struct Menu {
    fonts: Fonts,
    atlas: Atlas,
    /// Glyphs of text drawn since the atlas was made, on their way in.
    atlas_work: AtlasWork,
    scale: Option<UiScale>,
    title: Option<TitleScreen>,
    /// The title screen's buttons: pointer, focus and motion (kept across layouts).
    title_states: ButtonStates,
    /// The first-run setup while it runs, and its screen once laid out.
    setup: Option<setup::Setup>,
    setup_screen: Option<SetupScreen>,
    /// The setup installed Ruthenium: a toast says so, and whether the started file went.
    installed_toast: Option<bool>,
    /// The processor draws the game: a toast says so, with why no graphics card does.
    software_gpu_toast: Option<(&'static str, String)>,
    /// The setup has just finished: the client starts what needs the game files.
    game_files_ready: bool,
    /// The title's buttons coming in around the logo after the setup.
    title_reveal: Option<Ease>,
    /// The new version that is ready to install, and the title's button for it coming in.
    update: Option<(String, Ease)>,
    screen: Screen,
    /// The server list, while it or one of its forms shows.
    servers: Option<Servers>,
    /// The row of the list that was selected when a world took its place.
    servers_selected: Option<usize>,
    servers_path: Option<PathBuf>,
    /// The settings, and the file they're kept in.
    settings: SettingsFile,
    /// Quality tier detected for the active GPU (used when `QualityPreset::Auto` is picked).
    detected_quality_tier: Option<QualityTier>,
    /// When a setting last changed, while that change isn't saved.
    settings_changed: Option<Instant>,
    /// Buttons pressed since the client last asked (each one clicks).
    clicks: u32,
    page_turns: u32,
    /// The Settings screen, while it shows.
    settings_screen: Option<OptionsWindow>,
    settings_of: SettingsOf,
    /// The chat screen under the restrictions (or Chat Settings opened from them), to
    /// come back as it was.
    chat_return: Option<Box<ChatScreen>>,
    /// The Game Menu, while it or its options show and until it has gone; how it comes
    /// and goes.
    pause: Option<PauseScreen>,
    transition: MenuTransition,
    /// Development: shown as soon as the world is.
    shown_menu: Option<ShownMenu>,
    accounts: Accounts,
    /// The Accounts screen, while it or one of its forms shows.
    accounts_screen: Option<AccountsScreen>,
    /// The accounts' revision the screens show.
    accounts_seen: Option<u64>,
    /// The sign-in stage the sign-in form shows.
    stage_shown: Option<Stage>,
    /// Development: a sign-in stage to show without signing in (screenshots).
    preview_stage: Option<Stage>,
    /// The players' faces, by skin address (`None`: Steve).
    faces: Vec<(Option<String>, FaceTexture)>,
    /// The accounts' revision last reconciled into `faces`.
    faces_revision: Option<u64>,
    /// True while any entry in `faces` is `FaceTexture::Pending`.
    faces_pending: bool,
    /// Shaped-line cache for the F3 / joining debug HUD overlay.
    debug_lines: ruthenium_ui::text::LineCache,
    shapes: ShapeList,
    text: TextList,
    /// Mouse position in window coordinates.
    mouse: Option<(f32, f32)>,
    started: Instant,
    last_frame: Option<Instant>,
    /// How far the menus have faded in: nothing shows until the text and logo can, so
    /// they never pop in after the pills.
    appear: Ease,
    /// Starts sessions with servers (none: joining isn't possible, as in tests).
    joiner: Option<Joiner>,
    /// The Now Playing toast.
    now_playing: now_playing::NowPlaying,
    /// Whether sessions make particles at all (a development switch).
    particles_on: bool,
    /// The session with a server, while there is one.
    session: Option<Session>,
    /// The server the session is with, as the list names it, and its address.
    server_name: String,
    server_address: String,
    /// The address the session is with: the entry's, or where the last transfer went.
    connected_to: String,
    /// The code of conduct showing: its hash, and whether to stop asking about it.
    conduct: Option<(i32, bool)>,
    /// The player left the session (Cancel, Disconnect): its end needs no screen.
    leaving: bool,
    /// The session followed a transfer (its failed login says so).
    transferred: bool,
    /// The death screen while the player is dead: its texts and buttons as shown.
    death: Option<DeathForm>,
    /// The server respawned the player, alive, in the level it was in: since when the
    /// world shows without a form over it ([`Menu::respawned`]).
    respawned_at: Option<Instant>,
    /// The debug screen, and the one that chooses its entries while it is open.
    debug_screen: debug_screen::DebugScreenState,
    debug_options: Option<Box<ruthenium_ui::modern::DebugOptionsScreen>>,
    /// The items F3 + F4's switcher shows (made once the game's data is there).
    game_mode_switcher_icons: Option<[ruthenium_sim::item::Stack; 4]>,
    /// The session's bed screen is up (from [`SessionEvent::InBed`] until the player is
    /// out of bed, dead, respawned or gone): the bed screen shows whenever no other does.
    bed: bool,
    /// The bed screen's Leave Bed, once it has shown.
    bed_button: Option<BedScreen>,
    /// Input in the world.
    game: InGame,
    /// A container screen's input.
    container: container::ContainerInput,
    /// The session the terrain's meshes are of ended or was replaced: the renderer
    /// forgets them in the next frame.
    forget_world: bool,
    /// Meshing threads to start with the world's assets.
    mesh_workers: usize,
    /// Whether the crosshair is drawn over the world, and the HUD at all.
    crosshair: bool,
    hud: bool,
    /// Development: whether an item's tooltip says more than its name.
    tooltip_details: bool,
    /// The view F5 last chose, which a new session starts with (vanilla keeps it in its
    /// options for the whole run, unsaved).
    perspective: ruthenium_sim::perspective::CameraType,
    /// The route played once the session is in the world (`--route`).
    route: Option<RoutePlayer>,
    /// Whether a screen was opened for the route ([`Self::dev_chat`]) and does not end it.
    dev_screen: bool,
    /// The key bindings' rows and what the keyboard holds.
    keys: keys::KeysState,
    /// The messages sent, for the chat screen's Up and Down.
    chat_history: ChatHistory,
    /// The chat's draft, and a chat screen put away while a level loads.
    chat_drafts: Drafts,
    /// Development (`--chat-hover off`): the chat's text is not looked through for the
    /// pointer (no hover tooltips, no clicks on it).
    chat_hover_off: bool,
    /// Development (`--dialog-blur off`): the world is not blurred under a dialog's
    /// screens, whatever Menu Background Blur says.
    dialog_blur_off: bool,
    /// Development (`--item-components off`): a hover event's or a dialog's item is its
    /// item's own stack, the components it names not read.
    item_components_off: bool,
    /// The fallback fonts' revision the text was shaped with: text is shaped again when a
    /// font arrives (Unifont, read meanwhile).
    fonts_revision: u32,
    /// The server's resource packs: the prompt, the toast, the reloads.
    packs: packs::PackState,
    /// The Language screen, while it shows.
    language_screen: Option<Box<ruthenium_ui::modern::LanguageScreen>>,
    /// The game's language the menus last took in (`Joiner::language_generation`).
    language_seen: u64,
    /// The server's dialogs showing, and their input.
    dialogs: dialog::Dialogs,
    books: book::Books,
    commands: command::Commands,
    /// The advancements screen, the client's selected tab, and the toasts.
    advancements: advancements::Advancements,
    /// The HUD modules: their profile, what they read, and the HUD editor.
    mods: mods::Mods,
    /// Last options pushed to `self.session` via `sync_frame_options`.
    session_sync: Option<SessionSyncKey>,
    /// What the debug keys keep between frames.
    debug: debug_keys::DebugKeys,
    /// Lock-free cached scene frame keyed by `(session_ptr, Scene::frame_sequence())`,
    /// avoiding locking `Scene`'s mutex on frames where no new frame was published.
    frame_cache: Option<(usize, u64, std::sync::Arc<ruthenium_sim::scene::Frame>)>,
    /// Lock-free cached player view keyed by `(session_ptr, Session::view_sequence())`.
    view_cache: Option<(
        usize,
        u64,
        std::sync::Arc<ruthenium_sim::session::PlayerView>,
    )>,
    /// Cached `HudOptions` keyed by `(profile_rev, settings_rev, crosshair, debug_crosshair, server_ptr)`.
    hud_options_cache: Option<(HudOptionsKey, ruthenium_ui::hud::HudOptions)>,
    /// Whether non-empty overlays were last sent to renderer (avoids redundant clears).
    chat_input_shown: bool,
    game_mode_switcher_shown: bool,
    container_screen_shown: bool,
    dialog_layers_active: bool,
    /// Last `reduce_motion` value applied while in `Screen::Game`.
    applied_reduce_motion: Option<bool>,
}

impl std::fmt::Debug for Menu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Menu").finish_non_exhaustive()
    }
}

const GLYPH_ATLAS_CACHE: &str = "menu-glyph-atlas-v1.bin";

fn glyph_atlas(cache_dir: Option<&std::path::Path>) -> GlyphAtlas {
    let fingerprint = GlyphAtlas::bundled_fingerprint(&WEIGHTS, &[ASCII, LIGATURES]);
    let cache_path = cache_dir.map(|d| d.join(GLYPH_ATLAS_CACHE));
    if let Some(path) = &cache_path
        && let Ok(bytes) = std::fs::read(path)
        && let Some(atlas) = GlyphAtlas::from_cache_bytes(&bytes, fingerprint, MAX_ATLAS_SIZE)
    {
        return atlas;
    }
    let fonts = Fonts::new(&WEIGHTS);
    let mut atlas = GlyphAtlas::growing(ATLAS_SIZE, MAX_ATLAS_SIZE);
    // Every weight's glyphs in one batch, so they are generated in parallel.
    let glyphs: Vec<(FaceId, u16)> = WEIGHTS
        .iter()
        .flat_map(|&w| {
            let style = TextStyle {
                size: 1.0,
                weight: w,
                tracking: 0.0,
            };
            let fonts = &fonts;
            [ASCII, LIGATURES]
                .into_iter()
                .flat_map(move |t| fonts.shape(t, style).glyphs)
                .map(|g| g.key())
        })
        .collect();
    if !atlas.add_many(&fonts, &glyphs) {
        eprintln!("[ruthenium] the glyph atlas is full; some menu text is missing");
    } else if let Some(path) = &cache_path
        && let Some(bytes) = atlas.to_cache_bytes(fingerprint)
    {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
        if std::fs::write(&tmp, &bytes).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
    atlas
}

/// Finds the system's fonts and reads which characters each has, off the main thread and
/// beside the atlas, for the first text that needs them.
fn warm_fallback() {
    let warmed = ruthenium_ui::text::fallback::warm();
    if warmed.families > 0 {
        eprintln!(
            "[ruthenium] menu fallback fonts: {} families' characters ({} KiB) read in {:.0} ms",
            warmed.families,
            warmed.cmap_bytes / 1024,
            warmed.ms
        );
    }
}

/// Registers (or immediately spawns when `Mode::Unifont`) the background loader for the
/// game's GNU Unifont fallback. Under `Mode::On`, loading is deferred until a menu
/// character misses both Nunito and all system fallback fonts (-5 MiB RSS, -250 ms startup).
pub fn load_unifont(game: Option<PathBuf>) {
    use ruthenium_ui::text::fallback;
    let mode = fallback::mode();
    let Some(game) = game.filter(|_| mode != fallback::Mode::Off) else {
        return;
    };
    let spawn_loader = move || {
        let game = game.clone();
        let spawned = std::thread::Builder::new()
            .name("menu-unifont".into())
            .spawn(move || {
                let started = Instant::now();
                let Ok(resources) = crate::game_files::vanilla(&game) else {
                    return;
                };
                let id = ruthenium_assets::Id::minecraft("include/unifont").expect("a valid id");
                let font = ruthenium_assets::Font::load(&resources, &id);
                resources.release_pages();
                ruthenium_assets::map::trim_heap();
                for w in &font.warnings {
                    eprintln!("[ruthenium] menu fallback: {w}");
                }
                if !font.has('A') {
                    eprintln!("[ruthenium] menu fallback: no Unifont in the game files");
                    return;
                }
                eprintln!(
                    "[ruthenium] menu fallback: Unifont ({:.1} MiB) read in {:.0} ms",
                    font.unihex_bytes() as f64 / (1024.0 * 1024.0),
                    started.elapsed().as_secs_f64() * 1e3
                );
                fallback::set_unifont(font);
            });
        if let Err(e) = spawned {
            eprintln!("[ruthenium] no thread for Unifont: {e}");
        }
    };
    if mode == fallback::Mode::Unifont {
        spawn_loader();
    } else {
        fallback::set_unifont_loader(spawn_loader);
    }
}

/// The glyph atlas and the logo, side by side.
fn prepare(cache_dir: Option<PathBuf>) -> Prepared {
    let started = Instant::now();
    // (Not waited for: the menus' text does not need it to show.)
    if let Err(e) = std::thread::Builder::new()
        .name("menu-fallback".into())
        .spawn(warm_fallback)
    {
        eprintln!("[ruthenium] no thread for the fallback fonts: {e}");
    }
    let (atlas, logo, symbols) = std::thread::scope(|s| {
        let logo = s.spawn(|| (Logo::new(LOGO_SIZE, ICON_SIZE), SymbolSheet::new()));
        let atlas = glyph_atlas(cache_dir.as_deref());
        let (logo, symbols) = logo.join().expect("the logo thread");
        (atlas, logo, symbols)
    });
    let icon = logo.icon.clone();
    Prepared {
        atlas,
        logo,
        symbols,
        icon,
        ms: started.elapsed().as_secs_f64() * 1e3,
    }
}

fn pack_label(p: PackStatus) -> String {
    use ruthenium_ui::lang::{tr, tr_with};
    let v = match p {
        PackStatus::Enabled => tr("manageServer.resourcePack.enabled", "Enabled"),
        PackStatus::Disabled => tr("manageServer.resourcePack.disabled", "Disabled"),
        PackStatus::Prompt => tr("manageServer.resourcePack.prompt", "Prompt"),
    };
    let name = tr("manageServer.resourcePack", "Server Resource Packs");
    tr_with("options.generic_value", "%s: %s", &[&name, &v])
}

/// The code of conduct's choice button (vanilla's "Do not notify again for this Code of
/// Conduct" box).
fn conduct_label(remember: bool) -> String {
    format!("Don't Ask Again: {}", if remember { "On" } else { "Off" })
}

fn button(label: &str, action: Action) -> FormButton {
    FormButton {
        label: label.to_owned(),
        action,
    }
}

/// Runs `f` with what command suggestions read (none before the server has sent its
/// commands), then sends the questions they asked.
fn with_suggest_ctx<R>(
    session: Option<&Session>,
    auto: bool,
    f: impl FnOnce(Option<&mut ruthenium_sim::command::suggest::Ctx<'_>>) -> R,
) -> R {
    let Some((s, (data, target))) = session.and_then(|s| Some((s, s.suggest_data()?))) else {
        return f(None);
    };
    let mut source = data.source.clone();
    source.target = target;
    let mut asks = s.suggest_asks();
    let mut ctx = ruthenium_sim::command::suggest::Ctx {
        tree: &data.tree,
        source: &source,
        asks: &mut asks,
        auto,
    };
    let r = f(Some(&mut ctx));
    drop(asks);
    s.suggest_send();
    r
}

impl Menu {
    /// Starts building the glyph atlas on another thread. The server list lives in
    /// `servers_path` (none: not saved).
    #[cfg(test)]
    pub fn new(servers_path: Option<PathBuf>, accounts: Accounts, settings: SettingsFile) -> Menu {
        Menu::new_with_cache(servers_path, accounts, settings, None)
    }

    /// The processor draws the game, not a graphics card: a notice says so, and why the
    /// cards there are (`skipped`) were passed over.
    pub fn notice_software_gpu(&mut self, skipped: &[ruthenium_gpu::Rejected]) {
        self.software_gpu_toast = Some(crate::cannot_draw::drawn_by_processor(skipped));
    }

    /// As [`Self::new`], caching the startup MSDF glyph atlas in `cache_dir` when set.
    pub fn new_with_cache(
        servers_path: Option<PathBuf>,
        accounts: Accounts,
        settings: SettingsFile,
        cache_dir: Option<PathBuf>,
    ) -> Menu {
        let handle = std::thread::Builder::new()
            .name("menu-assets".into())
            .spawn(move || prepare(cache_dir))
            .expect("spawning a thread");
        let keys = keys::KeysState::new(&settings.settings.keys);
        let mut game = InGame::default();
        game.set_binds(&settings.settings.keys);
        game.set_toggles(
            settings.settings.toggle_sneak,
            settings.settings.toggle_sprint,
        );
        game.options_set_toggles(
            settings.settings.toggle_attack,
            settings.settings.toggle_use,
        );
        let mut menu = Menu {
            fonts: Fonts::new(&WEIGHTS),
            atlas: Atlas::Building(handle),
            atlas_work: AtlasWork::Idle,
            scale: None,
            title: None,
            title_states: ButtonStates::new(0),
            setup: None,
            setup_screen: None,
            installed_toast: None,
            software_gpu_toast: None,
            game_files_ready: false,
            title_reveal: None,
            update: None,
            screen: Screen::Title,
            servers: None,
            servers_selected: None,
            servers_path,
            settings,
            detected_quality_tier: None,
            settings_changed: None,
            clicks: 0,
            page_turns: 0,
            settings_screen: None,
            settings_of: SettingsOf::Title,
            chat_return: None,
            pause: None,
            transition: MenuTransition::default(),
            shown_menu: None,
            accounts,
            accounts_screen: None,
            accounts_seen: None,
            stage_shown: None,
            preview_stage: None,
            faces: Vec::new(),
            faces_revision: None,
            faces_pending: false,
            debug_lines: ruthenium_ui::text::LineCache::new(),
            shapes: ShapeList::new(),
            text: TextList::new(),
            mouse: None,
            started: Instant::now(),
            last_frame: None,
            appear: Ease::default(),
            joiner: None,
            now_playing: now_playing::NowPlaying::default(),
            particles_on: true,
            session: None,
            server_name: String::new(),
            connected_to: String::new(),
            server_address: String::new(),
            conduct: None,
            leaving: false,
            transferred: false,
            death: None,
            respawned_at: None,
            debug_screen: Default::default(),
            debug_options: None,
            game_mode_switcher_icons: None,
            bed: false,
            bed_button: None,
            game,
            container: container::ContainerInput::default(),
            forget_world: false,
            mesh_workers: default_mesh_workers(),
            crosshair: true,
            hud: true,
            tooltip_details: true,
            perspective: ruthenium_sim::perspective::CameraType::FirstPerson,
            route: None,
            dev_screen: false,
            keys,
            chat_history: ChatHistory::default(),
            chat_drafts: Drafts::default(),
            chat_hover_off: false,
            dialog_blur_off: false,
            item_components_off: false,
            fonts_revision: ruthenium_ui::text::fallback::revision(),
            packs: packs::PackState::default(),
            language_screen: None,
            language_seen: 0,
            dialogs: dialog::Dialogs::default(),
            books: book::Books::default(),
            commands: command::Commands::default(),
            advancements: advancements::Advancements::default(),
            mods: mods::Mods::new(),
            session_sync: None,
            debug: debug_keys::DebugKeys::default(),
            frame_cache: None,
            view_cache: None,
            hud_options_cache: None,
            chat_input_shown: false,
            game_mode_switcher_shown: false,
            container_screen_shown: false,
            dialog_layers_active: false,
            applied_reduce_motion: None,
        };
        menu.mods_keys_changed();
        menu
    }

    /// Keeps the commands sent in `path` (`command_history.txt`), and has those it keeps.
    pub fn set_command_history(&mut self, path: Option<PathBuf>) {
        self.chat_history = ChatHistory::load(path);
    }

    /// Opens the chat screen (`openChatScreen`), with the draft if `method` brings it
    /// back: keys let go, the mouse freed.
    fn open_chat(&mut self, method: ChatMethod) {
        self.game.release(self.session.as_ref());
        let chat = self.chat_drafts.open(method, &self.chat_history);
        self.screen = Screen::Chat(Box::new(chat));
    }

    /// The chat screen, if it is open, is closing for `reason` (`removed`): the draft
    /// is kept or dropped.
    fn chat_removed(&mut self, reason: ExitReason) {
        if let Screen::Chat(chat) = &mut self.screen {
            let save = self.settings.settings.save_chat_drafts;
            self.chat_drafts.removed(chat, reason, save);
        }
    }

    /// The session's bed screen opened (`Gui.tick`: no screen, the player asleep): the bed
    /// screen over the world. Over another screen (one opened in a frame the game thread
    /// had not taken yet) it waits until that one closes to the world, as vanilla's next
    /// tick would open it then.
    fn in_bed(&mut self) {
        self.bed = true;
        if matches!(self.screen, Screen::Game) {
            self.game.release(self.session.as_ref());
            let chat = self.chat_drafts.open_in_bed(&self.chat_history);
            self.screen = Screen::Chat(Box::new(chat));
            self.bed_button = None;
        }
    }

    /// The player is out of bed (`Gui.tick`, `InBedChatScreen.onPlayerWokeUp`): text
    /// typed in the bed screen goes on in a plain chat screen (the draft goes); else it
    /// closes, the draft kept as it was (and a chat screen put away comes back).
    fn woke_up(&mut self) {
        self.bed = false;
        let Screen::Chat(chat) = &self.screen else {
            return;
        };
        if !chat.in_bed() {
            return;
        }
        match chat.woke_up() {
            Some(text) => {
                self.chat_removed(ExitReason::Done);
                let chat = ChatScreen::new(&text, &self.chat_history);
                self.screen = Screen::Chat(Box::new(chat));
            }
            None => {
                self.chat_removed(ExitReason::Interrupted);
                self.enter_game();
            }
        }
    }

    /// The level loading screen, until the player is in the world
    /// (`startWaitingForNewLevel`); an open chat screen is put away meanwhile.
    fn level_loading(&mut self) {
        eprintln!("[menu] the level loading form");
        self.preserve_chat();
        let title = self.server_name.clone();
        // (Where the connecting screen had its stage.)
        self.session_form_at(
            FormKind::Playing,
            &title,
            &[&ruthenium_ui::lang::tr(
                "multiplayer.downloadingTerrain",
                "Loading terrain...",
            )],
            vec![button("Disconnect", Action::Cancel)],
            Centre::Message,
        );
    }

    /// The player is in the world: the level loading screen goes
    /// (`LevelLoadingScreen.tick`, which closes only itself). A screen that came over it
    /// meanwhile stays: the server's packs, a dialog, a container, the death screen.
    fn level_loaded(&mut self) {
        match &self.screen {
            Screen::Form(FormKind::Connecting | FormKind::Playing, ..)
            | Screen::Respawning
            | Screen::Game => self.enter_game(),
            Screen::Form(FormKind::PackPrompt, ..) => self.pack_prompt_over_world(),
            // (One that came while the player was joining goes back to the world now.)
            Screen::Dialog => self.dialog_over_world(),
            _ => {}
        }
    }

    /// Whether the level loading screen is up: the world is not drawn under it, as
    /// vanilla's is not (the sky of a level with no terrain yet, and the HUD over it).
    fn level_loading_shows(&self) -> bool {
        matches!(self.screen, Screen::Form(FormKind::Playing, ..))
    }

    /// A level starts loading (`startWaitingForNewLevel`): an open chat screen is put
    /// away, to come back once the player is in the world again.
    fn preserve_chat(&mut self) {
        self.chat_removed(ExitReason::Interrupted);
        if let Screen::Chat(_) = self.screen
            && let Screen::Chat(chat) = std::mem::replace(&mut self.screen, Screen::Game)
        {
            self.chat_drafts.preserve(chat);
        }
    }

    /// Runs `f` on the chat screen with what its command suggestions read (none before
    /// the server has sent its commands), then sends the questions they asked.
    fn chat_suggest<R>(
        &mut self,
        f: impl FnOnce(
            &mut ChatScreen,
            Option<&mut ruthenium_sim::command::suggest::Ctx<'_>>,
            &ChatHistory,
        ) -> R,
    ) -> Option<R> {
        let Screen::Chat(chat) = &mut self.screen else {
            return None;
        };
        let abilities = ChatAbilities::of(self.settings.settings.chat_visibility);
        chat.suggest_set_restrictions(abilities.can_send_messages(), abilities.can_send_commands());
        let auto = self.settings.settings.auto_suggestions;
        Some(with_suggest_ctx(self.session.as_ref(), auto, |ctx| {
            f(chat, ctx, &self.chat_history)
        }))
    }

    /// The server's answers matched with the question waiting (whatever screen is open).
    fn suggest_answers(&self) -> Vec<ruthenium_sim::session::SuggestAnswer> {
        let Some(session) = &self.session else {
            return Vec::new();
        };
        let mut answers = Vec::new();
        for a in session.suggest_answers() {
            if session.suggest_asks().complete(a.id) {
                answers.push(a);
            } else if std::env::var_os("RUTHENIUM_SUGGEST_LOG").is_some() {
                eprintln!("[suggest] answer {} is stale", a.id);
            }
        }
        answers
    }

    /// The frame's part of the command suggestions: the server's answers matched with
    /// the question waiting (whatever screen is open), the chat screen's list where the
    /// HUD drew it and the pointer over it.
    fn chat_suggest_frame(&mut self) {
        let answers = self.suggest_answers();
        let pointer = self
            .gui_pointer()
            .map(|p| (p.x.floor() as i32, p.y.floor() as i32));
        let Screen::Chat(chat) = &self.screen else {
            return;
        };
        let list = chat.list_rect;
        if std::env::var_os("RUTHENIUM_SUGGEST_LOG").is_some() && list.is_some() {
            eprintln!(
                "[suggest] list at {list:?}, pointer {pointer:?} ({:?})",
                self.mouse
            );
        }
        // (Only then: what they read comes with a copy of every name listed.)
        if !chat.suggest_is_ready() || !answers.is_empty() {
            self.chat_suggest(|chat, ctx, _| {
                let Some(ctx) = ctx else { return };
                chat.suggest_init(ctx);
                for a in answers {
                    let (start, length) = (a.start.max(0) as usize, a.length.max(0) as usize);
                    chat.suggest_answered(start, length, a.entries, ctx);
                }
            });
        }
        if let Screen::Chat(chat) = &mut self.screen {
            chat.suggest_frame(pointer);
        }
    }

    /// Development (`--chat`, `--route-screen`): the chat opened and `text` typed into it, as
    /// typing does.
    pub fn dev_chat(&mut self, text: &str) {
        self.dev_screen = true;
        self.open_chat(ChatMethod::Message);
        self.chat_suggest(|chat, ctx, _| chat.type_text(text, ctx));
    }

    /// Development (`--route-screen inventory`): the inventory's key, pressed in the world.
    pub fn dev_inventory(&mut self) {
        self.dev_screen = true;
        if let Some(s) = &self.session {
            s.inventory_key();
        }
    }

    /// A key on the chat screen (down or repeated).
    fn chat_key(&mut self, scancode: u32, shift: bool, shortcut: bool, clipboard: &dyn Clipboard) {
        let Some((outcome, bed)) = self.chat_suggest(|chat, ctx, history| {
            let bed = chat.in_bed();
            (
                chat.key(scancode, shift, shortcut, history, clipboard, ctx),
                bed,
            )
        }) else {
            return;
        };
        match outcome {
            ChatOutcome::Stay => {}
            // The bed screen's Escape (`onClose`) asks to leave the bed; it stays.
            ChatOutcome::Close if bed => {
                if let Some(s) = &self.session {
                    s.leave_bed();
                }
            }
            ChatOutcome::Close => {
                self.chat_removed(ExitReason::Intentional);
                self.enter_game();
            }
            ChatOutcome::Send(text) => {
                if !bed {
                    self.chat_removed(ExitReason::Done);
                }
                // `handleChatInput`: kept as sent, unless nothing is left of it.
                let message = ruthenium_sim::chat::normalize(&text);
                if !message.is_empty() {
                    self.chat_history.add(&message);
                    if let Some(s) = &self.session {
                        s.send_chat(&message);
                    }
                }
                if bed {
                    self.chat_suggest(|chat, ctx, _| chat.sent_in_bed(ctx));
                } else {
                    self.enter_game();
                }
            }
        }
    }

    /// Has `route` played by the session that is joined next: from then on input in
    /// the world is the route's, the mouse is not grabbed and nothing pauses the game.
    pub fn set_route(&mut self, route: RoutePlayer) {
        self.game.set_scripted();
        self.route = Some(route);
    }

    pub fn route(&self) -> Option<&RoutePlayer> {
        self.route.as_ref()
    }

    /// Threads that mesh the world's sections.
    pub fn mesh_workers(&self) -> usize {
        self.mesh_workers
    }

    /// How the handoff to the game thread and the queue of changed sections have fared,
    /// while there is a session.
    pub fn session_stats(
        &self,
    ) -> Option<(
        ruthenium_sim::handoff::HandoffStats,
        ruthenium_sim::scene::QueueStats,
    )> {
        let s = self.session.as_ref()?;
        Some((s.handoff_stats(), s.scene().queue_stats()))
    }

    /// Total simulation ticks executed in the active session (0 outside a session), lock-free.
    pub fn sim_ticks(&self) -> u64 {
        self.session.as_ref().map_or(0, Session::ticks)
    }

    /// Sets how many threads mesh the world's sections.
    pub fn set_mesh_workers(&mut self, workers: usize) {
        self.mesh_workers = workers.max(1);
    }

    /// Whether the crosshair is drawn over the world (it is unless said otherwise).
    pub fn set_crosshair(&mut self, on: bool) {
        self.crosshair = on;
    }

    /// Whether the HUD is drawn over the world (it is unless said otherwise).
    pub fn set_hud(&mut self, on: bool) {
        self.hud = on;
    }

    /// Development: whether an item's tooltip says more than its name.
    pub fn tooltip_set_details(&mut self, on: bool) {
        self.tooltip_details = on;
    }

    /// The debug key's F3 + H: flips Advanced Tooltips, and the chat says so.
    pub fn tooltip_toggle_advanced(&mut self) {
        let on = !self.settings.settings.advanced_tooltips;
        self.settings.settings.advanced_tooltips = on;
        self.mark_settings_changed();
        if let Some(s) = &self.session {
            s.tooltip_announce(on);
        }
    }

    /// Development: shows the Game Menu as soon as the world is there.
    pub fn show_menu(&mut self, menu: ShownMenu) {
        self.shown_menu = Some(menu);
    }

    /// Whether the player list shows without its key held (it does not unless said
    /// otherwise).
    pub fn set_player_list(&mut self, on: bool) {
        self.game.set_player_list(on);
    }

    /// Development: whether the chat's text is looked through for the pointer.
    pub fn set_chat_hover(&mut self, on: bool) {
        self.chat_hover_off = !on;
    }

    /// Development: whether the world is blurred under a dialog's screens (by Menu
    /// Background Blur).
    pub fn set_dialog_blur(&mut self, on: bool) {
        self.dialog_blur_off = !on;
    }

    /// Development: whether a hover event's or a dialog's item reads its components.
    pub fn set_item_components(&mut self, on: bool) {
        self.item_components_off = !on;
    }

    fn hud_options_key(&self) -> HudOptionsKey {
        (
            self.mods.profile.revision(),
            self.settings.revision(),
            [
                self.crosshair,
                self.debug_crosshair(),
                self.hud,
                self.shift_held(),
            ],
            std::sync::Arc::as_ptr(&self.mods.server) as usize,
        )
    }

    fn compute_hud_options(&self) -> ruthenium_ui::hud::HudOptions {
        let game = &self.settings.settings.game;
        ruthenium_ui::hud::HudOptions {
            // Not with the debug screen's 3D crosshair (`Hud.extractCrosshair`).
            crosshair: self.crosshair && !self.debug_crosshair(),
            attack_indicator: game.attack_indicator,
            chat: self.settings.settings.chat,
            crosshair_style: self.crosshair_style(),
            saturation: self.saturation_style(),
            hit_marker: self.hit_marker_style(),
            container_preview: self.container_preview_style(),
        }
    }

    /// The HUD's options for this frame (crosshair, chat, and Ruthenium's HUD/tooltip
    /// modules).
    pub(super) fn hud_options(&self) -> ruthenium_ui::hud::HudOptions {
        let key = self.hud_options_key();
        if let Some((cached_key, opts)) = self.hud_options_cache
            && cached_key == key
        {
            return opts;
        }
        self.compute_hud_options()
    }

    /// Returns the latest `Arc<Frame>` for the active session, using a lock-free atomic
    /// sequence check to avoid locking `Scene` when no new frame has been published.
    fn cached_scene_frame(&mut self) -> Option<std::sync::Arc<ruthenium_sim::scene::Frame>> {
        let s = self.session.as_ref()?;
        let ptr = std::ptr::from_ref(s) as usize;
        let seq = s.scene().frame_sequence();
        if seq == 0 {
            self.frame_cache = None;
            return None;
        }
        if let Some((cached_ptr, cached_seq, frame)) = &self.frame_cache
            && *cached_ptr == ptr
            && *cached_seq == seq
        {
            return Some(std::sync::Arc::clone(frame));
        }
        let frame = s.scene().frame()?;
        let actual_seq = frame.sequence;
        self.frame_cache = Some((ptr, actual_seq, std::sync::Arc::clone(&frame)));
        Some(frame)
    }

    /// Returns the latest `Arc<PlayerView>` for the active session without locking
    /// `Session::view` when `Session::view_sequence()` is unchanged.
    fn cached_player_view(&mut self) -> Option<std::sync::Arc<ruthenium_sim::session::PlayerView>> {
        let s = self.session.as_ref()?;
        let ptr = std::ptr::from_ref(s) as usize;
        let seq = s.view_sequence();
        if seq == 0 {
            self.view_cache = None;
            return None;
        }
        if let Some((cached_ptr, cached_seq, view)) = &self.view_cache
            && *cached_ptr == ptr
            && *cached_seq == seq
        {
            return Some(std::sync::Arc::clone(view));
        }
        let view = s.view_arc()?;
        self.view_cache = Some((ptr, seq, std::sync::Arc::clone(&view)));
        Some(view)
    }

    /// How this frame's HUD is to be drawn: over the world, and under a screen that is
    /// open over it, unless it is switched off. Reuses the caller-captured `now` timestamp.
    pub fn hud_params_at(&self, now: Instant) -> Option<ruthenium_render::HudParams> {
        let game = &self.settings.settings.game;
        (self.hud && self.session.is_some()).then(|| ruthenium_render::HudParams {
            gui_scale: game.gui_scale,
            force_unicode: self.settings.settings.force_unicode_font,
            vignette: game.vignette,
            options: self.hud_options(),
            millis: now.saturating_duration_since(self.started).as_millis() as i64,
            now,
        })
    }

    /// Whether the session's world is not to be drawn, though it may still have one: with
    /// the assets of a server whose session is over, and from the moment the player leaves.
    /// The Game Menu and its veil go at once then, and the connection's thread can take
    /// some frames more to end the session: they would show the world bare.
    fn world_hidden(&self) -> bool {
        self.packs.stale || self.leaving
    }

    /// The world to draw this frame, if the session is in one.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn world_view(&self) -> Option<crate::ingame::WorldView> {
        if self.world_hidden() {
            return None;
        }
        let fov = self.fov_degrees();
        let mut view = crate::ingame::world_view(self.session.as_ref()?, Instant::now(), fov)?;
        // The Zoom module narrows what the camera sees, not the option it starts from.
        view.camera.fov /= self.zoom_divisor();
        // The Render Distance option, as the server is told it.
        view.view_distance = self.settings.settings.game.render_distance as i32;
        view.covered = self.level_loading_shows();
        Some(view)
    }

    /// Same as [`Self::world_view`], reusing the lock-free scene-frame cache and `now`.
    pub fn world_view_at(&mut self, now: Instant) -> Option<crate::ingame::WorldView> {
        if self.world_hidden() {
            return None;
        }
        let frame = self.cached_scene_frame()?;
        let s = self.session.as_ref()?;
        let fov = self.fov_degrees();
        let mut view = crate::ingame::world_view_with_frame(s, frame, now, fov);
        view.camera.fov /= self.zoom_divisor();
        view.view_distance = self.settings.settings.game.render_distance as i32;
        view.covered = self.level_loading_shows();
        Some(view)
    }

    /// The camera's section was seen drawn in a frame of the session that waited for it
    /// ([`Session::camera_section_shown`]).
    pub fn camera_section_shown(&self, wait: u64) {
        if let Some(s) = &self.session {
            s.camera_section_shown(wait);
        }
    }

    /// Hands the world's drawing assets to the renderer once they are built (they
    /// start building when the first session starts) and the skins it asks for, and has
    /// it forget the meshes of a session that is over.
    fn sync_world(&mut self, renderer: &mut Renderer) {
        if std::mem::take(&mut self.forget_world) {
            renderer.clear_world();
        }
        // The world's assets (vanilla's for the first world, then whatever a server's
        // packs make them) come with the reloads.
        self.sync_reloads(renderer);
        if let Some(j) = &mut self.joiner
            && let Some(lang) = j.lang_if_ready()
        {
            // (Every frame: the world's assets bring English of their own whenever they
            // are put in place. One already in use is let be at once.)
            renderer.set_language(lang);
        }
        // The camera overlays' pictures the HUD wants, from the packs in use.
        if let Some(j) = &self.joiner {
            for file in renderer.camera_overlays_wanted() {
                let image = j.overlay_picture(&file);
                renderer.camera_overlay_found(&file, image);
            }
        }
        let Some(joiner) = self.joiner.as_mut().filter(|_| self.session.is_some()) else {
            return;
        };
        if renderer.has_world() {
            let wanted = renderer.take_skin_requests();
            let skins = joiner.skins();
            for source in wanted {
                skins.request(source);
            }
            while let Some((source, skin)) = skins.take() {
                renderer.skin_found(&source, skin);
            }
        }
    }

    /// Lets the menus join servers.
    /// Shows the first-run setup, preparing what `request` asks for, before the title.
    /// Signing in comes first when there is no account (not in builds for offline servers).
    pub fn start_setup(&mut self, request: ruthenium_prepare::job::Request) {
        let sign_in = self.accounts.list().is_empty() && !cfg!(feature = "dev-offline");
        self.setup = Some(setup::Setup::start(request, sign_in));
        self.screen = Screen::Setup;
    }

    /// Shows the setup offering to install first (`offer`); then as [`Menu::start_setup`],
    /// unless the game files are `prepared` already.
    pub fn start_setup_install(
        &mut self,
        request: ruthenium_prepare::job::Request,
        offer: setup::Offer,
        prepared: bool,
    ) {
        let sign_in = self.accounts.list().is_empty() && !cfg!(feature = "dev-offline");
        self.setup = Some(setup::Setup::install_first(
            request, sign_in, prepared, offer,
        ));
        self.screen = Screen::Setup;
    }

    /// The setup shows, or the title is still coming in after it.
    pub fn setup_showing(&self) -> bool {
        matches!(self.screen, Screen::Setup) || self.title_reveal.is_some()
    }

    /// The setup has finished since the client last asked: the game files are there now.
    pub fn take_game_files_ready(&mut self) -> bool {
        std::mem::take(&mut self.game_files_ready)
    }

    /// Where the folder picker for the setup starts.
    pub fn setup_folder_hint(&self) -> Option<PathBuf> {
        self.setup.as_ref().and_then(setup::Setup::folder_hint)
    }

    /// The player chose `folder` for the setup to look in.
    pub fn setup_use_folder(&mut self, folder: PathBuf) {
        if let Some(s) = &mut self.setup {
            s.use_folder(folder);
        }
    }

    /// A setup button: carries it out, or says what the client must do.
    fn setup_press(&mut self, i: usize, clipboard: &dyn Clipboard) -> Option<Action> {
        let screen = self.setup_screen.as_ref()?;
        if let Some(k) = screen.switch(i) {
            self.setup.as_mut()?.toggle(k);
            return None;
        }
        let button = screen.button(i)?;
        self.setup_button(button, clipboard)
    }

    fn setup_button(&mut self, button: SetupButton, clipboard: &dyn Clipboard) -> Option<Action> {
        let ask = self.setup.as_mut()?.press(button)?;
        self.setup_ask(ask, clipboard)
    }

    fn setup_ask(&mut self, ask: setup::Ask, clipboard: &dyn Clipboard) -> Option<Action> {
        match ask {
            setup::Ask::ChooseFolder => return Some(Action::ChooseFolder),
            setup::Ask::Quit => return Some(Action::Quit),
            setup::Ask::SignIn { device } => self.accounts.sign_in(device),
            setup::Ask::CancelSignIn => self.accounts.cancel_sign_in(),
            setup::Ask::OpenPage => self.accounts.open_page_again(),
            setup::Ask::CopyCode => {
                if let Some(Stage::Device(c)) = self.accounts.stage() {
                    clipboard.set(&c.user_code);
                }
            }
            setup::Ask::GetMinecraft => self.accounts.open(setup::STORE),
        }
        None
    }

    pub fn set_joiner(&mut self, mut joiner: Joiner) {
        self.apply_font_options();
        // (The game's language is read from the start, on a thread.)
        joiner.set_language(&self.settings.settings.language);
        joiner.information = self.settings.settings.client_information();
        self.joiner = Some(joiner);
    }

    /// Whether sessions make particles (they do unless said otherwise).
    pub fn set_particles_on(&mut self, on: bool) {
        self.particles_on = on;
    }

    /// Shows a form about the session: `lines` wrapped to the form's width.
    fn session_form(
        &mut self,
        kind: FormKind,
        title: &str,
        lines: &[&str],
        buttons: Vec<FormButton>,
    ) {
        self.session_form_at(kind, title, lines, buttons, Centre::Form);
    }

    /// A session's form with `centre` in the middle of the screen.
    fn session_form_at(
        &mut self,
        kind: FormKind,
        title: &str,
        lines: &[&str],
        buttons: Vec<FormButton>,
        centre: Centre,
    ) {
        let Some(scale) = self.scale else { return };
        // (A chat screen is interrupted: its draft is kept; so is one waiting under the
        // restrictions.)
        self.chat_removed(ExitReason::Interrupted);
        self.chat_return_dropped();
        // (Options that were open over the world.)
        self.options_gone();
        self.hub_gone();
        let message = lines
            .iter()
            .flat_map(|l| l.split('\n').map(str::to_owned))
            .collect();
        let spec = FormSpec {
            title: title.into(),
            message,
            centre,
            code: None,
            fields: Vec::new(),
            buttons,
        };
        let form = FormScreen::new(scale, &self.fonts, spec);
        self.screen = Screen::Form(kind, Box::new(form), PackStatus::Prompt);
    }

    /// The connecting screen, its stage in the middle of the screen.
    fn connecting_form(&mut self, stage: NetStage) {
        let title = self.server_name.clone();
        self.session_form_at(
            FormKind::Connecting,
            &title,
            &[&crate::join::stage_text(stage)],
            vec![button("Cancel", Action::Cancel)],
            Centre::Message,
        );
    }

    /// The server's code of conduct arrived: one accepted before and unchanged since is
    /// accepted without asking (`ClientConfigurationPacketListenerImpl.handleCodeOfConduct`);
    /// any other is shown.
    fn code_of_conduct_arrived(&mut self, text: &str) {
        let hash = crate::servers::java_hash(text);
        if self.code_of_conduct() == hash {
            if let Some(s) = &self.session {
                s.answer_code_of_conduct(true);
            }
            return;
        }
        self.conduct = Some((hash, false));
        let title =
            ruthenium_ui::lang::tr("multiplayer.codeOfConduct.title", "Server Code of Conduct");
        self.session_form(
            FormKind::CodeOfConduct,
            &title,
            &[text],
            vec![
                button(&conduct_label(false), Action::Cycle),
                button("Acknowledge", Action::Confirm),
                button("Disconnect", Action::Cancel),
            ],
        );
    }

    /// The code of conduct accepted for the server joined (`servers.dat`'s hash; 0 for
    /// none, and for a server not in the list).
    fn code_of_conduct(&self) -> i32 {
        let (name, ip) = (&self.server_name, &self.server_address);
        let mut list = match (&self.servers, &self.servers_path) {
            (Some(s), _) => s.list.clone(),
            (None, Some(p)) => ruthenium_net::server_list::ServerList::load(p),
            (None, None) => return 0,
        };
        crate::servers::entry_named(&mut list, name, ip).map_or(0, |e| e.accepted_code_of_conduct)
    }

    /// Keeps the answer to a code of conduct with the server joined, as
    /// `CodeOfConductScreen.onResult` does: its hash if it was accepted with "Don't Ask
    /// Again" on, else nothing.
    fn answered_code_of_conduct(&mut self, accepted: bool) {
        let Some((hash, remember)) = self.conduct.take() else {
            return;
        };
        let value = if accepted && remember { hash } else { 0 };
        let (name, ip) = (self.server_name.clone(), self.server_address.clone());
        if let Some(s) = &mut self.servers {
            if let Some(e) = crate::servers::entry_named(&mut s.list, &name, &ip) {
                e.accepted_code_of_conduct = value;
                s.save();
            }
        } else if let Some(p) = &self.servers_path {
            let mut list = ruthenium_net::server_list::ServerList::load(p);
            if let Some(e) = crate::servers::entry_named(&mut list, &name, &ip) {
                e.accepted_code_of_conduct = value;
                if let Err(e) = list.save(p) {
                    eprintln!("[ruthenium] couldn't save {}: {e}", p.display());
                }
            }
        }
    }

    /// Starts joining `name` at `address`.
    fn start_join(&mut self, name: &str, address: &str) {
        self.begin_session(name, address, None);
    }

    /// The server transferred the player (`handleTransfer`): the session ended, and the
    /// next one goes where the server said, from the same server list entry (vanilla's
    /// `ServerData` goes on, so its name, Server Resource Packs setting and accepted code
    /// of conduct stay the entry's), under "Transferring to new server...".
    fn start_transfer(&mut self, t: Transfer) {
        eprintln!("[ruthenium] {}", self.transfer_line(&t));
        self.pause = None;
        let (name, address) = (self.server_name.clone(), self.server_address.clone());
        self.begin_session(&name, &address, Some(t));
    }

    /// The server takes the player out of the world to configure the client again (a
    /// proxy moving them to another server): the screens of the world left are over.
    fn reconfiguring(&mut self) {
        self.world_left();
        self.connecting_form(NetStage::Joining);
    }

    /// The world is left, with its session or to be configured again (`Minecraft.disconnect`,
    /// `clearClientLevel`): the screens it opened, its toasts and a profiling under way are
    /// over. Kept as vanilla keeps them for the game's run: the bindings toggled on, the
    /// chat's draft and a chat screen put away by a loading level, and what the debug keys
    /// show.
    fn world_left(&mut self) {
        self.dialog_session_over();
        self.book_session_over();
        self.command_session_over();
        self.advancement_session_over();
        self.debug_profiling_cancel();
        self.bed = false;
        self.death = None;
    }

    /// The log's line for a transfer: the server left (the address the session was
    /// with, not the entry's once a transfer has been followed) and where to.
    fn transfer_line(&self, t: &Transfer) -> String {
        format!("{} transfers to {}", self.connected_to, t.to)
    }

    /// Starts a session for the server list entry `name` at `address`: a join, or a
    /// transfer's.
    fn begin_session(&mut self, name: &str, address: &str, transfer: Option<Transfer>) {
        // (The session before, a transfer's, has its time counted.)
        self.playtime_save(true);
        self.server_name = name.to_owned();
        self.server_address = address.to_owned();
        self.connected_to = match &transfer {
            Some(t) => t.to.to_string(),
            None => ruthenium_net::ServerAddress::parse(address).to_string(),
        };
        self.leaving = false;
        self.transferred = transfer.is_some();
        // A transfer in play keeps the server's packs (`Minecraft.disconnect(screen,
        // true)`, Minecraft.java:2116), and they go on into the next session.
        let keep_packs = transfer.as_ref().is_some_and(|t| t.packs.kept());
        // A session still closing is dropped (and so disconnected) here; the resources
        // go back to vanilla's (its own request for that goes with it), unless they are
        // kept.
        if self.session.take().is_some() {
            // (Its Closed is never heard now.)
            self.world_left();
            if !keep_packs {
                self.packs_session_over();
            }
        }
        self.forget_world = true;
        self.packs.session_number += 1;
        if keep_packs {
            self.packs_carried_over(self.packs.session_number - 1);
        }
        self.packs.prompt = None;
        let pack_status = self.entry_pack_status(name, address);
        let transferred = self.transferred;
        if let Some(j) = &mut self.joiner {
            j.information = self.settings.settings.client_information();
        }
        let started = match (&mut self.joiner, transfer) {
            (Some(j), None) => j.join(address, &self.accounts, pack_status),
            (Some(j), Some(t)) => j.join_transfer(t, &self.accounts, pack_status),
            (None, _) => Err("Joining servers isn't possible here".into()),
        };
        match started {
            Ok(s) => {
                if !transferred {
                    eprintln!("[ruthenium] joining {name} ({address})");
                }
                s.perspective_set(self.perspective);
                s.set_item_components(!self.item_components_off);
                self.session = Some(s);
                self.connecting_form(if transferred {
                    NetStage::Transferring
                } else {
                    NetStage::Connecting
                });
            }
            Err(e) => {
                eprintln!("[ruthenium] can't join {name}: {e}");
                // (The packs kept went with the session that couldn't start.)
                if keep_packs {
                    self.packs_session_over();
                }
                self.session_form(
                    FormKind::Disconnected,
                    if transferred {
                        "Connection failed while transferring to the server"
                    } else {
                        "Couldn't connect to the server"
                    },
                    &[&e],
                    vec![button("Back to Server List", Action::Confirm)],
                );
            }
        }
    }

    /// Into the world, no screen open (`setScreen(null)`, which grabs the mouse); or the
    /// chat screen put away while a level loaded, back (`restoreChatScreen`), unless the
    /// player is dead; or else, while the player is in bed, the bed screen (as the next
    /// `Gui.tick` opens it).
    fn enter_game(&mut self) {
        // (A chat screen left under the restrictions comes back as an interrupted one.)
        self.chat_return_dropped();
        let alive = self.death.is_none();
        let mut chat = if alive {
            self.chat_drafts.restore(&self.chat_history)
        } else {
            None
        };
        if chat.is_none() && alive && self.bed {
            chat = Some(Box::new(self.chat_drafts.open_in_bed(&self.chat_history)));
            self.bed_button = None;
        }
        if chat.is_some() {
            self.game.release(self.session.as_ref());
        } else {
            self.game
                .enter(self.session.as_ref(), self.keys.physical().into_iter());
        }
        self.options_gone();
        self.hub_gone();
        self.debug_options = None;
        match (&self.screen, &mut self.pause) {
            // The Game Menu goes as it came.
            (Screen::Paused, Some(p)) => {
                p.states.cancel();
                p.states.hover(None);
                p.states.set_focus(None, false);
            }
            _ => self.pause = None,
        }
        self.screen = chat.map_or(Screen::Game, Screen::Chat);
        // A bed screen put away while a level loaded, back with the player out of bed:
        // it goes as on waking (`Gui.tick`).
        if !self.bed && matches!(&self.screen, Screen::Chat(c) if c.in_bed()) {
            self.woke_up();
        }
    }

    /// Whether the Game Menu or its options are open. (Ruthenium Options and its forms
    /// opened from the title are the title's.)
    fn game_menu_open(&self) -> bool {
        match self.screen {
            Screen::Paused => true,
            Screen::Hub
            | Screen::Form(FormKind::ModuleText { .. } | FormKind::ProfileText { .. }, ..) => {
                !self.mods.hub_from_title
            }
            Screen::Settings | Screen::Language => self.settings_of != SettingsOf::Title,
            Screen::DebugOptions => true,
            _ => false,
        }
    }

    /// Whether the death screen (or its quit confirmation) is over the world: the world
    /// behind it is veiled as behind the Game Menu.
    fn death_veiled(&self) -> bool {
        self.death.is_some()
            && matches!(
                self.screen,
                Screen::Form(FormKind::Died | FormKind::QuitConfirm, ..)
            )
    }

    /// The Game Menu (`pauseGame`): keys let go, the mouse freed.
    fn pause(&mut self) {
        self.game.release(self.session.as_ref());
        if let Some(s) = &self.session {
            s.pause();
        }
        let Some(scale) = self.scale else { return };
        let addition = self.dialog_pause_addition().map(|(_, label)| label);
        self.pause = Some(PauseScreen::with_addition(scale, &self.fonts, addition));
        self.screen = Screen::Paused;
    }

    /// Shows the death screen as it stands: its buttons work once it has been open 20
    /// ticks, Respawn not again once pressed.
    fn death_form(&mut self) {
        let Some(d) = self.death.clone() else { return };
        let lines: Vec<&str> = d.lines.iter().map(String::as_str).collect();
        let respawn = if d.hardcore {
            "Spectate World"
        } else {
            "Respawn"
        };
        let title = match d.title {
            "Game Over!" => ruthenium_ui::lang::tr("deathScreen.title.hardcore", "Game Over!"),
            t => ruthenium_ui::lang::tr("deathScreen.title", t),
        };
        self.session_form(
            FormKind::Died,
            &title,
            &lines,
            vec![
                button(respawn, Action::Confirm),
                button("Title Screen", Action::Cancel),
            ],
        );
        if let Screen::Form(_, form, _) = &mut self.screen {
            form.set_button_enabled(0, d.ready && !d.respawn_pressed);
            form.set_button_enabled(1, d.ready);
        }
    }

    /// The death screen's quit confirmation (`DeathScreen.TitleConfirmScreen`): its
    /// buttons work 20 ticks after it opened (`setDelay(20)`).
    fn quit_confirm_form(&mut self) {
        let ready = self.death.as_ref().is_some_and(|d| d.quit_ready);
        let title =
            ruthenium_ui::lang::tr("deathScreen.quit.confirm", "Are you sure you want to quit?");
        self.session_form(
            FormKind::QuitConfirm,
            &title,
            &[],
            vec![
                button("Title Screen", Action::Confirm),
                button("Respawn", Action::Cancel),
            ],
        );
        if let Screen::Form(_, form, _) = &mut self.screen {
            form.set_button_enabled(0, ready);
            form.set_button_enabled(1, ready);
        }
    }

    /// The quit confirmation's Respawn (`LocalPlayer.respawn`, then `setScreen(null)`):
    /// the player still dead, a new death screen, without the cause, its buttons waiting
    /// again (the session opens it too and says so; if it finds the player alive, the
    /// world comes back on [`SessionEvent::DeathScreenClosed`]).
    fn respawn_from_quit_confirm(&mut self) {
        if let Some(s) = &self.session {
            s.respawn_from_quit_confirm();
        }
        self.game.respawned(self.session.as_ref());
        if let Some(d) = &mut self.death {
            let score = d.lines.len().saturating_sub(1);
            d.lines.drain(..score);
            d.ready = false;
            d.respawn_pressed = false;
            d.quit_ready = false;
        }
        self.death_form();
    }

    /// The quit confirmation's Respawn found no death screen to open: the world.
    fn death_screen_closed(&mut self) {
        let shown = self.death_veiled();
        if self.death.take().is_some() && shown {
            self.enter_game();
        }
    }

    /// The server respawned the player (`handleRespawn`): the level loading screen until
    /// the player is back in the world. After the death screen that is the world under
    /// the veil as it goes, with nothing to click (the connecting form, titled with the
    /// server's name, flashed for a split second there); in the level it was in, alive,
    /// the world as it is (but over a level that is still loading), as that is ready within ticks (servers do it to a player
    /// beaten in a fight), with the form only if it does take longer
    /// ([`RESPAWN_FORM_AFTER`]); else (another dimension) the form.
    fn respawned(&mut self, same_level: bool) {
        // (`LocalPlayer.respawn` ends toggled keys, before the screen.)
        self.game.respawned(self.session.as_ref());
        let died = self.death.take().is_some();
        self.bed = false;
        self.respawned_at = None;
        if !died && same_level && !self.level_loading_shows() {
            self.preserve_chat();
            self.screen = Screen::Respawning;
            self.respawned_at = Some(Instant::now());
            eprintln!("[menu] respawned in the same level: the world until it is ready");
        } else if died {
            self.preserve_chat();
            self.screen = Screen::Respawning;
            eprintln!("[menu] respawned: the world under the veil until it loads");
        } else {
            self.level_loading();
        }
    }

    /// The death screen's Respawn (`LocalPlayer.respawn`).
    fn press_respawn(&mut self) {
        if let Some(s) = &self.session {
            s.respawn();
        }
        self.game.respawned(self.session.as_ref());
        if let Some(d) = &mut self.death {
            d.respawn_pressed = true;
        }
    }

    /// The game's part of the frame, every frame the client runs (also while the window
    /// is hidden): the mouse's turn, then the session's frame (`runTick`: packets, the
    /// frame's input, ticks, the turn). A route takes its step first; `terrain` tells
    /// it what is drawn when it has to know.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn game_frame(&mut self, terrain: &dyn Fn() -> Option<crate::route::Terrain>) {
        self.game_frame_at(terrain, Instant::now());
    }

    /// Same as [`Self::game_frame`], reusing a caller-captured `now` timestamp.
    pub fn game_frame_at(
        &mut self,
        terrain: &dyn Fn() -> Option<crate::route::Terrain>,
        now: Instant,
    ) {
        if matches!(self.screen, Screen::Respawning)
            && let Some(at) = self.respawned_at
            && now.saturating_duration_since(at) > RESPAWN_FORM_AFTER
        {
            self.respawned_at = None;
            self.level_loading();
        }
        let in_world = matches!(self.screen, Screen::Game);
        self.zoom_frame(in_world, now);
        let latest_frame = self.cached_scene_frame();
        if in_world {
            self.game.frame_with_scene(
                &self.settings.settings.mouse,
                self.session.as_ref(),
                latest_frame.as_deref(),
                now,
            );
        }
        self.container_game_frame();
        let cached_view = if self.route.is_some() {
            self.cached_player_view()
        } else {
            None
        };
        if let Some(s) = &self.session {
            if let Some(r) = &mut self.route {
                if r.running() && !in_world && !self.dev_screen {
                    r.fail("a screen opened over the world while the route played".into());
                }
                r.step(s, cached_view.as_deref(), terrain);
            }
            let portal_screen = self.closing_portal_screen();
            let bed_screen_keys = self.bed_screen_keys();
            let lang_ptr = self
                .joiner
                .as_mut()
                .map_or(0, crate::join::Joiner::server_lang_ptr);
            let set = &self.settings.settings;
            let sync_key = SessionSyncKey {
                session_number: self.packs.session_number,
                session_ptr: std::ptr::from_ref(s) as usize,
                screen_open: !in_world,
                portal_screen,
                bed_screen_keys,
                fov_effects: set.game.fov_effects,
                particles: (set.game.particles, self.particles_on),
                weather: (set.game.weather_radius, set.game.weather),
                operator_items_tab: set.operator_items_tab,
                sprint_window: set.sprint_window,
                auto_jump: set.auto_jump,
                only_show_secure_chat: set.only_show_secure_chat,
                chat_visibility: set.chat_visibility,
                chat_delay_bits: set.chat_delay.to_bits(),
                advanced_tooltips: set.advanced_tooltips,
                tooltip_details: self.tooltip_details,
                lang_ptr,
            };
            if self.session_sync.as_ref() != Some(&sync_key) {
                // (A new session is at the same address as the last.)
                let lang_changed = self.session_sync.as_ref().is_none_or(|prev| {
                    (prev.lang_ptr, prev.session_ptr, prev.session_number)
                        != (lang_ptr, sync_key.session_ptr, sync_key.session_number)
                });
                let language = if lang_changed {
                    self.joiner.as_mut().map(crate::join::Joiner::server_lang)
                } else {
                    None
                };
                s.sync_frame_options(ruthenium_sim::session::FrameOptions {
                    screen_open: !in_world,
                    portal_screen,
                    bed_screen_keys,
                    fov_effects: set.game.fov_effects as f32 / 100.0,
                    particles: (set.game.particles, self.particles_on),
                    weather: set.game.weather,
                    weather_radius: set.game.weather_radius as i32,
                    operator_items_tab: set.operator_items_tab,
                    sprint_window: set.sprint_window as i32,
                    auto_jump: set.auto_jump,
                    only_show_secure_chat: set.only_show_secure_chat,
                    chat_options: (set.chat_visibility, set.chat_delay),
                    tooltip_options: (set.advanced_tooltips, self.tooltip_details),
                    language,
                });
                self.session_sync = Some(sync_key);
            }
            if let Some(f) = latest_frame.as_ref() {
                self.perspective = f.camera_type;
            }
            let _ = s.frame_throttled(std::time::Duration::from_millis(1));
        } else {
            self.frame_cache = None;
            self.view_cache = None;
        }
    }

    /// While the bed screen shows, the movement keys held should the session wake the
    /// player now ([`Session::set_bed_screen_keys`]): as [`Menu::woke_up`] would leave
    /// them, the keys physically held if the screen closes to the world (nothing typed:
    /// `setScreen(null)`, `KeyMapping.setAll`), none if a chat screen takes its place.
    fn bed_screen_keys(&self) -> Option<ruthenium_sim::player::Keys> {
        let Screen::Chat(chat) = &self.screen else {
            return None;
        };
        if !chat.in_bed() {
            return None;
        }
        // (No chat screen is put away to come back meanwhile: one comes back before the
        // world shows, and the bed screen opens only over the world.)
        Some(if chat.wakes_to_chat() {
            Default::default()
        } else {
            self.game.keys_on_entering(self.keys.physical().into_iter())
        })
    }

    /// Whether the mouse should be grabbed: in the world, the window focused, and the
    /// input not a route's.
    pub fn wants_mouse_grab(&self) -> bool {
        // (Not freed for the ticks a respawn in the same level takes: the pointer would
        // flash up.)
        let playing = matches!(self.screen, Screen::Game)
            || matches!(self.screen, Screen::Respawning) && self.respawned_at.is_some();
        playing && self.game.focused() && self.route.is_none()
    }

    /// The window gained or lost focus.
    pub fn focus(&mut self, on: bool) {
        if !on {
            self.cancel();
            self.keys_focus_lost();
        }
        self.game.set_focus(on, self.session.as_ref());
    }

    /// Leaves the session (Cancel, Disconnect, declining the code of conduct).
    fn leave(&mut self) {
        if let Some(s) = &self.session {
            s.disconnect();
        }
        self.playtime_save(true);
        // Drop the server's language, sounds, toast, and reloads right away instead of
        // waiting for the connection thread's Closed event.
        self.packs_session_over();
        self.death = None;
        self.bed = false;
        self.leaving = true;
        self.pause = None;
        // (Open yet when the session is left without the player's asking.)
        self.options_gone();
        self.hub_gone();
        self.transition.end();
        self.screen = Screen::Servers;
    }

    /// The death screen opened (`DeathScreen`, `KeyMapping.releaseAll`): the player died
    /// of `cause` with `score`.
    fn died(&mut self, cause: Option<&ruthenium_protocol::nbt::Tag>, hardcore: bool, score: i32) {
        if let Some(r) = &mut self.route {
            r.fail("the player died".into());
        }
        let lang = self.joiner.as_mut().map(|j| j.server_lang());
        let empty = std::collections::HashMap::new();
        let lang = lang.as_deref().unwrap_or(&empty);
        let mut lines = Vec::new();
        if let Some(c) = cause {
            lines.push(self.mods.nick_text(crate::join::plain_text(c, lang)));
        }
        lines.push(ruthenium_ui::lang::tr_with(
            "deathScreen.score.value",
            "Score: %s",
            &[&score.to_string()],
        ));
        self.game.release(self.session.as_ref());
        // (It takes the bed screen's place.)
        self.bed = false;
        self.death = Some(DeathForm {
            title: if hardcore { "Game Over!" } else { "You Died!" },
            lines,
            hardcore,
            ready: false,
            respawn_pressed: false,
            quit_ready: false,
        });
        self.death_form();
    }

    /// Takes in the session's news and shows it.
    fn poll_session(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        let events: Vec<SessionEvent> = session.poll().collect();
        // Coalesce PackPrompt bursts in a single frame so rapid pushes cannot freeze UI
        // text shaping or repeatedly churn FormScreen layout.
        let last_prompt = events
            .iter()
            .rposition(|e| matches!(e, SessionEvent::PackPrompt(_)));
        let ours = self.game_menu_open()
            || matches!(
                self.screen,
                Screen::Form(
                    FormKind::Connecting | FormKind::CodeOfConduct | FormKind::Playing,
                    ..
                )
            );
        for (idx, e) in events.into_iter().enumerate() {
            match e {
                SessionEvent::Stage(s) if ours && !self.leaving => self.connecting_form(s),
                SessionEvent::CodeOfConduct(text) if !self.leaving => {
                    self.code_of_conduct_arrived(&text);
                }
                SessionEvent::Playing if !self.leaving => self.level_loading(),
                SessionEvent::Loaded if !self.leaving => self.level_loaded(),
                SessionEvent::Died {
                    cause,
                    hardcore,
                    score,
                } if !self.leaving => self.died(cause.as_ref(), hardcore, score),
                SessionEvent::PackPrompt(p) if !self.leaving => {
                    if last_prompt == Some(idx) {
                        self.pack_prompt_arrived(p);
                    }
                }
                SessionEvent::PackStatus(s) => self.pack_status_changed(s),
                SessionEvent::UnsecureServer => self.system_toast(
                    SystemToastId::UnsecureServerWarning,
                    "Chat messages can't be verified",
                    Some(
                        "Messages sent on this server may be modified and might not reflect \
                         the original message",
                    ),
                ),
                SessionEvent::PackToast(t) => match toast_lines(&t) {
                    Some((title, message)) => self.system_toast_update(
                        SystemToastId::PackDownload,
                        &title,
                        message.as_deref(),
                    ),
                    None => self.system_toast_hide(SystemToastId::PackDownload),
                },
                // (Also once the session is over: the client goes back to vanilla's.)
                SessionEvent::ReloadResources(r) => self.reload_asked(r),
                SessionEvent::ContainerOpened if !self.leaving => self.container_opened(),
                SessionEvent::ContainerClosed => self.container_closed(),
                SessionEvent::ScreenClosed if !self.leaving => self.closing_server_closed(),
                SessionEvent::PortalClosedScreen if !self.leaving => self.closing_portal(),
                SessionEvent::Clipboard(text) => self.container.clipboard = Some(text),
                SessionEvent::DebugClipboard(text) => self.debug_copied(text),
                SessionEvent::InBed if !self.leaving => self.in_bed(),
                SessionEvent::WokeUp => self.woke_up(),
                SessionEvent::RespawnReady => {
                    if let Some(d) = &mut self.death {
                        d.ready = true;
                    }
                    if matches!(self.screen, Screen::Form(FormKind::Died, ..)) {
                        self.death_form();
                    }
                }
                SessionEvent::QuitConfirmReady => {
                    if let Some(d) = &mut self.death {
                        d.quit_ready = true;
                    }
                    if matches!(self.screen, Screen::Form(FormKind::QuitConfirm, ..)) {
                        self.quit_confirm_form();
                    }
                }
                SessionEvent::DeathScreenClosed => self.death_screen_closed(),
                SessionEvent::Respawned { same_level } if !self.leaving => {
                    self.respawned(same_level);
                }
                SessionEvent::ShowDialog(d) if !self.leaving => self.dialog_open(d),
                SessionEvent::ClearDialog => self.dialog_clear(),
                SessionEvent::OpenBookView { pages } if !self.leaving => {
                    self.book_open_view(pages);
                }
                SessionEvent::OpenBookEdit { hand, pages, owner } if !self.leaving => {
                    self.book_open_edit(hand, pages, owner);
                }
                SessionEvent::OpenCommandCart { entity, cart } if !self.leaving => {
                    self.command_open(entity, cart);
                }
                SessionEvent::CommandCartOutput { entity, output } => {
                    self.command_output(entity, output);
                }
                SessionEvent::CommandCartGone { entity } => self.command_gone(entity),
                SessionEvent::Reconfiguring if !self.leaving => self.reconfiguring(),
                // (The session's Closed follows: the next session replaces it.)
                SessionEvent::Transfer(t) if !self.leaving => {
                    self.start_transfer(t);
                    return;
                }
                SessionEvent::Closed(c) => {
                    self.playtime_save(true);
                    self.session = None;
                    self.world_left();
                    self.chat_return = None;
                    self.forget_world = true;
                    // (Before its reason is put in words: in vanilla's language.)
                    self.packs_session_over();
                    if self.leaving || crate::join::left_on_purpose(&c) {
                        self.leaving = false;
                        // Exit any session-bound screen (including PackPrompt) so closing
                        // via Local::Closed can never strand the player on an orphaned form.
                        let session_bound = self.game_menu_open()
                            || matches!(
                                self.screen,
                                Screen::Game
                                    | Screen::Chat(_)
                                    | Screen::Container
                                    | Screen::Dialog
                                    | Screen::Book
                                    | Screen::Command
                                    | Screen::Advancements
                                    | Screen::HudEditor
                                    | Screen::Paused
                                    | Screen::Form(
                                        FormKind::Connecting
                                            | FormKind::Playing
                                            | FormKind::CodeOfConduct
                                            | FormKind::PackPrompt
                                            | FormKind::Died
                                            | FormKind::QuitConfirm
                                            | FormKind::Restrictions,
                                        ..
                                    )
                            );
                        if session_bound {
                            self.options_gone();
                            self.hub_gone();
                            self.screen = Screen::Servers;
                        }
                        if let Some(r) = &mut self.route {
                            r.fail("the session was left".into());
                        }
                    } else {
                        let lang = self.joiner.as_mut().map(|j| j.server_lang());
                        let empty = std::collections::HashMap::new();
                        let (title, reason) = crate::join::closed_text(
                            &c,
                            lang.as_deref().unwrap_or(&empty),
                            self.transferred,
                        );
                        if let Some(r) = &mut self.route {
                            r.fail(format!("{title}: {reason}"));
                        }
                        // (Nick Hider: a kick that names the player.)
                        let reason = self.mods.nick_text(reason);
                        self.session_form(
                            FormKind::Disconnected,
                            &title,
                            &[&reason],
                            vec![button("Back to Server List", Action::Confirm)],
                        );
                    }
                    return;
                }
                SessionEvent::AdvancementToast(d) => self.advancement_toast(d),
                SessionEvent::RecipeToast { station, result } => {
                    self.advancement_recipe_toast(station, result);
                }
                SessionEvent::AdvancementsSelectTab(tab) => self.advancement_select(tab),
                SessionEvent::LoggedIn { name } => self.mods.nick_logged_in(name),
                SessionEvent::Renamed { name } => self.mods.nick_renamed(name),
                _ => {}
            }
        }
    }

    /// The mouse moved to `(x, y)` (window coordinates), by `(dx, dy)`.
    pub fn mouse_moved(&mut self, x: f32, y: f32, dx: f32, dy: f32) {
        self.mouse = Some((x, y));
        if matches!(self.screen, Screen::Game) {
            self.game.mouse_moved(dx, dy);
        }
        if matches!(self.screen, Screen::Container) {
            self.container_moved();
        }
        if matches!(self.screen, Screen::Dialog) {
            self.dialog_moved();
        }
        if matches!(self.screen, Screen::Book) {
            self.book_moved();
        }
        if matches!(self.screen, Screen::Command) {
            self.command_moved();
        }
        if matches!(self.screen, Screen::Advancements) {
            self.advancement_moved();
        }
        if matches!(self.screen, Screen::Chat(_)) {
            self.chat_click_dragged();
        }
    }

    /// The mouse left the window.
    pub fn mouse_left(&mut self) {
        self.mouse = None;
    }

    /// The window lost focus: drops any press.
    pub fn cancel(&mut self) {
        self.title_states.cancel();
        if let Some(s) = &mut self.servers {
            s.screen.states.cancel();
        }
        if let Some(a) = &mut self.accounts_screen {
            a.states.cancel();
        }
        if let Some(s) = &mut self.settings_screen {
            s.cancel();
        }
        if let Some(p) = &mut self.pause {
            p.states.cancel();
        }
        if let Some(b) = &mut self.bed_button {
            b.states.cancel();
        }
        if let Screen::Form(_, form, _) = &mut self.screen {
            form.states.cancel();
        }
        self.mods_cancel();
    }

    /// How many buttons were pressed since the last call: each plays the click.
    pub fn take_clicks(&mut self) -> u32 {
        std::mem::take(&mut self.clicks)
    }

    /// How many book pages were turned since the last call: each plays `item.book.page_turn`.
    pub fn take_page_turns(&mut self) -> u32 {
        std::mem::take(&mut self.page_turns)
    }

    /// Whether a session is currently active (lock-free).
    pub fn in_session(&self) -> bool {
        self.session.is_some()
    }

    /// Records the GPU's detected quality tier and optionally applies its game-option
    /// preset (first-run `Auto` setup or `--quality-tier auto`).
    pub fn set_detected_quality_tier(&mut self, tier: QualityTier, apply_to_game: bool) {
        self.detected_quality_tier = Some(tier);
        if apply_to_game {
            self.settings.apply_first_tier(tier);
        }
    }

    /// Applies explicit CLI game-option overrides on top of the current settings (used after
    /// first-run Auto tier application so CLI flags always win).
    pub fn update_game_options(&mut self, f: impl FnOnce(&mut crate::settings::GameOptions)) {
        f(&mut self.settings.settings.game);
        self.settings.bump_revision();
    }

    /// The settings as they are now (the client applies them).
    pub fn settings(&self) -> &Settings {
        &self.settings.settings
    }

    /// Current settings revision, bumped whenever settings change.
    pub fn settings_revision(&self) -> u64 {
        self.settings.revision()
    }

    /// Marks settings as modified and schedules a debounced save.
    pub(super) fn mark_settings_changed(&mut self) {
        self.settings.bump_revision();
        self.settings_changed = Some(Instant::now());
    }

    /// Changes a setting from outside the settings screen, which shows it if it has it.
    fn set_setting(&mut self, row: Row, value: usize) {
        let before = self.settings.settings.clone();
        self.settings.settings.set(row, value);
        if self.settings.settings != before {
            self.mark_settings_changed();
        }
        if let Some(s) = &mut self.settings_screen {
            let rows = rows_of(&GAME);
            for (i, _) in rows.iter().enumerate().filter(|(_, r)| **r == row) {
                s.set_value(i, self.settings.settings.get(row));
            }
        }
    }

    /// Shows or hides the frame stats.
    #[cfg(test)]
    pub fn toggle_frame_stats(&mut self) {
        self.set_setting(
            Row::FrameStats,
            usize::from(!self.settings.settings.frame_stats),
        );
    }

    /// F11: fullscreen on or off.
    pub fn toggle_fullscreen(&mut self) {
        self.set_fullscreen(!self.settings.settings.fullscreen);
    }

    /// The window went in or out of fullscreen (F11, or the window manager).
    pub fn set_fullscreen(&mut self, on: bool) {
        self.set_setting(Row::Fullscreen, usize::from(on));
    }

    /// The client quits: what is still open counts as done (a colour picker's colour as
    /// picked), then everything is saved.
    pub fn save_at_exit(&mut self) {
        self.mods_pickers_quit();
        self.save_settings();
        self.playtime_finish();
    }

    /// Saves the settings and the HUD profile if they changed.
    pub fn save_settings(&mut self) {
        self.settings.save();
        self.settings_changed = None;
        self.mods_save();
        self.playtime_save(false);
    }

    /// A change on the Settings screen, or leaving it.
    fn settings_event(&mut self, e: SettingsEvent) {
        match e {
            SettingsEvent::Changed { setting, value } => {
                let rows = rows_of(&GAME);
                if let Some(&row) = rows.get(setting) {
                    self.settings.settings.set(row, value);
                    if row == Row::QualityTier
                        && self.settings.settings.quality_tier == QualityPreset::Auto
                        && let Some(tier) = self.detected_quality_tier
                    {
                        self.settings.settings.game.apply_tier(tier);
                    }
                    self.mark_settings_changed();
                    let s = &self.settings.settings;
                    self.game.set_toggles(s.toggle_sneak, s.toggle_sprint);
                    self.game.options_set_toggles(s.toggle_attack, s.toggle_use);
                    // The same option in another section follows (vanilla shows the
                    // chat's look on Chat Settings and on Accessibility Settings); a
                    // Quality Preset updates every row it controls across pages.
                    if let Some(screen) = &mut self.settings_screen {
                        if row == Row::QualityTier {
                            for (i, &r) in rows.iter().enumerate() {
                                if i != setting {
                                    screen.set_value(i, s.get(r));
                                }
                            }
                        } else {
                            let now = s.get(row);
                            for (i, _) in rows.iter().enumerate().filter(|(_, r)| **r == row) {
                                if i != setting {
                                    screen.set_value(i, now);
                                }
                            }
                        }
                    }
                    // The font options choose the HUD font's providers again
                    // (`Options.updateFontOptions`): the world's assets are made again.
                    if matches!(row, Row::ForceUnicodeFont | Row::JapaneseGlyphVariants) {
                        self.font_options_changed();
                    }
                }
            }
            SettingsEvent::Pressed { .. } | SettingsEvent::Reset { .. } => self.key_row_event(e),
            SettingsEvent::Done => {
                self.commit_packs();
                self.settings_screen = None;
                self.screen = if self.settings_of == SettingsOf::Title {
                    Screen::Title
                } else if let Some(mut chat) = self.chat_return.take() {
                    // (Opened from the restrictions: back to the chat screen under them.)
                    chat.init_again();
                    Screen::Chat(chat)
                } else {
                    self.transition.change_screen();
                    Screen::Paused
                };
                self.save_settings();
                // (`Options.save` tells the server of them: `broadcastOptions`.)
                if let Some(s) = &self.session {
                    s.options_set_information(self.settings.settings.client_information());
                }
            }
        }
    }

    /// Opens the Settings screen.
    fn open_settings(&mut self, scale: UiScale, of: SettingsOf) {
        let sections =
            self.with_key_naming(|m, names| m.settings.settings.sections_named(&GAME, names));
        let fonts = &self.fonts;
        if of != SettingsOf::Title {
            self.transition.change_screen();
        }
        self.settings_of = of;
        let symbols = GAME.iter().map(|g| section_symbol(g.0)).collect();
        let spec = OptionsSpec {
            sections,
            symbols,
            apart: crate::settings::GAME_APART,
        };
        let mut screen = OptionsWindow::new(scale, fonts, spec);
        screen.set_conditions(crate::settings::row_conditions(&GAME));
        screen.set_embedded(GAME.iter().position(|g| g.0 == "Resources"));
        screen.set_reduce_motion(self.settings.settings.reduce_motion);
        self.settings_screen = Some(screen);
        self.screen = Screen::Settings;
    }

    /// The Options window goes though the player didn't close it (another screen takes its
    /// place, or none): the settings changed in it are kept, the packs picked in its lists
    /// aren't taken (`setScreen` calls no `onClose`, which is what commits them).
    pub(super) fn options_gone(&mut self) {
        self.closing_packs_dropped();
        if self.settings_screen.take().is_some() {
            self.save_settings();
        }
    }

    /// Reduced motion for every screen alive.
    fn apply_motion(&mut self) {
        let still = self.settings.settings.reduce_motion;
        if matches!(self.screen, Screen::Game)
            && self.applied_reduce_motion == Some(still)
            && self.pause.is_none()
            && self.settings_screen.is_none()
            && self.servers.is_none()
            && self.accounts_screen.is_none()
            && self.bed_button.is_none()
        {
            return;
        }
        self.applied_reduce_motion = Some(still);
        self.title_states.set_reduce_motion(still);
        if let Some(s) = &mut self.setup_screen {
            s.set_reduce_motion(still);
        }
        if let Some(s) = &mut self.servers {
            s.screen.states.set_reduce_motion(still);
            s.screen.list.set_reduce_motion(still);
        }
        if let Some(a) = &mut self.accounts_screen {
            a.states.set_reduce_motion(still);
            a.list.set_reduce_motion(still);
        }
        if let Some(s) = &mut self.settings_screen {
            s.set_reduce_motion(still);
        }
        if let Some(p) = &mut self.pause {
            p.states.set_reduce_motion(still);
        }
        if let Some(b) = &mut self.bed_button {
            b.states.set_reduce_motion(still);
        }
        self.mods_motion(still);
        if let Screen::Form(_, form, _) = &mut self.screen {
            form.set_reduce_motion(still);
        }
    }

    /// Whether a text field has focus (the client turns text input on for it).
    pub fn wants_text_input(&self) -> bool {
        if matches!(self.screen, Screen::Game) {
            return false;
        }
        let options = matches!(self.screen, Screen::Settings)
            && self
                .settings_screen
                .as_ref()
                .is_some_and(OptionsWindow::wants_text);
        options
            || matches!(&self.screen, Screen::Form(_, form, _) if form.focused_field().is_some())
            || matches!(self.screen, Screen::Chat(_) | Screen::Dialog)
            || self.container_wants_text()
            || self.book_wants_text()
            || self.command_wants_text()
            || self.hub_wants_text()
            || self.hud_editor_wants_text()
            || self.packs_wants_text()
            || self.language_wants_text()
            || self.debug_options_wants_text()
    }

    /// Lays every live screen out for the window, if its size changed.
    fn layout(&mut self, pixel_size: (u32, u32)) -> UiScale {
        let factor = self.settings.settings.menu_size.factor();
        let scale = UiScale::sized(pixel_size.0, pixel_size.1, factor);
        let revision = ruthenium_ui::text::fallback::revision();
        if self.scale == Some(scale) && self.fonts_revision == revision {
            return scale;
        }
        self.scale = Some(scale);
        self.fonts_revision = revision;
        let version = concat!("Ruthenium ", env!("CARGO_PKG_VERSION"));
        let title = match &self.update {
            Some((new, _)) => {
                let line = format!("{version} \u{b7} {new} is ready");
                let mut title = TitleScreen::new(scale, &self.fonts, &line);
                title.offer_update(&self.fonts);
                title
            }
            None => TitleScreen::new(scale, &self.fonts, version),
        };
        if title.controls() != self.title_states.len() {
            self.title_states = ButtonStates::new(title.controls());
        }
        let logo = title.logo;
        self.title = Some(title);
        if let Some(s) = &mut self.setup_screen {
            s.layout(scale, &self.fonts, logo);
        }
        if let Some(s) = &mut self.servers {
            s.layout(scale, &self.fonts);
        }
        if let Some(a) = &mut self.accounts_screen {
            a.layout(scale, &self.fonts);
        }
        if let Some(s) = &mut self.settings_screen {
            s.layout(scale, &self.fonts);
        }
        if let Some(p) = &mut self.pause {
            p.layout(scale, &self.fonts);
        }
        if let Some(b) = &mut self.bed_button {
            b.layout(scale, &self.fonts, None);
        }
        self.mods_layout();
        self.packs_layout(scale);
        if let Some(l) = &mut self.language_screen {
            l.layout(scale, &self.fonts);
        }
        if let Some(d) = &mut self.debug_options {
            d.layout(scale, &self.fonts);
        }
        self.accounts_seen = None;
        self.sync_accounts();
        if let Screen::Form(_, form, _) = &mut self.screen {
            form.layout(scale, &self.fonts);
        }
        scale
    }

    /// Version `new` is ready to install: the title offers the restart.
    pub fn offer_update(&mut self, new: &str) {
        self.update = Some((new.to_owned(), Ease::default()));
        // Laid out again in the next frame, as for new fonts.
        self.fonts_revision = !self.fonts_revision;
    }

    /// Takes in the accounts' news and brings the screens up to date with it: the title's
    /// chip and Multiplayer button, the Accounts list, and the sign-in form, which follows
    /// the sign-in's stage and gives way to the Accounts list when it ends.
    fn sync_accounts(&mut self) {
        self.accounts.poll();
        if let Some(setup) = &mut self.setup {
            setup.follow_sign_in(
                self.accounts.stage().or(self.preview_stage.as_ref()),
                matches!(self.accounts.status(), AccountStatus::SignedIn { .. }),
            );
        }
        if self.accounts_seen == Some(self.accounts.revision()) {
            return;
        }
        self.accounts_seen = Some(self.accounts.revision());
        self.apply_account();
        if let Some(screen) = &mut self.accounts_screen {
            let status = self.accounts.status();
            let shown = detail(status);
            let views: Vec<AccountView> = self
                .accounts
                .list()
                .iter()
                .enumerate()
                .map(|(i, a)| AccountView {
                    name: &a.name,
                    current: i == 0,
                    detail: (i == 0).then_some((shown.0.as_str(), shown.1)),
                })
                .collect();
            screen.set_rows(&self.fonts, &views);
        }
        if let Screen::Form(FormKind::SignIn, ..) = self.screen {
            let stage = self
                .accounts
                .stage()
                .or(self.preview_stage.as_ref())
                .cloned();
            match stage {
                None => self.screen = Screen::Accounts,
                Some(s) if self.stage_shown.as_ref() != Some(&s) => {
                    if let Some(scale) = self.scale {
                        let form = FormScreen::new(scale, &self.fonts, sign_in_spec(&s));
                        self.screen =
                            Screen::Form(FormKind::SignIn, Box::new(form), PackStatus::Prompt);
                    }
                    self.stage_shown = Some(s);
                }
                Some(_) => {}
            }
        }
        if let Screen::Form(FormKind::SignIn, form, _) = &mut self.screen
            && matches!(self.stage_shown, Some(Stage::Starting { device: false }))
        {
            // Nothing to open again until the browser was sent somewhere.
            form.set_button_enabled(0, false);
        }
    }

    /// Opens the Accounts screen.
    fn open_accounts(&mut self, scale: UiScale) {
        self.accounts_screen = Some(AccountsScreen::new(scale, &self.fonts));
        self.screen = Screen::Accounts;
        self.accounts_seen = None;
        self.sync_accounts();
    }

    /// Shows the sign-in form for the sign-in just started.
    fn open_sign_in(&mut self) {
        self.stage_shown = None;
        if let Some(scale) = self.scale {
            let form = FormScreen::new(
                scale,
                &self.fonts,
                FormSpec {
                    title: String::new(),
                    message: Vec::new(),
                    centre: Default::default(),
                    code: None,
                    fields: Vec::new(),
                    buttons: Vec::new(),
                },
            );
            self.screen = Screen::Form(FormKind::SignIn, Box::new(form), PackStatus::Prompt);
        }
        self.accounts_seen = None;
        self.sync_accounts();
    }

    fn apply_account(&mut self) {
        let status = self.accounts.status();
        let line = chip(status);
        if let Some(t) = &mut self.title {
            t.set_account(&self.fonts, &line);
        }
        // Parental controls or a multiplayer ban turn Multiplayer off, as in vanilla.
        let allowed = !matches!(
            status,
            AccountStatus::SignedIn {
                may_play_online: false,
                ..
            }
        );
        if let Some(i) = self.title.as_ref().and_then(|t| {
            t.buttons
                .iter()
                .position(|b| b.action == Action::Multiplayer)
        }) {
            self.title_states.set_enabled(i, allowed);
        }
    }

    fn open_form(&mut self, kind: FormKind, scale: UiScale) {
        let servers = self.servers.as_ref();
        let entry = |i: usize| servers.and_then(|s| s.list.servers.get(i)).cloned();
        let name_field = |v: &str| Field {
            label: "Server Name".into(),
            value: v.into(),
            max: MAX_NAME,
            hint: ruthenium_ui::lang::tr("selectServer.defaultName", DEFAULT_NAME).into_owned(),
        };
        let addr_field = |v: &str| Field {
            label: "Server Address".into(),
            value: v.into(),
            max: MAX_ADDRESS,
            hint: "play.example.com".into(),
        };
        let (spec, pack) = match kind {
            FormKind::Add | FormKind::Edit(_) => {
                let e = match kind {
                    FormKind::Edit(i) => match entry(i) {
                        Some(e) => e,
                        None => return,
                    },
                    _ => ServerEntry::default(),
                };
                let spec = FormSpec {
                    title: if kind == FormKind::Add {
                        ruthenium_ui::lang::tr("manageServer.add.title", "Add Server")
                    } else {
                        ruthenium_ui::lang::tr("manageServer.edit.title", "Edit Server Info")
                    }
                    .into_owned(),
                    message: Vec::new(),
                    centre: Default::default(),
                    code: None,
                    fields: vec![name_field(&e.name), addr_field(&e.ip)],
                    buttons: vec![
                        button(&pack_label(e.pack_status), Action::Cycle),
                        button("Done", Action::Confirm),
                        button("Cancel", Action::Cancel),
                    ],
                };
                (spec, e.pack_status)
            }
            FormKind::Direct => (
                FormSpec {
                    title: ruthenium_ui::lang::tr("selectServer.direct", "Direct Connection")
                        .into_owned(),
                    message: Vec::new(),
                    centre: Centre::Field,
                    code: None,
                    fields: vec![addr_field(&self.settings.settings.last_server)],
                    buttons: vec![
                        button("Join Server", Action::Confirm),
                        button("Cancel", Action::Cancel),
                    ],
                },
                PackStatus::Prompt,
            ),
            FormKind::Delete(i) => {
                let Some(e) = entry(i) else { return };
                (
                    FormSpec {
                        title: ruthenium_ui::lang::tr(
                            "selectServer.deleteQuestion",
                            "Are you sure you want to remove this server?",
                        )
                        .into_owned(),
                        message: vec![ruthenium_ui::lang::tr_with(
                            "selectServer.deleteWarning",
                            "'%s' will be lost forever! (A long time!)",
                            &[&e.name],
                        )],
                        centre: Default::default(),
                        code: None,
                        fields: Vec::new(),
                        buttons: vec![
                            button("Delete", Action::Confirm),
                            button("Cancel", Action::Cancel),
                        ],
                    },
                    PackStatus::Prompt,
                )
            }
            FormKind::SignOut(i) => {
                let Some(a) = self.accounts.list().get(i) else {
                    return;
                };
                (
                    FormSpec {
                        title: "Remove Account?".into(),
                        message: vec![
                            format!("{} will be signed out of Ruthenium.", a.name),
                            "You can sign in again at any time.".into(),
                        ],
                        centre: Default::default(),
                        code: None,
                        fields: Vec::new(),
                        buttons: vec![
                            button("Remove", Action::Confirm),
                            button("Cancel", Action::Cancel),
                        ],
                    },
                    PackStatus::Prompt,
                )
            }
            FormKind::SignIn => return self.open_sign_in(),
            // Opened by the session as it goes.
            FormKind::Connecting
            | FormKind::CodeOfConduct
            | FormKind::PackPrompt
            | FormKind::Playing
            | FormKind::Disconnected
            | FormKind::Died
            | FormKind::QuitConfirm
            | FormKind::Restrictions
            | FormKind::ModuleText { .. }
            | FormKind::ProfileText { .. } => return,
        };
        let form = FormScreen::new(scale, &self.fonts, spec);
        self.screen = Screen::Form(kind, Box::new(form), pack);
        self.validate_form();
    }

    /// Enables Done / Join when the address is one vanilla would accept.
    fn validate_form(&mut self) {
        let Screen::Form(kind, form, _) = &mut self.screen else {
            return;
        };
        let addr = match kind {
            FormKind::Add | FormKind::Edit(_) => Some(1),
            FormKind::Direct => Some(0),
            FormKind::Delete(_)
            | FormKind::SignIn
            | FormKind::SignOut(_)
            | FormKind::Connecting
            | FormKind::CodeOfConduct
            | FormKind::PackPrompt
            | FormKind::Playing
            | FormKind::Disconnected
            | FormKind::Died
            | FormKind::QuitConfirm
            | FormKind::Restrictions
            | FormKind::ModuleText { .. }
            | FormKind::ProfileText { .. } => None,
        };
        if let Some(f) = addr {
            let ok = valid_address(form.field(f).value());
            let confirm = form
                .spec
                .buttons
                .iter()
                .position(|b| b.action == Action::Confirm)
                .unwrap_or(CONFIRM);
            form.set_button_enabled(confirm, ok);
        }
    }

    /// Carries out `action`; returns it if the client must act on it (Quit).
    fn act(
        &mut self,
        action: Action,
        renderer: Option<&mut Renderer>,
        clipboard: &dyn Clipboard,
    ) -> Option<Action> {
        let scale = self.scale?;
        match (&mut self.screen, action) {
            (Screen::Title, Action::Multiplayer) => {
                self.open_server_list(scale);
                self.screen = Screen::Servers;
            }
            (Screen::Title, Action::Quit | Action::InstallUpdate) => return Some(action),
            (Screen::Title, Action::Accounts) => self.open_accounts(scale),
            (Screen::Title, Action::Settings) => self.open_settings(scale, SettingsOf::Title),
            (Screen::Title, Action::RutheniumOptions) => self.open_hub_from_title(scale),
            (Screen::Title, other) => eprintln!("[ruthenium] {other:?}: not there yet"),
            (Screen::Servers, Action::Back) => {
                // Without a renderer at hand (a key), the next frame frees the icons.
                if let Some(r) = renderer
                    && let Some(s) = self.servers.take()
                {
                    s.close(r);
                }
                self.screen = Screen::Title;
            }
            (Screen::Servers, Action::Join) => {
                // A LAN game joins under its message as its name, as vanilla's does.
                let target = match self.servers.as_ref().and_then(Servers::selection) {
                    Some(Selected::Saved(_, s)) => Some((s.name.clone(), s.ip.clone())),
                    Some(Selected::Lan(l)) => Some((l.motd.clone(), l.address.clone())),
                    // Enter on the button in the scanning line's place.
                    Some(Selected::Scanning) => {
                        self.look_for_lan(true);
                        None
                    }
                    None => None,
                };
                if let Some((name, ip)) = target {
                    self.start_join(&name, &ip);
                }
            }
            (
                Screen::Form(FormKind::Connecting | FormKind::Playing, ..),
                Action::Cancel | Action::Back,
            ) => self.leave(),
            (Screen::Paused, Action::Back) => self.enter_game(),
            (Screen::Paused, Action::Settings) => {
                self.mods.hub_from_title = false;
                self.open_hub(scale, HubView::Modules);
            }
            (Screen::Paused, Action::GameSettings) => self.open_settings(scale, SettingsOf::Game),
            (Screen::Paused, Action::Cancel) => self.leave(),
            // `PauseScreen.addCustomDialogButtons`: the dialog over the Game Menu.
            (Screen::Paused, Action::CustomDialog) => {
                if let Some((d, _)) = self.dialog_pause_addition() {
                    self.dialog_open(d);
                }
            }
            (Screen::Form(FormKind::CodeOfConduct, ..), Action::Confirm) => {
                if let Some(s) = &self.session {
                    s.answer_code_of_conduct(true);
                }
                self.answered_code_of_conduct(true);
                self.connecting_form(NetStage::Joining);
            }
            (Screen::Form(FormKind::CodeOfConduct, ..), Action::Cancel | Action::Back) => {
                if let Some(s) = &self.session {
                    s.answer_code_of_conduct(false);
                }
                self.answered_code_of_conduct(false);
                self.leave();
            }
            (Screen::Form(FormKind::PackPrompt, ..), Action::Confirm) => {
                self.answer_pack_prompt(true);
            }
            (Screen::Form(FormKind::PackPrompt, ..), Action::Cancel | Action::Back) => {
                self.answer_pack_prompt(false);
            }
            (Screen::Form(FormKind::CodeOfConduct, form, _), Action::Cycle) => {
                if let Some((_, remember)) = &mut self.conduct {
                    *remember = !*remember;
                    form.set_button_label(CYCLE, &self.fonts, &conduct_label(*remember));
                }
            }
            (Screen::Form(FormKind::Died, ..), Action::Confirm) => {
                if self
                    .death
                    .as_ref()
                    .is_some_and(|d| d.ready && !d.respawn_pressed)
                {
                    self.press_respawn();
                    self.death_form();
                }
            }
            // Title Screen: straight out in hardcore, else after asking.
            (Screen::Form(FormKind::Died, ..), Action::Cancel) => match &mut self.death {
                Some(d) if d.ready && d.hardcore => self.leave(),
                Some(d) if d.ready => {
                    d.quit_ready = false;
                    if let Some(s) = &self.session {
                        s.ask_to_quit_after_death();
                    }
                    self.quit_confirm_form();
                }
                _ => {}
            },
            // The bed screen's Leave Bed: it stays until the server wakes the player.
            (Screen::Chat(chat), Action::Confirm) if chat.in_bed() => {
                if let Some(s) = &self.session {
                    s.leave_bed();
                }
            }
            // The death screen doesn't close on Escape.
            (Screen::Form(FormKind::Died, ..), Action::Back) => {}
            // Its buttons, and Escape (as its Respawn), once they work.
            (Screen::Form(FormKind::QuitConfirm, ..), _)
                if !self.death.as_ref().is_some_and(|d| d.quit_ready) => {}
            (Screen::Form(FormKind::QuitConfirm, ..), Action::Confirm) => self.leave(),
            (Screen::Form(FormKind::QuitConfirm, ..), Action::Cancel | Action::Back) => {
                self.respawn_from_quit_confirm();
            }
            (Screen::Form(FormKind::Restrictions, ..), Action::Cycle) => {
                self.restrictions_to_chat_settings(scale);
            }
            (Screen::Form(FormKind::Restrictions, ..), Action::Cancel | Action::Back) => {
                self.restrictions_done();
            }
            (Screen::Form(FormKind::Disconnected, ..), Action::Confirm | Action::Cancel) => {
                self.screen = Screen::Servers;
            }
            (Screen::Servers, Action::DirectConnect) => self.open_form(FormKind::Direct, scale),
            (Screen::Servers, Action::AddServer) => self.open_form(FormKind::Add, scale),
            (Screen::Servers, Action::EditServer) => {
                if let Some((i, _)) = self.servers.as_ref().and_then(Servers::selected) {
                    self.open_form(FormKind::Edit(i), scale);
                }
            }
            (Screen::Servers, Action::DeleteServer) => {
                if let Some((i, _)) = self.servers.as_ref().and_then(Servers::selected) {
                    self.open_form(FormKind::Delete(i), scale);
                }
            }
            (Screen::Servers, Action::LookForLan) => self.look_for_lan(true),
            (Screen::Servers, Action::Refresh) => {
                if let Some(s) = &mut self.servers {
                    s.refresh();
                    s.sync_rows(&self.fonts);
                }
            }
            (Screen::Accounts, Action::Back) => {
                self.accounts_screen = None;
                self.screen = Screen::Title;
            }
            (Screen::Accounts, Action::AddAccount) => {
                self.accounts.sign_in(false);
                self.open_sign_in();
            }
            (Screen::Accounts, Action::UseAccount) => {
                let selected = self
                    .accounts_screen
                    .as_ref()
                    .and_then(AccountsScreen::selected);
                if let Some(i) = selected.filter(|&i| i > 0)
                    && let Some(id) = self.accounts.list().get(i).map(|a| a.id.clone())
                {
                    self.accounts.use_account(&id);
                    // The account moves to the top: the selection follows it.
                    if let Some(a) = &mut self.accounts_screen {
                        a.select(Some(0));
                    }
                    self.sync_accounts();
                }
            }
            (Screen::Accounts, Action::SignOut) => {
                if let Some(i) = self
                    .accounts_screen
                    .as_ref()
                    .and_then(AccountsScreen::selected)
                {
                    self.open_form(FormKind::SignOut(i), scale);
                }
            }
            (Screen::Form(FormKind::SignIn, ..), Action::UseCode) => {
                self.accounts.sign_in(true);
                self.sync_accounts();
            }
            (Screen::Form(FormKind::SignIn, ..), Action::OpenPage) => {
                self.accounts.open_page_again()
            }
            (Screen::Form(FormKind::SignIn, ..), Action::CopyCode) => {
                if let Some(Stage::Device(c)) = &self.stage_shown {
                    clipboard.set(&c.user_code);
                }
            }
            (Screen::Form(_, form, pack), Action::Cycle) => {
                *pack = match pack {
                    PackStatus::Prompt => PackStatus::Enabled,
                    PackStatus::Enabled => PackStatus::Disabled,
                    PackStatus::Disabled => PackStatus::Prompt,
                };
                form.set_button_label(CYCLE, &self.fonts, &pack_label(*pack));
            }
            (
                Screen::Form(
                    FormKind::ModuleText {
                        module,
                        setting,
                        over_world,
                    },
                    form,
                    _,
                ),
                Action::Confirm | Action::Cancel | Action::Back,
            ) => {
                let (module, setting, over_world) = (*module, *setting, *over_world);
                let text = (action == Action::Confirm).then(|| form.field(0).value().to_owned());
                self.mod_text_done(module, setting, over_world, text);
            }
            (
                Screen::Form(
                    FormKind::ProfileText {
                        profile,
                        field,
                        over_world,
                    },
                    form,
                    _,
                ),
                Action::Confirm | Action::Cancel | Action::Back,
            ) => {
                let (profile, field, over_world) = (*profile, *field, *over_world);
                let text = (action == Action::Confirm).then(|| form.field(0).value().to_owned());
                self.profile_text_done(profile, field, over_world, text);
            }
            (Screen::Form(kind, form, pack), Action::Confirm) => {
                let (kind, pack) = (*kind, *pack);
                let value = |i: usize| form.field(i).value().to_owned();
                match kind {
                    FormKind::Add | FormKind::Edit(_) => {
                        let mut name = value(0);
                        if name.is_empty() {
                            name = ruthenium_ui::lang::tr("selectServer.defaultName", DEFAULT_NAME)
                                .into_owned();
                        }
                        let mut e = ServerEntry::new(&name, &value(1));
                        e.pack_status = pack;
                        if let Some(s) = &mut self.servers {
                            match kind {
                                FormKind::Edit(i) => s.edit(i, e),
                                _ => s.add(e),
                            }
                            s.sync_rows(&self.fonts);
                        }
                    }
                    FormKind::Direct => {
                        let ip = value(0);
                        self.settings.settings.last_server = ip.clone();
                        self.mark_settings_changed();
                        if let Some(s) = &mut self.servers {
                            let e = s.direct(&ip);
                            let (name, ip) = (e.name.clone(), e.ip.clone());
                            self.start_join(&name, &ip);
                            return None;
                        }
                    }
                    FormKind::Delete(i) => {
                        if let Some(s) = &mut self.servers {
                            s.delete(i);
                            s.sync_rows(&self.fonts);
                        }
                    }
                    FormKind::SignOut(i) => {
                        if let Some(id) = self.accounts.list().get(i).map(|a| a.id.clone()) {
                            self.accounts.sign_out(&id);
                        }
                        if let Some(a) = &mut self.accounts_screen {
                            a.select(None);
                        }
                    }
                    // Handled above.
                    FormKind::Connecting
                    | FormKind::CodeOfConduct
                    | FormKind::PackPrompt
                    | FormKind::Playing
                    | FormKind::Disconnected
                    | FormKind::Died
                    | FormKind::QuitConfirm
                    | FormKind::Restrictions
                    | FormKind::ModuleText { .. }
                    | FormKind::ProfileText { .. } => {}
                    // Try Again, the same way as before.
                    FormKind::SignIn => {
                        let device =
                            matches!(self.stage_shown, Some(Stage::Failed { device: true, .. }));
                        self.accounts.sign_in(device);
                        self.open_sign_in();
                        return None;
                    }
                }
                self.screen = kind.parent();
                self.sync_accounts();
            }
            (Screen::Form(kind, form, _), Action::Cancel | Action::Back) => {
                let kind = *kind;
                if kind == FormKind::Direct {
                    self.settings.settings.last_server = form.field(0).value().to_owned();
                    self.mark_settings_changed();
                }
                if kind == FormKind::SignIn {
                    self.accounts.cancel_sign_in();
                    self.stage_shown = None;
                }
                self.screen = kind.parent();
                self.sync_accounts();
            }
            (_, other) => eprintln!("[ruthenium] {other:?}: not there yet"),
        }
        None
    }

    /// A key went down or up: the action the client must take, if any.
    pub fn key(
        &mut self,
        scancode: u32,
        down: bool,
        repeat: bool,
        shift: bool,
        shortcut: bool,
        clipboard: &dyn Clipboard,
    ) -> Option<Action> {
        self.scale?;
        if self.key_event(scancode, down, repeat) {
            return None;
        }
        let nav = match scancode {
            SCANCODE_TAB if shift => Some(Key::Previous),
            SCANCODE_TAB => Some(Key::Next),
            _ => None,
        };
        let enter = matches!(scancode, SCANCODE_RETURN | SCANCODE_KP_ENTER);
        let escape = scancode == SCANCODE_ESCAPE && down && !repeat;
        match &self.screen {
            // Escape pauses (`pauseGame`) and closes the Game Menu again.
            Screen::Game if escape => {
                self.pause();
                return None;
            }
            Screen::Game => {
                // Ruthenium Options' key and the HUD editor's, while none of the game's
                // bindings is on them.
                if down
                    && !repeat
                    && self.route.is_none()
                    && self.options_key(scancode)
                    && let Some(scale) = self.scale
                {
                    self.open_hub_over_world(scale);
                    return None;
                }
                if down && !repeat && self.route.is_none() && self.hud_editor_key_is(scancode) {
                    self.open_hud_editor();
                    return None;
                }
                self.game.key(scancode, down, self.session.as_ref());
                // `handleKeybinds`: the Chat key opens the chat, the Command key with a
                // slash typed.
                if down && self.route.is_none() {
                    let key = ruthenium_sim::input::Key::scancode(scancode);
                    let actions: Vec<_> = self.binds().on(key).collect();
                    if actions.contains(&ruthenium_sim::keybinds::Action::Chat) {
                        self.open_chat(ChatMethod::Message);
                    } else if actions.contains(&ruthenium_sim::keybinds::Action::Command) {
                        self.open_chat(ChatMethod::Command);
                    } else if actions.contains(&ruthenium_sim::keybinds::Action::QuickActions) {
                        self.dialog_quick_actions();
                    } else if !repeat
                        && actions.contains(&ruthenium_sim::keybinds::Action::Advancements)
                    {
                        self.advancement_open();
                    }
                }
                return None;
            }
            Screen::Chat(_) => {
                if down {
                    self.chat_key(scancode, shift, shortcut, clipboard);
                }
                return None;
            }
            Screen::GameModeSwitcher(_) => {
                self.game_mode_switcher_screen_key(scancode, down);
                return None;
            }
            Screen::Container => {
                self.container_key(scancode, down, shift, shortcut, clipboard);
                return None;
            }
            Screen::Dialog => {
                if down {
                    self.dialog_key(scancode, shift, shortcut, clipboard);
                }
                return None;
            }
            Screen::Book => {
                if down {
                    self.book_key(scancode, shift, shortcut, clipboard);
                }
                return None;
            }
            Screen::Command => {
                if down {
                    self.command_key(scancode, shift, shortcut, clipboard);
                }
                return None;
            }
            Screen::Advancements => {
                self.advancement_key(scancode, down, repeat);
                return None;
            }
            Screen::HudEditor => {
                self.hud_editor_key(scancode, down, repeat, shift, shortcut);
                return None;
            }
            Screen::Hub => {
                self.hub_key(scancode, down, repeat, nav, shift, shortcut, clipboard);
                return None;
            }
            Screen::Language => {
                self.language_key(scancode, down, repeat, shift, shortcut, clipboard);
                return None;
            }
            Screen::DebugOptions => {
                let mods = (shift, shortcut);
                self.debug_options_screen_key(scancode, down, repeat, mods, clipboard);
                return None;
            }
            Screen::Paused if escape => return self.act(Action::Back, None, clipboard),
            // Ruthenium Options' key opens it over the title too.
            Screen::Title if down && !repeat && self.options_key(scancode) => {
                self.open_hub_from_title(self.scale?);
                return None;
            }
            _ => {}
        }
        let action = match &mut self.screen {
            // Handled above; nothing to press while respawning.
            Screen::Game
            | Screen::Chat(_)
            | Screen::Container
            | Screen::Dialog
            | Screen::Book
            | Screen::Command
            | Screen::Advancements
            | Screen::HudEditor
            | Screen::Hub
            | Screen::Language
            | Screen::DebugOptions
            | Screen::Respawning
            | Screen::GameModeSwitcher(_) => None,
            Screen::Paused => {
                let screen = self.pause.as_mut()?;
                let key = match scancode {
                    SCANCODE_DOWN | SCANCODE_RIGHT => Some(Key::Next),
                    SCANCODE_UP | SCANCODE_LEFT => Some(Key::Previous),
                    SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => {
                        Some(Key::Activate)
                    }
                    _ => nav,
                }?;
                let i = screen.states.key(key, down)?;
                Some(screen.buttons[i].action)
            }
            Screen::Settings => {
                // (A script's keys come without the shortcut flag: Control held counts too.)
                let shortcut = shortcut || self.held_any(&[224, 228]);
                // A question over the packs' lists has every key.
                if self.packs_asking() {
                    self.packs_key(scancode, down, repeat, shift, shortcut, nav, clipboard);
                    return None;
                }
                let packs = self.packs_area().is_some();
                let fonts = &self.fonts;
                let screen = self.settings_screen.as_mut()?;
                // Ctrl+F: the search.
                if scancode == SCANCODE_F && shortcut {
                    if down {
                        screen.find(fonts);
                    }
                    return None;
                }
                // The search field, or a value's box, has the keys.
                if screen.wants_text() {
                    let edit = match scancode {
                        SCANCODE_BACKSPACE => Some(EditKey::Erase),
                        SCANCODE_DELETE => Some(EditKey::Delete),
                        SCANCODE_LEFT => Some(EditKey::Left),
                        SCANCODE_RIGHT => Some(EditKey::Right),
                        SCANCODE_HOME => Some(EditKey::Home),
                        SCANCODE_END => Some(EditKey::End),
                        SCANCODE_A if shortcut => Some(EditKey::SelectAll),
                        SCANCODE_RETURN | SCANCODE_KP_ENTER if !repeat => Some(EditKey::Commit),
                        SCANCODE_ESCAPE if !repeat => Some(EditKey::Cancel),
                        SCANCODE_V if shortcut => {
                            if down && let Some(text) = clipboard.get() {
                                let line = text.lines().next().unwrap_or_default().to_owned();
                                screen.text_input(&line, fonts);
                            }
                            return None;
                        }
                        SCANCODE_DOWN | SCANCODE_TAB if screen.searching() => {
                            if down {
                                screen.into_rows();
                            }
                            return None;
                        }
                        // (Space types a space: its text comes on its own.)
                        SCANCODE_SPACE => return None,
                        _ => None,
                    };
                    if let Some(k) = edit {
                        let e = if down {
                            screen.edit_key(k, (shortcut, shift), fonts)
                        } else {
                            None
                        };
                        if let Some(e) = e {
                            self.settings_event(e);
                        }
                        return None;
                    }
                }
                // The packs' lists have the keys but Page Up and Down (the sections).
                if packs && !matches!(scancode, SCANCODE_PAGE_UP | SCANCODE_PAGE_DOWN) {
                    self.packs_key(scancode, down, repeat, shift, shortcut, nav, clipboard);
                    return None;
                }
                let e = match scancode {
                    SCANCODE_ESCAPE if down && !repeat => Some(SettingsEvent::Done),
                    SCANCODE_DOWN => screen.key(Key::Next, down),
                    SCANCODE_UP => screen.key(Key::Previous, down),
                    SCANCODE_PAGE_UP | SCANCODE_PAGE_DOWN if down => {
                        screen.turn(if scancode == SCANCODE_PAGE_UP { -1 } else { 1 });
                        None
                    }
                    SCANCODE_LEFT | SCANCODE_RIGHT if down => {
                        screen.adjust(if scancode == SCANCODE_LEFT { -1 } else { 1 })
                    }
                    SCANCODE_DELETE | SCANCODE_BACKSPACE if down => screen.reset_focused(),
                    SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => {
                        screen.key(Key::Activate, down)
                    }
                    _ => screen.key(nav?, down),
                };
                self.settings_event(e?);
                return None;
            }
            Screen::Title => {
                let key = match scancode {
                    SCANCODE_DOWN => Some(Key::Next),
                    SCANCODE_UP => Some(Key::Previous),
                    SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => {
                        Some(Key::Activate)
                    }
                    _ => nav,
                }?;
                let i = self.title_states.key(key, down)?;
                self.title.as_ref()?.action(i)
            }
            Screen::Setup => {
                if escape {
                    let ask = self.setup.as_mut()?.escape()?;
                    return self.setup_ask(ask, clipboard);
                }
                let key = match scancode {
                    SCANCODE_DOWN | SCANCODE_RIGHT => Some(Key::Next),
                    SCANCODE_UP | SCANCODE_LEFT => Some(Key::Previous),
                    SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => {
                        Some(Key::Activate)
                    }
                    _ => nav,
                }?;
                let i = self.setup_screen.as_mut()?.states.key(key, down)?;
                return self.setup_press(i, clipboard);
            }
            Screen::Accounts => {
                let screen = self.accounts_screen.as_mut()?;
                match scancode {
                    SCANCODE_ESCAPE if down && !repeat => Some(Action::Back),
                    SCANCODE_DELETE if down && !repeat && screen.selected().is_some() => {
                        Some(Action::SignOut)
                    }
                    SCANCODE_UP | SCANCODE_DOWN if down => {
                        screen
                            .list
                            .move_selection(if scancode == SCANCODE_UP { -1 } else { 1 });
                        screen.states.set_focus(None, false);
                        None
                    }
                    _ if nav.is_some() => {
                        let i = screen.states.key(nav?, down)?;
                        Some(screen.buttons[i].action)
                    }
                    SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => {
                        if screen.states.focus_visible() && screen.states.focused().is_some() {
                            let i = screen.states.key(Key::Activate, down)?;
                            Some(screen.buttons[i].action)
                        } else if enter && down && screen.selected().is_some_and(|i| i > 0) {
                            Some(Action::UseAccount)
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            Screen::Servers => {
                let s = self.servers.as_mut()?;
                // Shift with Up or Down moves the selected server, if it can.
                if down
                    && shift
                    && matches!(scancode, SCANCODE_UP | SCANCODE_DOWN)
                    && s.move_selected(scancode == SCANCODE_UP)
                {
                    s.screen.states.set_focus(None, false);
                    return None;
                }
                let screen = &mut s.screen;
                match scancode {
                    SCANCODE_ESCAPE if down && !repeat => Some(Action::Back),
                    SCANCODE_F5 if down && !repeat => Some(Action::Refresh),
                    SCANCODE_DELETE if down && !repeat && screen.selected().is_some() => {
                        Some(Action::DeleteServer)
                    }
                    SCANCODE_UP | SCANCODE_DOWN if down => {
                        screen.move_selection(if scancode == SCANCODE_UP { -1 } else { 1 });
                        screen.states.set_focus(None, false);
                        None
                    }
                    _ if nav.is_some() => {
                        let i = screen.states.key(nav?, down)?;
                        Some(screen.buttons[i].action)
                    }
                    SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => {
                        if screen.states.focus_visible() && screen.states.focused().is_some() {
                            let i = screen.states.key(Key::Activate, down)?;
                            Some(screen.buttons[i].action)
                        } else if enter && down && screen.selected().is_some() {
                            Some(Action::Join)
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            Screen::Form(kind, form, _) => {
                let nf = form.field_count();
                let in_field = form.focused_field().is_some();
                match scancode {
                    // (`shouldCloseOnEsc` is false for `CodeOfConductScreen`,
                    // `ConnectScreen`, `ServerReconfigScreen` and `LevelLoadingScreen`: they
                    // can come up under a key meant for the screen before, and Cancel leaves
                    // the server.)
                    SCANCODE_ESCAPE
                        if down
                            && !repeat
                            && !matches!(
                                kind,
                                FormKind::CodeOfConduct | FormKind::Connecting | FormKind::Playing
                            ) =>
                    {
                        Some(Action::Cancel)
                    }
                    // A message too long for the window scrolls; an arrow at the end it
                    // goes to moves the focus instead.
                    SCANCODE_UP | SCANCODE_DOWN | SCANCODE_PAGE_UP | SCANCODE_PAGE_DOWN
                    | SCANCODE_HOME | SCANCODE_END
                        if down && !in_field && form.message_scrolls() =>
                    {
                        let key = match scancode {
                            SCANCODE_UP => ScrollKey::Up,
                            SCANCODE_DOWN => ScrollKey::Down,
                            SCANCODE_PAGE_UP => ScrollKey::PageUp,
                            SCANCODE_PAGE_DOWN => ScrollKey::PageDown,
                            SCANCODE_HOME => ScrollKey::Home,
                            _ => ScrollKey::End,
                        };
                        if form.scroll_key(key) || !matches!(key, ScrollKey::Up | ScrollKey::Down) {
                            return None;
                        }
                        let step = if key == ScrollKey::Up {
                            Key::Previous
                        } else {
                            Key::Next
                        };
                        let i = form.states.key(step, down)?;
                        Some(form.buttons[i.checked_sub(nf)?].action)
                    }
                    _ if nav.is_some()
                        || (matches!(scancode, SCANCODE_UP | SCANCODE_DOWN) && down) =>
                    {
                        let key = nav.unwrap_or(if scancode == SCANCODE_UP {
                            Key::Previous
                        } else {
                            Key::Next
                        });
                        let i = form.states.key(key, down)?;
                        Some(form.buttons[i.checked_sub(nf)?].action)
                    }
                    _ if enter && in_field => {
                        let confirm = form
                            .spec
                            .buttons
                            .iter()
                            .position(|b| b.action == Action::Confirm)?;
                        (down && !repeat && form.button_enabled(confirm)).then_some(Action::Confirm)
                    }
                    SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE
                        if !in_field && !repeat =>
                    {
                        let i = form.states.key(Key::Activate, down)?;
                        Some(form.buttons[i.checked_sub(nf)?].action)
                    }
                    _ if in_field && down => {
                        let fonts = &self.fonts;
                        match scancode {
                            SCANCODE_BACKSPACE => form.edit(fonts, |f| f.backspace(shortcut)),
                            SCANCODE_DELETE => form.edit(fonts, |f| f.delete(shortcut)),
                            SCANCODE_LEFT => form.edit(fonts, |f| f.step(false, shortcut, shift)),
                            SCANCODE_RIGHT => form.edit(fonts, |f| f.step(true, shortcut, shift)),
                            SCANCODE_HOME => form.edit(fonts, |f| f.home(shift)),
                            SCANCODE_END => form.edit(fonts, |f| f.end(shift)),
                            SCANCODE_A if shortcut => form.edit(fonts, |f| f.select_all()),
                            SCANCODE_C | SCANCODE_X if shortcut => {
                                let i = form.focused_field()?;
                                let sel = form.field(i).selected_text().to_owned();
                                if !sel.is_empty() {
                                    clipboard.set(&sel);
                                    if scancode == SCANCODE_X {
                                        form.edit(fonts, |f| f.insert(""));
                                    }
                                }
                            }
                            SCANCODE_V if shortcut => {
                                if let Some(clip) = clipboard.get() {
                                    form.edit(fonts, |f| f.insert(&clip));
                                }
                            }
                            _ => {}
                        }
                        None
                    }
                    _ => None,
                }
            }
        };
        self.validate_form();
        self.act(action?, None, clipboard)
    }

    /// Typed text, for the focused field.
    pub fn text_input(&mut self, text: &str) {
        if let Screen::Form(_, form, _) = &mut self.screen {
            form.edit(&self.fonts, |f| f.insert(text));
        }
        self.chat_suggest(|chat, ctx, _| chat.type_text(text, ctx));
        if matches!(self.screen, Screen::Container) {
            self.container_text(text);
        }
        if matches!(self.screen, Screen::Dialog) {
            self.dialog_text(text);
        }
        if matches!(self.screen, Screen::Book) {
            self.book_text(text);
        }
        if matches!(self.screen, Screen::Command) {
            self.command_text(text);
        }
        if matches!(self.screen, Screen::Hub) {
            self.hub_text(text);
        }
        if self.packs_wants_text() {
            self.packs_text(text);
        } else if matches!(self.screen, Screen::Settings)
            && let Some(s) = &mut self.settings_screen
        {
            s.text_input(text, &self.fonts);
        }
        if matches!(self.screen, Screen::Language) {
            self.language_text(text);
        }
        if matches!(self.screen, Screen::DebugOptions) {
            self.debug_options_text(text);
        }
        if matches!(self.screen, Screen::HudEditor) {
            self.hud_editor_text(text);
        }
        self.validate_form();
    }

    /// The wheel turned `notches` (positive: up); `raw` is SDL's `(x, y)` as it came.
    pub fn wheel(&mut self, notches: f32, raw: (f32, f32)) {
        // A form's message that is longer than it shows (the pack prompt) scrolls.
        if let Screen::Form(_, form, _) = &mut self.screen {
            form.wheel(notches);
        }
        // What reaches vanilla's screens and the hotbar is scaled by the wheel options
        // (`MouseHandler.onScroll`); Ruthenium's own menus take the wheel as it is.
        let o = &self.settings.settings;
        let scaled = |v: f32| {
            ruthenium_sim::input::scaled_scroll(
                f64::from(v),
                o.discrete_scroll,
                o.wheel_sensitivity,
            )
        };
        let (x, y, chat_notches) = (scaled(raw.0), scaled(raw.1), scaled(notches) as f32);
        // (Shift held: one line a notch.)
        let held = self.keys.physical();
        let pointer = self
            .gui_pointer()
            .map(|p| (p.x.floor() as i32, p.y.floor() as i32));
        if let Screen::Chat(chat) = &mut self.screen {
            let shift = [225, 229]
                .into_iter()
                .any(|k| held.contains(&ruthenium_sim::input::Key::scancode(k)));
            chat.wheel(chat_notches, shift, pointer);
        }
        match (&self.screen, &mut self.servers, &mut self.accounts_screen) {
            (Screen::Game, ..) => {
                if !self.zoom_wheel(notches) {
                    self.game.wheel(x, y, self.session.as_ref());
                }
            }
            (Screen::Container, ..) => self.container_wheel(y),
            (Screen::Advancements, ..) => self.advancement_wheel(y),
            // A dialog is one of vanilla's screens: the wheel options scale it too.
            (Screen::Dialog, ..) => self.dialog_wheel(chat_notches),
            (Screen::Command, ..) => self.command_wheel(f64::from(chat_notches)),
            (Screen::HudEditor, ..) => self.hud_editor_wheel(notches),
            (Screen::Hub, ..) => self.hub_wheel(notches, raw.0),
            (Screen::Language, ..) => self.language_wheel(notches),
            (Screen::DebugOptions, ..) => self.debug_options_wheel(notches),
            (Screen::Servers, Some(s), _) => s.screen.wheel(notches),
            (Screen::Accounts, _, Some(a)) => a.list.wheel(notches),
            (Screen::Settings, ..) => {
                if self.packs_area().is_some() {
                    self.packs_wheel(notches);
                } else if let Some(s) = &mut self.settings_screen {
                    s.wheel(notches);
                }
            }
            _ => {}
        }
    }

    /// Another mouse button (SDL's numbering) went down or up: in the world, the right
    /// one uses items.
    pub fn other_mouse_button(&mut self, button: u8, down: bool) {
        if self.button_event(button, down) {
            return;
        }
        if matches!(self.screen, Screen::Game) {
            self.game.mouse_button(button, down, self.session.as_ref());
        }
        if matches!(self.screen, Screen::HudEditor)
            && let Some((ux, uy)) = self.hud_editor_pointer()
        {
            let shift = self.shift_held();
            self.hud_editor_button(button, down, ux, uy, shift);
        }
        if matches!(self.screen, Screen::Hub) {
            self.hub_other_button();
        }
        if matches!(self.screen, Screen::Container) {
            self.container_button(button, down);
        }
        if matches!(self.screen, Screen::Dialog) {
            let shift = self.shift_held();
            self.dialog_button(button, down, shift);
        }
        if matches!(self.screen, Screen::Book) {
            let shift = self.shift_held();
            self.book_button(button, down, shift);
        }
        if matches!(self.screen, Screen::Command) {
            let shift = self.shift_held();
            self.command_button(button, down, shift);
        }
        if matches!(self.screen, Screen::Advancements) {
            let shift = self.shift_held();
            self.advancement_button(button, down, shift);
        }
    }

    /// The left mouse button went down or up at `(x, y)` (window coordinates): the action
    /// the client must take, if any (buttons act on release).
    #[allow(clippy::too_many_arguments)]
    pub fn mouse_button(
        &mut self,
        down: bool,
        x: f32,
        y: f32,
        shift: bool,
        pixel_size: (u32, u32),
        window_size: (u32, u32),
        renderer: &mut Renderer,
        clipboard: &dyn Clipboard,
    ) -> Option<Action> {
        self.mouse = Some((x, y));
        if self.button_event(1, down) {
            return None;
        }
        if matches!(self.screen, Screen::Dialog) {
            self.dialog_button(1, down, shift);
            return None;
        }
        if matches!(self.screen, Screen::Book) {
            self.book_button(1, down, shift);
            return None;
        }
        if matches!(self.screen, Screen::Command) {
            self.command_button(1, down, shift);
            return None;
        }
        if matches!(self.screen, Screen::Advancements) {
            self.advancement_button(1, down, shift);
            return None;
        }
        // `ChatScreen.mouseClicked`: the suggestions' list first, then the chat's text and
        // the edit box.
        if down
            && matches!(self.screen, Screen::Chat(_))
            && let Some(p) = self.gui_pointer()
        {
            let now = Instant::now();
            let at = (p.x.floor() as i32, p.y.floor() as i32);
            if self.chat_suggest(|chat, ctx, _| chat.click(at, ctx)) == Some(true) {
                self.chat_click_taken(now);
                return None;
            }
            if self.chat_click((p.x, p.y), shift, now) {
                return None;
            }
        }
        if !down && let Screen::Chat(chat) = &mut self.screen {
            chat.chat_click_release();
        }
        let scale = self.layout(pixel_size);
        let (ux, uy) = scale.from_window(x, y, window_size, pixel_size);
        let time = self.started.elapsed().as_secs_f64();
        let action = match &mut self.screen {
            Screen::Game => {
                self.game.mouse_button(1, down, self.session.as_ref());
                None
            }
            Screen::HudEditor => {
                self.hud_editor_button(1, down, ux, uy, shift);
                None
            }
            Screen::Hub => {
                self.hub_button(down, ux, uy);
                None
            }
            Screen::Language => {
                self.language_button(down, ux, uy);
                None
            }
            Screen::DebugOptions => {
                self.debug_options_button(down, ux, uy, shift);
                None
            }
            Screen::Dialog | Screen::Book | Screen::Command | Screen::Advancements => None,
            // The bed screen's Leave Bed.
            Screen::Chat(chat) if chat.in_bed() => {
                let b = self.bed_button.as_mut()?;
                let hit = b.hit(ux, uy);
                if down {
                    b.states.mouse_down(hit);
                    None
                } else {
                    b.states.mouse_up(hit).map(|_| b.button.action)
                }
            }
            Screen::Chat(_) | Screen::Respawning | Screen::GameModeSwitcher(_) => None,
            Screen::Container => {
                self.container_button(1, down);
                None
            }
            Screen::Paused => {
                let screen = self.pause.as_mut()?;
                let hit = screen.hit(ux, uy);
                if down {
                    screen.states.mouse_down(hit);
                    None
                } else {
                    let i = screen.states.mouse_up(hit)?;
                    Some(screen.buttons[i].action)
                }
            }
            Screen::Settings => {
                // The packs' lists: a press on them (or a question over them), and its
                // release; the window's search field lets go of the keys.
                if let Some(area) = self.packs_area() {
                    let theirs = if down {
                        self.packs_asking() || area.contains(ux, uy)
                    } else {
                        self.packs.pressed
                    };
                    if theirs {
                        self.packs.pressed = down;
                        if let Some(s) = &mut self.settings_screen {
                            s.leave_field();
                        }
                        self.packs_button(down, ux, uy);
                        return None;
                    }
                }
                let shift = self.held_any(&[225, 229]);
                let fonts = &self.fonts;
                let screen = self.settings_screen.as_mut()?;
                let e = if down {
                    screen.mouse_down(ux, uy, shift)
                } else {
                    screen.mouse_up(ux, uy, fonts)
                };
                let e = e?;
                if !down {
                    self.clicks += 1;
                }
                self.settings_event(e);
                return None;
            }
            Screen::Title => {
                let title = self.title.as_ref()?;
                let hit = title.hit(ux, uy);
                if down {
                    self.title_states.mouse_down(hit);
                    None
                } else {
                    let i = self.title_states.mouse_up(hit)?;
                    title.action(i)
                }
            }
            Screen::Setup => {
                let screen = self.setup_screen.as_mut()?;
                let hit = screen.hit(ux, uy);
                if down {
                    screen.states.mouse_down(hit);
                    return None;
                }
                let i = screen.states.mouse_up(hit)?;
                self.clicks += 1;
                return self.setup_press(i, clipboard);
            }
            Screen::Accounts => {
                let screen = self.accounts_screen.as_mut()?;
                let hit = screen.hit_button(ux, uy);
                if down {
                    screen.states.mouse_down(hit);
                    let double = hit.is_none() && screen.list.click_row(ux, uy, time);
                    // A double click on another account switches to it.
                    (double && screen.selected().is_some_and(|i| i > 0))
                        .then_some(Action::UseAccount)
                } else {
                    let i = screen.states.mouse_up(hit)?;
                    Some(screen.buttons[i].action)
                }
            }
            Screen::Servers => {
                let s = self.servers.as_mut()?;
                let screen = &mut s.screen;
                let hit = screen.hit_button(ux, uy);
                if down {
                    screen.states.mouse_down(hit);
                    // A saved server's icon: join, or move it (on the press, as vanilla's
                    // `mouseClicked`), selecting it.
                    let icon = if hit.is_some() {
                        None
                    } else {
                        screen.icon_hit(ux, uy)
                    };
                    match icon {
                        Some(IconHit::Join(i)) => {
                            screen.select(Some(i));
                            Some(Action::Join)
                        }
                        Some(IconHit::Up(i)) => {
                            s.swap(i, i - 1);
                            None
                        }
                        Some(IconHit::Down(i)) => {
                            s.swap(i, i + 1);
                            None
                        }
                        None if hit.is_none() && screen.hit_look(ux, uy) => {
                            screen.click_row(ux, uy, time);
                            Some(Action::LookForLan)
                        }
                        None => (hit.is_none() && screen.click_row(ux, uy, time))
                            .then_some(Action::Join),
                    }
                } else {
                    let i = screen.states.mouse_up(hit)?;
                    Some(screen.buttons[i].action)
                }
            }
            Screen::Form(_, form, _) => {
                if down {
                    form.mouse_down(ux, uy, shift);
                    None
                } else {
                    form.mouse_up(ux, uy)
                }
            }
        };
        let action = action?;
        if !down {
            self.clicks += 1;
        }
        self.act(action, Some(renderer), clipboard)
    }

    /// Takes newly loaded faces, frees the ones no account needs any more, and uploads
    /// the waiting ones; a replaced texture is destroyed. In a world, where no menu shows
    /// a face, none is on the GPU.
    fn upload_faces(&mut self, renderer: &mut Renderer, in_world: bool) {
        let rev = self.accounts.revision();
        if self.faces_revision != Some(rev) {
            self.faces_revision = Some(rev);
            let free = |f: FaceTexture, renderer: &mut Renderer| {
                if let FaceTexture::Ready(t, _) = f {
                    renderer.destroy_texture(t);
                }
            };
            for (skin, face) in self.accounts.take_faces() {
                let next = match face {
                    Some(f) => {
                        self.faces_pending = true;
                        FaceTexture::Pending(f)
                    }
                    None => FaceTexture::None,
                };
                match self.faces.iter_mut().find(|(k, _)| *k == skin) {
                    Some((_, f)) => free(std::mem::replace(f, next), renderer),
                    None => self.faces.push((skin, next)),
                }
            }
            if !self.faces.is_empty() {
                let keys = self.accounts.face_keys();
                for (_, f) in self.faces.extract_if(.., |(k, _)| !keys.contains(k)) {
                    free(f, renderer);
                }
            }
        }
        if in_world {
            for (_, f) in &mut self.faces {
                if let Some(t) = f.rest() {
                    renderer.destroy_texture(t);
                    self.faces_pending = true;
                }
            }
            return;
        }
        if !self.faces_pending {
            return;
        }
        let mut any_pending = false;
        for (_, f) in &mut self.faces {
            let FaceTexture::Pending(face) = f else {
                continue;
            };
            let desc = TextureDesc {
                mip_levels: face.levels.len() as u32,
                ..TextureDesc::rgba8(face.size, face.size)
            };
            let levels: Vec<&[u8]> = face.levels.iter().map(Vec::as_slice).collect();
            match renderer.create_texture(desc, &levels, Arrival::NextFrame) {
                Ok(t) => {
                    if let FaceTexture::Pending(face) = std::mem::take(f) {
                        *f = FaceTexture::Ready(t, face);
                    }
                }
                // No room this frame: the rest wait too.
                Err(e) if e.try_again() => {
                    any_pending = true;
                    break;
                }
                Err(e) => {
                    eprintln!("[ruthenium] no player face: upload: {e}");
                    *f = FaceTexture::None;
                }
            }
        }
        self.faces_pending = any_pending;
    }

    /// Moves the menus' textures along: picks them up when prepared, then uploads them.
    /// Returns the window icon once, when it is ready.
    fn advance(&mut self, renderer: &mut Renderer) -> Option<Vec<u8>> {
        let mut icon = None;
        self.atlas = match std::mem::replace(&mut self.atlas, Atlas::Failed) {
            Atlas::Building(h) if !h.is_finished() => Atlas::Building(h),
            Atlas::Building(h) => match h.join() {
                Ok(p) => {
                    eprintln!(
                        "[ruthenium] menu assets: {} glyphs of Nunito and the logo in {:.0} ms",
                        p.atlas.len(),
                        p.ms
                    );
                    icon = Some(p.icon);
                    Atlas::Upload {
                        atlas: p.atlas,
                        logo: p.logo,
                        symbols: p.symbols,
                        atlas_texture: None,
                        logo_texture: None,
                        symbols_texture: None,
                    }
                }
                Err(_) => {
                    eprintln!("[ruthenium] no menu text or logo: their thread panicked");
                    Atlas::Failed
                }
            },
            Atlas::Upload {
                mut atlas,
                logo,
                symbols,
                mut atlas_texture,
                mut logo_texture,
                mut symbols_texture,
            } => {
                let mut failed = false;
                if atlas_texture.is_none() {
                    let desc = TextureDesc::rgba8(atlas.size, atlas.size);
                    match renderer.create_texture(desc, &[&atlas.pixels], Arrival::Background) {
                        Ok(t) => atlas_texture = Some(t),
                        Err(e) if e.try_again() => {}
                        Err(e) => {
                            eprintln!("[ruthenium] no menu text: glyph atlas upload: {e}");
                            failed = true;
                        }
                    }
                }
                if logo_texture.is_none() && !failed {
                    let desc = TextureDesc {
                        mip_levels: logo.levels.len() as u32,
                        ..TextureDesc::rgba8(logo.size, logo.size)
                    };
                    let levels: Vec<&[u8]> = logo.levels.iter().map(Vec::as_slice).collect();
                    match renderer.create_texture(desc, &levels, Arrival::Background) {
                        Ok(t) => logo_texture = Some(t),
                        Err(e) if e.try_again() => {}
                        Err(e) => {
                            eprintln!("[ruthenium] no logo: upload: {e}");
                            failed = true;
                        }
                    }
                }
                if symbols_texture.is_none() && !failed {
                    let desc = TextureDesc {
                        mip_levels: symbols.levels.len() as u32,
                        ..TextureDesc::rgba8(symbols.size, symbols.size)
                    };
                    let levels: Vec<&[u8]> = symbols.levels.iter().map(Vec::as_slice).collect();
                    match renderer.create_texture(desc, &levels, Arrival::Background) {
                        Ok(t) => symbols_texture = Some(t),
                        Err(e) if e.try_again() => {}
                        Err(e) => {
                            eprintln!("[ruthenium] no symbols: upload: {e}");
                            failed = true;
                        }
                    }
                }
                match (atlas_texture, logo_texture, symbols_texture) {
                    _ if failed => {
                        // (Those made before the one that failed.)
                        let made = [atlas_texture, logo_texture, symbols_texture];
                        for t in made.into_iter().flatten() {
                            renderer.destroy_texture(t);
                        }
                        Atlas::Failed
                    }
                    (Some(texture), Some(logo), Some(symbols)) => {
                        atlas.drop_pixels();
                        Atlas::Ready {
                            atlas,
                            texture,
                            logo,
                            symbols,
                        }
                    }
                    _ => Atlas::Upload {
                        atlas,
                        logo,
                        symbols,
                        atlas_texture,
                        logo_texture,
                        symbols_texture,
                    },
                }
            }
            other => other,
        };
        self.advance_glyphs(renderer);
        icon
    }

    /// Moves glyphs on their way into the atlas along; swaps the grown atlas in once the
    /// GPU has its texture.
    fn advance_glyphs(&mut self, renderer: &mut Renderer) {
        let Atlas::Ready { atlas, texture, .. } = &mut self.atlas else {
            return;
        };
        self.atlas_work = match std::mem::take(&mut self.atlas_work) {
            AtlasWork::Rendering(h) if h.is_finished() => match h.join() {
                Ok(rendered) => match atlas.insert_patches(rendered) {
                    Ok(patches) if patches.is_empty() => AtlasWork::Idle,
                    Ok(patches) => AtlasWork::Patching(patches),
                    Err(all_keys) => {
                        let next_size = (atlas.size * 2).min(atlas.max_size());
                        match std::thread::Builder::new().name("glyph-grow".into()).spawn(
                            move || {
                                let fonts = Fonts::new(&WEIGHTS);
                                let mut fresh = GlyphAtlas::new(next_size);
                                fresh.add_many(&fonts, &all_keys);
                                fresh
                            },
                        ) {
                            Ok(h) => AtlasWork::Growing(h),
                            Err(_) => AtlasWork::Idle,
                        }
                    }
                },
                Err(_) => {
                    eprintln!("[ruthenium] the glyph thread panicked; some text is left out");
                    AtlasWork::Idle
                }
            },
            AtlasWork::Patching(patches) => {
                let regions: Vec<(ruthenium_gpu::ImageRegion, &[u8])> = patches
                    .iter()
                    .map(|p| {
                        (
                            ruthenium_gpu::ImageRegion {
                                x: p.x,
                                y: p.y,
                                width: p.w,
                                height: p.h,
                                mip: 0,
                            },
                            p.rgba.as_slice(),
                        )
                    })
                    .collect();
                match renderer.update_texture_regions(*texture, &regions) {
                    Ok(()) => AtlasWork::Idle,
                    Err(e) if e.try_again() => AtlasWork::Patching(patches),
                    Err(e) => {
                        eprintln!("[ruthenium] glyph atlas patch: {e}");
                        AtlasWork::Idle
                    }
                }
            }
            AtlasWork::Growing(h) if h.is_finished() => match h.join() {
                Ok(next) => AtlasWork::Uploading(next, None),
                Err(_) => AtlasWork::Idle,
            },
            AtlasWork::Uploading(next, None) => {
                let desc = TextureDesc::rgba8(next.size, next.size);
                match renderer.create_texture(desc, &[&next.pixels], Arrival::Background) {
                    Ok(t) => AtlasWork::Uploading(next, Some(t)),
                    Err(e) if e.try_again() => AtlasWork::Uploading(next, None),
                    Err(e) => {
                        eprintln!("[ruthenium] glyph atlas upload: {e}");
                        AtlasWork::Idle
                    }
                }
            }
            AtlasWork::Uploading(mut next, Some(t)) if renderer.texture_ready(t) => {
                renderer.destroy_texture(std::mem::replace(texture, t));
                next.drop_pixels();
                *atlas = next;
                AtlasWork::Idle
            }
            other => other,
        };
    }

    /// Starts rendering the glyphs text drew without (the atlas didn't have them yet).
    fn take_in_glyphs(&mut self, missing: Vec<(FaceId, u16)>) {
        if missing.is_empty()
            || !matches!(self.atlas_work, AtlasWork::Idle)
            || !matches!(self.atlas, Atlas::Ready { .. })
        {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("menu-glyphs".into())
            .spawn(move || Rendered::new(&Fonts::new(&WEIGHTS), &missing));
        match spawned {
            Ok(h) => self.atlas_work = AtlasWork::Rendering(h),
            Err(e) => eprintln!("[ruthenium] no thread for new glyphs: {e}"),
        }
    }

    /// This frame's GUI, reusing a caller-captured `now` timestamp.
    /// `icon` receives the window icon (`ICON_SIZE` square RGBA) the frame it is ready.
    pub fn frame_at(
        &mut self,
        renderer: &mut Renderer,
        pixel_size: (u32, u32),
        window_size: (u32, u32),
        now: Instant,
        icon: impl FnOnce(&[u8]),
    ) -> GuiFrame<'_> {
        if let Some(rgba) = self.advance(renderer) {
            icon(&rgba);
        }
        let dt = self.last_frame.map_or(0.0, |t| {
            now.saturating_duration_since(t).as_secs_f32().min(MAX_STEP)
        });
        self.last_frame = Some(now);
        let language_pending = self.language_frame();
        let scale = self.layout(pixel_size);
        self.poll_session();
        self.check_pack_prompt();
        let now_playing = self.now_playing_frame(now);
        // The chat screen, as the HUD draws it: skip cloning/querying when chat is closed.
        if matches!(self.screen, Screen::Chat(_)) {
            if let (Screen::Chat(chat), Some(shown)) =
                (&mut self.screen, renderer.take_chat_shown())
            {
                chat.shown(shown);
            }
            self.chat_suggest_frame();
            self.chat_click_frame();
            if let Screen::Chat(chat) = &self.screen {
                renderer.set_chat_input(Some(chat.input(now)));
            }
            self.chat_input_shown = true;
        } else if self.chat_input_shown {
            renderer.set_chat_input(None);
            self.chat_input_shown = false;
        }
        self.container_frame(renderer, pixel_size, window_size);
        let scene_frame = self.cached_scene_frame();
        let in_world = scene_frame.is_some() && !self.leaving;
        self.game_mode_switcher_frame(renderer, scene_frame.as_deref());
        self.debug_screen_frame(renderer, scene_frame.as_deref(), pixel_size, window_size);
        self.dialog_frame(renderer, pixel_size);
        self.advancement_frame(renderer, pixel_size, now);
        self.mods_frame(renderer, pixel_size, window_size, scene_frame, now);
        let hud_key = self.hud_options_key();
        if self.hud_options_cache.is_none_or(|(k, _)| k != hud_key) {
            self.hud_options_cache = Some((hud_key, self.compute_hud_options()));
        }
        self.name_keys_once_lang_loads();
        self.sync_world(renderer);
        if self.debug_pauses_on_focus_loss() {
            self.pause();
        }
        if matches!(self.screen, Screen::Game)
            && renderer.world_ready()
            && let Some(shown) = self.shown_menu
        {
            self.pause();
            match shown {
                ShownMenu::Coming(_) => {}
                ShownMenu::RutheniumOptions(view) => {
                    self.mods.hub_from_title = false;
                    self.open_hub(scale, view);
                }
                ShownMenu::GameOptions(page) => {
                    self.open_settings(scale, SettingsOf::Game);
                    if let Some(s) = &mut self.settings_screen {
                        s.turn_to(page);
                    }
                }
            }
        }
        let pointer = self
            .mouse
            .map(|(x, y)| scale.from_window(x, y, window_size, pixel_size));
        self.packs_frame(renderer, pointer, dt);
        if let Some(s) = self.servers_follow(in_world, scale) {
            s.close(renderer);
        }
        if let Some(s) = &mut self.servers {
            s.poll();
            s.prepare(renderer, &self.fonts);
        }
        if let Some((title, message)) = self.software_gpu_toast.take() {
            self.system_toast(SystemToastId::SoftwareGpu, title, Some(&message));
        }
        if let Some(trouble) = self.settings.take_trouble() {
            let (title, message) = trouble.told("Settings", "client.toml");
            self.system_toast(SystemToastId::SettingsFile, &title, Some(&message));
        }
        if let Some((title, message)) = self.mods.take_trouble() {
            self.system_toast(SystemToastId::HudFile, &title, Some(&message));
        }
        if let Some(removed) = self.installed_toast.take() {
            let message = if removed {
                "The downloaded file was removed."
            } else {
                "The downloaded file can be deleted."
            };
            self.system_toast(
                SystemToastId::Installed,
                "Ruthenium is installed",
                Some(message),
            );
        }
        self.sync_accounts();
        self.upload_faces(renderer, in_world);
        self.apply_motion();
        let dragging = self
            .settings_screen
            .as_ref()
            .is_some_and(OptionsWindow::dragging);
        if !dragging
            && self
                .settings_changed
                .is_some_and(|t| t.elapsed() >= SAVE_AFTER)
        {
            self.save_settings();
        }
        if matches!(self.screen, Screen::Hub) {
            self.refresh_open_preview();
        }
        let face_of = |skin: Option<&String>| {
            self.faces
                .iter()
                .find(|(k, _)| k.as_ref() == skin)
                .and_then(|(_, f)| match f {
                    FaceTexture::Ready(t, _) if renderer.texture_ready(*t) => Some(t.index()),
                    _ => None,
                })
        };
        let (atlas, texture, logo, symbols) = match &self.atlas {
            Atlas::Ready {
                atlas,
                texture,
                logo,
                symbols,
            } if renderer.texture_ready(*texture) && renderer.texture_ready(*logo) => (
                Some(atlas),
                texture.index(),
                Some(logo.index()),
                // (The slabs come without their symbols until those have arrived.)
                renderer.texture_ready(*symbols).then(|| symbols.index()),
            ),
            _ => (None, 0, None, None),
        };
        self.shapes.clear();
        self.text.clear();
        // Only the backdrop until the text and the logo can be drawn too, and (for a
        // moment at start-up) the game's language is read.
        if (atlas.is_none() && !matches!(self.atlas, Atlas::Failed)) || language_pending {
            return GuiFrame::default();
        }
        if self.appear.value < 1.0 {
            self.appear.step(1.0, dt, APPEAR_TAU, APPEAR_TAU);
        }
        let time = now.saturating_duration_since(self.started).as_secs_f64();
        if self.session.is_none() {
            self.transition.end();
        }
        let options = matches!(
            self.screen,
            Screen::Settings | Screen::Hub | Screen::Language | Screen::DebugOptions
        );
        if self.transition.shows() || self.game_menu_open() || self.death_veiled() {
            self.transition
                .step(self.game_menu_open() || self.death_veiled(), options, dt);
        }
        if let Some(ShownMenu::Coming(share)) = self.shown_menu {
            self.transition = MenuTransition::at(share);
        }
        if !self.transition.shows() && !self.game_menu_open() {
            self.pause = None;
        }
        let mut settings_ev = None;
        let mut hub_ev = None;
        let mut hud_editor_ev = None;
        // The bed screen's Leave Bed, over the chat, where vanilla's is at the HUD's scale.
        let bed = matches!(&self.screen, Screen::Chat(c) if c.in_bed());
        if bed {
            let b = self
                .bed_button
                .get_or_insert_with(|| BedScreen::new(scale, &self.fonts));
            let gui = self.settings.settings.game.gui_scale;
            let unicode = self.settings.settings.force_unicode_font;
            b.place(Some(GuiScale::new(
                pixel_size.0,
                pixel_size.1,
                gui,
                unicode,
            )));
            let hit = pointer.and_then(|(x, y)| b.hit(x, y));
            b.states.hover(hit);
            b.states.update(dt);
        }
        let mut setup_finished = false;
        match &mut self.screen {
            Screen::Setup => {
                if let Some(setup) = &mut self.setup {
                    setup.poll(now);
                    let screen = self.setup_screen.get_or_insert_with(|| {
                        let logo = self.title.as_ref().map_or(
                            ruthenium_ui::modern::Rect {
                                x: 0.5 * scale.width,
                                y: 0.3 * scale.height,
                                w: 0.0,
                                h: 0.0,
                            },
                            |t| t.logo,
                        );
                        let mut s = SetupScreen::new(scale, &self.fonts, logo);
                        s.set_reduce_motion(self.settings.settings.reduce_motion);
                        s.jump_fill(setup.fill());
                        s
                    });
                    screen.show(&self.fonts, &setup.view());
                    let account = setup.shows_account().then(|| chip(self.accounts.status()));
                    screen.set_account(&self.fonts, account.as_deref());
                    screen.set_fill(setup.fill());
                    let hit = pointer.and_then(|(x, y)| screen.hit(x, y));
                    screen.states.hover(hit);
                    screen.update(dt);
                    let face = face_of(self.accounts.list().first().and_then(|a| a.skin.as_ref()));
                    screen.draw(&mut self.shapes, &mut self.text, atlas, logo, face);
                    setup_finished = setup.finished(now) && screen.fill() >= 0.999;
                }
            }
            // The Game Menu on its way out: nothing of it is there to be clicked.
            Screen::Game if self.transition.menu_shows() && self.pause.is_some() => {
                if let Some(p) = &mut self.pause {
                    p.states.update(dt);
                    p.draw(&mut self.shapes, &mut self.text, atlas, logo);
                }
            }
            // Only the veil, going; the game mode switcher is the HUD's.
            Screen::Respawning | Screen::GameModeSwitcher(_) => {}
            Screen::HudEditor => {
                hud_editor_ev = self.mods.draw_hud_editor(
                    pointer,
                    dt,
                    (atlas, &self.fonts),
                    symbols,
                    &mut self.shapes,
                    &mut self.text,
                );
            }
            Screen::Language => {
                if let Some(ui) = &mut self.language_screen {
                    ui.pointer(pointer);
                    ui.update(dt);
                    ui.draw(&mut self.shapes, &mut self.text, atlas);
                }
            }
            Screen::DebugOptions => {
                if let Some(ui) = &mut self.debug_options {
                    ui.pointer(pointer);
                    ui.update(dt);
                    ui.draw(&mut self.shapes, &mut self.text, atlas);
                }
            }
            Screen::Hub => {
                hub_ev = self.mods.draw_hub(
                    pointer,
                    dt,
                    (atlas, &self.fonts),
                    (logo, symbols),
                    &mut self.shapes,
                    &mut self.text,
                );
            }
            Screen::Paused => {
                if let Some(p) = &mut self.pause {
                    let hit = pointer.and_then(|(x, y)| p.hit(x, y));
                    p.states.hover(hit);
                    p.states.update(dt);
                    p.draw(&mut self.shapes, &mut self.text, atlas, logo);
                }
            }
            Screen::Game
            | Screen::Chat(_)
            | Screen::Container
            | Screen::Dialog
            | Screen::Book
            | Screen::Command
            | Screen::Advancements => {
                let drawn = renderer.world_ready();
                let debug = self.settings.settings.frame_stats;
                // Over a drawn world the readout only shows with the statistics: its
                // text is not put together for nothing every frame.
                let session = self.session.as_ref().filter(|_| !drawn || debug);
                let view = session.and_then(Session::view);
                let world = session.and_then(crate::ingame::scene_line);
                let terrain = session
                    .and_then(|_| renderer.world_stats())
                    .map(|s| crate::ingame::terrain_lines(&s));
                crate::ingame::draw_hud(
                    crate::ingame::HudText {
                        view: view.as_ref(),
                        world: world.as_deref(),
                        terrain: terrain.as_deref(),
                        server: &self.server_name,
                        drawn,
                        debug,
                        // The HUD has its own once the world is drawn.
                        crosshair: self.crosshair && !(drawn && renderer.hud_stats().is_some()),
                    },
                    &scale,
                    &self.fonts,
                    &self.debug_lines,
                    atlas,
                    &mut self.shapes,
                    &mut self.text,
                );
                if let Some(b) = self.bed_button.as_ref().filter(|_| bed) {
                    b.draw(&mut self.shapes, &mut self.text, atlas);
                }
            }
            Screen::Title => {
                let face = face_of(self.accounts.list().first().and_then(|a| a.skin.as_ref()));
                let title = self.title.as_ref().unwrap();
                let hit = pointer.and_then(|(x, y)| title.hit(x, y));
                self.title_states.hover(hit);
                self.title_states.update(dt);
                let (after_chip, text_after_chip) = title.draw(
                    &mut self.shapes,
                    &mut self.text,
                    atlas,
                    logo,
                    face,
                    &self.title_states,
                );
                if let Some((_, shown)) = &mut self.update {
                    if self.settings.settings.reduce_motion {
                        shown.value = 1.0;
                    }
                    shown.step(1.0, dt, TITLE_REVEAL_TAU, TITLE_REVEAL_TAU);
                    title.draw_update(
                        &mut self.shapes,
                        &mut self.text,
                        atlas,
                        &self.title_states,
                        shown.value,
                    );
                }
                // After the setup: all but the logo and the account chip, which it showed,
                // comes in around them.
                if let Some(reveal) = &mut self.title_reveal {
                    if self.settings.settings.reduce_motion {
                        reveal.value = 1.0;
                    }
                    reveal.step(1.0, dt, TITLE_REVEAL_TAU, TITLE_REVEAL_TAU);
                    self.shapes.fade_from(after_chip, reveal.value);
                    self.text.fade_from(text_after_chip, reveal.value);
                    if reveal.value >= 1.0 {
                        self.title_reveal = None;
                    }
                }
            }
            Screen::Servers => {
                if let Some(s) = &mut self.servers {
                    s.screen.pointer(pointer);
                    s.screen.update(dt);
                    s.screen.draw(&mut self.shapes, &mut self.text, atlas, time);
                }
            }
            Screen::Settings => {
                if let Some(s) = &mut self.settings_screen {
                    settings_ev = s.pointer(pointer);
                    s.update(dt, &self.fonts);
                    s.draw(&mut self.shapes, &mut self.text, atlas, logo, symbols);
                }
                if self.packs_area().is_some() {
                    packs_screen::draw(
                        self.packs.view.as_deref(),
                        &mut self.shapes,
                        &mut self.text,
                        atlas,
                    );
                }
            }
            Screen::Accounts => {
                if let Some(a) = &mut self.accounts_screen {
                    let row_faces: Vec<Option<u32>> = self
                        .accounts
                        .list()
                        .iter()
                        .map(|acc| face_of(acc.skin.as_ref()))
                        .collect();
                    a.set_faces(row_faces);
                    a.pointer(pointer);
                    a.update(dt);
                    a.draw(&mut self.shapes, &mut self.text, atlas);
                }
            }
            Screen::Form(_, form, _) => {
                let hit = pointer.and_then(|(x, y)| form.hit(x, y));
                form.states.hover(hit);
                form.update(dt);
                form.draw(&mut self.shapes, &mut self.text, atlas);
            }
        }
        if setup_finished {
            // (Shown from the next frame: the atlas is borrowed here.)
            self.installed_toast = self
                .setup
                .as_ref()
                .and_then(setup::Setup::installed)
                .map(|done| done.original_removed);
            self.setup = None;
            self.setup_screen = None;
            self.screen = Screen::Title;
            self.game_files_ready = true;
            self.title_reveal = Some(Ease::default());
        }
        // The system toasts, where the toast manager has them.
        if let Some(atlas) = atlas
            && self.hud
        {
            let toasts = self.advancements.toasts.system_toasts();
            if !toasts.is_empty() {
                let gui = self.gui_scale_for(pixel_size).scale as f32;
                ruthenium_ui::modern::toast::draw_system_toasts(
                    &toasts,
                    &scale,
                    gui,
                    (&self.fonts, &self.advancements.toast_cache),
                    atlas,
                    &mut self.shapes,
                    &mut self.text,
                );
            }
        }
        self.advancements.toast_cache.end_frame();
        self.debug_lines.end_frame();
        if let (Some((title, portion, note, top)), Some(atlas)) = (&now_playing, atlas) {
            self.now_playing.draw(
                (title, *portion, *note, *top),
                &scale,
                &self.fonts,
                atlas,
                &mut self.shapes,
                &mut self.text,
            );
        } else {
            self.now_playing.clear_cached_line();
        }
        if let Some(e) = settings_ev {
            self.settings_event(e);
        }
        if let Some(e) = hub_ev {
            self.hub_event(e);
        }
        if let Some(e) = hud_editor_ev {
            self.hud_editor_panel_event(e);
        }
        self.hub_icons(renderer);
        let missing = self.text.take_missing();
        self.take_in_glyphs(missing);
        if self.appear.value < 1.0 {
            self.shapes.fade_all(self.appear.value);
            self.text.fade_all(self.appear.value);
        }
        let veil = (self.transition.shows() && renderer.world_ready()).then(|| {
            let look = self
                .transition
                .look(scale.px, self.settings.settings.reduce_motion);
            // Only the Game Menu and its options come and go (the death screen's buttons
            // are a form's, which comes on its own).
            let menu = self.game_menu_open()
                || matches!(self.screen, Screen::Game)
                    && self.transition.menu_shows()
                    && self.pause.is_some();
            ruthenium_render::Veil {
                saturation: look.saturation,
                brightness: look.brightness,
                blur: look.blur,
                menu_blur: if menu { look.menu_blur } else { 0.0 },
                menu_opacity: if menu { look.menu_opacity } else { 1.0 },
            }
        });
        GuiFrame {
            shapes: self.shapes.shapes(),
            glyphs: self.text.quads(),
            font_atlas: texture,
            veil,
            ..GuiFrame::default()
        }
    }

    /// Whether the menus have fully faded in (for screenshots).
    pub fn text_ready(&self) -> bool {
        self.appear.value >= 1.0
    }

    /// Development: opens the server list straight away (for screenshots).
    /// Development: joins `address` straight away (`--join`).
    /// Whether the account is still being signed in: no session yet, and none refused.
    pub fn signing_in(&self) -> bool {
        self.accounts.session().is_none()
            && matches!(
                self.accounts.status(),
                crate::account::AccountStatus::Checking(_)
            )
    }

    pub fn join_now(&mut self, address: &str, pixel_size: (u32, u32)) {
        self.layout(pixel_size);
        self.start_join(address, address);
    }

    pub fn open_servers(&mut self, pixel_size: (u32, u32)) {
        let scale = self.layout(pixel_size);
        self.open_server_list(scale);
        self.screen = Screen::Servers;
    }

    /// Reads the server list and pings its servers, the row selected that was when a
    /// world took the list's place.
    fn open_server_list(&mut self, scale: UiScale) {
        if let Some(s) = &mut self.servers {
            // (Left and opened again within a frame: its icons are still to be let go.)
            s.refresh();
            s.sync_rows(&self.fonts);
            return;
        }
        let look = self.settings.settings.look_for_lan;
        let mut s = Servers::open(self.servers_path.clone(), scale, &self.fonts, look);
        s.screen.select(self.servers_selected.take());
        self.servers = Some(s);
    }

    /// Whether the server list looks for games on the local network from now on, kept with
    /// the settings.
    pub(super) fn look_for_lan(&mut self, on: bool) {
        if let Some(s) = &mut self.servers {
            s.look_for_lan(on);
        }
        self.settings.settings.look_for_lan = on;
        self.settings.save();
    }

    /// The server list is there while it shows and while a screen may go back to it as
    /// it was. In a world and on the title it goes, with an icon for every server, its
    /// pings and its search of the local network; back from a world it is opened anew,
    /// as vanilla's is. The list to close.
    fn servers_follow(&mut self, in_world: bool, scale: UiScale) -> Option<Servers> {
        match self.screen {
            Screen::Title => {
                self.servers_selected = None;
                self.servers.take()
            }
            Screen::Servers => {
                if self.servers.is_none() {
                    self.open_server_list(scale);
                }
                None
            }
            _ if in_world => {
                let s = self.servers.take()?;
                self.servers_selected = s.selected().map(|(i, _)| i);
                Some(s)
            }
            _ => None,
        }
    }

    /// Development: opens a form over the server list (for screenshots): "add", "edit"
    /// (the selected server), "direct" or "delete".
    pub fn open_form_named(&mut self, name: &str, pixel_size: (u32, u32)) {
        let scale = self.layout(pixel_size);
        let kind = match name {
            "add" => FormKind::Add,
            "edit" => FormKind::Edit(
                self.servers
                    .as_ref()
                    .and_then(Servers::selected)
                    .map_or(0, |(i, _)| i),
            ),
            "direct" => FormKind::Direct,
            "delete" => FormKind::Delete(0),
            _ => return,
        };
        self.open_form(kind, scale);
    }

    /// Development: shows a server's code of conduct with `text`, as if one had sent it
    /// (for screenshots).
    pub fn open_conduct_named(&mut self, text: &str, pixel_size: (u32, u32)) {
        self.layout(pixel_size);
        self.code_of_conduct_arrived(text);
    }

    /// Development: opens the Accounts screen, or one of its forms without signing in
    /// (for screenshots): "accounts", "sign-in", "code", "sign-in-failed", "sign-out".
    pub fn open_accounts_named(&mut self, name: &str, pixel_size: (u32, u32)) {
        let scale = self.layout(pixel_size);
        self.open_accounts(scale);
        self.preview_stage = match name {
            "sign-out" => {
                self.open_form(FormKind::SignOut(0), scale);
                None
            }
            _ => preview_stage_named(name),
        };
        if self.preview_stage.is_some() {
            self.open_sign_in();
        }
    }

    /// Development: shows the setup's sign-in at the sample stage `name` (`sign-in`,
    /// `code`, `sign-in-failed`, `no-game`), for screenshots.
    pub fn preview_setup_sign_in(&mut self, name: &str) {
        self.preview_stage = preview_stage_named(name);
        self.accounts_seen = None;
        self.sync_accounts();
    }
}

/// Development: a sign-in stage to show without signing in.
fn preview_stage_named(name: &str) -> Option<Stage> {
    match name {
        "sign-in" => Some(Stage::Browser {
            url: "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize".into(),
        }),
        "code" => Some(Stage::Device(ruthenium_auth::DeviceCode {
            user_code: "R7KX4QPM".into(),
            verification_uri: "https://www.microsoft.com/link".into(),
            message: String::new(),
            expires_in: 900,
        })),
        "sign-in-failed" => Some(Stage::Failed {
            error: ruthenium_auth::AuthError::NotApproved,
            device: false,
        }),
        "no-game" => Some(Stage::Failed {
            error: ruthenium_auth::AuthError::NoProfile,
            device: false,
        }),
        _ => None,
    }
}

impl Menu {
    /// Development: opens the Settings screen (for screenshots), with setting `focus`
    /// focused.
    pub fn open_settings_named(&mut self, pixel_size: (u32, u32), focus: Option<usize>) {
        let scale = self.layout(pixel_size);
        self.open_settings(scale, SettingsOf::Title);
        if let Some(s) = &mut self.settings_screen {
            s.focus(focus);
        }
    }

    /// Development: selects account `i` in the Accounts list.
    pub fn select_account(&mut self, i: usize) {
        if let Some(a) = &mut self.accounts_screen {
            a.select(Some(i));
        }
    }

    /// Development: selects server `i` in the list.
    pub fn select_server(&mut self, i: usize) {
        if let Some(s) = &mut self.servers {
            s.screen.select(Some(i));
        }
    }
}

/// Development: a code of conduct too long for a window (`--screen conduct`).
pub fn sample_conduct() -> String {
    let rules = (1..=30).map(|i| {
        format!(
            "{i}. Rule {i}: be kind to the other players, keep the chat friendly, and leave \
             what others built as you found it."
        )
    });
    std::iter::once("Welcome! Please read the rules below.".to_owned())
        .chain(rules)
        .chain(std::iter::once("The end of the rules.".to_owned()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// How many threads mesh the world unless told otherwise: half of what the machine has
/// beyond the main thread and the game thread, four at most. The game thread's ticks
/// and the frames come first.
pub fn default_mesh_workers() -> usize {
    let threads = std::thread::available_parallelism().map_or(4, usize::from);
    (threads.saturating_sub(2) / 2).clamp(1, 4)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use ruthenium_net::server_list::ServerList;

    use super::*;
    use crate::account::tests::{accounts_held_in, accounts_in};
    use crate::servers::java_hash;
    use std::path::Path;

    #[derive(Default)]
    struct FakeClipboard(RefCell<Option<String>>);

    impl Clipboard for FakeClipboard {
        fn get(&self) -> Option<String> {
            self.0.borrow().clone()
        }

        fn set(&self, text: &str) {
            *self.0.borrow_mut() = Some(text.to_owned());
        }
    }

    fn press(
        m: &mut Menu,
        code: u32,
        shift: bool,
        shortcut: bool,
        clip: &FakeClipboard,
    ) -> Option<Action> {
        let a = m.key(code, true, false, shift, shortcut, clip);
        let b = m.key(code, false, false, shift, shortcut, clip);
        a.or(b)
    }

    /// Lets the accounts thread and the session work until `done` holds (or fails after
    /// half a minute: CI's Windows machines are slow); the session runs a game frame each time round, as in the client.
    fn until(m: &mut Menu, done: impl Fn(&Menu) -> bool) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            m.sync_accounts();
            m.game_frame(&|| None);
            m.poll_session();
            if done(m) {
                return;
            }
            assert!(
                std::time::Instant::now() < end,
                "timed out: {:?}",
                m.accounts
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// `name` inside a fresh temporary folder, deleted with the guard even when the
    /// test fails.
    fn temp(name: &str) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(name);
        (tmp, dir)
    }

    fn names(m: &Menu) -> Vec<String> {
        m.accounts.list().iter().map(|a| a.name.clone()).collect()
    }

    fn form_kind(m: &Menu) -> Option<(FormKind, Vec<String>)> {
        match &m.screen {
            Screen::Form(k, f, _) => Some((*k, f.spec.message.clone())),
            _ => None,
        }
    }

    fn setup_heading(m: &Menu) -> String {
        m.setup.as_ref().unwrap().view().heading
    }

    fn start_setup_in(m: &mut Menu, dir: &Path) {
        m.layout((1600, 900));
        m.start_setup(ruthenium_prepare::job::Request {
            version: ruthenium_prepare::supported_version(),
            cache: dir.join("game"),
            // Nowhere to look: no launcher is found.
            env: Default::default(),
            from: None,
            java: None,
            exporters: None,
            download: None,
        });
    }

    #[test]
    // (Builds for offline servers don't sign in.)
    #[cfg(not(feature = "dev-offline"))]
    fn the_setup_signs_in_first_and_then_looks_for_the_game_files() {
        let (_tmp, dir) = temp("setup-sign-in");
        let (accounts, pages, answer) = accounts_held_in(&dir, &[], Some(Ok("Notch")));
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, accounts, SettingsFile::transient());
        start_setup_in(&mut m, &dir);
        assert_eq!(setup_heading(&m), "Sign in with Microsoft");
        assert_eq!(m.setup_button(SetupButton::SignIn, &clip), None);
        until(&mut m, |m| {
            matches!(m.accounts.stage(), Some(Stage::Browser { .. }))
        });
        let view = m.setup.as_ref().unwrap().view();
        assert_eq!(view.buttons[0], SetupButton::OpenAgain);
        assert_eq!(pages.lock().unwrap().len(), 1);
        // Escape goes back, and nothing signs in.
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        until(&mut m, |m| m.accounts.stage().is_none());
        assert_eq!(
            m.setup.as_ref().unwrap().view().buttons[0],
            SetupButton::SignIn
        );
        // Again, and this time the player signs in: the files come next, and none are
        // anywhere here.
        m.setup_button(SetupButton::SignIn, &clip);
        until(&mut m, |m| {
            matches!(m.accounts.stage(), Some(Stage::Browser { .. }))
        });
        answer.store(true, std::sync::atomic::Ordering::Relaxed);
        let end = Instant::now() + std::time::Duration::from_secs(10);
        while setup_heading(&m) != "Where is your launcher?" {
            assert!(Instant::now() < end, "{}", setup_heading(&m));
            m.sync_accounts();
            m.setup.as_mut().unwrap().poll(Instant::now());
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(
            matches!(m.accounts.status(), AccountStatus::SignedIn { name, .. } if name == "Notch")
        );
    }

    #[test]
    // (Builds for offline servers don't sign in.)
    #[cfg(not(feature = "dev-offline"))]
    fn an_account_without_the_game_is_told_so_and_can_sign_in_with_another() {
        let (_tmp, dir) = temp("setup-no-game");
        let (accounts, pages) =
            accounts_in(&dir, &[], Some(Err(ruthenium_auth::AuthError::NoProfile)));
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, accounts, SettingsFile::transient());
        start_setup_in(&mut m, &dir);
        m.setup_button(SetupButton::SignIn, &clip);
        until(&mut m, |m| {
            matches!(m.accounts.stage(), Some(Stage::Failed { .. }))
        });
        assert_eq!(setup_heading(&m), "This account doesn't own Minecraft");
        let view = m.setup.as_ref().unwrap().view();
        assert_eq!(
            view.buttons,
            [
                SetupButton::UseAnotherAccount,
                SetupButton::GetMinecraft,
                SetupButton::Quit
            ]
        );
        m.setup_button(SetupButton::GetMinecraft, &clip);
        assert_eq!(
            pages.lock().unwrap().last().map(String::as_str),
            Some(setup::STORE)
        );
        assert_eq!(m.setup_button(SetupButton::Quit, &clip), Some(Action::Quit));
    }

    #[test]
    // (Builds for offline servers don't sign in.)
    #[cfg(not(feature = "dev-offline"))]
    fn a_code_sign_in_shows_the_code_and_copies_it() {
        let (_tmp, dir) = temp("setup-code");
        let (accounts, _pages, _answer) = accounts_held_in(&dir, &[], Some(Ok("Notch")));
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, accounts, SettingsFile::transient());
        start_setup_in(&mut m, &dir);
        m.setup_button(SetupButton::UseCode, &clip);
        until(&mut m, |m| {
            matches!(m.accounts.stage(), Some(Stage::Device(_)))
        });
        let view = m.setup.as_ref().unwrap().view();
        let Some(Stage::Device(c)) = m.accounts.stage() else {
            unreachable!()
        };
        assert_eq!(view.code.as_deref(), Some(c.user_code.as_str()));
        assert_eq!(view.buttons[1], SetupButton::CopyCode);
        m.setup_button(SetupButton::CopyCode, &clip);
        assert_eq!(clip.get(), view.code);
    }

    #[test]
    fn an_account_already_there_skips_signing_in() {
        let (_tmp, dir) = temp("setup-signed-in");
        let (accounts, _) = accounts_in(&dir, &["Alex"], None);
        let mut m = Menu::new(None, accounts, SettingsFile::transient());
        start_setup_in(&mut m, &dir);
        assert_ne!(setup_heading(&m), "Sign in with Microsoft");
    }

    /// Text is shaped again once a fallback font arrives (Unifont, read at start-up).
    #[test]
    fn the_menus_are_laid_out_again_when_a_fallback_font_comes() {
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.title = None;
        m.layout((1600, 900));
        assert!(m.title.is_none(), "nothing changed: not laid out again");
        // (A font of one character no other test draws: the process keeps it.)
        let font = ruthenium_assets::Font::of_unihex(&format!("01E5D0:{}\n", "F".repeat(64)));
        ruthenium_ui::text::fallback::set_unifont(font.unwrap());
        m.layout((1600, 900));
        assert!(m.title.is_some());
        m.title = None;
        m.layout((1600, 900));
        assert!(m.title.is_none());
    }

    #[test]
    fn the_chat_key_opens_the_chat_screen_and_enter_sends() {
        let clip = FakeClipboard(RefCell::new(None));
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.screen = Screen::Game;
        // T: empty, typed into, the world's keys let go.
        press(&mut m, 23, false, false, &clip);
        assert!(matches!(&m.screen, Screen::Chat(c) if c.text().is_empty()));
        assert!(m.wants_text_input() && !m.wants_mouse_grab() && !m.in_world());
        m.text_input("  hello   there ");
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        assert!(matches!(m.screen, Screen::Game));
        // Sent as made tidy, and kept for Up.
        assert_eq!(m.chat_history.get(0), Some("hello there"));
        // /: a slash typed already; Escape closes without sending.
        press(&mut m, 56, false, false, &clip);
        assert!(matches!(&m.screen, Screen::Chat(c) if c.text() == "/"));
        m.text_input("say x");
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Game));
        assert_eq!(m.chat_history.len(), 1);
        // Nothing left once tidied: nothing kept.
        press(&mut m, 23, false, false, &clip);
        m.text_input("   ");
        press(&mut m, SCANCODE_KP_ENTER, false, false, &clip);
        assert_eq!(m.chat_history.len(), 1);
        // Up brings back what was sent.
        press(&mut m, 23, false, false, &clip);
        press(&mut m, SCANCODE_UP, false, false, &clip);
        assert!(matches!(&m.screen, Screen::Chat(c) if c.text() == "hello there"));
    }

    #[test]
    fn the_restrictions_open_over_the_chat_and_go_back_to_it_or_to_chat_settings() {
        let clip = FakeClipboard(RefCell::new(None));
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.settings.settings.chat_visibility = ruthenium_protocol::packets::ChatVisibility::System;
        m.screen = Screen::Game;
        press(&mut m, 23, false, false, &clip);
        m.text_input("half typed");
        m.open_restrictions();
        assert!(matches!(m.screen, Screen::Form(FormKind::Restrictions, ..)));
        // Done: the chat screen as it was.
        m.act(Action::Cancel, None, &clip);
        assert_eq!(chat_shows(&m), Some(("half typed".into(), false)));
        // To Chat Settings, at the Chat page; their Done comes back to the chat too.
        m.open_restrictions();
        m.act(Action::Cycle, None, &clip);
        assert!(matches!(m.screen, Screen::Settings));
        let chat_page = GAME.iter().position(|g| g.0 == "Chat").unwrap();
        assert_eq!(m.settings_screen.as_ref().unwrap().page(), chat_page);
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert_eq!(chat_shows(&m), Some(("half typed".into(), false)));
        assert!(m.chat_return.is_none());
        // Left for the world another way: what was typed comes back as a draft would.
        m.open_restrictions();
        m.enter_game();
        assert!(m.chat_return.is_none());
    }

    /// What the chat screen shows, and whether as a draft.
    fn chat_shows(m: &Menu) -> Option<(String, bool)> {
        match &m.screen {
            Screen::Chat(c) => Some((c.text().to_owned(), c.is_draft())),
            _ => None,
        }
    }

    fn dead() -> DeathForm {
        DeathForm {
            title: "You Died!",
            lines: Vec::new(),
            hardcore: false,
            ready: false,
            respawn_pressed: false,
            quit_ready: false,
        }
    }

    #[test]
    fn chat_drafts_outlive_other_screens_and_escape_only_with_the_option() {
        let clip = FakeClipboard(RefCell::new(None));
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.screen = Screen::Game;
        let some = |s: &str, draft| Some((s.to_owned(), draft));
        // Typed, then the death screen took its place: the Chat key brings it back.
        press(&mut m, 23, false, false, &clip);
        m.text_input("before dying");
        m.death = Some(dead());
        m.death_form();
        assert!(matches!(m.screen, Screen::Form(FormKind::Died, ..)));
        m.death = None;
        m.enter_game();
        press(&mut m, 23, false, false, &clip);
        assert_eq!(chat_shows(&m), some("before dying", true));
        // Escape with Save Unsent Chats off (the default): gone.
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        press(&mut m, 23, false, false, &clip);
        assert_eq!(chat_shows(&m), some("", false));
        // With it on: kept.
        m.set_setting(Row::SaveChatDrafts, 1);
        m.text_input("kept");
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        press(&mut m, 23, false, false, &clip);
        assert_eq!(chat_shows(&m), some("kept", true));
        // Backspace clears it; what is sent is no draft.
        press(&mut m, SCANCODE_BACKSPACE, false, false, &clip);
        assert_eq!(chat_shows(&m), some("", false));
        m.text_input("x");
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        press(&mut m, 23, false, false, &clip);
        assert_eq!(chat_shows(&m), some("", false));
        // A message's draft, and the Command key: a slash, and the slash is the draft
        // once Escape closes it.
        m.text_input("a message");
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        press(&mut m, 56, false, false, &clip);
        assert_eq!(chat_shows(&m), some("/", false));
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        press(&mut m, 23, false, false, &clip);
        assert_eq!(chat_shows(&m), some("/", true));
        // Leaving the server (its screen in the chat's place) keeps it for the next.
        press(&mut m, SCANCODE_BACKSPACE, false, false, &clip);
        m.text_input("/say on the next server");
        m.session_form(FormKind::Disconnected, "Disconnected", &[], Vec::new());
        m.screen = Screen::Game;
        press(&mut m, 56, false, false, &clip);
        assert_eq!(chat_shows(&m), some("/say on the next server", true));
    }

    #[test]
    fn a_chat_screen_open_when_a_level_loads_comes_back_after() {
        let clip = FakeClipboard(RefCell::new(None));
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.screen = Screen::Game;
        press(&mut m, 23, false, false, &clip);
        m.text_input("through the portal");
        assert!(!m.level_loading_shows());
        m.level_loading();
        assert!(matches!(m.screen, Screen::Form(FormKind::Playing, ..)));
        // (The world is not drawn under the level loading screen.)
        assert!(m.level_loading_shows());
        // W held while it loads: not walked on while the chat is back.
        m.key(26, true, false, false, false, &clip);
        m.enter_game();
        assert!(!m.level_loading_shows());
        assert_eq!(
            chat_shows(&m),
            Some(("through the portal".to_owned(), false))
        );
        assert!(m.wants_text_input() && !m.wants_mouse_grab());
        assert!(!m.game.holds(ruthenium_sim::input::Key::Keyboard(26)));
        m.key(26, false, false, false, false, &clip);
        // Once: closed, the world.
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Game));
        // While the player is dead it waits (the death screen comes first).
        press(&mut m, 23, false, false, &clip);
        m.text_input("later");
        m.level_loading();
        m.death = Some(dead());
        m.enter_game();
        assert!(matches!(m.screen, Screen::Game));
        m.death = None;
        m.enter_game();
        assert_eq!(chat_shows(&m), Some(("later".to_owned(), false)));
        // Another screen in the loading's place leaves no chat to come back.
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        m.session_form(FormKind::Playing, "Server", &[], Vec::new());
        m.enter_game();
        assert!(matches!(m.screen, Screen::Game));
    }

    /// What the bed screen shows, and whether as a draft (none: it isn't open).
    fn bed_shows(m: &Menu) -> Option<(String, bool)> {
        match &m.screen {
            Screen::Chat(c) if c.in_bed() => Some((c.text().to_owned(), c.is_draft())),
            _ => None,
        }
    }

    #[test]
    fn the_bed_screen_is_a_chat_screen_that_stays_until_the_player_wakes() {
        let clip = FakeClipboard(RefCell::new(None));
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.screen = Screen::Game;
        let some = |s: &str, draft| Some((s.to_owned(), draft));
        // Into bed with a draft: it shows, as one.
        press(&mut m, 23, false, false, &clip);
        m.text_input("good night");
        m.death = Some(dead());
        m.death_form();
        m.death = None;
        m.enter_game();
        m.in_bed();
        assert_eq!(bed_shows(&m), some("good night", true));
        assert!(m.wants_text_input() && !m.wants_mouse_grab() && !m.in_world());
        // Enter sends it and empties the box; the screen stays (and isn't removed, so
        // the draft stays until it is).
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        assert_eq!(bed_shows(&m), some("", false));
        assert_eq!(m.chat_history.get(0), Some("good night"));
        assert!(m.chat_drafts.latest().is_some());
        // Escape asks to leave the bed: it stays too.
        m.text_input("zz");
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert_eq!(bed_shows(&m), some("zz", false));
        // Up and Down go on from where the screen opened (`historyPos` isn't moved on
        // by what is sent): Up has nothing before, Down the text typed, then Up the
        // message sent.
        press(&mut m, SCANCODE_UP, false, false, &clip);
        assert_eq!(bed_shows(&m), some("zz", false));
        press(&mut m, SCANCODE_DOWN, false, false, &clip);
        assert_eq!(bed_shows(&m), some("", false));
        press(&mut m, SCANCODE_UP, false, false, &clip);
        assert_eq!(bed_shows(&m), some("good night", false));
        // Awake with text typed: the plain chat screen with it, no draft.
        m.woke_up();
        assert_eq!(chat_shows(&m), some("good night", false));
        assert_eq!(bed_shows(&m), None);
        assert_eq!(m.chat_drafts.latest(), None);
        assert!(m.wants_text_input() && !m.wants_mouse_grab());
        // That one closes on Enter.
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        assert!(matches!(m.screen, Screen::Game));
        // Awake with nothing typed: the world.
        m.in_bed();
        assert_eq!(bed_shows(&m), some("", false));
        m.woke_up();
        assert!(matches!(m.screen, Screen::Game));
        // Awake with a draft as it was brought back: closed, the draft kept.
        press(&mut m, 23, false, false, &clip);
        m.text_input("for later");
        m.session_form(FormKind::Playing, "Server", &[], Vec::new());
        m.screen = Screen::Game;
        m.in_bed();
        assert_eq!(bed_shows(&m), some("for later", true));
        m.woke_up();
        assert!(matches!(m.screen, Screen::Game));
        press(&mut m, 23, false, false, &clip);
        assert_eq!(chat_shows(&m), some("for later", true));
        // Edited, then awake: the plain chat screen; Escape there (option off) drops it.
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        m.in_bed();
        assert_eq!(bed_shows(&m), some("", false));
        m.text_input("x");
        press(&mut m, SCANCODE_BACKSPACE, false, false, &clip);
        m.text_input(" ");
        m.woke_up();
        assert_eq!(chat_shows(&m), some(" ", false));
    }

    #[test]
    fn the_bed_screen_waits_for_other_screens_and_goes_for_the_death_screen() {
        let clip = FakeClipboard(RefCell::new(None));
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.screen = Screen::Game;
        let some = |s: &str, draft| Some((s.to_owned(), draft));
        // The chat opened just before: it stays open (and isn't the bed screen).
        press(&mut m, 23, false, false, &clip);
        m.text_input("hi");
        m.in_bed();
        assert_eq!(chat_shows(&m), some("hi", false));
        assert_eq!(bed_shows(&m), None);
        // Closed while in bed: the bed screen, with what it left (Escape, the option
        // off: nothing).
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert_eq!(bed_shows(&m), some("", false));
        // Sent from the chat: the bed screen, empty.
        m.woke_up();
        press(&mut m, 23, false, false, &clip);
        m.in_bed();
        m.text_input("sent");
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        assert_eq!(bed_shows(&m), some("", false));
        // Awake while another screen shows: it is left alone, and the world after it.
        m.woke_up();
        m.pause();
        m.in_bed();
        assert!(matches!(m.screen, Screen::Paused));
        m.woke_up();
        m.enter_game();
        assert!(matches!(m.screen, Screen::Game));
        // The Game Menu closed while in bed: the bed screen.
        m.pause();
        m.in_bed();
        m.enter_game();
        assert_eq!(bed_shows(&m), some("", false));
        // The death screen takes its place, keeping what was typed as the draft; while dead
        // nothing comes back, and after the respawn the world, not the bed screen.
        m.text_input("last words");
        m.death = Some(dead());
        m.death_form();
        assert!(matches!(m.screen, Screen::Form(FormKind::Died, ..)));
        m.enter_game();
        assert!(matches!(m.screen, Screen::Game));
        m.bed = false;
        m.death = None;
        m.enter_game();
        assert!(matches!(m.screen, Screen::Game));
        press(&mut m, 23, false, false, &clip);
        assert_eq!(chat_shows(&m), some("last words", true));
        // Leaving the server: no bed screen in the next.
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        m.in_bed();
        m.leave();
        m.screen = Screen::Game;
        m.enter_game();
        assert!(matches!(m.screen, Screen::Game));
    }

    /// The level being in closes the loading screen, not what came over it meanwhile.
    #[test]
    fn a_level_that_is_in_closes_only_its_loading_screen() {
        let menu = || {
            let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
            m.layout((1600, 900));
            m.level_loading();
            m
        };
        let mut m = menu();
        m.level_loaded();
        assert!(matches!(m.screen, Screen::Game));
        m.respawned(true);
        assert!(matches!(m.screen, Screen::Respawning));
        m.level_loaded();
        assert!(matches!(m.screen, Screen::Game));
        // The server opened a container.
        let mut m = menu();
        m.container_opened();
        m.level_loaded();
        assert!(matches!(m.screen, Screen::Container));
        m.container_closed();
        assert!(matches!(m.screen, Screen::Game));
        // Respawned before the level was in: it is still loading.
        let mut m = menu();
        m.respawned(true);
        assert!(m.level_loading_shows());
        // The player was killed.
        let mut m = menu();
        m.died(None, false, 0);
        m.level_loaded();
        assert!(matches!(m.screen, Screen::Form(FormKind::Died, ..)) && m.death.is_some());
    }

    /// The server's packs are asked about while the level loads (a plugin's join event):
    /// the prompt stays until it is answered, and the world comes after it.
    #[test]
    fn a_pack_prompt_outlives_the_level_loading() {
        let prompt = || ruthenium_sim::session::PackPrompt {
            required: false,
            prompt: None,
            packs: 1,
        };
        let shows = |m: &Menu| matches!(m.screen, Screen::Form(FormKind::PackPrompt, ..));
        let (session, _remote) = Session::advancement_test_session();
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.session = Some(session);
        m.layout((1600, 900));
        m.level_loading();
        m.pack_prompt_arrived(prompt());
        m.level_loaded();
        m.check_pack_prompt();
        assert!(shows(&m) && m.packs.prompt.is_some());
        m.answer_pack_prompt(true);
        assert!(matches!(m.screen, Screen::Game));
        // Answered before the level is in: the level's end of loading brings the world.
        m.level_loading();
        m.pack_prompt_arrived(prompt());
        m.answer_pack_prompt(true);
        assert!(matches!(m.screen, Screen::Form(FormKind::Connecting, ..)));
        m.level_loaded();
        assert!(matches!(m.screen, Screen::Game));
        // Asked over a dialog that came while the player was joining: joining goes on.
        m.level_loading();
        m.dialog_shown_while_joining();
        m.pack_prompt_arrived(prompt());
        m.answer_pack_prompt(true);
        assert!(matches!(m.screen, Screen::Form(FormKind::Connecting, ..)));
        // The level came in under such a dialog: the world after it.
        m.dialog_shown_while_joining();
        m.level_loaded();
        assert!(matches!(m.screen, Screen::Dialog) && !m.dialog_while_joining());
        // Asked over a server's dialog: the world after it, not the joining screen, which
        // nothing would take down.
        m.screen = Screen::Dialog;
        m.pack_prompt_arrived(prompt());
        m.answer_pack_prompt(true);
        assert!(matches!(m.screen, Screen::Game));
    }

    #[test]
    fn a_bed_screen_put_away_by_a_level_load_comes_back_or_goes_as_on_waking() {
        let clip = FakeClipboard(RefCell::new(None));
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.screen = Screen::Game;
        let some = |s: &str, draft| Some((s.to_owned(), draft));
        m.in_bed();
        m.text_input("still here");
        m.level_loading();
        assert!(matches!(m.screen, Screen::Form(FormKind::Playing, ..)));
        // Still in bed once loaded: the bed screen as it was.
        m.enter_game();
        assert_eq!(bed_shows(&m), some("still here", false));
        // Out of bed by then (a respawn): as on waking, the plain chat screen.
        m.level_loading();
        m.bed = false;
        m.enter_game();
        assert_eq!(chat_shows(&m), some("still here", false));
        assert_eq!(bed_shows(&m), None);
        // With nothing typed: the world.
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        m.in_bed();
        m.level_loading();
        m.bed = false;
        m.enter_game();
        assert!(matches!(m.screen, Screen::Game));
    }

    #[test]
    fn joining_shows_why_it_ends() {
        let clip = FakeClipboard(RefCell::new(None));
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.start_join("Nowhere", "127.0.0.1:1");
        assert_eq!(
            form_kind(&m).map(|f| f.0),
            Some(FormKind::Disconnected),
            "no joiner"
        );
        m.act(Action::Confirm, None, &clip);
        assert!(matches!(m.screen, Screen::Servers));
        m.set_joiner(Joiner::new(None, None));
        // A port nothing listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        m.start_join("Local", &format!("127.0.0.1:{port}"));
        if cfg!(feature = "dev-offline") {
            // Development builds try, and say why it failed.
            assert_eq!(form_kind(&m).map(|f| f.0), Some(FormKind::Connecting));
            until(&mut m, |m| m.session.is_none());
            let (kind, message) = form_kind(&m).unwrap();
            assert_eq!(kind, FormKind::Disconnected);
            assert!(message.join(" ").contains("refused"), "{message:?}");
        } else {
            // Release builds need a signed-in account.
            let (kind, message) = form_kind(&m).unwrap();
            assert_eq!(kind, FormKind::Disconnected);
            assert!(message.join(" ").contains("Sign in"), "{message:?}");
        }
    }

    /// A server transfers the player in configuration, to a server that doesn't accept
    /// transfers: the next session goes from the same entry, says it is transferring, and
    /// its failed login says it was a transfer's.
    #[cfg(feature = "dev-offline")]
    #[test]
    fn a_transfer_is_followed_from_the_same_entry() {
        use ruthenium_data::v26_3::packets::{configuration as cfg_ids, login as login_ids};
        use ruthenium_net::transport::Transport;
        use ruthenium_protocol::wire::{self, Reader};
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};

        struct Peer(TcpStream, Transport);
        impl Peer {
            fn accept(l: &TcpListener) -> Peer {
                let (s, _) = l.accept().unwrap();
                s.set_read_timeout(Some(std::time::Duration::from_secs(10)))
                    .unwrap();
                Peer(s, Transport::new())
            }
            fn recv(&mut self) -> Option<(u32, Vec<u8>)> {
                loop {
                    if let Some(p) = self.1.next_packet().unwrap() {
                        let mut r = Reader::new(&p);
                        return Some((r.varint().unwrap() as u32, r.rest().to_vec()));
                    }
                    let mut buf = [0u8; 4096];
                    match self.0.read(&mut buf).unwrap_or(0) {
                        0 => return None,
                        n => self.1.receive(&buf[..n]),
                    }
                }
            }
            fn send(&mut self, id: u32, body: impl FnOnce(&mut Vec<u8>)) {
                let bytes = self.1.encode(&wire::packet(id, body)).unwrap();
                self.0.write_all(&bytes).unwrap();
            }
            /// The handshake's intent, after the hello.
            fn opening(&mut self) -> i32 {
                let (_, body) = self.recv().unwrap();
                let mut r = Reader::new(&body);
                r.varint().unwrap();
                r.string(255).unwrap();
                r.u16().unwrap();
                let intent = r.varint().unwrap();
                assert_eq!(self.recv().unwrap().0, login_ids::Serverbound::Hello.id());
                intent
            }
            fn until_closed(&mut self) {
                while self.recv().is_some() {}
            }
        }

        let a = TcpListener::bind("127.0.0.1:0").unwrap();
        let b = TcpListener::bind("127.0.0.1:0").unwrap();
        let (port_a, port_b) = (
            a.local_addr().unwrap().port(),
            b.local_addr().unwrap().port(),
        );
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let servers = std::thread::spawn(move || {
            let mut s = Peer::accept(&a);
            assert_eq!(s.opening(), 2, "LOGIN");
            s.send(login_ids::Clientbound::LoginFinished.id(), |o| {
                wire::write_uuid(o, 1);
                wire::write_string(o, "Developer");
                wire::write_varint(o, 0);
                wire::write_uuid(o, 2);
            });
            for _ in 0..3 {
                s.recv().unwrap();
            }
            s.send(cfg_ids::Clientbound::Transfer.id(), |o| {
                wire::write_string(o, "127.0.0.1");
                wire::write_varint(o, i32::from(port_b));
            });
            s.until_closed();
            let mut s = Peer::accept(&b);
            assert_eq!(s.opening(), 3, "TRANSFER");
            wait.recv().unwrap();
            // What a vanilla server with accepts-transfers=false answers.
            s.send(login_ids::Clientbound::LoginDisconnect.id(), |o| {
                wire::write_string(
                    o,
                    r#"{"translate":"multiplayer.disconnect.transfers_disabled"}"#,
                );
            });
            s.until_closed();
        });
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.set_joiner(Joiner::new(None, None));
        m.start_join("Lobby", &format!("127.0.0.1:{port_a}"));
        until(&mut m, |m| {
            form_kind(m).is_some_and(|(k, message)| {
                k == FormKind::Connecting && message.join(" ").contains("Transferring")
            })
        });
        // Still the entry joined.
        assert_eq!(
            (m.server_name.as_str(), m.server_address.clone()),
            ("Lobby", format!("127.0.0.1:{port_a}"))
        );
        go.send(()).unwrap();
        until(&mut m, |m| m.session.is_none());
        let Screen::Form(FormKind::Disconnected, form, _) = &m.screen else {
            panic!("{:?}", form_kind(&m));
        };
        assert_eq!(
            form.spec.title,
            "Connection failed while transferring to the server"
        );
        assert!(
            form.spec.message.join(" ").contains("transfers_disabled"),
            "{:?}",
            form.spec.message
        );
        servers.join().unwrap();
        // The form says so from the start.
        m.start_transfer(Transfer {
            to: ruthenium_net::ServerAddress::new("127.0.0.1", 1),
            state: Default::default(),
            packs: Default::default(),
        });
        let (kind, message) = form_kind(&m).unwrap();
        assert_eq!(kind, FormKind::Connecting);
        assert_eq!(message, ["Transferring to new server..."]);
        // A join after it is a join again.
        m.start_join("Nowhere", "127.0.0.1:1");
        assert!(!m.transferred);
        assert_eq!(form_kind(&m).unwrap().1, ["Connecting to the server..."]);
    }

    /// The log names the server actually left: after A, B and C, the second transfer is
    /// B's, while the entry joined stays A's.
    #[test]
    fn a_transfer_is_logged_from_the_server_left() {
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        let to = |port| Transfer {
            to: ruthenium_net::ServerAddress::new("127.0.0.1", port),
            state: Default::default(),
            packs: Default::default(),
        };
        m.start_join("Lobby", "a.example:25600");
        assert_eq!(
            m.transfer_line(&to(2)),
            "a.example:25600 transfers to 127.0.0.1:2"
        );
        m.start_transfer(to(2));
        assert_eq!(
            m.transfer_line(&to(3)),
            "127.0.0.1:2 transfers to 127.0.0.1:3"
        );
        m.start_transfer(to(3));
        assert_eq!(
            m.transfer_line(&to(4)),
            "127.0.0.1:3 transfers to 127.0.0.1:4"
        );
        assert_eq!(
            (m.server_name.as_str(), m.server_address.as_str()),
            ("Lobby", "a.example:25600")
        );
    }

    #[test]
    fn privileges_can_turn_multiplayer_off() {
        let (_tmp, dir) = temp("privileges");
        let (accounts, _) = accounts_in(&dir, &["Child", "Alex"], None);
        let mut m = Menu::new(None, accounts, SettingsFile::transient());
        m.layout((1600, 900));
        until(&mut m, |m| {
            matches!(m.accounts.status(), AccountStatus::SignedIn { .. })
        });
        assert!(!m.title_states.enabled(0));
        // A new layout (window resize) keeps it off.
        m.layout((1280, 720));
        assert!(!m.title_states.enabled(0));
        m.accounts.use_account("id-Alex");
        until(
            &mut m,
            |m| matches!(m.accounts.status(), AccountStatus::SignedIn { name, .. } if name == "Alex"),
        );
        assert!(m.title_states.enabled(0));
    }

    #[test]
    fn a_ready_update_is_offered_on_the_title() {
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        assert!(m.title.as_ref().unwrap().update_rect().is_none());
        m.offer_update("1.1.0");
        m.layout((1600, 900));
        // It stays through a new layout, clear of the pills and the chip.
        m.layout((1280, 720));
        let title = m.title.as_ref().unwrap();
        let r = title.update_rect().unwrap();
        for b in &title.buttons {
            assert!(r.x + r.w < b.rect.x);
        }
        assert_eq!(m.title_states.len(), title.controls());
        let i = title.hit(r.x + 5.0, r.y + 0.5 * r.h).unwrap();
        assert_eq!(title.action(i), Some(Action::InstallUpdate));
        assert_eq!(title.action(i - 1), Some(Action::Accounts));
        assert_eq!(title.action(i + 1), None);
        assert_eq!(
            m.act(Action::InstallUpdate, None, &clip),
            Some(Action::InstallUpdate)
        );
    }

    #[test]
    fn accounts_sign_in_switch_and_sign_out() {
        let (_tmp, dir) = temp("accounts");
        let (accounts, pages, answer) = accounts_held_in(&dir, &["Alex"], Some(Ok("Notch")));
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, accounts, SettingsFile::transient());
        m.layout((1600, 900));
        // The account chip is the last control on the title: Tab reaches it.
        let chip = m.title.as_ref().unwrap().controls() - 1;
        for _ in 0..=chip {
            press(&mut m, SCANCODE_TAB, false, false, &clip);
        }
        assert_eq!(m.title_states.focused(), Some(chip));
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        assert!(matches!(m.screen, Screen::Accounts));

        // Add Account shows the sign-in form and opens the browser's page. Once the
        // player has signed in there (the answer was held back until now: it can come
        // before the menu first looks, and then the form never shows), it comes back to
        // the list.
        m.act(Action::AddAccount, None, &clip);
        assert!(matches!(m.screen, Screen::Form(FormKind::SignIn, ..)));
        until(&mut m, |m| {
            matches!(m.stage_shown, Some(Stage::Browser { .. }))
        });
        assert!(matches!(m.screen, Screen::Form(FormKind::SignIn, ..)));
        assert_eq!(
            pages.lock().unwrap().as_slice(),
            ["https://login.example/authorize"]
        );
        answer.store(true, std::sync::atomic::Ordering::Relaxed);
        until(&mut m, |m| matches!(m.screen, Screen::Accounts));
        assert_eq!(names(&m), ["Notch", "Alex"]);

        // Down twice selects Alex; Enter switches to it, and the selection follows.
        press(&mut m, SCANCODE_DOWN, false, false, &clip);
        press(&mut m, SCANCODE_DOWN, false, false, &clip);
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        assert_eq!(names(&m), ["Alex", "Notch"]);
        assert_eq!(m.accounts_screen.as_ref().unwrap().selected(), Some(0));

        // Delete asks first; confirming signs Alex out and Notch takes over.
        press(&mut m, SCANCODE_DELETE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Form(FormKind::SignOut(0), ..)));
        m.act(Action::Confirm, None, &clip);
        assert!(matches!(m.screen, Screen::Accounts));
        until(
            &mut m,
            |m| matches!(m.accounts.status(), AccountStatus::SignedIn { name, .. } if name == "Notch"),
        );
        assert_eq!(names(&m), ["Notch"]);
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Title));
    }

    #[test]
    fn signing_in_with_a_code() {
        let (_tmp, dir) = temp("code");
        let (accounts, _) = accounts_in(&dir, &[], None);
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, accounts, SettingsFile::transient());
        m.layout((1600, 900));
        m.act(Action::Accounts, None, &clip);
        m.act(Action::AddAccount, None, &clip);
        until(&mut m, |m| {
            matches!(m.stage_shown, Some(Stage::Browser { .. }))
        });
        m.act(Action::UseCode, None, &clip);
        until(&mut m, |m| matches!(m.stage_shown, Some(Stage::Device(_))));
        m.act(Action::CopyCode, None, &clip);
        assert_eq!(clip.get().as_deref(), Some("ABCD-1234"));
        // Escape gives the sign-in up.
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Accounts));
        assert!(m.accounts.stage().is_none());
    }

    #[test]
    fn a_failed_sign_in_says_why_and_can_try_again() {
        let (_tmp, dir) = temp("failed");
        let (accounts, _) =
            accounts_in(&dir, &[], Some(Err(ruthenium_auth::AuthError::NotApproved)));
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, accounts, SettingsFile::transient());
        m.layout((1600, 900));
        m.act(Action::Accounts, None, &clip);
        m.act(Action::AddAccount, None, &clip);
        until(&mut m, |m| {
            matches!(m.stage_shown, Some(Stage::Failed { .. }))
        });
        let Screen::Form(FormKind::SignIn, form, _) = &m.screen else {
            panic!("not the sign-in form");
        };
        assert_eq!(form.spec.title, "Couldn't sign in");
        assert!(form.spec.message[0].contains("approved"));
        // Try Again starts over (the fake now waits), Back gives up.
        m.act(Action::Confirm, None, &clip);
        until(&mut m, |m| {
            matches!(m.stage_shown, Some(Stage::Browser { .. }))
        });
        m.act(Action::Cancel, None, &clip);
        assert!(matches!(m.screen, Screen::Accounts));
    }

    #[test]
    fn settings_from_the_keyboard_apply_and_save() {
        let (_tmp, dir) = temp("settings");
        let (accounts, _) = accounts_in(&dir, &[], None);
        let clip = FakeClipboard::default();
        let path = SettingsFile::path_in(&dir);
        let mut m = Menu::new(None, accounts, SettingsFile::load(path.clone()));
        let before = m.layout((1600, 900));
        // Down twice reaches Settings on the title.
        press(&mut m, SCANCODE_DOWN, false, false, &clip);
        press(&mut m, SCANCODE_DOWN, false, false, &clip);
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        assert!(matches!(m.screen, Screen::Settings));
        // Video is the first page (Ruthenium's own settings are among vanilla's).
        assert_eq!(m.settings_screen.as_ref().unwrap().page(), 0);
        // The frame rate, its second row, one step down from Unlimited; then VSync off
        // with Left.
        for _ in 0..2 {
            press(&mut m, SCANCODE_DOWN, false, false, &clip);
        }
        press(&mut m, SCANCODE_LEFT, false, false, &clip);
        assert_eq!(m.settings().max_fps, Some(crate::settings::FPS_MAX));
        press(&mut m, SCANCODE_DOWN, false, false, &clip);
        press(&mut m, SCANCODE_LEFT, false, false, &clip);
        assert!(!m.settings().vsync);
        // Tearing, the row below, off the same way.
        press(&mut m, SCANCODE_DOWN, false, false, &clip);
        assert!(m.settings().tearing);
        press(&mut m, SCANCODE_LEFT, false, false, &clip);
        assert!(!m.settings().tearing);
        // Menu Size, four rows on (past VRR Auto-Cap, Fullscreen and GUI Scale): the next
        // layout is larger.
        for _ in 0..4 {
            press(&mut m, SCANCODE_DOWN, false, false, &clip);
        }
        press(&mut m, SCANCODE_RIGHT, false, false, &clip);
        let after = m.layout((1600, 900));
        assert!(after.px > before.px, "{} -> {}", before.px, after.px);
        // Turned on elsewhere, the frame stats show on the screen too.
        m.toggle_frame_stats();
        let s = m.settings_screen.as_ref().unwrap();
        let stats = rows_of(&GAME).iter().position(|r| *r == Row::FrameStats);
        assert_eq!(s.value(stats.unwrap()), Some(1));
        assert!(!path.exists(), "saved only after a pause or on leaving");
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Title));
        let saved = SettingsFile::load(path).settings;
        assert_eq!(&saved, m.settings());
        assert!(saved.frame_stats && !saved.vsync && !saved.tearing);
    }

    #[test]
    fn the_game_menu_opens_its_options_and_goes_as_it_came() {
        let (_tmp, dir) = temp("game-menu");
        let (accounts, _) = accounts_in(&dir, &["Alex"], None);
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, accounts, SettingsFile::transient());
        m.layout((1600, 900));
        m.screen = Screen::Game;
        let key = |m: &mut Menu, code| press(m, code, false, false, &clip);
        // Escape opens it and closes it; it is kept until it has gone.
        key(&mut m, SCANCODE_ESCAPE);
        assert!(matches!(m.screen, Screen::Paused) && m.game_menu_open());
        assert!(!m.wants_mouse_grab());
        key(&mut m, SCANCODE_DOWN);
        key(&mut m, SCANCODE_ESCAPE);
        assert!(matches!(m.screen, Screen::Game) && !m.game_menu_open());
        assert!(m.wants_mouse_grab());
        let pause = m.pause.as_ref().unwrap();
        assert_eq!(pause.states.focused(), None);
        // Back to Game, by the keyboard: the first key shows where the focus starts.
        key(&mut m, SCANCODE_ESCAPE);
        key(&mut m, SCANCODE_DOWN);
        key(&mut m, SCANCODE_RETURN);
        assert!(matches!(m.screen, Screen::Game));
        // The two options beside each other, and back to the menu from both.
        for (moves, ruthenium) in [(2, true), (3, false)] {
            key(&mut m, SCANCODE_ESCAPE);
            for _ in 0..moves {
                key(&mut m, SCANCODE_RIGHT);
            }
            m.transition = MenuTransition::at(1.0);
            key(&mut m, SCANCODE_RETURN);
            assert!(m.game_menu_open());
            if ruthenium {
                assert!(matches!(m.screen, Screen::Hub) && m.settings_screen.is_none());
            } else {
                assert!(matches!(m.screen, Screen::Settings));
                assert_eq!(m.settings_of, SettingsOf::Game);
                let screen = m.settings_screen.as_ref().unwrap();
                assert_eq!(screen.sections()[0].title, "Video");
            }
            // They come as the menu did.
            assert!(m.transition.shows() && !m.transition.menu_shows());
            key(&mut m, SCANCODE_ESCAPE);
            assert!(matches!(m.screen, Screen::Paused) && m.settings_screen.is_none());
            key(&mut m, SCANCODE_ESCAPE);
        }
        // What is changed there is what is kept: vignette off, in the game's own.
        m.screen = Screen::Paused;
        m.act(Action::GameSettings, None, &clip);
        let row = |row| rows_of(&GAME).iter().position(|r| *r == row).unwrap();
        m.settings_event(SettingsEvent::Changed {
            setting: row(Row::Vignette),
            value: 0,
        });
        assert!(!m.settings().game.vignette && !m.settings().reduce_motion);
        // An option on two pages: the other one shows it too.
        let rows = rows_of(&GAME);
        let both: Vec<usize> = (0..rows.len())
            .filter(|&i| rows[i] == Row::ChatOpacity)
            .collect();
        assert_eq!(both.len(), 2);
        m.settings_event(SettingsEvent::Changed {
            setting: both[1],
            value: 30,
        });
        assert_eq!(m.settings().chat.opacity, 0.3);
        // (The row moved shows it already; the event came from it.)
        let screen = m.settings_screen.as_ref().unwrap();
        assert_eq!(screen.value(both[0]), Some(30));
        // The frame stats' row is not one of these; F11's is.
        m.toggle_frame_stats();
        assert!(m.settings().frame_stats);
        m.toggle_fullscreen();
        let screen = m.settings_screen.as_ref().unwrap();
        assert_eq!(screen.value(row(Row::Fullscreen)), Some(1));
        assert_eq!(
            screen.value(row(Row::Fov)),
            Some(40),
            "the field of view's is as it was"
        );
        // The world takes the player back from the options: nothing of them stays.
        m.enter_game();
        assert!(m.settings_screen.is_none() && m.pause.is_none());
        // Disconnect.
        key(&mut m, SCANCODE_ESCAPE);
        m.transition = MenuTransition::at(1.0);
        assert!(!m.world_hidden());
        m.act(Action::Cancel, None, &clip);
        assert!(m.leaving && matches!(m.screen, Screen::Servers));
        assert!(m.pause.is_none() && !m.transition.shows());
        // The veil is gone, so the world goes with it, not when the session has ended.
        assert!(m.world_hidden());
    }

    #[test]
    fn every_option_s_words_fit_at_every_menu_size() {
        let settings = Settings::default();
        let fonts = Fonts::new(&ruthenium_ui::modern::WEIGHTS);
        for factor in [0.9, 1.0, 1.15, 1.3] {
            let scale = UiScale::sized(1600, 900, factor);
            let sections = settings.sections(&GAME);
            let symbols = GAME.iter().map(|g| section_symbol(g.0)).collect();
            let spec = OptionsSpec {
                sections,
                symbols,
                apart: crate::settings::GAME_APART,
            };
            let screen = OptionsWindow::new(scale, &fonts, spec);
            assert!(
                screen.cut_off().is_empty(),
                "{factor}: {:?}",
                screen.cut_off()
            );
        }
    }

    #[test]
    fn what_of_the_menu_to_show_is_read() {
        assert_eq!(ShownMenu::parse("0.5"), Some(ShownMenu::Coming(0.5)));
        assert_eq!(ShownMenu::parse("mc"), Some(ShownMenu::GameOptions(0)));
        assert_eq!(ShownMenu::parse("mc:4"), Some(ShownMenu::GameOptions(4)));
        assert_eq!(
            ShownMenu::parse("ruthenium"),
            Some(ShownMenu::RutheniumOptions(HubView::Modules))
        );
        for bad in ["", "1.5", "-1", "x", "NaN", "mc:", "mc:9"] {
            assert_eq!(ShownMenu::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_death_screen_waits_then_respawns_or_asks_before_quitting() {
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.death = Some(DeathForm {
            title: "You Died!",
            lines: vec!["Steve fell from a high place".into(), "Score: 0".into()],
            hardcore: false,
            ready: false,
            respawn_pressed: false,
            quit_ready: false,
        });
        m.death_form();
        let buttons = |m: &Menu| match &m.screen {
            Screen::Form(FormKind::Died, f, _) => (f.button_enabled(0), f.button_enabled(1)),
            _ => panic!("not the death screen"),
        };
        // Nothing works for the first 20 ticks, and Escape never closes it.
        assert_eq!(buttons(&m), (false, false));
        m.act(Action::Confirm, None, &clip);
        assert!(!m.death.as_ref().unwrap().respawn_pressed);
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert_eq!(buttons(&m), (false, false));
        m.death.as_mut().unwrap().ready = true;
        m.death_form();
        assert_eq!(buttons(&m), (true, true));
        // Title Screen asks first, its buttons and Escape waiting 20 ticks.
        m.act(Action::Cancel, None, &clip);
        let confirm = |m: &Menu| match &m.screen {
            Screen::Form(FormKind::QuitConfirm, f, _) => (f.button_enabled(0), f.button_enabled(1)),
            _ => panic!("not the quit confirmation"),
        };
        assert_eq!(confirm(&m), (false, false));
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        m.act(Action::Confirm, None, &clip);
        m.act(Action::Cancel, None, &clip);
        assert_eq!(confirm(&m), (false, false));
        m.death.as_mut().unwrap().quit_ready = true;
        m.quit_confirm_form();
        assert_eq!(confirm(&m), (true, true));
        // Its Escape is its Respawn (`setScreen(null)`): a new death screen, without the
        // cause, waiting again.
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert_eq!(buttons(&m), (false, false));
        assert_eq!(m.death.as_ref().unwrap().lines, ["Score: 0"]);
        m.death.as_mut().unwrap().ready = true;
        m.death_form();
        assert_eq!(buttons(&m), (true, true));
        // Respawn works once.
        m.act(Action::Confirm, None, &clip);
        assert!(m.death.as_ref().unwrap().respawn_pressed);
        assert_eq!(buttons(&m), (false, true));
        // Quitting from the confirmation leaves, once it may.
        m.act(Action::Cancel, None, &clip);
        assert_eq!(confirm(&m), (false, false));
        m.death.as_mut().unwrap().quit_ready = true;
        m.act(Action::Confirm, None, &clip);
        assert!(matches!(m.screen, Screen::Servers) && m.death.is_none());
    }

    /// The quit confirmation's Respawn with the player alive again (no death screen
    /// opens): the world.
    #[test]
    fn the_quit_confirmation_goes_to_the_world_when_no_death_screen_opens() {
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.death = Some(DeathForm {
            ready: true,
            quit_ready: true,
            ..dead()
        });
        m.quit_confirm_form();
        m.death_screen_closed();
        assert!(matches!(m.screen, Screen::Game) && m.death.is_none());
        // Respawned already: nothing more.
        m.pause();
        m.death_screen_closed();
        assert!(matches!(m.screen, Screen::Paused));
    }

    /// Closing a screen over the world holds the keys held meanwhile (`setScreen(null)`
    /// grabs the mouse: `KeyMapping.setAll`, not on macOS), whether pressed before it
    /// opened or while it showed.
    #[test]
    fn closing_a_screen_holds_the_keys_held_meanwhile() {
        use ruthenium_sim::input::Key;
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.screen = Screen::Game;
        let w = Key::Keyboard(26);
        let read_again = !cfg!(target_os = "macos");
        // W held, then the chat screen: let go while it shows, held once it closes.
        m.key(26, true, false, false, false, &clip);
        m.game.key(26, true, None);
        assert!(m.game.holds(w));
        press(&mut m, 23, false, false, &clip);
        assert!(matches!(m.screen, Screen::Chat(_)) && !m.game.holds(w));
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Game));
        assert_eq!(m.game.holds(w), read_again);
        // Let go, then pressed while the Game Menu shows: held once it closes.
        m.key(26, false, false, false, false, &clip);
        m.game.key(26, false, None);
        m.pause();
        m.key(26, true, false, false, false, &clip);
        assert!(!m.game.holds(w));
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Game));
        assert_eq!(m.game.holds(w), read_again);
        // Let go while a screen shows: not held after it.
        m.pause();
        m.key(26, false, false, false, false, &clip);
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(!m.game.holds(w));
    }

    /// The bed screen lets go of the keys as any screen does (`KeyMapping.releaseAll`),
    /// and waking (the server's, after Leave Bed or Escape asked or in the morning) holds
    /// the ones held then, pressed before it opened or while it showed (`onPlayerWokeUp`:
    /// `setScreen(null)`, `grabMouse`, `KeyMapping.setAll`, not on macOS); text typed
    /// goes on in a chat screen, which holds them once it closes. The session's tick that
    /// wakes the player is told the same keys beforehand.
    #[test]
    fn waking_holds_the_keys_held_under_the_bed_screen() {
        use ruthenium_sim::input::Key;
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.screen = Screen::Game;
        let w = Key::Keyboard(26);
        let read_again = !cfg!(target_os = "macos");
        let forward = |m: &Menu| m.bed_screen_keys().map(|k| k.forward);
        let key = |m: &mut Menu, down| m.key(26, down, false, false, false, &clip);
        // W held as the player lies down: let go, and held again on waking.
        key(&mut m, true);
        assert!(m.game.holds(w));
        assert_eq!(forward(&m), None);
        m.in_bed();
        assert!(bed_shows(&m).is_some() && !m.game.holds(w));
        assert_eq!(forward(&m), Some(read_again));
        // Escape asks to leave the bed: the screen and the keys stay as they are.
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(bed_shows(&m).is_some() && !m.game.holds(w));
        m.woke_up();
        assert!(m.in_world());
        assert_eq!(m.game.holds(w), read_again);
        assert_eq!(forward(&m), None);
        // Let go under the bed screen: not held on waking.
        m.in_bed();
        key(&mut m, false);
        assert_eq!(forward(&m), Some(false));
        m.woke_up();
        assert!(m.in_world() && !m.game.holds(w));
        // Pressed under it (its text box takes the key, the keyboard's state is kept):
        // held on waking.
        m.in_bed();
        key(&mut m, true);
        assert!(!m.game.holds(w));
        assert_eq!(forward(&m), Some(read_again));
        m.woke_up();
        assert_eq!(m.game.holds(w), read_again);
        // Text typed: a chat screen takes its place, holding nothing until it closes.
        m.in_bed();
        m.text_input("morning");
        assert_eq!(forward(&m), Some(false));
        m.woke_up();
        assert!(matches!(m.screen, Screen::Chat(_)) && bed_shows(&m).is_none());
        assert!(!m.game.holds(w));
        assert_eq!(forward(&m), None);
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(m.in_world());
        assert_eq!(m.game.holds(w), read_again);
        // The window's focus lost under the bed screen: the keys go up (a key going down
        // or up meanwhile never arrives), so nothing is held on waking.
        m.in_bed();
        m.focus(false);
        assert_eq!(forward(&m), Some(false));
        m.focus(true);
        m.woke_up();
        assert!(m.in_world() && !m.game.holds(w));
        // A key pressed again after the focus came back is held.
        m.in_bed();
        key(&mut m, false);
        key(&mut m, true);
        m.woke_up();
        assert_eq!(m.game.holds(w), read_again);
    }

    /// The bed screen's other ways out each end in the world with the keys held then:
    /// another screen closing over it (the bed screen comes back, as `Gui.tick` opens
    /// it), dying in bed and respawning, a respawn or a level loading while in bed, and
    /// leaving the server.
    #[test]
    fn the_bed_screens_other_ways_out_hold_the_keys_held_then() {
        use ruthenium_sim::input::Key;
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.screen = Screen::Game;
        let w = Key::Keyboard(26);
        let read_again = !cfg!(target_os = "macos");
        let forward = |m: &Menu| m.bed_screen_keys().map(|k| k.forward);
        m.key(26, true, false, false, false, &clip);
        // In bed under the Game Menu: closing it brings the bed screen, holding nothing.
        m.pause();
        m.in_bed();
        assert!(matches!(m.screen, Screen::Paused));
        assert_eq!(forward(&m), None);
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(bed_shows(&m).is_some() && !m.game.holds(w));
        assert_eq!(forward(&m), Some(read_again));
        m.woke_up();
        assert_eq!(m.game.holds(w), read_again);
        // Dying in bed: the death screen takes its place; the world after the respawn.
        m.in_bed();
        m.died(None, false, 0);
        assert!(matches!(m.screen, Screen::Form(FormKind::Died, ..)));
        assert!(!m.bed && !m.game.holds(w));
        assert_eq!(forward(&m), None);
        m.respawned(true);
        assert!(matches!(m.screen, Screen::Respawning));
        m.woke_up();
        m.enter_game();
        assert!(m.in_world());
        assert_eq!(m.game.holds(w), read_again);
        // Respawned alive into another level: the loading form, then the world.
        m.in_bed();
        m.respawned(false);
        assert!(matches!(m.screen, Screen::Form(FormKind::Playing, ..)));
        assert_eq!(forward(&m), None);
        m.woke_up();
        m.enter_game();
        assert!(m.in_world());
        assert_eq!(m.game.holds(w), read_again);
        // A level loading while in bed (the configuration phase, then the login): the
        // bed screen put away goes as on waking once the level is in.
        m.in_bed();
        m.connecting_form(NetStage::Joining);
        m.level_loading();
        assert_eq!(forward(&m), None);
        m.woke_up();
        m.enter_game();
        assert!(m.in_world());
        assert_eq!(m.game.holds(w), read_again);
        // Leaving the server from bed: the next session's world holds what is held then.
        m.in_bed();
        m.leave();
        assert!(!m.bed && !m.game.holds(w));
        m.leaving = false;
        m.screen = Screen::Game;
        m.enter_game();
        assert!(m.in_world());
        assert_eq!(m.game.holds(w), read_again);
    }

    /// The world behind the death screen is veiled as behind the Game Menu; once the
    /// server respawns the player, no form shows until the world is back.
    #[test]
    fn the_death_screen_veils_the_world_and_respawns_without_a_form() {
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        assert!(!m.death_veiled());
        m.death = Some(DeathForm {
            title: "You Died!",
            lines: vec!["Score: 0".into()],
            hardcore: false,
            ready: true,
            respawn_pressed: true,
            quit_ready: false,
        });
        m.death_form();
        assert!(m.death_veiled());
        m.act(Action::Cancel, None, &FakeClipboard::default());
        assert!(matches!(m.screen, Screen::Form(FormKind::QuitConfirm, ..)));
        assert!(m.death_veiled());
        m.death_form();
        m.respawned(false);
        assert!(matches!(m.screen, Screen::Respawning));
        assert!(m.death.is_none() && !m.death_veiled());
        // A respawn into another dimension, alive: the level loading form.
        m.respawned(false);
        assert!(matches!(m.screen, Screen::Form(FormKind::Playing, ..)));
        // In the level it is in: no form, unless it takes long.
        m.enter_game();
        m.respawned(true);
        assert!(matches!(m.screen, Screen::Respawning));
        let at = Instant::now();
        m.game_frame_at(&|| None, at);
        assert!(matches!(m.screen, Screen::Respawning));
        m.game_frame_at(&|| None, at + 2 * RESPAWN_FORM_AFTER);
        assert!(matches!(m.screen, Screen::Form(FormKind::Playing, ..)));
    }

    /// Joining while the session before is still closing, and a proxy's switch, end what
    /// the world left had open and running; a chat screen put away by a loading level
    /// waits for the next world, as vanilla's.
    #[test]
    fn a_world_left_takes_its_screens_toasts_and_profiling_along() {
        type Way<'a> = (&'a str, &'a dyn Fn(&mut Menu));
        let ways: [Way; 2] = [
            ("another join", &|m| {
                m.start_join("Next", "127.0.0.1:1");
            }),
            ("a proxy's switch", &|m| m.reconfiguring()),
        ];
        for (what, way) in ways {
            let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
            m.layout((1600, 900));
            let (session, _remote) = Session::advancement_test_session();
            m.session = Some(session);
            m.enter_game();
            m.open_chat(chat::ChatMethod::Message);
            m.text_input("half a word");
            m.level_loading();
            m.advancement_open();
            m.book_open_view(std::sync::Arc::new([]));
            m.death = Some(dead());
            m.bed = true;
            m.debug.start_profiling();
            m.system_toast(
                SystemToastId::UnsecureServerWarning,
                "Chat messages can't be verified",
                None,
            );
            way(&mut m);
            assert!(m.advancements.screen.is_none(), "{what}");
            assert!(m.books.screen.is_none(), "{what}");
            assert!(m.death.is_none() && !m.bed, "{what}");
            assert!(!m.debug.profiles(), "{what}");
            assert!(m.toast_titles().is_empty(), "{what}");
            m.enter_game();
            assert!(matches!(m.screen, Screen::Chat(_)), "{what}");
        }
    }

    /// A proxy moves a dead player to another server: the death screen stays behind.
    #[test]
    fn a_proxy_switch_leaves_the_death_screen_behind() {
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.death = Some(DeathForm {
            title: "You Died!",
            lines: vec!["Score: 0".into()],
            hardcore: false,
            ready: true,
            respawn_pressed: false,
            quit_ready: false,
        });
        m.death_form();
        m.reconfiguring();
        assert!(m.death.is_none() && !m.death_veiled());
        assert!(matches!(m.screen, Screen::Form(..)));
    }

    #[test]
    fn device_page_addresses_read_short() {
        assert_eq!(
            short_url("https://www.microsoft.com/link"),
            "microsoft.com/link"
        );
        assert_eq!(short_url("http://example.com/"), "example.com");
    }

    #[test]
    fn lan_games_join_under_their_message() {
        let clip = FakeClipboard::default();
        let (_tmp, dir) = temp("lan");
        let path = dir.join("servers.dat");
        let mut list = ServerList::default();
        list.add(ServerEntry::new("Saved", "127.0.0.1:1"), false);
        list.save(&path).unwrap();
        let mut m = Menu::new(
            Some(path.clone()),
            Accounts::disabled(),
            SettingsFile::transient(),
        );
        m.layout((1600, 900));
        m.open_servers((1600, 900));
        let s = m.servers.as_mut().unwrap();
        s.found_on_lan(ruthenium_net::lan::LanServer {
            motd: "§aA ᴡᴏʀʟᴅ".into(),
            address: "192.168.1.5:25565".into(),
        });
        s.sync_rows(&m.fonts);
        // The saved server, the scanning line, the game.
        s.screen.select(Some(1));
        assert_eq!(s.selection(), Some(Selected::Scanning));
        m.act(Action::Join, None, &clip);
        assert!(
            matches!(m.screen, Screen::Servers),
            "the line joins nothing"
        );
        let s = m.servers.as_mut().unwrap();
        s.screen.select(Some(2));
        assert!(matches!(s.selection(), Some(Selected::Lan(_))));
        // Edit and Delete are for saved servers only.
        m.act(Action::EditServer, None, &clip);
        m.act(Action::DeleteServer, None, &clip);
        assert!(matches!(m.screen, Screen::Servers));
        m.act(Action::Join, None, &clip);
        assert_eq!(
            (m.server_name.as_str(), m.server_address.as_str()),
            ("§aA ᴡᴏʀʟᴅ", "192.168.1.5:25565")
        );
    }

    /// Where the player is to ask for it, opening the server list listens for nothing; the
    /// button starts the search and is remembered, and the switch in Ruthenium Options
    /// stops it again.
    #[test]
    fn the_search_for_lan_games_waits_to_be_asked() {
        let clip = FakeClipboard::default();
        let (_tmp, dir) = temp("lan-ask");
        let path = dir.join("servers.dat");
        ServerList::default().save(&path).unwrap();
        let settings_path = SettingsFile::path_in(&dir);
        let mut m = Menu::new(
            Some(path),
            Accounts::disabled(),
            SettingsFile::load(settings_path.clone()),
        );
        m.settings.settings.look_for_lan = false;
        m.settings.save();
        m.layout((1600, 900));
        m.open_servers((1600, 900));
        let s = m.servers.as_mut().unwrap();
        assert!(!s.screen.looking() && !s.listening());
        s.refresh();
        assert!(!s.listening(), "Refresh doesn't start it");
        s.screen.select(Some(0));
        assert_eq!(s.selection(), Some(Selected::Scanning));
        m.act(Action::Join, None, &clip);
        let s = m.servers.as_ref().unwrap();
        assert!(s.screen.looking());
        let saved = |p: &std::path::Path| {
            let text = std::fs::read_to_string(p).unwrap();
            crate::settings::Settings::parse(&text)
                .unwrap()
                .look_for_lan
        };
        assert!(saved(&settings_path));
        m.look_for_lan(false);
        let s = m.servers.as_ref().unwrap();
        assert!(!s.screen.looking() && !s.listening());
        assert!(!saved(&settings_path));
        m.act(Action::LookForLan, None, &clip);
        assert!(m.settings.settings.look_for_lan);
    }

    /// Shift with Up or Down moves the selected saved server (`OnlineServerEntry.keyPressed`)
    /// and saves the list, the hidden servers kept; where it can't move, the key moves
    /// the selection as it would without Shift.
    #[test]
    fn shift_with_up_and_down_moves_the_selected_server() {
        let clip = FakeClipboard::default();
        let (_tmp, dir) = temp("reorder");
        let path = dir.join("servers.dat");
        let mut list = ServerList::default();
        for name in ["A", "B", "C"] {
            list.add(ServerEntry::new(name, "127.0.0.1:25632"), false);
        }
        list.add(ServerEntry::new("Hidden", "127.0.0.1:25633"), true);
        list.save(&path).unwrap();
        let mut m = Menu::new(
            Some(path.clone()),
            Accounts::disabled(),
            SettingsFile::transient(),
        );
        m.layout((1600, 900));
        m.open_servers((1600, 900));
        let names = |m: &Menu| -> Vec<String> {
            let s = m.servers.as_ref().unwrap();
            s.list.servers.iter().map(|e| e.name.clone()).collect()
        };
        let selected = |m: &Menu| m.servers.as_ref().unwrap().screen.selected();
        m.select_server(0);
        press(&mut m, SCANCODE_DOWN, true, false, &clip);
        assert_eq!(names(&m), ["B", "A", "C"]);
        assert_eq!(selected(&m), Some(1));
        let saved = ServerList::load(&path);
        let saved_names: Vec<&str> = saved.servers.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(saved_names, ["B", "A", "C"]);
        assert_eq!(saved.hidden.len(), 1);
        press(&mut m, SCANCODE_DOWN, true, false, &clip);
        assert_eq!(
            (names(&m), selected(&m)),
            (vec!["B".into(), "C".into(), "A".into()], Some(2))
        );
        // The last can't go down: the selection goes on to the scanning line.
        press(&mut m, SCANCODE_DOWN, true, false, &clip);
        assert_eq!((names(&m)[2].as_str(), selected(&m)), ("A", Some(3)));
        // Up from the first moves nothing.
        m.select_server(0);
        press(&mut m, SCANCODE_UP, true, false, &clip);
        assert_eq!((names(&m)[0].as_str(), selected(&m)), ("B", Some(0)));
        // Without Shift only the selection moves.
        press(&mut m, SCANCODE_DOWN, false, false, &clip);
        assert_eq!(
            (names(&m), selected(&m)),
            (vec!["B".into(), "C".into(), "A".into()], Some(1))
        );
        // The rows follow the list (the pings went with their servers).
        let s = m.servers.as_mut().unwrap();
        s.swap(0, 1);
        assert_eq!(names(&m), ["C", "B", "A"]);
        assert_eq!(ServerList::load(&path).servers[0].name, "C");
    }

    /// The connecting, reconfiguring and level loading forms come up by themselves, in
    /// play too (a proxy's switch, a portal): an Escape meant for the inventory or the
    /// Game Menu doesn't leave the server. Their button still does.
    #[test]
    fn escape_does_not_leave_a_server_that_is_loading() {
        let clip = FakeClipboard::default();
        type Open = fn(&mut Menu);
        let forms: [(&str, Open); 3] = [
            ("connecting", |m| m.connecting_form(NetStage::Connecting)),
            ("reconfiguring", |m| m.reconfiguring()),
            ("a level loading", |m| m.level_loading()),
        ];
        for (name, open) in forms {
            let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
            m.layout((1280, 720));
            open(&mut m);
            let action = press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
            assert_eq!(action, None, "{name}");
            let Screen::Form(FormKind::Connecting | FormKind::Playing, f, _) = &m.screen else {
                panic!("{name}: the form is gone")
            };
            assert!(
                f.buttons.iter().any(|b| b.action == Action::Cancel),
                "{name}"
            );
        }
    }

    /// A long code of conduct scrolls with the keys, an arrow at its end goes on to the
    /// buttons, and Escape doesn't answer it (`CodeOfConductScreen.shouldCloseOnEsc`).
    #[test]
    fn a_long_code_of_conduct_scrolls_and_escape_does_not_decline_it() {
        let clip = FakeClipboard::default();
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1280, 720));
        m.code_of_conduct_arrived(&sample_conduct());
        let offset = |m: &Menu| match &m.screen {
            Screen::Form(FormKind::CodeOfConduct, f, _) => {
                assert!(f.message_scrolls());
                f.message_offset()
            }
            _ => panic!("no code of conduct"),
        };
        assert_eq!(offset(&m).0, 0.0);
        press(&mut m, SCANCODE_PAGE_DOWN, false, false, &clip);
        assert!(offset(&m).0 > 0.0);
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        press(&mut m, SCANCODE_END, false, false, &clip);
        let (at, most) = offset(&m);
        assert_eq!(at, most);
        let Screen::Form(_, f, _) = &m.screen else {
            unreachable!()
        };
        assert_eq!(f.states.focused(), None);
        assert_eq!(press(&mut m, SCANCODE_DOWN, false, false, &clip), None);
        let Screen::Form(_, f, _) = &m.screen else {
            unreachable!()
        };
        assert!(f.states.focused().is_some(), "on to the buttons");
        press(&mut m, SCANCODE_HOME, false, false, &clip);
        assert_eq!(offset(&m).0, 0.0);
        // A short one doesn't scroll.
        m.code_of_conduct_arrived("Be kind.");
        let Screen::Form(FormKind::CodeOfConduct, f, _) = &m.screen else {
            panic!("no code of conduct")
        };
        assert!(!f.message_scrolls());
    }

    #[test]
    fn codes_of_conduct_accepted_for_good_are_not_asked_again() {
        let clip = FakeClipboard::default();
        let (_tmp, dir) = temp("conduct");
        let path = dir.join("servers.dat");
        let mut list = ServerList::default();
        list.add(ServerEntry::new("Local", "127.0.0.1:25631"), false);
        list.add(ServerEntry::new("Other", "127.0.0.1:25631"), false);
        list.save(&path).unwrap();
        let mut m = Menu::new(
            Some(path.clone()),
            Accounts::disabled(),
            SettingsFile::transient(),
        );
        m.layout((1600, 900));
        m.open_servers((1600, 900));
        // No joiner here: the join ends at once, but the server joined is known.
        m.start_join("Local", "127.0.0.1:25631");
        let text = "Be kind. ʙᴇ ᴋɪɴᴅ. 日本語";
        let shown = |m: &Menu| matches!(m.screen, Screen::Form(FormKind::CodeOfConduct, ..));
        // Accepted once: asked again next time.
        m.code_of_conduct_arrived(text);
        assert!(shown(&m));
        m.act(Action::Confirm, None, &clip);
        assert_eq!(
            ServerList::load(&path).servers[0].accepted_code_of_conduct,
            0
        );
        m.code_of_conduct_arrived(text);
        assert!(shown(&m));
        // Accepted with "Don't Ask Again": kept as Java's hash of the text, by name and
        // address, and not asked again while it doesn't change.
        m.act(Action::Cycle, None, &clip);
        m.act(Action::Confirm, None, &clip);
        let saved = ServerList::load(&path);
        assert_eq!(saved.servers[0].accepted_code_of_conduct, java_hash(text));
        assert_eq!(saved.servers[1].accepted_code_of_conduct, 0);
        m.screen = Screen::Servers;
        m.code_of_conduct_arrived(text);
        assert!(!shown(&m));
        m.code_of_conduct_arrived("Be kinder.");
        assert!(shown(&m));
        // Declining forgets it.
        m.act(Action::Cycle, None, &clip);
        m.act(Action::Cancel, None, &clip);
        assert_eq!(
            ServerList::load(&path).servers[0].accepted_code_of_conduct,
            0
        );
    }

    /// In a world the server list and its icons are gone; back on the list it is read and
    /// pinged anew with the same row selected, also when the list was never opened (a join
    /// by address). The title lets it go for good.
    #[test]
    fn the_server_list_makes_way_for_a_world_and_comes_back() {
        let (_tmp, dir) = temp("servers-follow");
        let path = dir.join("servers.dat");
        let mut list = ServerList::default();
        for name in ["A", "B", "C"] {
            list.add(ServerEntry::new(name, "127.0.0.1:1"), false);
        }
        list.save(&path).unwrap();
        let mut m = Menu::new(
            Some(path.clone()),
            Accounts::disabled(),
            SettingsFile::transient(),
        );
        let scale = m.layout((1600, 900));
        m.open_servers((1600, 900));
        m.select_server(1);
        // Joining, it is kept: a Cancel goes back to it as it was.
        m.connecting_form(NetStage::Connecting);
        assert!(m.servers_follow(false, scale).is_none() && m.servers.is_some());
        m.enter_game();
        assert!(m.servers_follow(true, scale).is_some(), "to be closed");
        assert!(m.servers.is_none());
        for _ in 0..2 {
            assert!(m.servers_follow(true, scale).is_none() && m.servers.is_none());
        }
        // The session wrote to the file meanwhile.
        list.servers[2].name = "C2".into();
        list.save(&path).unwrap();
        m.leave();
        assert!(m.servers_follow(true, scale).is_none());
        let s = m.servers.as_ref().expect("the list again");
        assert_eq!(s.selected().map(|(i, _)| i), Some(1));
        assert_eq!(s.list.servers[2].name, "C2");
        m.screen = Screen::Title;
        assert!(m.servers_follow(false, scale).is_some() && m.servers.is_none());
        m.screen = Screen::Servers;
        assert!(m.servers_follow(false, scale).is_none());
        assert_eq!(m.servers.as_ref().and_then(|s| s.screen.selected()), None);
        // Opened over one still there, it is that one (its icons can't get lost).
        m.select_server(2);
        m.open_servers((1600, 900));
        assert_eq!(
            m.servers.as_ref().and_then(|s| s.screen.selected()),
            Some(2)
        );
    }

    #[test]
    fn a_face_nothing_shows_waits_without_its_texture() {
        let face = Face {
            size: 1,
            levels: vec![vec![9; 4]],
        };
        let mut f = FaceTexture::Ready(TextureId::MISSING, face.clone());
        assert_eq!(f.rest(), Some(TextureId::MISSING));
        assert!(matches!(&f, FaceTexture::Pending(kept) if *kept == face));
        assert_eq!(f.rest(), None);
        assert!(matches!(f, FaceTexture::Pending(_)));
    }

    #[test]
    fn add_edit_and_delete_servers_from_the_keyboard() {
        let (_tmp, dir) = temp("servers");
        let path = dir.join("servers.dat");
        let mut list = ServerList::default();
        list.add(ServerEntry::new("One", "127.0.0.1:1"), false);
        list.save(&path).unwrap();
        let clip = FakeClipboard::default();

        let mut m = Menu::new(
            Some(path.clone()),
            Accounts::disabled(),
            SettingsFile::transient(),
        );
        m.layout((1600, 900));
        assert_eq!(m.act(Action::Multiplayer, None, &clip), None);
        assert!(matches!(m.screen, Screen::Servers));
        // Down selects the first server; Enter would join it.
        press(&mut m, SCANCODE_DOWN, false, false, &clip);
        assert_eq!(m.servers.as_ref().unwrap().screen.selected(), Some(0));

        // Add Server: the name field has focus and takes text; V is just a letter.
        m.act(Action::AddServer, None, &clip);
        assert!(m.wants_text_input());
        m.text_input("Vanilla");
        // Done stays off until the address is valid.
        press(&mut m, SCANCODE_TAB, false, false, &clip);
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        assert!(matches!(m.screen, Screen::Form(..)), "no address yet");
        m.text_input("localhost:25570");
        // Copy and paste with the shortcut modifier.
        press(&mut m, SCANCODE_A, false, true, &clip);
        press(&mut m, SCANCODE_C, false, true, &clip);
        assert_eq!(clip.get().as_deref(), Some("localhost:25570"));
        press(&mut m, SCANCODE_END, false, false, &clip);
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        assert!(matches!(m.screen, Screen::Servers));
        let saved = ServerList::load(&path);
        assert_eq!(saved.servers.len(), 2);
        assert_eq!(saved.servers[1].name, "Vanilla");
        assert_eq!(saved.servers[1].ip, "localhost:25570");

        // Edit it: the resource pack choice cycles.
        m.servers.as_mut().unwrap().screen.select(Some(1));
        m.act(Action::EditServer, None, &clip);
        m.act(Action::Cycle, None, &clip);
        m.act(Action::Confirm, None, &clip);
        assert_eq!(
            ServerList::load(&path).servers[1].pack_status,
            PackStatus::Enabled
        );

        // Delete asks first; Escape cancels, confirming removes it.
        m.servers.as_mut().unwrap().screen.select(Some(0));
        press(&mut m, SCANCODE_DELETE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Form(FormKind::Delete(0), ..)));
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Servers));
        press(&mut m, SCANCODE_DELETE, false, false, &clip);
        m.act(Action::Confirm, None, &clip);
        let saved = ServerList::load(&path);
        assert_eq!(saved.servers.len(), 1);
        assert_eq!(saved.servers[0].name, "Vanilla");

        // Direct Connect keeps the address as a hidden server and joins it (here it
        // can't: no joiner); Escape goes back to the list, and from there to the title.
        m.act(Action::DirectConnect, None, &clip);
        m.text_input("direct.example");
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        assert_eq!(ServerList::load(&path).hidden[0].ip, "direct.example");
        assert_eq!(m.settings().last_server, "direct.example");
        assert!(matches!(m.screen, Screen::Form(FormKind::Disconnected, ..)));
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Servers));
        press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        assert!(matches!(m.screen, Screen::Title));
    }

    #[test]
    fn direct_connect_joins_a_saved_server_under_its_name() {
        let (_tmp, dir) = temp("servers");
        let path = dir.join("servers.dat");
        let mut list = ServerList::default();
        list.add(ServerEntry::new("doss", "siegelands.org"), false);
        list.add(ServerEntry::new("Minecraft Server", "other.example"), true);
        list.save(&path).unwrap();
        let clip = FakeClipboard::default();
        let mut m = Menu::new(
            Some(path.clone()),
            Accounts::disabled(),
            SettingsFile::transient(),
        );
        m.layout((1600, 900));
        m.act(Action::Multiplayer, None, &clip);
        // The same server as saved, written otherwise: the host's case and the default
        // port don't matter.
        for typed in ["siegelands.org", "Siegelands.ORG", " siegelands.org:25565"] {
            m.act(Action::DirectConnect, None, &clip);
            press(&mut m, SCANCODE_A, false, true, &clip);
            m.text_input(typed);
            press(&mut m, SCANCODE_RETURN, false, false, &clip);
            assert_eq!(
                (m.server_name.as_str(), m.server_address.as_str()),
                ("doss", "siegelands.org"),
                "{typed:?}"
            );
            press(&mut m, SCANCODE_ESCAPE, false, false, &clip);
        }
        // Nothing new is remembered; another port is another server.
        assert_eq!(ServerList::load(&path).hidden.len(), 1);
        m.act(Action::DirectConnect, None, &clip);
        press(&mut m, SCANCODE_A, false, true, &clip);
        m.text_input("siegelands.org:25570");
        press(&mut m, SCANCODE_RETURN, false, false, &clip);
        assert_eq!(m.server_name, "Minecraft Server");
        assert_eq!(ServerList::load(&path).hidden[0].ip, "siegelands.org:25570");
    }
}
