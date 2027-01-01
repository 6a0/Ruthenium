//! One session with a server, on the game thread (`ClientConfigurationPacketListenerImpl`,
//! `ClientCommonPacketListenerImpl` and, for now, the switch parts of
//! `ClientPacketListener`).
//!
//! The connection's thread does the login and answers what vanilla answers on its network
//! thread (keep-alives, chunk batches); this thread takes every other packet in order and
//! answers the ones vanilla answers on its main thread: pings (the "transactions"
//! anticheats time), known packs, cookies, resource packs. The menus hear about it through
//! [`SessionEvent`]s and answer the code of conduct.
//!
//! Frames: this thread runs in step with the main thread's frames, as vanilla's single
//! main thread does. The main thread sends each frame with its input
//! ([`Session::frame`]), and the frame runs in `Minecraft.runTick`'s order: the ticks
//! due are counted, every packet that has arrived is handled
//! (`PacketProcessor.processQueuedPackets`), the frame's input is taken in, the ticks
//! run, and the mouse turns the camera (`handleAccumulatedMovement`). So packets are
//! answered when vanilla would answer them, once per frame, never the moment they arrive.
//!
//! Known packs: the client answers with the packs it has of those the server lists, in
//! the server's order (`KnownPacksManager.trySelectingPacks`); the caller passes the
//! packs of the imported game ([`SessionOptions::known_packs`]), or none without it, in
//! which case the server sends every registry entry in full.
//!
//! Chat (`sendChat`, `sendCommand`): messages and commands the menus hand over
//! ([`Session::send_chat`]) go out with what the player has seen of the chat, signed by a
//! chat session made at each login on an online-mode server once the signed-in player's
//! key pair is had ([`SessionOptions::profile_keys`]; see [`crate::chat`]); a command
//! is parsed against the server's commands to find its arguments to sign
//! ([`crate::command`]).
//!
//! Server resource packs: see [`packs`] (the prompt, the downloads, the statuses) and
//! [`crate::server_pack`] (vanilla's manager); the client reloads its resources when
//! asked ([`SessionEvent::ReloadResources`]).
//!
//! Transfers: see [`transfer`] (the session ends, and says where to go next with the
//! cookies; the client follows).
//!
//! Dialogs and server links: see [`dialogs`].

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ruthenium_net::connection::{
    Budget, Closed, ConnectOptions, Connection, Event, Local, Protocol, Reason, Stage,
};
use ruthenium_protocol::commands::CommandTree;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::packets::configuration::{self as cfg, RegistryEntry, RegistryTags};
use ruthenium_protocol::packets::{
    ClientInformation, Common, KnownPack, MainHand, play, read_brand,
};

use crate::avatar::{SkinSource, Swing};
use crate::biome::Climate;
use crate::blocks::{BlockTags, Blocks};
use crate::clock::{self, TickClock};
use crate::effect::Effect;
use crate::entity::leash::find_holders;
use crate::entity::{Entities, EntityTypes, Local as LocalInfo, PlayerInfos, Teams, TickContext};
use crate::environment::{Clocks, Environment, LocalRegistries};
use crate::first_person::{self, Destruction};
use crate::fov::{self, EyeEase, FovEase, FovInputs};
use crate::handoff::{Handoff, HandoffStats, Item, Limits, Take, Taken};
use crate::hud_text::{ChatTypes, HudTextState};
use crate::input::next_scroll_selection;
use crate::interact::{self, GameMode, UseKeys};
use crate::inventory::Hand;
use crate::item::{GlobalPos, Items};
use crate::item_name::translation;
use crate::level_load::LevelLoad;
use crate::light::LightTable;
use crate::packet_check::PacketChecker;
use crate::pick;
use crate::player::{Env, Keys, LocalPlayer, Others, Pose};
use crate::predict::Predictions;
use crate::scene::Target;
use crate::scene::{
    DEFAULT_DIRTY_CAPACITY, Dims, EntityRecord, Frame, MAX_ENTITIES, Scene, ScenePublisher,
};
use crate::scoreboard::Scoreboard;
use crate::weather::Weather;
use crate::world::{BiomeInfo, ChunkPacket, Level, global_bits};

mod advancements;
mod camera;
mod containers;
mod creative;
mod debug_keys;
mod debug_screen;
mod dialogs;
mod enchant_book;
mod game_mode_switcher;
mod music;
mod options;
mod perspective;
pub use debug_keys::{
    DebugAction, debug_feedback, debug_translated, debug_translation, debug_warning, version_lines,
};
pub use dialogs::{DIALOG as DIALOG_REGISTRY, DialogContext};
pub use enchant_book::EnchantBook;
mod living_sounds;
mod packs;
mod particle_events;
mod particles;
mod portals;
pub use portals::PortalScreen;
mod recipe_book;
mod stations;
mod suggest;
mod tooltips;
mod transfer;
mod work;

pub use containers::{At, ContainerView, Pointer, ScreenInput};
pub use packs::{
    DownloadProgress, KeptPacks, MAX_ACTIVE, MAX_PROMPTED, MAX_TRACKED, PackPrompt, PackToast,
    ResourceReload, ServerPackSetup, download_headers,
};
pub use recipe_book::RecipeBookDraw;
use ruthenium_protocol::profile::ResolvableProfile;
pub use stations::{
    BEACON_EFFECTS, Button, ButtonKind, EnchantClue, StationView, book_access, book_pages,
    set_writable_book_pages, writable_book_pages,
};
pub use suggest::{SuggestAnswer, SuggestData};
pub use tooltips::ItemTooltip;
pub use transfer::Transfer;

#[derive(Debug)]
pub struct SessionOptions {
    pub connect: ConnectOptions,
    /// The data packs the client has (the imported game's), offered back when the server
    /// lists them.
    pub known_packs: Vec<KnownPack>,
    /// What the local player's movement needs from the prepared game; without it the
    /// player doesn't move or send movement.
    pub physics: Option<Physics>,
    /// Where the session's sounds go (none: silent).
    pub sound: crate::sound::GameSounds,
    /// The signed-in player's chat key pair (none: chat goes unsigned, as without a
    /// Microsoft account).
    pub profile_keys: Option<Arc<dyn crate::chat::ProfileKeySource>>,
    /// Mojang's services' keys, which other players' chat keys are checked against (none:
    /// players' messages can't be verified, as without them).
    pub services_keys: Option<Arc<dyn crate::secure_chat::ServicesKeys>>,
    /// The server list's setting for the server's resource packs, and where they go.
    pub server_packs: ServerPackSetup,
    /// The session's level is drawn: the player counts as loaded once the camera's
    /// section is seen drawn ([`Session::camera_section_shown`]), as in vanilla. Without
    /// it (nothing draws the level) the player's chunk having arrived is enough.
    pub drawn: bool,
}

/// The prepared game's data movement uses.
#[derive(Debug, Clone)]
pub struct Physics {
    pub blocks: std::sync::Arc<Blocks>,
    /// Entity types: sizes, update intervals, synched-data fields.
    pub entity_types: std::sync::Arc<EntityTypes>,
    /// Vanilla's dimension types by name, for servers that send them as known-pack
    /// entries without data.
    pub dimension_types: HashMap<String, DimensionType>,
    /// Items: their classes and default components.
    pub items: std::sync::Arc<Items>,
    /// Vanilla's block transformers by name, for servers that send them as known-pack
    /// entries without data.
    pub block_transformers: std::sync::Arc<crate::use_on::Transformers>,
    /// Vanilla's enchantments by name, for servers that send them as known-pack
    /// entries without data.
    pub enchantments: std::sync::Arc<crate::enchantment::Enchantments>,
    /// Vanilla's biomes' climates by name, for servers that send them as known-pack
    /// entries without data.
    pub biomes: HashMap<String, crate::biome::Climate>,
    /// Vanilla's dimension types, timelines, world clocks and biomes as their files
    /// define them, for the environment of a server that names them without data.
    pub registries: Arc<LocalRegistries>,
}

/// What movement needs from a dimension type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DimensionType {
    pub min_y: i32,
    pub height: i32,
    /// The `minecraft:gameplay/fast_lava` environment attribute.
    pub fast_lava: bool,
    /// `has_skylight` and `has_ceiling`: whether it can rain there.
    pub has_skylight: bool,
    pub has_ceiling: bool,
}

impl DimensionType {
    /// The environment attribute that speeds lava up.
    pub const FAST_LAVA: &str = "minecraft:gameplay/fast_lava";
}

/// What the menus hear.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    Stage(Stage),
    LoggedIn {
        name: String,
    },
    /// The player's own entry in the player list came under another name than before
    /// (a server's nickname plugin takes it out and adds it again): what the player is
    /// called now, which Nick Hider hides as well as the login's.
    Renamed {
        name: String,
    },
    /// The server's code of conduct: answer with [`Session::answer_code_of_conduct`].
    CodeOfConduct(String),
    /// The configuration is done and play has begun (again, after a reconfiguration).
    Playing,
    /// The player is in the world: the client told the server it has loaded.
    Loaded,
    /// The server went back to configuration (a server switch behind a proxy, a data pack
    /// reload).
    Reconfiguring,
    /// The server doesn't enforce secure chat (or the client can't check it): vanilla's
    /// toast that messages may be modified (`UNSECURE_SERVER_WARNING`), once a connection.
    UnsecureServer,
    /// The local player died and the death screen opened (`DeathScreen`): why (`None`
    /// when the client found the player dead with no screen open), whether the world is
    /// hardcore (Spectate World instead of Respawn) and the score. Its buttons wait for
    /// [`SessionEvent::RespawnReady`]; Respawn is [`Session::respawn`].
    Died {
        cause: Option<ruthenium_protocol::nbt::Tag>,
        hardcore: bool,
        score: i32,
    },
    /// The death screen's buttons work now, 20 ticks after it opened.
    RespawnReady,
    /// The quit confirmation the death screen's Title Screen opened
    /// ([`Session::ask_to_quit_after_death`]) has its buttons working now, 20 ticks
    /// after it opened (`ConfirmScreen.setDelay`).
    QuitConfirmReady,
    /// The quit confirmation's Respawn closed it and found no death screen to open
    /// (`gui.setScreen(null)` with the player alive, or asking to respawn at once):
    /// the world shows.
    DeathScreenClosed,
    /// The player lies in a bed and the bed screen opened (`InBedChatScreen`): Leave
    /// Bed is [`Session::leave_bed`].
    InBed,
    /// The player is out of bed and the bed screen closed.
    WokeUp,
    /// The server brought the player back (`handleRespawn`): the death screen closes and
    /// the level loads; [`SessionEvent::Loaded`] follows. In the `same_level` that is
    /// a matter of ticks, unless the player comes back far from where it was.
    Respawned {
        same_level: bool,
    },
    /// A container screen opened (the inventory, a chest...): its events go to
    /// [`Session::screen_input`] and it is drawn from [`Session::container_view`].
    ContainerOpened,
    /// The container screen closed.
    ContainerClosed,
    /// The server closed the screen (`handleContainerClose`: `clientSideCloseContainer`
    /// closes whatever is open, `setScreen(null)`): the client's own (the chat, the Game
    /// Menu, a dialog) go too. It comes before what the session's own screens do then.
    ScreenClosed,
    /// The player is in a nether portal while the client shows a screen of its own that
    /// portals close ([`PortalScreen::Closes`]): it closes to the world, if it still
    /// shows.
    PortalClosedScreen,
    /// The creative inventory's search box copied or cut this to the clipboard.
    Clipboard(String),
    /// A debug key (F3 + C, F3 + I) copied this to the clipboard (`setClipboard`).
    DebugClipboard(String),
    /// The server offered resource packs and the player is asked
    /// (`addOrUpdatePackPrompt`): show the prompt, or update the one showing. Answer with
    /// [`Session::answer_pack_prompt`].
    PackPrompt(PackPrompt),
    /// The prompt was answered: the server list entry's Server Resource Packs setting is
    /// this now (`ServerData.setResourcePackStatus`, `ServerList.saveSingleServer`).
    PackStatus(ruthenium_net::server_list::PackStatus),
    /// The packs' download toast changed.
    PackToast(PackToast),
    /// Load the game's resources again with these server packs over vanilla's
    /// (`reloadResourcePacks`); say how it went with [`Session::resources_reloaded`].
    ReloadResources(ResourceReload),
    /// The server transferred the player: the session's [`SessionEvent::Closed`] comes
    /// next, and the client connects there with the cookies (`handleTransfer`).
    Transfer(Transfer),
    /// The server shows a dialog (`handleShowDialog`), looked up in the registry if it
    /// named one.
    ShowDialog(Arc<ruthenium_protocol::dialog::Dialog>),
    /// The server took its dialog away (`handleClearDialog`).
    ClearDialog,
    /// `ClientPacketListener.handleOpenBook`: the server asked to open the book held in
    /// a hand (`BookViewScreen.BookAccess.fromItem` was non-null).
    OpenBookView {
        pages: Arc<[Arc<ruthenium_protocol::nbt::Tag>]>,
    },
    /// `LocalPlayer.openItemGui`: the player used an item with `writable_book_content`
    /// in `hand`, opening `BookEditScreen` client-side.
    OpenBookEdit {
        hand: crate::inventory::Hand,
        pages: Vec<String>,
        owner: String,
    },
    /// `LocalPlayer.openMinecartCommandBlock`: a command block minecart was clicked,
    /// opening `MinecartCommandBlockEditScreen` client-side.
    OpenCommandCart {
        entity: i32,
        cart: crate::entity::CommandCart,
    },
    /// The minecart's last output, for its screen as it shows it again
    /// ([`Session::command_cart_track`]).
    CommandCartOutput {
        entity: i32,
        output: Option<Arc<ruthenium_protocol::nbt::Tag>>,
    },
    /// The minecart whose screen opened last is gone, and so its screen
    /// (`AbstractCommandBlockEditScreen.tick`).
    CommandCartGone {
        entity: i32,
    },
    /// `ClientAdvancements.update` earned a toast (`AdvancementToast`): the advancement's
    /// display.
    AdvancementToast(Arc<crate::advancements::Display>),
    /// `RecipeToast.addOrUpdate`: the server notified of a recipe; what it is made at
    /// and what it makes.
    RecipeToast {
        station: crate::item::Stack,
        result: crate::item::Stack,
    },
    /// `handleSelectAdvancementsTab`: the tab to show (its root's id; `None` for none
    /// or one the tree doesn't have), without telling the server.
    AdvancementsSelectTab(Option<Arc<str>>),
    /// The last event.
    Closed(Closed),
}

/// What the menus ask of the session, taken in order with the frames.
#[derive(Debug)]
enum Command {
    /// A bug in the game thread, for the test of what is left after one.
    #[cfg(test)]
    Break,
    CodeOfConduct(bool),
    /// The death screen's Respawn (or Spectate World) button.
    Respawn,
    /// The death screen's Title Screen, asking first.
    AskToQuit,
    /// The quit confirmation's Respawn.
    RespawnFromQuitConfirm,
    /// The bed screen's Leave Bed button.
    LeaveBed,
    /// A chat message or, with its slash, a command, made tidy
    /// ([`crate::chat::normalize`]).
    Chat(String),
    /// The pack prompt's answer (`None`: put away without one).
    PackPrompt(Option<bool>),
    /// The client's reload of the resources ended (it worked or not).
    ResourcesReloaded(bool),
    /// A dialog's command, sent as it is.
    DialogRun(String),
    /// A dialog's custom click action.
    DialogCustom(String, Option<ruthenium_protocol::nbt::Tag>),
    /// A question for the server about a command's suggestions
    /// (`ServerboundCommandSuggestionPacket`): its id and the command as typed.
    Suggest(i32, String),
    /// `ServerboundSeenAdvancementsPacket`: the advancements screen opened a tab or closed.
    SeenAdvancements(ruthenium_protocol::advancement::SeenAdvancements),
    /// `ServerboundEditBookPacket`: saves or signs the writable book held in `hand`.
    EditBook {
        hand: crate::inventory::Hand,
        pages: Vec<String>,
        title: Option<String>,
    },
    /// The button of a command block minecart's screen that keeps its last output.
    TrackCommandCart {
        entity: i32,
        on: bool,
    },
    /// `ServerboundSetCommandMinecartPacket`.
    SetCommandCart {
        entity: i32,
        command: String,
        track_output: bool,
    },
}

/// The death screen as the session keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeathScreen {
    /// `DeathScreen`: the ticks since it opened (`delayTicker`); its buttons work from
    /// the 20th.
    Open(u32),
    /// `DeathScreen.TitleConfirmScreen` in its place: the ticks left before its buttons
    /// (and Escape) work (`ConfirmScreen.setDelay(20)`).
    QuitConfirm(u32),
}

/// The local camera for drawing: the latest frame, and where the player looks once
/// the turns the game thread hasn't taken in yet are applied to it.
#[derive(Debug, Clone)]
pub struct Camera {
    pub frame: Arc<Frame>,
    pub y_rot: f32,
    pub x_rot: f32,
    /// Turns applied on top of the frame's rotation.
    pub turns_ahead: usize,
}

/// Batched main-loop options pushed to [`Session::sync_frame_options`] only when changed.
#[derive(Debug, Clone)]
pub struct FrameOptions {
    pub screen_open: bool,
    pub portal_screen: PortalScreen,
    pub bed_screen_keys: Option<Keys>,
    pub fov_effects: f32,
    pub particles: (ruthenium_protocol::packets::ParticleStatus, bool),
    /// Ruthenium's Weather option (rain and snow, and the rain's splashes) and vanilla's
    /// Weather Radius.
    pub weather: bool,
    pub weather_radius: i32,
    pub operator_items_tab: bool,
    pub sprint_window: i32,
    pub auto_jump: bool,
    pub only_show_secure_chat: bool,
    pub chat_options: (ruthenium_protocol::packets::ChatVisibility, f64),
    pub tooltip_options: (bool, bool),
    pub language: Option<Arc<HashMap<String, String>>>,
}

/// Batched mod options pushed to [`Session::sync_mod_options`] only when profile/policy changes.
#[derive(Debug, Clone, Copy)]
pub struct ModOptions {
    pub weather_goal: Option<[f32; 2]>,
    pub weather_strikes: bool,
    pub chat_keep: crate::hud_text::ChatKeep,
    pub nick_default_skin: bool,
    pub hud_hidden: bool,
    pub precise_ping: bool,
    pub precise_ping_clock: Option<i64>,
    pub hit_sounds: crate::hits::HitSounds,
}

/// What the player did during one frame on the main thread.
#[derive(Debug, Default)]
struct FrameInput {
    /// The movement keys held as the frame's events left them (none while a screen is
    /// open).
    keys: Keys,
    /// While the main thread shows the bed screen, the movement keys held should it
    /// close to the world ([`Session::set_bed_screen_keys`]).
    bed_screen_keys: Option<Keys>,
    /// Hotbar key presses, by slot (`KeyMapping.click`).
    hotbar_clicks: [u32; 9],
    /// The use and attack keys held, and presses of the use, swap-hands and attack keys.
    use_down: bool,
    use_clicks: u32,
    swap_clicks: u32,
    attack_down: bool,
    attack_clicks: u32,
    /// Presses of the drop and pick block keys, and whether Ctrl is held.
    drop_clicks: u32,
    pick_clicks: u32,
    control_down: bool,
    /// Presses of Select On Hotbar (the spectator menu's key, the middle button).
    spectator_hotbar_clicks: u32,
    /// A screen is open over the world (keys and clicks aren't read).
    screen_open: bool,
    /// What a portal does to the screen shown, when the main thread said this frame.
    portal_screen: Option<PortalScreen>,
    /// The player list's key is held.
    player_list: bool,
    /// Presses of Toggle Spectator Shader Effects, and whether Highlight Players is
    /// held.
    spectator_effect_toggles: u32,
    spectator_outlines: bool,
    /// The game was paused this frame (`pauseGame`): breaking stops.
    paused: bool,
    /// Scroll-wheel notches, in order, and each event's vertical notches (what a
    /// spectator's flying speed reads), as long as [`Self::scrolls`].
    scrolls: Vec<i32>,
    scroll_ys: Vec<i32>,
    /// The frame's turn of the camera (`Entity.turn`'s amounts), after its ticks.
    turns: Vec<(f64, f64)>,
    /// The FOV Effects option, when it was set this frame.
    fov_effects: Option<f32>,
    /// The FOV Changer module's shares of the causes (`None`: the module is off), when
    /// they were set this frame.
    fov_causes: Option<Option<fov::FovCauses>>,
    /// The Weather Changer's rain and thunder (`None`: the module is off), when they
    /// were set this frame.
    weather_goal: Option<Option<[f32; 2]>>,
    /// Whether the Weather Changer's storm strikes by itself, when set this frame.
    weather_strikes: Option<bool>,
    /// The Advanced Tooltips option and the tooltips' development switch, when they
    /// were set this frame; and the option as the debug key changed it.
    tooltip_options: Option<(bool, bool)>,
    tooltip_announce: Option<bool>,
    /// F3 + F4's switcher closed on a game mode, and the debug keys' lines for the chat
    /// (their translation keys), this frame.
    game_mode_switch: Option<i32>,
    debug_feedback: Vec<&'static str>,
    /// The Particles option and the particles' development switch, when set this frame.
    particles: Option<(ruthenium_protocol::packets::ParticleStatus, bool)>,
    /// The options were saved this frame: what the server is to be told of them.
    information: Option<ClientInformation>,
    /// The Sprint Window option, when it was set this frame.
    sprint_window: Option<i32>,
    /// The Auto-Jump option, when it was set this frame.
    auto_jump: Option<bool>,
    /// How the chat is kept (the Chat module), when it was set this frame.
    chat_keep: Option<crate::hud_text::ChatKeep>,
    /// Only Show Secure Chat, when it was set this frame.
    secure_only_show: Option<bool>,
    /// The Chat option and Chat Delay (seconds), when they were set this frame.
    chat_options: Option<(ruthenium_protocol::packets::ChatVisibility, f64)>,
    /// The chat's "pending" line was clicked this frame.
    chat_accept_next: bool,
    /// Whether Nick Hider shows the player's own skin as the default skin for its id,
    /// when it was set this frame.
    nick_default_skin: Option<bool>,
    /// Whether the Precise Ping module is on, when it was set this frame.
    precise_ping: Option<bool>,
    /// Whether the HUD is hidden (F1), when it was set this frame.
    hud_hidden: Option<bool>,
    /// Vanilla's clock (`System.nanoTime`) as the client read it this frame, for the
    /// Precise Ping module's requests.
    precise_ping_clock: Option<i64>,
    /// The Hit Indicator's sounds, when they were set this frame.
    hit_sounds: Option<crate::hits::HitSounds>,
    /// Presses of the inventory key in the world.
    inventory_clicks: u32,
    /// The language stacks' names are read in, when it was set this frame.
    language: Option<Arc<HashMap<String, String>>>,
    /// A container screen's events, in order.
    screen_inputs: Vec<ScreenInput>,
    /// The pointer over a screen as the frame ends, and whether it moved with a button
    /// held (a drag).
    pointer: Option<Pointer>,
    drag: bool,
    /// What the creative inventory reads of the window.
    creative: creative::CreativeInput,
    /// The Weather Radius option (3 to 10) and whether the weather is drawn at all, when
    /// they were set this frame.
    ambient_weather: Option<(i32, bool)>,
    /// Presses of Toggle Perspective (F5), and the view a new session starts with.
    perspective_clicks: u32,
    perspective: Option<crate::perspective::CameraType>,
    /// The debug keys' work, in order.
    debug_actions: Vec<debug_keys::DebugAction>,
}

/// The persistent held-input state carried across frames.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct HeldInput {
    keys: Keys,
    bed_screen_keys: Option<Keys>,
    use_down: bool,
    attack_down: bool,
    control_down: bool,
    screen_open: bool,
    player_list: bool,
    spectator_outlines: bool,
    save_down: bool,
    load_down: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct HudTickFingerprint {
    loaded: bool,
    bed_screen: bool,
    death_screen: bool,
    survival: bool,
    spectator: bool,
    creative: bool,
    camera_type: crate::perspective::CameraType,
    health: f32,
    max_health: f32,
    absorption: f32,
    damage_cooldown: i32,
    armor: i32,
    food: i32,
    saturation: f32,
    air: i32,
    eye_in_water: bool,
    ticks_frozen: i32,
    experience_level: i32,
    experience_progress: f32,
    selected_slot: i32,
    attack_strength: f32,
    using: bool,
    scoping: bool,
    dead: bool,
    death_time: i32,
    destroying: bool,
    destroy_progress: f32,
    effects_animate: bool,
    /// How many effects have too long left to be ordered by it.
    long_effects: usize,
    cooldowns_nonempty: bool,
    portal_active: bool,
    item_activation_active: bool,
    riding: bool,
    hits: crate::hits::HitLog,
    abilities: (bool, bool, bool, bool),
}

impl HudTickFingerprint {
    fn is_animating(&self, hud_ticks: i32) -> bool {
        let hit_fading = self
            .hits
            .last
            .is_some_and(|l| (0..=40).contains(&hud_ticks.wrapping_sub(l.tick)));
        (self.survival
            && (self.health <= 4.0
                || self.saturation <= 0.0
                || self.air < crate::hud::MAX_AIR
                || self.eye_in_water
                || self.damage_cooldown > 0))
            || self.ticks_frozen > 0
            || self.effects_animate
            || self.cooldowns_nonempty
            || self.portal_active
            || self.item_activation_active
            || self.riding
            || self.using
            || self.death_screen
            || self.dead
            || self.spectator
            || hit_fading
    }
}

impl FrameInput {
    fn held(&self) -> HeldInput {
        HeldInput {
            keys: self.keys,
            bed_screen_keys: self.bed_screen_keys,
            use_down: self.use_down,
            attack_down: self.attack_down,
            control_down: self.control_down,
            screen_open: self.screen_open,
            player_list: self.player_list,
            spectator_outlines: self.spectator_outlines,
            save_down: self.creative.save_down,
            load_down: self.creative.load_down,
        }
    }

    /// True if this frame carries any discrete event, click, scroll, or option update
    /// other than pure camera yaw/pitch turns.
    fn has_non_turn_transient_input(&self) -> bool {
        self.hotbar_clicks != [0; 9]
            || self.use_clicks != 0
            || self.swap_clicks != 0
            || self.attack_clicks != 0
            || self.drop_clicks != 0
            || self.pick_clicks != 0
            || self.spectator_hotbar_clicks != 0
            || self.portal_screen.is_some()
            || self.spectator_effect_toggles != 0
            || self.paused
            || !self.scrolls.is_empty()
            || !self.scroll_ys.is_empty()
            || self.fov_effects.is_some()
            || self.fov_causes.is_some()
            || self.weather_goal.is_some()
            || self.weather_strikes.is_some()
            || self.tooltip_options.is_some()
            || self.tooltip_announce.is_some()
            || self.game_mode_switch.is_some()
            || !self.debug_feedback.is_empty()
            || self.particles.is_some()
            || self.information.is_some()
            || self.sprint_window.is_some()
            || self.auto_jump.is_some()
            || self.chat_keep.is_some()
            || self.secure_only_show.is_some()
            || self.chat_options.is_some()
            || self.chat_accept_next
            || self.nick_default_skin.is_some()
            || self.precise_ping.is_some()
            || self.hud_hidden.is_some()
            || self.precise_ping_clock.is_some()
            || self.hit_sounds.is_some()
            || self.inventory_clicks != 0
            || self.language.is_some()
            || !self.screen_inputs.is_empty()
            || self.pointer.is_some()
            || self.drag
            || self.creative.language.is_some()
            || self.creative.operator_tab.is_some()
            || self.ambient_weather.is_some()
            || self.perspective_clicks != 0
            || self.perspective.is_some()
            || !self.debug_actions.is_empty()
    }

    /// True if this frame carries any discrete event, click, turn, scroll, or option update.
    fn has_transient_input(&self) -> bool {
        !self.turns.is_empty() || self.has_non_turn_transient_input()
    }
}

/// The local player as of the last tick, for the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerView {
    pub dimension: String,
    pub position: [f64; 3],
    pub y_rot: f32,
    pub x_rot: f32,
    pub on_ground: bool,
    pub sprinting: bool,
    pub pose: Pose,
    pub flying: bool,
    pub game_type: i32,
    /// The effects on the player: (registry id, amplifier, ticks left or -1).
    pub effects: Vec<(i32, i32, i32)>,
    pub health: f32,
    pub food: i32,
    pub selected_slot: i32,
    /// The stacks in the hands (`id*count`, empty as "").
    pub main_hand: String,
    pub off_hand: String,
    /// The item being used: the hand, the item and the ticks left.
    pub using: Option<(&'static str, String, i32)>,
    /// The attack's charge (`getAttackStrengthScale(0)`, what the attack indicator
    /// shows), 0 to 1.
    pub attack_strength: f32,
    /// The block being broken and how far (`destroyProgress`, 0 to 1).
    pub breaking: Option<([i32; 3], f32)>,
    pub chunks: usize,
    /// The frames the game thread has taken (each frame handed over, also those a login
    /// held up) and the client ticks it has run since the session began, for tools that
    /// key input by tick. The view is set last in a frame: when it shows a frame count,
    /// what that frame published ([`Session::scene`]) is there too.
    pub frames: u64,
    pub ticks: u64,
    /// Other entities the client tracks.
    pub entities: usize,
    /// Whether the player has loaded into the level.
    pub loaded: bool,
}

#[derive(Debug, Default)]
struct InputSlot {
    input: FrameInput,
    /// The last pushed frame's timestamp and held state, for idle-frame gating.
    last_sent: Option<(Instant, HeldInput)>,
}

impl std::ops::Deref for InputSlot {
    type Target = FrameInput;
    fn deref(&self) -> &FrameInput {
        &self.input
    }
}

impl std::ops::DerefMut for InputSlot {
    fn deref_mut(&mut self) -> &mut FrameInput {
        &mut self.input
    }
}

/// A session on the game thread. Dropping it disconnects.
pub struct Session {
    /// The frames' input and the controls, numbered, on their way to the game thread.
    handoff: Arc<Handoff<FrameInput, Command>>,
    events: Receiver<SessionEvent>,
    /// [`SessionEvent::Closed`] has been given to the caller of [`Session::poll`].
    closed_told: std::cell::Cell<bool>,
    /// The input of the frame under way, sent with [`Session::frame`], plus idle-gate state.
    input: Mutex<InputSlot>,
    view: Arc<Mutex<Option<Arc<PlayerView>>>>,
    view_sequence: Arc<std::sync::atomic::AtomicU64>,
    container_view: Arc<Mutex<Option<Arc<ContainerView>>>>,
    /// What the game thread publishes for drawing.
    scene: Scene,
    /// The turns handed over, each with its frame's number, until a published frame
    /// has them in its rotation.
    turns: Mutex<VecDeque<(u64, f64, f64)>>,
    has_pending_turns: std::sync::atomic::AtomicBool,
    has_input_turns: std::sync::atomic::AtomicBool,
    pushed_frames: std::sync::atomic::AtomicU64,
    processed_frames: Arc<std::sync::atomic::AtomicU64>,
    thread: Option<JoinHandle<()>>,
    /// The server packs the game thread hands on with a transfer in play.
    kept: packs::KeptPacks,
    /// What dialogs read of the game thread.
    dialogs: dialogs::SharedDialogs,
    /// What the command suggestions read, and the connection's question ids.
    suggest: Arc<Mutex<suggest::Shared>>,
    /// The advancements as the game thread last published them.
    advancements: advancements::SharedAdvancements,
    suggest_asks: Mutex<crate::command::suggest::Asks>,
    /// The prepared game's blocks, which a detached camera stops at
    /// ([`Session::perspective_place`]).
    blocks: Option<Arc<Blocks>>,
    /// Client simulation ticks executed so far (lock-free, updated on the game thread).
    ticks: Arc<std::sync::atomic::AtomicU64>,
    /// The last wait for the camera's section that was answered
    /// ([`Session::camera_section_shown`]).
    section_shown: Arc<std::sync::atomic::AtomicU64>,
    debug_screen: Arc<crate::debug_screen::DebugShared>,
}

/// Turns kept for [`Session::camera`] at most (the oldest go first).
const MAX_PENDING_TURNS: usize = 8192;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}

impl Session {
    pub fn start(options: SessionOptions) -> std::io::Result<Session> {
        let information = options.connect.information.clone();
        let identity = (
            options.connect.identity.name.clone(),
            options.connect.identity.id,
        );
        // A transfer's cookies answer this session's requests too, and grow with it.
        let cookies = options
            .connect
            .transfer
            .as_ref()
            .map(|t| t.cookies.clone())
            .unwrap_or_default();
        let connection = Connection::open(options.connect)?;
        Session::with_connection(
            connection,
            options.known_packs,
            options.physics,
            information,
            identity,
            options.sound,
            options.profile_keys,
            options.services_keys,
            options.server_packs,
            cookies,
            options.drawn,
        )
    }

    /// A session on a connection with nothing on the other end but the returned
    /// [`Remote`](ruthenium_net::connection::Remote), for other crates' tests of what the
    /// menus do with a session (the advancements screen's keys).
    #[doc(hidden)]
    pub fn advancement_test_session() -> (Session, ruthenium_net::connection::Remote) {
        let (connection, remote) = Connection::detached();
        let session = Session::with_connection(
            connection,
            Vec::new(),
            None,
            ClientInformation::default(),
            (String::from("Player"), 0),
            crate::sound::GameSounds::default(),
            None,
            None,
            ServerPackSetup::default(),
            HashMap::new(),
            false,
        )
        .expect("a detached session");
        (session, remote)
    }

    /// A session on a connection that is already open.
    #[allow(clippy::too_many_arguments)]
    fn with_connection(
        connection: Connection,
        known_packs: Vec<KnownPack>,
        physics: Option<Physics>,
        information: ClientInformation,
        identity: (String, u128),
        sound: crate::sound::GameSounds,
        profile_keys: Option<Arc<dyn crate::chat::ProfileKeySource>>,
        services_keys: Option<Arc<dyn crate::secure_chat::ServicesKeys>>,
        server_packs: ServerPackSetup,
        cookies: HashMap<String, Vec<u8>>,
        drawn: bool,
    ) -> std::io::Result<Session> {
        let handoff = Arc::new(Handoff::new(Limits::default()));
        let (publisher, scene) = Scene::new(DEFAULT_DIRTY_CAPACITY);
        let (tx, events) = channel();
        if physics.is_none() {
            eprintln!("[session] no prepared game: the player won't move or send movement");
        }
        let view = Arc::new(Mutex::new(None));
        let game_view = view.clone();
        let view_sequence = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let game_view_sequence = view_sequence.clone();
        let container_view = Arc::new(Mutex::new(None));
        let game_container_view = container_view.clone();
        let game_handoff = handoff.clone();
        let kept = packs::KeptPacks::default();
        let handover = kept.clone();
        let dialogs = dialogs::SharedDialogs::default();
        let game_dialogs = dialogs.clone();
        let suggest = Arc::new(Mutex::new(suggest::Shared::default()));
        let game_suggest = suggest.clone();
        let advancements = advancements::SharedAdvancements::default();
        let game_advancements = advancements.clone();
        let ticks = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let game_ticks = ticks.clone();
        let processed_frames = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let game_frames = processed_frames.clone();
        let section_shown = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let game_section_shown = section_shown.clone();
        let debug_screen = Arc::new(crate::debug_screen::DebugShared::default());
        let game_debug_screen = debug_screen.clone();
        let blocks = physics.as_ref().map(|p| p.blocks.clone());
        let thread = std::thread::Builder::new()
            .name("game".into())
            .spawn(move || {
                let _end = EndOnDrop(&game_handoff);
                let mut game =
                    Game::new(connection, known_packs, physics, tx, publisher, information);
                game.local_name = identity.0;
                game.local_uuid = identity.1;
                game.view = game_view;
                game.view_sequence = game_view_sequence;
                game.container_view = game_container_view;
                game.sounds = sound;
                game.profile_keys = profile_keys;
                game.secure_chat.services = services_keys;
                game.packs = packs::Packs::for_session(server_packs);
                game.handover = handover;
                game.cookies = cookies;
                game.dialogs = game_dialogs;
                game.suggest.shared = game_suggest;
                game.advancements_shared = game_advancements;
                game.ticks_counter = game_ticks;
                game.frames_counter = game_frames;
                game.drawn = drawn;
                game.section_shown = game_section_shown;
                game.debug_screen.shared = game_debug_screen;
                game.run_contained(&game_handoff);
            })?;
        Ok(Session {
            handoff,
            events,
            closed_told: std::cell::Cell::new(false),
            input: Mutex::default(),
            view,
            view_sequence,
            container_view,
            scene,
            turns: Mutex::default(),
            has_pending_turns: std::sync::atomic::AtomicBool::new(false),
            has_input_turns: std::sync::atomic::AtomicBool::new(false),
            pushed_frames: std::sync::atomic::AtomicU64::new(0),
            processed_frames,
            thread: Some(thread),
            kept,
            dialogs,
            suggest,
            suggest_asks: Mutex::default(),
            blocks,
            advancements,
            ticks,
            section_shown,
            debug_screen,
        })
    }

    /// The camera's section was seen drawn in a frame that waited for it
    /// ([`Frame::awaiting_section`], which is `wait`): the player counts as loaded from
    /// the game thread's next tick (`LevelLoadTracker.getPlayerCompiledSectionCallback`).
    pub fn camera_section_shown(&self, wait: u64) {
        self.section_shown
            .store(wait, std::sync::atomic::Ordering::Release);
    }

    /// What the chat screen's command suggestions read (`ClientSuggestionProvider`), once
    /// the server has sent its commands, and what the crosshair is on now.
    pub fn suggest_data(&self) -> Option<(Arc<SuggestData>, crate::command::Target)> {
        let s = self
            .suggest
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Some((s.data.clone()?, s.target))
    }

    /// The connection's question ids (`ClientSuggestionProvider.pendingSuggestionsId`).
    pub fn suggest_asks(&self) -> MutexGuard<'_, crate::command::suggest::Asks> {
        lock(&self.suggest_asks)
    }

    /// Sends the questions the suggestions asked (`customSuggestion`).
    pub fn suggest_send(&self) {
        let outbox = std::mem::take(&mut lock(&self.suggest_asks).outbox);
        for (id, text) in outbox {
            self.handoff.push_control(Command::Suggest(id, text));
        }
    }

    /// The server's answers since the last call, oldest first.
    pub fn suggest_answers(&self) -> Vec<SuggestAnswer> {
        std::mem::take(&mut lock(&self.suggest).answers)
    }

    /// The events since the last call, oldest first. [`SessionEvent::Closed`] always
    /// comes at the end of a session, even when the game thread is gone without a word.
    pub fn poll(&self) -> impl Iterator<Item = SessionEvent> + '_ {
        std::iter::from_fn(|| match self.events.try_recv() {
            Ok(e) => {
                if matches!(e, SessionEvent::Closed(_)) {
                    self.closed_told.set(true);
                }
                Some(e)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => (!self.closed_told.replace(true)).then(|| {
                SessionEvent::Closed(Closed {
                    during_login: false,
                    reason: Reason::Local(Local::Internal),
                })
            }),
        })
    }

    pub fn answer_code_of_conduct(&self, accept: bool) {
        self.handoff.push_control(Command::CodeOfConduct(accept));
    }

    /// The pack prompt's Yes (Proceed) or No (Disconnect).
    pub fn answer_pack_prompt(&self, accept: bool) {
        self.handoff.push_control(Command::PackPrompt(Some(accept)));
    }

    /// The pack prompt went away unanswered (another screen took its place): its packs
    /// are forgotten, as vanilla forgets them.
    pub fn dismiss_pack_prompt(&self) {
        self.handoff.push_control(Command::PackPrompt(None));
    }

    /// The reload [`SessionEvent::ReloadResources`] asked for ended. Once the game thread
    /// takes no more, the answer goes to the packs it handed on, if it did (a transfer in
    /// play): they wait for it in the next session.
    pub fn resources_reloaded(&self, ok: bool) {
        if self
            .handoff
            .try_push_control(Command::ResourcesReloaded(ok))
            .is_err()
        {
            self.kept.late_answer(ok);
        }
    }

    /// Disconnects; a [`SessionEvent::Closed`] follows. It doesn't wait its turn behind
    /// queued frames.
    pub fn disconnect(&self) {
        self.handoff.close();
    }

    /// Asks the server to bring the dead player back (`LocalPlayer.respawn`: the death
    /// screen's Respawn button); [`SessionEvent::Respawned`] follows.
    pub fn respawn(&self) {
        self.handoff.push_control(Command::Respawn);
    }

    /// The death screen's Title Screen, outside hardcore: the quit confirmation takes its
    /// place (`DeathScreen.TitleConfirmScreen`, its buttons waiting 20 ticks);
    /// [`SessionEvent::QuitConfirmReady`] follows.
    pub fn ask_to_quit_after_death(&self) {
        self.handoff.push_control(Command::AskToQuit);
    }

    /// The quit confirmation's Respawn (or Escape): asks the server to bring the player
    /// back and closes it (`gui.setScreen(null)`), which opens a new death screen, with no
    /// cause, while the player is still dead ([`SessionEvent::Died`]), or else
    /// [`SessionEvent::DeathScreenClosed`].
    pub fn respawn_from_quit_confirm(&self) {
        self.handoff.push_control(Command::RespawnFromQuitConfirm);
    }

    /// Asks the server to wake the player (the bed screen's Leave Bed);
    /// [`SessionEvent::WokeUp`] follows once it does.
    pub fn leave_bed(&self) {
        self.handoff.push_control(Command::LeaveBed);
    }

    /// Sends a chat message, or a command if it begins with a slash
    /// (`ChatScreen.handleChatInput` after the history: the text is
    /// [`crate::chat::normalize`]d first, and nothing is sent if that leaves nothing).
    pub fn send_chat(&self, message: &str) {
        let message = crate::chat::normalize(message);
        if !message.is_empty() {
            self.handoff.push_control(Command::Chat(message));
        }
    }

    /// Ends the main thread's frame: the game thread runs it (`Minecraft.runTick`) with
    /// the input given since the last one. Call it once every frame the client runs,
    /// also while the window is hidden or no screen of the session shows; packets wait
    /// for it. Returns the frame's number in the handoff: a published
    /// [`Frame::input_sequence`] at or past it has this input in it.
    ///
    /// The game thread takes frames in order, each as its own, and at most
    /// [`Limits::frames`] wait: past that this call waits for room
    /// ([`Session::handoff_stats`] counts it).
    pub fn frame(&self) -> u64 {
        self.push_frame_inner(None)
            .expect("unthrottled frame always pushes")
    }

    /// Hands a frame over when input changed, turns are pending, or `min_idle` has elapsed
    /// since the last pushed frame. Returns `None` when a redundant idle frame was skipped
    /// (avoiding waking the game thread at multi-kHz render rates).
    pub fn frame_throttled(&self, min_idle: Duration) -> Option<u64> {
        self.push_frame_inner(Some(min_idle))
    }

    fn push_frame_inner(&self, min_idle: Option<Duration>) -> Option<u64> {
        let mut slot = lock(&self.input);
        let held = slot.input.held();
        if let Some(min_idle) = min_idle
            && !slot.input.has_transient_input()
            && !self
                .has_pending_turns
                .load(std::sync::atomic::Ordering::Acquire)
            && let Some((at, prev_held)) = slot.last_sent
            && prev_held == held
            && at.elapsed() < min_idle
        {
            return None;
        }
        let frame = std::mem::take(&mut slot.input);
        slot.input.control_down = held.control_down;
        slot.input.keys = held.keys;
        slot.input.bed_screen_keys = held.bed_screen_keys;
        slot.input.use_down = held.use_down;
        slot.input.attack_down = held.attack_down;
        slot.input.screen_open = held.screen_open;
        slot.input.player_list = held.player_list;
        slot.input.spectator_outlines = held.spectator_outlines;
        (slot.input.creative.save_down, slot.input.creative.load_down) =
            (held.save_down, held.load_down);
        slot.last_sent = Some((Instant::now(), held));
        self.has_input_turns
            .store(false, std::sync::atomic::Ordering::Release);
        drop(slot);
        let events = frame.scrolls.len() + frame.turns.len();
        let turns = if frame.turns.is_empty() {
            Vec::new()
        } else {
            frame.turns.clone()
        };
        self.pushed_frames
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let sequence = self.handoff.push_frame(frame, events);
        if !turns.is_empty()
            || self
                .has_pending_turns
                .load(std::sync::atomic::Ordering::Acquire)
        {
            let mut log = lock(&self.turns);
            if !log.is_empty() {
                // Without a published frame nothing reads the log.
                match self.scene.frame() {
                    Some(f) => {
                        while log.front().is_some_and(|t| t.0 <= f.input_sequence) {
                            log.pop_front();
                        }
                    }
                    None => log.clear(),
                }
            }
            if !turns.is_empty() {
                log.extend(turns.into_iter().map(|(xo, yo)| (sequence, xo, yo)));
                while log.len() > MAX_PENDING_TURNS {
                    log.pop_front();
                }
            }
            self.has_pending_turns
                .store(!log.is_empty(), std::sync::atomic::Ordering::Release);
        }
        Some(sequence)
    }

    /// Number of frames pushed to the game thread so far (lock-free).
    pub fn pushed_frames(&self) -> u64 {
        self.pushed_frames
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Number of frames processed by the game thread so far (lock-free).
    pub fn processed_frames(&self) -> u64 {
        self.processed_frames
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Monotonic sequence number of the latest published [`PlayerView`] (`0` before any
    /// publication), allowing readers to skip locking `view` when unchanged.
    pub fn view_sequence(&self) -> u64 {
        self.view_sequence
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// What the game thread publishes for drawing: the terrain, the frames and the
    /// dirty queue.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// The latest frame with the camera turned as far as the mouse has: the frame's
    /// rotation, then every turn the game thread had not taken in when it published the
    /// frame, in the order they were made (those of the frame under way last). Movement
    /// and everything else come from the frame alone.
    pub fn camera(&self) -> Option<Camera> {
        let frame = self.scene.frame()?;
        Some(self.camera_with_frame(frame))
    }

    /// Same as [`Self::camera`], reusing an already-fetched `Arc<Frame>` to avoid
    /// locking [`Scene`] again.
    pub fn camera_with_frame(&self, frame: Arc<Frame>) -> Camera {
        let (mut y_rot, mut x_rot) = (frame.player.y_rot, frame.player.x_rot);
        let mut turns_ahead = 0;
        if self
            .has_pending_turns
            .load(std::sync::atomic::Ordering::Acquire)
        {
            let log = lock(&self.turns);
            for &(_, xo, yo) in log.iter().filter(|t| t.0 > frame.input_sequence) {
                (y_rot, x_rot) = crate::player::turned(y_rot, x_rot, xo, yo);
                turns_ahead += 1;
            }
        }
        if self
            .has_input_turns
            .load(std::sync::atomic::Ordering::Acquire)
        {
            for &(xo, yo) in &lock(&self.input).turns {
                (y_rot, x_rot) = crate::player::turned(y_rot, x_rot, xo, yo);
                turns_ahead += 1;
            }
        }
        Camera {
            frame,
            y_rot,
            x_rot,
            turns_ahead,
        }
    }

    /// Frames handed over that the game thread has not taken yet.
    pub fn frames_waiting(&self) -> usize {
        self.handoff.waiting()
    }

    /// How the handoff to the game thread has fared: the most frames that waited, the
    /// oldest input it took, and the times this thread had to wait for room.
    pub fn handoff_stats(&self) -> HandoffStats {
        self.handoff.stats()
    }

    /// The movement keys held from now on (`Keys::default()` while a screen is open).
    pub fn set_keys(&self, keys: Keys) {
        lock(&self.input).keys = keys;
    }

    /// Updates both held movement keys and held attack state under a single input lock.
    pub fn set_keys_and_attack(&self, keys: Keys, down: bool) {
        let mut input = lock(&self.input);
        input.keys = keys;
        input.attack_down = down;
    }

    /// Whether the main thread shows the bed screen (from [`SessionEvent::InBed`] until it
    /// hears of [`SessionEvent::WokeUp`]), and if so the movement keys held should it close
    /// now: the keys physically held if it closes to the world
    /// (`InBedChatScreen.onPlayerWokeUp` with nothing typed: `setScreen(null)`, whose
    /// `grabMouse` reads them with `KeyMapping.setAll`, except on macOS), none if it goes
    /// on as a chat screen. The tick that wakes the player holds them, as vanilla's does
    /// (`Gui.tick` closes the screen before that tick's player reads the keys,
    /// `Minecraft.java:1782-1800`), and so do the ticks until the main thread, which let
    /// go of [`Session::set_keys`]' keys under the screen, has heard and holds them itself.
    pub fn set_bed_screen_keys(&self, keys: Option<Keys>) {
        lock(&self.input).bed_screen_keys = keys;
    }

    /// The frame's turn of the camera (`Entity.turn`'s amounts, from
    /// [`crate::input::turn_amount`]), applied after the frame's ticks.
    pub fn turn(&self, xo: f64, yo: f64) {
        lock(&self.input).turns.push((xo, yo));
        self.has_input_turns
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// A press of the hotbar key for `slot` (0 to 8), read by the next tick.
    pub fn hotbar_key(&self, slot: u8) {
        if let Some(c) = lock(&self.input).hotbar_clicks.get_mut(usize::from(slot)) {
            *c += 1;
        }
    }

    /// The use key (the right mouse button) pressed or let go: a press counts as a click
    /// (`KeyMapping.click`) the next tick reads.
    pub fn set_use(&self, down: bool) {
        let mut input = lock(&self.input);
        if down && !input.use_down {
            input.use_clicks += 1;
        }
        input.use_down = down;
    }

    /// A press of the swap-hands key (F).
    pub fn swap_hands_key(&self) {
        lock(&self.input).swap_clicks += 1;
    }

    /// A press of the drop key (Q): one item, or the stack with Ctrl held as the tick
    /// reads it.
    pub fn drop_key(&self) {
        lock(&self.input).drop_clicks += 1;
    }

    /// A press of the pick block key (the middle button).
    pub fn pick_key(&self) {
        lock(&self.input).pick_clicks += 1;
    }

    /// A press of Select On Hotbar (`keySpectatorHotbar`, the middle button too): a
    /// spectator's menu opens, or uses its selected slot.
    pub fn spectator_hotbar_key(&self) {
        lock(&self.input).spectator_hotbar_clicks += 1;
    }

    /// Whether either Ctrl key is held (`Minecraft.hasControlDown`).
    pub fn set_control_down(&self, down: bool) {
        lock(&self.input).control_down = down;
    }

    /// The attack key (the left mouse button) pressed or let go: a press counts as a
    /// click the next tick reads.
    pub fn set_attack(&self, down: bool) {
        let mut input = lock(&self.input);
        if down && !input.attack_down {
            input.attack_clicks += 1;
        }
        input.attack_down = down;
    }

    /// Whether a screen is open over the world this frame (`gui.screen() != null`):
    /// the ticks then read no keys, and attacks wait for the attack key to be let go.
    pub fn set_screen_open(&self, open: bool) {
        lock(&self.input).screen_open = open;
    }

    /// Whether the Save Hotbar and Load Hotbar activators are held (`isDown`).
    pub fn set_hotbar_activators(&self, save: bool, load: bool) {
        let mut input = lock(&self.input);
        input.creative.save_down = save;
        input.creative.load_down = load;
    }

    /// The Operator Items Tab option (`operatorItemsTab`).
    pub fn set_operator_items_tab(&self, on: bool) {
        lock(&self.input).creative.operator_tab = Some(on);
    }

    /// A press of Toggle Spectator Shader Effects (F4), read by the next tick.
    pub fn toggle_spectator_effect(&self) {
        lock(&self.input).spectator_effect_toggles += 1;
    }

    /// A press of Toggle Perspective (F5), read by the next tick.
    pub fn perspective_toggle(&self) {
        lock(&self.input).perspective_clicks += 1;
    }

    /// The view from the next tick on, as the main thread kept it from another session
    /// (vanilla's lives in its options).
    pub fn perspective_set(&self, camera: crate::perspective::CameraType) {
        lock(&self.input).perspective = Some(camera);
    }

    /// Where the camera is and how it is turned for the view `camera` from eyes at
    /// `eyes` turned so ([`crate::perspective::place`]), pulled in where the published
    /// blocks are in the way of a detached one (none without the prepared game).
    pub fn perspective_place(
        &self,
        camera: crate::perspective::CameraType,
        eyes: [f64; 3],
        y_rot: f32,
        x_rot: f32,
        distance: f32,
    ) -> ([f64; 3], f32, f32) {
        if camera.is_first_person() {
            return (eyes, y_rot, x_rot);
        }
        let Some(blocks) = self.blocks.as_deref() else {
            return crate::perspective::place(camera, eyes, y_rot, x_rot, distance, |_, _| None);
        };
        self.scene.with_terrain(|t| {
            // (An unloaded chunk is air, as its void air stops nothing.)
            let block_at = |p: [i32; 3]| t.probe(p).map_or(0, |p| u32::from(p.block));
            crate::perspective::place(camera, eyes, y_rot, x_rot, distance, |from, to| {
                let hit = crate::pick::clip_visual(block_at, blocks, from, to);
                (!hit.miss).then_some(hit.location)
            })
        })
    }

    /// Whether Highlight Players (`key.spectatorOutlines`) is held from now on.
    pub fn set_spectator_outlines(&self, down: bool) {
        lock(&self.input).spectator_outlines = down;
    }

    /// Whether the player list's key is held: the frames then carry the list.
    pub fn set_player_list(&self, shown: bool) {
        lock(&self.input).player_list = shown;
    }

    /// Batched main-loop options sync (replaces 12+ per-frame mutex locks when any option
    /// changes).
    pub fn sync_frame_options(&self, opts: FrameOptions) {
        let mut input = lock(&self.input);
        input.screen_open = opts.screen_open;
        input.portal_screen = Some(opts.portal_screen);
        input.bed_screen_keys = opts.bed_screen_keys;
        input.fov_effects = Some(opts.fov_effects.clamp(0.0, 1.0));
        input.particles = Some(opts.particles);
        input.ambient_weather = Some((opts.weather_radius, opts.weather));
        input.creative.operator_tab = Some(opts.operator_items_tab);
        input.sprint_window = Some(opts.sprint_window);
        input.auto_jump = Some(opts.auto_jump);
        input.secure_only_show = Some(opts.only_show_secure_chat);
        input.chat_options = Some(opts.chat_options);
        input.tooltip_options = Some(opts.tooltip_options);
        if let Some(language) = opts.language {
            input.creative.language = Some(Arc::clone(&language));
            input.language = Some(language);
        }
    }

    /// Batched mod-options sync (replaces 7 per-frame mutex locks when profile/policy changes).
    pub fn sync_mod_options(&self, opts: ModOptions) {
        let mut input = lock(&self.input);
        input.weather_goal = Some(opts.weather_goal);
        input.weather_strikes = Some(opts.weather_strikes);
        input.chat_keep = Some(opts.chat_keep);
        input.nick_default_skin = Some(opts.nick_default_skin);
        input.hud_hidden = Some(opts.hud_hidden);
        input.precise_ping = Some(opts.precise_ping);
        if let Some(clock) = opts.precise_ping_clock {
            input.precise_ping_clock = Some(clock);
        }
        input.hit_sounds = Some(opts.hit_sounds);
    }

    /// The FOV Effects option (0 to 1, the option's value, not its slider's place): how
    /// far speed, flight and a drawn bow change the field of view from the next tick on.
    pub fn set_fov_effects(&self, scale: f32) {
        lock(&self.input).fov_effects = Some(scale.clamp(0.0, 1.0));
    }

    /// The FOV Changer module's shares of each cause of a change in the field of view
    /// (`None`: the module is off, and the target is vanilla's), from the next tick on.
    pub fn fov_set_causes(&self, causes: Option<fov::FovCauses>) {
        lock(&self.input).fov_causes = Some(causes);
    }

    /// The Weather Changer module's rain and thunder levels, 0 to 1 (`None`: the module
    /// is off, and the server's weather is drawn), from the next tick on: the frame's
    /// [`Frame::drawn_weather`] fades to them a hundredth a tick, and the rain's
    /// splashes and sound, drips and sparks follow it.
    pub fn weather_set_goal(&self, goal: Option<[f32; 2]>) {
        lock(&self.input).weather_goal = Some(goal);
    }

    /// Whether a storm the Weather Changer draws where the server has none strikes by
    /// itself (flashes, thunder and bolts of the client's own; [`crate::weather::Lightning`]).
    pub fn weather_set_strikes(&self, on: bool) {
        lock(&self.input).weather_strikes = Some(on);
    }

    /// The Particles option (All, Decreased, Minimal), and whether particles are made at
    /// all (a development switch), from the next tick on.
    pub fn set_particles(&self, status: ruthenium_protocol::packets::ParticleStatus, on: bool) {
        lock(&self.input).particles = Some((status, on));
    }

    /// The Weather Radius option (3 to 10): the square around the camera where rain
    /// splashes; and whether it does at all (the Weather option), from the next tick on.
    pub fn ambient_set_weather(&self, radius: i32, on: bool) {
        lock(&self.input).ambient_weather = Some((radius, on));
    }

    /// The options were saved (`Options.save`, `broadcastOptions`): the first-person
    /// skin follows them, and in play the server is told if they differ from what it
    /// was told last.
    pub fn options_set_information(&self, information: ClientInformation) {
        lock(&self.input).information = Some(information);
    }

    /// The Sprint Window option (`sprintWindow`), in ticks, from the next tick on.
    pub fn options_set_sprint_window(&self, ticks: i32) {
        lock(&self.input).sprint_window = Some(ticks);
    }

    /// The Auto-Jump option (`autoJump`), from the next tick on.
    pub fn options_set_auto_jump(&self, on: bool) {
        lock(&self.input).auto_jump = Some(on);
    }

    /// How much of the chat is kept and whether repeats are stacked (the Chat module;
    /// vanilla's when it is off), from the next frame on.
    pub fn chat_set_keep(&self, keep: crate::hud_text::ChatKeep) {
        lock(&self.input).chat_keep = Some(keep);
    }

    /// The Only Show Secure Chat option (`onlyShowSecureChat`), for messages from then on.
    pub fn secure_set_only_show(&self, on: bool) {
        lock(&self.input).secure_only_show = Some(on);
    }

    /// The Chat option (`chatVisibility`: what the chat lets in and shows) and Chat
    /// Delay (`chatDelay`, in seconds), from the next frame on.
    pub fn chat_set_options(
        &self,
        visibility: ruthenium_protocol::packets::ChatVisibility,
        delay: f64,
    ) {
        lock(&self.input).chat_options = Some((visibility, delay));
    }

    /// The chat's "pending" line was clicked (`ChatScreen`'s `QUEUE_EXPAND_ID`): the
    /// next message Chat Delay holds back shows now.
    pub fn chat_accept_next(&self) {
        lock(&self.input).chat_accept_next = true;
    }

    /// Nick Hider: the player's own skin is shown (its arm, its face in the player list)
    /// as the game's default skin for its id, or as it is. Only what is drawn changes.
    pub fn nick_set_default_skin(&self, on: bool) {
        lock(&self.input).nick_default_skin = Some(on);
    }

    /// Whether the HUD is hidden (F1): the names over heads that vanilla hides with it
    /// are left out of the frames from then on ([`crate::entity::Entities::name_record`]).
    pub fn names_set_hud_hidden(&self, hidden: bool) {
        lock(&self.input).hud_hidden = Some(hidden);
    }

    /// What the debug screen reads of the game thread, and asks of it.
    pub fn debug_screen(&self) -> &crate::debug_screen::DebugShared {
        &self.debug_screen
    }

    /// Whether the Precise Ping module is on: from the next tick on, each tick sends
    /// vanilla's ping request (as the debug screen's network charts do) unless the
    /// server's policy turns the module off, and the frames carry the round trips.
    pub fn precise_ping_set(&self, on: bool) {
        lock(&self.input).precise_ping = Some(on);
    }

    /// Vanilla's clock as the client reads it now (`System.nanoTime`, nanoseconds; see
    /// `ruthenium_platform::nano_time`): the Precise Ping module's requests carry its
    /// milliseconds (`Util.getMillis`), as vanilla's do, rather than the session's.
    pub fn precise_ping_clock(&self, nanos: i64) {
        lock(&self.input).precise_ping_clock = Some(nanos);
    }

    /// Which of the player's own hits the Hit Indicator sounds (none while it is off or
    /// the server turns it off).
    pub fn hits_sound_set(&self, sounds: crate::hits::HitSounds) {
        lock(&self.input).hit_sounds = Some(sounds);
    }

    /// The game is paused (`pauseGame`: the Game Menu opens): breaking a block stops.
    pub fn pause(&self) {
        lock(&self.input).paused = true;
    }

    /// Scroll-wheel notches (from [`crate::input::ScrollWheel`]): the selected slot moves
    /// before the frame's ticks.
    pub fn scroll(&self, wheel: i32) {
        let mut input = lock(&self.input);
        input.scrolls.push(wheel);
        input.scroll_ys.push(wheel);
    }

    /// A wheel event's notches across and up (`MouseHandler.onScroll`'s `wheelXY`):
    /// the hotbar or the spectator menu go by `wheelY`, or `-wheelX` without it; a
    /// spectator's flying speed by `wheelY` alone.
    pub fn spectator_scroll(&self, wheel_x: i32, wheel_y: i32) {
        let mut input = lock(&self.input);
        input
            .scrolls
            .push(if wheel_y == 0 { -wheel_x } else { wheel_y });
        input.scroll_ys.push(wheel_y);
    }

    /// The local player as of the last tick (`None` outside a level).
    pub fn view(&self) -> Option<PlayerView> {
        let mut v = lock(&self.view).as_deref().cloned()?;
        v.frames = self.processed_frames();
        Some(v)
    }

    /// Shared handle to the latest [`PlayerView`] without cloning its heap fields.
    /// Pair with [`Session::processed_frames`] when checking frame progress.
    pub fn view_arc(&self) -> Option<Arc<PlayerView>> {
        lock(&self.view).clone()
    }

    /// Total client simulation ticks executed since this session started (lock-free).
    pub fn ticks(&self) -> u64 {
        self.ticks.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// A press of the inventory key in the world, read by the next tick.
    pub fn inventory_key(&self) {
        lock(&self.input).inventory_clicks += 1;
    }

    /// The language the game reads stacks' names in (an anvil's name box) and the
    /// creative inventory's search reads tooltips in, as the resource packs make it.
    pub fn set_language(&self, language: Arc<HashMap<String, String>>) {
        let mut input = lock(&self.input);
        input.creative.language = Some(language.clone());
        input.language = Some(language);
    }

    /// An event of the open container screen (a mouse button, a key, a drag, or a
    /// script's click), run with the frame's other events.
    pub fn screen_input(&self, e: ScreenInput) {
        lock(&self.input).screen_inputs.push(e);
    }

    /// Saves or signs the writable book held in `hand` (`BookEditScreen.saveChanges` /
    /// `BookSignScreen.saveChanges`): updates the local stack when unsigned and sends
    /// `ServerboundEditBookPacket`.
    pub fn edit_book(
        &self,
        hand: crate::inventory::Hand,
        pages: Vec<String>,
        title: Option<String>,
    ) {
        self.handoff
            .push_control(Command::EditBook { hand, pages, title });
    }

    /// Whether the command block minecart keeps its last output (`setTrackOutput`):
    /// this client's alone until the command is set. Switched on, its last output comes
    /// back ([`SessionEvent::CommandCartOutput`]).
    pub fn command_cart_track(&self, entity: i32, on: bool) {
        self.handoff
            .push_control(Command::TrackCommandCart { entity, on });
    }

    /// Done on a command block minecart's screen (`onDone`).
    pub fn set_command_cart(&self, entity: i32, command: String, track_output: bool) {
        self.handoff.push_control(Command::SetCommandCart {
            entity,
            command,
            track_output,
        });
    }

    /// Where the pointer is over a screen as the frame ends, in GUI units, on a GUI of
    /// that size; `drag`: it moved this frame with a button held.
    pub fn set_pointer(&self, pointer: Pointer, drag: bool) {
        let mut input = lock(&self.input);
        input.pointer = Some(pointer);
        input.drag |= drag;
    }

    /// The open container screen as of the last frame (`None` without one).
    pub fn container_view(&self) -> Option<Arc<ContainerView>> {
        lock(&self.container_view).clone()
    }

    /// The advancements' tree and progress as the game thread last published them
    /// (`ClientAdvancements`).
    pub fn advancements(&self) -> Arc<crate::advancements::AdvancementsView> {
        self.advancements.get()
    }

    /// Sends `ServerboundSeenAdvancementsPacket` (the advancements screen opened a tab,
    /// or closed).
    pub fn advancement_seen(&self, action: ruthenium_protocol::advancement::SeenAdvancements) {
        self.handoff.push_control(Command::SeenAdvancements(action));
    }
}

/// Ends the handoff when the game thread ends, however it does: the main thread never
/// waits for a thread that is gone.
struct EndOnDrop<'a>(&'a Handoff<FrameInput, Command>);

impl Drop for EndOnDrop<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.handoff.drop_session();
        drop(self.thread.take());
    }
}

/// What the configuration gathered: the registries' entries in their network order, the
/// tags and the enabled features.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Configured {
    pub registries: Vec<(String, Vec<RegistryEntry>)>,
    pub tags: Vec<RegistryTags>,
    pub features: Vec<String>,
}

impl Configured {
    /// A registry's entries replace any earlier ones of the same registry
    /// (`RegistryDataCollector.appendContents`, on a reconfiguration).
    fn add_registry(&mut self, registry: String, entries: Vec<RegistryEntry>) {
        match self.registries.iter_mut().find(|(r, _)| *r == registry) {
            Some((_, e)) => *e = entries,
            None => self.registries.push((registry, entries)),
        }
    }
}

/// Which phase the server is in, as the game thread sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Login,
    Configuration,
    Play,
}

struct Game {
    information: ClientInformation,
    /// What the server was told of the options in play (`remoteClientInformation`).
    sent_information: Option<ClientInformation>,
    /// How many chunks far the server sends (`Options.serverRenderDistance`).
    server_view: i32,
    /// The Sprint Window option, which the player is given each frame.
    sprint_window: i32,
    /// The Auto-Jump option, which the player is given each frame.
    auto_jump: bool,
    /// What dialogs read of the game thread ([`Session::dialog_context`]).
    dialogs: dialogs::SharedDialogs,
    /// The connection, with the packet-order checker on what is sent
    /// ([`crate::packet_check`]).
    connection: crate::packet_check::Outbound,
    known_packs: Vec<KnownPack>,
    events: Sender<SessionEvent>,
    phase: Phase,
    configured: Configured,
    /// Collected during a configuration, then frozen into `configured` at its end.
    collecting: Configured,
    /// The cookies servers stored (`serverCookies`), by full identifier, each at most
    /// 5 KiB (`ClientboundStoreCookiePacket`) and as many as servers store (vanilla has no
    /// cap); this session's, carried on by a transfer, never kept on disk.
    cookies: HashMap<String, Vec<u8>>,
    server_brand: Option<String>,
    report_details: Vec<(String, String)>,
    seen_code_of_conduct: bool,
    waiting_for_code_of_conduct: bool,
    /// Play packets since play began, by kind, for the log.
    play_packets: u64,
    /// The level, from the play login packet until the session goes back to configuration.
    world: Option<World>,
    physics: Option<Physics>,
    tags: BlockTags,
    /// The item tags the server sent.
    item_tags: crate::item::ItemTags,
    /// The recipe property sets the server sent.
    recipe_sets: crate::item::RecipeSets,
    /// The player's recipe book, and its widget on the screen open.
    recipe_books: recipe_book::RecipeBooks,
    /// The creative inventory.
    creative: creative::CreativeSession,
    /// The block transformers of the configuration's registry.
    transformers: crate::use_on::Transformers,
    clock: TickClock,
    /// The frames and the ticks run so far (see [`PlayerView`]).
    frames: u64,
    frames_counter: Arc<std::sync::atomic::AtomicU64>,
    ticks: u64,
    ticks_counter: Arc<std::sync::atomic::AtomicU64>,
    /// The level is drawn ([`SessionOptions::drawn`]); the waits for the camera's
    /// section so far, the last being the one under way if there is one (what its
    /// frames carry, [`Frame::awaiting_section`]); and the last wait answered.
    drawn: bool,
    section_wait: u64,
    section_shown: Arc<std::sync::atomic::AtomicU64>,
    started: Instant,
    /// The command block minecart whose screen was opened last (it may be shut since).
    command_cart_open: Option<i32>,
    /// Tests set the millisecond clock by hand.
    manual_ms: Option<i64>,
    /// Until when (ms) the game thread stays busy with a login, handling nothing else.
    busy_until: Option<i64>,
    /// How long a login keeps it busy ([`LOGIN_BUSY_MS`]; tests driven by hand: 0).
    login_busy_ms: i64,
    /// The ticks counted by the frame a login held up, run when it goes on.
    held_ticks: u32,
    /// The rest of a bundle a login held up.
    held_bundle: VecDeque<play::Clientbound>,
    /// `ClientAdvancements`, and where it is published for the screen.
    advancements: crate::advancements::ClientAdvancements,
    advancements_shared: advancements::SharedAdvancements,
    /// What the debug screen reads, and what its charts ask of the server.
    debug_screen: debug_screen::DebugScreenGame,
    view: Arc<Mutex<Option<Arc<PlayerView>>>>,
    view_sequence: Arc<std::sync::atomic::AtomicU64>,
    view_published: bool,
    /// The container screen, its menus' packets, and what is drawn of it.
    containers: containers::Containers,
    container_view: Arc<Mutex<Option<Arc<ContainerView>>>>,
    /// Where the level and each frame are published for drawing.
    publisher: ScenePublisher,
    /// Cached entity snapshot shared across frames when no ticks or packets ran, avoiding
    /// rebuilding 400–800 `EntityRecord`s at render frame rate (500–3000 Hz).
    entities_snapshot: Arc<Vec<EntityRecord>>,
    /// The snapshot as it last was in the tick before, and the level it is of.
    entities_before: Option<Arc<Vec<EntityRecord>>>,
    entities_epoch: u64,
    /// What rides the player in it ([`Frame::riders`]).
    entities_riders: Vec<i32>,
    entities_dropped_snapshot: u32,
    entities_has_outlines_snapshot: bool,
    entities_snapshot_key: (u64, bool, bool, bool),
    entities_dirty: bool,
    published_for_world: bool,
    publish_dirty: bool,
    hud_revision: u64,
    hud_dirty: bool,
    last_hud_target_alive: bool,
    last_hud_tps: crate::tps::TpsReading,
    last_hud_precise_ping: Option<crate::precise_ping::PingReading>,
    last_hud_spectator_menu: bool,
    last_publish_had_turns: bool,
    last_publish_at: Option<Instant>,
    last_held: HeldInput,
    /// The number of the last frame input taken in, and when it was handed over.
    input_sequence: u64,
    input_at: Option<Instant>,
    /// Which block states count in the motion-blocking heightmap, by the tags the
    /// server sent.
    motion_blocking: Option<Arc<Vec<u64>>>,
    /// What each block state does to light, from the prepared game: with it the
    /// level computes light after block changes.
    light_table: Option<Arc<LightTable>>,
    /// The keys the next ticks read.
    keys: Keys,
    /// Hotbar key presses not yet read (`KeyMapping.clickCount`).
    hotbar_clicks: [u32; 9],
    /// The use-related keys not yet read.
    use_keys: UseKeys,
    /// The spectator menu (`Hud.spectatorGui`), which the hotbar keys, Select On
    /// Hotbar and the wheel work while spectating.
    spectator: crate::spectator_menu::SpectatorGui,
    /// A screen is open over the world.
    screen_open: bool,
    /// What a portal does to the screen the main thread shows ([`PortalScreen`]).
    portal_screen: PortalScreen,
    /// The death screen or its quit confirmation, while open. The session opens the
    /// death screen itself, as vanilla's packet listener and `Gui.tick` do, so it counts
    /// as a screen from that tick on.
    death_screen: Option<DeathScreen>,
    /// The bed screen is open (`InBedChatScreen`).
    bed_screen: bool,
    /// While the main thread shows the bed screen, the movement keys held should it
    /// close ([`Session::set_bed_screen_keys`]).
    bed_screen_keys: Option<Keys>,
    /// The world is hardcore (the login says).
    hardcore: bool,
    /// The server reduces the debug information (the login's, then entity events 22
    /// and 23).
    reduced_debug_info: bool,
    /// What the server says of Ruthenium's modules on `ruthenium:policy`: the last
    /// message since the configuration phase began.
    server_policy: Arc<crate::policy::ServerPolicy>,
    /// The HUD's own counters (`Hud.tick`), and what it says in words.
    hud: crate::hud::HudState,
    hud_text: HudTextState,
    /// How the configuration's kinds of chat message are written.
    chat_types: ChatTypes,
    /// The player list's key is held; the list shows faces (the server checks accounts).
    player_list: bool,
    /// The entity the camera follows and the post effects asked for.
    camera_state: camera::CameraState,
    online_mode: bool,
    /// The profile name the server knows the player by (its scoreboard name), and its
    /// UUID (its player list entry).
    name: String,
    uuid: u128,
    /// The client's own authenticated identity (used for outbound resource-pack headers
    /// so a malicious server cannot spoof X-Minecraft-Username/UUID via LoginFinished).
    local_name: String,
    local_uuid: u128,
    /// The player list and the scoreboard's teams (the play listener's, gone with it
    /// on a reconfiguration).
    players: PlayerInfos,
    teams: Teams,
    scoreboard: Scoreboard,
    /// How many chunks from the player the server ticks.
    simulation_distance: i32,
    /// Whose skin the player's own arm wears: its entry of the player list, signed or
    /// not; or the default skin for its id while Nick Hider says so
    /// (`nick_default_skin`).
    own_skin: Arc<SkinSource>,
    nick_default_skin: bool,
    /// The HUD is hidden (F1): names over heads that go with it are not drawn.
    hud_hidden: bool,
    /// The name over the local player's head as last put together.
    own_name: perspective::OwnName,
    /// The name the player's own entry in the player list had when last looked at
    /// ([`SessionEvent::Renamed`]).
    own_listed: Option<String>,
    /// The outline last published, with the block state, the place and whether the
    /// held item filled it that it was made for.
    outline: Option<(Target, bool)>,
    /// The camera's field of view modifier, and the FOV Effects option it is eased with.
    fov: FovEase,
    /// The camera's eased eye height (`Camera.eyeHeight`); like the camera, it stays
    /// through respawns.
    camera_eye: EyeEase,
    fov_effects: f32,
    /// The FOV Changer module's shares of the causes, while it is on.
    fov_causes: Option<fov::FovCauses>,
    /// The Weather Changer's weather as drawn (the server's while it is off).
    weather_look: crate::weather::WeatherLook,
    /// The sky's flashes, and the drawn storm's own lightning.
    lightning: crate::weather::Lightning,
    /// The tooltip options, and the tooltip last made.
    tooltips: tooltips::Tooltips,
    sounds: crate::sound::GameSounds,
    /// The server's commands, for what of a command to sign (the play listener's).
    commands: Arc<CommandTree>,
    /// Where the chat key pair comes from, whether it is being fetched, and the chat
    /// session made with it (`ClientPacketListener.chatSession`).
    profile_keys: Option<Arc<dyn crate::chat::ProfileKeySource>>,
    keys_pending: bool,
    chat_session: Option<crate::chat::LocalChatSession>,
    /// The players' chat sessions and how their messages are checked.
    secure_chat: crate::secure_chat::SecureChat,
    /// The server's resource packs.
    packs: packs::Packs,
    /// What the session's end is put down to when the client closes it itself.
    close_reason: Option<Reason>,
    /// The session is leaving for a transfer.
    transfer: Option<transfer::Leaving>,
    /// Where the server packs go if a transfer in play hands them on (shared with the
    /// [`Session`]).
    handover: packs::KeptPacks,
    /// The level's particles.
    particles: particles::Particles,
    /// What the event particles keep between ticks.
    event_particles: particle_events::EventParticles,
    /// What the command suggestions read.
    suggest: suggest::GameSuggest,
    /// The server's ticks a second, measured from its time packets (the TPS module).
    tps: crate::tps::TpsMeter,
    /// The Precise Ping module is on, and the round trips its requests measured.
    precise_ping: bool,
    ping_meter: crate::precise_ping::PingMeter,
    /// How far vanilla's millisecond clock is ahead of the session's (`Util.getMillis`
    /// less [`Self::millis`]), once the client has said; until then the requests carry
    /// the session's.
    ping_clock: Option<i64>,
    /// When the connection's thread read the pong being handled (`handlePongResponse`
    /// runs there).
    pong_read: Option<Instant>,
    /// Which of the player's own hits make a sound.
    hit_sounds: crate::hits::HitSounds,
    /// F3 + I's query to the server and what its answer makes (`DebugQueryHandler`).
    debug_queries: debug_keys::DebugQueries,
}

/// The feature flag that switches minecarts to their new movement, which doesn't
/// interpolate.
const MINECART_IMPROVEMENTS: &str = "minecraft:minecart_improvements";
/// How long the game thread stays busy with a login: one server tick at 20 TPS, so the
/// join's teleport accept arrives after the server's first tick of the connection.
const LOGIN_BUSY_MS: i64 = 50;

/// `ClientboundGameEventPacket` events the session acts on.
const GAME_EVENT_CHANGE_GAME_MODE: u8 = 3;
const GAME_EVENT_IMMEDIATE_RESPAWN: u8 = 11;
const GAME_EVENT_LEVEL_CHUNKS_LOAD_START: u8 = 13;

/// `LevelEvent.SOUND_PLAY_JUKEBOX_SONG`.
const LEVEL_EVENT_RECORD_STARTS: i32 = 1010;

/// `EntityEvent.USE_ITEM_COMPLETE`.
const ENTITY_EVENT_USE_ITEM_COMPLETE: u8 = 9;

/// `new ItemStack(Items.TOTEM_OF_UNDYING)`: what a pop shows when neither hand holds
/// anything with `death_protection`.
fn totem_of_undying(physics: Option<&Physics>) -> crate::item::Stack {
    let id = ruthenium_data::v26_3::registries::Item::TotemOfUndying.id() as i32;
    match physics {
        Some(p) => p.items.new_stack(id, 1),
        None => crate::item::Stack {
            item: id,
            count: 1,
            ..crate::item::Stack::empty()
        },
    }
}

/// What the game thread knows of the level it is in.
#[derive(Debug)]
struct World {
    dimension: String,
    player: LocalPlayer,
    level: Level,
    /// The other entities in the level.
    entities: Entities,
    /// Bits of the biome palette (from the biome registry's size).
    biome_bits: u32,
    /// Until the player counts as loaded.
    load: Option<LevelLoad>,
    loaded: bool,
    level_started: i64,
    /// `MultiPlayerGameMode` and `Minecraft`'s item use: the last hotbar slot sent (0 for
    /// a new game mode, so a server's slot other than 0 is sent back once), the use
    /// delay, the block being broken. The selected slot is the player's inventory's.
    game_mode: GameMode,
    /// The level's predicted blocks and sequence (new with each level).
    predictions: Predictions,
    /// The fluid shapes item use's raycasts have met (`FlowingFluid`'s cache).
    fluid_shapes: pick::FluidShapes,
    /// The level's `TickRateManager`: the server's rate, freezing and `/tick step`.
    tick_rate_manager: clock::TickRateManager,
    /// The level's game time: the server's (`set_time`), counted on by the ticks
    /// (`tickTime`). Pistons tell ticks apart by it; camels time sitting and getting up.
    game_time: i64,
    /// Where the world's spawn is, and where the player died last, for compasses.
    spawn_point: Option<GlobalPos>,
    last_death: Option<GlobalPos>,
    /// The world clocks (`ClientClockManager`): the play listener's, so they stay
    /// through a respawn.
    clocks: Clocks,
    /// What the dimension looks like, for drawing.
    environment: Arc<Environment>,
    /// The End's periodic sky flash (`ClientLevel.endFlashState`, ClientLevel.java:258).
    end_flash: Option<crate::weather::EndFlashState>,
    /// The dimension's name again, shared with the published frames.
    dimension_name: Arc<str>,
    /// Client ticks run in this level.
    ticks: u64,
    /// Times the player was put somewhere (a teleport, a respawn).
    placements: u64,
    /// The blocks being broken, by the player and by others.
    destruction: Destruction,
    /// Chunks the server forgot while the player was dead, kept for drawing until it
    /// lives again (or the server sends them anew).
    forgotten_while_dead: Vec<(i32, i32)>,
    /// The item a totem's pop holds up before the eyes: the level's, so it stays
    /// through a respawn.
    item_activation: first_person::ItemActivation,
    /// The effects of the other living entities, by id, as the server sends them for a
    /// spectating camera's sight (`LivingEntity.activeEffects` on the client).
    entity_effects: HashMap<i32, crate::effect::Effects>,
    /// The maps the server sent (`ClientLevel.mapData`): the level's, taken along into
    /// another dimension by a respawn, gone with the next login.
    maps: crate::map::Maps,
}

/// Where a new level's spawn is until the server says (`ClientLevel`'s constructor).
fn first_spawn_point(spawn: &play::SpawnInfo) -> Option<GlobalPos> {
    Some(GlobalPos {
        dimension: spawn.dimension.as_str().into(),
        at: [8, 64, 8],
    })
}

/// Where the player died last (`setLastDeathLocation`), as a login and a respawn say.
fn last_death(spawn: &play::SpawnInfo) -> Option<GlobalPos> {
    spawn.last_death.as_ref().map(|(dimension, at)| GlobalPos {
        dimension: dimension.as_str().into(),
        at: play::unpack_block_pos(*at),
    })
}

impl World {
    /// The player's breaking hands its last `destroyBlockProgress` to the cracks.
    fn hand_on_cracks(&mut self) {
        if let Some((pos, stage)) = self.game_mode.cracks.take() {
            self.destruction
                .set(self.player.entity_id, pos, stage, self.game_time);
        }
    }

    /// The chunks kept for drawing while the player was dead go (it lives again).
    fn forget_kept_chunks(&mut self) {
        for (x, z) in std::mem::take(&mut self.forgotten_while_dead) {
            self.level.forget_chunk(x, z);
        }
    }

    /// The end of a client tick: while the level runs normally (not frozen, or a step
    /// under way), the border moves and the game time and the world clocks go on by one
    /// (`ClientLevel.tick`, ClientLevel.java:299-303, `tickTime`).
    fn tick_time(&mut self) {
        // The other entities' effects count down and blend (`tickEffects`, a part of
        // each one's tick: not of a frozen one's); those of entities gone go with them.
        if !self.entity_effects.is_empty() {
            let runs_normally = self.tick_rate_manager.runs_normally();
            let entities = &self.entities;
            self.entity_effects.retain(|&id, effects| {
                if entities.get(id).is_none_or(|e| e.removed) {
                    return false;
                }
                if !entities.tick_entity_frozen(id, runs_normally) {
                    effects.tick();
                }
                true
            });
        }
        if self.tick_rate_manager.runs_normally() {
            self.level.border.tick();
            self.game_time += 1;
            self.clocks.tick(self.game_time);
        }
        self.destruction.tick(self.game_time);
        self.ticks += 1;
    }

    /// `Level.getDefaultClockTime` (Level.java:882-888): total ticks of the dimension's
    /// `default_clock`, or 0 when the dimension has none.
    fn default_clock_time(&self) -> i64 {
        self.environment
            .default_clock
            .map_or(0, |id| self.clocks.get(id).total_ticks)
    }

    fn new(
        spawn: &play::SpawnInfo,
        now: i64,
        level: Level,
        biome_bits: u32,
        entities: Entities,
        environment: Arc<Environment>,
    ) -> World {
        // `handleLogin`: the game mode's abilities.
        let mut player = LocalPlayer::new();
        player.set_game_type(spawn.game_type);
        player.previous_game_type = spawn.previous_game_type;
        World {
            dimension: spawn.dimension.clone(),
            player,
            level,
            entities,
            biome_bits,
            load: Some(LevelLoad::start(now)),
            loaded: false,
            level_started: now,
            game_mode: GameMode::default(),
            predictions: Predictions::new(),
            fluid_shapes: pick::FluidShapes::new(),
            tick_rate_manager: clock::TickRateManager::default(),
            game_time: 0,
            spawn_point: first_spawn_point(spawn),
            last_death: last_death(spawn),
            clocks: Clocks::default(),
            end_flash: environment
                .has_end_flashes()
                .then(crate::weather::EndFlashState::new),
            environment,
            dimension_name: Arc::from(spawn.dimension.as_str()),
            ticks: 0,
            placements: 0,
            destruction: Destruction::default(),
            forgotten_while_dead: Vec::new(),
            item_activation: first_person::ItemActivation::new(now ^ 0x5DEE_CE66),
            entity_effects: HashMap::new(),
            maps: crate::map::Maps::default(),
        }
    }
}

impl Game {
    fn new(
        connection: Connection,
        known_packs: Vec<KnownPack>,
        physics: Option<Physics>,
        events: Sender<SessionEvent>,
        publisher: ScenePublisher,
        information: ClientInformation,
    ) -> Game {
        let light_table = physics
            .as_ref()
            .map(|p| Arc::new(LightTable::of(&p.blocks)));
        Game {
            information,
            sent_information: None,
            sprint_window: 7,
            auto_jump: false,
            dialogs: dialogs::new_shared(physics.as_ref()),
            connection: crate::packet_check::Outbound::new(connection),
            known_packs,
            events,
            phase: Phase::Login,
            configured: Configured::default(),
            collecting: Configured::default(),
            cookies: HashMap::new(),
            server_brand: None,
            report_details: Vec::new(),
            seen_code_of_conduct: false,
            waiting_for_code_of_conduct: false,
            play_packets: 0,
            command_cart_open: None,
            world: None,
            physics,
            tags: BlockTags::new(),
            item_tags: crate::item::ItemTags::new(),
            recipe_sets: crate::item::RecipeSets::new(),
            recipe_books: recipe_book::RecipeBooks::default(),
            creative: creative::CreativeSession::default(),
            transformers: crate::use_on::Transformers::default(),
            clock: TickClock::new(0),
            frames: 0,
            frames_counter: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            ticks: 0,
            ticks_counter: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            drawn: false,
            section_wait: 0,
            section_shown: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            started: Instant::now(),
            manual_ms: None,
            busy_until: None,
            login_busy_ms: LOGIN_BUSY_MS,
            server_view: 0,
            held_ticks: 0,
            held_bundle: VecDeque::new(),
            advancements: Default::default(),
            advancements_shared: Default::default(),
            debug_screen: Default::default(),
            view: Arc::default(),
            view_sequence: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            view_published: false,
            containers: containers::Containers::default(),
            container_view: Arc::default(),
            publisher,
            entities_snapshot: Arc::new(Vec::new()),
            entities_before: None,
            entities_epoch: 0,
            entities_riders: Vec::new(),
            entities_dropped_snapshot: 0,
            entities_has_outlines_snapshot: false,
            entities_snapshot_key: (u64::MAX, false, false, false),
            entities_dirty: true,
            published_for_world: false,
            publish_dirty: true,
            hud_revision: 0,
            hud_dirty: true,
            last_hud_target_alive: false,
            last_hud_tps: crate::tps::TpsReading::default(),
            last_hud_precise_ping: None,
            last_hud_spectator_menu: false,
            last_publish_had_turns: false,
            last_publish_at: None,
            last_held: HeldInput::default(),
            input_sequence: 0,
            input_at: None,
            motion_blocking: None,
            light_table,
            keys: Keys::default(),
            hotbar_clicks: [0; 9],
            use_keys: UseKeys::default(),
            spectator: Default::default(),
            screen_open: false,
            portal_screen: PortalScreen::Stays,
            death_screen: None,
            bed_screen: false,
            bed_screen_keys: None,
            hardcore: false,
            reduced_debug_info: false,
            server_policy: Default::default(),
            hud: crate::hud::HudState::continuing(),
            hud_text: HudTextState::default(),
            chat_types: ChatTypes::default(),
            player_list: false,
            camera_state: camera::CameraState::default(),
            online_mode: false,
            name: String::new(),
            uuid: 0,
            local_name: String::new(),
            local_uuid: 0,
            players: PlayerInfos::default(),
            teams: Teams::default(),
            scoreboard: Scoreboard::default(),
            simulation_distance: i32::MAX,
            own_skin: Arc::new(SkinSource::Profile(Default::default())),
            nick_default_skin: false,
            hud_hidden: false,
            own_name: None,
            own_listed: None,
            outline: None,
            fov: FovEase::default(),
            camera_eye: EyeEase::default(),
            fov_effects: 1.0,
            fov_causes: None,
            weather_look: crate::weather::WeatherLook::default(),
            lightning: crate::weather::Lightning::default(),
            tooltips: tooltips::Tooltips::default(),
            sounds: crate::sound::GameSounds::default(),
            commands: Arc::default(),
            profile_keys: None,
            keys_pending: false,
            chat_session: None,
            secure_chat: Default::default(),
            packs: packs::Packs::default(),
            close_reason: None,
            transfer: None,
            handover: packs::KeptPacks::default(),
            particles: particles::Particles::new(),
            event_particles: particle_events::EventParticles::default(),
            suggest: suggest::GameSuggest::default(),
            tps: crate::tps::TpsMeter::default(),
            precise_ping: false,
            ping_meter: crate::precise_ping::PingMeter::default(),
            ping_clock: None,
            pong_read: None,
            hit_sounds: crate::hits::HitSounds::default(),
            debug_queries: debug_keys::DebugQueries::default(),
        }
    }

    fn report(&self, e: SessionEvent) {
        let _ = self.events.send(e);
    }

    /// [`Game::run`], and the session's end when it breaks (a bug, or a packet nobody
    /// thought of): the player gets the disconnected screen, not a world that has
    /// stopped or a client that waits for this thread.
    fn run_contained(&mut self, handoff: &Handoff<FrameInput, Command>) {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        if catch_unwind(AssertUnwindSafe(|| self.run(handoff))).is_ok() {
            return;
        }
        eprintln!("[session] the game thread broke; the session is over");
        // The main thread may be waiting for room right now.
        for c in handoff.end() {
            if let Command::ResourcesReloaded(ok) = c {
                self.handover.late_answer(ok);
            }
        }
        // As at any session's end, each by itself: what broke can break again here.
        let tidy: [fn(&mut Game); 4] = [
            |g| g.connection.close(),
            |g| g.sounds.stop_all(),
            Game::pack_cleanup,
            |g| g.publisher.end_level(),
        ];
        for t in tidy {
            let _ = catch_unwind(AssertUnwindSafe(|| t(self)));
        }
        self.report(SessionEvent::Closed(Closed {
            during_login: self.phase == Phase::Login,
            reason: Reason::Local(Local::Internal),
        }));
    }

    fn run(&mut self, handoff: &Handoff<FrameInput, Command>) {
        while self.step(handoff.take()) {}
        self.connection.check(|c| c.finish());
        // The server's packs go with the session (`clearDownloadedResourcePacks`).
        self.pack_cleanup();
        // Leaving stops every sound (`Minecraft.disconnect`).
        self.sounds.stop_all();
        // A main thread waiting for room in the queue goes on. A reload's answer it
        // handed over that wasn't taken goes to the packs handed on, if they were.
        for c in handoff.end() {
            if let Command::ResourcesReloaded(ok) = c {
                self.handover.late_answer(ok);
            }
        }
        self.publisher.end_level();
    }

    /// One thing from the handoff, in its order; false once the session has ended.
    fn step(&mut self, take: Take<FrameInput, Command>) -> bool {
        match take {
            // The session was dropped: no more frames.
            Take::Dropped => {
                self.connection.close();
                false
            }
            Take::Closing => {
                self.connection.close();
                true
            }
            Take::Item(Taken { sequence, at, item }) => match item {
                Item::Frame(input) => {
                    self.input_sequence = sequence;
                    self.input_at = Some(at);
                    self.frame(input)
                }
                Item::Control(c) => {
                    self.publish_dirty = true;
                    self.hud_dirty = true;
                    self.control(c);
                    true
                }
            },
        }
    }

    fn control(&mut self, c: Command) {
        match c {
            #[cfg(test)]
            Command::Break => panic!("broken on purpose"),
            Command::Respawn => {
                if self.world.is_some() {
                    self.connection
                        .send(play::client_command(play::CLIENT_COMMAND_PERFORM_RESPAWN));
                }
            }
            Command::AskToQuit => {
                if matches!(self.death_screen, Some(DeathScreen::Open(_))) {
                    self.death_screen = Some(DeathScreen::QuitConfirm(20));
                }
            }
            // (Its buttons, and Escape, work once its delay is over.)
            Command::RespawnFromQuitConfirm => {
                if self.death_screen == Some(DeathScreen::QuitConfirm(0)) {
                    self.control(Command::Respawn);
                    self.death_screen = None;
                    if !self.death_screen_on_close() {
                        self.report(SessionEvent::DeathScreenClosed);
                    }
                }
            }
            // `InBedChatScreen.sendWakeUp`: only while the screen is open; it stays
            // open until the server wakes the player.
            Command::LeaveBed => {
                if self.bed_screen
                    && let Some(w) = &self.world
                {
                    self.connection.send(w.player.stop_sleeping_packet());
                }
            }
            Command::CodeOfConduct(accept) if self.waiting_for_code_of_conduct => {
                self.waiting_for_code_of_conduct = false;
                if accept {
                    self.connection.send(cfg::accept_code_of_conduct());
                } else {
                    // Vanilla disconnects with "multiplayer.disconnect.code_of_conduct".
                    self.connection.close();
                }
            }
            Command::CodeOfConduct(_) => {}
            Command::Chat(message) => self.send_chat(&message),
            Command::PackPrompt(answer) => self.answer_pack_prompt(answer),
            Command::ResourcesReloaded(ok) => self.resources_reloaded(ok),
            Command::DialogRun(command) => self.dialog_command(&command),
            Command::DialogCustom(id, payload) => self.dialog_custom(&id, payload.as_ref()),
            Command::Suggest(id, text) => {
                if std::env::var_os("RUTHENIUM_SUGGEST_LOG").is_some() {
                    eprintln!("[suggest] asks {id}: {text:?}");
                }
                if self.phase == Phase::Play {
                    self.connection.send(play::command_suggestion(id, &text));
                }
            }
            Command::EditBook { hand, pages, title } => self.edit_book(hand, pages, title),
            Command::TrackCommandCart { entity, on } => self.track_command_cart(entity, on),
            Command::SetCommandCart {
                entity,
                command,
                track_output,
            } => self.set_command_cart(entity, &command, track_output),
            Command::SeenAdvancements(action) => self.advancements_seen(action),
        }
    }

    fn command_cart(&mut self, entity: i32) -> Option<&mut crate::entity::CommandCart> {
        let e = self.world.as_mut()?.entities.get_mut(entity)?;
        e.command_cart.as_deref_mut()
    }

    fn track_command_cart(&mut self, entity: i32, on: bool) {
        let Some(cart) = self.command_cart(entity) else {
            return;
        };
        cart.track_output = on;
        if on {
            let output = cart.last_output.clone();
            let _ = self
                .events
                .send(SessionEvent::CommandCartOutput { entity, output });
        }
    }

    /// `AbstractCommandBlockEditScreen.onDone`.
    fn set_command_cart(&mut self, entity: i32, command: &str, track_output: bool) {
        if self.phase != Phase::Play {
            return;
        }
        self.connection
            .send(play::set_command_minecart(entity, command, track_output));
        if !track_output && let Some(cart) = self.command_cart(entity) {
            cart.last_output = None;
        }
    }

    /// `AbstractCommandBlockEditScreen.tick`: the screen of a minecart that is gone
    /// closes.
    fn command_cart_tick(&mut self) {
        if let Some(entity) = self.command_cart_open
            && self.command_cart(entity).is_none()
        {
            self.command_cart_open = None;
            let _ = self.events.send(SessionEvent::CommandCartGone { entity });
        }
    }

    /// `BookEditScreen.saveChanges` / `BookSignScreen.saveChanges`: when `title` is
    /// `None` (Done), updates the local item copy's `writable_book_content`; always
    /// sends `ServerboundEditBookPacket` with the hotbar slot (`0..=8`) or off-hand
    /// (`40`).
    fn edit_book(
        &mut self,
        hand: crate::inventory::Hand,
        pages: Vec<String>,
        title: Option<String>,
    ) {
        if self.phase != Phase::Play {
            return;
        }
        let Some(w) = &mut self.world else {
            return;
        };
        let slot = match hand {
            crate::inventory::Hand::Main => w.player.inventory.selected,
            crate::inventory::Hand::Off => crate::inventory::SLOT_OFFHAND as i32,
        };
        if title.is_none() {
            let held = w.player.inventory.hand_mut(hand);
            if !held.is_empty() {
                stations::set_writable_book_pages(held, &pages);
            }
        }
        self.connection
            .send(play::edit_book(slot, &pages, title.as_deref()));
    }

    /// `ClientPacketListener.sendChat` and `sendCommand`, in play.
    fn send_chat(&mut self, message: &str) {
        if self.phase != Phase::Play || self.world.is_none() {
            return;
        }
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |t| t.as_millis() as i64);
        let packet = match message.strip_prefix('/') {
            None => {
                let salt = crate::chat::salt();
                let (seen, update) = self.hud_text.last_seen_update();
                let signature = self
                    .chat_session
                    .as_mut()
                    .and_then(|s| s.sign(message, time, salt, &seen));
                play::chat(message, time, salt, signature.as_deref(), &update)
            }
            Some(command) => {
                let level = self.world.as_ref().map_or(0, |w| w.player.permission_level);
                let arguments = crate::command::signable_arguments(&self.commands, command, level);
                if arguments.is_empty() {
                    play::chat_command(command)
                } else {
                    let salt = crate::chat::salt();
                    let (seen, update) = self.hud_text.last_seen_update();
                    // (`ArgumentSignatures.signCommand`: none without a session.)
                    let signed: Vec<_> = arguments
                        .iter()
                        .filter_map(|(name, value)| {
                            let s = self.chat_session.as_mut()?.sign(value, time, salt, &seen)?;
                            Some((name.clone(), s))
                        })
                        .collect();
                    let names: Vec<&str> = arguments.iter().map(|(n, _)| n.as_str()).collect();
                    eprintln!(
                        "[session] a command with arguments to sign: {names:?} ({} signed)",
                        signed.len()
                    );
                    play::chat_command_signed(command, time, salt, &signed, &update)
                }
            }
        };
        self.connection.send(packet);
    }

    /// `ClientPacketListener.tick`'s key pair: a new one fetched when it is due, and a
    /// chat session made of each new one the server is told of (`setKeyPair`).
    fn tick_chat_keys(&mut self) {
        let Some(keys) = self.profile_keys.clone() else {
            return;
        };
        if self.chat_session.is_some() && !self.keys_pending && keys.should_refresh() {
            keys.prepare();
            self.keys_pending = true;
        }
        if !self.keys_pending {
            return;
        }
        let crate::chat::KeyPoll::Ready(pair) = keys.poll() else {
            return;
        };
        self.keys_pending = false;
        let Some(pair) = pair else { return };
        if self.chat_session.as_ref().is_some_and(|s| s.keys == pair) {
            return;
        }
        let Some(id) = crate::chat::random_uuid() else {
            return;
        };
        match crate::chat::LocalChatSession::new(id, pair, self.uuid) {
            Ok(session) => {
                eprintln!(
                    "[session] chat session {:032x}: messages are signed",
                    session.id
                );
                self.connection.send(session.update_packet());
                self.chat_session = Some(session);
            }
            Err(e) => eprintln!("[session] no chat session: {e}"),
        }
    }

    /// One frame (`Minecraft.runTick`): the ticks due counted first, then every packet
    /// that has arrived, the frame's input, the ticks, and the camera's turn. False once
    /// the session has ended.
    fn frame(&mut self, input: FrameInput) -> bool {
        // Every frame taken counts, also those a login holds up or a transfer has no
        // level for: tools match the count against the frames they handed over.
        self.frames += 1;
        self.frames_counter
            .store(self.frames, std::sync::atomic::Ordering::Release);
        let held = input.held();
        let non_turn_input_active = input.has_non_turn_transient_input() || held != self.last_held;
        let input_active = !input.turns.is_empty() || non_turn_input_active;
        self.last_held = held;
        let mut pack_changed = false;
        let ticks = match self.busy_until {
            // Still creating the level: nothing happens.
            Some(until) if self.millis() < until => return true,
            // Done: the rest of the frame the login held up, with the ticks it counted
            // before it. The clock isn't read, so the next frame counts the ticks the
            // wait took, as after vanilla's long frame.
            Some(_) => {
                self.busy_until = None;
                self.held_ticks
            }
            None => {
                self.connection.check(PacketChecker::frame);
                pack_changed |= self.pack_frame_start();
                self.clock.advance(self.millis(), self.ms_per_tick())
            }
        };
        let mut had_events = false;
        // What was left of a bundle behind the login comes first.
        if !self.held_bundle.is_empty() {
            had_events = true;
            let rest = std::mem::take(&mut self.held_bundle);
            self.bundle(rest);
            if self.busy_until.is_some() {
                self.held_ticks = ticks;
                return true;
            }
        }
        // Only a long stall or a flood leaves more than the budget. The rest stays for the
        // next frame, as if it had come later.
        let mut budget = Budget::frame();
        loop {
            match self.connection.events().take(&mut budget) {
                Ok(e) => {
                    had_events = true;
                    if !self.handle(e) {
                        return false;
                    }
                    if self.busy_until.is_some() {
                        self.held_ticks = ticks;
                        return true;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.report(SessionEvent::Closed(Closed {
                        during_login: self.phase == Phase::Login,
                        reason: Reason::Local(Local::Io("the connection thread stopped".into())),
                    }));
                    return false;
                }
            }
        }
        // Leaving for a transfer: no level, no player, no ticks (`Minecraft.disconnect`).
        if self.transferring() {
            return true;
        }
        // `runAllTasks`.
        pack_changed |= self.pack_tasks();
        self.take_input(&input);
        if ticks > 0 || had_events {
            self.entities_dirty = true;
        }
        let pre_tick_hud = (ticks > 0 && !self.hud_dirty).then(|| self.hud_tick_fingerprint());
        for i in 0..u64::from(ticks) {
            let (n, level) = (self.ticks + i, self.world.is_some());
            self.connection.check(|c| c.begin_tick(n, level));
            self.tick();
            self.debug_connection_tick();
            self.debug_readings();
            self.connection.check(PacketChecker::end_tick);
            // `Minecraft.tick`: the music, then the sounds, with a level or without.
            self.music_tick();
            match &self.world {
                Some(w) => self.sounds.tick(&w.player, &w.entities),
                None => self.sounds.handle().tick(false, &|_| None),
            }
        }
        if ticks > 0 {
            self.ticks += u64::from(ticks);
            self.ticks_counter
                .store(self.ticks, std::sync::atomic::Ordering::Relaxed);
            if !self.hud_dirty {
                let post_tick_hud = self.hud_tick_fingerprint();
                let changed = pre_tick_hud != Some(post_tick_hud)
                    || post_tick_hud.is_none_or(|fp| fp.is_animating(self.hud.ticks()));
                if changed {
                    self.hud_dirty = true;
                }
            }
        }
        // `handleAccumulatedMovement`, without a player nothing turns.
        if let Some(w) = &mut self.world {
            // (No camera turns under a container screen: the mouse isn't grabbed.)
            if !self.containers.screen.is_some() {
                for &(xo, yo) in &input.turns {
                    w.player.turn(xo, yo);
                }
            }
        }
        if self.container_screen_open() {
            self.container_frame(input.drag);
        }
        let world_moving = self
            .world
            .as_ref()
            .is_some_and(|w| w.player.position != w.player.old_position);
        let spectator = self
            .world
            .as_ref()
            .is_some_and(|w| w.player.game_type() == play::SPECTATOR);
        let can_skip_publish = ticks == 0
            && !had_events
            && !input_active
            && !pack_changed
            && self.world.is_some()
            && self.published_for_world
            && !self.publish_dirty
            && !self.last_publish_had_turns
            && self.manual_ms.is_none()
            && !self.container_screen_open()
            && !self.precise_ping
            && !spectator
            && (!world_moving
                || self
                    .last_publish_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(8)));
        if !can_skip_publish {
            if non_turn_input_active
                || pack_changed
                || !self.published_for_world
                || self.publish_dirty
                || self.container_screen_open()
                || spectator
            {
                self.hud_dirty = true;
            }
            self.spectator_frame(Instant::now());
            self.publish();
            self.published_for_world = self.world.is_some();
            self.publish_dirty = false;
            self.last_publish_had_turns = !input.turns.is_empty();
            self.last_publish_at = Some(Instant::now());
            self.update_view(ticks == 0 && !had_events && !input_active);
            self.dialog_frame();
        }
        true
    }

    /// The spectator menu as the frame's HUD draws it (`SpectatorGui.extractHotbar`):
    /// its players' game modes as the list has them now, and a menu that has faded out
    /// closes. Only while the hotbar is the spectator's (the local game mode), the HUD
    /// is not hidden (F1) and the level has loaded, as only then does vanilla draw it.
    fn spectator_frame(&mut self, now: Instant) {
        let Some(w) = &self.world else {
            return;
        };
        let players = &self.players;
        self.spectator
            .refresh(|id| players.get(id).map(|p| p.game_mode));
        if w.player.game_type() == play::SPECTATOR && !self.hud_hidden && w.loaded {
            self.spectator.frame(now);
        }
    }

    /// Publishes the level's changes and the frame for drawing (vanilla's extract, on
    /// the game thread: the cost follows what changed and how many entities there are).
    fn publish(&mut self) {
        let now_ms = self.millis();
        let now_us = self.micros();
        let Some(w) = &mut self.world else {
            return;
        };
        let level = w.player.permission_level;
        self.suggest.sync(
            &self.players,
            &self.teams,
            &self.configured.registries,
            level,
            self.sounds.handle(),
        );
        self.publisher.publish_level(&mut w.level);
        w.entities.refresh_names(&self.teams, &self.scoreboard);
        let now = Instant::now();
        let ms_per_tick = w.tick_rate_manager.ms_per_tick();
        // The tick under way began this long before the clock's last reading.
        let into_tick = Duration::from_secs_f64(
            f64::from(self.clock.partial_tick()) * f64::from(ms_per_tick) / 1000.0,
        );
        let read = self.started + Duration::from_millis(self.clock.last_ms().max(0) as u64);
        let tick_start = read.checked_sub(into_tick).unwrap_or(read);
        let (input_sequence, input_at) = (self.input_sequence, self.input_at);
        let w = &*w;
        // The player's own skin: what its entry of the player list says.
        let textures = self
            .players
            .get(self.uuid)
            .and_then(|i| i.textures.as_ref());
        self.own_skin = own_skin(
            &self.own_skin,
            self.uuid,
            &self.name,
            textures.filter(|_| !self.nick_default_skin),
        );
        // What the crosshair is on now (`Minecraft.pick` with the frame's partial
        // tick), where its outline is drawn (`shouldRenderBlockOutline`,
        // `extractBlockOutline`).
        let hit = self
            .physics
            .as_ref()
            .filter(|_| w.loaded && w.player.is_alive())
            .map(|physics| {
                let env = Env {
                    level: &w.level,
                    blocks: &physics.blocks,
                    tags: &self.tags,
                    colliders: &[],
                    others: None,
                };
                let partial = self.clock.partial_tick();
                frame_hit(&env, &w.entities, &self.players, &w.player, partial)
            });
        // `Hud.extractCrosshair`'s part of the full attack indicator: the crosshair is
        // on something that lives, within what the held item reaches.
        // (What `ClientSuggestionProvider` reads of `Minecraft.hitResult`.)
        self.suggest.set_target(match &hit {
            Some(pick::HitResult::Block(b)) if !b.miss => crate::command::Target::Block {
                pos: b.pos,
                location: b.location,
            },
            Some(pick::HitResult::Entity { id, .. }) => w
                .entities
                .entity_or_part(*id)
                .map_or(crate::command::Target::None, |t| {
                    crate::command::Target::Entity(t.uuid())
                }),
            _ => crate::command::Target::None,
        });
        let target_alive = match hit {
            Some(pick::HitResult::Entity { id, location }) => {
                let p = &w.player;
                // (A dragon's part is no living entity: not found here.)
                w.entities
                    .get(id)
                    .is_some_and(|e| e.info.living && !e.removed && e.health > 0.0)
                    && p.active_item().c.attack_range.is_none_or(|range| {
                        range.is_in_range(p.eye_position(), location, p.creative)
                    })
            }
            _ => false,
        };
        let target = self.physics.as_ref().and_then(|physics| {
            let p = &w.player;
            let pos = match hit? {
                pick::HitResult::Block(b) if !b.miss => b.pos,
                _ => return None,
            };
            let state = w.level.block(pos[0], pos[1], pos[2]);
            if physics.blocks.is_air(state) || !w.level.border.block_within_bounds(pos) {
                return None;
            }
            if !p.abilities.may_build {
                let visible = if p.game_type() == play::SPECTATOR {
                    crate::block::spectator_outline(
                        &physics.blocks,
                        &w.level,
                        &w.entities,
                        state,
                        pos,
                    )
                } else {
                    let held = p.hand(Hand::Main);
                    !held.is_empty()
                        && (crate::mining::can_break_in_adventure(held, state, &self.tags)
                            || crate::mining::can_place_on_in_adventure(held, state, &self.tags))
                };
                if !visible {
                    return None;
                }
            }
            let held = p.hand(Hand::Main).c.name;
            let filled = held == physics.blocks.name(state);
            // A shulker box's outline moves with its lid, whatever its state says.
            let lid =
                crate::block_entity::kind_of(state) == Some(crate::block_entity::Kind::ShulkerBox);
            if let Some((target, was_filled)) = &self.outline
                && (target.state, target.pos, *was_filled) == (state, pos, filled)
                && !lid
            {
                return Some(target.clone());
            }
            let placed = w.level.outline(&physics.blocks, state, pos, held)?;
            let offset = placed.offset.unwrap_or([0.0; 3]);
            let edges = placed
                .shape
                .edges()
                .into_iter()
                .map(|ends| ends.map(|p| std::array::from_fn(|i| (p[i] + offset[i]) as f32)))
                .collect();
            let boxes = placed
                .shape
                .aabbs()
                .into_iter()
                .map(|b| {
                    let low = std::array::from_fn::<f32, 3, _>(|i| (b.min[i] + offset[i]) as f32);
                    let high = std::array::from_fn::<f32, 3, _>(|i| (b.max[i] + offset[i]) as f32);
                    [low[0], low[1], low[2], high[0], high[1], high[2]]
                })
                .collect();
            let target = Target {
                pos,
                state,
                edges,
                boxes,
            };
            self.outline = Some((target.clone(), filled));
            Some(target)
        });
        let own_skin = &self.own_skin;
        let (hud, hardcore) = (&self.hud, self.hardcore);
        let reduced_debug_info = self.reduced_debug_info;
        let server_policy = &self.server_policy;
        let item_tags = &self.item_tags;
        let items = self.physics.as_ref().map(|p| &*p.items);
        // (Frozen while a step runs too, and stepping: the debug screen's "frozen -
        // stepping", DebugEntryTps.java:31-33.)
        let rates = &w.tick_rate_manager;
        let tps = self.tps.reading(
            now_ms,
            rates.tick_rate(),
            rates.is_frozen(),
            rates.is_stepping_forward(),
        );
        // (Only while its requests go: the module is on and the server allows it.)
        let precise_ping = (self.precise_ping
            && self.server_policy.allows(crate::precise_ping::ID))
        .then(|| self.ping_meter.reading(now_us))
        .flatten();
        let ping = self.players.get(self.uuid).map(|info| info.latency);
        let (hud_text, players) = (&mut self.hud_text, &self.players);
        let (teams, scoreboard) = (&self.teams, &self.scoreboard);
        let (own_name, list, faces) = (&self.name, self.player_list, self.online_mode);
        let (fov, camera_eye) = (self.fov, self.camera_eye);
        let drawn_weather = self.weather_look.levels();
        let sky_flash = (self.lightning).shown(
            &w.level.weather,
            &self.weather_look.applied(w.level.weather),
        );
        let boss_world_fog = hud_text.creates_world_fog();
        let end_flash = w.end_flash.map(|s| s.sample());
        let lightning = &self.lightning;
        // A spectated entity's effects are what the camera sees by (none of a thing
        // that does not live, or lives without any).
        let camera_sight = self
            .camera_state
            .entity
            .filter(|id| w.entities.get(*id).is_some_and(|e| !e.removed))
            .map(|id| {
                w.entity_effects
                    .get(&id)
                    .map(crate::effect::Effects::sight)
                    .unwrap_or_default()
            });
        let camera_state = &self.camera_state;
        // Highlight Players: a spectator's outlines of every player.
        let highlight_players = w.player.spectator && camera_state.outlines_down;
        // F5's view: the camera entity's distance, and the local player to draw while it
        // is the camera's entity and the camera is out of its eyes.
        let camera_type = camera_state.perspective;
        let camera_entity = camera_state
            .entity
            .filter(|id| w.entities.get(*id).is_some_and(|e| !e.removed));
        // Whoever draws this frame says when the camera's section shows.
        let awaiting_section = if self.drawn && w.load.is_some_and(|l| l.waits_for_section()) {
            self.section_wait
        } else {
            0
        };
        let camera_distance = perspective::distance(w, camera_entity);
        let own_drawn = !camera_type.is_first_person() && camera_entity.is_none();
        let own = own_drawn.then(|| {
            let p = &w.player;
            let name = perspective::own_name(
                &mut self.own_name,
                own_name,
                teams,
                scoreboard,
                p.secondary_use(),
            );
            let outline = perspective::own_outline(p, teams, own_name, highlight_players);
            (name, outline)
        });
        let (uuid, hud_hidden) = (self.uuid, self.hud_hidden);
        let spectator_menu = self.spectator.record(w.player.spectator);
        // (The packets of teams, scores and players don't say that the HUD changed: most
        // change nothing that shows.)
        let lists_changed =
            hud_text.refresh_lists(own_name, list, faces, players, teams, scoreboard);
        let hud_changed = self.hud_dirty
            || lists_changed
            || self.hud_revision == 0
            || target_alive != self.last_hud_target_alive
            || tps != self.last_hud_tps
            || precise_ping != self.last_hud_precise_ping
            || spectator_menu.is_some()
            || self.last_hud_spectator_menu;
        if hud_changed {
            self.hud_revision = self.hud_revision.wrapping_add(1);
            self.hud_dirty = false;
            self.last_hud_target_alive = target_alive;
            self.last_hud_tps = tps;
            self.last_hud_precise_ping = precise_ping;
            self.last_hud_spectator_menu = spectator_menu.is_some();
        }
        let hud_revision = self.hud_revision;
        self.publisher.publish_frame(
            || Frame::new(now, w.environment.clone(), w.dimension_name.clone()),
            |f| {
                f.input_sequence = input_sequence;
                f.input_at = input_at;
                f.published = now;
                f.hud_revision = hud_revision;
                f.ticks = w.ticks;
                f.tick_start = tick_start;
                f.ms_per_tick = ms_per_tick;
                f.frozen = !w.tick_rate_manager.runs_normally();
                // What goes on while frozen: the players and what carries one.
                f.tick_unfrozen.clear();
                if f.frozen {
                    f.tick_unfrozen.push(w.player.entity_id);
                    f.tick_unfrozen.extend(
                        w.entities
                            .iter()
                            .filter(|e| !e.removed && !w.entities.tick_entity_frozen(e.id, false))
                            .map(|e| e.id),
                    );
                }
                f.game_time = w.game_time;
                f.server_view = self.server_view;
                f.spawn_point.clone_from(&w.spawn_point);
                f.last_death.clone_from(&w.last_death);
                w.clocks.samples(&mut f.clocks);
                f.rain = w.level.weather.rain;
                f.thunder = w.level.weather.thunder;
                f.drawn_weather = drawn_weather;
                f.sky_flash = sky_flash;
                f.end_flash = end_flash;
                f.boss_world_fog = boss_world_fog;
                f.bolts.clear();
                f.bolts
                    .extend(w.entities.bolt_records().chain(lightning.bolt_records()));
                f.camera_sight = camera_sight;
                if !Arc::ptr_eq(&f.dimension, &w.dimension_name) {
                    f.dimension = w.dimension_name.clone();
                }
                if !Arc::ptr_eq(&f.environment, &w.environment) {
                    f.environment = w.environment.clone();
                }
                f.terrain_stamp = w.level.stamp();
                f.awaiting_section = awaiting_section;
                f.post_effects.clear();
                f.post_effects
                    .extend(camera_state.requested().map(str::to_owned));
                // (One gone from the level leaves the camera with the player.)
                f.camera_entity = camera_entity;
                f.camera_type = camera_type;
                f.camera_distance = camera_distance;
                let p = &w.player;
                let s = &mut f.player;
                s.entity_id = p.entity_id;
                s.position = p.position;
                s.old_position = p.old_position;
                s.y_rot = p.y_rot;
                s.x_rot = p.x_rot;
                s.old_rot = p.old_rot;
                s.eye_height = (p.eye_position()[1] - p.position[1]) as f32;
                s.eye_in_water = p.is_eye_in_water();
                s.water_vision = p.water_vision();
                s.pose = p.pose;
                s.on_ground = p.on_ground;
                s.sprinting = p.sprinting;
                s.flying = p.abilities.flying;
                s.game_type = p.game_type();
                s.previous_game_type = p.previous_game_type;
                s.permission_level = p.permission_level;
                s.health = p.health;
                s.food = p.food;
                s.selected_slot = p.inventory.selected;
                s.attack_strength = p.attack_strength_scale(0.0);
                s.breaking = w
                    .game_mode
                    .is_destroying
                    .then_some((w.game_mode.destroy_pos, w.game_mode.destroy_progress));
                s.effects.clear();
                s.effects
                    .extend(p.effects.iter().map(|e| (e.id, e.amplifier, e.duration)));
                s.sight = p.effects.sight();
                s.screen_warp = crate::effect::ScreenWarp {
                    portal: [p.portal.o_effect_intensity, p.portal.effect_intensity],
                    nausea: p
                        .effects
                        .blend(ruthenium_data::v26_3::registries::MobEffect::Nausea),
                    spinning: p.spinning,
                };
                s.tick_count = p.tick_count();
                s.vehicle = p.riding.as_ref().map(|r| r.vehicle);
                s.placements = w.placements;
                s.target = target;
                s.fov = fov;
                s.camera_eye = camera_eye;
                let r = &mut s.first_person;
                p.first_person.record(r);
                r.item_activation = w.item_activation.record();
                if !Arc::ptr_eq(&r.skin, own_skin) {
                    r.skin = own_skin.clone();
                }
                r.parts = self.information.model_parts;
                r.left_handed = self.information.main_hand == MainHand::Left;
                let left_handed = r.left_handed;
                let parts = r.parts;
                let sees_invisible =
                    p.spectator || teams.team_of(own_name).is_some_and(|t| t.see_invisible);
                match &mut s.avatar {
                    Some(a) => {
                        p.fill_avatar(own_skin, parts, left_handed, own_name, sees_invisible, a);
                    }
                    slot @ None => {
                        *slot = Some(Box::new(p.avatar_record(
                            own_skin,
                            parts,
                            left_handed,
                            own_name,
                            sees_invisible,
                        )));
                    }
                }
                f.hud
                    .fill(hud, p, hardcore, left_handed, target_alive, item_tags);
                f.hud.main_hand_uses = interact::saturation_main_hand_takes_use(p, items);
                f.hud.first_person = camera_type.is_first_person();
                f.hud.camera_front = camera_type.is_mirrored();
                f.hud.ping = ping;
                f.hud.tick_rate = w.tick_rate_manager.tick_rate();
                f.hud.reduced_debug_info = reduced_debug_info;
                f.hud.server_policy = server_policy.clone();
                f.hud.biome = w.level.biome_id(p.position.map(|v| v.floor() as i32));
                // `getPlayerVehicleWithHealth`: what the player rides, if it is alive (its
                // max health is a mob's; an avatar or an armour stand has the default 20).
                let vehicle = p
                    .riding
                    .as_ref()
                    .and_then(|r| w.entities.get(r.vehicle))
                    .filter(|e| e.info.living);
                (f.hud.vehicle_health, f.hud.vehicle_max_health) = vehicle
                    .map_or((0.0, 0.0), |e| {
                        (e.health, e.mob.as_ref().map_or(20.0, |m| m.max_health))
                    });
                f.hud.vehicle_hearts = f.hud.vehicle_max_hearts() > 0;
                f.hud.tps = tps;
                f.hud.precise_ping = precise_ping;
                f.hud.spectator_menu = spectator_menu;
                hud_text.fill(
                    &mut f.hud.texts,
                    hud.highlight(),
                    own_name,
                    list,
                    faces,
                    players,
                    teams,
                    scoreboard,
                );
                r.invisible = p.data.flags & crate::player::flag::INVISIBLE != 0;
                r.on_fire = p.is_on_fire();
                r.sleeping = p.is_sleeping();
                r.spin_attack = p.is_auto_spin_attack();
                r.ticks_since_kinetic_hit = p
                    .first_person
                    .last_kinetic_hit
                    .and_then(|time| i32::try_from(w.game_time.saturating_sub(time)).ok())
                    .filter(|ticks| (0..10).contains(ticks));
                r.scoping = p.is_scoping();
                r.dead = p.is_dead_or_dying();
                r.death_time = p.death_time;
                r.using = p.is_using_item().then(|| p.used_hand() == Hand::Off);
                r.use_remaining = p.use_remaining();
                r.hands = first_person::hands_drawn(p.hand(Hand::Main), p.hand(Hand::Off), r.using);
                for hand in 0..2 {
                    let c = &r.held[hand].c;
                    r.use_duration[hand] = c.use_duration;
                    r.charge_duration[hand] = c.crossbow_charge_ticks;
                }
                if !Arc::ptr_eq(&f.particles, self.particles.engine.snapshot()) {
                    f.particles = self.particles.engine.snapshot().clone();
                }
                let maps = w.maps.view();
                if !Arc::ptr_eq(&f.maps, &maps) {
                    f.maps = maps;
                }
                w.destruction.stages(&mut f.breaking);
                w.level.block_entities.lids(&mut f.lids);
                w.level.block_entities.enchant_tables(&mut f.enchant_tables);
                w.level.block_entities.bells(&mut f.bells);
                w.level.block_entities.pot_wobbles(&mut f.pot_wobbles);
                w.level.block_entities.pistons(&mut f.pistons);
                w.level
                    .block_entities
                    .conduits_and_beacons(&mut f.conduits, &mut f.beacons);
                let ent_key = (w.ticks, p.spectator, hud_hidden, highlight_players);
                if self.entities_dirty || self.entities_snapshot_key != ent_key {
                    // A new tick: what was drawn until now is the tick before's. (After
                    // skipped ticks or a new level the two do not join.)
                    let (last, epoch) = (self.entities_snapshot_key.0, f.epoch);
                    let new_tick = last != w.ticks || self.entities_epoch != epoch;
                    if new_tick {
                        self.entities_before = (last.wrapping_add(1) == w.ticks
                            && self.entities_epoch == epoch)
                            .then(|| Arc::clone(&self.entities_snapshot));
                        self.entities_epoch = epoch;
                    }
                    let mut list = Vec::with_capacity(self.entities_snapshot.len() + 8);
                    let mut dropped = 0u32;
                    let mut has_outlines = false;
                    for e in w.entities.iter() {
                        // (One the client took out itself, ahead of the server: TNT that
                        // has gone off.)
                        if e.removed {
                            continue;
                        }
                        if list.len() == MAX_ENTITIES {
                            dropped += 1;
                            continue;
                        }
                        let outline = e.outline_colour(&self.teams, highlight_players);
                        has_outlines |= outline.is_some();
                        list.push(EntityRecord {
                            id: e.id,
                            uuid: e.uuid,
                            entity_type: e.entity_type,
                            position: e.position,
                            old_position: e.old_position,
                            y_rot: e.y_rot,
                            x_rot: e.x_rot,
                            old_rot: e.old_rot,
                            on_ground: e.on_ground,
                            pose: e.pose,
                            baby: e.baby,
                            age: e.tick_count,
                            size: [e.size.width, e.size.height],
                            eye_height: e.eye_height(),
                            flags: e.shown_flags(),
                            vehicle: e.vehicle,
                            look: e.look_for_frame(|[x, y, z]| w.level.block(x, y, z)),
                            mob: w
                                .entities
                                .mob_record(e, &self.teams, p.spectator, &self.name),
                            avatar: w.entities.avatar_record(
                                e,
                                &self.teams,
                                p.spectator,
                                &self.name,
                            ),
                            name: w.entities.name_record(
                                e,
                                &self.teams,
                                p.spectator,
                                &self.name,
                                hud_hidden,
                            ),
                            outline,
                            leash: e.leash_record(w.entities.game_time()),
                        });
                    }
                    find_holders(&mut list);
                    riders_of(p.entity_id, &list, &mut self.entities_riders);
                    // Most packets change none of it before the next tick (chat, a sound, a
                    // move that is walked over the next ticks): what the renderer worked out
                    // from this list then stays good.
                    if new_tick || *self.entities_snapshot != list {
                        self.entities_snapshot = Arc::new(list);
                    }
                    self.entities_dropped_snapshot = dropped;
                    self.entities_has_outlines_snapshot = has_outlines;
                    self.entities_snapshot_key = ent_key;
                    self.entities_dirty = false;
                }
                if !Arc::ptr_eq(&f.entities, &self.entities_snapshot) {
                    f.entities = Arc::clone(&self.entities_snapshot);
                }
                f.entities_before.clone_from(&self.entities_before);
                f.riders.clone_from(&self.entities_riders);
                f.entities_dropped = self.entities_dropped_snapshot;
                f.own = own.map(|(name, outline)| {
                    let avatar = f.player.avatar.clone();
                    // (Its own name is hidden with the HUD, whatever its team:
                    // `LivingEntityRenderer.java:207` looks at teams only for others, :224.)
                    let name = (!hud_hidden).then_some(name);
                    perspective::own_record(&w.player, uuid, avatar, name, outline)
                });
                f.has_outlines = self.entities_has_outlines_snapshot
                    || f.own.as_ref().is_some_and(|e| e.outline.is_some());
            },
        );
    }

    /// The frame's events (`runAllTasks`, after the packets): keys and scrolls apply
    /// now, hotbar presses wait for the ticks.
    fn take_input(&mut self, input: &FrameInput) {
        // A container screen's events first: Escape there gives the keys back.
        if let Some(p) = input.pointer {
            self.set_pointer(p);
        }
        self.take_creative_input(&input.creative);
        for e in &input.screen_inputs {
            self.screen_input(e);
        }
        // Under a container screen keys and buttons press no binding (`KeyMapping.click`
        // is only called with no screen open) and the wheel goes to the screen.
        let under_screen = self.containers.screen.is_some();
        if !under_screen {
            self.containers.inventory_clicks += input.inventory_clicks;
            self.camera_state.toggles += input.spectator_effect_toggles;
            self.camera_state.perspective_clicks += input.perspective_clicks;
            self.use_keys.use_clicks += input.use_clicks;
            self.use_keys.swap_clicks += input.swap_clicks;
            self.use_keys.attack_clicks += input.attack_clicks;
            self.use_keys.drop_clicks += input.drop_clicks;
            self.use_keys.pick_clicks += input.pick_clicks;
            self.use_keys.spectator_hotbar_clicks += input.spectator_hotbar_clicks;
        }
        self.keys = input.keys;
        self.bed_screen_keys = input.bed_screen_keys;
        // Woken already, the main thread not yet out of the bed screen: the keys the
        // screen's closing held (`setAll`, on the waking tick).
        if !self.bed_screen
            && let Some(keys) = self.bed_screen_keys
        {
            self.keys = keys;
        }
        self.use_keys.use_down = input.use_down;
        self.use_keys.attack_down = input.attack_down;
        self.use_keys.control_down = input.control_down;
        self.screen_open = input.screen_open;
        if let Some(p) = input.portal_screen {
            self.portal_screen = p;
        }
        self.player_list = input.player_list;
        self.camera_state.outlines_down = input.spectator_outlines;
        if let Some(scale) = input.fov_effects {
            self.fov_effects = scale;
        }
        if let Some(camera) = input.perspective {
            self.camera_state.perspective = camera;
        }
        if let Some(causes) = input.fov_causes {
            self.fov_causes = causes;
        }
        if let Some(goal) = input.weather_goal {
            self.weather_look.set_goal(goal);
        }
        if let Some(on) = input.weather_strikes {
            self.lightning.drawn_strikes = on;
        }
        self.tooltip_input(input.tooltip_options, input.tooltip_announce);
        self.game_mode_switcher_input(input.game_mode_switch, &input.debug_feedback);
        self.debug_input(&input.debug_actions);
        if let Some((status, on)) = input.particles {
            self.particle_options(status, on);
        }
        if let Some((radius, on)) = input.ambient_weather {
            self.ambient_weather(radius, on);
        }
        if let Some(information) = &input.information {
            self.options_information(information.clone());
        }
        if let Some(ticks) = input.sprint_window {
            self.sprint_window = ticks;
        }
        if let Some(on) = input.auto_jump {
            self.auto_jump = on;
        }
        if let Some(keep) = input.chat_keep {
            self.hud_text.chat_set_keep(keep);
        }
        if let Some(on) = input.secure_only_show {
            self.secure_chat.only_show = on;
        }
        if let Some((visibility, delay)) = input.chat_options {
            let ticks = self.hud.ticks();
            let abilities = crate::chat_abilities::ChatAbilities::of(visibility);
            self.hud_text.set_abilities(abilities);
            self.hud_text.set_message_delay(ticks, delay);
            self.send_chat_acknowledgement();
        }
        if input.chat_accept_next {
            self.hud_text
                .accept_next_delayed(self.hud.ticks(), unix_millis());
            self.send_chat_acknowledgement();
        }
        if let Some(on) = input.precise_ping {
            // Turned on again, it measures anew.
            if on != self.precise_ping {
                self.ping_meter.reset();
            }
            self.precise_ping = on;
        }
        if let Some(sounds) = input.hit_sounds {
            self.hit_sounds = sounds;
        }
        // (Taken once: the two clocks run alike, and the requests' numbers keep apart.)
        if let Some(nanos) = input.precise_ping_clock
            && self.ping_clock.is_none()
        {
            self.ping_clock = Some(nanos.div_euclid(1_000_000) - self.millis());
        }
        if let Some(on) = input.nick_default_skin {
            self.nick_default_skin = on;
            self.hud_text.nick_set_default_skin(on.then_some(self.uuid));
        }
        if let Some(hidden) = input.hud_hidden {
            self.hud_hidden = hidden;
        }
        if let Some(language) = &input.language {
            self.containers.work.language = language.clone();
        }
        // The death screen or the bed screen took the keys (`KeyMapping.releaseAll`)
        // and keeps them.
        if self.death_screen.is_some() || self.bed_screen || self.container_screen_open() {
            self.release_keys();
        }
        // Without a player (`minecraft.player == null`) the input goes nowhere.
        let Some(w) = &mut self.world else {
            return;
        };
        w.player.sprint_window = self.sprint_window;
        w.player.auto_jump = self.auto_jump;
        if input.paused {
            let mut out = Vec::new();
            w.game_mode.stop_destroy_block(&mut w.player, &mut out);
            w.hand_on_cracks();
            for p in out {
                self.connection.send(p);
            }
        }
        if !w.player.spectator && !under_screen {
            for &wheel in &input.scrolls {
                let inv = &mut w.player.inventory;
                inv.selected = next_scroll_selection(f64::from(wheel), inv.selected, 9);
            }
        }
        // A spectator's wheel moves the menu's selection while it is open, else changes
        // the flying speed by its vertical notches (MouseHandler.java:190-196).
        if w.player.spectator && !under_screen {
            let now = Instant::now();
            let ys = input.scroll_ys.iter().copied();
            for (&wheel, wheel_y) in input.scrolls.iter().zip(ys.chain(std::iter::repeat(0))) {
                if self.spectator.is_menu_active() {
                    self.spectator.on_mouse_scrolled(-wheel, now);
                } else {
                    let a = &mut w.player.abilities;
                    a.flying_speed = (a.flying_speed + wheel_y as f32 * 0.005).clamp(0.0, 0.2);
                }
            }
        }
        if under_screen {
            return;
        }
        for (pending, new) in self.hotbar_clicks.iter_mut().zip(input.hotbar_clicks) {
            *pending += new;
        }
    }

    /// `KeyMapping.releaseAll`: a screen opened.
    fn release_keys(&mut self) {
        self.keys = Keys::default();
        self.use_keys.use_down = false;
        self.use_keys.attack_down = false;
    }

    /// `gui.setScreen(null)` for a dead player: a new death screen (with no cause), or,
    /// when the player respawns at once, the respawn asked for. Whether the death screen
    /// opened (not for a living player, or none).
    pub(super) fn death_screen_on_close(&mut self) -> bool {
        let Some(w) = &self.world else {
            return false;
        };
        if !w.player.is_dead_or_dying() {
            return false;
        }
        if w.player.show_death_screen {
            self.open_death_screen(None);
            true
        } else {
            self.connection
                .send(play::client_command(play::CLIENT_COMMAND_PERFORM_RESPAWN));
            false
        }
    }

    /// Opens the death screen (`new DeathScreen`): the keys are let go.
    fn open_death_screen(&mut self, cause: Option<ruthenium_protocol::nbt::Tag>) {
        self.death_screen = Some(DeathScreen::Open(0));
        // It takes the bed screen's place.
        self.bed_screen = false;
        self.release_keys();
        let score = self.world.as_ref().map_or(0, |w| w.player.data.score);
        self.report(SessionEvent::Died {
            cause,
            hardcore: self.hardcore,
            score,
        });
    }

    /// Publishes the player's state for the screen.
    fn update_view(&mut self, idle_frame: bool) {
        if idle_frame && self.world.is_some() && self.view_published {
            return;
        }
        let view = self.world.as_ref().map(|w| {
            Arc::new(PlayerView {
                dimension: w.dimension.clone(),
                position: w.player.position,
                y_rot: w.player.y_rot,
                x_rot: w.player.x_rot,
                on_ground: w.player.on_ground,
                sprinting: w.player.sprinting,
                pose: w.player.pose,
                flying: w.player.abilities.flying,
                game_type: w.player.game_type(),
                effects: w
                    .player
                    .effects
                    .iter()
                    .map(|e| (e.id, e.amplifier, e.duration))
                    .collect(),
                health: w.player.health,
                food: w.player.food,
                selected_slot: w.player.inventory.selected,
                main_hand: w.player.hand(Hand::Main).describe(),
                off_hand: w.player.hand(Hand::Off).describe(),
                using: w.player.is_using_item().then(|| {
                    (
                        w.player.used_hand().name(),
                        w.player.use_item().c.name.to_owned(),
                        w.player.use_remaining(),
                    )
                }),
                attack_strength: w.player.attack_strength_scale(0.0),
                breaking: w
                    .game_mode
                    .is_destroying
                    .then_some((w.game_mode.destroy_pos, w.game_mode.destroy_progress)),
                chunks: w.level.chunk_count(),
                frames: self.frames,
                ticks: self.ticks,
                entities: w.entities.len(),
                loaded: w.loaded,
            })
        });
        self.view_published = view.is_some();
        *lock(&self.view) = view;
        self.view_sequence
            .fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    /// Snapshot of lightweight scalar HUD state used to detect whether a simulation tick
    /// actually mutated or animated any HUD-visible state.
    fn hud_tick_fingerprint(&self) -> Option<HudTickFingerprint> {
        let w = self.world.as_ref()?;
        let p = &w.player;
        let mode = p.game_type();
        let survival = mode == play::SURVIVAL || mode == play::ADVENTURE;
        Some(HudTickFingerprint {
            loaded: w.loaded,
            bed_screen: self.bed_screen,
            death_screen: self.death_screen.is_some(),
            survival,
            spectator: mode == play::SPECTATOR,
            creative: p.creative,
            camera_type: self.camera_state.perspective,
            health: p.health,
            max_health: p.attributes.max_health.value() as f32,
            absorption: p.data.absorption,
            damage_cooldown: p.damage_cooldown,
            armor: p.attributes.armor.value().floor() as i32,
            food: p.food,
            saturation: p.saturation,
            air: p.data.air_supply,
            eye_in_water: p.is_eye_in_water(),
            ticks_frozen: p.data.ticks_frozen,
            experience_level: p.experience_level,
            experience_progress: p.experience_progress,
            selected_slot: p.inventory.selected,
            attack_strength: p.attack_strength_scale(0.0),
            using: p.is_using_item(),
            scoping: p.is_scoping(),
            dead: p.is_dead_or_dying(),
            death_time: p.death_time,
            destroying: w.game_mode.is_destroying,
            destroy_progress: w.game_mode.destroy_progress,
            effects_animate: (p.effects.iter())
                .any(|e| crate::hud::HudEffect::from(e).animates(survival)),
            long_effects: (p.effects.iter())
                .filter(|e| e.duration > crate::hud::EFFECT_ORDER_CUT_OFF)
                .count(),
            cooldowns_nonempty: p.cooldowns.iter().next().is_some(),
            portal_active: p.portal.effect_intensity != 0.0
                || p.portal.o_effect_intensity != 0.0
                || p.spinning.speed != 0.0,
            item_activation_active: w.item_activation.record().is_some(),
            riding: p.riding.is_some(),
            hits: self.hud.hits,
            abilities: (
                p.abilities.invulnerable,
                p.abilities.flying,
                p.abilities.may_fly,
                p.abilities.instabuild,
            ),
        })
    }

    /// A sound at `position`: an attack's, the player's own, answers one of the attacks
    /// it sent, and one the server took may be a stronger hit of its own within the
    /// target's invulnerable ticks, which sends no damage event (see `crate::hits`).
    ///
    /// The server plays it as the attacker's (`Player.playServerSideSound`: where it
    /// stands, its `getSoundSource`, players), to every player near. It is taken for the
    /// player's own where the player stands, and no other player stands as near it: one
    /// that does may have made it (and the player's own, in a crowd, goes uncounted).
    fn hits_attack_sound(&mut self, event: &play::SoundEventRef, source: i32, position: [i32; 3]) {
        // (Where the server has the player: as far behind as the connection's lag.)
        const REACH: f64 = 2.0;
        let Some(w) = &self.world else { return };
        let Some(name) = crate::sound::event_name(event) else {
            return;
        };
        let taken = crate::hits::ATTACK_SOUNDS.contains(&name.as_ref());
        let players = ruthenium_audio::SoundSource::from_index(source)
            == Some(ruthenium_audio::SoundSource::Players);
        if !(taken || name == crate::hits::NO_DAMAGE_SOUND) || !players {
            return;
        }
        let at = crate::sound::packet_position(position);
        let away = |p: [f64; 3]| (0..3).map(|i| (at[i] - p[i]).powi(2)).sum::<f64>();
        let own = away(w.player.position);
        let player = ruthenium_data::v26_3::registries::EntityType::Player as i32;
        let others_nearer = w.entities.iter().any(|e| {
            e.entity_type == player && e.id != w.player.entity_id && away(e.position) <= own
        });
        if own > REACH * REACH || others_nearer {
            return;
        }
        let hit = self.hud.hits.attack_sound(self.hud.ticks(), taken);
        self.hud_dirty = true;
        if hit && self.hit_sounds.hits {
            self.sounds.hits_hit(&w.player);
        }
    }

    /// Vanilla's millisecond clock (`Util.getMillis`).
    /// Tells the server of the signed messages taken in, if it is due (a message Chat
    /// Delay let through can make it so: `markMessageAsProcessed`).
    fn send_chat_acknowledgement(&mut self) {
        if self.phase == Phase::Play
            && let Some(offset) = self.hud_text.acknowledge_due()
        {
            self.connection.send(play::chat_ack(offset));
        }
    }

    fn millis(&self) -> i64 {
        self.manual_ms
            .unwrap_or_else(|| self.started.elapsed().as_millis() as i64)
    }

    /// [`Self::millis`]'s clock in microseconds.
    fn micros(&self) -> i64 {
        self.manual_ms
            .map_or_else(|| self.started.elapsed().as_micros() as i64, |ms| ms * 1000)
    }

    fn ms_per_tick(&self) -> f32 {
        match &self.world {
            Some(w) => w.tick_rate_manager.ms_per_tick(),
            None => clock::DEFAULT_MS_PER_TICK,
        }
    }

    /// One event from the connection; false once it has closed.
    fn handle(&mut self, event: Event) -> bool {
        match event {
            Event::Stage(s) => self.report(SessionEvent::Stage(s)),
            Event::LoggedIn { profile, peer } => {
                self.packs.peer = peer;
                self.phase = Phase::Configuration;
                eprintln!("[session] logged in as {:?}", profile.name);
                self.name = profile.name.clone();
                self.uuid = profile.id;
                self.report(SessionEvent::LoggedIn { name: profile.name });
            }
            Event::Configuration(p) => {
                if let Err(e) = self.configuration(p) {
                    eprintln!("[session] {e}; disconnecting");
                    self.close_reason = Some(Reason::Text(Tag::String(e)));
                    self.connection.close();
                }
            }
            Event::Play(p) => {
                if let Err(e) = self.play(p) {
                    eprintln!("[session] {e}; disconnecting");
                    self.close_reason = Some(Reason::Text(Tag::String(e)));
                    self.connection.close();
                }
            }
            Event::Bundle(packets) => self.bundle(packets.into()),
            Event::Pong { time, read } => {
                self.pong_read = Some(read);
                return self.handle(Event::Play(play::Clientbound::PongResponse { time }));
            }
            Event::Closed(mut c) => {
                if c.reason == Reason::Local(Local::Closed)
                    && let Some(r) = self.close_reason.take()
                {
                    c.reason = r;
                }
                let transfer = self.transfer_closed(&mut c);
                log_closed(&c);
                self.pack_cleanup();
                if let Some(t) = transfer {
                    self.report(SessionEvent::Transfer(t));
                }
                self.report(SessionEvent::Closed(c));
                return false;
            }
        }
        true
    }

    /// A bundle's packets one after the other, at once (`handleBundlePacket`); those
    /// behind a login wait with it.
    fn bundle(&mut self, mut packets: VecDeque<play::Clientbound>) {
        while let Some(p) = packets.pop_front() {
            if let Err(e) = self.play(p) {
                eprintln!("[session] {e}; disconnecting");
                self.connection.close();
                return;
            }
            if self.busy_until.is_some() {
                self.held_bundle = packets;
                return;
            }
        }
    }

    /// A level for a dimension: its height from the dimension type the server named
    /// (the data it sent, or vanilla's for a known-pack entry), and the biome palette's
    /// width from the biome registry.
    fn new_level(&self, spawn: &play::SpawnInfo) -> (Level, u32) {
        let registry = |name: &str| {
            self.configured
                .registries
                .iter()
                .find(|(r, _)| r == name)
                .map(|(_, e)| e.as_slice())
                .unwrap_or(&[])
        };
        let types = registry("minecraft:dimension_type");
        let entry = usize::try_from(spawn.dimension_type)
            .ok()
            .and_then(|i| types.get(i));
        let from_data = entry.and_then(|e| {
            let c = e.data.as_ref()?.as_compound()?;
            let fast_lava = c
                .get("attributes")
                .and_then(|a| a.as_compound()?.boolean(DimensionType::FAST_LAVA))
                .unwrap_or(false);
            Some(DimensionType {
                min_y: c.int("min_y")?,
                height: c.int("height")?,
                fast_lava,
                has_skylight: c.boolean("has_skylight")?,
                has_ceiling: c.boolean("has_ceiling")?,
            })
        });
        let vanilla =
            entry.and_then(|e| self.physics.as_ref()?.dimension_types.get(&e.id).copied());
        let t = from_data.or(vanilla).unwrap_or_else(|| {
            eprintln!(
                "[session] dimension type {} unknown; assuming the overworld's height",
                spawn.dimension_type
            );
            DimensionType {
                min_y: -64,
                height: 384,
                fast_lava: false,
                has_skylight: true,
                has_ceiling: false,
            }
        });
        // The biomes' climates by network id: the data the server sent, else vanilla's
        // of that name.
        let biomes = registry("minecraft:worldgen/biome");
        let climates = biomes
            .iter()
            .map(|e| {
                let sent = e.data.as_ref().and_then(|d| {
                    let c = d.as_compound()?;
                    Some(Climate::new(
                        c.boolean("has_precipitation")?,
                        c.float("temperature")?,
                        c.string("temperature_modifier"),
                    ))
                });
                sent.or_else(|| self.physics.as_ref()?.biomes.get(&e.id).copied())
                    .unwrap_or(Climate::PLAINS)
            })
            .collect();
        let mut level = Level::new(t.min_y, t.height);
        level.set_fast_lava(t.fast_lava);
        level.set_has_skylight(t.has_skylight);
        if let Some(states) = &self.motion_blocking {
            level.set_motion_blocking(states.clone());
        }
        if let Some(table) = &self.light_table {
            level.set_light_table(table.clone());
        }
        level.track_changes(DEFAULT_DIRTY_CAPACITY);
        level.weather = Weather::new(t.has_skylight, t.has_ceiling, &spawn.dimension);
        level.flat = spawn.is_flat;
        level.biomes = BiomeInfo {
            climates: Arc::new(climates),
            seed: spawn.seed,
            sea_level: spawn.sea_level,
            empty_chunk_biome: 0,
        };
        (level, self.biome_bits())
    }

    /// The biome registry's global palette width, as chunks' biomes are read at.
    fn biome_bits(&self) -> u32 {
        let biomes = self
            .configured
            .registries
            .iter()
            .find(|(r, _)| r == "minecraft:worldgen/biome")
            .map_or(0, |(_, e)| e.len());
        global_bits(biomes)
    }

    /// What a dimension type's levels look like, from the configuration's registries.
    fn environment(&self, dimension_type: i32) -> Arc<Environment> {
        let none = LocalRegistries::new();
        let local = self.physics.as_ref().map_or(&none, |p| &*p.registries);
        Arc::new(Environment::resolve(
            &self.configured.registries,
            &self.configured.tags,
            local,
            dimension_type,
        ))
    }

    /// Which block states count in the motion-blocking heightmap
    /// (`Heightmap.Types.MOTION_BLOCKING`): those in the `blocks_motion_in_heightmap`
    /// tag and those with a fluid. Made again when the server sends tags.
    fn refresh_motion_blocking(&mut self) {
        let Some(physics) = &self.physics else {
            return;
        };
        let count = ruthenium_data::v26_3::blocks::STATE_COUNT;
        let mut bits = vec![0u64; count.div_ceil(64)];
        for state in 0..count as u32 {
            if self.tags.is(state, "minecraft:blocks_motion_in_heightmap")
                || !physics.blocks.fluid(state).is_empty()
            {
                bits[(state / 64) as usize] |= 1 << (state % 64);
            }
        }
        let bits = Arc::new(bits);
        if let Some(w) = &mut self.world {
            w.level.set_motion_blocking(bits.clone());
        }
        self.motion_blocking = Some(bits);
    }

    /// The block transformers the configuration's registry lists: each entry's own
    /// data, else vanilla's of that name.
    fn configured_transformers(&self) -> crate::use_on::Transformers {
        let entries = self
            .configured
            .registries
            .iter()
            .find(|(r, _)| r == "minecraft:block_transformer")
            .map(|(_, e)| e.as_slice())
            .unwrap_or(&[]);
        let vanilla = self
            .physics
            .as_ref()
            .map(|p| p.block_transformers.clone())
            .unwrap_or_default();
        crate::use_on::Transformers::from_registry(entries, &vanilla)
    }

    /// The items read the registries the server sent: enchantments (a riptide trident's
    /// spin), trims, banner patterns and instruments (goat horns).
    fn configure_enchantments(&mut self) {
        let Some(physics) = &mut self.physics else {
            return;
        };
        let entries = self
            .configured
            .registries
            .iter()
            .find(|(r, _)| r == "minecraft:enchantment")
            .map(|(_, e)| e.as_slice())
            .unwrap_or(&[]);
        let registry = |name: &str| {
            self.configured
                .registries
                .iter()
                .find(|(r, _)| r == name)
                .map(|(_, e)| e.as_slice())
                .unwrap_or(&[])
        };
        let mut items = (*physics.items).clone();
        items.enchantments =
            crate::enchantment::Enchantments::from_registry(entries, &physics.enchantments);
        // What worn and held things look like: trims, and the patterns of shields.
        items.trims = crate::item::Trims::from_registry(
            registry("minecraft:trim_material"),
            registry("minecraft:trim_pattern"),
        );
        items.banner_patterns = registry("minecraft:banner_pattern")
            .iter()
            .map(|e| {
                e.data
                    .as_ref()
                    .and_then(|d| d.as_compound()?.string("asset_id"))
                    .unwrap_or(&e.id)
                    .into()
            })
            .collect();
        items.instruments = registry("minecraft:instrument")
            .iter()
            .map(crate::item::Instrument::from_registry)
            .collect();
        physics.items = std::sync::Arc::new(items);
    }

    /// How the kinds of chat message the configuration's registry lists are written.
    fn configured_chat_types(&self) -> ChatTypes {
        let entries = self
            .configured
            .registries
            .iter()
            .find(|(r, _)| r == "minecraft:chat_type")
            .map_or(&[][..], |(_, e)| e.as_slice());
        ChatTypes::from_registry(entries)
    }

    /// The effects of the damage type with this id (`DamageType.effects`), for the
    /// hurt sound.
    fn damage_effects(&self, id: i32) -> String {
        let entry = self
            .configured
            .registries
            .iter()
            .find(|(r, _)| r == "minecraft:damage_type")
            .and_then(|(_, e)| e.get(usize::try_from(id).ok()?));
        let Some(entry) = entry else {
            return "hurt".into();
        };
        let data = entry
            .data
            .as_ref()
            .and_then(|d| d.as_compound()?.string("effects"));
        crate::sound::damage_effects(&entry.id, data).to_owned()
    }

    /// Whether the damage type of network id `id` is `minecraft:thorns`: what armour
    /// does to its wearer's attacker, no hit of the wearer's.
    fn hits_thorns(&self, id: i32) -> bool {
        self.configured
            .registries
            .iter()
            .find(|(r, _)| r == "minecraft:damage_type")
            .and_then(|(_, e)| e.get(usize::try_from(id).ok()?))
            .is_some_and(|entry| entry.id == "minecraft:thorns")
    }

    /// The player entity type's network id.
    fn player_type(&self) -> i32 {
        ruthenium_data::v26_3::registries::EntityType::Player as i32
    }

    /// A level's entities, the player's among them.
    fn new_entities(&self, player_id: i32) -> Entities {
        let improved = self
            .configured
            .features
            .iter()
            .any(|f| f == MINECART_IMPROVEMENTS);
        let mut entities = Entities::new(player_id, improved);
        entities.simulation_distance = self.simulation_distance;
        entities
    }

    /// The block tags movement reads, from the server's tags (block registry ids).
    fn apply_tags(&mut self, tags: &[RegistryTags]) {
        self.suggest.set_tags(tags);
        self.apply_menu_tags(tags);
        self.debug_screen.set_tags(tags);
        self.tooltip_tags(tags);
        self.containers.work.set_tags(tags);
        if let Some(items) = tags.iter().find(|t| t.registry == "minecraft:item") {
            for (tag, ids) in &items.tags {
                let names = ids.iter().filter_map(|&id| {
                    ruthenium_data::v26_3::registries::Item::from_id(u32::try_from(id).ok()?)
                        .map(|i| i.name())
                });
                self.item_tags.set(tag, names);
            }
        }
        let Some(blocks) = tags.iter().find(|t| t.registry == "minecraft:block") else {
            return;
        };
        for (tag, ids) in &blocks.tags {
            let names = ids.iter().filter_map(|&id| {
                ruthenium_data::v26_3::Block::from_id(u32::try_from(id).ok()?).map(|b| b.name())
            });
            self.tags.set(tag, names);
        }
        self.refresh_motion_blocking();
    }

    /// One client tick (`Minecraft.tick`), for the parts there are so far.
    fn tick(&mut self) {
        let now = self.millis();
        let now_us = self.micros();
        // `Minecraft.tick` first of all ticks the level's `TickRateManager`
        // (Minecraft.java:1763-1766; a client on a server is never paused): whether this
        // tick runs the game, and a step's tick used up.
        if let Some(w) = &mut self.world {
            w.tick_rate_manager.tick();
        }
        if self.world.is_some() {
            self.tick_chat_keys();
        }
        self.command_cart_tick();
        let Some(w) = &mut self.world else {
            return;
        };
        // A player alive again (without a respawn: the server set its health) lets the
        // chunks kept since it died go.
        if !w.player.is_dead_or_dying() && !w.forgotten_while_dead.is_empty() {
            w.forget_kept_chunks();
        }
        // `gui.tick`, before anything of the level ticks.
        let (selected_changed, hud_tick_changed) = self.hud.tick_with_changed(&w.player);
        if selected_changed {
            self.hud_text.select(self.hud.selected());
        }
        let hud_text_changed = self.hud_text.tick_with_changed(self.hud.ticks());
        // (`Gui.tick` ticks the chat's listener: Chat Delay lets a message through.)
        let delayed_changed = self
            .hud_text
            .tick_delayed_changed(self.hud.ticks(), unix_millis());
        if hud_tick_changed || hud_text_changed || delayed_changed {
            self.hud_dirty = true;
        }
        if let Some(offset) = self.hud_text.acknowledge_due() {
            self.connection.send(play::chat_ack(offset));
        }
        let mut out = Vec::new();
        // `rightClickDelay`, then `gameMode.tick`: the held slot first, then the
        // connection's tick, where the listener lets the player in once the level is
        // ready.
        w.game_mode.tick_delay();
        w.game_mode.ensure_carried(&w.player.inventory, &mut out);
        for p in out.drain(..) {
            self.connection.send(p);
        }
        // `ClientPacketListener.tick`: `pingDebugMonitor.tick`, which vanilla runs while
        // the network charts show, for the Precise Ping module where the server allows it.
        let charted = self.debug_screen.shared.wants().ping;
        if charted || self.precise_ping && self.server_policy.allows(crate::precise_ping::ID) {
            // `new ServerboundPingRequestPacket(Util.getMillis())` (PingDebugMonitor.java:18).
            let number = self.ping_clock.map_or(now, |ahead| now + ahead);
            self.ping_meter.sent(number, now_us);
            self.connection.send(play::ping_request(number));
        }
        // Then `debugSubscriber.tick`.
        if let Some(packet) = self.debug_screen.subscription() {
            self.connection.send(packet);
        }
        // `LocalPlayer.tick` once loaded: the drop throttle.
        if w.loaded {
            self.creative.state.tick();
        }
        if let Some(load) = &mut w.load {
            // (`LivingEntity.isAlive`: in the level and with health left. A player who
            // logs in dead is sent no chunk before it respawns.)
            let alive = w.player.is_alive() && !w.player.is_dead_or_dying();
            let (section_ready, outside) = if self.drawn {
                // The camera's section is drawn, a frame of this wait showed
                // (`playerSectionReady`); none is where the level has no blocks
                // (`isOutsideBuildHeight` of the camera's block).
                let shown = self
                    .section_shown
                    .load(std::sync::atomic::Ordering::Acquire);
                let y = w.player.eye_position()[1].floor() as i32;
                let (min, height) = (w.level.min_y(), w.level.height());
                (
                    self.section_wait != 0 && shown == self.section_wait,
                    y < min || y >= min + height,
                )
            } else {
                // Nothing draws the level: the chunk having arrived stands in.
                let (cx, cz) = w.player.chunk();
                (w.level.has_chunk(cx, cz), false)
            };
            load.tick(now, section_ready, w.player.spectator || !alive || outside);
            if load.is_ready(now) {
                w.load = None;
                if !w.loaded {
                    self.connection.send(play::player_loaded());
                    w.loaded = true;
                    eprintln!(
                        "[session] in the world after {} ms ({} chunks)",
                        now - w.level_started,
                        w.level.chunk_count()
                    );
                    let _ = self.events.send(SessionEvent::Loaded);
                }
            }
        }
        // `Gui.tick`: with no screen open, a dead player gets the death screen, or asks
        // to respawn at once (every tick, until the server answers); then the death
        // screen ticks, its buttons working from its 20th tick.
        // With the bed screen open, it closes once the player is out of bed; with no
        // screen open, a sleeping player gets it.
        let no_screen = !self.screen_open
            && self.death_screen.is_none()
            && !self.bed_screen
            && self.containers.screen.is_none();
        let found_dead = no_screen && w.player.is_dead_or_dying();
        if self.bed_screen && !w.player.is_sleeping() {
            self.bed_screen = false;
            // Grabbing the mouse reads the keys physically held (`KeyMapping.setAll`,
            // except on macOS), as the main thread works them out.
            self.keys = self.bed_screen_keys.unwrap_or_default();
            let _ = self.events.send(SessionEvent::WokeUp);
        } else if no_screen && !found_dead && w.player.is_sleeping() {
            self.bed_screen = true;
            self.keys = Keys::default();
            self.use_keys.use_down = false;
            self.use_keys.attack_down = false;
            let _ = self.events.send(SessionEvent::InBed);
        }
        if found_dead {
            self.death_screen_on_close();
        }
        match &mut self.death_screen {
            Some(DeathScreen::Open(t)) => {
                *t += 1;
                if *t == 20 {
                    let _ = self.events.send(SessionEvent::RespawnReady);
                }
            }
            Some(DeathScreen::QuitConfirm(t)) if *t > 0 => {
                *t -= 1;
                if *t == 0 {
                    let _ = self.events.send(SessionEvent::QuitConfirmReady);
                }
            }
            _ => {}
        }
        self.container_tick();
        // `pick`, then `handleKeybinds` unless a screen is open (the level-loading screen
        // or another): one press per hotbar key per tick (spectators' hotbar keys work
        // the spectator menu instead, Minecraft.java:1894-1897), then the inventory key
        // (whose screen lets go of the keys the rest of it reads), then the hands. A
        // screen makes attacks wait for the attack key to be let go.
        let keybinds = self.physics.is_some()
            && self.world.as_ref().is_some_and(|w| w.loaded)
            && !(self.screen_open
                || self.death_screen.is_some()
                || self.bed_screen
                || self.containers.screen.is_some());
        let screen = self.screen_open
            || self.death_screen.is_some()
            || self.bed_screen
            || self.containers.screen.is_some();
        self.connection.check(|c| c.set_screen(screen));
        let mut hit = None;
        if keybinds && let (Some(w), Some(physics)) = (&mut self.world, &self.physics) {
            let env = Env {
                level: &w.level,
                blocks: &physics.blocks,
                tags: &self.tags,
                colliders: &[],
                others: None,
            };
            hit = Some(pick_target(&env, &w.entities, &self.players, &w.player));
            // (Toggle Perspective, `gui.handleKeybinds`, then Toggle Spectator Shader
            // Effects.)
            let camera_key = (self.camera_state.entity)
                .and_then(|id| w.entities.get(id))
                .map(|e| e.info().key.clone());
            self.camera_state
                .take_perspective_clicks(camera_key.as_deref());
            self.camera_state.take_toggles();
            let mut saved_hotbars = Vec::new();
            for (slot, pending) in self.hotbar_clicks.iter_mut().enumerate() {
                if *pending > 0 {
                    *pending -= 1;
                    // Save or Load Hotbar held in creative: `handleHotbarLoadOrSave`.
                    let activators = self.creative.save_down || self.creative.load_down;
                    if !w.player.spectator && w.player.abilities.instabuild && activators {
                        saved_hotbars.push(slot);
                    } else if !w.player.spectator {
                        w.player.inventory.selected = slot as i32;
                    } else {
                        // `spectatorGui.onHotbarSelected`.
                        let (players, teams) = (&self.players, &self.teams);
                        self.spectator
                            .refresh(|id| players.get(id).map(|p| p.game_mode));
                        let open = |random: &mut _| spectator_open(players, teams, random);
                        let chosen =
                            self.spectator
                                .on_hotbar_selected(slot as i32, Instant::now(), open);
                        if let Some(id) = chosen {
                            self.connection.send(play::teleport_to_entity(id));
                        }
                    }
                }
            }
            for slot in saved_hotbars {
                self.creative_hotbar_key(slot);
            }
            self.inventory_key();
        }
        let Some(w) = &mut self.world else {
            return;
        };
        // `gameRenderer.tick`, while the level runs normally: the item a totem showed
        // goes on.
        if w.tick_rate_manager.runs_normally() {
            w.item_activation.tick();
        }
        let Some(physics) = &self.physics else {
            self.use_keys = UseKeys {
                use_down: self.use_keys.use_down,
                attack_down: self.use_keys.attack_down,
                ..UseKeys::default()
            };
            w.tick_time();
            self.weather_look.tick(&w.level.weather);
            self.lightning.level_tick();
            self.tick_end_flash();
            self.event_tick();
            self.particle_tick();
            self.connection.send(play::client_tick_end());
            return;
        };
        // The level events of the player's own actions, which the server sends to the
        // others only.
        let mut level_events = Vec::new();
        // The entities its clicks took out of the level.
        let mut scooped = Vec::new();
        if let (true, Some(hit)) = (keybinds, hit) {
            let mut world = interact::World::new(
                &mut w.level,
                &mut w.predictions,
                &physics.blocks,
                &self.tags,
                &w.entities,
                &w.fluid_shapes,
            )
            .with_players(&self.players)
            .with_items(&physics.items)
            .with_uuid(self.uuid)
            .with_item_tags(&self.item_tags)
            .with_transformers(&self.transformers)
            .with_recipe_sets(&self.recipe_sets)
            .with_environment(&w.environment);
            w.game_mode.handle_keybinds(
                &mut w.player,
                &mut world,
                &hit,
                &mut self.use_keys,
                &mut out,
            );
            // Select On Hotbar's presses `handleKeybinds` took after the picks:
            // `spectatorGui.onHotbarActionKeyPressed`.
            for _ in 0..std::mem::take(&mut self.use_keys.spectator_hotbar_taken) {
                let (players, teams) = (&self.players, &self.teams);
                self.spectator
                    .refresh(|id| players.get(id).map(|p| p.game_mode));
                let open = |random: &mut _| spectator_open(players, teams, random);
                if let Some(id) = self
                    .spectator
                    .on_hotbar_action_key_pressed(Instant::now(), open)
                {
                    out.push(play::teleport_to_entity(id));
                }
            }
            self.particles
                .note_blocks(&world.sounds, w.game_mode.particle_destroy_face());
            for s in world.sounds.drain(..) {
                self.sounds.block(s, &physics.blocks);
            }
            for s in world.use_sounds.drain(..) {
                self.sounds.use_sound(s);
            }
            level_events.append(&mut world.level_events);
            let open_book_edit = world.open_book_edit.take();
            let open_command_cart = world.open_command_cart.take();
            scooped = world.take_click_changes().apply(&mut w.entities);
            // The attacks sent wait for their sounds (the Combo Counter's stronger hits).
            for target in w.game_mode.attacked.drain(..) {
                self.hud.hits.attack_sent(target, self.hud.ticks());
            }
            let selected = w.player.inventory.selected;
            self.connection.check(|c| c.set_selected(selected));
            for p in out.drain(..) {
                self.connection.send(p);
            }
            if let Some(hand) = open_book_edit
                && let Some(pages) = stations::writable_book_pages(w.player.hand(hand))
            {
                let owner = self.name.clone();
                let _ = self
                    .events
                    .send(SessionEvent::OpenBookEdit { hand, pages, owner });
            }
            if let Some(entity) = open_command_cart
                && let Some(cart) = w
                    .entities
                    .get(entity)
                    .and_then(|e| e.command_cart.as_deref())
            {
                self.command_cart_open = Some(entity);
                let cart = cart.clone();
                let _ = self
                    .events
                    .send(SessionEvent::OpenCommandCart { entity, cart });
            }
        }
        // The cracks of the block the player is breaking, as the breaking last told
        // them (`destroyBlockProgress` with `getDestroyStage`).
        w.hand_on_cracks();
        let env = Env {
            level: &w.level,
            blocks: &physics.blocks,
            tags: &self.tags,
            colliders: &[],
            others: None,
        };
        // `gameRenderer.tick`: the camera's field of view eases towards the player's
        // (the spyglass's only with the camera in the eyes).
        let inputs = FovInputs::of(&w.player);
        let first_person = self.camera_state.perspective.is_first_person();
        let target = match &self.fov_causes {
            None => fov::modifier(&inputs, first_person, self.fov_effects),
            Some(causes) => fov::modifier_by_cause(&inputs, first_person, self.fov_effects, causes),
        };
        self.fov.tick(target);
        // `Camera.tick`: the eye height eases towards the camera entity's: the player's,
        // or the spectated one's.
        let spectated = self.camera_state.entity.and_then(|id| w.entities.get(id));
        self.camera_eye.tick(match spectated {
            Some(e) => e.eye_height(),
            None => (w.player.eye_position()[1] - w.player.position[1]) as f32,
        });
        // `level.tickEntities`: the entities in order, the player among them, which
        // ticks and sends its changes (`sendPosition`) only once it has loaded.
        let cx = TickContext {
            env: &env,
            teams: &self.teams,
            players: &self.players,
            local: LocalInfo {
                name: &self.name,
                spectator: w.player.spectator,
                alive: w.player.is_alive(),
            },
            tick_rate: w.tick_rate_manager.tick_rate(),
            runs_normally: w.tick_rate_manager.runs_normally(),
            game_time: w.game_time,
        };
        // `LivingEntity.canFreeze`'s armour: `EquipmentSlotGroup.ARMOR` (feet, legs,
        // chest, head and body).
        w.player.freeze_immune_wearer = {
            use crate::item::EquipmentSlot as E;
            let inv = &w.player.inventory;
            [E::Feet, E::Legs, E::Chest, E::Head, E::Body]
                .into_iter()
                .any(|slot| {
                    (self.item_tags).is(
                        inv.get(inv.slot_of(slot)),
                        "minecraft:freeze_immune_wearables",
                    )
                })
        };
        let (loaded, keys) = (w.loaded, self.keys);
        w.entities
            .tick(&cx, &mut w.player, |player, entities, colliders| {
                // A player taken out of the level (20 ticks after dying) no longer ticks.
                if loaded && player.is_alive() {
                    let env = Env {
                        colliders,
                        others: Some(Others {
                            entities,
                            players: &self.players,
                            items: Some(&*physics.items),
                        }),
                        ..env
                    };
                    player.tick(&env, keys);
                }
            });
        let sounds = std::mem::take(&mut w.player.sounds);
        let portal = std::mem::take(&mut w.player.portal_tick);
        for s in sounds {
            // `doWaterSplashEffect`'s particles come with its sound.
            if matches!(s, crate::sound::PlayerSound::Splash { .. }) {
                self.particles.local_splash = true;
            }
            self.local_player_sound(s);
        }
        for (event, pos) in level_events {
            self.event_level_event(event, pos, 0);
        }
        self.particle_entities_removed(&scooped);
        self.event_entities_removed(&scooped);
        // `handlePortalTransitionEffect` (LocalPlayer.java:961): in a nether portal, a
        // screen not allowed there closes, before the tick's position is sent.
        if portal.close_screen {
            self.portal_close_screen();
        }
        let (Some(w), Some(physics)) = (&mut self.world, &self.physics) else {
            return;
        };
        // `tickBlockEntities`: moving pistons and shulker boxes' lids, which push the
        // player; then `sendChanges`, for a player still in the level.
        if w.tick_rate_manager.runs_normally() {
            // The world's own entities aren't read: the level's are handed over to be
            // pushed.
            let unread = crate::entity::Entities::default();
            interact::World::new(
                &mut w.level,
                &mut w.predictions,
                &physics.blocks,
                &self.tags,
                &unread,
                &w.fluid_shapes,
            )
            .tick_block_entities_with(
                &mut w.player,
                &mut w.entities,
                &self.players,
                w.game_time,
            );
        }
        if loaded && w.player.is_alive() {
            w.entities.sync_riding(&mut w.player);
            let riding = w.player.riding.is_some();
            self.connection.check(|c| c.set_riding(riding));
            let vehicle = w.entities.vehicle_move();
            for p in w.player.send_changes_riding(vehicle) {
                self.connection.send(p);
            }
        }
        // The lightning bolts' thunder and flashes (`LightningBolt.tick`), and the drawn
        // storm's own bolts, which tick and strike as the server's would.
        let mut bolts = w.entities.take_bolt_events();
        if bolts.iter().any(|b| b.tick.flash) {
            self.lightning.flash();
        }
        if w.tick_rate_manager.runs_normally() {
            let sky = crate::weather::Sky {
                level: &w.level,
                weather: self.weather_look.applied(w.level.weather),
                blocks: &physics.blocks,
                tags: &self.tags,
            };
            let (position, spectator) = (w.player.position, w.player.spectator);
            let local =
                (!spectator && w.player.is_alive()).then_some(crate::weather::LivingTarget {
                    position,
                    bounding_box: w.player.bounding_box(),
                });
            let distance = self.simulation_distance;
            let chunks = || {
                if spectator {
                    Vec::new()
                } else {
                    crate::weather::thunder_chunks(position, distance)
                }
            };
            self.lightning.drawn_tick(
                &sky,
                &w.level.weather,
                Some(&w.entities),
                local,
                chunks,
                &mut bolts,
            );
        }
        let mut bolt_splashes = Vec::new();
        for b in &bolts {
            if let Some(splash) = b.tick.splash {
                bolt_splashes.push(splash);
            }
            if let Some((thunder, impact)) = b.tick.sounds {
                use crate::entity::lightning as bolt;
                if ruthenium_audio::trace() {
                    eprintln!("[sound] lightning strikes at {:?}", b.position);
                }
                let weather = ruthenium_audio::SoundSource::Weather;
                (self.sounds).local_at(
                    bolt::THUNDER,
                    weather,
                    bolt::THUNDER_VOLUME,
                    thunder,
                    b.position,
                    false,
                );
                (self.sounds).local_at(
                    bolt::IMPACT,
                    weather,
                    bolt::IMPACT_VOLUME,
                    impact,
                    b.position,
                    false,
                );
            }
        }
        // `level.tick`: the world border, then the game time, the sky's flash, the End's
        // flash (`ClientLevel.java:306-327`), and the weather drawn.
        w.tick_time();
        self.lightning.level_tick();
        self.weather_look.tick(&w.level.weather);
        self.tick_end_flash();
        if !bolt_splashes.is_empty() {
            // `Entity.doWaterSplashEffect` particles for bolts that entered water this tick.
            self.particle_with(|p, world, _| {
                let bubble = ruthenium_protocol::particle::Particle::simple(
                    ruthenium_data::v26_3::registries::ParticleType::Bubble,
                );
                let splash_opt = ruthenium_protocol::particle::Particle::simple(
                    ruthenium_data::v26_3::registries::ParticleType::Splash,
                );
                for s in &bolt_splashes {
                    p.engine.add(world, &bubble, s.position, s.bubble_vel);
                    p.engine.add(world, &splash_opt, s.position, s.splash_vel);
                }
            });
        }
        // Then the particles, as `Minecraft.tick` has them after the level's tick.
        self.event_tick();
        self.particle_tick();
        self.connection.send(play::client_tick_end());
    }

    /// `ClientLevel.tick` (ClientLevel.java:310-327): advances the End's periodic sky
    /// flash on the dimension's default clock and schedules `minecraft:weather.end_flash`
    /// delayed by 30 ticks when a flash begins.
    fn tick_end_flash(&mut self) {
        let Some(w) = &mut self.world else {
            return;
        };
        let clock_time = w.default_clock_time();
        let Some(end_flash) = &mut w.end_flash else {
            return;
        };
        end_flash.tick(clock_time);
        // Ruthenium has no credits/WinScreen yet (ClientLevel.java:312).
        if end_flash.flash_started_this_tick() {
            let (x_angle, y_angle) = (end_flash.x_angle(), end_flash.y_angle());
            let camera = w.player.eye_position();
            self.sounds.directional_delayed(
                crate::weather::END_FLASH_SOUND,
                ruthenium_audio::SoundSource::Weather,
                camera,
                x_angle,
                y_angle,
                crate::weather::END_FLASH_SOUND_DELAY,
            );
        }
    }

    /// The packets every phase handles alike. `cookie` and `pong` build the phase's
    /// answers.
    fn common(
        &mut self,
        p: Common,
        cookie: fn(&str, Option<&[u8]>) -> Vec<u8>,
        pong: fn(i32) -> Vec<u8>,
    ) {
        match p {
            Common::Ping { id } => self.connection.send(pong(id)),
            Common::CookieRequest { key } => {
                let c = self.cookies.get(&key).map(Vec::as_slice);
                self.connection.send(cookie(&key, c));
            }
            Common::StoreCookie { key, payload } => {
                self.cookies.insert(key, payload);
            }
            Common::CustomPayload { channel, data } => {
                if channel == "minecraft:brand" {
                    match read_brand(&data) {
                        Ok(b) => self.server_brand = Some(b),
                        Err(e) => eprintln!("[session] bad server brand: {e}"),
                    }
                } else if channel == crate::policy::CHANNEL {
                    match crate::policy::ServerPolicy::read(&data) {
                        Ok(p) => {
                            eprintln!(
                                "[session] the server's policy: {} off{}, {} allowed",
                                p.disabled.len(),
                                if p.disable_all { " and all it may" } else { "" },
                                p.allowed.len()
                            );
                            self.server_policy = Arc::new(p);
                            self.hud_dirty = true;
                        }
                        Err(e) => eprintln!("[session] ignored a {channel} message: {e}"),
                    }
                }
            }
            Common::ResourcePackPush(push) => self.handle_pack_push(push),
            Common::ResourcePackPop { id } => self.handle_pack_pop(id),
            Common::Transfer { host, port } => self.handle_transfer(&host, port),
            Common::CustomReportDetails { details } => self.report_details = details,
            // The connection thread handles these itself.
            Common::KeepAlive { .. } | Common::Disconnect { .. } => {}
        }
    }

    fn configuration(&mut self, p: cfg::Clientbound) -> Result<(), String> {
        if self.transferring()
            && !matches!(&p, cfg::Clientbound::Common(c) if transfer::handled_while_transferring(c))
        {
            return Ok(());
        }
        match p {
            cfg::Clientbound::Common(c) => self.common(c, cfg::cookie_response, cfg::pong),
            cfg::Clientbound::SelectKnownPacks(asked) => {
                let ours: Vec<KnownPack> = asked
                    .into_iter()
                    .filter(|p| self.known_packs.contains(p))
                    .collect();
                self.connection.send(cfg::select_known_packs(&ours));
            }
            cfg::Clientbound::RegistryData { registry, entries } => {
                self.collecting.add_registry(registry, entries);
            }
            cfg::Clientbound::UpdateTags(tags) => {
                self.apply_tags(&tags);
                self.collecting.tags = tags;
            }
            cfg::Clientbound::UpdateEnabledFeatures { features } => {
                self.collecting.features = features;
            }
            cfg::Clientbound::CodeOfConduct(text) => {
                if self.seen_code_of_conduct {
                    return Err("the server sent a second code of conduct".into());
                }
                self.seen_code_of_conduct = true;
                self.waiting_for_code_of_conduct = true;
                self.report(SessionEvent::CodeOfConduct(text));
            }
            cfg::Clientbound::Finish => {
                let mut c = std::mem::take(&mut self.collecting);
                // A reconfiguration starts from what the last one had.
                for (r, e) in std::mem::take(&mut self.configured.registries) {
                    if !c.registries.iter().any(|(n, _)| *n == r) {
                        c.registries.push((r, e));
                    }
                }
                if c.tags.is_empty() {
                    c.tags = std::mem::take(&mut self.configured.tags);
                }
                self.configured = c;
                self.creative.configuration += 1;
                self.containers.registries = self.configured.keys();
                self.transformers = self.configured_transformers();
                self.chat_types = self.configured_chat_types();
                self.configure_enchantments();
                self.tooltip_configure();
                self.dialog_configure();
                log_configured(&self.configured, self.server_brand.as_deref());
                // The channels a plugin may send on, as the last thing of the phase: the
                // server that ends it is there to hear them. Sent when the phase began,
                // a proxy (Velocity) that had not reached its server yet closed the
                // connection ("An internal error occurred in your connection").
                self.connection
                    .send(cfg::register(&[crate::policy::CHANNEL]));
                // The connection thread reads the play phase's chunks as they come.
                self.connection.read_sections(self.biome_bits());
                self.connection
                    .switch(Protocol::Play, cfg::finish_configuration());
                self.phase = Phase::Play;
                self.play_packets = 0;
                self.report(SessionEvent::Playing);
            }
            cfg::Clientbound::ResetChat => {}
            // `handlePostEffects` (ClientCommonPacketListenerImpl.java:198) throws with no
            // player, and there is none while configuring: the connection ends.
            cfg::Clientbound::PostEffects(_) => {
                return Err("Cannot set player post effects before the player is created.".into());
            }
            cfg::Clientbound::ServerLinks(links) => self.dialog_links(links),
            cfg::Clientbound::ShowDialog(shown) => self.dialog_show(shown),
            cfg::Clientbound::ClearDialog => self.report(SessionEvent::ClearDialog),
        }
        Ok(())
    }

    fn play(&mut self, p: play::Clientbound) -> Result<(), String> {
        if self.transferring()
            && !matches!(&p, play::Clientbound::Common(c) if transfer::handled_while_transferring(c))
        {
            return Ok(());
        }
        // Only packets that are handled reach the checker: one dropped while
        // transferring asks for no answer.
        self.connection.check(|c| c.handled(&p));
        let now = self.millis();
        match p {
            play::Clientbound::Common(c) => self.common(c, play::cookie_response, play::pong),
            play::Clientbound::StartConfiguration => {
                // What was taken in of the chat first. The level goes (`clearLevel`), and
                // with it the ticks' packets.
                if let Some(offset) = self.hud_text.take_acknowledgement() {
                    self.connection.send(play::chat_ack(offset));
                }
                self.hud_text.reconfigure();
                self.commands = Arc::default();
                self.suggest.reset();
                self.connection
                    .switch(Protocol::Configuration, play::configuration_acknowledged());
                self.phase = Phase::Configuration;
                self.collecting = Configured::default();
                // Each configuration may have its own (the listener is a new one).
                self.seen_code_of_conduct = false;
                self.waiting_for_code_of_conduct = false;
                self.dialog_reconfigure();
                self.drop_screen(false);
                self.world = None;
                self.published_for_world = false;
                self.view_published = false;
                self.publish_dirty = true;
                self.hud_dirty = true;
                self.publisher.end_level();
                self.death_screen = None;
                self.players = PlayerInfos::default();
                self.secure_chat.secure_reconfigure();
                self.teams = Teams::default();
                self.scoreboard = Scoreboard::default();
                self.camera_state.level_gone();
                // The server behind a proxy may be another now: it says anew.
                self.server_policy = Default::default();
                self.ping_meter.reset();
                self.report(SessionEvent::Reconfiguring);
            }
            play::Clientbound::Login(login) => {
                self.suggest.set_levels(&login.levels);
                eprintln!(
                    "[session] joined {} as entity {} (view {}, simulation {}, game type {})",
                    login.spawn.dimension,
                    login.player_id,
                    login.chunk_radius,
                    login.simulation_distance,
                    login.spawn.game_type
                );
                self.server_view = login.chunk_radius;
                self.drop_screen(false);
                // `handleLogin`: the new player's recipe book is a new one.
                self.recipe_books.reset();
                // A new listener's advancements (`ClientPacketListener`'s constructor).
                self.advancements_reset();
                // The channels again, now that the player is in a level: a plugin that
                // only hears of them once the player has joined still does.
                self.connection
                    .send(play::register(&[crate::policy::CHANNEL]));
                // Vanilla's `handleLogin` creates the level and holds its main thread
                // for a while, so the packets behind it (the join's teleport first) are
                // handled a frame later. Servers rely on that: vanilla's and Paper's
                // `handleAcceptTeleportPacket` measure the accept from the connection's
                // last good position, which is 0,0,0 until its first tick, and answer an
                // accept that arrives sooner with "moved too quickly" and another
                // teleport, again and again, as fast as frames go (29 setbacks on Paper
                // at an uncapped frame rate). So the game thread waits one server tick
                // here, packets and ticks alike.
                if self.login_busy_ms > 0 {
                    self.busy_until = Some(now + self.login_busy_ms);
                }
                let (level, biome_bits) = self.new_level(&login.spawn);
                self.weather_look.restart();
                self.lightning.restart();
                self.simulation_distance = login.simulation_distance;
                let entities = self.new_entities(login.player_id);
                let environment = self.environment(login.spawn.dimension_type);
                self.publisher.begin_level(Dims::of(&level));
                self.particle_level_changed();
                self.event_level_changed();
                // `setLevel`: the sounds stop.
                self.music_level_changed(false);
                let mut world =
                    World::new(&login.spawn, now, level, biome_bits, entities, environment);
                world.player.entity_id = login.player_id;
                world.player.show_death_screen = login.show_death_screen;
                world.player.portal.cooldown = login.spawn.portal_cooldown;
                // A new player, with no effects of its own, is the camera's
                // (ClientPacketListener.java:538).
                self.camera_state.post_effects.clear();
                self.camera_state.set_entity(None);
                self.hardcore = login.hardcore;
                self.reduced_debug_info = login.reduced_debug_info;
                self.debug_screen.login();
                self.online_mode = login.online_mode;
                self.world = Some(world);
                self.published_for_world = false;
                self.view_published = false;
                self.publish_dirty = true;
                self.hud_dirty = true;
                self.tps.reset();
                // A new chat session for every login, once its key pair is had.
                self.chat_session = None;
                self.keys_pending = false;
                if self.secure_chat.secure_login(login.enforces_secure_chat) {
                    self.report(SessionEvent::UnsecureServer);
                }
                if login.online_mode
                    && let Some(keys) = &self.profile_keys
                {
                    keys.prepare();
                    self.keys_pending = true;
                }
            }
            play::Clientbound::Respawn {
                spawn,
                data_to_keep,
            } => {
                // `handleRespawn`: another menu open is closed first.
                self.drop_screen(true);
                self.particle_level_changed();
                self.event_level_changed();
                let (level, biome_bits) = self.new_level(&spawn);
                self.weather_look.restart();
                self.lightning.restart();
                let id = self
                    .world
                    .as_ref()
                    .ok_or("a respawn before the login")?
                    .player
                    .entity_id;
                let entities = self.new_entities(id);
                let environment = self.environment(spawn.dimension_type);
                let w = self.world.as_mut().ok_or("a respawn before the login")?;
                let dimension_changed = spawn.dimension != w.dimension;
                if dimension_changed {
                    // Another level: what was published of the old one is void.
                    self.publisher.begin_level(Dims::of(&level));
                    w.level = level;
                    w.predictions = Predictions::new();
                    w.entities = entities;
                    w.biome_bits = biome_bits;
                    w.dimension = spawn.dimension.clone();
                    w.dimension_name = Arc::from(spawn.dimension.as_str());
                    w.spawn_point = first_spawn_point(&spawn);
                    w.environment = environment;
                    w.end_flash = w
                        .environment
                        .has_end_flashes()
                        .then(crate::weather::EndFlashState::new);
                    // A new `ClientLevel`, with a new `TickRateManager` (the server sends
                    // its state again: `PlayerList.sendLevelInfo`, PlayerList.java:667).
                    w.tick_rate_manager = clock::TickRateManager::default();
                    w.ticks = 0;
                    w.forgotten_while_dead.clear();
                } else {
                    w.entities.local_respawned();
                    w.forget_kept_chunks();
                }
                w.placements += 1;
                // `handleRespawn`: a new player, with what the server says to keep, in
                // the new game mode; not loaded until the level is ready.
                w.player = w.player.respawned(data_to_keep);
                w.last_death = last_death(&spawn);
                w.player.portal.cooldown = spawn.portal_cooldown;
                self.sounds.instance_player_replaced();
                w.player.set_game_type(spawn.game_type);
                w.player.previous_game_type = spawn.previous_game_type;
                // The new player, with no effects of its own, is the camera's
                // (ClientPacketListener.java:1284, 1308).
                self.camera_state.post_effects.clear();
                self.camera_state.set_entity(None);
                w.loaded = false;
                w.load = Some(LevelLoad::start(now));
                w.level_started = now;
                // The death screen (or the bed screen) closes for the level loading screen.
                self.death_screen = None;
                self.bed_screen = false;
                self.release_keys();
                // Another dimension's level (`setLevel`): the sounds stop, and the song.
                if dimension_changed {
                    self.music_level_changed(true);
                }
                self.hud_dirty = true;
                eprintln!(
                    "[session] respawned in {} ({} level)",
                    spawn.dimension,
                    if dimension_changed {
                        "another"
                    } else {
                        "the same"
                    }
                );
                self.report(SessionEvent::Respawned {
                    same_level: !dimension_changed,
                });
            }
            play::Clientbound::PostEffects(ids) => {
                // `handlePostEffects`: the player's, which there is from the login on.
                if self.world.is_none() {
                    return Err(
                        "Cannot set player post effects before the player is created.".into(),
                    );
                }
                eprintln!("[session] post effects: {ids:?}");
                self.camera_state.post_effects = ids;
            }
            play::Clientbound::SetCamera { camera_id } => {
                // `handleSetCamera`: only an entity there is (the player among them).
                let w = self.world.as_ref().ok_or("a camera before the login")?;
                if camera_id == w.player.entity_id {
                    self.camera_state.set_entity(None);
                } else if let Some(e) = w.entities.get(camera_id) {
                    self.camera_state
                        .set_entity(Some((camera_id, &e.info().key)));
                }
                eprintln!(
                    "[session] the camera follows {} ({:?})",
                    camera_id, self.camera_state.spectated
                );
                self.hud_dirty = true;
            }
            play::Clientbound::PlayerPosition(t) => {
                let w = self.world.as_mut().ok_or("a teleport before the login")?;
                w.player.teleport(&t);
                w.placements += 1;
                let p = &w.player;
                eprintln!(
                    "[session] teleport {} to {:.3} {:.3} {:.3} (relative bits {:#x})",
                    t.id, p.position[0], p.position[1], p.position[2], t.relatives
                );
                self.connection.send(play::accept_teleportation(
                    t.id, p.position, p.y_rot, p.x_rot,
                ));
                // Acknowledgements of earlier actions no longer move the player, and
                // breaking stops.
                w.predictions.on_teleport();
                let mut out = Vec::new();
                w.game_mode.stop_destroy_block(&mut w.player, &mut out);
                w.hand_on_cracks();
                for p in out {
                    self.connection.send(p);
                }
                self.hud_dirty = true;
            }
            // `handleRotatePlayer`: turned by the server (`/rotate`), the player says where
            // it looks at once (`ClientPacketListener.java:836`).
            play::Clientbound::PlayerRotation {
                y_rot,
                relative_y,
                x_rot,
                relative_x,
            } => {
                let w = self.world.as_mut().ok_or("a rotation before the login")?;
                w.player.rotate(y_rot, relative_y, x_rot, relative_x);
                let (y, x) = (w.player.y_rot, w.player.x_rot);
                self.connection
                    .send(play::move_player_rot(y, x, false, false));
            }
            play::Clientbound::GameEvent { event, param } => {
                if let Some(w) = &mut self.world {
                    match event {
                        GAME_EVENT_CHANGE_GAME_MODE => {
                            w.player
                                .set_game_type_noting_previous((param + 0.5).floor() as i32);
                            self.hud_dirty = true;
                        }
                        GAME_EVENT_IMMEDIATE_RESPAWN => {
                            w.player.show_death_screen = param == 0.0;
                            self.hud_dirty = true;
                        }
                        GAME_EVENT_LEVEL_CHUNKS_LOAD_START => {
                            if let Some(l) = &mut w.load
                                && l.loading_packets_received()
                            {
                                self.section_wait += 1;
                            }
                        }
                        _ => {
                            w.level.weather.game_event(event, param);
                            self.sounds.game_event(&w.player, event, param);
                        }
                    }
                }
                self.event_game_event(event);
            }
            // `handleLevelChunkWithLight`. Vanilla queues the chunk's light and applies
            // it with a later frame; here it comes with the chunk, so the chunk is never
            // seen without its light.
            play::Clientbound::LevelChunk {
                x,
                z,
                heightmaps,
                sections,
                block_entities,
                light,
            } => {
                if let Some(w) = &mut self.world {
                    let packet = ChunkPacket {
                        heightmaps: &heightmaps,
                        sections,
                        block_entities: &block_entities,
                        light: &light,
                    };
                    if let Err(e) = w.level.load_chunk_packet(x, z, packet, w.biome_bits) {
                        return Err(format!("chunk {x} {z}: {e}"));
                    }
                    w.forgotten_while_dead.retain(|&c| c != (x, z));
                    w.entities.chunk_loaded(x, z);
                }
            }
            // `handleLightUpdatePacket`: the server's light after a block changed.
            play::Clientbound::LightUpdate { x, z, light } => {
                if let Some(w) = &mut self.world {
                    w.level.update_light(x, z, &light);
                }
            }
            // `handleBlockEntityData`: kept for drawing.
            play::Clientbound::BlockEntityData { pos, kind, tag } => {
                if let Some(w) = &mut self.world {
                    w.level.set_block_entity_data(pos, kind, tag);
                }
            }
            play::Clientbound::ChunksBiomes { chunks } => {
                if let Some(w) = &mut self.world {
                    for (x, z, biomes) in chunks {
                        if let Err(e) = w.level.load_biomes(x, z, biomes, w.biome_bits) {
                            return Err(format!("biomes of chunk {x} {z}: {e}"));
                        }
                    }
                }
            }
            play::Clientbound::ForgetLevelChunk { x, z } => {
                if let Some(w) = &mut self.world {
                    w.entities.chunk_unloaded(x, z);
                    // The server forgets every chunk around a player it takes out of the
                    // level (`ChunkMap.removeEntity`, 20 ticks after dying). Vanilla's
                    // client drops their data but keeps drawing what it had built of them
                    // while nothing changes there, so the world stays behind the death
                    // screen: the chunks stay until the player lives again.
                    if w.player.is_dead_or_dying() {
                        if !w.forgotten_while_dead.contains(&(x, z)) {
                            w.forgotten_while_dead.push((x, z));
                        }
                    } else {
                        w.level.forget_chunk(x, z);
                    }
                }
            }
            // `setServerVerifiedBlockState`: a predicted block keeps the server's state
            // until the prediction is acknowledged.
            play::Clientbound::BlockUpdate { pos, state } => {
                if let Some(w) = &mut self.world {
                    w.predictions.server_block(&mut w.level, pos, state);
                }
            }
            play::Clientbound::SectionBlocksUpdate { section, changes } => {
                if let Some(w) = &mut self.world {
                    for (rel, state) in changes {
                        let rel = i32::from(rel);
                        let pos = [
                            section[0] * 16 + (rel >> 8 & 15),
                            section[1] * 16 + (rel & 15),
                            section[2] * 16 + (rel >> 4 & 15),
                        ];
                        w.predictions.server_block(&mut w.level, pos, state);
                    }
                }
            }
            // `handleBlockEvent`: pistons move, shulker boxes open, bells swing.
            play::Clientbound::BlockEvent { pos, b0, b1, .. } => {
                if let Some(w) = &mut self.world
                    && let Some(physics) = &self.physics
                {
                    let game_time = w.game_time;
                    interact::World::new(
                        &mut w.level,
                        &mut w.predictions,
                        &physics.blocks,
                        &self.tags,
                        &w.entities,
                        &w.fluid_shapes,
                    )
                    .block_event(pos, b0, b1, game_time);
                }
            }
            play::Clientbound::BlockChangedAck { sequence } => {
                if let Some(w) = &mut self.world
                    && let Some(physics) = &self.physics
                {
                    w.predictions.acknowledge(
                        sequence,
                        &mut w.level,
                        &physics.blocks,
                        &mut w.player,
                    );
                }
            }
            play::Clientbound::UpdateTags(tags) => {
                self.apply_tags(&tags);
                self.dialog_tags(&tags);
                // `handleUpdateTags`: the creative tag search is made again.
                self.creative.state.forget_trees();
                self.hud_dirty = true;
            }
            play::Clientbound::UpdateAttributes {
                entity_id,
                attributes,
            } => {
                if let Some(w) = &mut self.world {
                    if entity_id == w.player.entity_id {
                        w.player.apply_attributes(&attributes);
                        self.hud_dirty = true;
                    } else {
                        w.entities.update_attributes(entity_id, &attributes);
                        if w.player
                            .riding
                            .as_ref()
                            .is_some_and(|r| r.vehicle == entity_id)
                        {
                            self.hud_dirty = true;
                        }
                    }
                }
            }
            play::Clientbound::SetEntityMotion {
                entity_id,
                movement,
            } => {
                // `lerpMotion`: the velocity is replaced (knockback).
                if let Some(w) = &mut self.world {
                    if entity_id == w.player.entity_id {
                        w.player.delta = movement;
                    } else {
                        w.entities.set_motion(entity_id, movement);
                    }
                }
            }
            play::Clientbound::Explode {
                player_knockback,
                particle_effects,
            } => {
                if particle_effects.play_sound && self.world.is_some() {
                    self.sounds
                        .explosion(&particle_effects.sound, particle_effects.center);
                }
                self.particle_explosion(&particle_effects);
                // `pushFromExplosion`: added to the velocity, if finite.
                if let Some(w) = &mut self.world
                    && let Some(k) = player_knockback
                    && k.iter().all(|v| v.is_finite())
                {
                    let d = &mut w.player.delta;
                    *d = [d[0] + k[0], d[1] + k[1], d[2] + k[2]];
                }
            }
            play::Clientbound::UpdateRecipes {
                item_sets,
                stonecutter,
            } => {
                self.containers.work.stonecutter = stonecutter;
                self.recipe_sets = crate::item::RecipeSets::new();
                for (key, items) in item_sets {
                    self.recipe_sets.set(&key, items);
                }
            }
            play::Clientbound::RecipeBookAdd { entries, replace } => {
                self.recipe_book_add(entries, replace);
            }
            play::Clientbound::RecipeBookRemove { recipes } => self.recipe_book_remove(&recipes),
            play::Clientbound::UpdateAdvancements(p) => self.advancements_update(*p),
            play::Clientbound::SelectAdvancementsTab { tab } => self.advancements_select(tab),
            play::Clientbound::RecipeBookSettings(s) => self.recipe_book_settings(s),
            play::Clientbound::PlaceGhostRecipe {
                container_id,
                recipe,
            } => self.recipe_book_ghost(container_id, &recipe),
            play::Clientbound::SetHeldSlot { slot } => {
                // `Inventory.isHotbarSlot`.
                if let Some(w) = &mut self.world
                    && (0..9).contains(&slot)
                {
                    w.player.inventory.selected = slot;
                    self.hud_dirty = true;
                }
            }
            play::Clientbound::PongResponse { time } => {
                // Timed when the connection's thread read it, where vanilla handles it
                // (`handlePongResponse` does not wait for the game thread,
                // ClientPacketListener.java:2491-2493); in a bundle, now.
                let since = self.pong_read.take().map(|read| read.elapsed());
                let at = self.micros() - since.map_or(0, |s| s.as_micros() as i64);
                self.ping_meter.pong(time, at);
                // (`Util.getMillis() - packet.time()`, by the clock the request carried.)
                let read = at.div_euclid(1000) + self.ping_clock.unwrap_or(0);
                self.debug_screen.pong(read - time);
            }
            play::Clientbound::DebugSample { sample } => self.debug_screen.sample(&sample),
            play::Clientbound::TickingState { tick_rate, frozen } => {
                // `handleTickingState` (ClientPacketListener.java:694-701).
                if let Some(w) = &mut self.world {
                    let m = &mut w.tick_rate_manager;
                    m.set_tick_rate(tick_rate);
                    m.set_frozen(frozen);
                    // A new rate, the game frozen or thawed, or a `/tick sprint` begun or
                    // ended (the server says its state again then, unchanged or not:
                    // `requestGameToSprint` and `finishTickSprint`,
                    // ServerTickRateManager.java:70-95): the time packets before it
                    // measure another rate.
                    self.tps.reset();
                    self.hud_dirty = true;
                }
            }
            play::Clientbound::TickingStep { tick_steps } => {
                // `handleTickingStep` (ClientPacketListener.java:704-710): `/tick step`'s
                // ticks, run from the next tick on while the game is frozen.
                if let Some(w) = &mut self.world {
                    w.tick_rate_manager.set_frozen_ticks_to_run(tick_steps);
                }
            }
            // `handleTagQueryPacket`: an answer to F3 + I.
            play::Clientbound::TagQuery {
                transaction_id,
                tag,
            } => {
                self.debug_tag_query(transaction_id, tag);
                self.hud_dirty = true;
            }
            play::Clientbound::AddEntity(add) => {
                if let Some(w) = &mut self.world
                    && let Some(physics) = &self.physics
                {
                    w.entities.add(&add, &physics.entity_types, &self.players);
                    w.entities.look_added(add.entity_id, &physics.items);
                    self.creature_added(add.entity_id);
                }
            }
            // `handleRemoveEntities` (ClientPacketListener.java:770): gone at once. Twenty
            // ticks after the player dies the server takes it out of the level and stops
            // tracking every entity for it (ChunkMap.java:1168), so the other players
            // leave the picture behind the death screen, in vanilla's client too.
            play::Clientbound::RemoveEntities { ids } => {
                self.particle_entities_removed(&ids);
                self.event_entities_removed(&ids);
                if let Some(w) = &mut self.world {
                    if w.player
                        .riding
                        .as_ref()
                        .is_some_and(|r| ids.contains(&r.vehicle))
                    {
                        self.hud_dirty = true;
                    }
                    for id in ids {
                        w.entities.remove(id);
                    }
                }
            }
            play::Clientbound::MoveEntity {
                entity_id,
                delta,
                rotation,
                on_ground,
            } => {
                if let Some(w) = &mut self.world {
                    w.entities
                        .move_entity(entity_id, delta.as_ref(), rotation, on_ground);
                }
            }
            play::Clientbound::TeleportEntity {
                entity_id,
                change,
                on_ground,
            } => {
                if let Some(w) = &mut self.world
                    && let Some(p) =
                        w.entities
                            .teleport(entity_id, &change, on_ground, &mut w.player)
                {
                    self.connection.send(p);
                }
            }
            play::Clientbound::EntityPositionSync {
                entity_id,
                path,
                y_rot,
                x_rot,
                on_ground,
            } => {
                if let Some(w) = &mut self.world {
                    w.entities.position_sync(
                        entity_id,
                        &path,
                        y_rot,
                        x_rot,
                        on_ground,
                        &mut w.player,
                    );
                }
            }
            play::Clientbound::SetEntityData {
                entity_id, values, ..
            } => {
                self.particle_entity_data(entity_id, &values);
                self.event_entity_data(entity_id, &values);
                if let Some(w) = &mut self.world
                    && let Some(physics) = &self.physics
                {
                    if entity_id == w.player.entity_id {
                        if w.player.set_data(&values, &physics.entity_types) {
                            w.player.move_to_bed(&Env {
                                level: &w.level,
                                blocks: &physics.blocks,
                                tags: &self.tags,
                                colliders: &[],
                                others: None,
                            });
                        }
                        self.hud_dirty = true;
                    } else {
                        w.entities
                            .set_data(entity_id, &values, &physics.entity_types);
                        w.entities.set_look_data(entity_id, &values, &physics.items);
                        if w.player
                            .riding
                            .as_ref()
                            .is_some_and(|r| r.vehicle == entity_id)
                        {
                            self.hud_dirty = true;
                        }
                    }
                }
            }
            play::Clientbound::SetPassengers {
                vehicle,
                passengers,
            } => {
                if let Some(w) = &mut self.world {
                    // Getting on something says how to get off.
                    let mounted = w.player.riding.as_ref().map(|r| r.vehicle) == Some(vehicle);
                    let player_in_passengers = passengers.contains(&w.player.entity_id);
                    if mounted || player_in_passengers {
                        self.hud_dirty = true;
                    }
                    if !mounted
                        && player_in_passengers
                        && let Some(on) = w.entities.get(vehicle)
                    {
                        let key = if on.info.key == "minecraft:cushion" {
                            "mount.sit"
                        } else {
                            "mount.onboard"
                        };
                        let mut sneak = Compound::new();
                        sneak.put("keybind", Tag::String("key.sneak".into()));
                        let text = translation(key, vec![Tag::Compound(sneak)]);
                        self.hud_text.set_overlay(text, false);
                    }
                    if let Some((y, x)) = w.entities.set_passengers(vehicle, &passengers) {
                        w.player.y_rot = y % 360.0;
                        // A boat turns the head too.
                        if x.is_none() {
                            w.player.head_y_rot = y;
                        }
                        if let Some(x) = x {
                            w.player.x_rot = x.clamp(-90.0, 90.0) % 360.0;
                        }
                        w.player.old_rot = (w.player.y_rot, w.player.x_rot);
                    }
                    w.entities.sync_riding(&mut w.player);
                }
            }
            play::Clientbound::SetPlayerTeam {
                name,
                method,
                parameters,
                players,
            } => {
                self.teams
                    .apply(&name, method, parameters.as_ref(), &players);
            }
            play::Clientbound::SetObjective {
                name,
                method,
                display_name,
                hearts,
                number_format,
            } => {
                self.scoreboard
                    .set_objective(&name, method, display_name, hearts, number_format);
            }
            play::Clientbound::SetDisplayObjective { slot, objective } => {
                self.scoreboard.set_display(slot, &objective);
            }
            play::Clientbound::SetScore {
                owner,
                objective,
                score,
                display,
                number_format,
            } => {
                self.scoreboard
                    .set_score(&owner, &objective, score, display, number_format);
            }
            play::Clientbound::ResetScore { owner, objective } => {
                self.scoreboard.reset_score(&owner, objective.as_deref());
            }
            play::Clientbound::PlayerInfoUpdate { actions, entries } => {
                if let Some(w) = &mut self.world
                    && let Some(mode) = self.players.changed_game_mode(self.uuid, actions, &entries)
                {
                    w.player.on_game_mode_changed(mode);
                }
                self.players.update(actions, &entries);
                self.secure_chat.secure_player_info(actions, &entries)?;
                // A rename of the player's own entry (taken out and added again under
                // another name), for Nick Hider: the login's name is the first one.
                if let Some(info) = self.players.get(self.uuid) {
                    let was = self.own_listed.as_deref().unwrap_or(&self.name);
                    if info.name != was {
                        self.own_listed = Some(info.name.clone());
                        self.report(SessionEvent::Renamed {
                            name: info.name.clone(),
                        });
                    }
                }
                // `isSpectator` reads the player's entry (kept once found, so a removal
                // leaves it as it was).
                if let Some(w) = &mut self.world
                    && let Some(info) = self.players.get(self.uuid)
                {
                    let p = &mut w.player;
                    let was = (p.spectator, p.creative);
                    p.spectator = info.game_mode == play::SPECTATOR;
                    p.creative = info.game_mode == play::CREATIVE;
                    self.hud_dirty |= (p.spectator, p.creative) != was;
                }
                // The HUD has the player's own latency too.
                self.hud_dirty |= entries.iter().any(|e| e.uuid == self.uuid);
            }
            play::Clientbound::PlayerInfoRemove { ids } => {
                self.players.remove(&ids);
                self.secure_chat.secure_remove(&ids);
                self.hud_dirty |= ids.contains(&self.uuid);
            }
            play::Clientbound::PlayerCombatKill { player_id, message } => {
                // `handlePlayerCombatKill`: the local player's death opens the death
                // screen, or asks to respawn at once.
                let Some(w) = &self.world else {
                    return Ok(());
                };
                if player_id == w.player.entity_id {
                    self.hud_dirty = true;
                    if w.player.show_death_screen {
                        self.open_death_screen(Some(message));
                    } else {
                        self.connection
                            .send(play::client_command(play::CLIENT_COMMAND_PERFORM_RESPAWN));
                    }
                }
            }
            play::Clientbound::SetHealth {
                health,
                food,
                saturation,
            } => {
                // `hurtTo` and the food data.
                if let Some(w) = &mut self.world {
                    // Less health than the server set before is a hurt to the Combo
                    // Counter (one with no damage event: a stronger hit within the
                    // invulnerable ticks).
                    if w.player.first_person.health_was_set() && health < w.player.health {
                        self.hud.hits.hurt(self.hud.ticks());
                    }
                    w.player.hurt_to(health);
                    w.player.food = food;
                    w.player.saturation = saturation;
                    self.hud_dirty = true;
                }
            }
            play::Clientbound::SetExperience {
                progress,
                level,
                total,
            } => {
                // `setExperienceValues`.
                if let Some(w) = &mut self.world {
                    w.player.experience_progress = progress;
                    w.player.experience_level = level;
                    w.player.total_experience = total;
                    self.hud_dirty = true;
                }
            }
            play::Clientbound::ContainerSetContent {
                container_id,
                state_id,
                items,
                carried,
            } => {
                if crate::menu::log_enabled() {
                    let n = items.iter().filter(|s| !s.is_empty()).count();
                    eprintln!(
                        "[menu] got set_content container {container_id} state {state_id}: {} slots ({n} filled), carried {}*{}",
                        items.len(),
                        carried.item,
                        carried.count
                    );
                }
                // Container 0 is the inventory's menu, whatever is open; another goes to
                // the open menu if it is that one.
                if let Some(w) = &mut self.world
                    && let Some(physics) = &self.physics
                {
                    let it = &physics.items;
                    let stacks: Vec<crate::item::Stack> =
                        items.iter().map(|s| it.stack(s)).collect();
                    let p = &mut w.player;
                    let menu = if container_id == 0 {
                        Some(&mut p.menus.inventory)
                    } else {
                        p.menus.open.as_mut().filter(|m| m.id == container_id)
                    };
                    if let Some(menu) = menu {
                        if crate::menu::log_enabled() {
                            let r = &self.containers.registries;
                            crate::menu::stations::log_resent(menu, &p.inventory, 0, &stacks, r);
                        }
                        menu.initialize(&mut p.inventory, state_id, stacks, it.stack(&carried));
                        self.hud.slots_replaced();
                    }
                }
                self.hud_dirty = true;
                self.work_outbox();
            }
            play::Clientbound::ContainerSetSlot {
                container_id,
                state_id,
                slot,
                item,
            } => {
                if crate::menu::log_enabled() {
                    eprintln!(
                        "[menu] got set_slot container {container_id} state {state_id} slot {slot}: {}*{}{}",
                        item.item,
                        item.count,
                        if item.patch.is_empty() { "" } else { "+patch" }
                    );
                }
                let mut creative_heard = false;
                if let Some(w) = &mut self.world
                    && let Some(physics) = &self.physics
                {
                    let s = physics.items.stack(&item);
                    let p = &mut w.player;
                    if container_id == 0 {
                        // `InventoryMenu.isHotbarSlot`: the hotbar, then the off hand.
                        if let Some(shown @ 0..crate::hud::SLOTS) =
                            usize::try_from(slot).ok().and_then(|i| i.checked_sub(36))
                        {
                            let at = if shown == crate::hud::OFF_HAND {
                                crate::inventory::SLOT_OFFHAND
                            } else {
                                shown
                            };
                            self.hud.slot_set(shown, p.inventory.get(at), &s);
                        }
                        p.menus
                            .inventory
                            .set_item(&mut p.inventory, i32::from(slot), state_id, s);
                        creative_heard = true;
                    } else if let Some(menu) =
                        p.menus.open.as_mut().filter(|m| m.id == container_id)
                    {
                        if crate::menu::log_enabled()
                            && let Ok(at) = usize::try_from(slot)
                        {
                            let r = &self.containers.registries;
                            let one = std::slice::from_ref(&s);
                            crate::menu::stations::log_resent(menu, &p.inventory, at, one, r);
                        }
                        menu.set_item(&mut p.inventory, i32::from(slot), state_id, s);
                        self.hud.slots_replaced();
                    }
                }
                // The creative screen's listener hears it (and sends it back).
                if creative_heard {
                    self.creative_set_slot();
                }
                self.hud_dirty = true;
                self.work_outbox();
            }
            play::Clientbound::SetPlayerInventory { slot, item } => {
                if crate::menu::log_enabled() {
                    eprintln!(
                        "[menu] got set_player_inventory slot {slot}: {}*{}",
                        item.item, item.count
                    );
                }
                if let Some(w) = &mut self.world
                    && let Some(physics) = &self.physics
                    && let Ok(slot) = usize::try_from(slot)
                {
                    w.player.inventory.set(slot, physics.items.stack(&item));
                    match slot {
                        0..9 => self.hud.slot_replaced(slot),
                        crate::inventory::SLOT_OFFHAND => {
                            self.hud.slot_replaced(crate::hud::OFF_HAND);
                        }
                        _ => {}
                    }
                }
                self.hud_dirty = true;
            }
            play::Clientbound::SetCursorItem { item } => {
                if crate::menu::log_enabled() {
                    eprintln!("[menu] got set_cursor_item {}*{}", item.item, item.count);
                }
                // (Not while the creative screen is up.)
                if let Some(w) = &mut self.world
                    && let Some(physics) = &self.physics
                    && !self.creative.state.screen.is_some()
                {
                    w.player.menus.container_mut().carried = physics.items.stack(&item);
                }
                self.hud_dirty = true;
            }
            play::Clientbound::OpenScreen {
                container_id,
                menu_type,
                title,
            } => {
                self.open_screen(container_id, menu_type, title);
                self.hud_dirty = true;
            }
            play::Clientbound::OpenBook { hand } => {
                let hand = if hand == 0 {
                    crate::inventory::Hand::Main
                } else {
                    crate::inventory::Hand::Off
                };
                if let Some(w) = &self.world
                    && let Some(pages) = stations::book_access(w.player.hand(hand))
                {
                    self.report(SessionEvent::OpenBookView {
                        pages: pages.into(),
                    });
                }
                self.hud_dirty = true;
            }
            play::Clientbound::ContainerClose { container_id } => {
                eprintln!("[menu] the server closed container {container_id}");
                self.server_close_screen();
                self.hud_dirty = true;
            }
            play::Clientbound::ContainerSetData {
                container_id,
                id,
                value,
            } => {
                if crate::menu::log_enabled() {
                    eprintln!("[menu] got set_data container {container_id} {id} = {value}");
                }
                if let Some(w) = &mut self.world
                    && w.player.menus.container().id == container_id
                {
                    w.player
                        .menus
                        .container_mut()
                        .set_data(i32::from(id), i32::from(value));
                }
                self.hud_dirty = true;
            }
            play::Clientbound::MountScreenOpen {
                container_id,
                inventory_columns,
                entity_id,
            } => {
                self.mount_screen_open(container_id, inventory_columns, entity_id);
                self.hud_dirty = true;
            }
            play::Clientbound::MapItemData(p) => {
                // `handleMapItemData` (the level is there from the login on).
                let w = self.world.as_mut().ok_or("map data before the login")?;
                if crate::map::log_enabled() {
                    eprintln!(
                        "[map] {} scale {} locked {} decorations {:?} patch {:?}",
                        p.map_id,
                        p.scale,
                        p.locked,
                        p.decorations.as_ref().map(|d| {
                            d.iter()
                                .map(|d| (d.kind.name(), d.x, d.y, d.rot))
                                .collect::<Vec<_>>()
                        }),
                        p.patch
                            .as_ref()
                            .map(|q| (q.start_x, q.start_y, q.width, q.height)),
                    );
                }
                w.maps.handle(&p)?;
            }
            play::Clientbound::MerchantOffers {
                container_id,
                offers,
                villager_level,
                villager_xp,
                show_progress,
                can_restock,
            } => {
                self.merchant_offers(
                    container_id,
                    &offers,
                    villager_level,
                    villager_xp,
                    show_progress,
                    can_restock,
                );
                self.hud_dirty = true;
            }
            play::Clientbound::Cooldown { group, duration } => {
                if let Some(w) = &mut self.world {
                    if duration == 0 {
                        w.player.cooldowns.remove(&group);
                    } else {
                        w.player.cooldowns.add(&group, duration);
                    }
                    self.hud_dirty = true;
                }
            }
            play::Clientbound::LevelParticles(packet) => self.particle_packet(&packet),
            play::Clientbound::Animate { entity_id, action } => {
                self.particle_animate(entity_id, action);
            }
            play::Clientbound::EntityEvent { entity_id, event } => {
                self.particle_entity_event(entity_id, event);
                self.event_entity_event(entity_id, event);
                if event == crate::sound::ENTITY_EVENT_DEATH {
                    let died = self.hud.hits.died(entity_id, self.hud.ticks());
                    if died.is_some() {
                        self.hud_dirty = true;
                    }
                    if self.hit_sounds.kill(died)
                        && let Some(w) = &self.world
                    {
                        self.sounds.hits_kill(&w.player);
                    }
                }
                if let Some(w) = &self.world
                    && event == crate::sound::ENTITY_EVENT_DEATH
                    && entity_id == w.player.entity_id
                {
                    self.sounds.death(&w.player);
                }
                // `Player.handleEntityEvent`: the server finished the item's use; the
                // player's operator level (events 24 to 28: levels 0 to 4).
                if let Some(w) = &mut self.world
                    && entity_id == w.player.entity_id
                {
                    self.hud_dirty = true;
                    match event {
                        // `handleEntityEvent`: the item that saved the player is shown
                        // (`displayItemActivation(findTotem(player))`).
                        crate::sound::ENTITY_EVENT_TOTEM => {
                            let p = &w.player;
                            let shown =
                                first_person::find_totem(p.hand(Hand::Main), p.hand(Hand::Off))
                                    .cloned()
                                    .unwrap_or_else(|| totem_of_undying(self.physics.as_ref()));
                            w.item_activation.activate(shown);
                        }
                        2 => {
                            let last = &mut w.player.first_person.last_kinetic_hit;
                            if last.is_none_or(|time| w.game_time.saturating_sub(time) > 10) {
                                *last = Some(w.game_time);
                                // `KineticWeapon.makeLocalHitSound`.
                                let p = &w.player;
                                let hit = &p.active_item().c.spear_hit_sound;
                                if let Some(event) = hit.as_ref().and_then(|s| s.event()) {
                                    let at = crate::sound::SoundAt::Entity {
                                        id: p.entity_id,
                                        position: p.position,
                                    };
                                    self.sounds.use_sound(crate::sound::UseSound {
                                        at,
                                        ..crate::sound::UseSound::player(p.position, event)
                                    });
                                }
                            }
                        }
                        ENTITY_EVENT_USE_ITEM_COMPLETE => {
                            if let Some(physics) = &self.physics {
                                let colliders = w.entities.colliders(&w.player);
                                let env = Env {
                                    level: &w.level,
                                    blocks: &physics.blocks,
                                    tags: &self.tags,
                                    colliders: &colliders,
                                    others: None,
                                };
                                w.player.complete_using_item(&env);
                            }
                        }
                        // `Player.handleEntityEvent`: the debug information is
                        // reduced (22) or whole again (23).
                        22 | 23 => self.reduced_debug_info = event == 22,
                        24..=28 => {
                            w.player.permission_level = i32::from(event) - 24;
                            self.suggest.changed();
                        }
                        _ => {}
                    }
                } else if let Some(w) = &mut self.world {
                    w.entities.entity_event(entity_id, event);
                    w.entities
                        .hook_entity_event(entity_id, event, &mut w.player);
                }
                // Items breaking, the totem's sound, the local player's sounds the event
                // started.
                self.living_entity_event(entity_id, event);
            }
            play::Clientbound::PlayerAbilities {
                flags,
                flying_speed,
                walking_speed,
            } => {
                if let Some(w) = &mut self.world {
                    w.player.abilities.apply(flags, flying_speed, walking_speed);
                    self.hud_dirty = true;
                }
            }
            play::Clientbound::UpdateMobEffect {
                entity_id,
                effect,
                amplifier,
                duration,
                flags,
            } => {
                // Other entities' effects don't move them on the client; a spectating
                // camera sees through their eyes (`FogRenderer`'s camera entity).
                let effect = Effect {
                    id: effect,
                    amplifier,
                    duration,
                    flags,
                };
                if let Some(w) = &mut self.world {
                    if entity_id == w.player.entity_id {
                        w.player.update_effect(effect);
                        self.hud_dirty = true;
                    } else if w.entities.get(entity_id).is_some() {
                        w.entity_effects
                            .entry(entity_id)
                            .or_default()
                            .update(effect);
                    }
                }
            }
            play::Clientbound::RemoveMobEffect { entity_id, effect } => {
                if let Some(w) = &mut self.world {
                    if entity_id == w.player.entity_id {
                        w.player.remove_effect(effect);
                        self.hud_dirty = true;
                    } else if let Some(e) = w.entity_effects.get_mut(&entity_id) {
                        e.remove(effect);
                        if e.is_empty() {
                            w.entity_effects.remove(&entity_id);
                        }
                    }
                }
            }
            // The connection thread answers these.
            play::Clientbound::ChunkBatchStart | play::Clientbound::ChunkBatchFinished { .. } => {}
            play::Clientbound::MoveVehicle {
                position,
                y_rot,
                x_rot,
            } => {
                if let Some(w) = &mut self.world
                    && let Some(p) = w.entities.move_vehicle(position, y_rot, x_rot)
                {
                    self.connection.send(p);
                }
            }
            play::Clientbound::SetEquipment { entity_id, slots } => {
                if let Some(w) = &mut self.world {
                    w.entities.set_equipment(entity_id, &slots);
                    if let Some(physics) = &self.physics {
                        w.entities.set_worn(entity_id, &slots, &physics.items);
                    }
                }
            }
            play::Clientbound::SetEntityLink { entity_id, holder } => {
                if let Some(w) = &mut self.world {
                    w.entities.set_leash(entity_id, holder);
                }
            }
            play::Clientbound::SetSimulationDistance { distance } => {
                self.simulation_distance = distance;
                if let Some(w) = &mut self.world {
                    w.entities.simulation_distance = distance;
                }
            }
            play::Clientbound::RotateHead {
                entity_id,
                y_head_rot,
            } => {
                if let Some(w) = &mut self.world {
                    w.entities.rotate_head(entity_id, y_head_rot);
                }
            }
            play::Clientbound::DamageEvent {
                entity_id,
                source_type,
                cause,
                direct,
            } => {
                let effects = self.damage_effects(source_type);
                let thorns = self.hits_thorns(source_type);
                if let Some(w) = &mut self.world {
                    let tick = self.hud.ticks();
                    let own = w.player.entity_id;
                    let before = self.hud.hits;
                    (self.hud.hits).damage_event(own, tick, entity_id, cause, direct, thorns);
                    // The Hit Indicator's sound for a hit of the player's.
                    let player = ruthenium_data::v26_3::registries::EntityType::Player as i32;
                    let on_player = w
                        .entities
                        .get(entity_id)
                        .is_some_and(|e| e.entity_type == player);
                    if self.hit_sounds.hit(&before, &self.hud.hits, on_player) {
                        self.sounds.hits_hit(&w.player);
                    }
                    if self.hud.hits != before || entity_id == w.player.entity_id {
                        self.hud_dirty = true;
                    }
                    if entity_id == w.player.entity_id {
                        w.player.handle_damage_event();
                        self.sounds.hurt(&w.player, &effects);
                    } else {
                        w.entities.damaged(entity_id);
                    }
                }
            }
            play::Clientbound::HurtAnimation { entity_id, yaw } => {
                if let Some(w) = &mut self.world {
                    if entity_id == w.player.entity_id {
                        w.player.first_person.hurt(Some(yaw));
                        self.hud_dirty = true;
                    } else {
                        w.entities.hurt(entity_id);
                    }
                }
            }
            // `handleBlockDestruction`.
            play::Clientbound::BlockDestruction { id, pos, progress } => {
                if let Some(w) = &mut self.world {
                    w.destruction.set(id, pos, i32::from(progress), w.game_time);
                }
            }
            play::Clientbound::SwingAnimation {
                entity_id,
                off_hand,
                animation,
                duration,
            } => {
                if let Some(w) = &mut self.world {
                    if entity_id == w.player.entity_id {
                        let hand = if off_hand { Hand::Off } else { Hand::Main };
                        w.player.swing(hand, (animation, duration));
                        self.hud_dirty = true;
                    } else {
                        let swing = Swing {
                            off_hand,
                            kind: animation,
                            duration,
                        };
                        w.entities.swing(entity_id, swing);
                    }
                }
            }
            // `handleSetTime`: the game time, then the clocks tick up to it and take
            // the server's values.
            play::Clientbound::SetTime { game_time, clocks } => {
                if let Some(w) = &mut self.world {
                    w.game_time = game_time;
                    w.clocks.handle_updates(game_time, &clocks);
                    self.tps.time_packet(now, game_time);
                }
            }
            play::Clientbound::SetChunkCacheRadius { radius } => self.server_view = radius,
            // `handleSetSpawn` (`getWorldBorderAdjustedRespawnData`: one outside the
            // border is its middle; how high is left out, as nothing goes by it).
            play::Clientbound::SetDefaultSpawnPosition {
                dimension,
                position,
            } => {
                if let Some(w) = &mut self.world {
                    let mut at = play::unpack_block_pos(position);
                    if !w.level.border.block_within_bounds(at) {
                        let [x, z] = w.level.border.center();
                        at = [x.floor() as i32, 0, z.floor() as i32];
                    }
                    w.spawn_point = Some(GlobalPos {
                        dimension: dimension.into(),
                        at,
                    });
                }
            }
            // The world border's packets.
            p @ (play::Clientbound::InitializeBorder { .. }
            | play::Clientbound::SetBorderCenter { .. }
            | play::Clientbound::SetBorderLerpSize { .. }
            | play::Clientbound::SetBorderSize { .. }
            | play::Clientbound::SetBorderWarningDelay { .. }
            | play::Clientbound::SetBorderWarningDistance { .. }) => {
                if let Some(w) = &mut self.world {
                    w.level.border.handle(&p);
                    self.hud_dirty = true;
                }
            }
            play::Clientbound::SystemChat { content, overlay } => {
                if overlay {
                    self.hud_text.set_overlay(content, false);
                } else {
                    self.hud_text.system_message(self.hud.ticks(), content);
                }
                self.hud_dirty = true;
            }
            play::Clientbound::PlayerChat(chat) => {
                let time = unix_millis();
                let ticks = self.hud.ticks();
                let receive = crate::hud_text::ChatReceive {
                    only_secure: self.secure_chat.only_show,
                    lang: &*self.containers.work.language,
                };
                let sender = self.secure_chat.sender(chat.sender);
                if sender.is_none() {
                    eprintln!(
                        "[chat] a message from {:032x}, who isn't listed",
                        chat.sender
                    );
                }
                let told = self.hud_text.player_chat(
                    ticks,
                    time,
                    &chat,
                    sender,
                    &self.chat_types,
                    &receive,
                )?;
                if let Some(offset) = told {
                    self.connection.send(play::chat_ack(offset));
                }
                self.hud_dirty = true;
            }
            play::Clientbound::Commands(tree) => {
                self.commands = Arc::from(tree);
                self.suggest.set_tree(self.commands.clone());
                self.dialog_set_commands();
            }
            play::Clientbound::ServerLinks(links) => self.dialog_links(links),
            play::Clientbound::ShowDialog(shown) => self.dialog_show(shown),
            play::Clientbound::ClearDialog => self.report(SessionEvent::ClearDialog),
            play::Clientbound::CommandSuggestions {
                id,
                start,
                length,
                entries,
            } => {
                if std::env::var_os("RUTHENIUM_SUGGEST_LOG").is_some() {
                    let texts: Vec<&str> = entries.iter().map(|(t, _)| t.as_str()).collect();
                    let tips = entries.iter().filter(|(_, t)| t.is_some()).count();
                    eprintln!(
                        "[suggest] answer {id}: {start}+{length} {texts:?} ({tips} with tooltips)"
                    );
                }
                self.suggest.answer(SuggestAnswer {
                    id,
                    start,
                    length,
                    entries,
                });
            }
            play::Clientbound::CustomChatCompletions { action, entries } => {
                self.suggest.completions(action, &entries);
            }
            play::Clientbound::DisguisedChat { message, kind } => {
                let ticks = self.hud.ticks();
                self.hud_text
                    .disguised(ticks, unix_millis(), &message, &kind, &self.chat_types)?;
                self.hud_dirty = true;
            }
            play::Clientbound::DeleteChat { signature } => {
                self.hud_text.delete_chat(self.hud.ticks(), &signature)?;
                self.hud_dirty = true;
            }
            play::Clientbound::SetActionBarText { text } => {
                self.hud_text.set_overlay(text, false);
                self.hud_dirty = true;
            }
            play::Clientbound::SetTitleText { text } => {
                self.hud_text.set_title(text);
                self.hud_dirty = true;
            }
            play::Clientbound::SetSubtitleText { text } => {
                self.hud_text.set_subtitle(text);
                self.hud_dirty = true;
            }
            play::Clientbound::SetTitlesAnimation {
                fade_in,
                stay,
                fade_out,
            } => {
                self.hud_text.set_title_times([fade_in, stay, fade_out]);
                self.hud_dirty = true;
            }
            play::Clientbound::ClearTitles { reset_times } => {
                self.hud_text.clear_titles(reset_times);
                self.hud_dirty = true;
            }
            play::Clientbound::BossEvent { id, event } => {
                self.hud_text.boss_event(id, event, Instant::now());
                self.hud_dirty = true;
            }
            play::Clientbound::TabList { header, footer } => {
                self.hud_text.set_tab_list(header, footer);
            }
            play::Clientbound::LevelEvent {
                event,
                pos,
                data,
                global,
            } => {
                if !global && let Some(w) = &self.world {
                    let blocks = self.physics.as_ref().map(|p| &*p.blocks);
                    self.sounds.level_event(event, pos, data, blocks, |p| {
                        w.level.block(p[0], p[1], p[2])
                    });
                }
                if !global {
                    self.event_level_event(event, pos, data);
                }
                // A jukebox starts or stops a song.
                if !global && self.world.is_some() {
                    self.record_event(event, pos, data);
                    if event == 1010 {
                        self.hud_dirty = true;
                    }
                }
            }
            play::Clientbound::Sound {
                event,
                source,
                position,
                volume,
                pitch,
                seed,
            } => {
                self.hits_attack_sound(&event, source, position);
                self.sounds
                    .sound(&event, source, position, volume, pitch, seed)
            }
            play::Clientbound::SoundEntity {
                event,
                source,
                entity_id,
                volume,
                pitch,
                seed,
            } => {
                if let Some(w) = &self.world {
                    self.sounds.sound_entity(
                        &event,
                        source,
                        entity_id,
                        volume,
                        pitch,
                        seed,
                        &w.player,
                        &w.entities,
                    );
                }
            }
            play::Clientbound::StopSound { source, name } => {
                self.sounds.stop(source, name.as_deref());
            }
            play::Clientbound::TakeItemEntity {
                item_id,
                player_id,
                amount,
            } => {
                if let Some(e) = self.world.as_ref().and_then(|w| w.entities.get(item_id)) {
                    let orb = e.entity_type
                        == ruthenium_data::v26_3::registries::EntityType::ExperienceOrb as i32;
                    let at = e.position;
                    self.sounds.pickup(at, orb);
                }
                self.event_take_item(item_id, player_id, amount);
            }
            // The connection groups bundles; it never hands a delimiter on.
            play::Clientbound::BundleDelimiter => {}
            play::Clientbound::Other(kind) => {
                self.play_packets += 1;
                if self.play_packets <= 3 {
                    eprintln!("[session] play: {kind} (not handled yet)");
                }
            }
        }
        Ok(())
    }
}

/// The entities of `list` that ride `id`, at any depth, but no players
/// ([`Frame::riders`]).
fn riders_of(id: i32, list: &[EntityRecord], out: &mut Vec<i32>) {
    out.clear();
    let mut from = 0;
    let mut of = id;
    loop {
        out.extend(
            list.iter()
                .filter(|e| e.vehicle == Some(of) && e.avatar.is_none())
                .map(|e| e.id),
        );
        // (No one rides itself, however far down.)
        let Some(&next) = out.get(from).filter(|_| out.len() <= list.len()) else {
            return;
        };
        of = next;
        from += 1;
    }
}

/// What the crosshair is on `partial` of the way into the tick
/// (`raycastHitResult(partialTicks)`): the eyes and the view where they are drawn.
fn frame_hit(
    env: &Env<'_>,
    entities: &Entities,
    players: &PlayerInfos,
    player: &LocalPlayer,
    partial: f32,
) -> pick::HitResult {
    let eye_height = (player.eye_position()[1] - player.position[1]) as f32;
    let (old_y_rot, old_x_rot) = player.old_rot;
    let camera = pick::Camera {
        id: player.entity_id,
        eye: pick::eye_position(partial, player.old_position, player.position, eye_height),
        view: pick::view_vector(
            pick::lerp_x_rot(partial, old_x_rot, player.x_rot),
            pick::lerp_y_rot(partial, old_y_rot, player.y_rot),
        ),
        bounding_box: player.bounding_box(),
    };
    let attacker = player
        .active_item()
        .c
        .attack_range
        .map(|range| pick::Attacker {
            range,
            creative: player.creative,
            eye: player.eye_position(),
            head_look: pick::view_vector(player.x_rot, player.head_y_rot),
            movement: player.delta,
        });
    pick::raycast(
        env,
        entities,
        players,
        &camera,
        attacker.as_ref(),
        player.hand(Hand::Main).c.name,
        player.attributes.block_interaction_range.value(),
        player.attributes.entity_interaction_range.value(),
    )
}

/// `LocalPlayer.raycastHitResult`: what the crosshair is on, from the eyes as the
/// tick begins.
pub fn pick_target(
    env: &Env<'_>,
    entities: &Entities,
    players: &PlayerInfos,
    player: &LocalPlayer,
) -> pick::HitResult {
    let camera = pick::Camera {
        id: player.entity_id,
        eye: player.pick_eye_position(),
        view: pick::view_vector(player.x_rot, player.y_rot),
        bounding_box: player.bounding_box(),
    };
    let attacker = player
        .active_item()
        .c
        .attack_range
        .map(|range| pick::Attacker {
            range,
            creative: player.creative,
            eye: player.eye_position(),
            head_look: pick::view_vector(player.x_rot, player.head_y_rot),
            movement: player.delta,
        });
    pick::raycast(
        env,
        entities,
        players,
        &camera,
        attacker.as_ref(),
        player.hand(Hand::Main).c.name,
        player.attributes.block_interaction_range.value(),
        player.attributes.entity_interaction_range.value(),
    )
}

/// `new SpectatorMenu`: the players the list shows and the scoreboard's teams as
/// they are now.
fn spectator_open(
    players: &PlayerInfos,
    teams: &Teams,
    random: &mut ruthenium_javamath::random::JavaRandom,
) -> crate::spectator_menu::SpectatorMenu {
    use crate::spectator_menu as menu;
    let listed = menu::spectator_listed(players);
    menu::SpectatorMenu::new(&listed, menu::spectator_teams(teams, players, random))
}

/// Milliseconds since 1970 began, by the system's clock (`Instant.now` in the chat's
/// checks; Chat Delay's clock too).
fn unix_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |t| t.as_millis() as i64)
}

fn log_configured(c: &Configured, brand: Option<&str>) {
    let entries: usize = c.registries.iter().map(|(_, e)| e.len()).sum();
    let with_data: usize = c
        .registries
        .iter()
        .flat_map(|(_, e)| e)
        .filter(|e| e.data.is_some())
        .count();
    eprintln!(
        "[session] configured by {}: {} registries ({entries} entries, {with_data} with data from the server), tags for {} registries, features {:?}",
        brand.unwrap_or("an unnamed server"),
        c.registries.len(),
        c.tags.len(),
        c.features
    );
}

fn log_closed(c: &Closed) {
    eprintln!("[session] closed: {}", reason_text(&c.reason));
}

/// A reason as plain text for the log. Without a language here, a translated reason
/// shows its fallback or key (`disconnect.transfer`); JSON that doesn't parse shows as
/// it is, as the disconnected screen shows it.
fn reason_text(r: &Reason) -> String {
    use ruthenium_protocol::text::StyledText;
    match r {
        Reason::Json(j) => match serde_json::from_str::<serde_json::Value>(j) {
            Ok(v) => StyledText::from_json_in(&v, &()).plain(),
            Err(_) => j.clone(),
        },
        Reason::Text(t) => StyledText::from_nbt_in(t, &()).plain(),
        Reason::Local(l) => l.to_string(),
    }
}

/// The skin the player's own arm wears (`was`, if it is that already): its profile with
/// `textures`, its entry's in the player list; without them, the game's default skin
/// for its id, as for a player who has none (Nick Hider's Default Skin gives none).
fn own_skin(
    was: &Arc<SkinSource>,
    uuid: u128,
    name: &str,
    textures: Option<&ruthenium_protocol::packets::Property>,
) -> Arc<SkinSource> {
    let same = matches!(&**was, SkinSource::Profile(p)
        if p.id == Some(uuid) && p.properties.first() == textures);
    if same {
        return was.clone();
    }
    Arc::new(SkinSource::Profile(ResolvableProfile {
        id: Some(uuid),
        name: Some(name.to_owned()),
        properties: textures.cloned().into_iter().collect(),
        ..ResolvableProfile::default()
    }))
}

#[cfg(test)]
mod tests {
    mod bundle_use;
    mod clicks;
    mod debug_keys;
    mod entity_use;
    mod music;
    mod options;
    mod outline;
    mod portals;
    mod readouts;
    mod stations;
    mod ticking;

    use super::*;
    use crate::scene::{SectionKey, WHOLE_COLUMN, dirty};
    use crate::world::testing::{chunk_data, light};
    use ruthenium_net::connection::{Remote, Sent};
    use ruthenium_protocol::nbt::{Compound, Tag};
    use ruthenium_protocol::packets::play::{ChunkBlockEntity, ClockState, LightData};

    fn dimension_type(min_y: i32, height: i32, skylight: bool, nether: bool) -> Tag {
        let mut attributes = Compound::new();
        attributes.put(
            "minecraft:visual/sky_color",
            Tag::String(if nether { "#330808" } else { "#78a7ff" }.into()),
        );
        let mut d = Compound::new();
        d.put("min_y", Tag::Int(min_y));
        d.put("height", Tag::Int(height));
        d.put("has_skylight", Tag::Byte(skylight.into()));
        d.put("has_ceiling", Tag::Byte(nether.into()));
        d.put("ambient_light", Tag::Float(if nether { 0.1 } else { 0.0 }));
        if nether {
            d.put("cardinal_light", Tag::String("nether".into()));
        } else {
            d.put("default_clock", Tag::String("minecraft:overworld".into()));
        }
        d.put("attributes", Tag::Compound(attributes));
        Tag::Compound(d)
    }

    fn entry(id: &str, data: Option<Tag>) -> RegistryEntry {
        RegistryEntry {
            id: id.into(),
            data,
        }
    }

    fn spawn(dimension_type: i32, dimension: &str) -> play::SpawnInfo {
        play::SpawnInfo {
            dimension_type,
            dimension: dimension.into(),
            seed: 0,
            game_type: play::CREATIVE,
            previous_game_type: None,
            is_debug: false,
            is_flat: true,
            last_death: None,
            portal_cooldown: 0,
            sea_level: 0,
        }
    }

    fn login() -> play::Clientbound {
        play::Clientbound::Login(Box::new(play::Login {
            player_id: 7,
            hardcore: false,
            levels: vec!["minecraft:overworld".into()],
            max_players: 20,
            chunk_radius: 2,
            simulation_distance: 2,
            reduced_debug_info: false,
            show_death_screen: true,
            limited_crafting: false,
            spawn: spawn(0, "minecraft:overworld"),
            online_mode: false,
            enforces_secure_chat: false,
        }))
    }

    /// A chunk of the 4-section test level: stone in its bottom section, sky light 15
    /// above it, a sign's data at (x 2, y 5, z 3) of the chunk.
    fn chunk(x: i32, z: i32) -> play::Clientbound {
        let mut sign = Compound::new();
        sign.put("text", Tag::String("hello".into()));
        play::Clientbound::LevelChunk {
            x,
            z,
            heightmaps: Vec::new(),
            sections: chunk_data(4, |i| if i == 0 { 1 } else { 0 }).into(),
            block_entities: vec![ChunkBlockEntity {
                xz: 0x23,
                y: 5,
                kind: 7,
                tag: Some(Tag::Compound(sign)),
            }],
            light: light(
                &[(1, None), (2, Some(15)), (3, Some(15)), (4, Some(15))],
                &[(2, Some(3))],
            ),
        }
    }

    /// A game thread's state driven by hand: packets in, frames one at a time on a
    /// clock the test sets.
    struct Rig {
        game: Game,
        remote: Remote,
        scene: Scene,
        events: Receiver<SessionEvent>,
        ms: i64,
    }

    fn rig(physics: Option<Physics>) -> Rig {
        let (connection, remote) = Connection::detached();
        let (publisher, scene) = Scene::new(DEFAULT_DIRTY_CAPACITY);
        let (tx, events) = channel();
        let mut game = Game::new(
            connection,
            Vec::new(),
            physics,
            tx,
            publisher,
            ClientInformation::default(),
        );
        game.manual_ms = Some(0);
        // Packets right behind the login are handled with it (`login_keeps_the_game_busy_for_a_server_tick`
        // tests the wait).
        game.login_busy_ms = 0;
        game.configured.registries = vec![
            (
                crate::environment::DIMENSION_TYPE.into(),
                vec![
                    entry(
                        "minecraft:overworld",
                        Some(dimension_type(-16, 64, true, false)),
                    ),
                    entry(
                        "minecraft:the_nether",
                        Some(dimension_type(0, 128, false, true)),
                    ),
                ],
            ),
            (
                crate::environment::WORLD_CLOCK.into(),
                vec![
                    entry("minecraft:overworld", None),
                    entry("minecraft:the_end", None),
                ],
            ),
            (
                crate::environment::BIOME.into(),
                vec![entry("minecraft:plains", None)],
            ),
        ];
        Rig {
            game,
            remote,
            scene,
            events,
            ms: 0,
        }
    }

    impl Rig {
        fn packet(&self, p: play::Clientbound) {
            self.remote.event(Event::Play(p));
        }

        /// One frame of the game thread, `ms` after the last, with `input`.
        fn frame_with(&mut self, ms: i64, input: FrameInput) -> Arc<Frame> {
            self.ms += ms;
            self.game.manual_ms = Some(self.ms);
            self.game.input_sequence += 1;
            assert!(self.game.frame(input));
            self.scene.frame().expect("a frame is published in a level")
        }

        fn frame(&mut self, ms: i64) -> Arc<Frame> {
            self.frame_with(ms, FrameInput::default())
        }

        fn dirty(&self) -> HashMap<SectionKey, u8> {
            let mut out = Vec::new();
            self.scene.drain_dirty(&mut out);
            out.into_iter().collect()
        }
    }

    /// `handleMapItemData`: the maps are the level's and go out with each frame; a respawn
    /// into another dimension takes them along (`addMapData`), the next login's level
    /// starts without them.
    #[test]
    fn maps_belong_to_the_level() {
        use ruthenium_protocol::map::{MapItemData, MapPatch};
        let map = |map_id, scale, colour| {
            play::Clientbound::MapItemData(Box::new(MapItemData {
                map_id,
                scale,
                locked: false,
                decorations: None,
                patch: Some(MapPatch {
                    start_x: 1,
                    start_y: 0,
                    width: 1,
                    height: 1,
                    colours: vec![colour],
                }),
            }))
        };
        let mut r = start(None);
        r.packet(map(5, 2, 34));
        r.packet(map(5, 0, 35));
        let f = r.frame(10);
        let shown = |f: &Frame, id| f.maps.get(id).map(|m| (m.scale, m.colours[1]));
        assert_eq!(shown(&f, 5), Some((2, 35)));
        r.packet(play::Clientbound::Respawn {
            spawn: Box::new(spawn(1, "minecraft:the_nether")),
            data_to_keep: 0,
        });
        r.packet(map(6, 1, 8));
        let f = r.frame(10);
        assert_eq!((shown(&f, 5), shown(&f, 6)), (Some((2, 35)), Some((1, 8))));
        r.packet(login());
        let f = r.frame(10);
        assert!(f.maps.maps.is_empty());
    }

    /// Where compasses point: the world's spawn as the server says it, the middle of the
    /// border if it is outside, and where the player died last.
    #[test]
    fn a_frame_says_where_the_spawn_and_the_last_death_are() {
        let place = |at: &Option<GlobalPos>| {
            let at = at.as_ref()?;
            Some((at.dimension.to_string(), at.at))
        };
        let overworld = |at| Some(("minecraft:overworld".to_owned(), at));
        let set = |at| play::Clientbound::SetDefaultSpawnPosition {
            dimension: "minecraft:overworld".into(),
            position: play::pack_block_pos(at),
        };
        let mut r = rig(None);
        r.packet(login());
        let f = r.frame(10);
        assert_eq!(place(&f.spawn_point), overworld([8, 64, 8]));
        assert_eq!(place(&f.last_death), None);
        // (And how far the server sends the level.)
        assert_eq!(f.server_view, 2);
        r.packet(play::Clientbound::SetChunkCacheRadius { radius: 5 });
        r.packet(set([100, 70, -30]));
        let f = r.frame(10);
        assert_eq!(f.server_view, 5);
        assert_eq!(place(&f.spawn_point), overworld([100, 70, -30]));
        // Dead, and back in the same level: its spawn stays.
        let mut again = spawn(0, "minecraft:overworld");
        again.last_death = Some((
            "minecraft:the_nether".into(),
            play::pack_block_pos([1, 2, 3]),
        ));
        r.packet(play::Clientbound::Respawn {
            spawn: Box::new(again),
            data_to_keep: 0,
        });
        let f = r.frame(10);
        assert_eq!(place(&f.spawn_point), overworld([100, 70, -30]));
        let died = Some(("minecraft:the_nether".to_owned(), [1, 2, 3]));
        assert_eq!(place(&f.last_death), died);
        r.packet(play::Clientbound::SetBorderCenter {
            center: [40.5, -7.5],
        });
        r.packet(play::Clientbound::SetBorderSize { size: 20.0 });
        r.packet(set([100, 70, -30]));
        assert_eq!(place(&r.frame(10).spawn_point), overworld([40, 0, -8]));
        // Another level's is its own until the server says.
        r.packet(play::Clientbound::Respawn {
            spawn: Box::new(spawn(1, "minecraft:the_nether")),
            data_to_keep: 0,
        });
        let f = r.frame(10);
        let nether = Some(("minecraft:the_nether".to_owned(), [8, 64, 8]));
        assert_eq!(
            (place(&f.spawn_point), place(&f.last_death)),
            (nether, None)
        );
    }

    /// Each configuration may show its own code of conduct (a server behind a proxy, or one
    /// that configures anew); a second in the same one is the server's mistake.
    #[test]
    fn every_configuration_may_have_a_code_of_conduct_but_not_two() {
        use ruthenium_protocol::packets::configuration as cfg;
        let mut r = rig(None);
        let conduct = || Event::Configuration(cfg::Clientbound::CodeOfConduct("Be kind".into()));
        let asked = |r: &Rig| {
            let shown = |e: &SessionEvent| matches!(e, SessionEvent::CodeOfConduct(_));
            r.events.try_iter().filter(shown).count()
        };
        r.remote.event(conduct());
        r.game.manual_ms = Some(10);
        assert!(r.game.frame(FrameInput::default()));
        assert_eq!(asked(&r), 1);
        // Unanswered or not, the next configuration's is shown.
        r.game.phase = Phase::Play;
        r.packet(play::Clientbound::StartConfiguration);
        r.remote.event(conduct());
        r.game.manual_ms = Some(20);
        assert!(r.game.frame(FrameInput::default()));
        assert_eq!(asked(&r), 1);
        assert!(r.game.waiting_for_code_of_conduct);
        r.remote.event(conduct());
        r.game.manual_ms = Some(30);
        r.remote.sent();
        r.game.frame(FrameInput::default());
        assert_eq!((asked(&r), r.remote.sent()), (0, vec![Sent::Close]));
    }

    /// The configuration's end tells the connection thread how to read the play phase's
    /// chunks, before the switch to play: at the width the biome registry's palette has.
    #[test]
    fn chunks_are_read_at_the_configured_biome_width() {
        use ruthenium_protocol::packets::configuration as cfg;
        let mut r = rig(None);
        let biomes = (0..65)
            .map(|i| entry(&format!("minecraft:biome_{i}"), None))
            .collect();
        r.remote
            .event(Event::Configuration(cfg::Clientbound::RegistryData {
                registry: "minecraft:worldgen/biome".into(),
                entries: biomes,
            }));
        r.remote
            .event(Event::Configuration(cfg::Clientbound::Finish));
        r.game.manual_ms = Some(10);
        assert!(r.game.frame(FrameInput::default()));
        let sent = r.remote.sent();
        let at = sent
            .iter()
            .position(|s| {
                matches!(
                    s,
                    Sent::Switch {
                        to: Protocol::Play,
                        ..
                    }
                )
            })
            .expect("the switch to play");
        assert_eq!(sent[at - 1], Sent::ReadSections { biome_bits: 7 });
        // The channels are registered as the phase ends, not as it begins: only then is
        // a proxy sure to have the server it passes them on to.
        assert_eq!(
            sent[at - 2],
            Sent::Packet(cfg::register(&[crate::policy::CHANNEL]))
        );
        assert!(
            !sent[..at - 2]
                .iter()
                .any(|s| *s == Sent::Packet(cfg::register(&[crate::policy::CHANNEL])))
        );
    }

    /// The session's packets go past the packet-order checker, which panics in tests: an
    /// attack outside a tick is one vanilla never sends.
    #[test]
    #[should_panic(expected = "INV-T4")]
    fn the_sessions_packets_go_past_the_packet_checker() {
        let mut r = rig(None);
        r.packet(login());
        r.frame(10);
        r.game.connection.send(play::attack(1));
    }

    /// `handleRotatePlayer`: the server's rotation (`/rotate`), outright or relative,
    /// is taken without interpolation and answered at once with the player's rotation
    /// and no ground or collision flags.
    #[test]
    fn the_servers_rotation_is_taken_and_answered_at_once() {
        let mut r = rig(None);
        r.packet(login());
        r.frame(10);
        r.remote.sent();
        r.packet(play::Clientbound::PlayerRotation {
            y_rot: 45.0,
            relative_y: false,
            x_rot: 120.0,
            relative_x: false,
        });
        let f = r.frame(0);
        assert_eq!(
            r.remote.sent(),
            [Sent::Packet(play::move_player_rot(
                45.0, 90.0, false, false
            ))]
        );
        assert_eq!((f.player.y_rot, f.player.x_rot), (45.0, 90.0));
        assert_eq!(f.player.old_rot, (45.0, 90.0));
        r.packet(play::Clientbound::PlayerRotation {
            y_rot: 10.0,
            relative_y: true,
            x_rot: -100.0,
            relative_x: true,
        });
        r.frame(0);
        assert_eq!(
            r.remote.sent(),
            [Sent::Packet(play::move_player_rot(
                55.0, -10.0, false, false
            ))]
        );
    }

    #[test]
    fn world_updates_reach_the_scene_in_the_frame_that_handled_them() {
        let mut r = rig(None);
        // No level: nothing is published.
        r.game.manual_ms = Some(0);
        assert!(r.game.frame(FrameInput::default()));
        assert!(r.scene.frame().is_none());

        r.packet(login());
        let f = r.frame(10);
        assert_eq!((f.sequence, f.input_sequence), (1, 1));
        let first = f.epoch;
        assert_eq!(&*f.dimension, "minecraft:overworld");
        assert_eq!(f.environment.dimension_type, "minecraft:overworld");
        assert_eq!(
            f.environment.attributes["minecraft:visual/sky_color"],
            "#78a7ff"
        );
        assert_eq!(f.environment.default_clock, Some(0));
        assert_eq!(f.player.entity_id, 7);
        assert!(
            r.scene
                .with_terrain(|t| t.is_empty() && t.dims().sections == 4)
        );
        r.dirty();

        // Chunks arrive: blocks, light, block entity data, all in the same frame. The
        // second's sections were read on the connection thread (at the rig's biome
        // width: no biome registry, 0 bits), the first's are read here.
        r.packet(chunk(0, 0));
        let mut read = chunk(1, 0);
        read.read_sections(0);
        assert!(matches!(
            &read,
            play::Clientbound::LevelChunk {
                sections: crate::world::Sections::Read { .. },
                ..
            }
        ));
        r.packet(read);
        let f = r.frame(10);
        assert_eq!(f.terrain_stamp, r.scene.with_terrain(|t| t.stamp()));
        let n = r.scene.pin([0, 0, 0]).unwrap();
        assert_eq!((n.block(3, -1, 3), n.block(3, 0, 3)), (1, 0));
        assert_eq!((n.block(19, -1, 3), n.block(19, 0, 3)), (1, 0));
        assert_eq!((n.sky_light(3, 0, 3), n.sky_light(3, -1, 3)), (15, 0));
        assert_eq!((n.block_light(3, 0, 3), n.block_light(19, 0, 3)), (3, 3));
        let records = n.column(0, 0).unwrap().block_entities();
        assert_eq!(
            (records.len(), records[0].pos, records[0].kind),
            (1, [2, 5, 3], 7)
        );
        let keys = r.dirty();
        assert_eq!(
            keys[&[0, WHOLE_COLUMN, 0]],
            dirty::LOADED | dirty::NEIGHBOUR
        );
        assert_eq!(keys[&[-1, WHOLE_COLUMN, 0]], dirty::NEIGHBOUR);

        // The server's light after a change, a block update, and a section's updates.
        r.packet(play::Clientbound::LightUpdate {
            x: 0,
            z: 0,
            light: light(&[(2, Some(9))], &[]),
        });
        r.packet(play::Clientbound::BlockUpdate {
            pos: [8, 8, 8],
            state: 1,
        });
        r.packet(play::Clientbound::SectionBlocksUpdate {
            section: [1, 1, 0],
            changes: vec![(8 << 8 | 8 << 4 | 2, 1), (9 << 8 | 8 << 4 | 2, 1)],
        });
        r.frame(10);
        let after = r.scene.pin([0, 0, 0]).unwrap();
        assert_eq!((after.sky_light(3, 0, 3), after.block(8, 8, 8)), (9, 1));
        // The pin from the frame before still has what it had.
        assert_eq!((n.sky_light(3, 0, 3), n.block(8, 8, 8)), (15, 0));
        assert!(!r.scene.is_current(n.stamp()));
        // x 8, y 2 (18 in the level), z 8 of section (1, 1, 0).
        assert_eq!(r.scene.pin([1, 1, 0]).unwrap().block(8, 2, 8), 1);
        assert_eq!(r.scene.pin([1, 1, 0]).unwrap().block(9, 2, 8), 1);
        let keys = r.dirty();
        // The server's changes are not the player's own.
        assert_eq!(keys[&[0, 0, 0]], dirty::BLOCKS | dirty::LIGHT);
        // A section's first blocks: it and the sections around it hold light now.
        assert_eq!(
            keys[&[1, 1, 0]],
            dirty::BLOCKS | dirty::LIGHT | dirty::NEIGHBOUR
        );
        assert_eq!(keys[&[0, 1, 0]], dirty::LIGHT | dirty::NEIGHBOUR);

        // A block entity's new data.
        let mut sign = Compound::new();
        sign.put("text", Tag::String("bye".into()));
        r.packet(play::Clientbound::BlockEntityData {
            pos: [2, 5, 3],
            kind: 7,
            tag: Some(Tag::Compound(sign.clone())),
        });
        r.frame(10);
        let c = r.scene.with_terrain(|t| t.column(0, 0).cloned()).unwrap();
        assert_eq!(
            c.block_entities()[0].tag.as_deref(),
            Some(&Tag::Compound(sign))
        );
        assert_eq!(r.dirty()[&[0, 0, 0]], dirty::BLOCK_ENTITIES);

        // The time, with the day's clock; the ticks then count both on.
        r.packet(play::Clientbound::SetTime {
            game_time: 5000,
            clocks: vec![(
                0,
                ClockState {
                    total_ticks: 6000,
                    partial_tick: 0.0,
                    rate: 1.0,
                },
            )],
        });
        // No time passes in this frame: no tick runs in it.
        let f = r.frame(0);
        assert_eq!((f.game_time, f.clocks[0].total_ticks), (5000, 6000));
        let ticks = f.ticks;
        // 150 ms later three ticks have run.
        let f = r.frame(150);
        assert_eq!(f.ticks, ticks + 3);
        assert_eq!((f.game_time, f.clocks[0].total_ticks), (5003, 6003));
        // Time stopped (the clock's rate 0): the game time goes on, the clock stays.
        r.packet(play::Clientbound::SetTime {
            game_time: 5003,
            clocks: vec![(
                0,
                ClockState {
                    total_ticks: 6003,
                    partial_tick: 0.0,
                    rate: 0.0,
                },
            )],
        });
        let f = r.frame(100);
        assert_eq!((f.game_time, f.clocks[0].total_ticks), (5005, 6003));

        // A teleport is a placement: nothing interpolates across it.
        let placements = f.player.placements;
        r.packet(play::Clientbound::PlayerPosition(play::PlayerPosition {
            id: 1,
            position: [8.5, 0.0, 8.5],
            delta: [0.0; 3],
            y_rot: 90.0,
            x_rot: 10.0,
            relatives: 0,
        }));
        let f = r.frame(10);
        assert_eq!(f.player.placements, placements + 1);
        assert_eq!((f.player.position, f.player.y_rot), ([8.5, 0.0, 8.5], 90.0));

        // A chunk leaves: it is gone from the terrain in that frame.
        r.packet(play::Clientbound::ForgetLevelChunk { x: 1, z: 0 });
        r.frame(10);
        assert!(
            r.scene
                .with_terrain(|t| t.column(1, 0).is_none() && t.len() == 1)
        );
        assert!(r.scene.pin([1, 0, 0]).is_none());
        let keys = r.dirty();
        assert_eq!(keys[&[1, WHOLE_COLUMN, 0]], dirty::UNLOADED);
        assert_eq!(keys[&[0, WHOLE_COLUMN, 0]], dirty::NEIGHBOUR);
        // Light for the chunk that left goes nowhere.
        r.packet(play::Clientbound::LightUpdate {
            x: 1,
            z: 0,
            light: LightData::default(),
        });
        r.frame(10);
        assert!(r.dirty().is_empty());

        // The server forgets every chunk of a player it takes out of the level, 20
        // ticks after the death: they stay drawn while the player is dead, as
        // vanilla's built sections do, and go once it lives again.
        r.packet(chunk(1, 0));
        let dead = |health| play::Clientbound::SetHealth {
            health,
            food: 20,
            saturation: 5.0,
        };
        r.packet(dead(0.0));
        r.packet(play::Clientbound::ForgetLevelChunk { x: 1, z: 0 });
        r.frame(10);
        assert!(r.scene.with_terrain(|t| t.column(1, 0).is_some()));
        r.packet(dead(20.0));
        r.frame(60);
        assert!(r.scene.with_terrain(|t| t.column(1, 0).is_none()));
        // Sent again while dead, a forgotten chunk is simply the new one.
        r.packet(dead(0.0));
        r.packet(play::Clientbound::ForgetLevelChunk { x: 0, z: 0 });
        r.packet(chunk(0, 0));
        r.packet(dead(20.0));
        r.frame(60);
        assert!(r.scene.with_terrain(|t| t.column(0, 0).is_some()));
        r.dirty();

        // Another dimension: a new epoch, its own environment, nothing of the old
        // level left; the clocks stay, as vanilla's listener keeps them.
        let old = r.scene.pin([0, 0, 0]).unwrap();
        r.packet(play::Clientbound::Respawn {
            spawn: Box::new(spawn(1, "minecraft:the_nether")),
            data_to_keep: 0,
        });
        let f = r.frame(10);
        let second = f.epoch;
        assert!(second > first);
        assert_eq!(&*f.dimension, "minecraft:the_nether");
        assert!(!f.environment.has_skylight);
        assert_eq!(
            f.environment.cardinal_light,
            crate::environment::CardinalLight::Nether
        );
        assert_eq!(f.clocks[0].total_ticks, 6003);
        assert_eq!(f.ticks, 0);
        assert!(
            r.scene
                .with_terrain(|t| t.is_empty() && t.dims().sections == 8)
        );
        assert!(!r.scene.is_current(old.stamp()));
        let mut out = Vec::new();
        let drained = r.scene.drain_dirty(&mut out);
        assert_eq!(drained.epoch, second);
        assert!(drained.rescan.is_some() && out.is_empty());
        // A respawn in the same dimension keeps the level and its epoch.
        r.packet(play::Clientbound::Respawn {
            spawn: Box::new(spawn(1, "minecraft:the_nether")),
            data_to_keep: 0,
        });
        assert_eq!(r.frame(10).epoch, second);

        // Back to configuration: the level is gone.
        r.packet(play::Clientbound::StartConfiguration);
        r.game.manual_ms = Some(r.ms + 10);
        assert!(r.game.frame(FrameInput::default()));
        assert!(r.scene.frame().is_none());
        assert!(r.scene.with_terrain(|t| t.is_empty() && t.epoch() > second));
    }

    /// Frame `i` of a scripted run: turns every frame, with scrolls, hotbar keys, use
    /// and attack clicks and releases, and movement keys spread through it.
    fn scripted(i: u32) -> FrameInput {
        let mut input = FrameInput {
            keys: Keys {
                forward: i % 40 < 25,
                jump: i % 17 == 3,
                left: i.is_multiple_of(9),
                ..Keys::default()
            },
            use_down: (20..26).contains(&(i % 50)),
            attack_down: (30..45).contains(&(i % 50)),
            ..FrameInput::default()
        };
        input.use_clicks = u32::from(i % 50 == 20);
        input.attack_clicks = u32::from(i % 50 == 30) + u32::from(i % 50 == 31);
        input.swap_clicks = u32::from(i % 37 == 5);
        if i % 13 == 4 {
            input.hotbar_clicks[(i % 9) as usize] = 1;
        }
        if i % 11 == 6 {
            input.scrolls = vec![1, -1, -1];
        }
        input.turns = (0..i % 3)
            .map(|k| {
                (
                    f64::from(i % 7) - 3.0 + f64::from(k),
                    2.0 - f64::from(i % 5),
                )
            })
            .collect();
        input
    }

    /// Where the game thread's clock stands when it runs frame `n` (from 1): uneven,
    /// with a stall long enough for ten ticks to run at once.
    fn clock_at(n: u64) -> i64 {
        let stall = if n >= 60 { 700 } else { 0 };
        (n * 16 + (n % 5) * 3) as i64 + stall
    }

    const SCRIPT_FRAMES: u32 = 150;
    /// The frame after which the death screen's Respawn button is pressed.
    const RESPAWN_AFTER: u32 = 90;

    fn start(physics: Option<Physics>) -> Rig {
        let mut r = rig(physics);
        r.packet(login());
        for x in -1..=1 {
            for z in -1..=1 {
                r.packet(chunk(x, z));
            }
        }
        r.packet(play::Clientbound::PlayerPosition(play::PlayerPosition {
            id: 1,
            position: [8.5, 0.0, 8.5],
            delta: [0.0; 3],
            y_rot: 0.0,
            x_rot: 0.0,
            relatives: 0,
        }));
        // The server says the chunks are on their way: the player is let in at the
        // first tick that finds its chunk there.
        r.packet(play::Clientbound::GameEvent {
            event: GAME_EVENT_LEVEL_CHUNKS_LOAD_START,
            param: 0.0,
        });
        r.game.manual_ms = Some(0);
        assert!(r.game.frame(FrameInput::default()));
        r.remote.sent();
        r
    }

    /// A frame takes what has arrived, tens of thousands of packets too. Past its budget
    /// it goes on to its ticks, and the next takes the rest in order: bundles stay whole,
    /// and the end comes last.
    #[test]
    fn a_flood_of_packets_leaves_every_frame_its_end() {
        let ping = |id| play::Clientbound::Common(Common::Ping { id });
        let pongs = |ids: std::ops::Range<i32>| -> Vec<Sent> {
            ids.map(|id| Sent::Packet(play::pong(id))).collect()
        };
        let tick_end = || Sent::Packet(play::client_tick_end());
        let mut r = start(None);
        for id in 0..20_000 {
            r.packet(ping(id));
        }
        r.frame(10);
        assert!(r.remote.sent() == pongs(0..20_000));

        let most = Budget::FRAME;
        r.remote.event_of(Event::Play(ping(0)), most / 2);
        let bundle = (1..4).map(ping).collect();
        r.remote.event_of(Event::Bundle(bundle), most);
        r.remote.event_of(Event::Play(ping(4)), most);
        r.packet(ping(5));
        r.remote.event(Event::Closed(Closed {
            during_login: false,
            reason: Reason::Local(Local::EndOfStream),
        }));
        // A tick each: what the budget left comes after its end.
        for ids in [0..4, 4..5] {
            r.frame(50);
            let sent = r.remote.sent();
            let n = ids.len();
            assert_eq!(sent[..n], pongs(ids));
            assert_eq!(sent.last(), Some(&tick_end()));
            let more = pongs(0..6);
            assert!(!sent[n..].iter().any(|s| more.contains(s)), "{sent:?}");
        }
        r.game.manual_ms = Some(r.ms + 50);
        assert!(!r.game.frame(FrameInput::default()));
        assert_eq!(r.remote.sent(), pongs(5..6));
        let closed = |e: &SessionEvent| matches!(e, SessionEvent::Closed(_));
        assert_eq!(r.events.try_iter().filter(closed).count(), 1);
    }

    /// A player who logs in dead gets no chunks until it respawns (the server took it
    /// out of the level when it died): it is let in at once, to its death screen, and
    /// not kept waiting for the chunk it stands in (`WaitingForPlayerChunk.isReady`).
    #[test]
    fn a_player_who_logs_in_dead_is_let_in_without_its_chunk() {
        let join = |health: f32| {
            let mut r = rig(None);
            r.packet(login());
            r.packet(play::Clientbound::PlayerPosition(play::PlayerPosition {
                id: 1,
                position: [8.5, 0.0, 8.5],
                delta: [0.0; 3],
                y_rot: 0.0,
                x_rot: 0.0,
                relatives: 0,
            }));
            r.packet(play::Clientbound::SetHealth {
                health,
                food: 20,
                saturation: 5.0,
            });
            r.packet(play::Clientbound::GameEvent {
                event: GAME_EVENT_LEVEL_CHUNKS_LOAD_START,
                param: 0.0,
            });
            for _ in 0..4 {
                r.frame(50);
            }
            let events: Vec<SessionEvent> = r.events.try_iter().collect();
            let loaded = events.iter().any(|e| matches!(e, SessionEvent::Loaded));
            let died = events
                .iter()
                .any(|e| matches!(e, SessionEvent::Died { .. }));
            (loaded, died)
        };
        // Dead: in, and the death screen comes.
        assert_eq!(join(0.0), (true, true));
        // Alive, it waits for its chunk.
        assert_eq!(join(20.0), (false, false));
    }

    /// A level that is drawn lets the player in once a frame of the wait has shown the
    /// camera's section (`WaitingForPlayerChunk.isReady`, `playerSectionReady`): not for
    /// its chunk alone, and not for the answer to another wait; at once where the camera
    /// is outside the build height, where there is no section. Its frames say which wait
    /// is on. A level nothing draws lets the player in with its chunk.
    #[test]
    fn a_drawn_level_waits_to_see_the_cameras_section() {
        use std::sync::atomic::Ordering::Release;
        let join = |drawn: bool, y: f64| {
            let mut r = rig(None);
            r.game.drawn = drawn;
            r.packet(login());
            for x in -1..=1 {
                for z in -1..=1 {
                    r.packet(chunk(x, z));
                }
            }
            r.packet(play::Clientbound::PlayerPosition(play::PlayerPosition {
                id: 1,
                position: [8.5, y, 8.5],
                delta: [0.0; 3],
                y_rot: 0.0,
                x_rot: 0.0,
                relatives: 0,
            }));
            r
        };
        let chunks_start = || play::Clientbound::GameEvent {
            event: GAME_EVENT_LEVEL_CHUNKS_LOAD_START,
            param: 0.0,
        };
        let loaded = |r: &Rig| {
            let events: Vec<SessionEvent> = r.events.try_iter().collect();
            events.iter().any(|e| matches!(e, SessionEvent::Loaded))
        };
        let mut r = join(true, 0.0);
        // Before the server's word there is no wait to answer.
        assert_eq!(r.frame(50).awaiting_section, 0);
        r.packet(chunks_start());
        assert_eq!(r.frame(50).awaiting_section, 1);
        // The chunk is there, and nothing of it has been seen.
        r.frame(50);
        assert!(!loaded(&r));
        r.game.section_shown.store(7, Release);
        r.frame(50);
        assert!(!loaded(&r));
        r.game.section_shown.store(1, Release);
        let f = r.frame(50);
        assert!(loaded(&r));
        assert_eq!(f.awaiting_section, 0);
        // Another level is another wait, which the last answer does not end.
        r.packet(play::Clientbound::Respawn {
            spawn: Box::new(spawn(1, "minecraft:the_nether")),
            data_to_keep: 0,
        });
        r.packet(chunks_start());
        assert_eq!(r.frame(50).awaiting_section, 2);
        r.frame(50);
        assert!(!loaded(&r));
        r.game.section_shown.store(2, Release);
        r.frame(50);
        assert!(loaded(&r));
        // It is told whether the level is the one the player was in.
        let respawned = |r: &mut Rig, dimension: &str| {
            r.packet(play::Clientbound::Respawn {
                spawn: Box::new(spawn(1, dimension)),
                data_to_keep: 0,
            });
            r.frame(50);
            let events: Vec<SessionEvent> = r.events.try_iter().collect();
            events.into_iter().find_map(|e| match e {
                SessionEvent::Respawned { same_level } => Some(same_level),
                _ => None,
            })
        };
        assert_eq!(respawned(&mut r, "minecraft:the_nether"), Some(true));
        assert_eq!(respawned(&mut r, "minecraft:the_end"), Some(false));
        // Above the level (the rig's overworld ends at 48) there is nothing to see.
        let mut r = join(true, 100.0);
        r.packet(chunks_start());
        r.frame(50);
        r.frame(50);
        assert!(loaded(&r));
        // Not drawn: the chunk stands in, and no frame asks.
        let mut r = join(false, 0.0);
        r.packet(chunks_start());
        assert_eq!(r.frame(50).awaiting_section, 0);
        r.frame(50);
        assert!(loaded(&r));
    }

    /// The tick that wakes the player closes the bed screen and reads the keys physically
    /// held (`Gui.tick`, `InBedChatScreen.onPlayerWokeUp`, `setScreen(null)`, then
    /// `grabMouse`'s `KeyMapping.setAll`, all before that tick's player:
    /// `Minecraft.java:1782-1800`), as the main thread says they would be; they stay held
    /// until the main thread has heard and holds them itself. Text typed in it goes on in
    /// a chat screen: nothing is held.
    #[test]
    fn waking_holds_the_keys_the_bed_screen_closes_to() {
        let mut r = start(None);
        let w = Keys {
            forward: true,
            ..Keys::default()
        };
        let sleep = |r: &mut Rig, asleep: bool| {
            r.game.world.as_mut().unwrap().player.data.sleeping_pos = asleep.then_some([8, 0, 8]);
        };
        let woken = |r: &Rig| {
            r.events
                .try_iter()
                .filter(|e| matches!(e, SessionEvent::InBed | SessionEvent::WokeUp))
                .map(|e| matches!(e, SessionEvent::WokeUp))
                .collect::<Vec<_>>()
        };
        // The main thread's bed screen, W held or not, physically.
        let under = |keys: Option<Keys>| FrameInput {
            screen_open: true,
            bed_screen_keys: keys,
            ..FrameInput::default()
        };
        r.frame(100);
        r.events.try_iter().count();
        for (typed, held) in [(false, w), (true, Keys::default())] {
            // W held as the player lies down: the bed screen lets go of it.
            sleep(&mut r, true);
            r.frame_with(
                50,
                FrameInput {
                    keys: w,
                    ..FrameInput::default()
                },
            );
            assert_eq!(woken(&r), [false]);
            assert_eq!(r.game.keys, Keys::default());
            r.frame_with(50, under(Some(held)));
            assert_eq!(r.game.keys, Keys::default());
            // Woken: that tick holds what the screen closes to, and so do the frames
            // before the main thread hears.
            sleep(&mut r, false);
            r.frame_with(50, under(Some(held)));
            assert_eq!(woken(&r), [true]);
            assert_eq!(r.game.keys, held, "typed {typed}");
            r.frame_with(50, under(Some(held)));
            assert_eq!(r.game.keys, held, "typed {typed}");
            // Heard: the main thread's keys (a chat screen holds none).
            let after = if typed {
                under(None)
            } else {
                FrameInput {
                    keys: w,
                    ..FrameInput::default()
                }
            };
            r.frame_with(50, after);
            assert_eq!(r.game.keys, held, "typed {typed}");
            r.frame_with(50, FrameInput::default());
        }
    }

    /// What a run left behind: every packet sent, and the player.
    fn outcome(r: &mut Rig) -> (Vec<Sent>, [f64; 3], (f32, f32), i32, u64) {
        let f = r.scene.frame().unwrap();
        (
            r.remote.sent(),
            f.player.position,
            (f.player.y_rot, f.player.x_rot),
            f.player.selected_slot,
            f.ticks,
        )
    }

    /// The prepared game's data, when the tests are told where it is.
    fn physics() -> Option<Physics> {
        let game = std::path::PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR")?);
        // Told where the game is, its exports have to be there: a silent skip would
        // pass for a run.
        let exports = game.join("versions/26.3/exports");
        let blocks = Blocks::load(&exports).expect("the prepared game's block exports");
        let entity_types = EntityTypes::load(&exports).expect("its entity types");
        let items = Items::load(&exports, &game.join("versions/26.3/generated/reports"))
            .expect("its items");
        Some(Physics {
            blocks: Arc::new(blocks),
            entity_types: Arc::new(entity_types),
            dimension_types: HashMap::new(),
            items: Arc::new(items),
            block_transformers: Arc::default(),
            enchantments: Arc::default(),
            biomes: HashMap::new(),
            registries: Arc::default(),
        })
    }

    /// Enough for the player to tick without the prepared game: air is all there is.
    fn empty_physics() -> Physics {
        Physics {
            blocks: Arc::new(Blocks::new(&ruthenium_prepare::exporters::BlockPhysics {
                shapes: vec![ruthenium_prepare::exporters::ShapeData {
                    coords: [vec![0.0, 1.0], vec![0.0, 1.0], vec![0.0, 1.0]],
                    full: vec![false],
                }],
                states: vec![ruthenium_prepare::exporters::StatePhysics {
                    shape: 0,
                    flags: 0,
                    friction: 0.6,
                    speed_factor: 1.0,
                    jump_factor: 1.0,
                    bounce: 0.0,
                    fluid: 0,
                    sturdy: 0,
                    offset: None,
                    outline: 0,
                    interaction_shape: 0,
                    interaction: 0,
                    destroy_time: 0.0,
                    light_dampening: 0,
                    light_emission: 0,
                    light_shape: false,
                    occlusion: [0; 6],
                }],
            })),
            entity_types: Arc::new(EntityTypes::new(&[])),
            dimension_types: HashMap::new(),
            items: Arc::new(Items::default()),
            block_transformers: Arc::default(),
            enchantments: Arc::default(),
            biomes: HashMap::new(),
            registries: Arc::default(),
        }
    }

    /// The same scripted frames reach the game thread directly, one by one, and
    /// through a handoff of three frames with the main thread held back by it: the
    /// game thread must see the same input at the same frame boundaries either way.
    fn backlog_changes_nothing(physics: Option<Physics>) {
        // Directly: no queue at all.
        let mut direct = start(physics.clone());
        for i in 0..SCRIPT_FRAMES {
            direct.game.manual_ms = Some(clock_at(u64::from(i) + 1));
            direct.game.input_sequence += 1;
            assert!(direct.game.frame(scripted(i)));
            if i == RESPAWN_AFTER {
                direct.game.control(Command::Respawn);
            }
        }
        let expected = outcome(&mut direct);
        assert_eq!(expected.4, direct.scene.frame().unwrap().ticks);
        // Ticks ran, some of them ten at once after the stall.
        assert!(expected.4 > 50, "the script ran {} ticks", expected.4);

        // Through the handoff, the main thread faster than the game thread.
        let mut queued = start(physics);
        let handoff: Arc<Handoff<FrameInput, Command>> = Arc::new(Handoff::new(Limits {
            frames: 3,
            events: 8,
        }));
        let main = {
            let handoff = handoff.clone();
            std::thread::spawn(move || {
                for i in 0..SCRIPT_FRAMES {
                    let input = scripted(i);
                    let events = input.scrolls.len() + input.turns.len();
                    handoff.push_frame(input, events);
                    if i == RESPAWN_AFTER {
                        handoff.push_control(Command::Respawn);
                    }
                }
            })
        };
        let mut frames = 0_u64;
        let mut last_sequence = 0;
        while frames < u64::from(SCRIPT_FRAMES) {
            let take = handoff.take();
            if let Take::Item(t) = &take {
                assert!(t.sequence > last_sequence, "out of order");
                last_sequence = t.sequence;
                if matches!(t.item, Item::Frame(_)) {
                    frames += 1;
                    queued.game.manual_ms = Some(clock_at(frames));
                }
            }
            assert!(queued.game.step(take));
            if frames.is_multiple_of(20) {
                // The game thread falls behind: frames pile up to the limit.
                std::thread::sleep(Duration::from_millis(3));
            }
        }
        main.join().unwrap();
        let stats = handoff.stats();
        assert!(stats.stalls > 0 && stats.high_water == 3, "{stats:?}");
        // The published frame knows the last input it has: the frames and the one
        // control took a number each.
        let f = queued.scene.frame().unwrap();
        assert_eq!(f.input_sequence, u64::from(SCRIPT_FRAMES) + 1);
        let got = outcome(&mut queued);
        assert_eq!(got.0.len(), expected.0.len());
        for (i, (a, b)) in got.0.iter().zip(&expected.0).enumerate() {
            assert_eq!(a, b, "packet {i} differs");
        }
        assert_eq!(got, expected);
    }

    #[test]
    fn a_backlog_changes_no_input_boundary() {
        backlog_changes_nothing(None);
    }

    /// With the prepared game (`RUTHENIUM_GAME_DIR`), the same with a player that
    /// moves, breaks and uses blocks; skipped without it.
    #[test]
    fn a_backlog_changes_no_input_boundary_with_physics() {
        let Some(physics) = physics() else {
            eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
            return;
        };
        backlog_changes_nothing(Some(physics));
        // The player did move: the run is not trivially equal.
        let mut r = start(self::physics());
        for i in 0..SCRIPT_FRAMES {
            r.game.manual_ms = Some(clock_at(u64::from(i) + 1));
            assert!(r.game.frame(scripted(i)));
        }
        let (sent, position, ..) = outcome(&mut r);
        assert_ne!(position, [8.5, 0.0, 8.5]);
        assert!(sent.len() > 100, "{} packets", sent.len());
    }

    #[test]
    fn what_the_hud_shows_reaches_the_frame() {
        let mut r = rig(None);
        r.packet(login());
        let f = r.frame(10);
        assert_eq!((f.hud.experience_level, f.hud.damage_cooldown), (0, 0));
        assert_eq!(
            f.hud.survival,
            matches!(f.player.game_type, play::SURVIVAL | play::ADVENTURE)
        );
        let ticks = f.hud.ticks;

        r.packet(play::Clientbound::SetExperience {
            progress: 0.25,
            level: 7,
            total: 100,
        });
        r.packet(play::Clientbound::SetHealth {
            health: 20.0,
            food: 18,
            saturation: 1.5,
        });
        let f = r.frame(10);
        assert_eq!(
            (f.hud.experience_progress, f.hud.experience_level),
            (0.25, 7)
        );
        assert_eq!(f.hud.experience_needed(), 21);
        assert_eq!(
            (f.hud.health, f.hud.food, f.hud.saturation),
            (20.0, 18, 1.5)
        );
        // The first health a server sends is no change to blink at.
        assert_eq!(f.hud.damage_cooldown, 0);

        // Less health holds off the next hurt for 20 ticks, more for 10; the same, not
        // at all.
        let health = |health| play::Clientbound::SetHealth {
            health,
            food: 18,
            saturation: 1.5,
        };
        r.packet(health(14.0));
        let f = r.frame(1);
        assert_eq!((f.hud.health, f.hud.damage_cooldown), (14.0, 20));
        r.packet(health(16.0));
        let f = r.frame(1);
        assert_eq!((f.hud.health, f.hud.damage_cooldown), (16.0, 10));
        r.packet(health(16.0));
        assert_eq!(r.frame(1).hud.damage_cooldown, 10);

        // The HUD's own ticks go on with the game's.
        let f = r.frame(100);
        assert_eq!(f.hud.ticks, ticks + i32::try_from(f.ticks).unwrap());
        assert!(f.hud.ticks > ticks);

        // The player's own damage event holds off the next hurt too: with the health
        // already lowered by the entity data, `set_health` alone would not.
        assert_eq!(f.hud.damage_cooldown, 10);
        r.packet(play::Clientbound::DamageEvent {
            entity_id: f.player.entity_id,
            source_type: 0,
            cause: -1,
            direct: -1,
        });
        assert_eq!(r.frame(1).hud.damage_cooldown, 20);
    }

    /// The player's own hits as the damage events say them, and its kills and hurts,
    /// reach the HUD's record by the HUD's ticks.
    #[test]
    fn the_players_hits_are_the_servers_damage_events() {
        let mut r = start(None);
        let f = r.frame(10);
        let me = f.player.entity_id;
        let zombie = me + 100;
        let hit = |entity_id, cause, direct| play::Clientbound::DamageEvent {
            entity_id,
            source_type: 0,
            cause,
            direct,
        };
        r.packet(hit(zombie, me, me));
        let f = r.frame(1);
        let landed = f.hud.hits.last.expect("a hit");
        assert_eq!((landed.target, landed.killed), (zombie, false));
        assert!(landed.tick <= f.hud.ticks && landed.tick >= f.hud.ticks - 1);
        assert_eq!(f.hud.hits.last_melee, Some(landed));
        assert_eq!(f.hud.hits.combo(1, f.hud.ticks), 1);
        // Its death right after: a kill.
        r.packet(play::Clientbound::EntityEvent {
            entity_id: zombie,
            event: 3,
        });
        assert!(r.frame(1).hud.hits.last.unwrap().killed);
        // Another's hit is none of the player's.
        r.packet(hit(zombie + 1, zombie, zombie));
        r.packet(hit(zombie, me, me));
        let f = r.frame(1);
        assert_eq!(f.hud.hits.combo(1, f.hud.ticks), 2);
        // Less health than the server set before is a hurt; the first health is not.
        let health = |health| play::Clientbound::SetHealth {
            health,
            food: 20,
            saturation: 5.0,
        };
        r.packet(health(20.0));
        let f = r.frame(1);
        assert_eq!(f.hud.hits.last_hurt, None);
        assert_eq!(f.hud.hits.combo(1, f.hud.ticks), 2);
        r.packet(health(15.0));
        let f = r.frame(1);
        assert!(f.hud.hits.last_hurt.is_some());
        assert_eq!(f.hud.hits.combo(1, f.hud.ticks), 0);
    }

    /// The Hit Indicator's choice of sounds, as the mods hand it to the session each frame
    /// (`Session::hits_sound_set`, which `FrameInput::hit_sounds` carries): a hit of the
    /// player's dings, a kill sounds the orb, its arrows' hits only with Ranged Hits;
    /// nothing while it is off.
    #[test]
    fn the_hit_indicators_sounds_are_the_ones_the_mods_chose() {
        use crate::hits::HitSounds;
        const DING: &str = "minecraft:entity.arrow.hit_player";
        const ORB: &str = "minecraft:entity.experience_orb.pickup";
        let mut r = start(None);
        let f = r.frame(10);
        let me = f.player.entity_id;
        let (zombie, arrow) = (me + 100, me + 50);
        let hit = |entity_id, direct| play::Clientbound::DamageEvent {
            entity_id,
            source_type: 0,
            cause: me,
            direct,
        };
        let death = |entity_id| play::Clientbound::EntityEvent {
            entity_id,
            event: crate::sound::ENTITY_EVENT_DEATH,
        };
        let played = |r: &mut Rig, sounds: Option<HitSounds>| {
            r.frame_with(
                50,
                FrameInput {
                    hit_sounds: sounds,
                    ..FrameInput::default()
                },
            );
            std::mem::take(&mut r.game.sounds.local_played)
        };
        // Off at first: a hit and a kill are quiet.
        r.packet(hit(zombie, me));
        r.packet(death(zombie));
        assert!(played(&mut r, None).is_empty());
        // Hits and kills, melee only.
        let both = HitSounds {
            hits: true,
            kills: true,
            ranged: false,
        };
        played(&mut r, Some(both));
        r.packet(hit(zombie, me));
        r.packet(death(zombie));
        assert_eq!(played(&mut r, None), [DING, ORB]);
        // The choice holds over frames that don't carry it; an arrow's hit and kill
        // sound only with Ranged Hits.
        r.packet(hit(zombie + 1, arrow));
        r.packet(death(zombie + 1));
        assert!(played(&mut r, None).is_empty());
        let ranged = HitSounds {
            ranged: true,
            ..both
        };
        played(&mut r, Some(ranged));
        r.packet(hit(zombie + 2, arrow));
        r.packet(death(zombie + 2));
        assert_eq!(played(&mut r, None), [DING, ORB]);
        // Kills only, then turned off.
        let kills = HitSounds {
            hits: false,
            ..ranged
        };
        played(&mut r, Some(kills));
        r.packet(hit(zombie + 3, me));
        r.packet(death(zombie + 3));
        assert_eq!(played(&mut r, None), [ORB]);
        played(&mut r, Some(HitSounds::default()));
        r.packet(hit(zombie + 4, me));
        r.packet(death(zombie + 4));
        assert!(played(&mut r, None).is_empty());
    }

    /// A bug in the game thread ends the session as a lost connection does: the
    /// connection closes, the main thread is told why, and handing over frames never
    /// waits for the thread that is gone.
    #[test]
    fn a_game_thread_that_breaks_ends_the_session() {
        let (session, mut remote) = Session::advancement_test_session();
        session.handoff.push_control(Command::Break);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut told = Vec::new();
        while told.is_empty() && Instant::now() < deadline {
            told.extend(session.poll());
            std::thread::sleep(Duration::from_millis(1));
        }
        let closed = SessionEvent::Closed(Closed {
            during_login: true,
            reason: Reason::Local(Local::Internal),
        });
        assert_eq!(told, [closed]);
        assert!(remote.sent().contains(&Sent::Close));
        // More frames than the queue holds.
        let handoff = session.handoff.clone();
        let (done, handed) = channel();
        std::thread::spawn(move || {
            for _ in 0..2 * Limits::default().frames {
                handoff.push_frame(FrameInput::default(), 0);
            }
            done.send(()).unwrap();
        });
        handed.recv_timeout(Duration::from_secs(20)).unwrap();
        // Told once, though the thread's end of the channel is gone now.
        session.disconnect();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(session.poll().count(), 0);
    }

    /// A game thread gone without a word (it broke while it tidied up) is a closed
    /// session too, once, behind what it had said.
    #[test]
    fn a_game_thread_gone_without_a_word_is_a_closed_session() {
        let (mut session, _remote) = Session::advancement_test_session();
        let (tx, events) = channel();
        session.events = events;
        tx.send(SessionEvent::Playing).unwrap();
        assert_eq!(session.poll().collect::<Vec<_>>(), [SessionEvent::Playing]);
        tx.send(SessionEvent::Loaded).unwrap();
        drop(tx);
        let closed = SessionEvent::Closed(Closed {
            during_login: false,
            reason: Reason::Local(Local::Internal),
        });
        assert_eq!(
            session.poll().collect::<Vec<_>>(),
            [SessionEvent::Loaded, closed]
        );
        assert_eq!(session.poll().count(), 0);
    }

    /// What `Session::hits_sound_set` is given goes to the game thread with the next
    /// frame, once.
    #[test]
    fn the_hit_sounds_set_go_with_the_next_frame() {
        let (connection, _remote) = Connection::detached();
        let session = Session::with_connection(
            connection,
            Vec::new(),
            None,
            ClientInformation::default(),
            (String::from("Player"), 0),
            crate::sound::GameSounds::default(),
            None,
            None,
            ServerPackSetup::default(),
            HashMap::new(),
            false,
        )
        .unwrap();
        let sounds = crate::hits::HitSounds {
            hits: true,
            kills: false,
            ranged: true,
        };
        session.hits_sound_set(sounds);
        assert_eq!(lock(&session.input).hit_sounds, Some(sounds));
        session.frame();
        assert_eq!(lock(&session.input).hit_sounds, None);
    }

    /// A stronger hit within the target's invulnerable ticks sends no damage event, but
    /// its attack's sound where the player stands: one more hit, when the player's own
    /// attack on that target waits for it, with the Hit Indicator's ding. A sweep's
    /// targets are one; another player's attack near it, or its own on a boat, is none.
    #[test]
    fn an_attacks_sound_where_the_player_stands_is_a_stronger_hit() {
        use ruthenium_audio::SoundSource;
        use ruthenium_data::v26_3::registries::{EntityType, SoundEvent};
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        r.packet(play::Clientbound::GameEvent {
            event: GAME_EVENT_CHANGE_GAME_MODE,
            param: 0.0,
        });
        let (zombie, boat, other) = (900, 901, 902);
        let add = |entity_id, name: &str, position| {
            play::Clientbound::AddEntity(Box::new(play::AddEntity {
                entity_id,
                uuid: entity_id as u128,
                entity_type: EntityType::from_name(name).unwrap().id() as i32,
                position,
                movement: [0.0; 3],
                x_rot: 0,
                y_rot: 0,
                y_head_rot: 0,
                data: 0,
            }))
        };
        // The zombie two blocks ahead (south), the boat two to the west.
        r.packet(add(zombie, "minecraft:zombie", [8.5, 0.0, 10.5]));
        r.packet(add(boat, "minecraft:oak_boat", [6.5, 0.0, 8.5]));
        // The Hit Indicator's ding is on.
        let f = r.frame_with(
            50,
            FrameInput {
                hit_sounds: Some(crate::hits::HitSounds {
                    hits: true,
                    ..Default::default()
                }),
                ..FrameInput::default()
            },
        );
        let (me, feet) = (f.player.entity_id, f.player.position);
        let hit = |entity_id| play::Clientbound::DamageEvent {
            entity_id,
            source_type: 0,
            cause: me,
            direct: me,
        };
        let sound_from = |event: SoundEvent, source, at: [f64; 3]| play::Clientbound::Sound {
            event: play::SoundEventRef::Registry(event as i32),
            source,
            position: at.map(|v| (v * 8.0) as i32),
            volume: 1.0,
            pitch: 1.0,
            seed: 0,
        };
        let sound = |event, at| sound_from(event, 7, at);
        let off = |dx: f64| [feet[0] + dx, feet[1], feet[2]];
        // An attack click, sent to the server.
        let attack = |r: &mut Rig, target: i32| {
            r.frame_with(
                50,
                FrameInput {
                    attack_clicks: 1,
                    ..FrameInput::default()
                },
            );
            let sent = r.remote.sent();
            assert!(
                sent.contains(&Sent::Packet(play::attack(target))),
                "{sent:?}"
            );
        };
        let combo = |r: &mut Rig| {
            let f = r.frame(50);
            f.hud.hits.combo(1, f.hud.ticks)
        };
        let dings = |r: &mut Rig| {
            let played = std::mem::take(&mut r.game.sounds.local_played);
            played
                .iter()
                .filter(|s| s.ends_with("arrow.hit_player"))
                .count()
        };
        // A sweep: three hurt at once, one attack (a ding for each hurt); its sound
        // follows.
        attack(&mut r, zombie);
        for e in [zombie, zombie + 10, zombie + 11] {
            r.packet(hit(e));
        }
        r.packet(sound(SoundEvent::EntityPlayerAttackSweep, feet));
        assert_eq!(combo(&mut r), 1);
        assert_eq!(dings(&mut r), 3);
        // Another attack on it: someone's attack ten blocks off, then the player's own
        // stronger hit.
        attack(&mut r, zombie);
        r.packet(sound(SoundEvent::EntityPlayerAttackStrong, off(10.0)));
        assert_eq!(combo(&mut r), 1);
        r.packet(sound(SoundEvent::EntityPlayerAttackStrong, off(0.5)));
        let f = r.frame(50);
        assert_eq!(f.hud.hits.combo(1, f.hud.ticks), 2);
        assert_eq!(f.hud.hits.last_melee.map(|l| l.target), Some(zombie));
        assert_eq!(dings(&mut r), 1);
        // Not a sound of an attack waiting: nothing.
        r.packet(sound(SoundEvent::EntityPlayerAttackStrong, feet));
        assert_eq!(combo(&mut r), 2);
        // An attack the server did not take: its sound answers it. (A sound of the
        // same name but not a player's, before it, is no answer.)
        attack(&mut r, zombie);
        let hostile = SoundSource::Hostile as i32;
        r.packet(sound_from(
            SoundEvent::EntityPlayerAttackStrong,
            hostile,
            feet,
        ));
        r.packet(sound(SoundEvent::EntityPlayerAttackNodamage, feet));
        r.packet(sound(SoundEvent::EntityPlayerAttackStrong, feet));
        assert_eq!(combo(&mut r), 2);
        // Another player a block and a half off: its attack's sound where it stands,
        // though the player's own attack waits, is not one; the player's own is.
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: play::PLAYER_INFO_ADD,
            entries: vec![play::PlayerInfoEntry {
                uuid: other as u128,
                name: Some("Other".into()),
                ..Default::default()
            }],
        });
        r.packet(add(other, "minecraft:player", off(1.5)));
        attack(&mut r, zombie);
        r.packet(sound(SoundEvent::EntityPlayerAttackCrit, off(1.25)));
        assert_eq!(combo(&mut r), 2);
        r.packet(sound(SoundEvent::EntityPlayerAttackCrit, off(0.25)));
        assert_eq!(combo(&mut r), 3);
        assert_eq!(dings(&mut r), 1);
        // The player's own attack on the boat, turned to it: no hit on the zombie.
        r.packet(play::Clientbound::PlayerPosition(play::PlayerPosition {
            id: 5,
            position: feet,
            delta: [0.0; 3],
            y_rot: 90.0,
            x_rot: 35.0,
            relatives: 0,
        }));
        r.frame(50);
        attack(&mut r, boat);
        r.packet(sound(SoundEvent::EntityPlayerAttackWeak, feet));
        assert_eq!(combo(&mut r), 3);
        assert_eq!(dings(&mut r), 0);
    }

    /// The death screen's Title Screen puts the quit confirmation in its place, its
    /// buttons waiting 20 ticks; its Respawn asks the server and, the player still dead,
    /// opens a new death screen with no cause (`gui.setScreen(null)`), whose buttons wait
    /// again. A living player gets the world.
    #[test]
    fn the_quit_confirmations_respawn_opens_a_new_death_screen() {
        let mut r = start(None);
        r.frame(10);
        let ticks = |r: &mut Rig, n| {
            for _ in 0..n {
                r.frame(50);
            }
            r.events.try_iter().collect::<Vec<_>>()
        };
        let respawns = |r: &mut Rig| {
            let ask = Sent::Packet(play::client_command(play::CLIENT_COMMAND_PERFORM_RESPAWN));
            r.remote.sent().iter().filter(|s| **s == ask).count()
        };
        let health = |health| play::Clientbound::SetHealth {
            health,
            food: 20,
            saturation: 5.0,
        };
        let died = SessionEvent::Died {
            cause: None,
            hardcore: false,
            score: 0,
        };
        ticks(&mut r, 0);
        r.packet(health(0.0));
        // `Gui.tick` finds the player dead with no screen open.
        assert!(ticks(&mut r, 1).contains(&died));
        assert!(ticks(&mut r, 20).contains(&SessionEvent::RespawnReady));
        r.remote.sent();
        r.game.control(Command::AskToQuit);
        assert!(!ticks(&mut r, 19).contains(&SessionEvent::QuitConfirmReady));
        // Not before its buttons work.
        r.game.control(Command::RespawnFromQuitConfirm);
        assert_eq!(respawns(&mut r), 0);
        assert_eq!(ticks(&mut r, 1), [SessionEvent::QuitConfirmReady]);
        r.game.control(Command::RespawnFromQuitConfirm);
        assert_eq!(respawns(&mut r), 1);
        assert_eq!(r.events.try_iter().collect::<Vec<_>>(), [died]);
        // A new death screen: its own 20 ticks, nothing asked meanwhile.
        assert!(!ticks(&mut r, 19).contains(&SessionEvent::RespawnReady));
        assert_eq!(ticks(&mut r, 1), [SessionEvent::RespawnReady]);
        assert_eq!(respawns(&mut r), 0);
        // Alive again by then: the world.
        r.game.control(Command::AskToQuit);
        ticks(&mut r, 20);
        r.packet(health(20.0));
        ticks(&mut r, 1);
        r.game.control(Command::RespawnFromQuitConfirm);
        assert_eq!(respawns(&mut r), 1);
        assert_eq!(
            r.events.try_iter().collect::<Vec<_>>(),
            [SessionEvent::DeathScreenClosed]
        );
        assert!(ticks(&mut r, 5).is_empty());
    }

    #[test]
    fn players_messages_are_checked_with_their_chat_sessions() {
        use crate::secure_chat::tests as secure;
        use play::{PLAYER_INFO_ADD, PLAYER_INFO_CHAT, PlayerInfoEntry};
        let now = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64
        };
        let tags = |r: &mut Rig| {
            let mut out = crate::hud_text::HudTexts::default();
            r.game.hud_text.fill(
                &mut out,
                0,
                "Dev",
                false,
                false,
                &PlayerInfos::default(),
                &Teams::default(),
                &Scoreboard::default(),
            );
            out.chat.iter().map(|m| m.tag.clone()).collect::<Vec<_>>()
        };
        let unsecure = |r: &mut Rig| {
            r.events
                .try_iter()
                .filter(|e| *e == SessionEvent::UnsecureServer)
                .count()
        };
        let mut r = rig(None);
        r.game.secure_chat.services = Some(Arc::new(secure::services(&[1])));
        r.game.phase = Phase::Play;
        r.game.configured.registries.push((
            "minecraft:chat_type".into(),
            vec![entry("minecraft:chat", None)],
        ));
        r.game.chat_types = r.game.configured_chat_types();
        r.game.containers.work.language = Arc::new(secure::english());
        let mut enforcing = login();
        if let play::Clientbound::Login(l) = &mut enforcing {
            l.enforces_secure_chat = true;
        }
        r.packet(enforcing.clone());
        let listed = |uuid, name: &str, session| PlayerInfoEntry {
            uuid,
            name: Some(name.into()),
            chat_session: Some(session),
            ..Default::default()
        };
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: PLAYER_INFO_ADD | PLAYER_INFO_CHAT,
            entries: vec![
                listed(secure::SENDER, "Bob", Some(secure::later_session())),
                listed(5, "Kai", None),
            ],
        });
        r.frame(50);
        assert_eq!(unsecure(&mut r), 0);
        let mut key = crate::chat::LocalChatSession::new(
            secure::SESSION,
            crate::chat::tests::keys(),
            secure::SENDER,
        )
        .unwrap();
        let chat = |global_index, sender, index, signature| play::PlayerChat {
            global_index,
            sender,
            index,
            signature,
            content: "hi".into(),
            time: now(),
            salt: 3,
            last_seen: Vec::new(),
            unsigned_content: None,
            filter: play::FilterMask::PassThrough,
            kind: play::BoundChatType {
                kind: play::ChatTypeRef::Id(0),
                name: Tag::String("Bob".into()),
                target: None,
            },
        };
        let at = now();
        let signed = key.sign("hi", at, 3, &[]);
        r.packet(play::Clientbound::PlayerChat(Box::new(play::PlayerChat {
            time: at,
            ..chat(0, secure::SENDER, 0, signed)
        })));
        // Kai's, unsigned, is refused: the server enforces secure chat.
        r.packet(play::Clientbound::PlayerChat(Box::new(chat(1, 5, 0, None))));
        r.frame(50);
        let error = Some(crate::hud_text::ChatTag::error());
        assert_eq!(tags(&mut r), [error.clone(), None]);
        // Bob's session taken away: his messages too, as he could have been anyone.
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: PLAYER_INFO_CHAT,
            entries: vec![PlayerInfoEntry {
                uuid: secure::SENDER,
                chat_session: Some(None),
                ..Default::default()
            }],
        });
        let signed = key.sign("hi", at, 3, &[]);
        r.packet(play::Clientbound::PlayerChat(Box::new(play::PlayerChat {
            time: at,
            ..chat(2, secure::SENDER, 1, signed)
        })));
        r.frame(50);
        assert_eq!(tags(&mut r)[0], error);
        // Given again: a new chain.
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: PLAYER_INFO_CHAT,
            entries: vec![listed(secure::SENDER, "Bob", Some(secure::later_session()))],
        });
        let signed = key.sign("hi", at, 3, &[]);
        r.packet(play::Clientbound::PlayerChat(Box::new(play::PlayerChat {
            time: at,
            ..chat(3, secure::SENDER, 2, signed)
        })));
        r.frame(50);
        assert_eq!(tags(&mut r)[0], None);
        // A session Mojang didn't sign is refused: none, and his messages are errors.
        let mut forged = secure::later_session();
        forged.expires_at += 1;
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: PLAYER_INFO_CHAT,
            entries: vec![listed(secure::SENDER, "Bob", Some(forged))],
        });
        let signed = key.sign("hi", at, 3, &[]);
        r.packet(play::Clientbound::PlayerChat(Box::new(play::PlayerChat {
            time: at,
            ..chat(4, secure::SENDER, 3, signed)
        })));
        r.frame(50);
        assert_eq!(tags(&mut r)[0], error);
        // Gone from the list: an error line too.
        r.packet(play::Clientbound::PlayerInfoRemove { ids: vec![5] });
        r.packet(play::Clientbound::PlayerChat(Box::new(chat(5, 5, 0, None))));
        r.frame(50);
        assert_eq!(tags(&mut r)[..2], [error.clone(), error.clone()]);

        // A server that doesn't enforce it: unsigned messages are shown, marked, and
        // the warning comes once a connection, a reconfiguration or not.
        let mut r = rig(None);
        r.game.secure_chat.services = Some(Arc::new(secure::services(&[1])));
        r.game.phase = Phase::Play;
        r.game.configured.registries.push((
            "minecraft:chat_type".into(),
            vec![entry("minecraft:chat", None)],
        ));
        r.game.chat_types = r.game.configured_chat_types();
        r.game.containers.work.language = Arc::new(secure::english());
        r.packet(login());
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: PLAYER_INFO_ADD,
            entries: vec![listed(5, "Kai", None)],
        });
        r.packet(play::Clientbound::PlayerChat(Box::new(chat(0, 5, 0, None))));
        r.frame(50);
        assert_eq!(unsecure(&mut r), 1);
        assert_eq!(tags(&mut r), [Some(crate::hud_text::ChatTag::not_secure())]);
        // Gone from the list, Kai's are errors.
        r.packet(play::Clientbound::PlayerInfoRemove { ids: vec![5] });
        r.packet(play::Clientbound::PlayerChat(Box::new(chat(1, 5, 0, None))));
        r.frame(50);
        assert_eq!(tags(&mut r)[0], error);
        r.game.secure_chat.secure_reconfigure();
        r.packet(login());
        r.frame(50);
        assert_eq!(unsecure(&mut r), 0);
        // Without the services' keys, enforced or not: the warning, nothing refused.
        let mut r = rig(None);
        r.game.phase = Phase::Play;
        r.game.configured.registries.push((
            "minecraft:chat_type".into(),
            vec![entry("minecraft:chat", None)],
        ));
        r.game.chat_types = r.game.configured_chat_types();
        r.game.containers.work.language = Arc::new(secure::english());
        r.packet(enforcing);
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: PLAYER_INFO_ADD,
            entries: vec![listed(5, "Kai", None)],
        });
        r.packet(play::Clientbound::PlayerChat(Box::new(chat(0, 5, 0, None))));
        r.frame(50);
        assert_eq!(unsecure(&mut r), 1);
        assert_eq!(tags(&mut r), [Some(crate::hud_text::ChatTag::not_secure())]);
    }

    #[test]
    fn chat_goes_out_signed_once_the_key_pair_is_had() {
        use crate::chat::{KeyPoll, ProfileKeySource};
        use ruthenium_data::v26_3::packets::play as pl;
        use ruthenium_net::connection::Sent;
        use ruthenium_protocol::wire::Reader;
        use std::sync::atomic::{AtomicU32, Ordering};
        /// Ready on the second look.
        #[derive(Debug, Default)]
        struct Keys {
            prepared: AtomicU32,
            polls: AtomicU32,
        }
        impl ProfileKeySource for Keys {
            fn prepare(&self) {
                self.prepared.fetch_add(1, Ordering::SeqCst);
            }
            fn poll(&self) -> KeyPoll {
                if self.polls.fetch_add(1, Ordering::SeqCst) == 0 {
                    KeyPoll::Pending
                } else {
                    KeyPoll::Ready(Some(crate::chat::tests::keys()))
                }
            }
            fn should_refresh(&self) -> bool {
                false
            }
        }
        // Each packet sent since the last look: its id and its body.
        let sent = |r: &mut Rig| -> Vec<(u32, Vec<u8>)> {
            r.remote
                .sent()
                .into_iter()
                .filter_map(|s| match s {
                    Sent::Packet(p) => {
                        let mut rd = Reader::new(&p);
                        let id = rd.varint().ok()? as u32;
                        Some((id, rd.rest().to_vec()))
                    }
                    _ => None,
                })
                .collect()
        };
        let id = |p: pl::Serverbound| p.id();
        let ids = |s: &[(u32, Vec<u8>)]| s.iter().map(|p| p.0).collect::<Vec<_>>();
        let chat_ids = [
            id(pl::Serverbound::Chat),
            id(pl::Serverbound::ChatCommand),
            id(pl::Serverbound::ChatCommandSigned),
            id(pl::Serverbound::ChatSessionUpdate),
        ];
        let chats = |s: Vec<(u32, Vec<u8>)>| -> Vec<(u32, Vec<u8>)> {
            s.into_iter().filter(|p| chat_ids.contains(&p.0)).collect()
        };

        // An offline server: no key pair asked for, nothing signed.
        let keys = Arc::new(Keys::default());
        let mut r = rig(None);
        r.game.profile_keys = Some(keys.clone());
        r.game.phase = Phase::Play;
        r.packet(login());
        r.packet(play::Clientbound::Commands(Box::new(
            crate::chat::tests::tree(),
        )));
        r.frame(50);
        r.frame(50);
        assert_eq!(keys.prepared.load(Ordering::SeqCst), 0);
        sent(&mut r);
        r.game.control(Command::Chat("hello".into()));
        r.game.control(Command::Chat("/say hi".into()));
        r.game.control(Command::Chat("/tp 1 2 3".into()));
        let out = chats(sent(&mut r));
        assert_eq!(
            ids(&out),
            [
                id(pl::Serverbound::Chat),
                id(pl::Serverbound::ChatCommandSigned),
                id(pl::Serverbound::ChatCommand)
            ]
        );
        // "hello", its time and salt, then no signature.
        assert_eq!(out[0].1[..6], [5, b'h', b'e', b'l', b'l', b'o']);
        assert_eq!(out[0].1[6 + 16], 0);
        // "say hi", its time and salt, and no argument signatures.
        assert_eq!(out[1].1[7 + 16], 0);
        assert_eq!(
            out[2].1,
            [8, b't', b'p', b' ', b'1', b' ', b'2', b' ', b'3']
        );

        // An online server: the key pair, once it comes, makes a chat session.
        let keys = Arc::new(Keys::default());
        let mut r = rig(None);
        r.game.profile_keys = Some(keys.clone());
        r.game.phase = Phase::Play;
        let mut online = login();
        if let play::Clientbound::Login(l) = &mut online {
            l.online_mode = true;
        }
        r.packet(online);
        r.packet(play::Clientbound::Commands(Box::new(
            crate::chat::tests::tree(),
        )));
        r.frame(50);
        assert_eq!(keys.prepared.load(Ordering::SeqCst), 1);
        assert!(chats(sent(&mut r)).is_empty());
        r.frame(50);
        let out = chats(sent(&mut r));
        assert_eq!(ids(&out), [id(pl::Serverbound::ChatSessionUpdate)]);
        let session = r.game.chat_session.as_ref().unwrap().id;
        assert_eq!(out[0].1[..16], session.to_be_bytes());
        // The same pair again makes no new session.
        r.game.keys_pending = true;
        r.frame(50);
        assert!(chats(sent(&mut r)).is_empty());
        r.game.control(Command::Chat("hello".into()));
        r.game.control(Command::Chat("/me waves".into()));
        let out = chats(sent(&mut r));
        assert_eq!(
            ids(&out),
            [
                id(pl::Serverbound::Chat),
                id(pl::Serverbound::ChatCommandSigned)
            ]
        );
        assert_eq!(out[0].1[6 + 16], 1);
        assert_eq!(out[0].1.len(), 6 + 16 + 1 + 256 + 1 + 3 + 1);
        // One argument signature, named "action".
        assert_eq!(
            out[1].1[9 + 16..9 + 16 + 8],
            [1, 6, b'a', b'c', b't', b'i', b'o', b'n']
        );
        // Out of play, nothing goes.
        r.game.phase = Phase::Configuration;
        r.game.control(Command::Chat("late".into()));
        assert!(chats(sent(&mut r)).is_empty());
    }

    #[test]
    fn what_the_server_says_reaches_the_frame() {
        use ruthenium_protocol::packets::play::{BoundChatType, ChatTypeRef};
        let text = |s: &str| Tag::String(s.to_owned());
        let mut r = rig(None);
        r.packet(login());
        r.game.configured.registries.push((
            "minecraft:chat_type".into(),
            vec![
                entry("minecraft:chat", None),
                entry("minecraft:emote_command", None),
            ],
        ));
        r.game.chat_types = r.game.configured_chat_types();
        r.game.configured.registries.push((
            "minecraft:jukebox_song".into(),
            vec![entry("minecraft:cat", None)],
        ));
        let ticks = r.frame(50).hud.ticks;
        r.packet(play::Clientbound::SystemChat {
            content: text("hello"),
            overlay: false,
        });
        r.packet(play::Clientbound::DisguisedChat {
            message: text("waves"),
            kind: BoundChatType {
                kind: ChatTypeRef::Id(1),
                name: text("Kai"),
                target: None,
            },
        });
        r.packet(play::Clientbound::SetTitlesAnimation {
            fade_in: 1,
            stay: 50,
            fade_out: 2,
        });
        r.packet(play::Clientbound::SetSubtitleText { text: text("sub") });
        r.packet(play::Clientbound::SetTitleText {
            text: text("title"),
        });
        r.packet(play::Clientbound::BossEvent {
            id: 1,
            event: play::BossEvent::Add {
                name: text("boss"),
                progress: 1.0,
                color: 0,
                overlay: 0,
                flags: 0,
            },
        });
        r.packet(play::Clientbound::SystemChat {
            content: text("over"),
            overlay: true,
        });
        let t = r.frame(1).hud.texts.clone();
        assert_eq!(t.chat.len(), 2);
        assert_eq!(
            (&*t.chat[1].content, t.chat[1].added),
            (&text("hello"), ticks)
        );
        let emote = t.chat[0].content.as_compound().unwrap();
        assert_eq!(emote.string("translate"), Some("chat.type.emote"));
        let title = t.title.unwrap();
        assert_eq!((&*title.title, title.time), (&text("title"), 53));
        assert_eq!(title.subtitle.as_deref(), Some(&text("sub")));
        assert_eq!(*t.bosses[0].name, text("boss"));
        assert_eq!(*t.overlay.unwrap().text, text("over"));
        // The action bar's own packet; and a record that starts to play.
        r.packet(play::Clientbound::SetActionBarText { text: text("bar") });
        let o = r.frame(1).hud.texts.overlay.clone().unwrap();
        assert_eq!((&*o.text, o.animated), (&text("bar"), false));
        let record = |event, data| play::Clientbound::LevelEvent {
            event,
            pos: [0; 3],
            data,
            global: false,
        };
        r.packet(record(1011, 0));
        r.packet(record(1010, 5));
        assert!(!r.frame(1).hud.texts.overlay.as_ref().unwrap().animated);
        r.packet(record(1010, 0));
        let o = r.frame(1).hud.texts.overlay.clone().unwrap();
        assert!(o.animated);
        let song = o.text.as_compound().unwrap().list("with")[0].clone();
        assert_eq!(
            song.as_compound().unwrap().string("translate"),
            Some("jukebox_song.minecraft.cat")
        );
        // Time passes: the title goes on, and goes.
        let t = r.frame(1000).hud.texts.clone();
        assert!(t.title.unwrap().time < 53);
        r.packet(play::Clientbound::ClearTitles { reset_times: true });
        assert_eq!(r.frame(1).hud.texts.title, None);
        // The sidebar, with the scores' names.
        r.packet(play::Clientbound::SetObjective {
            name: "o".into(),
            method: 0,
            display_name: Some(text("Points")),
            hearts: false,
            number_format: None,
        });
        r.packet(play::Clientbound::SetDisplayObjective {
            slot: play::DISPLAY_SLOT_SIDEBAR,
            objective: "o".into(),
        });
        r.packet(play::Clientbound::SetScore {
            owner: "x".into(),
            objective: "o".into(),
            score: 3,
            display: Some(text("The X")),
            number_format: None,
        });
        let bar = r.frame(1).hud.texts.sidebar.clone().unwrap();
        assert_eq!(
            (&*bar.title, &*bar.lines[0].0),
            (&text("Points"), &text("The X"))
        );
        // The player list while its key is held, with faces where accounts are checked.
        r.packet(play::Clientbound::TabList {
            header: text("top"),
            footer: text(""),
        });
        assert_eq!(r.frame(1).hud.texts.players, None);
        let held = || FrameInput {
            player_list: true,
            ..FrameInput::default()
        };
        let f = r.frame_with(1, held());
        let list = f.hud.texts.players.clone().unwrap();
        assert_eq!(
            (list.header.as_deref(), list.faces),
            (Some(&text("top")), false)
        );
        r.game.online_mode = true;
        r.packet(play::Clientbound::TabList {
            header: text("top"),
            footer: text("end"),
        });
        assert!(
            r.frame_with(1, held())
                .hud
                .texts
                .players
                .as_ref()
                .unwrap()
                .faces
        );
        assert_eq!(r.frame(1).hud.texts.players, None);
        // A reconfiguration keeps the chat and nothing of the play connection's.
        r.packet(play::Clientbound::StartConfiguration);
        r.game.phase = Phase::Play;
        r.packet(login());
        let t = r.frame(1).hud.texts.clone();
        assert!(t.chat.len() == 2 && t.bosses.is_empty() && t.sidebar.is_none());
    }

    #[test]
    fn nick_hider_gives_the_players_own_arm_and_entry_the_default_skin() {
        use ruthenium_protocol::packets::Property;
        let mut r = rig(None);
        r.packet(login());
        (r.game.uuid, r.game.name) = (7, "Me".into());
        let skin = Property {
            name: "textures".into(),
            value: "e30=".into(),
            signature: Some("signed".into()),
        };
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: play::PLAYER_INFO_ADD,
            entries: vec![play::PlayerInfoEntry {
                uuid: 7,
                name: Some("Me".into()),
                properties: vec![skin.clone()],
                listed: Some(true),
                ..Default::default()
            }],
        });
        let arm = |f: &Frame| match &*f.player.first_person.skin {
            SkinSource::Profile(p) => (p.id, p.properties.clone(), p.lookup()),
            SkinSource::Player { .. } => panic!("the own arm's skin is its profile's"),
        };
        let shown = r.frame(1);
        assert_eq!(arm(&shown), (Some(7), vec![skin.clone()], None));
        let on = FrameInput {
            nick_default_skin: Some(true),
            ..FrameInput::default()
        };
        // Without the textures: the default skin for the id, and nothing looked up.
        let hidden = r.frame_with(1, on);
        assert_eq!(arm(&hidden), (Some(7), Vec::new(), None));
        let list = r.game.hud_text.nick_skin;
        assert_eq!(list, Some(7));
        // It stays until it is turned off.
        assert_eq!(arm(&r.frame(1)), (Some(7), Vec::new(), None));
        let off = FrameInput {
            nick_default_skin: Some(false),
            ..FrameInput::default()
        };
        assert_eq!(arm(&r.frame_with(1, off)), (Some(7), vec![skin], None));
        assert_eq!(r.game.hud_text.nick_skin, None);
    }

    #[test]
    fn a_rename_of_the_players_own_entry_is_told_for_nick_hider() {
        let mut r = rig(None);
        r.packet(login());
        (r.game.uuid, r.game.name) = (7, "Me".into());
        let add = |uuid, name: &str| play::Clientbound::PlayerInfoUpdate {
            actions: play::PLAYER_INFO_ADD,
            entries: vec![play::PlayerInfoEntry {
                uuid,
                name: Some(name.into()),
                ..Default::default()
            }],
        };
        let renamed = |r: &mut Rig| {
            r.frame(1);
            (r.events.try_iter())
                .filter_map(|e| match e {
                    SessionEvent::Renamed { name } => Some(name),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // Listed under the login's name, and someone else: nothing to tell.
        r.packet(add(7, "Me"));
        r.packet(add(8, "Kai"));
        assert!(renamed(&mut r).is_empty());
        // Taken out and added again under another name (an add alone keeps the first).
        r.packet(add(7, "Nick"));
        assert!(renamed(&mut r).is_empty());
        r.packet(play::Clientbound::PlayerInfoRemove { ids: vec![7] });
        r.packet(add(7, "Nick"));
        assert_eq!(renamed(&mut r), ["Nick"]);
        r.packet(add(7, "Nick"));
        assert!(renamed(&mut r).is_empty());
        r.packet(play::Clientbound::PlayerInfoRemove { ids: vec![7] });
        r.packet(add(7, "Me"));
        assert_eq!(renamed(&mut r), ["Me"]);
    }

    #[test]
    fn precise_ping_counts_by_vanillas_clock_and_times_the_echo_as_it_was_read() {
        use ruthenium_data::v26_3::packets::play as pl;
        let mut r = rig(None);
        r.packet(login());
        r.frame(100);
        let number = |sent: Vec<Sent>| -> Vec<i64> {
            sent.into_iter()
                .filter_map(|s| match s {
                    Sent::Packet(p) if p[0] == pl::Serverbound::PingRequest.id() as u8 => {
                        Some(i64::from_be_bytes(p[1..9].try_into().unwrap()))
                    }
                    _ => None,
                })
                .collect()
        };
        r.remote.sent();
        // The client's reading of `System.nanoTime` (the machine up for 3 days): the
        // requests carry its milliseconds, as `Util.getMillis` (not the session's).
        let up = 3 * 86_400_000_i64;
        let on = FrameInput {
            precise_ping: Some(true),
            precise_ping_clock: Some(up * 1_000_000 + 999_999),
            ..FrameInput::default()
        };
        r.frame_with(50, on);
        assert_eq!(number(r.remote.sent()), [up]);
        // It goes on with the session's clock; a later reading changes nothing.
        let later = FrameInput {
            precise_ping_clock: Some(7),
            ..FrameInput::default()
        };
        r.frame_with(50, later);
        assert_eq!(number(r.remote.sent()), [up + 50]);
        // The echo, read by the connection's thread 30 ms before the game thread took
        // it: its round trip ends at the read (`handlePongResponse` runs there).
        let read = Instant::now() - Duration::from_millis(30);
        r.remote.event(Event::Pong {
            time: up + 50,
            read,
        });
        let f = r.frame(70);
        let latest = f.hud.precise_ping.expect("a round trip").latest;
        assert!((39.0..=40.0).contains(&latest), "{latest}");
    }

    #[test]
    fn precise_ping_sends_vanillas_ping_each_tick_where_the_server_allows_it() {
        use crate::policy::CHANNEL;
        use ruthenium_data::v26_3::packets::play as pl;
        let pings = |sent: Vec<Sent>| -> Vec<Vec<u8>> {
            sent.into_iter()
                .filter_map(|s| match s {
                    Sent::Packet(p) if p[0] == pl::Serverbound::PingRequest.id() as u8 => Some(p),
                    _ => None,
                })
                .collect()
        };
        let set = |on| FrameInput {
            precise_ping: Some(on),
            ..FrameInput::default()
        };
        let mut r = rig(None);
        r.packet(login());
        // Off: nothing is sent and nothing read.
        let f = r.frame(100);
        assert!(pings(r.remote.sent()).is_empty());
        assert_eq!(f.hud.precise_ping, None);
        // On: a request each tick, carrying the clock's milliseconds.
        r.frame_with(50, set(true));
        assert_eq!(pings(r.remote.sent()), [play::ping_request(r.ms)]);
        let sent_at = r.ms;
        r.frame(50);
        assert_eq!(pings(r.remote.sent()).len(), 1);
        // The first echo, 62 ms after its request (12 ms into this frame's wait).
        r.packet(play::Clientbound::PongResponse { time: sent_at });
        let f = r.frame(12);
        let reading = f.hud.precise_ping.expect("a round trip");
        assert_eq!(reading.latest, 62.0);
        // An echo of nothing sent is no round trip.
        r.packet(play::Clientbound::PongResponse { time: -5 });
        assert_eq!(r.frame(1).hud.precise_ping, Some(reading));
        // The server turns it off: nothing more is sent, and nothing shows.
        r.packet(play::Clientbound::Common(Common::CustomPayload {
            channel: CHANNEL.into(),
            data: br#"{"version":1,"disable":["precise_ping"]}"#.to_vec(),
        }));
        r.remote.sent();
        let f = r.frame(200);
        assert!(pings(r.remote.sent()).is_empty());
        assert_eq!(f.hud.precise_ping, None);
        // Allowed again and turned off by the player: nothing either.
        r.packet(play::Clientbound::Common(Common::CustomPayload {
            channel: CHANNEL.into(),
            data: br#"{"version":1}"#.to_vec(),
        }));
        r.frame(50);
        assert_eq!(pings(r.remote.sent()).len(), 1);
        let f = r.frame_with(200, set(false));
        assert!(pings(r.remote.sent()).is_empty());
        assert_eq!(f.hud.precise_ping, None);
        // On again, it measures anew: what it measured before is gone.
        let f = r.frame_with(50, set(true));
        assert_eq!(pings(r.remote.sent()).len(), 1);
        assert_eq!(f.hud.precise_ping, None);
    }

    #[test]
    fn a_servers_policy_reaches_the_hud_until_the_configuration_begins_again() {
        use crate::policy::{CHANNEL, ServerPolicy};
        let say = |r: &Rig, data: &[u8]| {
            r.packet(play::Clientbound::Common(Common::CustomPayload {
                channel: CHANNEL.into(),
                data: data.to_vec(),
            }));
        };
        let mut r = rig(None);
        r.packet(login());
        assert_eq!(*r.frame(1).hud.server_policy, ServerPolicy::default());
        say(&r, br#"{"version":1,"disable":["zoom"]}"#);
        assert!(!r.frame(1).hud.server_policy.allows("zoom"));
        // What is not a policy changes nothing; the next one replaces the last.
        say(&r, b"{");
        say(&r, br#"{"disable":["overlays"]}"#);
        assert_eq!(
            *r.frame(1).hud.server_policy,
            ServerPolicy::disabling(&["zoom"])
        );
        say(&r, br#"{"version":1,"disable":["overlays"]}"#);
        assert_eq!(
            *r.frame(1).hud.server_policy,
            ServerPolicy::disabling(&["overlays"])
        );
        // Behind a proxy, another server may follow a reconfiguration: it says anew.
        r.packet(play::Clientbound::StartConfiguration);
        r.game.phase = Phase::Play;
        r.packet(login());
        assert_eq!(*r.frame(1).hud.server_policy, ServerPolicy::default());
    }

    /// `ClientboundPostEffectsPacket` is the player's list, published in order; the
    /// camera follows only an entity there is; a creeper seen from gives its effect,
    /// which F4 turns off and on; a respawn makes a new player, with none; and a glowing
    /// creeper's outline is its team's colour, or white.
    /// What rides a display is where the display is, the player too: a display has no
    /// size, which its passengers' place is not to be scaled by (a model of many displays
    /// is one that the rest ride).
    #[test]
    fn a_displays_riders_are_where_it_is() {
        use ruthenium_data::v26_3::registries::EntityType;
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        r.frame(50);
        let at = [8.25, 1.5, 9.75];
        let me = r.frame(50).player.entity_id;
        for (id, kind) in [
            (900, EntityType::BlockDisplay),
            (901, EntityType::ItemDisplay),
            (902, EntityType::BlockDisplay),
        ] {
            r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
                entity_id: id,
                uuid: id as u128,
                entity_type: kind.id() as i32,
                position: at,
                movement: [0.0; 3],
                x_rot: 0,
                y_rot: 0,
                y_head_rot: 0,
                data: 0,
            })));
        }
        r.packet(play::Clientbound::SetPassengers {
            vehicle: 900,
            passengers: vec![901, me],
        });
        r.packet(play::Clientbound::SetPassengers {
            vehicle: 901,
            passengers: vec![902],
        });
        r.frame(50);
        let f = r.frame(50);
        for id in [901, 902] {
            let e = f
                .entities
                .iter()
                .find(|e| e.id == id)
                .expect("in the frame");
            assert_eq!(e.position, at, "{id}");
        }
        assert!((f.player.position[0], f.player.position[2]) == (at[0], at[2]));
        assert!(f.player.position[1].is_finite());
    }

    /// Turning the mouse evenly out of its eyes, the player's head and body turn evenly
    /// too: drawn between their last two ticks (`yHeadRotO`, `yBodyRotO`), not in steps
    /// of a tick, and the pitch is the mouse's at once (`Entity.turn` turns `xRotO` too).
    #[test]
    fn the_players_own_figure_turns_evenly_with_the_mouse() {
        use ruthenium_javamath::mth;
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        r.frame_with(
            50,
            FrameInput {
                perspective_clicks: 1,
                ..FrameInput::default()
            },
        );
        // Ten frames a tick, each turning 0.75 degrees to the side and 0.03 down.
        let mut drawn = Vec::new();
        for i in 0..200 {
            let f = r.frame_with(
                5,
                FrameInput {
                    turns: vec![(5.0, 0.2)],
                    ..FrameInput::default()
                },
            );
            let own = f.own.as_ref().expect("drawn from behind");
            let a = own.avatar.as_deref().unwrap();
            let partial = ((i + 1) % 10) as f32 / 10.0;
            assert!((mth::lerp(partial, a.old_rot.1, own.x_rot) - f.player.x_rot).abs() < 1e-4);
            drawn.push([a.head_rot, a.body_rot].map(|(o, n)| mth::rot_lerp(partial, o, n)));
        }
        // Once the body is dragged along (50 degrees behind).
        for w in drawn[120..].windows(2) {
            for part in 0..2 {
                let step = mth::wrap_degrees(w[1][part] - w[0][part]);
                assert!((step - 0.75).abs() < 0.01, "{part}: {step}");
            }
        }
    }

    /// Toggle Perspective's presses are read by the ticks (`handleKeybinds`): each cycles
    /// the view, and the frames say which, how far a detached camera would stand (the
    /// `camera_distance` attribute times the scale) and, out of the eyes, carry the local
    /// player to draw, with no crosshair.
    #[test]
    fn f5_cycles_the_view_and_the_frames_carry_the_player_out_of_its_eyes() {
        use crate::perspective::CameraType;
        use ruthenium_data::v26_3::registries::{Attribute, EntityType};
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        let f = r.frame(50);
        assert_eq!(f.camera_type, CameraType::FirstPerson);
        assert!(f.own.is_none() && f.hud.first_person);
        assert_eq!(f.camera_distance, 4.0);
        let press = || FrameInput {
            perspective_clicks: 1,
            ..FrameInput::default()
        };
        r.frame_with(50, press());
        let f = r.frame(50);
        assert_eq!(f.camera_type, CameraType::ThirdPersonBack);
        assert!(!f.hud.first_person);
        let own = f.own.as_ref().expect("the player, drawn from behind");
        assert_eq!(own.id, f.player.entity_id);
        assert_eq!(own.position, f.player.position);
        assert_eq!(own.avatar, f.player.avatar);
        assert_eq!(own.entity_type, EntityType::Player.id() as i32);
        assert!(own.name.is_some());
        // F1 hides its name, as vanilla's would be (`LivingEntityRenderer.java:224`).
        let hud = |hidden| FrameInput {
            hud_hidden: Some(hidden),
            ..FrameInput::default()
        };
        r.frame_with(50, hud(true));
        assert!(r.frame(50).own.as_ref().unwrap().name.is_none());
        r.frame_with(50, hud(false));
        assert!(r.frame(50).own.as_ref().unwrap().name.is_some());
        // Half the size with a camera distance of 6: 3 blocks back.
        let attribute = |a: Attribute, base: f64| play::AttributeSnapshot {
            attribute: a.id() as i32,
            base,
            modifiers: Vec::new(),
        };
        r.packet(play::Clientbound::UpdateAttributes {
            entity_id: f.player.entity_id,
            attributes: vec![
                attribute(Attribute::CameraDistance, 6.0),
                attribute(Attribute::Scale, 0.5),
            ],
        });
        assert_eq!(r.frame(50).camera_distance, 3.0);
        r.frame_with(50, press());
        let f = r.frame(50);
        assert_eq!(f.camera_type, CameraType::ThirdPersonFront);
        assert!(f.own.is_some());
        // Two presses in one frame: round to the back again.
        r.frame_with(
            50,
            FrameInput {
                perspective_clicks: 2,
                ..FrameInput::default()
            },
        );
        let f = r.frame(50);
        assert_eq!(f.camera_type, CameraType::ThirdPersonBack);
        // A spectated entity is the camera's: the player isn't drawn, the creeper is,
        // from its own default distance.
        r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
            entity_id: 900,
            uuid: 900,
            entity_type: EntityType::from_name("minecraft:creeper").unwrap().id() as i32,
            position: [8.5, 1.0, 10.5],
            movement: [0.0; 3],
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data: 0,
        })));
        r.packet(play::Clientbound::SetCamera { camera_id: 900 });
        let f = r.frame(50);
        assert_eq!(f.camera_entity, Some(900));
        assert!(f.own.is_none() && !f.camera_hides(900));
        assert_eq!(f.camera_distance, 4.0);
        // Back in the eyes (before them, then in them): hidden again, its effect on.
        r.frame_with(
            50,
            FrameInput {
                perspective_clicks: 2,
                ..FrameInput::default()
            },
        );
        let f = r.frame(50);
        assert_eq!(f.camera_type, CameraType::FirstPerson);
        assert!(f.camera_hides(900) && f.hud.first_person);
        assert_eq!(f.post_effects, ["minecraft:creeper"]);
        // Another session starts with the view the last one left.
        r.frame_with(
            50,
            FrameInput {
                perspective: Some(CameraType::ThirdPersonFront),
                ..FrameInput::default()
            },
        );
        assert_eq!(r.frame(50).camera_type, CameraType::ThirdPersonFront);
    }

    /// Each frame carries the entities as they last were in the tick before
    /// ([`Frame::others_tick`]): kept through what comes between two ticks, none after
    /// skipped ticks or another level.
    #[test]
    fn a_frame_has_the_tick_befores_entities() {
        use ruthenium_data::v26_3::registries::EntityType;
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        let add = |id: i32, name: &str| {
            play::Clientbound::AddEntity(Box::new(play::AddEntity {
                entity_id: id,
                uuid: id as u128,
                entity_type: EntityType::from_name(name).unwrap().id() as i32,
                position: [8.5, 1.0, 10.5],
                movement: [0.0; 3],
                x_rot: 0,
                y_rot: 0,
                y_head_rot: 0,
                data: 0,
            }))
        };
        r.packet(add(900, "minecraft:zombie"));
        let first = r.frame(50);
        let second = r.frame(50);
        let before = second.entities_before.as_ref().expect("the first tick's");
        assert!(Arc::ptr_eq(before, &first.entities));
        // Between two ticks, a packet that changes no entity leaves the list as it is.
        r.packet(play::Clientbound::SystemChat {
            content: Tag::String("hello".into()),
            overlay: false,
        });
        let same = r.frame(5);
        assert_eq!(same.hud.texts.chat.len(), 1);
        assert!(Arc::ptr_eq(&same.entities, &second.entities));
        // With others this tick's list is another, the one before stays.
        r.packet(add(901, "minecraft:item_display"));
        r.packet(add(902, "minecraft:text_display"));
        r.packet(play::Clientbound::SetPassengers {
            vehicle: 901,
            passengers: vec![902],
        });
        let me = second.player.entity_id;
        r.packet(play::Clientbound::SetPassengers {
            vehicle: me,
            passengers: vec![901],
        });
        let between = r.frame(5);
        assert_eq!((between.ticks, between.entities.len()), (second.ticks, 3));
        assert!(Arc::ptr_eq(
            between.entities_before.as_ref().unwrap(),
            &first.entities
        ));
        // What rides the player, and what rides that.
        assert_eq!(between.riders, [901, 902]);
        // The next tick's is what was last published before it.
        let third = r.frame(40);
        assert!(Arc::ptr_eq(
            third.entities_before.as_ref().unwrap(),
            &between.entities
        ));
        // Two ticks at once: their ends do not meet.
        assert!(r.frame(100).entities_before.is_none());
        assert!(r.frame(50).entities_before.is_some());
    }

    /// In powder snow the client counts the ticks frozen up itself, one a tick, to 140
    /// (`InsideBlockEffectType.FREEZE`), until leather worn keeps the cold out
    /// (`canFreeze`, the server's `#freeze_immune_wearables`); the frame's HUD takes the
    /// share frozen. What is worn in its own slot names its camera overlay: a carved
    /// pumpkin's blur on the head, nothing from the hand.
    #[test]
    fn powder_snow_freezes_and_a_pumpkin_lays_its_blur_over_the_view() {
        use ruthenium_data::v26_3::registries::{Block, Item};
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        let mut f = r.frame(50);
        for _ in 0..80 {
            f = r.frame(50);
        }
        assert!(f.player.on_ground);
        let feet = f.player.position.map(|c| c.floor() as i32);
        let ticks_frozen = |r: &Rig| r.game.world.as_ref().unwrap().player.data.ticks_frozen;
        assert_eq!(ticks_frozen(&r), 0);
        r.packet(play::Clientbound::BlockUpdate {
            pos: feet,
            state: Block::PowderSnow.default_state().id(),
        });
        r.frame(50);
        let start_at = ticks_frozen(&r);
        assert!(start_at > 0);
        for n in 1..=5 {
            f = r.frame(50);
            assert_eq!(ticks_frozen(&r), start_at + n);
        }
        assert_eq!(f.hud.frozen, (start_at + 5) as f32 / 140.0);
        for _ in 0..200 {
            r.frame(50);
        }
        assert_eq!(ticks_frozen(&r), 140, "no more than it takes to freeze");
        // A pumpkin in the hand lays nothing over the view; on the head, its blur.
        let stack = |name: &str| ruthenium_protocol::item::ItemStack {
            item: Item::from_name(name).unwrap().id() as i32,
            count: 1,
            ..Default::default()
        };
        r.packet(play::Clientbound::SetPlayerInventory {
            slot: 0,
            item: stack("minecraft:carved_pumpkin"),
        });
        assert!(r.frame(50).hud.camera_overlays.is_empty());
        r.packet(play::Clientbound::SetPlayerInventory {
            slot: 39,
            item: stack("minecraft:carved_pumpkin"),
        });
        assert_eq!(
            r.frame(50).hud.camera_overlays,
            [Arc::<str>::from("minecraft:misc/pumpkinblur")]
        );
        // Leather on the head keeps the cold out, once the server's tag says so.
        r.game.world.as_mut().unwrap().player.data.ticks_frozen = 0;
        r.packet(play::Clientbound::SetPlayerInventory {
            slot: 39,
            item: stack("minecraft:leather_helmet"),
        });
        r.frame(50);
        assert_eq!(ticks_frozen(&r), 1, "not without the tag");
        r.packet(play::Clientbound::UpdateTags(vec![RegistryTags {
            registry: "minecraft:item".into(),
            tags: vec![(
                "minecraft:freeze_immune_wearables".into(),
                vec![Item::from_name("minecraft:leather_helmet").unwrap().id() as i32],
            )],
        }]));
        for _ in 0..5 {
            r.frame(50);
        }
        assert_eq!(ticks_frozen(&r), 1);
    }

    /// The player burns from the tick it is in fire or lava, not once the server says so
    /// (`BaseFireBlock.fireIgnite` on the client), also in creative; water, a full cauldron
    /// and rain put it out, and only what puts out last counts.
    #[test]
    fn the_player_burns_at_once_in_what_sets_it_alight() {
        use ruthenium_data::v26_3::registries::Block;
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        let mut f = r.frame(50);
        for _ in 0..80 {
            f = r.frame(50);
        }
        assert!(f.player.on_ground);
        let feet = f.player.position.map(|c| c.floor() as i32);
        let head = [feet[0], feet[1] + 1, feet[2]];
        let mut burns = |blocks: [Block; 2], ticks: usize| {
            for (pos, block) in [feet, head].into_iter().zip(blocks) {
                let state = block.default_state().id();
                r.packet(play::Clientbound::BlockUpdate { pos, state });
            }
            for _ in 1..ticks {
                r.frame(50);
            }
            let f = r.frame(50);
            let p = &r.game.world.as_ref().unwrap().player;
            assert_eq!(p.data.flags & crate::player::flag::ON_FIRE, 0);
            assert_eq!(p.shown_flags() & 1 != 0, p.is_on_fire());
            assert_eq!(f.player.first_person.on_fire, p.is_on_fire());
            p.is_on_fire()
        };
        assert!(!burns([Block::Air, Block::Air], 1));
        assert!(burns([Block::Fire, Block::Air], 1));
        assert!(burns([Block::Fire, Block::Air], 30));
        assert!(!burns([Block::Air, Block::Air], 1));
        assert!(burns([Block::SoulFire, Block::Air], 1));
        assert!(burns([Block::Lava, Block::Air], 1));
        assert!(!burns([Block::Water, Block::Air], 1));
        assert!(!burns([Block::PowderSnow, Block::Air], 1));
        assert!(!burns([Block::Fire, Block::Water], 1));
        assert!(burns([Block::LavaCauldron, Block::Air], 1));
        assert!(!burns([Block::WaterCauldron, Block::Fire], 1));
        assert!(burns([Block::Cauldron, Block::Fire], 1));
        assert!(!burns([Block::Air, Block::Air], 3));
        // One of no burning time never does.
        let burning = |r: &mut Rig, time| {
            let p = &mut r.game.world.as_mut().unwrap().player;
            p.attributes.burning_time.base = time;
        };
        r.packet(play::Clientbound::BlockUpdate {
            pos: feet,
            state: Block::Fire.default_state().id(),
        });
        let lit = |r: &mut Rig| {
            r.frame(50);
            r.game.world.as_ref().unwrap().player.is_on_fire()
        };
        assert!(lit(&mut r));
        burning(&mut r, 0.0);
        assert!(!lit(&mut r));
        burning(&mut r, 1.0);
        for (game_type, burns) in [(1, true), (3, false), (0, true)] {
            let p = &mut r.game.world.as_mut().unwrap().player;
            p.set_game_type(game_type);
            p.spectator = game_type == play::SPECTATOR;
            assert_eq!(lit(&mut r), burns, "game type {game_type}");
        }
        // Rain puts it out (`isInRain`).
        let mut rain = |rain| {
            let w = r.game.world.as_mut().unwrap();
            (w.level.weather.possible, w.level.weather.rain) = (true, rain);
            lit(&mut r)
        };
        assert!(!rain(1.0));
        assert!(rain(0.0));
    }

    /// A spyglass narrows the view only from the eyes
    /// (`AbstractClientPlayer.getFieldOfViewModifier`'s `firstPerson`).
    #[test]
    fn f5_keeps_a_spyglass_from_narrowing_the_view() {
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        let spyglass = ruthenium_data::v26_3::registries::Item::from_name("minecraft:spyglass")
            .unwrap()
            .id() as i32;
        r.packet(play::Clientbound::SetPlayerInventory {
            slot: 0,
            item: ruthenium_protocol::item::ItemStack {
                item: spyglass,
                count: 1,
                ..Default::default()
            },
        });
        let hold = |use_clicks, perspective_clicks| FrameInput {
            use_down: true,
            use_clicks,
            perspective_clicks,
            ..FrameInput::default()
        };
        let mut f = r.frame_with(50, hold(1, 0));
        for _ in 0..10 {
            f = r.frame_with(50, hold(0, 0));
        }
        assert!(f.player.first_person.scoping);
        assert!(f.player.fov.now < 0.2, "{}", f.player.fov.now);
        f = r.frame_with(50, hold(0, 1));
        for _ in 0..30 {
            f = r.frame_with(50, hold(0, 0));
        }
        assert!(f.player.first_person.scoping);
        assert!(
            (f.player.fov.now - 1.0).abs() < 1e-3,
            "{}",
            f.player.fov.now
        );
    }

    /// What the player uses is heard by it at once, for the server sends those sounds to
    /// the others only: a spyglass, a goat horn (by the instruments the server listed),
    /// and wax, whose particles come with it.
    #[test]
    fn the_players_own_uses_are_heard_and_seen() {
        use ruthenium_data::v26_3::registries::DataComponentType as Kind;
        use ruthenium_protocol::item::{Component, ComponentPatch, Holder, ItemStack};
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        r.game.configured.registries.push((
            "minecraft:instrument".into(),
            vec![
                entry("minecraft:admire_goat_horn", None),
                entry("minecraft:call_goat_horn", None),
            ],
        ));
        r.game.configure_enchantments();
        let give = |r: &mut Rig, name: &str, added| {
            r.packet(play::Clientbound::SetPlayerInventory {
                slot: 0,
                item: ItemStack {
                    item: ruthenium_data::v26_3::registries::Item::from_name(name)
                        .unwrap()
                        .id() as i32,
                    count: 1,
                    patch: ComponentPatch {
                        added,
                        ..Default::default()
                    },
                },
            });
        };
        let click = |r: &mut Rig, use_down| {
            r.game.sounds.local_played.clear();
            r.frame_with(
                50,
                FrameInput {
                    use_down,
                    use_clicks: u32::from(use_down),
                    ..FrameInput::default()
                },
            );
            let mut played = std::mem::take(&mut r.game.sounds.local_played);
            played.retain(|e| e.starts_with("minecraft:item."));
            played
        };
        give(&mut r, "minecraft:spyglass", Vec::new());
        assert_eq!(click(&mut r, true), ["minecraft:item.spyglass.use"]);
        assert_eq!(click(&mut r, false), ["minecraft:item.spyglass.stop_using"]);
        for _ in 0..5 {
            click(&mut r, false);
        }
        let call = Component::Instrument(Holder::Id(1));
        give(
            &mut r,
            "minecraft:goat_horn",
            vec![(Kind::Instrument.id() as i32, call)],
        );
        assert_eq!(click(&mut r, true), ["minecraft:item.goat_horn.sound.5"]);
        let p = &r.game.world.as_ref().unwrap().player;
        assert!(p.is_using_item());
        assert!(p.cooldowns.is_on_cooldown(p.hand(Hand::Main)));
        for _ in 0..5 {
            click(&mut r, false);
        }
        // Copper where the player looks, two blocks to the south.
        r.packet(play::Clientbound::BlockUpdate {
            pos: [8, 1, 10],
            state: crate::block::state::default_of("minecraft:copper_block"),
        });
        give(&mut r, "minecraft:honeycomb", Vec::new());
        let seen = |r: &Rig| {
            let c = r.game.particles.engine.counts();
            c.0 + c.1
        };
        let before = seen(&r);
        assert_eq!(click(&mut r, true), ["minecraft:item.honeycomb.wax_on"]);
        assert!(seen(&r) > before);
    }

    /// `PlayerState::sight` is the player's effects as the frame has them, and a
    /// spectated entity's effects are published beside them for the camera.
    #[test]
    fn the_players_sight_and_a_spectated_entitys_are_published() {
        use crate::effect::{Blend, Sight};
        use ruthenium_data::v26_3::registries::{EntityType, MobEffect};
        use ruthenium_protocol::packets::play::EFFECT_BLEND;
        let mut r = rig(None);
        r.packet(login());
        let f = r.frame(50);
        assert_eq!((f.player.sight, f.camera_sight), (Sight::default(), None));
        let effect =
            |entity_id, effect: MobEffect, duration, flags| play::Clientbound::UpdateMobEffect {
                entity_id,
                effect: effect.id() as i32,
                amplifier: 0,
                duration,
                flags,
            };
        let whole = Some(Blend {
            previous: 1.0,
            factor: 1.0,
        });
        r.packet(effect(7, MobEffect::Blindness, 100, 0));
        r.packet(effect(7, MobEffect::Darkness, -1, 0));
        r.packet(effect(7, MobEffect::NightVision, -1, 0));
        r.packet(effect(7, MobEffect::ConduitPower, 300, 0));
        let s = r.frame(50).player.sight;
        assert!(s.blindness.is_some());
        assert_eq!((s.darkness, s.night_vision), (whole, Some(-1)));
        assert!(s.conduit_power);
        r.packet(play::Clientbound::RemoveMobEffect {
            entity_id: 7,
            effect: MobEffect::Blindness.id() as i32,
        });
        let own = r.frame(50).player.sight;
        assert_eq!(own.blindness, None);
        // (With the prepared game: entities of a type.)
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        let own = r.frame(50).player.sight;
        // An entity's effects before it is there are not kept.
        r.packet(effect(900, MobEffect::Blindness, -1, 0));
        r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
            entity_id: 900,
            uuid: 900,
            entity_type: EntityType::from_name("minecraft:creeper").unwrap().id() as i32,
            position: [8.5, 1.0, 10.5],
            movement: [0.0; 3],
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data: 0,
        })));
        r.packet(play::Clientbound::SetCamera { camera_id: 900 });
        let f = r.frame(50);
        assert_eq!(f.camera_entity, Some(900));
        assert_eq!(f.camera_sight, Some(Sight::default()));
        // Its Darkness eases in a 22nd a tick, as the player's would; the player's
        // own sight stays.
        r.packet(effect(900, MobEffect::Darkness, 100, EFFECT_BLEND));
        let first = r.frame(50).camera_sight.unwrap().darkness.unwrap();
        let next = r.frame(50);
        let second = next.camera_sight.unwrap().darkness.unwrap();
        assert!(
            first.factor > 0.0 && second.factor > first.factor,
            "{first:?} {second:?}"
        );
        assert_eq!(second.previous, first.factor);
        assert_eq!(next.player.sight, own);
        r.packet(play::Clientbound::RemoveMobEffect {
            entity_id: 900,
            effect: MobEffect::Darkness.id() as i32,
        });
        assert_eq!(r.frame(50).camera_sight, Some(Sight::default()));
        // Back in the player's eyes: its own.
        r.packet(effect(900, MobEffect::Blindness, -1, 0));
        r.packet(play::Clientbound::SetCamera { camera_id: 7 });
        assert_eq!(r.frame(50).camera_sight, None);
    }

    /// A lightning bolt's tick flashes the sky for two of the level's ticks (one is
    /// counted off by the time the frame is published) and it is drawn until it leaves
    /// by itself; a storm the server has, drawn clear by the Weather Changer, does not
    /// flash, and drawn as a storm again it does.
    #[test]
    fn lightning_flashes_the_sky_as_the_weather_drawn_lets_it() {
        use crate::entity::lightning::{Bolt, bolt_seed};
        use ruthenium_data::v26_3::registries::EntityType;
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        let bolt = |id: i32| {
            play::Clientbound::AddEntity(Box::new(play::AddEntity {
                entity_id: id,
                uuid: id as u128,
                entity_type: EntityType::from_name("minecraft:lightning_bolt")
                    .unwrap()
                    .id() as i32,
                position: [8.5, 1.0, 10.5],
                movement: [0.0; 3],
                x_rot: 0,
                y_rot: 0,
                y_head_rot: 0,
                data: 0,
            }))
        };
        // What the bolt does from its seed, with the level counting the flash down:
        // per tick the flash published and whether the bolt is still there.
        let expected = |id: i32, shown: bool| {
            let mut b = Bolt::new(bolt_seed(id as u128, id));
            let (mut time, mut out) = (0, Vec::new());
            loop {
                let t = b.tick(false, false, [0.0; 3], [0.0; 3]);
                if t.flash {
                    time = 2;
                }
                time = (time - 1).max(0);
                out.push((if shown { time } else { 0 }, !t.discard));
                if t.discard {
                    return out;
                }
            }
        };
        let run = |r: &mut Rig, id: i32, shown: bool| {
            r.packet(bolt(id));
            let want = expected(id, shown);
            let got: Vec<(i32, bool)> = (want.iter())
                .map(|_| {
                    let f = r.frame(50);
                    (f.sky_flash, !f.bolts.is_empty())
                })
                .collect();
            assert_eq!(got, want, "bolt {id}");
            assert_eq!((r.frame(50).sky_flash, r.frame(50).bolts.len()), (0, 0));
        };
        run(&mut r, 900, true);
        assert!(expected(900, true).iter().filter(|w| w.0 > 0).count() >= 2);
        // The server's storm, drawn clear: the bolt is there, the sky does not flash.
        r.packet(play::Clientbound::GameEvent {
            event: crate::weather::RAIN_LEVEL_CHANGE,
            param: 1.0,
        });
        r.packet(play::Clientbound::GameEvent {
            event: crate::weather::THUNDER_LEVEL_CHANGE,
            param: 1.0,
        });
        let goal = |levels: [f32; 2]| FrameInput {
            weather_goal: Some(Some(levels)),
            ..FrameInput::default()
        };
        r.frame_with(50, goal([0.0, 0.0]));
        for _ in 0..10 {
            r.frame(50);
        }
        run(&mut r, 901, false);
        // Drawn as a storm again (faded back in): it flashes.
        r.frame_with(50, goal([1.0, 1.0]));
        for _ in 0..100 {
            r.frame(50);
        }
        run(&mut r, 902, true);
    }

    #[test]
    fn end_flash_ticks_sounds_and_publishes_with_boss_world_fog() {
        let mut r = rig(None);
        // Add an End dimension type with skybox="end" and default_clock="minecraft:the_end".
        let mut end_dim = Compound::new();
        end_dim.put("min_y", Tag::Int(0));
        end_dim.put("height", Tag::Int(256));
        end_dim.put("has_skylight", Tag::Byte(0));
        end_dim.put("has_ceiling", Tag::Byte(0));
        end_dim.put("ambient_light", Tag::Float(0.25));
        end_dim.put("skybox", Tag::String("end".into()));
        end_dim.put("default_clock", Tag::String("minecraft:the_end".into()));
        r.game.configured.registries[0]
            .1
            .push(entry("minecraft:the_end", Some(Tag::Compound(end_dim))));
        // In the overworld: no End flash state.
        r.packet(login());
        assert_eq!(r.frame(50).end_flash, None);
        assert!(!r.frame(50).boss_world_fog);

        // Respawn into the End (dimension_type id 2, world clock id 1 is minecraft:the_end).
        r.packet(play::Clientbound::Respawn {
            spawn: Box::new(spawn(2, "minecraft:the_end")),
            data_to_keep: 0,
        });
        // Advance the End's default clock into interval 1 where a flash occurs.
        r.packet(play::Clientbound::SetTime {
            game_time: 600,
            clocks: vec![(
                1,
                ClockState {
                    total_ticks: 600,
                    partial_tick: 0.0,
                    rate: 1.0,
                },
            )],
        });
        let mut saw_positive = false;
        for _ in 0..400 {
            let f = r.frame(50);
            let ef = f.end_flash.expect("End dimension publishes end_flash");
            if ef.intensity > 0.0 {
                saw_positive = true;
                break;
            }
        }
        assert!(saw_positive, "End flash should brighten during interval 1");
        assert!(
            r.game
                .sounds
                .local_played
                .iter()
                .any(|s| s == crate::weather::END_FLASH_SOUND),
            "expected End flash sound to be scheduled: {:?}",
            r.game.sounds.local_played
        );
        // Boss bar with create_world_fog flag (bit 2 = 4) sets `frame.boss_world_fog`.
        r.packet(play::Clientbound::BossEvent {
            id: 77,
            event: play::BossEvent::Add {
                name: Tag::String("Dragon".into()),
                progress: 1.0,
                color: 0,
                overlay: 0,
                flags: 4,
            },
        });
        assert!(r.frame(50).boss_world_fog);
        r.packet(play::Clientbound::BossEvent {
            id: 77,
            event: play::BossEvent::Remove,
        });
        assert!(!r.frame(50).boss_world_fog);
    }

    #[test]
    fn post_effects_the_camera_and_outlines_are_published() {
        use ruthenium_data::v26_3::registries::EntityType;
        let mut r = rig(None);
        r.packet(login());
        assert!(r.frame(50).post_effects.is_empty());
        let ids = ["minecraft:invert", "pack:glow"].map(String::from).to_vec();
        r.packet(play::Clientbound::PostEffects(ids.clone()));
        assert_eq!(r.frame(50).post_effects, ids);
        // Nothing there with that id: the camera stays the player's.
        r.packet(play::Clientbound::SetCamera { camera_id: 900 });
        let f = r.frame(50);
        assert_eq!((f.camera_entity, f.post_effects.len()), (None, 2));
        r.packet(play::Clientbound::Respawn {
            spawn: Box::new(spawn(0, "minecraft:overworld")),
            data_to_keep: 0,
        });
        assert!(r.frame(50).post_effects.is_empty());

        // (With the prepared game: entities of a type.)
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        r.packet(play::Clientbound::PostEffects(vec![
            "minecraft:blur".into(),
        ]));
        r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
            entity_id: 900,
            uuid: 900,
            entity_type: EntityType::from_name("minecraft:creeper").unwrap().id() as i32,
            position: [8.5, 1.0, 10.5],
            movement: [0.0; 3],
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data: 0,
        })));
        r.packet(play::Clientbound::SetCamera { camera_id: 900 });
        let f = r.frame(50);
        assert_eq!(f.camera_entity, Some(900));
        assert_eq!(f.post_effects, ["minecraft:blur", "minecraft:creeper"]);
        let creeper = f.entities.iter().find(|e| e.id == 900).unwrap();
        assert_eq!(creeper.outline, None);
        let toggle = FrameInput {
            spectator_effect_toggles: 1,
            ..FrameInput::default()
        };
        r.frame_with(50, toggle);
        assert_eq!(r.frame(50).post_effects, ["minecraft:blur"]);
        r.frame_with(
            50,
            FrameInput {
                spectator_effect_toggles: 1,
                ..FrameInput::default()
            },
        );
        assert_eq!(
            r.frame(50).post_effects.last().unwrap(),
            "minecraft:creeper"
        );
        // Glowing: white without a team, then the team's gold (`ChatFormatting` 6).
        r.packet(play::Clientbound::SetEntityData {
            entity_id: 900,
            values: vec![(0, play::DataValue::Byte(0x40))],
            complete: false,
        });
        assert_eq!(
            r.frame(50)
                .entities
                .iter()
                .find(|e| e.id == 900)
                .unwrap()
                .outline,
            Some(0xFF_FFFF)
        );
        // (Not a player: its UUID is its scoreboard name.)
        let member = crate::entity::uuid_string(900);
        let empty = || Tag::String(String::new());
        let parameters = play::TeamParameters {
            display_name: empty(),
            prefix: empty(),
            suffix: empty(),
            name_tag_visibility: 0,
            collision_rule: 0,
            color: Some(6),
            options: 0,
        };
        r.packet(play::Clientbound::SetPlayerTeam {
            name: "gold".into(),
            method: 0,
            parameters: Some(parameters),
            players: vec![member],
        });
        assert_eq!(
            r.frame(50)
                .entities
                .iter()
                .find(|e| e.id == 900)
                .unwrap()
                .outline,
            Some(0xFFAA00)
        );
        // A spectator holding Highlight Players sees the other players outlined, white
        // without a team (`Minecraft.shouldEntityAppearGlowing`); no one else does.
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: play::PLAYER_INFO_ADD,
            entries: vec![play::PlayerInfoEntry {
                uuid: 901,
                name: Some("Other".into()),
                ..Default::default()
            }],
        });
        r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
            entity_id: 901,
            uuid: 901,
            entity_type: EntityType::from_name("minecraft:player").unwrap().id() as i32,
            position: [10.5, 1.0, 10.5],
            movement: [0.0; 3],
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data: 0,
        })));
        let held = || FrameInput {
            spectator_outlines: true,
            ..FrameInput::default()
        };
        let outline = |f: &Frame| f.entities.iter().find(|e| e.id == 901).map(|e| e.outline);
        assert_eq!(outline(&r.frame_with(50, held())), Some(None));
        let uuid = r.game.uuid;
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: play::PLAYER_INFO_ADD | play::PLAYER_INFO_GAME_MODE,
            entries: vec![play::PlayerInfoEntry {
                uuid,
                name: Some("Me".into()),
                game_mode: Some(play::SPECTATOR),
                ..Default::default()
            }],
        });
        assert_eq!(outline(&r.frame_with(50, held())), Some(Some(0xFF_FFFF)));
        assert_eq!(outline(&r.frame(50)), Some(None));
        // Back to the player: no camera entity, no creeper's effect.
        r.packet(play::Clientbound::SetCamera { camera_id: 7 });
        let f = r.frame(50);
        assert_eq!((f.camera_entity, f.post_effects.len()), (None, 1));
    }

    /// The configuration phase has no player: post effects there end the connection, as
    /// vanilla's listener throws.
    #[test]
    fn post_effects_while_configuring_end_the_connection() {
        let mut r = rig(None);
        let p = ruthenium_protocol::packets::configuration::Clientbound::PostEffects(Vec::new());
        assert!(r.game.configuration(p).is_err());
    }

    #[test]
    fn getting_on_something_says_how_to_get_off() {
        use ruthenium_data::v26_3::registries::EntityType;
        // (With the prepared game: what can be got on is its.)
        let Some(physics) = physics() else {
            return;
        };
        let mut r = rig(Some(physics));
        r.packet(login());
        r.frame(50);
        let own = r.game.world.as_ref().unwrap().player.entity_id;
        for (entity_id, name) in [(900, "minecraft:oak_boat"), (901, "minecraft:cushion")] {
            r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
                entity_id,
                uuid: entity_id as u128,
                entity_type: EntityType::from_name(name).unwrap().id() as i32,
                position: [0.0, 10.0, 0.0],
                movement: [0.0; 3],
                x_rot: 0,
                y_rot: 0,
                y_head_rot: 0,
                data: 0,
            })));
        }
        let mut sit = |vehicle: i32, passengers: &[i32]| {
            r.packet(play::Clientbound::SetPassengers {
                vehicle,
                passengers: passengers.to_vec(),
            });
            let overlay = r.frame(50).hud.texts.overlay.clone()?;
            let c = overlay.text.as_compound()?;
            let key = c.string("translate")?.to_owned();
            let with = c.list("with")[0]
                .as_compound()?
                .string("keybind")?
                .to_owned();
            Some((key, with, overlay.time))
        };
        // What is not there is not got on, and others' getting on says nothing.
        assert_eq!(sit(77, &[own]), None);
        assert_eq!(sit(900, &[5]), None);
        let (key, with, time) = sit(900, &[own]).unwrap();
        assert_eq!(
            (key.as_str(), with.as_str()),
            ("mount.onboard", "key.sneak")
        );
        // Another getting on too says it no second time.
        for n in 1..4 {
            assert_eq!(sit(900, &[own, 5]).unwrap().2, time - n);
        }
        sit(900, &[]);
        assert_eq!(sit(901, &[own]).unwrap().0, "mount.sit");
    }

    /// The cracks of the block the player breaks reach the frame as the breaking tells
    /// them, and a teleport, which stops the breaking, takes them away in its frame.
    #[test]
    fn the_players_cracks_reach_the_frame() {
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        // In survival, looking down at the stone under its feet.
        r.packet(play::Clientbound::GameEvent {
            event: GAME_EVENT_CHANGE_GAME_MODE,
            param: 0.0,
        });
        let at = |id| {
            play::Clientbound::PlayerPosition(play::PlayerPosition {
                id,
                position: [8.5, 0.0, 8.5],
                delta: [0.0; 3],
                y_rot: 0.0,
                x_rot: 90.0,
                relatives: 0,
            })
        };
        r.packet(at(2));
        for _ in 0..5 {
            r.frame(50);
        }
        let held = |clicks| FrameInput {
            attack_down: true,
            attack_clicks: clicks,
            ..FrameInput::default()
        };
        let f = r.frame_with(50, held(1));
        assert_eq!(f.breaking, [([8, -1, 8], 0)]);
        let f = r.frame_with(50, held(0));
        assert_eq!(f.breaking, [([8, -1, 8], 0)]);
        // The teleport, handled in a frame without a tick.
        r.packet(at(3));
        let f = r.frame_with(0, FrameInput::default());
        assert!(f.breaking.is_empty(), "{:?}", f.breaking);
    }

    /// The drop key takes from the selected slot and sends the drop (the whole stack
    /// with Ctrl held), the pick block key sends the block under the crosshair (with
    /// its data with Ctrl held), and a screen the inventory key opens first in the
    /// tick lets go of both keys' presses (`KeyMapping.releaseAll`).
    #[test]
    fn the_drop_and_pick_block_keys_reach_the_server() {
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        // In survival, looking down at the stone under its feet.
        r.packet(play::Clientbound::GameEvent {
            event: GAME_EVENT_CHANGE_GAME_MODE,
            param: 0.0,
        });
        r.packet(play::Clientbound::PlayerPosition(play::PlayerPosition {
            id: 2,
            position: [8.5, 0.0, 8.5],
            delta: [0.0; 3],
            y_rot: 0.0,
            x_rot: 90.0,
            relatives: 0,
        }));
        for _ in 0..5 {
            r.frame(50);
        }
        let dirt = ruthenium_data::v26_3::registries::Item::from_name("minecraft:dirt")
            .unwrap()
            .id() as i32;
        r.game.world.as_mut().unwrap().player.inventory.set(
            0,
            crate::item::Stack {
                identity: 1,
                item: dirt,
                count: 5,
                ..crate::item::Stack::empty()
            },
        );
        let packets = |r: &mut Rig| -> Vec<Vec<u8>> {
            r.remote
                .sent()
                .into_iter()
                .filter_map(|s| match s {
                    Sent::Packet(p) => Some(p),
                    _ => None,
                })
                .collect()
        };
        r.remote.sent();
        let drop_one = play::player_action(play::ACTION_DROP_ITEM, [0; 3], play::DOWN, 0);
        let drop_all = play::player_action(play::ACTION_DROP_ALL_ITEMS, [0; 3], play::DOWN, 0);
        let count = |r: &Rig| r.game.world.as_ref().unwrap().player.inventory.items[0].count;
        r.frame_with(
            50,
            FrameInput {
                drop_clicks: 1,
                ..FrameInput::default()
            },
        );
        let sent = packets(&mut r);
        assert!(sent.contains(&drop_one), "{sent:02x?}");
        assert_eq!(count(&r), 4);
        r.frame_with(
            50,
            FrameInput {
                drop_clicks: 1,
                control_down: true,
                ..FrameInput::default()
            },
        );
        let sent = packets(&mut r);
        assert!(sent.contains(&drop_all) && !sent.contains(&drop_one));
        assert_eq!(count(&r), 0);
        r.frame_with(
            50,
            FrameInput {
                pick_clicks: 1,
                control_down: true,
                ..FrameInput::default()
            },
        );
        let sent = packets(&mut r);
        assert!(sent.contains(&play::pick_item_from_block([8, -1, 8], true)));
        r.frame_with(
            50,
            FrameInput {
                inventory_clicks: 1,
                drop_clicks: 1,
                pick_clicks: 1,
                ..FrameInput::default()
            },
        );
        let sent = packets(&mut r);
        assert!(!sent.contains(&drop_one) && !sent.contains(&drop_all));
        let pick = play::pick_item_from_block([8, -1, 8], false);
        assert!(!sent.contains(&pick), "{sent:02x?}");
    }

    /// A spectator's hotbar keys, Select On Hotbar and the wheel work the spectator menu
    /// (`Minecraft.handleKeybinds`, `MouseHandler.onScroll`): to the players' page, a
    /// player chosen, then a teleport to them; the menu in the frame while it is open.
    /// Not a spectator, the keys pick a slot and the middle button only picks.
    #[test]
    fn a_spectators_keys_work_the_menu_and_teleport() {
        use ruthenium_data::v26_3::packets::play as pl;
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        let teleports = |r: &mut Rig| -> Vec<Vec<u8>> {
            r.remote
                .sent()
                .into_iter()
                .filter_map(|s| match s {
                    Sent::Packet(p) if p[0] == pl::Serverbound::TeleportToEntity.id() as u8 => {
                        Some(p)
                    }
                    _ => None,
                })
                .collect()
        };
        // Two others listed: one in survival, one spectating (left out).
        const LISTED: u8 = 1 << 3;
        let uuid = r.game.uuid;
        let entry = |uuid, name: &str, game_mode| play::PlayerInfoEntry {
            uuid,
            name: Some(name.into()),
            game_mode: Some(game_mode),
            listed: Some(true),
            ..Default::default()
        };
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: play::PLAYER_INFO_ADD | play::PLAYER_INFO_GAME_MODE | LISTED,
            entries: vec![
                entry(uuid, "Me", play::SURVIVAL),
                entry(0x51, "Alex", play::SURVIVAL),
                entry(0x52, "Ghost", play::SPECTATOR),
            ],
        });
        // And one the list doesn't show (left out too).
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: play::PLAYER_INFO_ADD | play::PLAYER_INFO_GAME_MODE | LISTED,
            entries: vec![play::PlayerInfoEntry {
                listed: Some(false),
                ..entry(0x50, "Hidden", play::SURVIVAL)
            }],
        });
        let keys = |slot: Option<usize>, action: u32| {
            let mut hotbar_clicks = [0; 9];
            if let Some(slot) = slot {
                hotbar_clicks[slot] = 1;
            }
            FrameInput {
                hotbar_clicks,
                spectator_hotbar_clicks: action,
                ..FrameInput::default()
            }
        };
        // In survival: a hotbar key picks its slot; Select On Hotbar's press waits, as
        // vanilla's `clickCount` does until a screen lets go of the keys.
        r.frame_with(50, keys(Some(4), 1));
        let f = r.frame(50);
        assert_eq!(f.player.selected_slot, 4);
        assert!(f.hud.spectator_menu.is_none());
        assert_eq!(r.game.use_keys.spectator_hotbar_clicks, 1);
        r.packet(play::Clientbound::GameEvent {
            event: GAME_EVENT_CHANGE_GAME_MODE,
            param: 3.0,
        });
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: play::PLAYER_INFO_GAME_MODE,
            entries: vec![entry(uuid, "Me", play::SPECTATOR)],
        });
        // A spectator now, the waiting press opens the menu; its close item (the ninth
        // key, chosen then used) shuts it.
        assert!(r.frame(50).hud.spectator_menu.is_some());
        r.frame_with(50, keys(Some(8), 0));
        r.frame_with(50, keys(Some(8), 0));
        assert!(r.frame(50).hud.spectator_menu.is_none());
        // The wheel with the menu closed changes the flying speed by its vertical
        // notches, a hundred and twentieth of a block a notch, at most 0.2.
        let speed = |r: &Rig| r.game.world.as_ref().unwrap().player.abilities.flying_speed;
        let before = speed(&r);
        r.frame_with(
            50,
            FrameInput {
                scrolls: vec![1, -1, 2],
                scroll_ys: vec![1, 0, 2],
                ..FrameInput::default()
            },
        );
        assert_eq!(speed(&r), before + 0.005 + 0.01);
        for _ in 0..50 {
            r.game.take_input(&FrameInput {
                scrolls: vec![1],
                scroll_ys: vec![1],
                ..FrameInput::default()
            });
        }
        assert_eq!(speed(&r), 0.2);
        // Select On Hotbar (the middle button) opens it on the root page; the first
        // hotbar key opens the players' page, then picks Alex, then again takes us.
        r.frame_with(50, keys(None, 1));
        let f = r.frame(50);
        let menu = f.hud.spectator_menu.as_ref().expect("open");
        assert_eq!(menu.selected, -1);
        // (No teams: teleporting to one can't be chosen.)
        assert!(menu.line_shown && menu.slots[0].enabled && !menu.slots[1].enabled);
        assert_eq!(r.game.world.as_ref().unwrap().player.inventory.selected, 4);
        // (The first press chooses the item, the second uses it.)
        r.frame_with(50, keys(Some(0), 0));
        r.frame_with(50, keys(Some(0), 0));
        let f = r.frame(50);
        let menu = f.hud.spectator_menu.as_ref().unwrap();
        assert_eq!(menu.selected, -1);
        assert_eq!(
            menu.slots[0].icon,
            crate::spectator_menu::SpectatorIcon::Player(Arc::new(
                crate::avatar::SkinSource::Player {
                    id: 0x51,
                    textures: None
                }
            ),)
        );
        r.frame_with(50, keys(Some(0), 0));
        let f = r.frame(50);
        let menu = f.hud.spectator_menu.as_ref().unwrap();
        assert_eq!(menu.selected, 0);
        assert_eq!(*menu.line, Tag::String("Alex".into()));
        assert_eq!(
            menu.slots[1].icon,
            crate::spectator_menu::SpectatorIcon::Empty
        );
        assert!(teleports(&mut r).is_empty());
        r.frame_with(50, keys(None, 1));
        assert_eq!(teleports(&mut r), [play::teleport_to_entity(0x51)]);
        // The menu stays (`PlayerMenuItem.selectItem` only sends); its close item shuts
        // it.
        assert!(r.frame(50).hud.spectator_menu.is_some());
        r.frame_with(50, keys(Some(8), 0));
        r.frame_with(50, keys(Some(8), 0));
        assert!(r.frame(50).hud.spectator_menu.is_none());
        // Opened again, the wheel moves through what can be chosen.
        r.frame_with(50, keys(Some(3), 0));
        r.frame_with(
            50,
            FrameInput {
                scrolls: vec![-1],
                scroll_ys: vec![-1],
                ..FrameInput::default()
            },
        );
        let f = r.frame(50);
        assert_eq!(f.hud.spectator_menu.as_ref().unwrap().selected, 0);
        assert_eq!(speed(&r), 0.2);
        // Five seconds on it has faded, and the next frame closes it.
        // (Not while the HUD is hidden: vanilla draws no hotbar then.)
        let later = Instant::now() + Duration::from_secs(5);
        r.game.hud_hidden = true;
        r.game.spectator_frame(later);
        assert!(r.game.spectator.is_menu_active());
        r.game.hud_hidden = false;
        r.game.spectator_frame(later);
        assert!(!r.game.spectator.is_menu_active());
        // A screen letting go of the keys forgets the presses (`KeyMapping.releaseAll`).
        r.game.use_keys.spectator_hotbar_clicks = 2;
        r.game.release_all();
        assert_eq!(r.game.use_keys.spectator_hotbar_clicks, 0);
    }

    /// The server's particles are in the frame from the tick after their packet, stay
    /// as they are while the game is frozen, follow the Particles option and the
    /// switch, and go with the level; and the server is sent the same with them as
    /// without.
    #[test]
    fn particle_packets_reach_the_frame() {
        use ruthenium_data::v26_3::registries::ParticleType;
        use ruthenium_protocol::packets::ParticleStatus;
        use ruthenium_protocol::particle::{LevelParticles, Particle, Randomization};
        let glitter = |count| {
            play::Clientbound::LevelParticles(Box::new(LevelParticles {
                particle: Particle::simple(ParticleType::TotemOfUndying),
                override_limiter: false,
                always_show: false,
                position: [8.5, 3.0, 8.5],
                dist: [0.0; 3],
                max_speed: [0.0; 3],
                count,
                randomization: Randomization::Default,
            }))
        };
        let option = |status, on| FrameInput {
            particles: Some((status, on)),
            ..FrameInput::default()
        };
        // The same frames with the server's particles and without: what each frame
        // carries, and what was sent.
        let play = |with: bool| {
            let mut r = start(None);
            let mut frames = Vec::new();
            let send = |r: &mut Rig, count| {
                if with {
                    r.packet(glitter(count));
                }
            };
            frames.push(r.frame(50));
            send(&mut r, 5);
            frames.push(r.frame(0));
            frames.push(r.frame(50));
            frames.push(r.frame(50));
            r.packet(play::Clientbound::TickingState {
                tick_rate: 20.0,
                frozen: true,
            });
            send(&mut r, 3);
            frames.push(r.frame(50));
            frames.push(r.frame(50));
            r.packet(play::Clientbound::TickingState {
                tick_rate: 20.0,
                frozen: false,
            });
            frames.push(r.frame(50));
            r.frame_with(0, option(ParticleStatus::Minimal, true));
            send(&mut r, 5);
            frames.push(r.frame(50));
            frames.push(r.frame_with(0, option(ParticleStatus::All, false)));
            send(&mut r, 5);
            frames.push(r.frame(50));
            r.frame_with(0, option(ParticleStatus::All, true));
            send(&mut r, 5);
            frames.push(r.frame(50));
            r.packet(play::Clientbound::Respawn {
                spawn: Box::new(spawn(1, "minecraft:the_nether")),
                data_to_keep: 0,
            });
            frames.push(r.frame(50));
            (frames, r.remote.sent())
        };
        let (f, sent) = play(true);
        let count = |i: usize| f[i].particles.records.len();
        // Handled in a frame without a tick, they wait for one.
        assert_eq!([count(0), count(1), count(2)], [0, 0, 5]);
        assert_eq!(f[2].particles.records[0].position, [8.5, 3.0, 8.5]);
        // The next tick moves them: another snapshot.
        assert!(f[3].particles.sequence > f[2].particles.sequence);
        assert!(f[3].particles.records[0].position[1] < 3.0);
        assert_eq!(f[3].particles.records[0].old, [8.5, 3.0, 8.5]);
        // Frozen, nothing moves and nothing new is taken in: the frames share the
        // snapshot. Then the three that waited come.
        assert!(Arc::ptr_eq(&f[4].particles, &f[5].particles));
        assert_eq!([count(4), count(6)], [5, 8]);
        // Minimal: none of a packet's that doesn't say otherwise. Switched off, what
        // there is goes and nothing is made. On again; another level starts with none.
        assert_eq!(
            [count(7), count(8), count(9), count(10), count(11)],
            [8, 0, 0, 5, 0]
        );
        // Nothing the server is sent depends on any of it.
        let (plain, sent_plain) = play(false);
        assert!(plain.iter().all(|f| f.particles.records.is_empty()));
        assert!(!sent.is_empty());
        assert_eq!(sent, sent_plain);
    }

    /// An explosion's sound comes with its packet and no other; the server can leave it out.
    #[test]
    fn explosions_are_heard() {
        use ruthenium_data::v26_3::registries::{ParticleType, SoundEvent};
        let mut r = start(None);
        r.frame(50);
        let mut played = |play_sound, sound| {
            r.game.sounds.local_played.clear();
            r.packet(play::Clientbound::Explode {
                player_knockback: None,
                particle_effects: Box::new(play::ExplosionEffects {
                    center: [8.5, 75.0, 8.5],
                    radius: 4.0,
                    block_count: 0,
                    particle: ruthenium_protocol::particle::Particle::simple(
                        ParticleType::Explosion,
                    ),
                    sound,
                    block_particles: Vec::new(),
                    play_sound,
                }),
            });
            r.frame(0);
            std::mem::take(&mut r.game.sounds.local_played)
        };
        let generic = play::SoundEventRef::Registry(SoundEvent::EntityGenericExplode as i32);
        assert_eq!(
            played(true, generic.clone()),
            ["minecraft:entity.generic.explode"]
        );
        assert!(played(false, generic).is_empty());
        // One a server's pack brings.
        let own = play::SoundEventRef::Direct {
            id: "server:boom".into(),
            range: None,
        };
        assert_eq!(played(true, own), ["server:boom"]);
    }

    /// A critical hit throws its stars out of the entity for three ticks, an enchanted
    /// one its own, and a totem its glitter for thirty.
    #[test]
    fn hits_and_totems_throw_particles_out_of_the_entity() {
        use crate::particle::Sprite;
        use ruthenium_data::v26_3::registries::ParticleType;
        let mut r = start(None);
        r.frame(50);
        let id = r.game.world.as_ref().unwrap().player.entity_id;
        let kinds = |f: &Frame| -> Vec<ParticleType> {
            let mut kinds: Vec<ParticleType> = f
                .particles
                .records
                .iter()
                .filter_map(|p| match p.sprite {
                    Sprite::Sheet { set, .. } => Some(set),
                    _ => None,
                })
                .collect();
            kinds.dedup();
            kinds
        };
        let animate = |action| play::Clientbound::Animate {
            entity_id: id,
            action,
        };
        // Waking up (0) makes none; nor does a hit on an entity that is not there.
        r.packet(animate(0));
        r.packet(play::Clientbound::Animate {
            entity_id: id + 77,
            action: 1,
        });
        r.frame(0);
        assert_eq!(r.game.particles.engine.emitter_count(), 0);
        r.packet(animate(1));
        r.frame(0);
        assert_eq!(r.game.particles.engine.emitter_count(), 1);
        // The first tick of the three was the packet's; two more follow.
        let f = r.frame(50);
        assert_eq!(kinds(&f), [ParticleType::Crit]);
        assert_eq!(r.game.particles.engine.emitter_count(), 1);
        let player = f.player.position;
        assert!(f.particles.records.iter().all(|p| {
            (p.position[0] - player[0]).abs() < 1.0 && (p.position[1] - player[1] - 0.9).abs() < 1.2
        }));
        r.frame(50);
        assert_eq!(r.game.particles.engine.emitter_count(), 0);
        for _ in 0..12 {
            r.frame(50);
        }
        assert!(r.frame(50).particles.records.is_empty());
        r.packet(animate(2));
        assert_eq!(kinds(&r.frame(50)), [ParticleType::EnchantedHit]);
        for _ in 0..14 {
            r.frame(50);
        }
        // The totem: entity event 35.
        r.packet(play::Clientbound::EntityEvent {
            entity_id: id,
            event: 35,
        });
        assert_eq!(kinds(&r.frame(50)), [ParticleType::TotemOfUndying]);
        // Its first tick was the packet's, the second this frame's: 27 more leave one.
        for _ in 0..27 {
            r.frame(50);
        }
        assert_eq!(r.game.particles.engine.emitter_count(), 1);
        r.frame(50);
        assert_eq!(r.game.particles.engine.emitter_count(), 0);
    }

    /// The player's own helmet breaking (entity event 49) throws five pieces of it, as
    /// its hands' items and anyone else's armour do; the chest, legs and feet (50 to 52)
    /// likewise.
    #[test]
    fn the_players_own_armour_breaking_throws_pieces() {
        use crate::particle::Sprite;
        let mut r = start(None);
        r.frame(50);
        let id = r.game.world.as_ref().unwrap().player.entity_id;
        let pieces = |f: &Frame| -> Vec<i32> {
            f.particles
                .records
                .iter()
                .filter_map(|p| match p.sprite {
                    Sprite::Item { item, .. } => Some(item),
                    _ => None,
                })
                .collect()
        };
        let worn = [
            ("minecraft:iron_helmet", 39, 49),
            ("minecraft:iron_chestplate", 38, 50),
            ("minecraft:iron_leggings", 37, 51),
            ("minecraft:iron_boots", 36, 52),
        ];
        for (name, slot, event) in worn {
            let item = ruthenium_data::v26_3::registries::Item::from_name(name)
                .unwrap()
                .id() as i32;
            let inventory = &mut r.game.world.as_mut().unwrap().player.inventory;
            inventory.set(
                slot,
                crate::item::Stack {
                    identity: 1,
                    item,
                    count: 1,
                    ..crate::item::Stack::empty()
                },
            );
            // Last tick's pieces have gone by the time of the next.
            for _ in 0..40 {
                r.frame(50);
            }
            assert!(pieces(&r.frame(50)).is_empty(), "{name}");
            r.packet(play::Clientbound::EntityEvent {
                entity_id: id,
                event,
            });
            assert_eq!(pieces(&r.frame(50)), [item; 5], "{name}");
        }
    }

    /// A mob's body armour breaking (entity event 65: a wolf's) and its saddle breaking
    /// (68) throw five pieces of what its equipment holds there, as its armour does
    /// (49); the local player wears neither, and throws none.
    #[test]
    fn a_mobs_body_armour_and_saddle_breaking_throw_pieces() {
        use crate::particle::Sprite;
        use ruthenium_data::v26_3::registries::{EntityType, Item};
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        r.frame(50);
        let own = r.game.world.as_ref().unwrap().player.entity_id;
        let pieces = |f: &Frame| -> Vec<i32> {
            f.particles
                .records
                .iter()
                .filter_map(|p| match p.sprite {
                    Sprite::Item { item, .. } => Some(item),
                    _ => None,
                })
                .collect()
        };
        let item = |name: &str| Item::from_name(name).unwrap().id() as i32;
        let cases = [
            (
                900,
                "minecraft:wolf",
                play::EQUIPMENT_BODY,
                "minecraft:wolf_armor",
                65,
            ),
            (
                901,
                "minecraft:pig",
                play::EQUIPMENT_SADDLE,
                "minecraft:saddle",
                68,
            ),
            (
                902,
                "minecraft:zombie",
                play::EQUIPMENT_HEAD,
                "minecraft:iron_helmet",
                49,
            ),
        ];
        for (entity_id, kind, slot, worn, event) in cases {
            r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
                entity_id,
                uuid: entity_id as u128,
                entity_type: EntityType::from_name(kind).unwrap().id() as i32,
                position: [8.5, 0.0, 10.5],
                movement: [0.0; 3],
                x_rot: 0,
                y_rot: 0,
                y_head_rot: 0,
                data: 0,
            })));
            let stack = ruthenium_protocol::item::ItemStack {
                item: item(worn),
                count: 1,
                ..Default::default()
            };
            r.packet(play::Clientbound::SetEquipment {
                entity_id,
                slots: vec![(slot, stack)],
            });
            for _ in 0..40 {
                r.frame(50);
            }
            assert!(pieces(&r.frame(50)).is_empty(), "{kind}");
            r.packet(play::Clientbound::EntityEvent { entity_id, event });
            assert_eq!(pieces(&r.frame(50)), [item(worn); 5], "{kind}");
            // The other slot's event finds nothing there.
            let other = if event == 65 { 68 } else { 65 };
            for _ in 0..40 {
                r.frame(50);
            }
            r.packet(play::Clientbound::EntityEvent {
                entity_id,
                event: other,
            });
            assert!(pieces(&r.frame(50)).is_empty(), "{kind} {other}");
        }
        for event in [65, 68] {
            r.packet(play::Clientbound::EntityEvent {
                entity_id: own,
                event,
            });
            assert!(pieces(&r.frame(50)).is_empty());
        }
    }

    /// The prepared game's totem has `death_protection` by default; a stick has not.
    #[test]
    fn a_totem_protects_from_death_by_default() {
        use ruthenium_data::v26_3::registries::Item;
        let Some(physics) = physics() else {
            return;
        };
        assert!(totem_of_undying(Some(&physics)).c.death_protection);
        let stick = physics.items.new_stack(Item::Stick.id() as i32, 1);
        assert!(!stick.c.death_protection);
    }

    /// A totem's pop on the local player (entity event 35) holds up the totem in its
    /// hand for 40 ticks, counted down while the level runs normally; with none in hand,
    /// a plain totem. The main hand's comes first; anyone else's pop shows nothing, and
    /// the item stays through a respawn.
    #[test]
    fn a_totems_pop_holds_the_totem_up_for_two_seconds() {
        use crate::first_person::ITEM_ACTIVATION_TICKS;
        use ruthenium_data::v26_3::registries::Item;
        let mut r = start(None);
        r.frame(50);
        let id = r.game.world.as_ref().unwrap().player.entity_id;
        let shown = |f: &Frame| {
            f.player
                .first_person
                .item_activation
                .as_ref()
                .map(|a| (a.item.item, a.ticks))
        };
        let pop = |r: &mut Rig, entity_id: i32| {
            r.packet(play::Clientbound::EntityEvent {
                entity_id,
                event: 35,
            });
        };
        // Someone else's pop is theirs.
        pop(&mut r, id + 77);
        assert_eq!(shown(&r.frame(0)), None);
        // Nothing in hand: a plain totem, from the start.
        let totem = Item::TotemOfUndying.id() as i32;
        pop(&mut r, id);
        assert_eq!(shown(&r.frame(0)), Some((totem, ITEM_ACTIVATION_TICKS)));
        let off = r
            .frame(0)
            .player
            .first_person
            .item_activation
            .as_ref()
            .unwrap()
            .off;
        assert!((-1.0..1.0).contains(&off.0) && (-1.0..1.0).contains(&off.1));
        // One tick a frame of 50 ms, to the last.
        for left in (1..ITEM_ACTIVATION_TICKS).rev() {
            assert_eq!(shown(&r.frame(50)), Some((totem, left)));
        }
        assert_eq!(shown(&r.frame(50)), None);
        // What has `death_protection` in a hand is what saved the player: the main
        // hand's before the other's.
        let saving = |item: i32| crate::item::Stack {
            identity: 1,
            item,
            count: 1,
            c: Arc::new(crate::item::Components {
                death_protection: true,
                ..Default::default()
            }),
            ..crate::item::Stack::empty()
        };
        let (paper, stick) = (Item::Paper.id() as i32, Item::Stick.id() as i32);
        let inventory = &mut r.game.world.as_mut().unwrap().player.inventory;
        inventory.set(40, saving(paper));
        pop(&mut r, id);
        assert_eq!(shown(&r.frame(0)), Some((paper, ITEM_ACTIVATION_TICKS)));
        let inventory = &mut r.game.world.as_mut().unwrap().player.inventory;
        inventory.set(0, saving(stick));
        pop(&mut r, id);
        assert_eq!(shown(&r.frame(0)), Some((stick, ITEM_ACTIVATION_TICKS)));
        // A plain stick is no totem.
        let inventory = &mut r.game.world.as_mut().unwrap().player.inventory;
        inventory.set(
            0,
            crate::item::Stack {
                identity: 2,
                item: stick,
                count: 1,
                ..crate::item::Stack::empty()
            },
        );
        pop(&mut r, id);
        assert_eq!(shown(&r.frame(0)), Some((paper, ITEM_ACTIVATION_TICKS)));
        // A frozen game holds it where it is.
        r.packet(play::Clientbound::TickingState {
            tick_rate: 20.0,
            frozen: true,
        });
        for _ in 0..5 {
            assert_eq!(shown(&r.frame(50)), Some((paper, ITEM_ACTIVATION_TICKS)));
        }
        // A step's ticks move it on (`gameRenderer.tick` runs normally through them).
        r.packet(play::Clientbound::TickingStep { tick_steps: 2 });
        for left in [1, 2, 2, 2] {
            assert_eq!(
                shown(&r.frame(50)),
                Some((paper, ITEM_ACTIVATION_TICKS - left))
            );
        }
        r.packet(play::Clientbound::TickingState {
            tick_rate: 20.0,
            frozen: false,
        });
        assert_eq!(
            shown(&r.frame(50)),
            Some((paper, ITEM_ACTIVATION_TICKS - 3))
        );
        // Through a respawn it goes on.
        r.packet(play::Clientbound::Respawn {
            spawn: Box::new(spawn(1, "minecraft:the_nether")),
            data_to_keep: 0,
        });
        assert_eq!(
            shown(&r.frame(50)),
            Some((paper, ITEM_ACTIVATION_TICKS - 4))
        );
        // Back to configuration: gone with the level.
        r.packet(play::Clientbound::StartConfiguration);
        r.game.phase = Phase::Play;
        r.packet(login());
        assert_eq!(shown(&r.frame(50)), None);
    }

    /// The player's own hands: the first hit knocks one piece off the face hit, and a
    /// block broken (at once, in creative) falls to pieces, in the same tick.
    #[test]
    fn the_players_own_breaking_throws_pieces() {
        use crate::particle::Sprite;
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        r.packet(play::Clientbound::GameEvent {
            event: GAME_EVENT_CHANGE_GAME_MODE,
            param: 0.0,
        });
        // Looking down at the stone under its feet.
        r.packet(play::Clientbound::PlayerPosition(play::PlayerPosition {
            id: 2,
            position: [8.5, 0.0, 8.5],
            delta: [0.0; 3],
            y_rot: 0.0,
            x_rot: 90.0,
            relatives: 0,
        }));
        for _ in 0..5 {
            r.frame(50);
        }
        let held = |clicks| FrameInput {
            attack_down: true,
            attack_clicks: clicks,
            ..FrameInput::default()
        };
        let pieces = |f: &Frame| -> Vec<([f64; 3], [i32; 3])> {
            let block = |p: &crate::particle::ParticleRecord| match p.sprite {
                Sprite::Block { tint_at, .. } => Some((p.position, tint_at)),
                _ => None,
            };
            f.particles.records.iter().filter_map(block).collect()
        };
        // In survival the stone only starts to break: one piece, a tenth of a block
        // above its top.
        let f = r.frame_with(50, held(1));
        let first = pieces(&f);
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(first[0].1, [8, -1, 8]);
        assert_eq!(first[0].0[1], f64::from(0.1f32));
        // Going on makes none of its own (the server's level events do).
        let f = r.frame_with(50, held(0));
        assert!(pieces(&f).len() <= 1);
        // In creative it breaks at once: 4 x 4 x 4 pieces of it.
        r.frame(50);
        r.packet(play::Clientbound::GameEvent {
            event: GAME_EVENT_CHANGE_GAME_MODE,
            param: 1.0,
        });
        for _ in 0..40 {
            r.frame(50);
        }
        assert!(pieces(&r.frame(50)).is_empty());
        let f = r.frame_with(50, held(1));
        let broken = pieces(&f);
        assert_eq!(broken.len(), 64);
        assert!(broken.iter().all(|p| p.1 == [8, -1, 8]));
    }

    #[test]
    fn login_keeps_the_game_busy_for_a_server_tick() {
        use ruthenium_data::v26_3::packets::play as pl;
        let accept = pl::Serverbound::AcceptTeleportation.id() as u8;
        let tick_end = pl::Serverbound::ClientTickEnd.id() as u8;
        let pong = pl::Serverbound::Pong.id() as u8;
        let ids = |sent: &[Sent]| -> Vec<u8> {
            sent.iter()
                .filter_map(|s| match s {
                    Sent::Packet(p) => Some(p[0]),
                    _ => None,
                })
                .collect()
        };
        // The login and the join's teleport (and a ping) arrive together, one by one or
        // in one bundle.
        for bundled in [false, true] {
            let mut r = rig(None);
            r.game.login_busy_ms = LOGIN_BUSY_MS;
            let frame_at = |r: &mut Rig, ms: i64| {
                r.game.manual_ms = Some(ms);
                assert!(r.game.frame(FrameInput::default()));
                r.remote.sent()
            };
            frame_at(&mut r, 0);
            let packets = vec![
                login(),
                play::Clientbound::PlayerPosition(play::PlayerPosition {
                    id: 4,
                    position: [300.5, -60.0, 300.5],
                    delta: [0.0; 3],
                    y_rot: 0.0,
                    x_rot: 0.0,
                    relatives: 0,
                }),
                play::Clientbound::Common(Common::Ping { id: 9 }),
            ];
            if bundled {
                r.remote.event(Event::Bundle(packets));
            } else {
                for p in packets {
                    r.packet(p);
                }
            }
            // The frame counts a tick, then handles the login: nothing is sent but the
            // channels the client listens on.
            let sent = frame_at(&mut r, 60);
            assert_eq!(
                sent,
                [Sent::Packet(play::register(&[crate::policy::CHANNEL]))],
                "{bundled}"
            );
            assert_eq!(r.game.ticks, 0);
            // Busy for a server tick (50 ms): no packets handled, no ticks.
            let sent = frame_at(&mut r, 109);
            assert!(ids(&sent).is_empty(), "{bundled}: {sent:?}");
            assert_eq!(r.game.ticks, 0);
            // Then the held-up frame goes on: the teleport answered, the ping, then its
            // one tick.
            let sent = frame_at(&mut r, 110);
            // All four frames count, the two the login held up too, as the main
            // thread counts what it handed over.
            assert_eq!(r.game.frames, 4, "{bundled}");
            assert_eq!(
                ids(&sent)[..3],
                [accept, pong, tick_end],
                "{bundled}: {sent:?}"
            );
            assert_eq!(
                sent[0],
                Sent::Packet(play::accept_teleportation(
                    4,
                    [300.5, -60.0, 300.5],
                    0.0,
                    0.0
                ))
            );
            assert_eq!(r.game.ticks, 1);
            // The next frame counts the ticks the wait took: 60 ms to 120 is one more,
            // with the 10 ms left over from before.
            frame_at(&mut r, 120);
            assert_eq!(r.game.ticks, 2);
        }
    }

    #[test]
    fn the_camera_runs_ahead_of_the_frames_by_the_turns_not_yet_taken() {
        let (connection, remote) = Connection::detached();
        let session = Session::with_connection(
            connection,
            Vec::new(),
            None,
            ClientInformation::default(),
            (String::from("Player"), 0),
            crate::sound::GameSounds::default(),
            None,
            None,
            ServerPackSetup::default(),
            HashMap::new(),
            false,
        )
        .unwrap();
        assert!(session.camera().is_none());
        remote.event(Event::Play(login()));
        let wait = |until: &dyn Fn() -> bool| {
            for _ in 0..2000 {
                if until() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            panic!("the game thread did not get there");
        };
        // The login keeps the game thread busy for a while: frames until one is out.
        let mut first = None;
        for _ in 0..400 {
            let sequence = session.frame();
            std::thread::sleep(Duration::from_millis(5));
            if session
                .scene()
                .frame()
                .is_some_and(|f| f.input_sequence >= sequence)
            {
                first = Some(sequence);
                break;
            }
        }
        let first = first.expect("the game thread publishes a frame");
        let before = session.camera().unwrap();
        assert_eq!(before.turns_ahead, 0);
        let (y0, x0) = (before.frame.player.y_rot, before.frame.player.x_rot);
        assert_eq!((before.y_rot, before.x_rot), (y0, x0));

        // The mouse moves: the camera has the turn at once, before any frame has it.
        session.turn(100.0, -50.0);
        session.turn(20.0, 0.0);
        let ahead = session.camera().unwrap();
        assert_eq!(ahead.turns_ahead, 2);
        let (y, x) = crate::player::turned(y0, x0, 100.0, -50.0);
        assert_eq!(
            (ahead.y_rot, ahead.x_rot),
            crate::player::turned(y, x, 20.0, 0.0)
        );
        assert_ne!((ahead.y_rot, ahead.x_rot), (y0, x0));
        assert_eq!(ahead.frame.player.y_rot, y0);
        // Handed over, and until the game thread publishes a frame with it, the camera
        // is where it was; afterwards the frame itself has the same rotation.
        let sequence = session.frame();
        assert!(sequence > first);
        let between = session.camera().unwrap();
        assert_eq!((between.y_rot, between.x_rot), (ahead.y_rot, ahead.x_rot));
        wait(&|| {
            session
                .scene()
                .frame()
                .is_some_and(|f| f.input_sequence >= sequence)
        });
        let after = session.camera().unwrap();
        assert_eq!(after.turns_ahead, 0);
        // The turns a published frame has are let go at the next frame's handover.
        assert_eq!(lock(&session.turns).len(), 2);
        let third = session.frame();
        assert!(lock(&session.turns).is_empty());
        wait(&|| {
            session
                .scene()
                .frame()
                .is_some_and(|f| f.input_sequence >= third)
        });
        assert_eq!((after.y_rot, after.x_rot), (ahead.y_rot, ahead.x_rot));
        assert_eq!(after.frame.player.y_rot, ahead.y_rot);
        assert!(after.frame.input_at.is_some());
        assert!(after.frame.published >= after.frame.input_at.unwrap());
        // Looking straight up stops there.
        session.turn(0.0, -550.0);
        session.turn(0.0, -100.0);
        assert_eq!(session.camera().unwrap().x_rot, -90.0);

        // Closing reaches the game thread; dropping the session ends it.
        let mut remote = remote;
        session.disconnect();
        wait(&|| true);
        let stats = session.handoff_stats();
        // Every frame handed over, those that waited out the login included.
        assert_eq!((stats.frames, stats.stalls), (third, 0));
        drop(session);
        let mut closed = false;
        for _ in 0..2000 {
            closed |= remote.sent().contains(&Sent::Close);
            if closed {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(closed);
    }
    /// A workstation's own packets go out as vanilla's: an anvil's rename ahead of the
    /// click whose slot change made it, typing renames, a key the name box takes doesn't
    /// close the screen, and a merchant's offers and trade choice.
    #[test]
    fn workstations_send_their_packets_in_vanillas_order() {
        use crate::menu::screen::Binds;
        use ruthenium_data::v26_3::packets::play as pl;
        use ruthenium_protocol::item::ItemStack;
        let Some(physics) = physics() else {
            return;
        };
        let mut r = start(Some(physics));
        let sent = |r: &mut Rig| -> Vec<Vec<u8>> {
            r.remote
                .sent()
                .into_iter()
                .filter_map(|s| match s {
                    Sent::Packet(p) if p[0] != pl::Serverbound::ClientTickEnd.id() as u8 => Some(p),
                    _ => None,
                })
                .filter(|p| {
                    // (Movement goes on meanwhile.)
                    ![
                        pl::Serverbound::MovePlayerPos,
                        pl::Serverbound::MovePlayerPosRot,
                        pl::Serverbound::MovePlayerRot,
                        pl::Serverbound::MovePlayerStatusOnly,
                    ]
                    .iter()
                    .any(|k| p[0] == k.id() as u8)
                })
                .collect()
        };
        let item = |name: &str| {
            ruthenium_data::v26_3::registries::Item::from_name(name)
                .unwrap()
                .id() as i32
        };
        r.packet(play::Clientbound::OpenScreen {
            container_id: 2,
            menu_type: 8,
            title: Tag::String("Repair & Name".into()),
        });
        r.frame(1);
        let mut items = vec![ItemStack::EMPTY; 39];
        items[30] = ItemStack {
            item: item("minecraft:diamond_sword"),
            count: 1,
            patch: Default::default(),
        };
        r.packet(play::Clientbound::ContainerSetContent {
            container_id: 2,
            state_id: 1,
            items,
            carried: ItemStack::EMPTY,
        });
        r.frame(1);
        sent(&mut r);
        let click = |slot| ScreenInput::Click {
            slot,
            button: 0,
            input: crate::menu::Input::Pickup,
        };
        r.frame_with(
            1,
            FrameInput {
                screen_inputs: vec![click(30), click(0)],
                ..FrameInput::default()
            },
        );
        let s = sent(&mut r);
        assert_eq!(s.len(), 3, "{s:?}");
        assert_eq!(s[0][0], pl::Serverbound::ContainerClick.id() as u8);
        assert_eq!(s[1], play::rename_item(""));
        assert_eq!(s[2][0], pl::Serverbound::ContainerClick.id() as u8);
        // Typing renames it (the language here has no names: its key is its name).
        r.frame_with(
            1,
            FrameInput {
                screen_inputs: vec![ScreenInput::Text("!".into())],
                ..FrameInput::default()
            },
        );
        assert_eq!(
            sent(&mut r),
            [play::rename_item("item.minecraft.diamond_sword!")]
        );
        // The inventory key types into the box; Escape closes the screen.
        let key = |binds: Binds| {
            vec![
                ScreenInput::EditKey {
                    key: crate::menu::work::edit_box::EditKey::Other,
                    shift: false,
                    ctrl: false,
                    paste: String::new(),
                },
                ScreenInput::Key {
                    binds,
                    ctrl: false,
                    at: At::Outside,
                },
            ]
        };
        r.frame_with(
            1,
            FrameInput {
                screen_inputs: key(Binds {
                    inventory: true,
                    ..Binds::default()
                }),
                ..FrameInput::default()
            },
        );
        assert!(r.game.container_screen_open());
        r.frame_with(
            1,
            FrameInput {
                screen_inputs: key(Binds {
                    escape: true,
                    ..Binds::default()
                }),
                ..FrameInput::default()
            },
        );
        assert!(!r.game.container_screen_open());
        assert_eq!(sent(&mut r), [play::container_close(2)]);
        // A merchant: its offers land, and choosing one sends it.
        r.packet(play::Clientbound::OpenScreen {
            container_id: 3,
            menu_type: 19,
            title: Tag::String("Librarian".into()),
        });
        r.packet(play::Clientbound::MerchantOffers {
            container_id: 3,
            offers: vec![ruthenium_protocol::trade::MerchantOffer {
                cost_a: ruthenium_protocol::trade::ItemCost {
                    item: item("minecraft:emerald"),
                    count: 5,
                    components: Vec::new(),
                },
                result: ItemStack {
                    item: item("minecraft:book"),
                    count: 1,
                    patch: Default::default(),
                },
                cost_b: None,
                out_of_stock: false,
                uses: 0,
                max_uses: 12,
                xp: 1,
                special_price_diff: 0,
                price_multiplier: 0.05,
                demand: 0,
            }],
            villager_level: 1,
            villager_xp: 0,
            show_progress: true,
            can_restock: true,
        });
        r.frame(1);
        let menu = r.game.world.as_ref().unwrap().player.menus.container();
        let Some(crate::menu::work::KindState::Merchant(t)) = menu.work().map(|w| &w.kind) else {
            panic!("no merchant");
        };
        assert_eq!(t.offers.len(), 1);
        let (left, top) = {
            let s = r.game.containers.screen.as_ref().unwrap();
            (f64::from(s.left), f64::from(s.top))
        };
        sent(&mut r);
        let at = At::Gui(left + 45.0, top + 28.0);
        r.frame_with(
            1,
            FrameInput {
                screen_inputs: vec![
                    ScreenInput::Press {
                        button: 1,
                        at,
                        shift: false,
                        binds: Binds::default(),
                        when: std::time::Instant::now(),
                    },
                    ScreenInput::Release {
                        button: 1,
                        at,
                        shift: false,
                        binds: Binds::default(),
                    },
                ],
                ..FrameInput::default()
            },
        );
        assert_eq!(sent(&mut r), [play::select_trade(0)]);
    }

    /// Container screens: a menu the server opens takes the frame's events (and its
    /// clicks go out), the wheel and the keys' presses reach nothing under it, Escape
    /// closes it with the menu's id, the server may close it, and a menu the client
    /// doesn't run opens a placeholder that clicks nothing.
    #[test]
    fn container_screens_take_the_input_while_open() {
        use crate::menu::screen::Binds;
        use ruthenium_data::v26_3::packets::play as pl;
        let mut r = start(None);
        let sent = |r: &mut Rig| -> Vec<Vec<u8>> {
            r.remote
                .sent()
                .into_iter()
                .filter_map(|s| match s {
                    Sent::Packet(p) if p[0] != pl::Serverbound::ClientTickEnd.id() as u8 => Some(p),
                    _ => None,
                })
                .collect()
        };
        r.packet(play::Clientbound::OpenScreen {
            container_id: 3,
            menu_type: 2,
            title: Tag::String("Chest".into()),
        });
        r.frame(1);
        assert!(r.game.container_screen_open());
        assert_eq!(
            r.game.world.as_ref().unwrap().player.menus.container().id,
            3
        );
        let before = r.game.world.as_ref().unwrap().player.inventory.selected;
        r.frame_with(
            1,
            FrameInput {
                scrolls: vec![1],
                hotbar_clicks: [0, 0, 0, 1, 0, 0, 0, 0, 0],
                inventory_clicks: 1,
                screen_inputs: vec![ScreenInput::Click {
                    slot: 0,
                    button: 0,
                    input: crate::menu::Input::Pickup,
                }],
                ..FrameInput::default()
            },
        );
        r.frame(100);
        assert_eq!(
            r.game.world.as_ref().unwrap().player.inventory.selected,
            before
        );
        assert_eq!(r.game.hotbar_clicks, [0; 9]);
        assert_eq!(r.game.containers.inventory_clicks, 0);
        let clicks: Vec<Vec<u8>> = sent(&mut r)
            .into_iter()
            .filter(|p| p[0] == pl::Serverbound::ContainerClick.id() as u8)
            .collect();
        assert_eq!(clicks.len(), 1);
        assert_eq!(
            clicks[0][..3],
            [pl::Serverbound::ContainerClick.id() as u8, 3, 0]
        );
        r.frame_with(
            1,
            FrameInput {
                screen_inputs: vec![ScreenInput::Key {
                    binds: Binds {
                        escape: true,
                        ..Binds::default()
                    },
                    ctrl: false,
                    at: At::Outside,
                }],
                ..FrameInput::default()
            },
        );
        assert!(!r.game.container_screen_open());
        assert_eq!(sent(&mut r), [play::container_close(3)]);
        // The wheel turns the hotbar again.
        r.frame_with(
            1,
            FrameInput {
                scrolls: vec![1],
                ..FrameInput::default()
            },
        );
        assert_ne!(
            r.game.world.as_ref().unwrap().player.inventory.selected,
            before
        );
        // The server closes a chest without a word back.
        r.packet(play::Clientbound::OpenScreen {
            container_id: 4,
            menu_type: 2,
            title: Tag::String("Chest".into()),
        });
        r.frame(1);
        r.packet(play::Clientbound::ContainerClose { container_id: 4 });
        r.frame(1);
        assert!(!r.game.container_screen_open());
        assert_eq!(sent(&mut r), Vec::<Vec<u8>>::new());
        // Every menu type is run now (the creative inventory, the mounts, the stations
        // and the workstations): no server's screen opens a placeholder any more, but
        // its layouts stay right.
        // A lectern (17) has one slot and no inventory; a crafter (7) its result last.
        let layout = |name| crate::menu::Placeholder::for_menu(name);
        assert!(!layout("minecraft:lectern").inventory);
        let crafter = crate::menu::Menu::new(
            crate::menu::Kind::Placeholder(layout("minecraft:crafter_3x3")),
            6,
        );
        assert_eq!(crafter.slots.len(), 46);
        assert_eq!(crafter.slots[45].index, 9);
        assert_eq!(
            crafter.slots[9].container,
            crate::menu::Container::Inventory
        );
        assert_eq!(crate::menu::Placeholder::mount(5).before, 17);
        assert_eq!(crate::menu::Placeholder::mount(0).before, 2);
    }

    /// A dialog's item reads its components with the play phase's registries and tags,
    /// the tags as the server updates them, and without registries in a configuration
    /// after play; the items are there from the start.
    #[test]
    fn dialog_items_read_with_the_phases_registries() {
        use ruthenium_protocol::item::codec::Registries as _;
        let Some(physics) = physics() else { return };
        let mut r = rig(Some(physics));
        assert!(lock(&r.game.dialogs).items.is_some());
        r.game.phase = Phase::Play;
        r.packet(login());
        r.frame(50);
        r.game.configured.registries.push((
            "minecraft:enchantment".into(),
            vec![
                entry("minecraft:sharpness", None),
                entry("minecraft:unbreaking", None),
            ],
        ));
        r.game.dialog_configure();
        let regs = |r: &Rig| lock(&r.game.dialogs).registries.clone().unwrap();
        assert_eq!(
            regs(&r).id("minecraft:enchantment", "minecraft:unbreaking"),
            Some(1)
        );
        assert!(!regs(&r).has_tag("minecraft:block", "minecraft:logs"));
        r.packet(play::Clientbound::UpdateTags(vec![RegistryTags {
            registry: "minecraft:block".into(),
            tags: vec![("minecraft:logs".into(), vec![])],
        }]));
        r.frame(50);
        assert!(regs(&r).has_tag("minecraft:block", "minecraft:logs"));
        assert!(!lock(&r.game.dialogs).configuring);
        r.packet(play::Clientbound::StartConfiguration);
        r.game.frame(FrameInput::default());
        assert!(lock(&r.game.dialogs).configuring);
    }

    /// `handleShowDialog` (a registry entry, an entry without data, an inline dialog),
    /// `handleClearDialog`, and a dialog's custom action and command as they are sent.
    #[test]
    fn dialogs_are_shown_cleared_and_answered() {
        use ruthenium_protocol::dialog::{Dialog, Shown};
        use ruthenium_protocol::nbt::{Compound, Tag};
        let notice = |title: &str| {
            let mut c = Compound::new();
            c.put("type", Tag::String("minecraft:notice".into()));
            c.put("title", Tag::String(title.into()));
            Tag::Compound(c)
        };
        let mut r = rig(None);
        r.game.phase = Phase::Play;
        r.packet(login());
        r.game.configured.registries.push((
            dialogs::DIALOG.into(),
            vec![
                entry("test:a", Some(notice("A"))),
                entry("minecraft:quick_actions", None),
            ],
        ));
        r.game.dialog_configure();
        r.packet(play::Clientbound::ShowDialog(Shown::Registry(0)));
        // Named without data, and no game's own to look it up in: nothing.
        r.packet(play::Clientbound::ShowDialog(Shown::Registry(1)));
        r.packet(play::Clientbound::ShowDialog(Shown::Registry(9)));
        let inline = Dialog::from_tag(&notice("B")).unwrap();
        r.packet(play::Clientbound::ShowDialog(Shown::Inline(Arc::new(
            inline,
        ))));
        r.packet(play::Clientbound::ClearDialog);
        r.frame(50);
        let seen: Vec<String> = r
            .events
            .try_iter()
            .filter_map(|e| match e {
                SessionEvent::ShowDialog(d) => Some(format!("{:?}", d.common.title)),
                SessionEvent::ClearDialog => Some("clear".into()),
                _ => None,
            })
            .collect();
        assert_eq!(seen, [r#"String("A")"#, r#"String("B")"#, "clear"]);
        // What a dialog sends: its custom action with the payload behind its length, and
        // a command as it is.
        r.remote.sent();
        r.game
            .control(Command::DialogCustom("test:x".into(), Some(Tag::Byte(1))));
        r.game.control(Command::DialogRun("tp 1 2 3".into()));
        let sent: Vec<Vec<u8>> = r
            .remote
            .sent()
            .into_iter()
            .filter_map(|s| match s {
                Sent::Packet(p) => Some(p),
                _ => None,
            })
            .collect();
        assert_eq!(
            sent,
            [
                play::custom_click_action("test:x", Some(&Tag::Byte(1))).unwrap(),
                play::chat_command("tp 1 2 3"),
            ]
        );
    }

    #[test]
    fn command_suggestions_read_the_session() {
        use ruthenium_data::v26_3::packets::play as pl;
        use ruthenium_net::connection::Sent;
        use ruthenium_protocol::wire::Reader;
        let sent = |r: &mut Rig| -> Vec<(u32, Vec<u8>)> {
            r.remote
                .sent()
                .into_iter()
                .filter_map(|s| match s {
                    Sent::Packet(p) => {
                        let mut rd = Reader::new(&p);
                        let id = rd.varint().ok()? as u32;
                        Some((id, rd.rest().to_vec()))
                    }
                    _ => None,
                })
                .collect()
        };
        let id = |p: pl::Serverbound| p.id();
        let mut r = rig(None);
        r.game.phase = Phase::Play;
        r.packet(login());
        r.packet(play::Clientbound::Commands(Box::new(
            crate::chat::tests::tree(),
        )));
        r.packet(play::Clientbound::CustomChatCompletions {
            action: 0,
            entries: vec!["hello".into(), "there".into()],
        });
        r.packet(play::Clientbound::CustomChatCompletions {
            action: 1,
            entries: vec!["there".into()],
        });
        r.frame(50);
        let shared = r.game.suggest.shared.clone();
        let data = shared
            .lock()
            .unwrap()
            .data
            .clone()
            .expect("the data, once there are commands");
        assert_eq!(data.tree.nodes, crate::chat::tests::tree().nodes);
        assert_eq!(data.source.levels, ["minecraft:overworld"]);
        assert_eq!(data.source.custom_completions, ["hello"]);
        assert!(!data.source.selectors);
        // Operator level 2: selectors.
        r.packet(play::Clientbound::EntityEvent {
            entity_id: 7,
            event: 26,
        });
        r.frame(50);
        assert!(
            shared
                .lock()
                .unwrap()
                .data
                .as_ref()
                .unwrap()
                .source
                .selectors
        );
        // A question goes out as the packet; the answer comes back for the main thread.
        sent(&mut r);
        r.game.control(Command::Suggest(3, "/tp ".into()));
        let out: Vec<_> = sent(&mut r)
            .into_iter()
            .filter(|p| p.0 == id(pl::Serverbound::CommandSuggestion))
            .collect();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].1, [3, 4, b'/', b't', b'p', b' ']);
        let answer = SuggestAnswer {
            id: 3,
            start: 4,
            length: 0,
            entries: vec![("Steve".into(), None)],
        };
        r.packet(play::Clientbound::CommandSuggestions {
            id: answer.id,
            start: answer.start,
            length: answer.length,
            entries: answer.entries.clone(),
        });
        r.frame(50);
        assert_eq!(
            std::mem::take(&mut shared.lock().unwrap().answers),
            [answer]
        );
    }

    /// `handleUpdateAdvancementsPacket`: the tree and progress are published for the
    /// screen; a finished advancement that shows a toast is reported, but not from a
    /// reset; the server's tab is looked up in the tree; `seen_advancements` goes out as
    /// the screen asks; a new login starts a new tree.
    #[test]
    fn advancements_are_published_and_their_toasts_reported() {
        use ruthenium_protocol::advancement::{
            Advancement, AdvancementType, DisplayInfo, PositionedAdvancement, SeenAdvancements,
            UpdateAdvancements,
        };
        let mut r = start(None);
        let adv = |id: &str, parent: Option<&str>| PositionedAdvancement {
            advancement: Advancement {
                id: id.into(),
                parent: parent.map(Into::into),
                display: Some(DisplayInfo {
                    title: Tag::String(id.into()),
                    description: Tag::String("d".into()),
                    icon: ruthenium_protocol::item::ItemStack::default(),
                    frame: AdvancementType::Goal,
                    background: parent
                        .is_none()
                        .then(|| "minecraft:gui/advancements/backgrounds/stone".into()),
                    show_toast: true,
                    hidden: false,
                }),
                requirements: vec![vec!["c".into()]],
                sends_telemetry_event: false,
            },
            x: 1.0,
            y: 0.5,
        };
        let done = |id: &str| (id.to_owned(), vec![("c".to_owned(), Some(1))]);
        let toasts = |r: &Rig| {
            r.events
                .try_iter()
                .filter_map(|e| match e {
                    SessionEvent::AdvancementToast(d) => Some(d.frame),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        r.packet(play::Clientbound::UpdateAdvancements(Box::new(
            UpdateAdvancements {
                reset: true,
                added: vec![adv("m:root", None), adv("m:child", Some("m:root"))],
                removed: Vec::new(),
                progress: vec![done("m:root")],
                show_advancements: true,
            },
        )));
        r.frame(10);
        assert_eq!(toasts(&r), [], "a reset shows no toast");
        let v = r.game.advancements_shared.get();
        let ids: Vec<&str> = v.nodes.iter().map(|n| &*n.id).collect();
        assert_eq!(ids, ["m:root", "m:child"]);
        assert!(v.progress["m:root"].done && !v.progress.contains_key("m:child"));
        let (generation, resets) = (v.generation, v.resets);
        r.packet(play::Clientbound::UpdateAdvancements(Box::new(
            UpdateAdvancements {
                progress: vec![done("m:child")],
                show_advancements: true,
                ..Default::default()
            },
        )));
        r.frame(10);
        assert_eq!(toasts(&r), [AdvancementType::Goal]);
        let v = r.game.advancements_shared.get();
        assert_eq!((v.generation, v.resets), (generation + 1, resets));
        let tabs = |r: &Rig| {
            r.events
                .try_iter()
                .filter_map(|e| match e {
                    SessionEvent::AdvancementsSelectTab(t) => Some(t.map(|t| t.to_string())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for tab in [Some("m:root"), Some("m:nothing"), None] {
            r.packet(play::Clientbound::SelectAdvancementsTab {
                tab: tab.map(Into::into),
            });
        }
        r.frame(10);
        assert_eq!(tabs(&r), [Some("m:root".to_owned()), None, None]);
        r.remote.sent();
        // Only in play (the rig skips the configuration).
        r.game
            .control(Command::SeenAdvancements(SeenAdvancements::ClosedScreen));
        assert_eq!(r.remote.sent(), []);
        r.game.phase = Phase::Play;
        r.game
            .control(Command::SeenAdvancements(SeenAdvancements::OpenedTab(
                "m:root".into(),
            )));
        r.game
            .control(Command::SeenAdvancements(SeenAdvancements::ClosedScreen));
        assert_eq!(
            r.remote.sent(),
            [
                Sent::Packet(play::seen_advancements(&SeenAdvancements::OpenedTab(
                    "m:root".into()
                ))),
                Sent::Packet(play::seen_advancements(&SeenAdvancements::ClosedScreen)),
            ]
        );
        r.packet(login());
        r.frame(10);
        let v = r.game.advancements_shared.get();
        assert!(v.nodes.is_empty() && v.progress.is_empty());
        assert_eq!(v.resets, resets + 1);
    }

    #[test]
    fn hud_revision_holds_across_mouse_turns_and_bumps_on_hud_changes() {
        let mut r = start(None);
        let f0 = r.scene.frame().expect("initial frame published");
        assert!(f0.hud_revision >= 1);

        // Pure mouse turns between ticks publish a new Frame sequence, but keep
        // `hud_revision` unchanged so renderer HUD caching stays hot.
        r.frame_with(
            10,
            FrameInput {
                turns: vec![(15.0, -5.0)],
                ..FrameInput::default()
            },
        );
        let f1 = r.scene.frame().unwrap();
        assert!(f1.sequence > f0.sequence);
        assert_eq!(f1.hud_revision, f0.hud_revision);

        r.frame_with(
            10,
            FrameInput {
                turns: vec![(20.0, 2.5)],
                ..FrameInput::default()
            },
        );
        let f2 = r.scene.frame().unwrap();
        assert!(f2.sequence > f1.sequence);
        assert_eq!(f2.hud_revision, f0.hud_revision);

        // Scrolling the hotbar bumps `hud_revision`.
        r.frame_with(
            10,
            FrameInput {
                scrolls: vec![1],
                scroll_ys: vec![1],
                ..FrameInput::default()
            },
        );
        let f3 = r.scene.frame().unwrap();
        assert!(f3.hud_revision > f2.hud_revision);

        // Advancing a sim tick after a hotbar scroll bumps `hud_revision` (highlight/selected).
        r.frame(50);
        let f4 = r.scene.frame().unwrap();
        assert!(f4.ticks > f3.ticks);
        assert!(f4.hud_revision > f3.hud_revision);

        // A server HUD packet (health update) bumps `hud_revision` even without a tick.
        r.packet(play::Clientbound::SetHealth {
            health: 12.0,
            food: 18,
            saturation: 3.0,
        });
        r.frame(5);
        let f5 = r.scene.frame().unwrap();
        assert_eq!(f5.ticks, f4.ticks);
        assert!(f5.hud_revision > f4.hud_revision);

        // Mouse turn after a HUD change (without crossing a tick boundary) holds the
        // new revision steady.
        r.frame_with(
            5,
            FrameInput {
                turns: vec![(-10.0, 0.0)],
                ..FrameInput::default()
            },
        );
        let f6 = r.scene.frame().unwrap();
        assert_eq!(f6.ticks, f5.ticks);
        assert!(f6.sequence > f5.sequence);
        assert_eq!(f6.hud_revision, f5.hud_revision);
    }

    #[test]
    fn non_hud_server_packets_do_not_bump_hud_revision_while_hud_packets_do() {
        use ruthenium_data::v26_3::registries::{ParticleType, SoundEvent};
        use ruthenium_protocol::item::ItemStack;
        use ruthenium_protocol::particle::{LevelParticles, Particle, Randomization};

        let mut r = start(None);
        let f0 = r.scene.frame().expect("initial frame published");
        let base_rev = f0.hud_revision;
        assert!(base_rev >= 1);

        // Non-HUD packets arriving between ticks (entity move, head rot, particle,
        // ambient sound, block update) publish new frames without bumping `hud_revision`.
        r.packet(play::Clientbound::MoveEntity {
            entity_id: 999,
            delta: Some(play::VecDelta::Linear([16, 0, 0])),
            rotation: Some((32, 0)),
            on_ground: true,
        });
        r.frame(5);
        let f_move = r.scene.frame().unwrap();
        assert_eq!(f_move.ticks, f0.ticks);
        assert!(f_move.sequence > f0.sequence);
        assert_eq!(f_move.hud_revision, base_rev);

        r.packet(play::Clientbound::RotateHead {
            entity_id: 999,
            y_head_rot: 64,
        });
        r.packet(play::Clientbound::LevelParticles(Box::new(
            LevelParticles {
                particle: Particle::simple(ParticleType::TotemOfUndying),
                override_limiter: false,
                always_show: false,
                position: [8.5, 3.0, 8.5],
                dist: [0.0; 3],
                max_speed: [0.0; 3],
                count: 4,
                randomization: Randomization::Default,
            },
        )));
        r.packet(play::Clientbound::Sound {
            event: play::SoundEventRef::Registry(SoundEvent::EntityCowAmbient as i32),
            source: 6,
            position: [0, 0, 0],
            volume: 1.0,
            pitch: 1.0,
            seed: 0,
        });
        r.packet(play::Clientbound::BlockUpdate {
            pos: [8, 0, 8],
            state: 1,
        });
        r.frame(5);
        let f_non_hud = r.scene.frame().unwrap();
        assert_eq!(f_non_hud.ticks, f0.ticks);
        assert!(f_non_hud.sequence > f_move.sequence);
        assert_eq!(f_non_hud.hud_revision, base_rev);

        // HUD-affecting packets arriving between ticks MUST bump `hud_revision`.
        r.packet(play::Clientbound::SetHealth {
            health: 16.0,
            food: 19,
            saturation: 4.0,
        });
        r.frame(5);
        let f_health = r.scene.frame().unwrap();
        assert_eq!(f_health.ticks, f0.ticks);
        assert!(f_health.hud_revision > f_non_hud.hud_revision);

        r.packet(play::Clientbound::SystemChat {
            content: Tag::String("hello".into()),
            overlay: false,
        });
        r.frame(5);
        let f_chat = r.scene.frame().unwrap();
        assert_eq!(f_chat.ticks, f0.ticks);
        assert!(f_chat.hud_revision > f_health.hud_revision);

        r.packet(play::Clientbound::BossEvent {
            id: 42,
            event: play::BossEvent::Add {
                name: Tag::String("Boss".into()),
                progress: 0.75,
                color: 0,
                overlay: 0,
                flags: 0,
            },
        });
        r.frame(5);
        let f_boss = r.scene.frame().unwrap();
        assert_eq!(f_boss.ticks, f0.ticks);
        assert!(f_boss.hud_revision > f_chat.hud_revision);

        r.packet(play::Clientbound::ContainerSetSlot {
            container_id: 0,
            state_id: 1,
            slot: 36,
            item: ItemStack::default(),
        });
        r.frame(5);
        let f_slot = r.scene.frame().unwrap();
        assert_eq!(f_slot.ticks, f0.ticks);
        assert!(f_slot.hud_revision > f_boss.hud_revision);
    }

    /// A player in survival with nothing on the HUD that moves.
    fn at_rest(physics: Option<Physics>) -> Rig {
        let mut r = start(physics);
        // Set full survival stats (full health, full food, positive saturation, full air,
        // no active chat/titles/effects/cooldowns).
        r.packet(play::Clientbound::GameEvent {
            event: GAME_EVENT_CHANGE_GAME_MODE,
            param: 0.0,
        });
        r.packet(play::Clientbound::SetHealth {
            health: 20.0,
            food: 20,
            saturation: 5.0,
        });
        // Run past initial world load so `loaded` settles.
        for _ in 0..5 {
            r.frame(50);
        }
        r
    }

    #[test]
    fn a_chat_line_bumps_hud_revision_as_it_comes_and_fades() {
        // A tick a frame, and three.
        for ticks in [1, 3] {
            let mut r = at_rest(None);
            let rest = r.scene.frame().unwrap().hud_revision;
            r.packet(play::Clientbound::SystemChat {
                content: Tag::String("hello".into()),
                overlay: false,
            });
            let mut last = r.frame(1);
            assert!(last.hud_revision > rest);
            let added = last.hud.texts.chat[0].added;
            while last.hud.ticks - added < 210 {
                let f = r.frame(50 * ticks);
                let mut ages = last.hud.ticks - added + 1..=f.hud.ticks - added;
                let fades = ages.any(|age| (181..=200).contains(&age));
                let bumped = f.hud_revision > last.hud_revision;
                assert_eq!(bumped, fades, "{} ticks on", f.hud.ticks - added);
                last = f;
            }
        }
    }

    #[test]
    fn an_effect_bumps_hud_revision_only_while_ticks_change_its_look() {
        use ruthenium_data::v26_3::registries::MobEffect;
        // `ClientboundUpdateMobEffectPacket`'s flags.
        let (ambient, icon) = (1, 4);
        let mut r = at_rest(Some(empty_physics()));
        // How often the HUD changed in the frames after an effect came, of so many ticks.
        let bumps = |r: &mut Rig, id: MobEffect, duration, flags, frames: &[i64]| {
            r.packet(play::Clientbound::UpdateMobEffect {
                entity_id: 7,
                effect: id.id() as i32,
                amplifier: 0,
                duration,
                flags,
            });
            let came = r.frame(1).hud_revision;
            for ticks in frames {
                r.frame(50 * ticks);
            }
            let bumps = r.scene.frame().unwrap().hud_revision - came;
            r.packet(play::Clientbound::RemoveMobEffect {
                entity_id: 7,
                effect: id.id() as i32,
            });
            assert!(r.frame(1).hud_revision > came + bumps);
            bumps
        };
        let (speed, regeneration) = (MobEffect::Speed, MobEffect::Regeneration);
        // Its icon fades over its last 200 ticks, but an ambient one's or an endless one's.
        assert_eq!(bumps(&mut r, speed, 205, icon, &[1; 4]), 0);
        assert_eq!(bumps(&mut r, speed, 205, icon, &[1; 8]), 4);
        assert_eq!(bumps(&mut r, speed, 100, icon | ambient, &[1; 4]), 0);
        assert_eq!(bumps(&mut r, speed, -1, icon, &[1; 4]), 0);
        // From 32147 ticks on it is ordered by them, also where a frame has more ticks.
        assert_eq!(bumps(&mut r, speed, 32150, icon, &[1; 6]), 1);
        assert_eq!(bumps(&mut r, speed, 32148, icon, &[2; 3]), 1);
        // Regeneration moves the hearts, where there are any.
        assert_eq!(bumps(&mut r, regeneration, 1000, icon, &[1; 4]), 4);
        r.packet(play::Clientbound::GameEvent {
            event: GAME_EVENT_CHANGE_GAME_MODE,
            param: 1.0,
        });
        r.frame(50);
        assert_eq!(bumps(&mut r, regeneration, 1000, icon, &[1; 4]), 0);
        assert_eq!(bumps(&mut r, speed, 100, icon, &[1; 4]), 4);
    }

    #[test]
    fn teams_scores_and_players_bump_hud_revision_only_where_they_show() {
        let text = |s: &str| Tag::String(s.into());
        let mut r = at_rest(None);
        (r.game.uuid, r.game.name) = (7, "Me".into());
        let input = |player_list| FrameInput {
            player_list,
            ..FrameInput::default()
        };
        // Whether the frame after a packet says that the HUD changed, with the list or not.
        let bumps = |r: &mut Rig, list, p| {
            let was = r.scene.frame().unwrap().hud_revision;
            r.packet(p);
            r.frame_with(1, input(list)).hud_revision > was
        };
        let objective = |name: &str| play::Clientbound::SetObjective {
            name: name.into(),
            method: 0,
            display_name: Some(text(name)),
            hearts: false,
            number_format: None,
        };
        let display = |slot, objective: &str| play::Clientbound::SetDisplayObjective {
            slot,
            objective: objective.into(),
        };
        let score = |objective: &str, score| play::Clientbound::SetScore {
            owner: "x".into(),
            objective: objective.into(),
            score,
            display: None,
            number_format: None,
        };
        let team = |name: &str, color, player: &str| play::Clientbound::SetPlayerTeam {
            name: name.into(),
            method: 0,
            parameters: Some(play::TeamParameters {
                display_name: text(name),
                prefix: text(""),
                suffix: text(""),
                name_tag_visibility: 0,
                collision_rule: 0,
                color,
                options: 0,
            }),
            players: vec![player.into()],
        };
        let reset = |owner: &str| play::Clientbound::ResetScore {
            owner: owner.into(),
            objective: None,
        };
        // The sidebar.
        assert!(!bumps(&mut r, false, objective("shown")));
        assert!(!bumps(&mut r, false, objective("own")));
        assert!(!bumps(&mut r, false, score("shown", 1)));
        assert!(bumps(
            &mut r,
            false,
            display(play::DISPLAY_SLOT_SIDEBAR, "shown")
        ));
        assert!(bumps(&mut r, false, score("shown", 2)));
        assert!(!bumps(&mut r, false, score("shown", 2)));
        assert!(!bumps(&mut r, false, score("own", 3)));
        assert!(!bumps(&mut r, false, team("other", Some(1), "y")));
        assert!(bumps(&mut r, false, team("line", Some(1), "x")));
        assert!(!bumps(&mut r, false, reset("y")));
        assert!(bumps(&mut r, false, reset("x")));
        // The player's own team has a sidebar of its own.
        let slot = play::DISPLAY_SLOT_TEAM + 2;
        assert!(!bumps(&mut r, false, display(slot, "own")));
        assert!(bumps(&mut r, false, team("mine", Some(2), "Me")));
        let sidebar = r.scene.frame().unwrap().hud.texts.sidebar.clone().unwrap();
        assert_eq!(*sidebar.title, text("own"));

        // The player list, while it shows; and the player's own entry at any time.
        let player =
            |uuid, name: Option<&str>, game_mode, latency| play::Clientbound::PlayerInfoUpdate {
                actions: if name.is_some() {
                    play::PLAYER_INFO_ADD
                } else {
                    0
                },
                entries: vec![play::PlayerInfoEntry {
                    uuid,
                    name: name.map(str::to_owned),
                    listed: Some(true),
                    game_mode,
                    latency: Some(latency),
                    ..Default::default()
                }],
            };
        let tabs = |header: &str| play::Clientbound::TabList {
            header: text(header),
            footer: text(""),
        };
        let gone = |id| play::Clientbound::PlayerInfoRemove { ids: vec![id] };
        assert!(!bumps(&mut r, false, player(1, Some("x"), None, 10)));
        assert!(!bumps(&mut r, false, tabs("a")));
        assert!(bumps(&mut r, false, player(7, Some("Me"), None, 10)));
        assert!(bumps(&mut r, false, player(7, None, None, 20)));
        assert_eq!(r.scene.frame().unwrap().hud.ping, Some(20));
        assert!(bumps(
            &mut r,
            false,
            player(7, None, Some(play::CREATIVE), 20)
        ));
        // (Its key going down is a change of its own.)
        r.frame_with(1, input(true));
        assert!(bumps(&mut r, true, player(1, None, None, 30)));
        let list = r.scene.frame().unwrap().hud.texts.players.clone().unwrap();
        assert!(list.players.iter().any(|p| p.id == 1 && p.latency == 30));
        assert!(!bumps(&mut r, true, player(1, None, None, 30)));
        assert!(bumps(&mut r, true, tabs("b")));
        assert!(!bumps(&mut r, true, tabs("b")));
        assert!(bumps(&mut r, true, gone(1)));
        r.frame_with(1, input(false));
        assert!(!bumps(&mut r, false, gone(1)));
        assert!(bumps(&mut r, false, gone(7)));
    }

    /// The player list is drawn from frame to frame as it was until the revision says that
    /// it changed: with everything that is on it, and when it comes and goes.
    #[test]
    fn what_the_player_list_shows_bumps_hud_revision() {
        let mut r = start(None);
        let held = || FrameInput {
            player_list: true,
            ..FrameInput::default()
        };
        let mut before = r.frame(5);
        let mut changed = |r: &mut Rig, input: FrameInput| {
            let after = r.frame_with(1, input);
            assert_eq!(after.ticks, before.ticks, "the packet alone");
            let changed = after.hud.texts.players != before.hud.texts.players;
            let bumped = after.hud_revision != before.hud_revision;
            before = after;
            (changed, bumped)
        };
        assert_eq!(changed(&mut r, held()), (true, true));
        assert_eq!(changed(&mut r, held()), (false, false));
        let entry = || play::PlayerInfoEntry {
            uuid: 9,
            name: Some("Kai".into()),
            listed: Some(true),
            ..Default::default()
        };
        // (An objective is not on the list until it is put there.)
        r.packet(play::Clientbound::SetObjective {
            name: "o".into(),
            method: 0,
            display_name: Some(Tag::String("Points".into())),
            hearts: false,
            number_format: None,
        });
        assert_eq!(changed(&mut r, held()), (false, false));
        let packets = [
            play::Clientbound::PlayerInfoUpdate {
                actions: play::PLAYER_INFO_ADD,
                entries: vec![entry()],
            },
            play::Clientbound::PlayerInfoUpdate {
                actions: play::PLAYER_INFO_GAME_MODE,
                entries: vec![play::PlayerInfoEntry {
                    game_mode: Some(play::SPECTATOR),
                    ..entry()
                }],
            },
            play::Clientbound::PlayerInfoUpdate {
                actions: 0,
                entries: vec![play::PlayerInfoEntry {
                    latency: Some(500),
                    show_hat: Some(true),
                    ..entry()
                }],
            },
            play::Clientbound::TabList {
                header: Tag::String("top".into()),
                footer: Tag::String("end".into()),
            },
            play::Clientbound::SetPlayerTeam {
                name: "t".into(),
                method: 0,
                parameters: Some(play::TeamParameters {
                    display_name: Tag::String("Team".into()),
                    prefix: Tag::String("[T] ".into()),
                    suffix: Tag::String(String::new()),
                    name_tag_visibility: 0,
                    collision_rule: 0,
                    color: None,
                    options: 0,
                }),
                players: vec!["Kai".into()],
            },
            play::Clientbound::SetDisplayObjective {
                slot: 0,
                objective: "o".into(),
            },
            play::Clientbound::SetScore {
                owner: "Kai".into(),
                objective: "o".into(),
                score: 3,
                display: None,
                number_format: None,
            },
            play::Clientbound::PlayerInfoRemove { ids: vec![9] },
        ];
        for (i, packet) in packets.into_iter().enumerate() {
            r.packet(packet);
            assert_eq!(changed(&mut r, held()), (true, true), "{i}");
        }
        assert_eq!(changed(&mut r, FrameInput::default()), (true, true));
    }

    #[test]
    fn steady_survival_ticks_do_not_bump_hud_revision() {
        let mut r = at_rest(None);
        let settled = r.scene.frame().unwrap();
        let rev = settled.hud_revision;
        let ticks = settled.ticks;

        // Subsequent steady ticks with no HUD changes keep `hud_revision` constant.
        r.frame(50);
        r.frame(50);
        let after = r.scene.frame().unwrap();
        assert!(after.ticks > ticks);
        assert_eq!(after.hud_revision, rev);

        // Nor would walking: nothing on the HUD says where the player is, so a tick that
        // moves it looks the same to what decides that.
        let at_rest = r.game.hud_tick_fingerprint();
        assert!(at_rest.is_some());
        r.game.world.as_mut().unwrap().player.position[0] += 1.0;
        assert!(r.game.hud_tick_fingerprint() == at_rest);

        // A message over the hotbar changes the HUD as it comes, as it fades (its last
        // second) and as it goes, and not in between.
        r.packet(play::Clientbound::SetActionBarText {
            text: Tag::String("bar".into()),
        });
        r.frame(50);
        let shown = r.scene.frame().unwrap();
        assert!(shown.hud_revision > rev);
        r.frame(50);
        r.frame(50);
        let held = r.scene.frame().unwrap();
        assert_eq!(held.hud_revision, shown.hud_revision);
        assert!(held.hud.texts.overlay.as_ref().unwrap().time < 60);
        for _ in 0..40 {
            r.frame(50);
        }
        let fading = r.scene.frame().unwrap();
        assert!(fading.hud.texts.overlay.as_ref().unwrap().time < 20);
        assert!(fading.hud_revision > held.hud_revision);
        for _ in 0..20 {
            r.frame(50);
        }
        let gone = r.scene.frame().unwrap();
        assert!(gone.hud.texts.overlay.is_none());
        r.frame(50);
        r.frame(50);
        assert_eq!(r.scene.frame().unwrap().hud_revision, gone.hud_revision);

        // Low health (<= 4) animates heart jitter each tick and DOES bump `hud_revision`.
        r.packet(play::Clientbound::SetHealth {
            health: 4.0,
            food: 20,
            saturation: 5.0,
        });
        r.frame(5);
        let hurt = r.scene.frame().unwrap();
        assert!(hurt.hud_revision > rev);
        r.frame(50);
        let jitter = r.scene.frame().unwrap();
        assert!(jitter.ticks > after.ticks);
        assert!(jitter.hud_revision > hurt.hud_revision);
    }
}
