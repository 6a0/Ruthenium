//! The player's settings: what the Settings screen shows, kept in
//! `config/client.toml` in Ruthenium's data folder.
//!
//! Reading is forgiving: a missing file, key or section, or a value of the wrong type or
//! out of range, takes the default. A file that is broken as a whole is kept as
//! `client.toml_broken`, and `client.toml_old` is used. Saving writes the whole file, with
//! comments, to a new file beside it, keeps the previous one as `client.toml_old` and moves
//! the new one into place.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use ruthenium_audio::music::MusicFrequency;
use ruthenium_audio::{SoundSource, Volumes};
use ruthenium_protocol::packets::{ChatVisibility, ParticleStatus};
use ruthenium_protocol::text::Lang;
use ruthenium_render::clouds::CloudMode;
use ruthenium_render::weather;
use ruthenium_sim::debug_screen::{DebugEntries, DebugEntryStatus, HITBOXES};
use ruthenium_sim::input::MouseOptions;
use ruthenium_sim::keybinds::{self, Action, Category, Key, KeyBinds};
use ruthenium_ui::hud::{AttackIndicator, ChatOptions};
use ruthenium_ui::lang::tr_with;
use ruthenium_ui::modern::colour_picker::RECENT;
use ruthenium_ui::modern::{
    ControlSpec, Impact, RowWhen, SectionSpec, SettingSpec, SettingTooltip,
};

use crate::vanilla_options::VanillaOptions;

/// Vanilla's frame-rate slider: 10 to 250 FPS in steps of 10, then Unlimited
/// (`Options.framerateLimit`, 10..260 where 260 means unlimited).
pub const FPS_STEP: u32 = 10;
pub const FPS_MAX: u32 = 250;

/// Resolved graphics quality tier, either chosen explicitly or detected from the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityTier {
    Low,
    Balanced,
    High,
}

impl QualityTier {
    pub fn label(self) -> &'static str {
        match self {
            QualityTier::Low => "Low",
            QualityTier::Balanced => "Balanced",
            QualityTier::High => "High",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            QualityTier::Low => "low",
            QualityTier::Balanced => "balanced",
            QualityTier::High => "high",
        }
    }

    /// Picks a default quality tier from the Vulkan device's capabilities and total
    /// device-local memory (in bytes).
    pub fn detect(caps: &ruthenium_gpu::DeviceCaps, device_local_bytes: u64) -> QualityTier {
        use ruthenium_gpu::vk::PhysicalDeviceType;
        const GIB: u64 = 1 << 30;
        match caps.device_type {
            PhysicalDeviceType::CPU | PhysicalDeviceType::VIRTUAL_GPU => QualityTier::Low,
            PhysicalDeviceType::DISCRETE_GPU => {
                if device_local_bytes >= 3 * GIB {
                    QualityTier::High
                } else {
                    QualityTier::Balanced
                }
            }
            _ => {
                let lower = caps.name.to_ascii_lowercase();
                let weak_name = [
                    "uhd",
                    "hd graphics",
                    "gt0.5",
                    "gt1",
                    "mali",
                    "panvk",
                    "v3d",
                    "broadcom",
                    "llvmpipe",
                    "lavapipe",
                    "swiftshader",
                    "vega 3",
                    "vega 6",
                    "adreno 5",
                    "adreno 6",
                ]
                .iter()
                .any(|needle| lower.contains(needle));
                if weak_name || (device_local_bytes > 0 && device_local_bytes < 2 * GIB) {
                    QualityTier::Low
                } else if caps.vendor_id == 0x106B
                    && (lower.contains("pro") || lower.contains("max") || lower.contains("ultra"))
                {
                    QualityTier::High
                } else {
                    QualityTier::Balanced
                }
            }
        }
    }
}

/// The Quality Preset setting in Video Settings: `Auto` detects a tier from the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QualityPreset {
    #[default]
    Auto,
    Low,
    Balanced,
    High,
}

impl QualityPreset {
    pub const ALL: [QualityPreset; 4] = [
        QualityPreset::Auto,
        QualityPreset::Low,
        QualityPreset::Balanced,
        QualityPreset::High,
    ];

    pub fn label(self) -> &'static str {
        match self {
            QualityPreset::Auto => "Auto",
            QualityPreset::Low => "Low",
            QualityPreset::Balanced => "Balanced",
            QualityPreset::High => "High",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            QualityPreset::Auto => "auto",
            QualityPreset::Low => "low",
            QualityPreset::Balanced => "balanced",
            QualityPreset::High => "high",
        }
    }

    pub fn parse_key(s: &str) -> Option<QualityPreset> {
        Self::ALL.into_iter().find(|p| p.key() == s)
    }

    pub fn explicit(self) -> Option<QualityTier> {
        match self {
            QualityPreset::Auto => None,
            QualityPreset::Low => Some(QualityTier::Low),
            QualityPreset::Balanced => Some(QualityTier::Balanced),
            QualityPreset::High => Some(QualityTier::High),
        }
    }
}

/// How large the out-of-game menus are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuSize {
    Small,
    #[default]
    Default,
    Large,
    Larger,
}

impl MenuSize {
    pub const ALL: [MenuSize; 4] = [
        MenuSize::Small,
        MenuSize::Default,
        MenuSize::Large,
        MenuSize::Larger,
    ];

    /// The menus' size against the default.
    pub fn factor(self) -> f32 {
        match self {
            MenuSize::Small => 0.9,
            MenuSize::Default => 1.0,
            MenuSize::Large => 1.15,
            MenuSize::Larger => 1.3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MenuSize::Small => "Small",
            MenuSize::Default => "Default",
            MenuSize::Large => "Large",
            MenuSize::Larger => "Larger",
        }
    }

    fn key(self) -> &'static str {
        match self {
            MenuSize::Small => "small",
            MenuSize::Default => "default",
            MenuSize::Large => "large",
            MenuSize::Larger => "larger",
        }
    }
}

/// Vanilla's field of view slider, in degrees.
pub const FOV_MIN: u32 = 30;
pub const FOV_MAX: u32 = 110;
const FOV_NORMAL: u32 = 70;
/// The largest GUI Scale offered (0: as large as fits; a scale that does not fit is not
/// taken).
pub const GUI_SCALE_MAX: u32 = 8;
/// Steps of the sensitivity slider over 0 to 1: one for each percent vanilla shows.
const SENSITIVITY_STEPS: usize = 200;
/// Vanilla's Glint Speed and Glint Strength until they are set, in percent
/// (`Options.java:867-883`).
const GLINT_SPEED: u32 = 50;
const GLINT_STRENGTH: u32 = 75;

/// The game's own options, as vanilla has them, as far as there are any.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GameOptions {
    /// From top to bottom, in degrees.
    pub fov: u32,
    pub gui_scale: u32,
    pub view_bobbing: bool,
    pub entity_shadows: bool,
    pub vignette: bool,
    pub attack_indicator: AttackIndicator,
    /// How far the view tilts when hurt, and how far the field of view changes, in
    /// percent.
    pub damage_tilt: u32,
    pub fov_effects: u32,
    /// How much the Darkness effect dims and pulses, in percent (vanilla's Darkness
    /// Pulsing, `darknessEffectScale`).
    pub darkness_effects: u32,
    /// How much Nausea and nether portals warp the view, in percent (vanilla's
    /// Distortion Effects, `screenEffectScale`).
    pub distortion_effects: u32,
    /// How fast the glint over enchanted things moves and how strong it is, in percent
    /// (vanilla's Glint Speed and Glint Strength).
    pub glint_speed: u32,
    pub glint_strength: u32,
    /// Clouds: off, flat or with sides; and how far out, in chunks.
    pub clouds: CloudMode,
    pub cloud_distance: u32,
    /// Rain and snow are drawn, and the rain's splashes (Ruthenium's own option; the sky
    /// and the sounds are as the weather has them either way).
    pub weather: bool,
    /// How far from the camera rain and snow fall, in blocks.
    pub weather_radius: u32,
    /// Particles: all of them, fewer, or the least.
    pub particles: ParticleStatus,
    /// How far the world is drawn and asked of the server, in chunks (`renderDistance`).
    pub render_distance: u32,
    /// The Brightness option (`gamma`), 0 to 1, exactly as vanilla keeps it.
    pub brightness: f64,
    /// Over how many columns each way biome colours are blended (`biomeBlendRadius`,
    /// 0 to 7).
    pub biome_blend: u32,
    /// How far entities are drawn, against the usual (`entityDistanceScaling`, 0.5 to 5
    /// in quarters).
    pub entity_distance: f64,
    /// How long a new section fades in, in seconds (`chunkSectionFadeInTime`, 0 to 2 in
    /// twentieths).
    pub chunk_fade: f64,
    /// The block outline drawn cyan over black (`highContrastBlockOutline`).
    pub high_contrast_outline: bool,
    /// The sky never flashes for lightning (`hideLightningFlashes`); bolts are drawn.
    pub hide_lightning_flashes: bool,
    /// Smooth Lighting (`ao`): blocks lit corner by corner, or a face at a time.
    pub smooth_lighting: bool,
    /// Menu Background Blur (`menuBackgroundBlurriness`, 0 to 10): how far the world is
    /// blurred under the screens in vanilla's look (a server's dialogs); Ruthenium's own
    /// menus blur in their own way.
    pub menu_background_blur: u32,
}

impl GameOptions {
    /// Applies a quality tier's recommended visual settings while leaving unrelated
    /// preferences (FOV, brightness, accessibility, GUI scale) untouched.
    pub fn apply_tier(&mut self, tier: QualityTier) {
        match tier {
            QualityTier::Low => {
                self.render_distance = 8;
                self.entity_distance = 0.75;
                self.clouds = CloudMode::Fast;
                self.cloud_distance = 32;
                self.particles = ParticleStatus::Decreased;
                self.biome_blend = 0;
                self.smooth_lighting = false;
                self.entity_shadows = false;
                self.vignette = false;
                self.weather_radius = 5;
                self.menu_background_blur = 0;
            }
            QualityTier::Balanced => {
                self.render_distance = RENDER_DISTANCE;
                self.entity_distance = 1.0;
                self.clouds = CloudMode::Fancy;
                self.cloud_distance = 64;
                self.particles = ParticleStatus::All;
                self.biome_blend = 2;
                self.smooth_lighting = true;
                self.entity_shadows = true;
                self.vignette = true;
                self.weather_radius = weather::MAX_RADIUS;
                self.menu_background_blur = MENU_BLUR_DEFAULT;
            }
            QualityTier::High => {
                self.render_distance = 16;
                self.entity_distance = 1.5;
                self.clouds = CloudMode::Fancy;
                self.cloud_distance = CLOUD_DISTANCE_MAX;
                self.particles = ParticleStatus::All;
                self.biome_blend = 3;
                self.smooth_lighting = true;
                self.entity_shadows = true;
                self.vignette = true;
                self.weather_radius = weather::MAX_RADIUS;
                self.menu_background_blur = MENU_BLUR_DEFAULT;
            }
        }
    }
}

impl Default for GameOptions {
    fn default() -> GameOptions {
        GameOptions {
            fov: FOV_NORMAL,
            gui_scale: 0,
            view_bobbing: true,
            entity_shadows: true,
            vignette: true,
            attack_indicator: AttackIndicator::Crosshair,
            damage_tilt: 100,
            fov_effects: 100,
            darkness_effects: 100,
            distortion_effects: 100,
            glint_speed: GLINT_SPEED,
            glint_strength: GLINT_STRENGTH,
            clouds: CloudMode::Fancy,
            cloud_distance: CLOUD_DISTANCE_MAX,
            weather: true,
            weather_radius: weather::MAX_RADIUS,
            particles: ParticleStatus::All,
            render_distance: RENDER_DISTANCE,
            brightness: 0.5,
            biome_blend: 2,
            entity_distance: 1.0,
            chunk_fade: 0.75,
            high_contrast_outline: false,
            hide_lightning_flashes: false,
            smooth_lighting: true,
            menu_background_blur: MENU_BLUR_DEFAULT,
        }
    }
}

/// The Chat option's choices (`ChatVisiblity`), as vanilla's: its key in the file, its
/// label.
const CHAT_VISIBILITIES: [(ChatVisibility, &str, &str); 3] = [
    (ChatVisibility::Full, "full", "Shown"),
    (ChatVisibility::System, "system", "Commands Only"),
    (ChatVisibility::Hidden, "hidden", "Hidden"),
];

/// Chat Delay's longest, in seconds, and its slider's steps (tenths).
const CHAT_DELAY_MAX: f64 = 6.0;
const CHAT_DELAY_STEPS: u32 = 60;

/// The Particles option's choices, as vanilla's: its key in the file, its label.
const PARTICLES: [(ParticleStatus, &str, &str); 3] = [
    (ParticleStatus::All, "all", "All"),
    (ParticleStatus::Decreased, "decreased", "Decreased"),
    (ParticleStatus::Minimal, "minimal", "Minimal"),
];

/// Vanilla's Render Distance slider, in chunks (its maximum with a gigabyte of memory or
/// more, `Options`' constructor).
const RENDER_DISTANCE_MIN: u32 = 2;
const RENDER_DISTANCE_MAX: u32 = 32;
const RENDER_DISTANCE: u32 = 12;
/// Biome Blend's largest radius.
const BIOME_BLEND_MAX: u32 = 7;
/// Entity Distance's slider: quarters from 0.5 to 5 (`IntRange(2, 20)` over 4).
const ENTITY_DISTANCE_STEPS: (u32, u32) = (2, 20);
/// Chunk Fade Time's slider: twentieths of a second up to 2 (`IntRange(0, 40)` over 20).
const CHUNK_FADE_STEPS: u32 = 40;
/// Menu Background Blur: `IntRange(0, 10)`, 5 until set (`BLURRINESS_DEFAULT_VALUE`).
const MENU_BLUR_MAX: u32 = 10;
const MENU_BLUR_DEFAULT: u32 = 5;
/// Sprint Window: up to 10 ticks, 7 until set.
const SPRINT_WINDOW_MAX: u32 = 10;
const SPRINT_WINDOW: u32 = 7;
/// Scroll Sensitivity's slider: hundredths of a power of ten from -2 to 1
/// (`Options.logMouse`).
const WHEEL_STEPS: (i32, i32) = (-200, 100);

/// Vanilla's Cloud Distance slider, in chunks.
const CLOUD_DISTANCE_MIN: u32 = 2;
const CLOUD_DISTANCE_MAX: u32 = 128;

/// The Clouds option's choices: its key in the file, its label.
const CLOUDS: [(CloudMode, &str, &str); 3] = [
    (CloudMode::Off, "off", "OFF"),
    (CloudMode::Fast, "fast", "Fast"),
    (CloudMode::Fancy, "fancy", "Fancy"),
];

/// The attack indicator's places: its key in the file, its label.
const INDICATORS: [(AttackIndicator, &str, &str); 3] = [
    (AttackIndicator::Off, "off", "OFF"),
    (AttackIndicator::Crosshair, "crosshair", "Crosshair"),
    (AttackIndicator::Hotbar, "hotbar", "Hotbar"),
];

/// See the module docs.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Present in step with the display (FIFO); off: as soon as a frame is ready.
    pub vsync: bool,
    /// Without VSync: show a frame the moment it is done, in the middle of a refresh; off:
    /// whole frames only, the newest at each refresh.
    pub tearing: bool,
    /// Automatically cap just below refresh rate when VSync is on and a VRR display is detected.
    pub vrr_auto_cap: bool,
    /// The frame limiter's rate (`None`: unlimited), a multiple of [`FPS_STEP`] up to
    /// [`FPS_MAX`].
    pub max_fps: Option<u32>,
    /// Borderless fullscreen on the window's display.
    pub fullscreen: bool,
    /// Graphics quality preset (`Auto` picks a tier from the GPU).
    pub quality_tier: QualityPreset,
    /// The frame-stats overlay (F3).
    pub frame_stats: bool,
    pub menu_size: MenuSize,
    /// No sliding, growing or gliding in the menus; fades stay.
    pub reduce_motion: bool,
    /// The last address typed into Direct Connect (vanilla's `lastServer`).
    pub last_server: String,
    /// The mouse's sensitivity (0 to 1, exactly as vanilla's `mouseSensitivity`) and
    /// inversion. Imported from vanilla's `options.txt` when the file has none.
    pub mouse: MouseOptions,
    pub game: GameOptions,
    /// The key bindings, and whether sneak and sprint toggle instead of being held
    /// (vanilla's `toggleCrouch`, `toggleSprint`). Imported from vanilla's `options.txt`
    /// when the file has no bindings.
    pub keys: KeyBinds,
    pub toggle_sneak: bool,
    pub toggle_sprint: bool,
    /// The volume sliders. Imported from vanilla's `options.txt` when the file has none.
    pub sound: SoundSettings,
    /// The chat's links open when clicked (vanilla's Web Links, `chatLinks`), asking first
    /// (Prompt on Links, `chatLinksPrompt`); both on by default. Imported from vanilla's
    /// `options.txt` when the file doesn't set them.
    pub chat_links: bool,
    pub chat_links_prompt: bool,
    /// Escape keeps what is typed in the chat as a draft (vanilla's Save Unsent Chats,
    /// `saveChatDrafts`). Imported from vanilla's `options.txt` when the file doesn't set
    /// it.
    pub save_chat_drafts: bool,
    /// Command suggestions show as a command is typed (vanilla's Command Suggestions,
    /// `autoSuggestions`, on by default); off, Tab shows them. Imported from vanilla's
    /// `options.txt` when the file doesn't set it.
    pub auto_suggestions: bool,
    /// Other players' messages show only when they can be verified: signed by their
    /// sender and not changed (vanilla's Only Show Secure Chat, `onlyShowSecureChat`, off
    /// by default).
    pub only_show_secure_chat: bool,
    /// What the chat lets in and shows (vanilla's Chat, `chatVisibility`: Shown,
    /// Commands Only or Hidden), told to the server too. Imported from vanilla's
    /// `options.txt` when the file doesn't set it.
    pub chat_visibility: ChatVisibility,
    /// Players' messages are held back this many seconds after the last one shown
    /// (vanilla's Chat Delay, `chatDelay`: 0 to 6 in tenths, none by default).
    pub chat_delay: f64,
    /// The creative inventory shows the operator's tab to an operator (vanilla's
    /// Operator Items Tab, `operatorItemsTab`, off by default).
    pub operator_items_tab: bool,
    /// Tooltips say how worn an item is, what it is and how many components it has
    /// (vanilla's `advancedItemTooltips`, which the debug key's F3 + H flips).
    pub advanced_tooltips: bool,
    /// The game pauses when the window has been out of focus a while (vanilla's
    /// `pauseOnLostFocus`, on by default, which F3 + P flips).
    pub pause_on_lost_focus: bool,
    /// Entities' hitboxes are drawn (vanilla's `entity_hitboxes` debug entry, which
    /// F3 + B flips; kept in `debug-profile.json` there).
    pub debug_entries: DebugEntries,
    /// The scale the debug screen is drawn at (`debugGuiScale`): -1 the GUI's, 0 half the
    /// largest that fits, else a scale.
    pub debug_gui_scale: i32,
    /// Attack and Use toggle instead of being held (vanilla's `toggleAttack`,
    /// `toggleUse`).
    pub toggle_attack: bool,
    pub toggle_use: bool,
    /// Ticks within which a second tap of forward starts a sprint (`sprintWindow`; 0:
    /// never).
    pub sprint_window: u32,
    /// Walking into a block a step too high jumps (vanilla's Auto-Jump, `autoJump`, off
    /// by default).
    pub auto_jump: bool,
    /// What the wheel's motion is multiplied by (`mouseWheelSensitivity`, 0.01 to 10,
    /// exactly as vanilla keeps it), and whether any motion counts as one notch
    /// (`discrete_mouse_scroll`).
    pub wheel_sensitivity: f64,
    pub discrete_scroll: bool,
    /// What of the skin is shown, and the main hand (Skin Customization).
    pub skin: SkinOptions,
    /// Servers may name the player in their status (`allowServerListing`).
    pub allow_server_listing: bool,
    /// The server list looks for games on the local network. Off at first on Windows and
    /// macOS, where the system asks the player as soon as a program does.
    pub look_for_lan: bool,
    /// How the chat is drawn: its opacities, size, spacing, width and heights.
    pub chat: ChatOptions,
    /// The colours picked last in Ruthenium Options' colour picker, newest first (at
    /// most [`RECENT`]). Kept here, not in a HUD profile: they are the player's, whatever
    /// profile is in use.
    pub recent_colours: Vec<u32>,
    /// The HUD profile the player chose (its file's name under `config/profiles`,
    /// without `.toml`): the one in use but where a profile is for the server joined.
    pub hud_profile: String,
    /// The HUD editor's grid and panel. Kept here, not in a HUD profile: they are how
    /// the player likes to edit, whatever profile is in use.
    pub hud_editor: HudEditorOptions,
    /// The modules are drawn in Ruthenium's space look (glass slabs and Nunito) where
    /// their own Space Style is on too (Ruthenium Options' Settings tab). Kept here: the
    /// player's look, whatever profile is in use.
    pub mods_space: bool,
    /// A new version that is ready is installed when Ruthenium starts (else only on the
    /// title's Restart to Update).
    pub update_on_restart: bool,
    /// The resource packs chosen on the packs screen (vanilla's `resourcePacks` and
    /// `incompatibleResourcePacks`; never imported from the launcher's `options.txt`).
    pub resource_packs: crate::local_packs::Selection,
    /// The game's language by its code (vanilla's `lang`, `en_us` until chosen): any
    /// code is kept, and one no pack offers reads as English, as in vanilla.
    pub language: String,
    /// The HUD's text in Unifont only, and an even GUI scale (vanilla's Force Unicode
    /// Font, `forceUnicodeFont`, off by default).
    pub force_unicode_font: bool,
    /// The fonts' Japanese forms of the characters Chinese and Japanese share (vanilla's
    /// Japanese Glyph Variants, `japaneseGlyphVariants`: on by default where the
    /// system's language is Japanese).
    pub japanese_glyph_variants: bool,
}

/// The longest language code kept (vanilla keeps any, but a pack's are at most 16).
const MAX_LANGUAGE: usize = 64;

/// Whether the system's language is Japanese (`Locale.getDefault().getLanguage()` is
/// `ja`): Japanese Glyph Variants is on by default then. The locale variables say so on
/// Unix; elsewhere this is false.
fn system_is_japanese() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .is_some_and(|v| {
            let lang = v.split(['_', '.', '@', '-']).next().unwrap_or("");
            lang.eq_ignore_ascii_case("ja")
        })
}

/// The HUD editor's grid (on or off, and how far apart its lines are, in GUI pixels) and
/// whether its panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HudEditorOptions {
    pub grid: bool,
    pub grid_size: u32,
    pub panel: bool,
}

impl Default for HudEditorOptions {
    fn default() -> HudEditorOptions {
        HudEditorOptions {
            grid: false,
            grid_size: 8,
            panel: true,
        }
    }
}

impl HudEditorOptions {
    /// The sizes the grid can have.
    pub const GRID_SIZES: [u32; 4] = ruthenium_ui::modern::GRID_SIZES;

    fn parse(t: Option<&toml::Table>) -> HudEditorOptions {
        let d = HudEditorOptions::default();
        let flag = |key: &str, d: bool| {
            t.and_then(|t| t.get(key))
                .and_then(toml::Value::as_bool)
                .unwrap_or(d)
        };
        HudEditorOptions {
            grid: flag("grid", d.grid),
            grid_size: t
                .and_then(|t| t.get("grid_size"))
                .and_then(toml::Value::as_integer)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| Self::GRID_SIZES.contains(v))
                .unwrap_or(d.grid_size),
            panel: flag("panel", d.panel),
        }
    }

    fn toml_section(&self) -> String {
        format!(
            "\n[hud_editor]\n\
             # The grid drags snap to (G), its lines {sizes:?} GUI pixels apart, and the\n\
             # editor's panel shown (H).\n\
             grid = {}\n\
             grid_size = {}\n\
             panel = {}\n",
            self.grid,
            self.grid_size,
            self.panel,
            sizes = Self::GRID_SIZES,
        )
    }
}

/// Skin Customization: the parts of the skin shown (`PlayerModelPart`'s bits: cape,
/// jacket, left sleeve, right sleeve, left and right pants leg, hat) and the main hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkinOptions {
    pub parts: u8,
    pub left_handed: bool,
}

impl Default for SkinOptions {
    fn default() -> SkinOptions {
        SkinOptions {
            parts: 0x7F,
            left_handed: false,
        }
    }
}

/// The skin's parts by bit: their keys in the file (and in vanilla's `modelPart_` lines),
/// and their names (`options.modelPart.*`).
const MODEL_PARTS: [(&str, &str); 7] = [
    ("cape", "Cape"),
    ("jacket", "Jacket"),
    ("left_sleeve", "Left Sleeve"),
    ("right_sleeve", "Right Sleeve"),
    ("left_pants_leg", "Left Pant Leg"),
    ("right_pants_leg", "Right Pant Leg"),
    ("hat", "Hat"),
];

/// The Music Toast option (`MusicToastDisplayState`): where the song playing is named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MusicToast {
    #[default]
    Never,
    /// In the Game Menu while a song plays.
    Pause,
    /// There, and in a toast as a song starts.
    PauseAndToast,
}

impl MusicToast {
    pub const ALL: [MusicToast; 3] = [
        MusicToast::Never,
        MusicToast::Pause,
        MusicToast::PauseAndToast,
    ];

    /// As `options.txt` writes it (`getSerializedName`).
    pub fn name(self) -> &'static str {
        match self {
            MusicToast::Never => "never",
            MusicToast::Pause => "pause",
            MusicToast::PauseAndToast => "pause_and_toast",
        }
    }

    pub fn from_name(name: &str) -> Option<MusicToast> {
        MusicToast::ALL.into_iter().find(|t| t.name() == name)
    }

    /// Its name on the Sound page: vanilla's "Never", "Pause Menu" and "Pause Menu and
    /// Toast", short enough to sit side by side (Ruthenium's words, so not translated).
    fn label(self) -> &'static str {
        match self {
            MusicToast::Never => "Never",
            MusicToast::Pause => "Game Menu",
            MusicToast::PauseAndToast => "Menu + Toast",
        }
    }

    /// `renderInPauseScreen`.
    pub fn in_pause_menu(self) -> bool {
        self != MusicToast::Never
    }

    /// `renderToast`.
    pub fn toasts(self) -> bool {
        self == MusicToast::PauseAndToast
    }
}

/// The Music Frequency option's choices, as the screen names them.
fn frequency_label(f: MusicFrequency) -> &'static str {
    match f {
        MusicFrequency::Default => "Default",
        MusicFrequency::Frequent => "Frequent",
        MusicFrequency::Constant => "Constant",
    }
}

/// Vanilla's volume sliders (`soundCategory_*`): any value from 0 to 1, kept exactly;
/// and its music options (`musicFrequency`, `musicToast`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundSettings {
    pub volumes: [f64; SoundSource::COUNT],
    pub music_frequency: MusicFrequency,
    pub music_toast: MusicToast,
}

impl Default for SoundSettings {
    fn default() -> SoundSettings {
        SoundSettings {
            volumes: [1.0; SoundSource::COUNT],
            music_frequency: MusicFrequency::Default,
            music_toast: MusicToast::Never,
        }
    }
}

impl SoundSettings {
    /// As the engine takes them (vanilla's `floatValue`).
    pub fn volumes(&self) -> Volumes {
        Volumes(self.volumes.map(|v| v as f32))
    }

    fn parse(t: Option<&toml::Table>) -> SoundSettings {
        let mut s = SoundSettings::default();
        for source in SoundSource::ALL {
            let v = match t.and_then(|t| t.get(source.name())) {
                Some(toml::Value::Float(v)) => *v,
                Some(toml::Value::Integer(n)) => *n as f64,
                _ => continue,
            };
            if (0.0..=1.0).contains(&v) {
                s.volumes[source.index()] = v;
            }
        }
        let named = |key| t.and_then(|t| t.get(key)).and_then(toml::Value::as_str);
        if let Some(f) = named("music_frequency").and_then(MusicFrequency::from_name) {
            s.music_frequency = f;
        }
        if let Some(m) = named("music_toast").and_then(MusicToast::from_name) {
            s.music_toast = m;
        }
        s
    }

    /// `getFinalSoundSourceVolume(MUSIC)`: the music's slider times the master's.
    pub fn final_music_volume(&self) -> f64 {
        self.volumes[SoundSource::Music.index()] * self.volumes[SoundSource::Master.index()]
    }

    fn toml_section(&self) -> String {
        let mut s =
            "\n[sound]\n# Each category's volume, 0 to 1, as vanilla's soundCategory_ options.\n"
                .to_owned();
        for source in SoundSource::ALL {
            s.push_str(&format!(
                "{} = {:?}\n",
                source.name(),
                self.volumes[source.index()]
            ));
        }
        s.push_str(&format!(
            "# How often music plays in a world (DEFAULT, FREQUENT or CONSTANT), and where the\n\
             # song playing is named (never, pause or pause_and_toast).\n\
             music_frequency = \"{}\"\nmusic_toast = \"{}\"\n",
            self.music_frequency.name(),
            self.music_toast.name()
        ));
        s
    }
}

/// A volume slider's label and what it says it does.
fn volume_label(s: SoundSource) -> (&'static str, &'static str) {
    match s {
        SoundSource::Master => ("Master Volume", "Every sound"),
        SoundSource::Music => ("Music", "The game's music"),
        SoundSource::Records => ("Jukebox/Note Blocks", "Records and note blocks"),
        SoundSource::Weather => ("Weather", "Rain and thunder"),
        SoundSource::Blocks => ("Blocks", "Blocks placed, broken and used"),
        SoundSource::Hostile => ("Hostile Mobs", "Monsters"),
        SoundSource::Neutral => ("Friendly Mobs", "Animals and villagers"),
        SoundSource::Players => ("Players", "Steps, hits and eating"),
        SoundSource::Ambient => ("Ambient/Environment", "Caves and surroundings"),
        SoundSource::Voice => ("Narrator/Voice", "The narrator"),
        SoundSource::Ui => ("UI", "Menu clicks"),
    }
}

/// The debug screen's entries as the file has them; a file from before there were any
/// may say that the hitboxes are drawn.
fn debug_entries(controls: Option<&toml::Table>) -> DebugEntries {
    let get = |key: &str| controls.and_then(|t| t.get(key));
    if let Some(saved) = get("debug_entries").and_then(toml::Value::as_str) {
        return DebugEntries::load(saved);
    }
    let mut entries = DebugEntries::default();
    if get("debug_hitboxes").and_then(toml::Value::as_bool) == Some(true) {
        entries.set_status(HITBOXES, DebugEntryStatus::AlwaysOn);
    }
    entries
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            vsync: true,
            tearing: true,
            vrr_auto_cap: true,
            max_fps: None,
            fullscreen: false,
            quality_tier: QualityPreset::Auto,
            frame_stats: false,
            menu_size: MenuSize::Default,
            reduce_motion: false,
            last_server: String::new(),
            mouse: MouseOptions::DEFAULT,
            game: GameOptions::default(),
            keys: KeyBinds::DEFAULT,
            toggle_sneak: false,
            toggle_sprint: false,
            sound: SoundSettings::default(),
            chat_links: true,
            chat_links_prompt: true,
            save_chat_drafts: false,
            auto_suggestions: true,
            only_show_secure_chat: false,
            chat_visibility: ChatVisibility::Full,
            chat_delay: 0.0,
            operator_items_tab: false,
            advanced_tooltips: false,
            pause_on_lost_focus: true,
            debug_entries: DebugEntries::default(),
            debug_gui_scale: 0,
            toggle_attack: false,
            toggle_use: false,
            sprint_window: SPRINT_WINDOW,
            auto_jump: false,
            wheel_sensitivity: 1.0,
            discrete_scroll: false,
            skin: SkinOptions::default(),
            allow_server_listing: true,
            look_for_lan: !cfg!(any(windows, target_os = "macos")),
            chat: ChatOptions::default(),
            recent_colours: Vec::new(),
            hud_profile: ruthenium_mods::profile::DEFAULT_STEM.into(),
            hud_editor: HudEditorOptions::default(),
            mods_space: true,
            update_on_restart: true,
            resource_packs: crate::local_packs::Selection::default(),
            language: ruthenium_assets::lang::DEFAULT_CODE.to_owned(),
            force_unicode_font: false,
            japanese_glyph_variants: system_is_japanese(),
        }
    }
}

/// What can be set on a settings screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    FrameStats,
    ReduceMotion,
    Fov,
    GuiScale,
    MenuSize,
    Vsync,
    Tearing,
    VrrAutoCap,
    MaxFps,
    Fullscreen,
    QualityTier,
    AttackIndicator,
    ViewBobbing,
    EntityShadows,
    Vignette,
    Sensitivity,
    InvertX,
    InvertY,
    ToggleSneak,
    ToggleSprint,
    DamageTilt,
    FovEffects,
    DarknessEffects,
    DistortionEffects,
    GlintSpeed,
    GlintStrength,
    Clouds,
    CloudDistance,
    Weather,
    WeatherRadius,
    MenuBackgroundBlur,
    Particles,
    /// A key binding.
    Key(Action),
    /// The heading over a category of key bindings.
    KeyHeading(Category),
    /// Reset Keys: every binding back to its default.
    ResetKeys,
    /// A category's volume.
    Volume(SoundSource),
    ChatLinks,
    ChatLinksPrompt,
    MusicFrequency,
    MusicToast,
    SaveChatDrafts,
    Brightness,
    RenderDistance,
    BiomeBlend,
    EntityDistance,
    ChunkFade,
    HighContrastOutline,
    HideLightningFlashes,
    SmoothLighting,
    ToggleAttack,
    ToggleUse,
    AutoJump,
    SprintWindow,
    WheelSensitivity,
    DiscreteScroll,
    OperatorItemsTab,
    /// A part of the skin shown or not, by its bit.
    ModelPart(u8),
    MainHand,
    AllowServerListing,
    ChatOpacity,
    TextBackgroundOpacity,
    /// Text Background: Chat or Everywhere (`backgroundForChatOnly`).
    TextBackground,
    ChatScale,
    ChatLineSpacing,
    ChatWidth,
    ChatHeightFocused,
    ChatHeightUnfocused,
    AutoSuggestions,
    OnlyShowSecureChat,
    ChatVisibility,
    ChatColors,
    ChatDelay,
    /// Language...: the Language screen (`OptionsScreen`'s button).
    Language,
    ForceUnicodeFont,
    JapaneseGlyphVariants,
    /// A heading over the rows after it, in Ruthenium's own words.
    Group(&'static str),
}

/// The Controls page's rows before the key bindings: the mouse's (`MouseSettingsScreen`),
/// then `ControlsScreen`'s (what is held or toggled, then the rest), then Reset Keys, each
/// group under its heading.
const CONTROLS_HEAD: [Row; 17] = [
    Row::Group("Mouse"),
    Row::Sensitivity,
    Row::WheelSensitivity,
    Row::DiscreteScroll,
    Row::InvertX,
    Row::InvertY,
    Row::Group("Hold or Toggle"),
    Row::ToggleSneak,
    Row::ToggleSprint,
    Row::ToggleAttack,
    Row::ToggleUse,
    Row::Group("Extras"),
    Row::AutoJump,
    Row::SprintWindow,
    Row::OperatorItemsTab,
    Row::Group("Key Binds"),
    Row::ResetKeys,
];

/// The Controls page: the mouse, Sneak, Sprint, Attack and Use (hold or toggle),
/// Auto-Jump, the sprint window and the operator tab, Reset Keys, then every key binding under its
/// heading in the order vanilla lists them.
const CONTROLS: [Row; CONTROLS_HEAD.len() + Category::ALL.len() + keybinds::COUNT] = {
    let mut rows = [Row::Sensitivity; CONTROLS_HEAD.len() + Category::ALL.len() + keybinds::COUNT];
    let mut h = 0;
    while h < CONTROLS_HEAD.len() {
        rows[h] = CONTROLS_HEAD[h];
        h += 1;
    }
    let (mut n, mut i) = (CONTROLS_HEAD.len(), 0);
    let mut last = None;
    while i < keybinds::COUNT {
        let a = Action::SORTED[i];
        let c = a.category();
        let new = match last {
            Some(l) => l as u8 != c as u8,
            None => true,
        };
        if new {
            rows[n] = Row::KeyHeading(c);
            n += 1;
            last = Some(c);
        }
        rows[n] = Row::Key(a);
        n += 1;
        i += 1;
    }
    rows
};

/// What the Controls page names keys and bindings with: the game's language where it
/// is loaded (else Ruthenium's own words), and what the keyboard's layout calls a key
/// (by scancode).
#[derive(Clone, Copy)]
#[allow(missing_debug_implementations)]
pub struct KeyNaming<'a> {
    pub lang: Option<&'a dyn Lang>,
    pub system: &'a dyn Fn(i32) -> Option<String>,
    /// The language chosen, as the Language screen names it.
    pub language: &'a str,
}

impl KeyNaming<'_> {
    /// No language, no layout.
    pub const PLAIN: KeyNaming<'static> = KeyNaming {
        lang: None,
        system: &|_| None,
        language: "English (US)",
    };

    fn action(&self, a: Action) -> String {
        self.lang
            .and_then(|l| l.get(a.name()))
            .unwrap_or(a.label())
            .to_owned()
    }

    fn category(&self, c: Category) -> String {
        self.lang
            .and_then(|l| l.get(&c.lang_key()))
            .unwrap_or(c.label())
            .to_owned()
    }

    fn key(&self, key: Key) -> String {
        let system = match key {
            Key::Keyboard(v) => (self.system)(v),
            Key::Mouse(_) => None,
        };
        keybinds::key_display(key, system.as_deref(), self.lang)
    }
}

/// A titled group of rows.
pub type Group = (&'static str, &'static [Row]);

/// Every setting, in the Options window's sections and under their headings: Video
/// (FOV from the options screen itself, then `VideoSettingsScreen`'s, by what they are
/// about), Sound, Controls, Chat, Accessibility, Skin and Language, then the packs and
/// online apart. Ruthenium's own are among them where a player would look for them (Menu
/// Size beside GUI Scale, Frame Stats among the display's, Reduce Motion first on
/// Accessibility). A few stand in two sections, as vanilla has them on two screens.
pub const GAME: [Group; 9] = [
    (
        "Video",
        &[
            Row::Group("Display"),
            Row::Fov,
            Row::MaxFps,
            Row::Vsync,
            Row::Tearing,
            Row::VrrAutoCap,
            Row::Fullscreen,
            Row::GuiScale,
            Row::MenuSize,
            Row::FrameStats,
            Row::Group("World"),
            Row::QualityTier,
            Row::RenderDistance,
            Row::EntityDistance,
            Row::Brightness,
            Row::Clouds,
            Row::CloudDistance,
            Row::Particles,
            Row::BiomeBlend,
            Row::SmoothLighting,
            Row::EntityShadows,
            Row::Weather,
            Row::WeatherRadius,
            Row::ChunkFade,
            Row::Group("Interface"),
            Row::Vignette,
            Row::AttackIndicator,
            Row::MenuBackgroundBlur,
        ],
    ),
    (
        "Sound",
        &[
            Row::Group("Volume"),
            Row::Volume(SoundSource::Master),
            Row::Volume(SoundSource::Music),
            Row::Volume(SoundSource::Records),
            Row::Volume(SoundSource::Weather),
            Row::Volume(SoundSource::Blocks),
            Row::Volume(SoundSource::Hostile),
            Row::Volume(SoundSource::Neutral),
            Row::Volume(SoundSource::Players),
            Row::Volume(SoundSource::Ambient),
            Row::Volume(SoundSource::Voice),
            Row::Volume(SoundSource::Ui),
            Row::Group("Music"),
            Row::MusicFrequency,
            Row::MusicToast,
        ],
    ),
    ("Controls", &CONTROLS),
    (
        "Chat",
        &[
            Row::Group("Chat"),
            Row::ChatVisibility,
            Row::ChatColors,
            Row::ChatLinks,
            Row::ChatLinksPrompt,
            Row::AutoSuggestions,
            Row::OnlyShowSecureChat,
            Row::SaveChatDrafts,
            Row::Group("Look"),
            Row::ChatOpacity,
            Row::TextBackgroundOpacity,
            Row::ChatScale,
            Row::ChatLineSpacing,
            Row::ChatDelay,
            Row::ChatWidth,
            Row::ChatHeightFocused,
            Row::ChatHeightUnfocused,
        ],
    ),
    (
        "Accessibility",
        &[
            Row::Group("Motion"),
            Row::ReduceMotion,
            Row::ViewBobbing,
            Row::DistortionEffects,
            Row::FovEffects,
            Row::DarknessEffects,
            Row::DamageTilt,
            Row::Group("Seeing"),
            Row::HideLightningFlashes,
            Row::HighContrastOutline,
            Row::GlintSpeed,
            Row::GlintStrength,
            Row::MenuBackgroundBlur,
            Row::Group("Text"),
            Row::TextBackground,
            Row::TextBackgroundOpacity,
            Row::ChatOpacity,
            Row::ChatLineSpacing,
            Row::ChatDelay,
        ],
    ),
    (
        "Skin",
        &[
            Row::Group("Shown Parts"),
            Row::ModelPart(0),
            Row::ModelPart(1),
            Row::ModelPart(2),
            Row::ModelPart(3),
            Row::ModelPart(4),
            Row::ModelPart(5),
            Row::ModelPart(6),
            Row::Group("Hand"),
            Row::MainHand,
        ],
    ),
    // (`LanguageSelectScreen`, and its Font Settings' `FontOptionsScreen`.)
    (
        "Language",
        &[
            Row::Language,
            Row::Group("Font"),
            Row::ForceUnicodeFont,
            Row::JapaneseGlyphVariants,
        ],
    ),
    // (The packs' lists: the Options window draws them in the pane.)
    ("Resources", &[]),
    ("Online", &[Row::AllowServerListing]),
];

/// Where the Options window's sections stand apart from the others under a line: the
/// packs and online.
pub const GAME_APART: usize = 7;

/// The rows of some groups, in the order a screen counts them.
pub fn rows_of(groups: &[Group]) -> Vec<Row> {
    groups.iter().flat_map(|g| g.1).copied().collect()
}

/// The rows of some groups that show only while another has some values, counted as
/// [`rows_of`] does: how far out the clouds and the weather go, while there are any.
pub fn row_conditions(groups: &[Group]) -> Vec<RowWhen> {
    // (Clouds: any of its choices but Off, the first.)
    let shown_when: [(Row, Row, &[usize]); 2] = [
        (Row::CloudDistance, Row::Clouds, &[1, 2]),
        (Row::WeatherRadius, Row::Weather, &[1]),
    ];
    let rows = rows_of(groups);
    let place = |row| rows.iter().position(|&r| r == row);
    shown_when
        .iter()
        .filter_map(|&(row, on, values)| {
            Some(RowWhen {
                row: place(row)?,
                on: place(on)?,
                values: values.to_vec(),
            })
        })
        .collect()
}

/// The frame-rate slider's steps: 10, 20, ... 250, then Unlimited.
const FPS_STEPS: usize = (FPS_MAX / FPS_STEP) as usize + 1;

/// The longest Direct Connect address kept (vanilla's address field limit).
const MAX_SERVER: usize = ruthenium_net::server_list::MAX_ADDRESS;

/// Vanilla's text of `key` in the menus' language, else `english`.
fn own(key: &str, english: &str) -> String {
    ruthenium_ui::lang::lookup(key).unwrap_or_else(|| english.to_owned())
}

/// The translation keys of a row's label and of the line under it, where they are
/// vanilla's words (Ruthenium's own stay English).
fn row_keys(row: Row) -> (Option<&'static str>, Option<&'static str>) {
    let label = match row {
        Row::Fov => "options.fov",
        Row::GuiScale => "options.guiScale",
        Row::Vsync => "options.vsync",
        Row::MaxFps => "options.framerateLimit",
        Row::Fullscreen => "options.fullscreen",
        Row::AttackIndicator => "options.attackIndicator",
        Row::ViewBobbing => "options.viewBobbing",
        Row::EntityShadows => "options.entityShadows",
        Row::Vignette => "options.vignette",
        Row::Sensitivity => "options.sensitivity",
        Row::InvertX => "options.invertMouseX",
        Row::InvertY => "options.invertMouseY",
        Row::ToggleSneak => "key.sneak",
        Row::ToggleSprint => "key.sprint",
        Row::ToggleAttack => "key.attack",
        Row::ToggleUse => "key.use",
        Row::DamageTilt => "options.damageTiltStrength",
        Row::FovEffects => "options.fovEffectScale",
        Row::DarknessEffects => "options.darknessEffectScale",
        Row::DistortionEffects => "options.screenEffectScale",
        Row::GlintSpeed => "options.glintSpeed",
        Row::GlintStrength => "options.glintStrength",
        Row::Clouds => "options.renderClouds",
        Row::CloudDistance => "options.renderCloudsDistance",
        // (Vanilla has no such option; its word for the weather's sounds says it.)
        Row::Weather => "soundCategory.weather",
        Row::WeatherRadius => "options.weatherRadius",
        Row::MenuBackgroundBlur => "options.accessibility.menu_background_blurriness",
        Row::Particles => "options.particles",
        Row::ChatLinks => "options.chat.links",
        Row::ChatLinksPrompt => "options.chat.links.prompt",
        Row::MusicFrequency => "options.music_frequency",
        Row::MusicToast => "options.musicToast",
        Row::SaveChatDrafts => "options.chat.drafts",
        Row::Brightness => "options.gamma",
        Row::RenderDistance => "options.renderDistance",
        Row::BiomeBlend => "options.biomeBlendRadius",
        Row::EntityDistance => "options.entityDistanceScaling",
        Row::ChunkFade => "options.chunkFade",
        Row::HighContrastOutline => "options.accessibility.high_contrast_block_outline",
        Row::HideLightningFlashes => "options.hideLightningFlashes",
        Row::SmoothLighting => "options.ao",
        Row::AutoJump => "options.autoJump",
        Row::SprintWindow => "options.sprintWindow",
        Row::WheelSensitivity => "options.mouseWheelSensitivity",
        Row::DiscreteScroll => "options.discrete_mouse_scroll",
        Row::OperatorItemsTab => "options.operatorItemsTab",
        Row::ModelPart(bit) => match bit {
            0 => "options.modelPart.cape",
            1 => "options.modelPart.jacket",
            2 => "options.modelPart.left_sleeve",
            3 => "options.modelPart.right_sleeve",
            4 => "options.modelPart.left_pants_leg",
            5 => "options.modelPart.right_pants_leg",
            _ => "options.modelPart.hat",
        },
        Row::MainHand => "options.mainHand",
        Row::AllowServerListing => "options.allowServerListing",
        Row::ChatOpacity => "options.chat.opacity",
        Row::TextBackgroundOpacity => "options.accessibility.text_background_opacity",
        Row::TextBackground => "options.accessibility.text_background",
        Row::ChatScale => "options.chat.scale",
        Row::ChatLineSpacing => "options.chat.line_spacing",
        Row::ChatWidth => "options.chat.width",
        Row::ChatHeightFocused => "options.chat.height.focused",
        Row::ChatHeightUnfocused => "options.chat.height.unfocused",
        Row::AutoSuggestions => "options.autoSuggestCommands",
        Row::OnlyShowSecureChat => "options.onlyShowSecureChat",
        Row::ChatVisibility => "options.chat.visibility",
        Row::ChatColors => "options.chat.color",
        Row::Volume(s) => match s {
            SoundSource::Master => "soundCategory.master",
            SoundSource::Music => "soundCategory.music",
            SoundSource::Records => "soundCategory.record",
            SoundSource::Weather => "soundCategory.weather",
            SoundSource::Blocks => "soundCategory.block",
            SoundSource::Hostile => "soundCategory.hostile",
            SoundSource::Neutral => "soundCategory.neutral",
            SoundSource::Players => "soundCategory.player",
            SoundSource::Ambient => "soundCategory.ambient",
            SoundSource::Voice => "soundCategory.voice",
            SoundSource::Ui => "soundCategory.ui",
        },
        Row::Language => "options.language.title",
        Row::ForceUnicodeFont => "options.forceUnicodeFont",
        Row::JapaneseGlyphVariants => "options.japaneseGlyphVariants",
        Row::FrameStats
        | Row::Tearing
        | Row::VrrAutoCap
        | Row::QualityTier
        | Row::ReduceMotion
        | Row::MenuSize
        | Row::ChatDelay
        | Row::Key(_)
        | Row::KeyHeading(_)
        | Row::Group(_)
        | Row::ResetKeys => return (None, None),
    };
    let detail = match row {
        Row::SaveChatDrafts => Some("options.chat.drafts.tooltip"),
        Row::HighContrastOutline => {
            Some("options.accessibility.high_contrast_block_outline.tooltip")
        }
        Row::JapaneseGlyphVariants => Some("options.japaneseGlyphVariants.tooltip"),
        _ => None,
    };
    (Some(label), detail)
}

/// The translation key of one of a row's values, where it is vanilla's word for it.
fn value_key(row: Row, english: &str) -> Option<&'static str> {
    Some(match (row, english) {
        (_, "OFF") => "options.off",
        (Row::Fov, "Normal") => "options.fov.min",
        (Row::Fov, "Quake Pro") => "options.fov.max",
        (Row::GuiScale, "Auto") => "options.guiScale.auto",
        (Row::MaxFps, "Unlimited") => "options.framerateLimit.max",
        (Row::AttackIndicator, "Crosshair") => "options.attack.crosshair",
        (Row::AttackIndicator, "Hotbar") => "options.attack.hotbar",
        (Row::Sensitivity, "*yawn*") => "options.sensitivity.min",
        (Row::Sensitivity, "HYPERSPEED!!!") => "options.sensitivity.max",
        (Row::ToggleSneak | Row::ToggleSprint | Row::ToggleAttack | Row::ToggleUse, "Hold") => {
            "options.key.hold"
        }
        (Row::ToggleSneak | Row::ToggleSprint | Row::ToggleAttack | Row::ToggleUse, "Toggle") => {
            "options.key.toggle"
        }
        (Row::Clouds, "Fast") => "options.clouds.fast",
        (Row::Clouds, "Fancy") => "options.clouds.fancy",
        (Row::Particles, "All") => "options.particles.all",
        (Row::Particles, "Decreased") => "options.particles.decreased",
        (Row::Particles, "Minimal") => "options.particles.minimal",
        (Row::Brightness, "Moody") => "options.gamma.min",
        (Row::Brightness, "Default") => "options.gamma.default",
        (Row::Brightness, "Bright") => "options.gamma.max",
        (Row::BiomeBlend, "OFF (Fastest)") => "options.biomeBlendRadius.1",
        (Row::BiomeBlend, "3x3 (Fast)") => "options.biomeBlendRadius.3",
        (Row::BiomeBlend, "5x5 (Normal)") => "options.biomeBlendRadius.5",
        (Row::BiomeBlend, "7x7 (High)") => "options.biomeBlendRadius.7",
        (Row::BiomeBlend, "9x9 (Very High)") => "options.biomeBlendRadius.9",
        (Row::BiomeBlend, "11x11 (Extreme)") => "options.biomeBlendRadius.11",
        (Row::BiomeBlend, "13x13 (Showoff)") => "options.biomeBlendRadius.13",
        (Row::BiomeBlend, "15x15 (Maximum)") => "options.biomeBlendRadius.15",
        (Row::ChunkFade | Row::ChatDelay, "None") => "gui.none",
        (Row::MainHand, "Left") => "options.mainHand.left",
        (Row::MainHand, "Right") => "options.mainHand.right",
        (Row::TextBackground, "Chat") => "options.accessibility.text_background.chat",
        (Row::TextBackground, "Everywhere") => "options.accessibility.text_background.everywhere",
        (Row::ChatVisibility, "Shown") => "options.chat.visibility.full",
        (Row::ChatVisibility, "Commands Only") => "options.chat.visibility.system",
        (Row::ChatVisibility, "Hidden") => "options.chat.visibility.hidden",
        (Row::MusicFrequency, "Default") => "options.music_frequency.default",
        (Row::MusicFrequency, "Frequent") => "options.music_frequency.frequent",
        (Row::MusicFrequency, "Constant") => "options.music_frequency.constant",
        _ => return None,
    })
}

/// A page's title: the title of vanilla's screen it stands for, by its translation key,
/// its English, and the short name the Options window gives it (`None`: Ruthenium's own).
fn group_key(name: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match name {
        "Video" => ("options.videoTitle", "Video Settings", "Video"),
        "Controls" => ("controls.title", "Controls", "Controls"),
        "Online" => ("options.online.title", "Online Options", "Online"),
        "Accessibility" => (
            "options.accessibility.title",
            "Accessibility Settings",
            "Accessibility",
        ),
        "Sound" => ("options.sounds.title", "Music & Sound Options", "Sound"),
        "Chat" => ("options.chat.title", "Chat Settings", "Chat"),
        "Skin" => (
            "options.skinCustomisation.title",
            "Skin Customization",
            "Skin",
        ),
        "Language" => ("options.language.title", "Language", "Language"),
        "Resources" => (
            "resourcePack.title",
            "Select Resource Packs",
            "Resource Packs",
        ),
        _ => return None,
    })
}

/// A section's title: its short name (Video, not Video Settings), unless the menus speak
/// another language than English, where vanilla's title of the screen is taken.
fn section_title(name: &str) -> String {
    match group_key(name) {
        Some((key, english, short)) => match ruthenium_ui::lang::lookup(key) {
            Some(t) if t != english => t,
            _ => short.to_owned(),
        },
        None => name.to_owned(),
    }
}

/// Performance-impact hover tooltip for Video Settings rows.
fn row_tooltip(row: Row) -> Option<SettingTooltip> {
    let (impact, text) = match row {
        Row::QualityTier => (
            Impact::High,
            "Switches multiple visual settings and renderer quality options at once. Auto picks a tier for your GPU.",
        ),
        Row::RenderDistance => (
            Impact::High,
            "Draws quadratically more terrain chunks and increases RAM, VRAM, and chunk-meshing work.",
        ),
        Row::EntityDistance => (
            Impact::Moderate,
            "Controls how far away mobs, players, and block entities are drawn in busy areas.",
        ),
        Row::Clouds => (
            Impact::Low,
            "Off, flat 2D, or 3D volumetric clouds. Fancy adds modest sky overdraw on integrated GPUs.",
        ),
        Row::CloudDistance => (
            Impact::Low,
            "How far the cloud layer extends across the sky; minor extra sky draw cost.",
        ),
        Row::Particles => (
            Impact::Moderate,
            "Limits particle counts during combat, rain, and explosions to avoid frame spikes.",
        ),
        Row::BiomeBlend => (
            Impact::Moderate,
            "Smooths grass, leaf, and water tints across biome borders; increases chunk-meshing time.",
        ),
        Row::SmoothLighting => (
            Impact::Low,
            "Per-corner ambient occlusion on blocks; small chunk-meshing cost, no per-frame GPU cost.",
        ),
        Row::EntityShadows => (
            Impact::Low,
            "Soft shadow quads beneath nearby entities; minor fillrate cost in large crowds.",
        ),
        Row::Weather => (
            Impact::Moderate,
            "Draws falling rain and snow and the splashes of rain. Off saves fillrate during storms.",
        ),
        Row::WeatherRadius => (
            Impact::Moderate,
            "Rain and snow column count around the camera; noticeable fillrate cost during storms.",
        ),
        Row::ChunkFade => (
            Impact::Low,
            "Smoothly fades newly loaded chunks in over time; negligible GPU cost.",
        ),
        Row::Vignette => (
            Impact::Moderate,
            "Full-screen darkening around the edges; turning it off saves fillrate on weak integrated GPUs.",
        ),
        Row::MenuBackgroundBlur => (
            Impact::Moderate,
            "Quarter-resolution blur behind game dialogs while menus are open.",
        ),
        Row::Vsync => (
            Impact::Low,
            "Syncs frames to display refresh to prevent tearing; adds latency on fixed-refresh screens.",
        ),
        Row::Tearing => (
            Impact::High,
            "With VSync off, shows each frame the moment it is done. Off shows whole frames only. Which is faster in fullscreen depends on the desktop and the display, by a lot: try both.",
        ),
        Row::VrrAutoCap => (
            Impact::Low,
            "Caps frame rate just below refresh on VRR displays to stay tear-free with minimal latency.",
        ),
        Row::MaxFps => (
            Impact::Low,
            "Caps maximum frame rate to reduce GPU load, heat, and fan noise.",
        ),
        Row::Fov => (
            Impact::Low,
            "Wider field of view shows slightly more terrain and entities per frame.",
        ),
        Row::Brightness => (
            Impact::Low,
            "Adjusts lightmap gamma in dark areas; no performance cost.",
        ),
        _ => return None,
    };
    Some(SettingTooltip {
        impact,
        text: text.to_owned(),
    })
}

impl Settings {
    /// Reads `text` (a `client.toml`); anything missing or unusable takes its default.
    pub fn parse(text: &str) -> Result<Settings, String> {
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
        let d = Settings::default();
        let section = |name: &str| table.get(name).and_then(toml::Value::as_table);
        let sound = SoundSettings::parse(section("sound"));
        let (display, interface, multiplayer, controls, game) = (
            section("display"),
            section("interface"),
            section("multiplayer"),
            section("controls"),
            section("game"),
        );
        let chat = section("chat");
        fn get<'a>(t: Option<&'a toml::Table>, key: &str) -> Option<&'a toml::Value> {
            t.and_then(|t| t.get(key))
        }
        let flag = |t, key, default| {
            get(t, key)
                .and_then(toml::Value::as_bool)
                .unwrap_or(default)
        };
        fn float(t: Option<&toml::Table>, key: &str) -> Option<f64> {
            match get(t, key)? {
                toml::Value::Float(v) => Some(*v),
                toml::Value::Integer(n) => Some(*n as f64),
                _ => None,
            }
        }
        let max_fps = match get(display, "max_fps") {
            Some(toml::Value::String(s)) if s == "unlimited" => None,
            Some(toml::Value::Integer(n)) => u32::try_from(*n)
                .ok()
                .map(|n| (n / FPS_STEP * FPS_STEP).clamp(FPS_STEP, FPS_MAX)),
            _ => d.max_fps,
        };
        let quality_tier = get(display, "quality_tier")
            .and_then(toml::Value::as_str)
            .and_then(QualityPreset::parse_key)
            .unwrap_or(d.quality_tier);
        let menu_size = get(interface, "menu_size")
            .and_then(toml::Value::as_str)
            .and_then(|s| MenuSize::ALL.into_iter().find(|m| m.key() == s))
            .unwrap_or(d.menu_size);
        let last_server = get(multiplayer, "last_server")
            .and_then(toml::Value::as_str)
            .filter(|s| s.encode_utf16().count() <= MAX_SERVER)
            .map_or(d.last_server, str::to_owned);
        let sensitivity = match get(controls, "mouse_sensitivity") {
            Some(toml::Value::Float(v)) => Some(*v),
            Some(toml::Value::Integer(n)) => Some(*n as f64),
            _ => None,
        }
        .filter(|v| (0.0..=1.0).contains(v))
        .unwrap_or(d.mouse.sensitivity);
        let mouse = MouseOptions {
            sensitivity,
            invert_x: flag(controls, "invert_mouse_x", d.mouse.invert_x),
            invert_y: flag(controls, "invert_mouse_y", d.mouse.invert_y),
        };
        let number = |key, range: std::ops::RangeInclusive<u32>, default| {
            get(game, key)
                .and_then(toml::Value::as_integer)
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| range.contains(n))
                .unwrap_or(default)
        };
        let g = d.game;
        let game = GameOptions {
            fov: number("fov", FOV_MIN..=FOV_MAX, g.fov),
            gui_scale: number("gui_scale", 0..=GUI_SCALE_MAX, g.gui_scale),
            view_bobbing: flag(game, "view_bobbing", g.view_bobbing),
            entity_shadows: flag(game, "entity_shadows", g.entity_shadows),
            vignette: flag(game, "vignette", g.vignette),
            attack_indicator: get(game, "attack_indicator")
                .and_then(toml::Value::as_str)
                .and_then(|s| INDICATORS.into_iter().find(|i| i.1 == s))
                .map_or(g.attack_indicator, |i| i.0),
            damage_tilt: number("damage_tilt", 0..=100, g.damage_tilt),
            fov_effects: number("fov_effects", 0..=100, g.fov_effects),
            darkness_effects: number("darkness_effects", 0..=100, g.darkness_effects),
            distortion_effects: number("distortion_effects", 0..=100, g.distortion_effects),
            glint_speed: number("glint_speed", 0..=100, g.glint_speed),
            glint_strength: number("glint_strength", 0..=100, g.glint_strength),
            clouds: get(game, "clouds")
                .and_then(toml::Value::as_str)
                .and_then(|s| CLOUDS.into_iter().find(|c| c.1 == s))
                .map_or(g.clouds, |c| c.0),
            cloud_distance: number(
                "cloud_distance",
                CLOUD_DISTANCE_MIN..=CLOUD_DISTANCE_MAX,
                g.cloud_distance,
            ),
            weather: flag(game, "weather", g.weather),
            weather_radius: number(
                "weather_radius",
                weather::MIN_RADIUS..=weather::MAX_RADIUS,
                g.weather_radius,
            ),
            particles: get(game, "particles")
                .and_then(toml::Value::as_str)
                .and_then(|s| PARTICLES.into_iter().find(|p| p.1 == s))
                .map_or(g.particles, |p| p.0),
            render_distance: number(
                "render_distance",
                RENDER_DISTANCE_MIN..=RENDER_DISTANCE_MAX,
                g.render_distance,
            ),
            brightness: float(game, "brightness")
                .filter(|v| (0.0..=1.0).contains(v))
                .unwrap_or(g.brightness),
            biome_blend: number("biome_blend", 0..=BIOME_BLEND_MAX, g.biome_blend),
            entity_distance: float(game, "entity_distance")
                .map(|v| v * 4.0)
                .filter(|q| {
                    q.fract() == 0.0
                        && (f64::from(ENTITY_DISTANCE_STEPS.0)..=f64::from(ENTITY_DISTANCE_STEPS.1))
                            .contains(q)
                })
                .map_or(g.entity_distance, |q| q / 4.0),
            chunk_fade: float(game, "chunk_fade")
                .map(|v| (v * 20.0).round())
                .filter(|s| (0.0..=f64::from(CHUNK_FADE_STEPS)).contains(s))
                .map_or(g.chunk_fade, |s| s / 20.0),
            high_contrast_outline: flag(game, "high_contrast_outline", g.high_contrast_outline),
            hide_lightning_flashes: flag(game, "hide_lightning_flashes", g.hide_lightning_flashes),
            smooth_lighting: flag(game, "smooth_lighting", g.smooth_lighting),
            menu_background_blur: number(
                "menu_background_blur",
                0..=MENU_BLUR_MAX,
                g.menu_background_blur,
            ),
        };
        let skin_section = section("skin");
        let mut skin = d.skin;
        for (bit, (key, _)) in MODEL_PARTS.iter().enumerate() {
            if let Some(on) = get(skin_section, key).and_then(toml::Value::as_bool) {
                skin.parts = skin.parts & !(1 << bit) | u8::from(on) << bit;
            }
        }
        skin.left_handed = match get(skin_section, "main_hand").and_then(toml::Value::as_str) {
            Some("left") => true,
            Some("right") => false,
            _ => d.skin.left_handed,
        };
        let wheel_sensitivity = float(controls, "wheel_sensitivity")
            .filter(|v| {
                (crate::vanilla_options::log_mouse(WHEEL_STEPS.0)
                    ..=crate::vanilla_options::log_mouse(WHEEL_STEPS.1))
                    .contains(v)
            })
            .unwrap_or(d.wheel_sensitivity);
        let sprint_window = get(controls, "sprint_window")
            .and_then(toml::Value::as_integer)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n <= SPRINT_WINDOW_MAX)
            .unwrap_or(d.sprint_window);
        let toggle_sneak = flag(controls, "toggle_sneak", d.toggle_sneak);
        let toggle_sprint = flag(controls, "toggle_sprint", d.toggle_sprint);
        let mut keys = d.keys;
        if let Some(t) = section("keys") {
            // (`key.forward = ...` without quotes is a dotted key: tables in tables.)
            let mut named = Vec::new();
            flatten(t, "", &mut named);
            for (action, key) in named {
                if let (Some(a), keybinds::Parsed::Key(k)) =
                    (Action::by_name(&action), Key::parse(key))
                {
                    keys.set(a, k);
                }
            }
        }
        Ok(Settings {
            game,
            keys,
            toggle_sneak,
            toggle_sprint,
            vsync: flag(display, "vsync", d.vsync),
            tearing: flag(display, "tearing", d.tearing),
            vrr_auto_cap: flag(display, "vrr_auto_cap", d.vrr_auto_cap),
            max_fps,
            fullscreen: flag(display, "fullscreen", d.fullscreen),
            quality_tier,
            frame_stats: flag(display, "frame_stats", d.frame_stats),
            menu_size,
            reduce_motion: flag(interface, "reduce_motion", d.reduce_motion),
            last_server,
            mouse,
            sound,
            chat_links: flag(chat, "links", d.chat_links),
            chat_links_prompt: flag(chat, "links_prompt", d.chat_links_prompt),
            save_chat_drafts: flag(chat, "save_drafts", d.save_chat_drafts),
            auto_suggestions: flag(chat, "auto_suggestions", d.auto_suggestions),
            only_show_secure_chat: flag(chat, "only_show_secure", d.only_show_secure_chat),
            chat_visibility: get(chat, "visibility")
                .and_then(toml::Value::as_str)
                .and_then(|v| CHAT_VISIBILITIES.iter().find(|c| c.1 == v))
                .map_or(d.chat_visibility, |c| c.0),
            chat_delay: float(chat, "delay")
                .filter(|v| (0.0..=CHAT_DELAY_MAX).contains(v))
                .map_or(d.chat_delay, |v| (v * 10.0).round() / 10.0),
            operator_items_tab: flag(controls, "operator_items_tab", d.operator_items_tab),
            advanced_tooltips: flag(controls, "advanced_tooltips", d.advanced_tooltips),
            pause_on_lost_focus: flag(controls, "pause_on_lost_focus", d.pause_on_lost_focus),
            debug_entries: debug_entries(controls),
            debug_gui_scale: get(controls, "debug_gui_scale")
                .and_then(toml::Value::as_integer)
                .and_then(|v| i32::try_from(v).ok())
                .filter(|v| (-1..=GUI_SCALE_MAX as i32).contains(v))
                .unwrap_or(d.debug_gui_scale),
            toggle_attack: flag(controls, "toggle_attack", d.toggle_attack),
            toggle_use: flag(controls, "toggle_use", d.toggle_use),
            sprint_window,
            auto_jump: flag(controls, "auto_jump", d.auto_jump),
            wheel_sensitivity,
            discrete_scroll: flag(controls, "discrete_scroll", d.discrete_scroll),
            skin,
            allow_server_listing: flag(multiplayer, "allow_server_listing", d.allow_server_listing),
            look_for_lan: flag(multiplayer, "look_for_lan", d.look_for_lan),
            chat: {
                let unit = |key, default: f64| {
                    float(chat, key)
                        .filter(|v| (0.0..=1.0).contains(v))
                        .unwrap_or(default)
                };
                let c = d.chat;
                ChatOptions {
                    colours: flag(chat, "colors", c.colours),
                    background_everywhere: flag(
                        chat,
                        "text_background_everywhere",
                        c.background_everywhere,
                    ),
                    opacity: unit("opacity", c.opacity),
                    background: unit("text_background_opacity", c.background),
                    scale: unit("scale", c.scale),
                    line_spacing: unit("line_spacing", c.line_spacing),
                    width: unit("width", c.width),
                    height_focused: unit("height_focused", c.height_focused),
                    height_unfocused: unit("height_unfocused", c.height_unfocused),
                }
            },
            recent_colours: {
                let listed = section("colour_picker")
                    .and_then(|t| t.get("recent"))
                    .and_then(toml::Value::as_array);
                let mut recent = Vec::new();
                for c in listed
                    .into_iter()
                    .flatten()
                    .filter_map(toml::Value::as_str)
                    .filter_map(ruthenium_mods::colour::parse)
                {
                    if !recent.contains(&c) && recent.len() < RECENT {
                        recent.push(c);
                    }
                }
                recent
            },
            hud_profile: section("profiles")
                .and_then(|t| t.get("chosen"))
                .and_then(toml::Value::as_str)
                .filter(|s| crate::menu::profile_stem_ok(s))
                .unwrap_or(ruthenium_mods::profile::DEFAULT_STEM)
                .to_owned(),
            hud_editor: HudEditorOptions::parse(section("hud_editor")),
            mods_space: get(section("modules"), "space_style")
                .and_then(toml::Value::as_bool)
                .unwrap_or(d.mods_space),
            update_on_restart: flag(section("updates"), "on_restart", d.update_on_restart),
            resource_packs: crate::local_packs::Selection::parse(section("resource_packs")),
            language: get(section("language"), "code")
                .and_then(toml::Value::as_str)
                .filter(|c| !c.is_empty() && c.len() <= MAX_LANGUAGE)
                .map_or(d.language, str::to_owned),
            force_unicode_font: flag(
                section("language"),
                "force_unicode_font",
                d.force_unicode_font,
            ),
            japanese_glyph_variants: flag(
                section("language"),
                "japanese_glyph_variants",
                d.japanese_glyph_variants,
            ),
        })
    }

    /// Whether `text` has the volumes (else they're imported from vanilla).
    pub fn has_sound(text: &str) -> bool {
        text.parse::<toml::Table>()
            .is_ok_and(|t| t.get("sound").and_then(toml::Value::as_table).is_some())
    }

    /// Whether `text` sets the mouse's sensitivity (else it's imported from vanilla).
    pub fn has_mouse(text: &str) -> bool {
        text.parse::<toml::Table>().is_ok_and(|t| {
            t.get("controls")
                .and_then(toml::Value::as_table)
                .is_some_and(|c| c.contains_key("mouse_sensitivity"))
        })
    }

    /// Whether `text` sets Save Unsent Chats (else it's imported from vanilla).
    pub fn has_chat_drafts(text: &str) -> bool {
        text.parse::<toml::Table>().is_ok_and(|t| {
            t.get("chat")
                .and_then(toml::Value::as_table)
                .is_some_and(|c| c.contains_key("save_drafts"))
        })
    }

    /// Whether `text` sets Command Suggestions (else it's imported from vanilla).
    pub fn has_auto_suggestions(text: &str) -> bool {
        text.parse::<toml::Table>().is_ok_and(|t| {
            t.get("chat")
                .and_then(toml::Value::as_table)
                .is_some_and(|c| c.contains_key("auto_suggestions"))
        })
    }

    /// Whether `text` has the key bindings (else they're imported from vanilla).
    pub fn has_keys(text: &str) -> bool {
        text.parse::<toml::Table>()
            .is_ok_and(|t| t.get("keys").is_some_and(toml::Value::is_table))
    }

    /// What a screen of these groups shows, with these values (keys named in
    /// Ruthenium's own words).
    #[allow(dead_code)]
    pub fn sections(&self, groups: &[Group]) -> Vec<SectionSpec> {
        self.sections_named(groups, &KeyNaming::PLAIN)
    }

    /// The same, with keys and bindings named by `names`.
    pub fn sections_named(&self, groups: &[Group], names: &KeyNaming<'_>) -> Vec<SectionSpec> {
        groups
            .iter()
            .map(|(title, rows)| SectionSpec {
                title: section_title(title),
                settings: rows
                    .iter()
                    .map(|&r| self.key_spec(r, names).unwrap_or_else(|| self.spec(r)))
                    .collect(),
            })
            .collect()
    }

    /// A key binding's row, a heading or Reset Keys as it shows now.
    pub fn key_spec(&self, row: Row, names: &KeyNaming<'_>) -> Option<SettingSpec> {
        let keys = &self.keys;
        let (label, detail, control) = match row {
            Row::Key(a) => {
                let others: Vec<String> = keys.conflicts(a).map(|o| names.action(o)).collect();
                let detail = if others.is_empty() {
                    String::new()
                } else {
                    format!("Also used by {}", others.join(", "))
                };
                let control = ControlSpec::Key {
                    key: names.key(keys.get(a)),
                    conflict: !others.is_empty(),
                    reset: !keys.is_default(a),
                };
                (names.action(a), detail, control)
            }
            Row::KeyHeading(c) => (names.category(c), String::new(), ControlSpec::Heading),
            Row::Group(name) => (name.to_owned(), String::new(), ControlSpec::Heading),
            Row::ResetKeys => {
                let changed = keys.changed();
                let detail = match changed {
                    0 => "Click one, then press a key or button; Esc unbinds".to_owned(),
                    1 => "1 key differs from the default".to_owned(),
                    n => format!("{n} keys differ from the defaults"),
                };
                let control = ControlSpec::Button {
                    label: own("controls.resetAll", "Reset Keys"),
                    enabled: changed > 0,
                };
                (own("controls.keybinds.title", "Key Binds"), detail, control)
            }
            // (`OptionsScreen`'s Language... button; the language chosen beside it.)
            Row::Language => {
                let control = ControlSpec::Button {
                    label: own("options.language", "Language..."),
                    enabled: true,
                };
                (
                    own("options.language.title", "Language"),
                    names.language.to_owned(),
                    control,
                )
            }
            _ => return None,
        };
        Some(SettingSpec {
            label,
            detail,
            control,
            value: 0,
            tooltip: None,
        })
    }

    /// One row as its screen starts with it.
    fn spec(&self, row: Row) -> SettingSpec {
        use ControlSpec::{Choice, Slider, Switch};
        if let Some(spec) = self.key_spec(row, &KeyNaming::PLAIN) {
            return spec;
        }
        let percents_or_off = || {
            std::iter::once("OFF".to_owned())
                .chain((1..=100).map(|p| format!("{p}%")))
                .collect()
        };
        let (label, detail, control) = match row {
            Row::FrameStats => (
                "Frame Stats",
                "Frame rate and frame times in a corner",
                Switch,
            ),
            Row::ReduceMotion => (
                "Reduce Motion",
                "Buttons and switches fade instead of moving",
                Switch,
            ),
            Row::Fov => (
                "FOV",
                "How much of the world is in view",
                Slider(
                    (FOV_MIN..=FOV_MAX)
                        .map(|f| match f {
                            FOV_NORMAL => "Normal".to_owned(),
                            FOV_MAX => "Quake Pro".to_owned(),
                            f => f.to_string(),
                        })
                        .collect(),
                ),
            ),
            Row::GuiScale => (
                "GUI Scale",
                "The HUD's size, as far as it fits",
                Slider(
                    std::iter::once("Auto".to_owned())
                        .chain((1..=GUI_SCALE_MAX).map(|s| s.to_string()))
                        .collect(),
                ),
            ),
            Row::MenuSize => (
                "Menu Size",
                "How large these menus are",
                Choice(MenuSize::ALL.iter().map(|m| m.label().to_owned()).collect()),
            ),
            Row::Vsync => (
                "VSync",
                "Waits for the display, so frames never tear",
                Switch,
            ),
            Row::Tearing => (
                "Tearing",
                "With VSync off, shows a frame the moment it is done",
                Switch,
            ),
            Row::VrrAutoCap => (
                "VRR Auto-Cap",
                "Caps just below refresh on VRR displays with VSync on",
                Switch,
            ),
            Row::MaxFps => (
                "Max Framerate",
                "The most frames drawn each second",
                Slider(
                    (1..FPS_STEPS as u32)
                        .map(|k| {
                            tr_with(
                                "options.framerate",
                                "%s fps",
                                &[&(k * FPS_STEP).to_string()],
                            )
                        })
                        .chain(std::iter::once("Unlimited".to_owned()))
                        .collect(),
                ),
            ),
            Row::Fullscreen => (
                "Fullscreen",
                "Fills the screen; F11 switches it too",
                Switch,
            ),
            Row::QualityTier => (
                "Quality Preset",
                "Auto detects your GPU; Low, Balanced or High applies a preset",
                Choice(
                    QualityPreset::ALL
                        .iter()
                        .map(|p| p.label().to_owned())
                        .collect(),
                ),
            ),
            Row::AttackIndicator => (
                "Attack Indicator",
                "Where an attack's charge shows",
                Choice(INDICATORS.iter().map(|i| i.2.to_owned()).collect()),
            ),
            Row::ViewBobbing => ("View Bobbing", "The view sways with your steps", Switch),
            Row::EntityShadows => ("Entity Shadows", "Shadows under players", Switch),
            Row::Vignette => ("Show Vignette", "The corners darken in the dark", Switch),
            // (`options.sensitivity.min` and `.max` at the ends, else twice the value.)
            Row::Sensitivity => (
                "Sensitivity",
                "How far the mouse turns the view",
                Slider(
                    (0..=SENSITIVITY_STEPS)
                        .map(|p| match p {
                            0 => "*yawn*".to_owned(),
                            SENSITIVITY_STEPS => "HYPERSPEED!!!".to_owned(),
                            p => format!("{p}%"),
                        })
                        .collect(),
                ),
            ),
            Row::InvertX => ("Invert Mouse X", "Left turns right", Switch),
            Row::InvertY => ("Invert Mouse Y", "Up looks down", Switch),
            Row::ToggleSneak | Row::ToggleSprint => (
                if row == Row::ToggleSneak {
                    "Sneak"
                } else {
                    "Sprint"
                },
                "Hold its key, or press it once to start and again to stop",
                Choice(vec!["Hold".into(), "Toggle".into()]),
            ),
            Row::DamageTilt => (
                "Damage Tilt",
                "How far the view tilts when you are hurt",
                Slider(percents_or_off()),
            ),
            Row::Clouds => (
                "Clouds",
                "Flat, or with sides and depth",
                Choice(CLOUDS.iter().map(|c| c.2.to_owned()).collect()),
            ),
            Row::Particles => (
                "Particles",
                "How many of them are shown",
                Choice(PARTICLES.iter().map(|p| p.2.to_owned()).collect()),
            ),
            Row::CloudDistance => (
                "Cloud Distance",
                "How far out clouds are drawn",
                Slider(
                    (CLOUD_DISTANCE_MIN..=CLOUD_DISTANCE_MAX)
                        .map(|c| tr_with("options.chunks", "%s Chunks", &[&c.to_string()]))
                        .collect(),
                ),
            ),
            // (`genericValueOrOffLabel`.)
            Row::MenuBackgroundBlur => (
                "Menu Background Blur",
                "How blurred the world is under dialogs",
                Slider(
                    (0..=MENU_BLUR_MAX)
                        .map(|r| match r {
                            0 => "OFF".to_owned(),
                            r => r.to_string(),
                        })
                        .collect(),
                ),
            ),
            Row::Weather => ("Weather", "Rain and snow falling around you", Switch),
            Row::WeatherRadius => (
                "Weather Effect Radius",
                "How far around you rain and snow fall",
                Slider(
                    (weather::MIN_RADIUS..=weather::MAX_RADIUS)
                        .map(|b| tr_with("options.blocks", "%s Blocks", &[&b.to_string()]))
                        .collect(),
                ),
            ),
            Row::FovEffects => (
                "FOV Effects",
                "How far speed and fluids change the view",
                Slider(percents_or_off()),
            ),
            Row::DarknessEffects => (
                "Darkness Pulsing",
                "How much Darkness dims and pulses",
                Slider(percents_or_off()),
            ),
            Row::DistortionEffects => (
                "Distortion Effects",
                "How Nausea and portals warp the view",
                Slider(percents_or_off()),
            ),
            // (`percentValueOrOffLabel`.)
            Row::GlintSpeed => (
                "Glint Speed",
                "How fast enchanted items' glint moves",
                Slider(percents_or_off()),
            ),
            Row::GlintStrength => (
                "Glint Strength",
                "How strongly enchanted items glint",
                Slider(percents_or_off()),
            ),
            // (Vanilla's words: `options.chat.links`, `options.chat.links.prompt`.)
            Row::ChatLinks => ("Web Links", "", Switch),
            Row::ChatLinksPrompt => ("Prompt on Links", "", Switch),
            // (Vanilla's words and tooltip.)
            Row::SaveChatDrafts => (
                "Save Unsent Chats",
                "Unsent messages will be saved and can be sent the next time chat is opened.",
                Switch,
            ),
            // (`options.gamma`: its words at 0, 50 and 100.)
            Row::Brightness => (
                "Brightness",
                "How bright dark places are",
                Slider(
                    (0..=100)
                        .map(|p| match p {
                            0 => "Moody".to_owned(),
                            50 => "Default".to_owned(),
                            100 => "Bright".to_owned(),
                            p => p.to_string(),
                        })
                        .collect(),
                ),
            ),
            Row::RenderDistance => (
                "Render Distance",
                "How far around you the world is drawn",
                Slider(
                    (RENDER_DISTANCE_MIN..=RENDER_DISTANCE_MAX)
                        .map(|c| tr_with("options.chunks", "%s Chunks", &[&c.to_string()]))
                        .collect(),
                ),
            ),
            // (`options.biomeBlendRadius.<2r + 1>`.)
            Row::BiomeBlend => (
                "Biome Blend",
                "How far biome colours blend",
                Slider(
                    [
                        "OFF (Fastest)",
                        "3x3 (Fast)",
                        "5x5 (Normal)",
                        "7x7 (High)",
                        "9x9 (Very High)",
                        "11x11 (Extreme)",
                        "13x13 (Showoff)",
                        "15x15 (Maximum)",
                    ]
                    .map(str::to_owned)
                    .to_vec(),
                ),
            ),
            Row::EntityDistance => (
                "Entity Distance",
                "How far away entities are drawn",
                Slider(
                    (ENTITY_DISTANCE_STEPS.0..=ENTITY_DISTANCE_STEPS.1)
                        .map(|q| format!("{}%", q * 25))
                        .collect(),
                ),
            ),
            // (`options.chunkFade.none`, `options.chunkFade.seconds` with two places.)
            Row::ChunkFade => (
                "Chunk Fade Time",
                "How long new chunks fade in",
                Slider(
                    (0..=CHUNK_FADE_STEPS)
                        .map(|s| match s {
                            0 => "None".to_owned(),
                            s => format!("{:.2} s", f64::from(s) / 20.0),
                        })
                        .collect(),
                ),
            ),
            Row::SmoothLighting => (
                "Smooth Lighting",
                "Corners darken where blocks meet",
                Switch,
            ),
            Row::HighContrastOutline => (
                "High Contrast Block Outlines",
                "Enhances the block outline contrast of the targeted block.",
                Switch,
            ),
            Row::HideLightningFlashes => (
                "Hide Sky Flashes",
                "Lightning does not make the sky flash; the bolts still show",
                Switch,
            ),
            Row::ToggleAttack | Row::ToggleUse => (
                if row == Row::ToggleAttack {
                    "Attack/Destroy"
                } else {
                    "Use Item/Place Block"
                },
                "Hold its key, or press it once to start and again to stop",
                Choice(vec!["Hold".into(), "Toggle".into()]),
            ),
            Row::AutoJump => (
                "Auto-Jump",
                "Walking into a block a step too high jumps onto it",
                Switch,
            ),
            Row::SprintWindow => (
                "Sprint Window",
                "Ticks to tap forward twice in to sprint",
                Slider(
                    (0..=SPRINT_WINDOW_MAX)
                        .map(|t| match t {
                            0 => "OFF".to_owned(),
                            t => t.to_string(),
                        })
                        .collect(),
                ),
            ),
            Row::WheelSensitivity => (
                "Scroll Sensitivity",
                "How far a turn of the wheel scrolls",
                Slider(
                    (WHEEL_STEPS.0..=WHEEL_STEPS.1)
                        .map(|i| format!("{:.2}", crate::vanilla_options::log_mouse(i)))
                        .collect(),
                ),
            ),
            Row::DiscreteScroll => (
                "Discrete Scrolling",
                "Every turn of the wheel scrolls by one step",
                Switch,
            ),
            Row::OperatorItemsTab => (
                "Operator Items Tab",
                "The creative inventory's tab of operator blocks, for operators",
                Switch,
            ),
            Row::ModelPart(bit) => (
                MODEL_PARTS.get(usize::from(bit)).map_or("", |p| p.1),
                "Shown on your skin",
                Switch,
            ),
            Row::MainHand => (
                "Main Hand",
                "The hand you hold things in",
                Choice(vec!["Left".into(), "Right".into()]),
            ),
            // (`percentValueLabel` of `value * 0.9 + 0.1`.)
            Row::ChatOpacity => (
                "Chat Text Opacity",
                "How strongly the chat's words show",
                Slider(
                    (0..=100)
                        .map(|p| {
                            format!("{}%", ((f64::from(p) / 100.0 * 0.9 + 0.1) * 100.0) as i32)
                        })
                        .collect(),
                ),
            ),
            Row::TextBackgroundOpacity => (
                "Text Background Opacity",
                "How dark the ground behind the chat is",
                Slider((0..=100).map(|p| format!("{p}%")).collect()),
            ),
            // (`optionStatus` off at nothing.)
            Row::ChatScale => (
                "Chat Text Size",
                "How large the chat is drawn",
                Slider(
                    std::iter::once("OFF".to_owned())
                        .chain((1..=100).map(|p| format!("{p}%")))
                        .collect(),
                ),
            ),
            Row::ChatLineSpacing => (
                "Line Spacing",
                "Room between the chat's lines",
                Slider((0..=100).map(|p| format!("{p}%")).collect()),
            ),
            // (`pixelValueLabel` of `ChatComponent.getWidth` and `getHeight`.)
            Row::ChatWidth => (
                "Width",
                "How wide the chat is",
                Slider(
                    (0..=100)
                        .map(|p| format!("{}px", ChatOptions::width_units(f64::from(p) / 100.0)))
                        .collect(),
                ),
            ),
            Row::ChatHeightFocused | Row::ChatHeightUnfocused => (
                if row == Row::ChatHeightFocused {
                    "Focused Height"
                } else {
                    "Unfocused Height"
                },
                if row == Row::ChatHeightFocused {
                    "How tall the chat is while typing"
                } else {
                    "How tall the chat is otherwise"
                },
                Slider(
                    (0..=100)
                        .map(|p| format!("{}px", ChatOptions::height_units(f64::from(p) / 100.0)))
                        .collect(),
                ),
            ),
            Row::AllowServerListing => (
                "Allow Server Listings",
                "Servers may name you in their status",
                Switch,
            ),
            // (Vanilla's words; it has no tooltip.)
            Row::AutoSuggestions => ("Command Suggestions", "", Switch),
            // (Vanilla's words; its tooltip is longer than a row.)
            Row::OnlyShowSecureChat => (
                "Only Show Secure Chat",
                "Only players' messages verified as theirs and unchanged",
                Switch,
            ),
            Row::ChatVisibility => (
                "Chat",
                "What the chat lets in",
                Choice(CHAT_VISIBILITIES.iter().map(|c| c.2.to_owned()).collect()),
            ),
            Row::ChatColors => ("Colors", "Formatting codes in messages colour them", Switch),
            Row::TextBackground => (
                "Text Background",
                "Just the chat, or names and the chat box too",
                Choice(vec!["Chat".to_owned(), "Everywhere".to_owned()]),
            ),
            Row::ChatDelay => (
                "Chat Delay",
                "Holds players' messages back",
                Slider(
                    (0..=CHAT_DELAY_STEPS)
                        .map(|i| match i {
                            0 => "None".to_owned(),
                            i => format!("{:.1} s", f64::from(i) / 10.0),
                        })
                        .collect(),
                ),
            ),
            // Above.
            Row::Key(_) | Row::KeyHeading(_) | Row::Group(_) | Row::ResetKeys | Row::Language => {
                ("", "", Switch)
            }
            // (`FontOptionsScreen`'s.)
            Row::ForceUnicodeFont => (
                "Force Unicode Font",
                "The HUD's text in Unifont, at an even GUI scale",
                Switch,
            ),
            // (Vanilla's words and tooltip.)
            Row::JapaneseGlyphVariants => (
                "Japanese Glyph Variants",
                "Uses Japanese variants of CJK characters in the default font.",
                Switch,
            ),
            Row::Volume(s) => {
                let (label, detail) = volume_label(s);
                // `percentValueOrOffLabel`.
                let steps = std::iter::once("OFF".to_owned())
                    .chain((1..=100).map(|p| format!("{p}%")))
                    .collect();
                (label, detail, Slider(steps))
            }
            Row::MusicFrequency => (
                "Music Frequency",
                "How often music plays in a world",
                Choice(
                    MusicFrequency::ALL
                        .iter()
                        .map(|f| frequency_label(*f).to_owned())
                        .collect(),
                ),
            ),
            Row::MusicToast => (
                "Music Toast",
                "Where songs are named",
                Choice(
                    MusicToast::ALL
                        .iter()
                        .map(|t| t.label().to_owned())
                        .collect(),
                ),
            ),
        };
        let words = |values: Vec<String>| {
            values
                .into_iter()
                .map(|v| match value_key(row, &v) {
                    Some(key) => own(key, &v),
                    None => v,
                })
                .collect()
        };
        let control = match control {
            Choice(v) => Choice(words(v)),
            Slider(v) => Slider(words(v)),
            c => c,
        };
        let (label_key, detail_key) = row_keys(row);
        SettingSpec {
            label: label_key.map_or_else(|| label.to_owned(), |k| own(k, label)),
            detail: detail_key.map_or_else(|| detail.to_owned(), |k| own(k, detail)),
            control,
            value: self.get(row),
            tooltip: row_tooltip(row),
        }
    }

    /// A row's value as its screen counts it.
    pub fn get(&self, row: Row) -> usize {
        let g = &self.game;
        match row {
            Row::FrameStats => self.frame_stats.into(),
            Row::ReduceMotion => self.reduce_motion.into(),
            Row::Fov => g.fov.clamp(FOV_MIN, FOV_MAX).abs_diff(FOV_MIN) as usize,
            Row::GuiScale => g.gui_scale as usize,
            Row::MenuSize => MenuSize::ALL
                .iter()
                .position(|&m| m == self.menu_size)
                .unwrap_or(1),
            Row::Vsync => self.vsync.into(),
            Row::Tearing => self.tearing.into(),
            Row::VrrAutoCap => self.vrr_auto_cap.into(),
            Row::MaxFps => self
                .max_fps
                .map_or(FPS_STEPS - 1, |f| (f / FPS_STEP) as usize - 1),
            Row::Fullscreen => self.fullscreen.into(),
            Row::QualityTier => QualityPreset::ALL
                .iter()
                .position(|&p| p == self.quality_tier)
                .unwrap_or(0),
            Row::AttackIndicator => INDICATORS
                .iter()
                .position(|p| p.0 == g.attack_indicator)
                .unwrap_or(0),
            Row::ViewBobbing => g.view_bobbing.into(),
            Row::EntityShadows => g.entity_shadows.into(),
            Row::Vignette => g.vignette.into(),
            // (Vanilla's own may lie between two steps: the nearest shows.)
            Row::Sensitivity => {
                (self.mouse.sensitivity * SENSITIVITY_STEPS as f64).round() as usize
            }
            Row::InvertX => self.mouse.invert_x.into(),
            Row::InvertY => self.mouse.invert_y.into(),
            Row::ToggleSneak => self.toggle_sneak.into(),
            Row::ToggleSprint => self.toggle_sprint.into(),
            Row::DamageTilt => g.damage_tilt as usize,
            Row::FovEffects => g.fov_effects as usize,
            Row::DarknessEffects => g.darkness_effects as usize,
            Row::DistortionEffects => g.distortion_effects as usize,
            Row::GlintSpeed => g.glint_speed as usize,
            Row::GlintStrength => g.glint_strength as usize,
            Row::Clouds => CLOUDS.iter().position(|c| c.0 == g.clouds).unwrap_or(2),
            Row::Particles => PARTICLES
                .iter()
                .position(|p| p.0 == g.particles)
                .unwrap_or(0),
            Row::CloudDistance => g
                .cloud_distance
                .clamp(CLOUD_DISTANCE_MIN, CLOUD_DISTANCE_MAX)
                .abs_diff(CLOUD_DISTANCE_MIN) as usize,
            Row::Weather => g.weather.into(),
            Row::WeatherRadius => g
                .weather_radius
                .clamp(weather::MIN_RADIUS, weather::MAX_RADIUS)
                .abs_diff(weather::MIN_RADIUS) as usize,
            Row::MenuBackgroundBlur => g.menu_background_blur.min(MENU_BLUR_MAX) as usize,
            // Not values: they act (see `SettingsEvent::Pressed`).
            Row::Key(_) | Row::KeyHeading(_) | Row::Group(_) | Row::ResetKeys => 0,
            // (Vanilla's own may lie between two steps: the nearest shows.)
            Row::Volume(s) => (self.sound.volumes[s.index()] * 100.0).round() as usize,
            Row::ChatLinks => self.chat_links.into(),
            Row::ChatLinksPrompt => self.chat_links_prompt.into(),
            Row::MusicFrequency => MusicFrequency::ALL
                .iter()
                .position(|f| *f == self.sound.music_frequency)
                .unwrap_or(0),
            Row::MusicToast => MusicToast::ALL
                .iter()
                .position(|t| *t == self.sound.music_toast)
                .unwrap_or(0),
            Row::SaveChatDrafts => self.save_chat_drafts.into(),
            // (Vanilla's own may lie between two steps: the nearest shows.)
            Row::Brightness => (g.brightness * 100.0).round() as usize,
            Row::RenderDistance => g
                .render_distance
                .clamp(RENDER_DISTANCE_MIN, RENDER_DISTANCE_MAX)
                .abs_diff(RENDER_DISTANCE_MIN) as usize,
            Row::BiomeBlend => g.biome_blend.min(BIOME_BLEND_MAX) as usize,
            Row::EntityDistance => ((g.entity_distance * 4.0) as u32)
                .clamp(ENTITY_DISTANCE_STEPS.0, ENTITY_DISTANCE_STEPS.1)
                .abs_diff(ENTITY_DISTANCE_STEPS.0) as usize,
            Row::ChunkFade => ((g.chunk_fade * 20.0).round() as u32).min(CHUNK_FADE_STEPS) as usize,
            Row::HighContrastOutline => g.high_contrast_outline.into(),
            Row::HideLightningFlashes => g.hide_lightning_flashes.into(),
            Row::SmoothLighting => g.smooth_lighting.into(),
            Row::ToggleAttack => self.toggle_attack.into(),
            Row::ToggleUse => self.toggle_use.into(),
            Row::AutoJump => self.auto_jump.into(),
            Row::SprintWindow => self.sprint_window.min(SPRINT_WINDOW_MAX) as usize,
            Row::WheelSensitivity => crate::vanilla_options::unlog_mouse(self.wheel_sensitivity)
                .clamp(WHEEL_STEPS.0, WHEEL_STEPS.1)
                .abs_diff(WHEEL_STEPS.0) as usize,
            Row::DiscreteScroll => self.discrete_scroll.into(),
            Row::OperatorItemsTab => self.operator_items_tab.into(),
            Row::ModelPart(bit) => usize::from(self.skin.parts >> bit & 1),
            Row::MainHand => usize::from(!self.skin.left_handed),
            Row::AllowServerListing => self.allow_server_listing.into(),
            // (Vanilla's own may lie between two steps: the nearest shows.)
            Row::ChatOpacity => percent_step(self.chat.opacity),
            Row::TextBackgroundOpacity => percent_step(self.chat.background),
            Row::ChatScale => percent_step(self.chat.scale),
            Row::ChatLineSpacing => percent_step(self.chat.line_spacing),
            Row::ChatWidth => percent_step(self.chat.width),
            Row::ChatHeightFocused => percent_step(self.chat.height_focused),
            Row::ChatHeightUnfocused => percent_step(self.chat.height_unfocused),
            Row::AutoSuggestions => self.auto_suggestions.into(),
            Row::OnlyShowSecureChat => self.only_show_secure_chat.into(),
            Row::ChatVisibility => CHAT_VISIBILITIES
                .iter()
                .position(|c| c.0 == self.chat_visibility)
                .unwrap_or(0),
            Row::ChatColors => self.chat.colours.into(),
            Row::TextBackground => self.chat.background_everywhere.into(),
            Row::ChatDelay => {
                ((self.chat_delay * 10.0).round() as u32).min(CHAT_DELAY_STEPS) as usize
            }
            Row::Language => 0,
            Row::ForceUnicodeFont => self.force_unicode_font.into(),
            Row::JapaneseGlyphVariants => self.japanese_glyph_variants.into(),
        }
    }

    /// Sets a row from its screen's `value`.
    pub fn set(&mut self, row: Row, value: usize) {
        let g = &mut self.game;
        let percent = (value as u32).min(100);
        match row {
            Row::FrameStats => self.frame_stats = value != 0,
            Row::ReduceMotion => self.reduce_motion = value != 0,
            Row::Fov => g.fov = (FOV_MIN + value as u32).min(FOV_MAX),
            Row::GuiScale => g.gui_scale = (value as u32).min(GUI_SCALE_MAX),
            Row::MenuSize => {
                if let Some(&m) = MenuSize::ALL.get(value) {
                    self.menu_size = m;
                }
            }
            Row::Vsync => self.vsync = value != 0,
            Row::Tearing => self.tearing = value != 0,
            Row::VrrAutoCap => self.vrr_auto_cap = value != 0,
            Row::MaxFps => {
                self.max_fps = (value + 1 < FPS_STEPS).then(|| (value as u32 + 1) * FPS_STEP);
            }
            Row::Fullscreen => self.fullscreen = value != 0,
            Row::QualityTier => {
                if let Some(&preset) = QualityPreset::ALL.get(value) {
                    self.quality_tier = preset;
                    if let Some(tier) = preset.explicit() {
                        self.game.apply_tier(tier);
                    }
                }
            }
            Row::AttackIndicator => {
                if let Some(p) = INDICATORS.get(value) {
                    g.attack_indicator = p.0;
                }
            }
            Row::ViewBobbing => g.view_bobbing = value != 0,
            Row::EntityShadows => g.entity_shadows = value != 0,
            Row::Vignette => g.vignette = value != 0,
            Row::Sensitivity => {
                let step = value.min(SENSITIVITY_STEPS);
                self.mouse.sensitivity = step as f64 / SENSITIVITY_STEPS as f64;
            }
            Row::InvertX => self.mouse.invert_x = value != 0,
            Row::InvertY => self.mouse.invert_y = value != 0,
            Row::ToggleSneak => self.toggle_sneak = value != 0,
            Row::ToggleSprint => self.toggle_sprint = value != 0,
            Row::DamageTilt => g.damage_tilt = percent,
            Row::FovEffects => g.fov_effects = percent,
            Row::DarknessEffects => g.darkness_effects = percent,
            Row::DistortionEffects => g.distortion_effects = percent,
            Row::GlintSpeed => g.glint_speed = percent,
            Row::GlintStrength => g.glint_strength = percent,
            Row::Clouds => {
                if let Some(c) = CLOUDS.get(value) {
                    g.clouds = c.0;
                }
            }
            Row::Particles => {
                if let Some(p) = PARTICLES.get(value) {
                    g.particles = p.0;
                }
            }
            Row::CloudDistance => {
                g.cloud_distance = (CLOUD_DISTANCE_MIN + value as u32).min(CLOUD_DISTANCE_MAX);
            }
            Row::Weather => g.weather = value != 0,
            Row::WeatherRadius => {
                g.weather_radius = (weather::MIN_RADIUS + value as u32).min(weather::MAX_RADIUS);
            }
            Row::MenuBackgroundBlur => g.menu_background_blur = (value as u32).min(MENU_BLUR_MAX),
            Row::Key(_) | Row::KeyHeading(_) | Row::Group(_) | Row::ResetKeys => {}
            Row::Volume(s) => self.sound.volumes[s.index()] = f64::from(percent) / 100.0,
            Row::ChatLinks => self.chat_links = value != 0,
            Row::ChatLinksPrompt => self.chat_links_prompt = value != 0,
            Row::MusicFrequency => {
                if let Some(f) = MusicFrequency::ALL.get(value) {
                    self.sound.music_frequency = *f;
                }
            }
            Row::MusicToast => {
                if let Some(t) = MusicToast::ALL.get(value) {
                    self.sound.music_toast = *t;
                }
            }
            Row::SaveChatDrafts => self.save_chat_drafts = value != 0,
            Row::Brightness => g.brightness = f64::from(percent) / 100.0,
            Row::RenderDistance => {
                g.render_distance = (RENDER_DISTANCE_MIN + value as u32).min(RENDER_DISTANCE_MAX);
            }
            Row::BiomeBlend => g.biome_blend = (value as u32).min(BIOME_BLEND_MAX),
            Row::EntityDistance => {
                let q = (ENTITY_DISTANCE_STEPS.0 + value as u32).min(ENTITY_DISTANCE_STEPS.1);
                g.entity_distance = f64::from(q) / 4.0;
            }
            Row::ChunkFade => {
                g.chunk_fade = f64::from((value as u32).min(CHUNK_FADE_STEPS)) / 20.0;
            }
            Row::HighContrastOutline => g.high_contrast_outline = value != 0,
            Row::HideLightningFlashes => g.hide_lightning_flashes = value != 0,
            Row::SmoothLighting => g.smooth_lighting = value != 0,
            Row::ToggleAttack => self.toggle_attack = value != 0,
            Row::ToggleUse => self.toggle_use = value != 0,
            Row::AutoJump => self.auto_jump = value != 0,
            Row::SprintWindow => self.sprint_window = (value as u32).min(SPRINT_WINDOW_MAX),
            Row::WheelSensitivity => {
                let i = (WHEEL_STEPS.0 + value.min(300) as i32).min(WHEEL_STEPS.1);
                self.wheel_sensitivity = crate::vanilla_options::log_mouse(i);
            }
            Row::DiscreteScroll => self.discrete_scroll = value != 0,
            Row::OperatorItemsTab => self.operator_items_tab = value != 0,
            Row::ModelPart(bit) => {
                let mask = 1u8 << bit.min(6);
                self.skin.parts = if value != 0 {
                    self.skin.parts | mask
                } else {
                    self.skin.parts & !mask
                };
            }
            Row::MainHand => self.skin.left_handed = value == 0,
            Row::AllowServerListing => self.allow_server_listing = value != 0,
            Row::ChatOpacity => self.chat.opacity = f64::from(percent) / 100.0,
            Row::TextBackgroundOpacity => self.chat.background = f64::from(percent) / 100.0,
            Row::ChatScale => self.chat.scale = f64::from(percent) / 100.0,
            Row::ChatLineSpacing => self.chat.line_spacing = f64::from(percent) / 100.0,
            Row::ChatWidth => self.chat.width = f64::from(percent) / 100.0,
            Row::ChatHeightFocused => self.chat.height_focused = f64::from(percent) / 100.0,
            Row::ChatHeightUnfocused => self.chat.height_unfocused = f64::from(percent) / 100.0,
            Row::AutoSuggestions => self.auto_suggestions = value != 0,
            Row::OnlyShowSecureChat => self.only_show_secure_chat = value != 0,
            Row::ChatVisibility => {
                if let Some(c) = CHAT_VISIBILITIES.get(value) {
                    self.chat_visibility = c.0;
                }
            }
            Row::ChatColors => self.chat.colours = value != 0,
            Row::TextBackground => self.chat.background_everywhere = value != 0,
            Row::ChatDelay => {
                self.chat_delay = f64::from((value as u32).min(CHAT_DELAY_STEPS)) / 10.0;
            }
            Row::Language => {}
            Row::ForceUnicodeFont => self.force_unicode_font = value != 0,
            Row::JapaneseGlyphVariants => self.japanese_glyph_variants = value != 0,
        }
    }

    /// The file's text.
    pub fn to_toml(&self) -> String {
        let max_fps = self
            .max_fps
            .map_or_else(|| "\"unlimited\"".to_owned(), |n| n.to_string());
        let last_server = toml::Value::String(self.last_server.clone()).to_string();
        format!(
            "# Ruthenium's settings, written by its Settings screen. Values that can't be\n\
             # read fall back to their defaults.\n\
             \n\
             [display]\n\
             vsync = {}\n\
             # Without vsync: a frame is shown the moment it is done, in the middle of a\n\
             # refresh. false: whole frames only, the newest at each refresh.\n\
             tearing = {}\n\
             vrr_auto_cap = {}\n\
             # {FPS_STEP} to {FPS_MAX} in steps of {FPS_STEP}, or \"unlimited\".\n\
             max_fps = {max_fps}\n\
             fullscreen = {}\n\
             # \"auto\", \"low\", \"balanced\" or \"high\".\n\
             quality_tier = \"{}\"\n\
             frame_stats = {}\n\
             \n\
             [interface]\n\
             # \"small\", \"default\", \"large\" or \"larger\".\n\
             menu_size = \"{}\"\n\
             reduce_motion = {}\n\
             \n\
             [multiplayer]\n\
             last_server = {last_server}\n\
             # The server may name you in its status (Allow Server Listings).\n\
             allow_server_listing = {allow_listing}\n\
             # The server list looks for games on your local network (Look for LAN Games).\n\
             look_for_lan = {look_for_lan}\n\
             \n\
             [controls]\n\
             # Vanilla's mouseSensitivity (0 to 1; 0.5 is vanilla's 100%), exactly: the\n\
             # camera turns as vanilla's would at the same value.\n\
             mouse_sensitivity = {:?}\n\
             invert_mouse_x = {}\n\
             invert_mouse_y = {}\n\
             # Whether Sneak and Sprint toggle instead of being held.\n\
             toggle_sneak = {}\n\
             toggle_sprint = {}\n\
             # The creative inventory's operator tab, for operators (Operator Items Tab).\n\
             operator_items_tab = {}\n\
             # Tooltips with durability, ids and component counts (F3 + H).\n\
             advanced_tooltips = {}\n\
             {more_controls}\
             \n\
             [game]\n\
             # {FOV_MIN} to {FOV_MAX} degrees.\n\
             fov = {}\n\
             # 1 to {GUI_SCALE_MAX}, or 0: as large as fits.\n\
             gui_scale = {}\n\
             view_bobbing = {}\n\
             entity_shadows = {}\n\
             vignette = {}\n\
             # \"off\", \"crosshair\" or \"hotbar\".\n\
             attack_indicator = \"{}\"\n\
             # Percent.\n\
             damage_tilt = {}\n\
             fov_effects = {}\n\
             darkness_effects = {}\n\
             distortion_effects = {}\n\
             # Percent, 0: off (Glint Speed and Glint Strength).\n\
             glint_speed = {}\n\
             glint_strength = {}\n\
             # \"off\", \"fast\" or \"fancy\"; {CLOUD_DISTANCE_MIN} to {CLOUD_DISTANCE_MAX} chunks.\n\
             clouds = \"{}\"\n\
             cloud_distance = {}\n\
             # Whether rain and snow are drawn; how far around, {} to {} blocks.\n\
             weather = {}\n\
             weather_radius = {}\n\
             # \"all\", \"decreased\" or \"minimal\".\n\
             particles = \"{}\"\n\
             {more_game}\
             \n\
             [chat]\n\
             # What the chat shows, as vanilla's Chat: \"full\", \"system\" (commands only) or\n\
             # \"hidden\"; and whether formatting codes colour messages, as its Colors.\n\
             visibility = \"{visibility}\"\n\
             colors = {colors}\n\
             # Seconds players' messages wait after the last shown, 0 to 6, as Chat Delay.\n\
             delay = {delay:?}\n\
             # Links in the chat open when clicked, asking first, as vanilla's Web Links and\n\
             # Prompt on Links.\n\
             links = {links}\n\
             links_prompt = {links_prompt}\n\
             # Escape keeps what is typed as a draft, as vanilla's Save Unsent Chats.\n\
             save_drafts = {}\n\
             {chat_look}\
             # Suggestions show as a command is typed (else on Tab), as vanilla's Command\n\
             # Suggestions.\n\
             auto_suggestions = {}\n\
             # Only messages from other players that can be verified, as vanilla's Only Show\n\
             # Secure Chat.\n\
             only_show_secure = {}\n\
             \n\
             [keys]\n\
             # Each of vanilla's key bindings by its name, and its key as options.txt names\n\
             # them (\"key.keyboard.w\", \"key.mouse.left\", \"key.mouse.4\", \"key.keyboard.unknown\"\n\
             # for none). Escape always opens the menu, whatever is bound. An empty [keys]\n\
             # puts every key back to its default; without [keys] they are taken from\n\
             # vanilla's options.txt again.\n\
             {}",
            self.vsync,
            self.tearing,
            self.vrr_auto_cap,
            self.fullscreen,
            self.quality_tier.key(),
            self.frame_stats,
            self.menu_size.key(),
            self.reduce_motion,
            self.mouse.sensitivity,
            self.mouse.invert_x,
            self.mouse.invert_y,
            self.toggle_sneak,
            self.toggle_sprint,
            self.operator_items_tab,
            self.advanced_tooltips,
            self.game.fov,
            self.game.gui_scale,
            self.game.view_bobbing,
            self.game.entity_shadows,
            self.game.vignette,
            INDICATORS[self.get(Row::AttackIndicator)].1,
            self.game.damage_tilt,
            self.game.fov_effects,
            self.game.darkness_effects,
            self.game.distortion_effects,
            self.game.glint_speed,
            self.game.glint_strength,
            CLOUDS[self.get(Row::Clouds)].1,
            self.game.cloud_distance,
            weather::MIN_RADIUS,
            weather::MAX_RADIUS,
            self.game.weather,
            self.game.weather_radius,
            PARTICLES[self.get(Row::Particles)].1,
            self.save_chat_drafts,
            self.auto_suggestions,
            self.only_show_secure_chat,
            self.keys_toml(),
            allow_listing = self.allow_server_listing,
            look_for_lan = self.look_for_lan,
            more_controls = self.controls_toml(),
            more_game = self.game_toml(),
            chat_look = self.chat_toml(),
            visibility = CHAT_VISIBILITIES
                .iter()
                .find(|c| c.0 == self.chat_visibility)
                .map_or("full", |c| c.1),
            colors = self.chat.colours,
            delay = self.chat_delay,
            links = self.chat_links,
            links_prompt = self.chat_links_prompt,
        ) + &self.sound.toml_section()
            + &self.skin_toml()
            + &self.colour_picker_toml()
            + &self.profiles_toml()
            + &self.hud_editor.toml_section()
            + &format!(
                "\n[modules]\n\
                 # The modules drawn on dark glass in Ruthenium's font where their own Space\n\
                 # Style is on too; off, all of them as the game draws its HUD.\n\
                 space_style = {}\n\
                 \n[updates]\n\
                 # Install a new version that has been downloaded when Ruthenium starts\n\
                 # (Update on Restart); off, only when the title screen's button is used.\n\
                 on_restart = {}\n",
                self.mods_space, self.update_on_restart
            )
            + &self.resource_packs.toml_section()
            + &self.language_toml()
    }

    /// The `[language]` section: the language and the fonts' options.
    fn language_toml(&self) -> String {
        format!(
            "\n[language]\n\
             # The game's language by its code, as vanilla's options.txt has it (\"en_us\",\n\
             # \"de_de\", \"ja_jp\"); one no pack offers reads as English.\n\
             code = {}\n\
             # The HUD's text in Unifont, as vanilla's Force Unicode Font.\n\
             force_unicode_font = {}\n\
             # Japanese forms of the characters Chinese and Japanese share, as vanilla's\n\
             # Japanese Glyph Variants.\n\
             japanese_glyph_variants = {}\n",
            toml::Value::String(self.language.clone()),
            self.force_unicode_font,
            self.japanese_glyph_variants,
        )
    }

    /// The `[profiles]` section: the HUD profile chosen.
    fn profiles_toml(&self) -> String {
        format!(
            "\n[profiles]\n\
             # The HUD profile in use (config/profiles/<name>.toml), but where a profile\n\
             # lists the server joined.\n\
             chosen = {}\n",
            toml::Value::String(self.hud_profile.clone())
        )
    }

    /// The `[colour_picker]` section: the colours picked last.
    fn colour_picker_toml(&self) -> String {
        let listed: Vec<String> = self
            .recent_colours
            .iter()
            .map(|&c| toml::Value::String(ruthenium_mods::colour::format(c)).to_string())
            .collect();
        format!(
            "\n[colour_picker]\n\
             # The colours picked last in Ruthenium Options, newest first (at most {RECENT}).\n\
             recent = [{}]\n",
            listed.join(", ")
        )
    }

    /// What the server is told of the options (`Options.buildPlayerInformation`): the
    /// language, the render distance, the chat, the skin's parts, the main hand, whether
    /// it may list the player, and the particles.
    pub fn client_information(&self) -> ruthenium_protocol::packets::ClientInformation {
        use ruthenium_protocol::packets::{ClientInformation, MainHand};
        ClientInformation {
            language: self.language.clone(),
            view_distance: self.game.render_distance as u8,
            model_parts: self.skin.parts,
            main_hand: if self.skin.left_handed {
                MainHand::Left
            } else {
                MainHand::Right
            },
            allows_listing: self.allow_server_listing,
            particles: self.game.particles,
            chat_visibility: self.chat_visibility,
            chat_colors: self.chat.colours,
            ..ClientInformation::default()
        }
    }

    /// The `[controls]` lines of Attack and Use, Auto-Jump, the sprint window and the
    /// wheel.
    fn controls_toml(&self) -> String {
        format!(
            "# Whether Attack and Use toggle instead of being held.\n\
             toggle_attack = {}\n\
             toggle_use = {}\n\
             # Whether walking into a block a step too high jumps onto it (Auto-Jump).\n\
             auto_jump = {}\n\
             # Ticks within which tapping forward twice sprints, 0 to {SPRINT_WINDOW_MAX} (0: never).\n\
             sprint_window = {}\n\
             # Vanilla's mouseWheelSensitivity (0.01 to 10), exactly; and whether any motion\n\
             # of the wheel scrolls one step.\n\
             wheel_sensitivity = {:?}\n\
             discrete_scroll = {}\n\
             # Whether the game pauses when the window is out of focus (F3 + P).\n\
             pause_on_lost_focus = {}\n\
             # What the debug screen (F3) shows: \"default\", \"performance\", or each entry's\n\
             # status (never, inOverlay, alwaysOn); and its scale (-1: the GUI's, 0: auto).\n\
             debug_entries = \"{}\"\n\
             debug_gui_scale = {}\n",
            self.toggle_attack,
            self.toggle_use,
            self.auto_jump,
            self.sprint_window,
            self.wheel_sensitivity,
            self.discrete_scroll,
            self.pause_on_lost_focus,
            self.debug_entries.saved(),
            self.debug_gui_scale,
        )
    }

    /// The `[chat]` lines of how the chat is drawn.
    fn chat_toml(&self) -> String {
        let c = &self.chat;
        format!(
            "# Vanilla's chat options, each 0 to 1, exactly: Chat Text Opacity, Text\n\
             # Background Opacity, Chat Text Size, Line Spacing, Width (40 to 320 GUI\n\
             # units), Focused and Unfocused Height (20 to 180 units).\n\
             opacity = {:?}\n\
             text_background_opacity = {:?}\n\
             scale = {:?}\n\
             line_spacing = {:?}\n\
             width = {:?}\n\
             height_focused = {:?}\n\
             height_unfocused = {:?}\n\
             # Text Background: whether its opacity is for names over heads and text\n\
             # displays too (vanilla's Everywhere), or for the chat only.\n\
             text_background_everywhere = {}\n",
            c.opacity,
            c.background,
            c.scale,
            c.line_spacing,
            c.width,
            c.height_focused,
            c.height_unfocused,
            c.background_everywhere,
        )
    }

    /// The `[game]` lines of the options that came after the first ones.
    fn game_toml(&self) -> String {
        let g = &self.game;
        format!(
            "# {RENDER_DISTANCE_MIN} to {RENDER_DISTANCE_MAX} chunks.\n\
             render_distance = {}\n\
             # Vanilla's gamma (0 to 1; 0.5 is the default), exactly.\n\
             brightness = {:?}\n\
             # 0 to {BIOME_BLEND_MAX} columns each way.\n\
             biome_blend = {}\n\
             # 0.5 to 5 in quarters.\n\
             entity_distance = {:?}\n\
             # Seconds, 0 to 2 in twentieths.\n\
             chunk_fade = {:?}\n\
             high_contrast_outline = {}\n\
             hide_lightning_flashes = {}\n\
             smooth_lighting = {}\n\
             # Menu Background Blur under a server's dialogs, 0 (off) to {MENU_BLUR_MAX}.\n\
             menu_background_blur = {}\n",
            g.render_distance,
            g.brightness,
            g.biome_blend,
            g.entity_distance,
            g.chunk_fade,
            g.high_contrast_outline,
            g.hide_lightning_flashes,
            g.smooth_lighting,
            g.menu_background_blur,
        )
    }

    /// The `[skin]` section: each part shown or not, and the main hand.
    fn skin_toml(&self) -> String {
        let mut s =
            "\n[skin]\n# The parts of the skin shown, and the main hand (\"left\" or \"right\").\n"
                .to_owned();
        for (bit, (key, _)) in MODEL_PARTS.iter().enumerate() {
            s.push_str(&format!("{key} = {}\n", self.skin.parts >> bit & 1 != 0));
        }
        let hand = if self.skin.left_handed {
            "left"
        } else {
            "right"
        };
        s.push_str(&format!("main_hand = \"{hand}\"\n"));
        s
    }

    /// The `[keys]` lines: every binding, in `options.txt`'s order.
    fn keys_toml(&self) -> String {
        Action::ALL
            .iter()
            .map(|&a| {
                let name = toml::Value::String(a.name().to_owned());
                let key = toml::Value::String(self.keys.get(a).name());
                format!("{name} = {key}\n")
            })
            .collect()
    }
}

/// What is imported with the key bindings from vanilla's `options.txt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VanillaKeys {
    pub keys: KeyBinds,
    pub toggle_sneak: bool,
    pub toggle_sprint: bool,
}

/// A table's string values by their dotted names (`a.b = "x"` and `"a.b" = "x"` alike).
fn flatten<'a>(table: &'a toml::Table, prefix: &str, out: &mut Vec<(String, &'a str)>) {
    for (k, v) in table {
        let name = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            toml::Value::String(s) => out.push((name, s)),
            toml::Value::Table(t) => flatten(t, &name, out),
            _ => {}
        }
    }
}

/// The settings and the file they live in.
#[derive(Debug)]
pub struct SettingsFile {
    pub settings: Settings,
    /// `None`: nothing is read or written (benchmarks, screenshots, no data folder).
    path: Option<PathBuf>,
    /// What the file holds (or would hold): saving is skipped when nothing changed.
    saved: Settings,
    /// Whether the file set the mouse's sensitivity, and the key bindings.
    has_mouse: bool,
    has_keys: bool,
    /// Whether the file had the volumes.
    has_sound: bool,
    /// Whether the file set Save Unsent Chats.
    has_chat_drafts: bool,
    /// The options of [`IMPORTS`] the file did not set, by their place there.
    unset: Vec<usize>,
    /// Whether the file set Command Suggestions.
    has_auto_suggestions: bool,
    /// True when no saved `client.toml` existed yet at load time (first launch).
    is_new: bool,
    /// What [`SettingsFile::import_vanilla`] took, by its place in [`IMPORTS`].
    imported: Option<(VanillaOptions, Vec<usize>)>,
    /// What was wrong with the file, until the player is told.
    trouble: Option<Trouble>,
    /// The file is broken and a copy of it is kept: the next save goes over it, and what
    /// was saved before it stays.
    over_broken: bool,
    /// Monotonic counter bumped whenever `settings` is mutated in-memory.
    revision: u64,
}

/// What was wrong with a file of settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// It is damaged (a mistake in an edit by hand, a write that a power cut ended).
    /// `before`: what was saved before it is used, not the defaults. `kept`: a copy of it
    /// is beside it.
    Damaged { before: bool, kept: bool },
    /// It can't be read at all: the defaults are used, and nothing is written.
    Unreadable,
}

impl Trouble {
    /// What the player is told, of the file `name`: whose `what` it holds.
    pub(crate) fn told(self, what: &str, name: &str) -> (String, String) {
        match self {
            Trouble::Damaged { before, kept } => {
                let used = if before {
                    "The version before it is used."
                } else {
                    "The defaults are used."
                };
                let kept = if kept {
                    format!(" The damaged one is kept as {name}{BROKEN}.")
                } else {
                    String::new()
                };
                (format!("{what} file is damaged"), format!("{used}{kept}"))
            }
            Trouble::Unreadable => (
                format!("{what} file can't be read"),
                "The defaults are used, and changes aren't saved.".into(),
            ),
        }
    }
}

/// What a broken file's copy has after its name, and what the one saved before has.
const BROKEN: &str = "_broken";
const OLD: &str = "_old";

/// `path` with `end` after its name.
fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(end);
    path.with_file_name(name)
}

/// Keeps a copy of the broken file `path` beside it (whether that worked), and reads what
/// was saved before it with `parse`, if that is there and whole.
pub(crate) fn recover<T>(path: &Path, parse: impl Fn(&str) -> Option<T>) -> (Option<T>, Trouble) {
    let kept = match std::fs::copy(path, beside(path, BROKEN)) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("[ruthenium] could not copy {}: {e}", path.display());
            false
        }
    };
    let before = std::fs::read_to_string(beside(path, OLD))
        .ok()
        .filter(|t| !t.trim().is_empty())
        .and_then(|t| parse(&t));
    let trouble = Trouble::Damaged {
        before: before.is_some(),
        kept,
    };
    (before, trouble)
}

/// How one setting is taken from vanilla's options: `None` where the file doesn't give
/// it (or gives what vanilla doesn't read).
type ImportFn = fn(&VanillaOptions, &mut Settings) -> Option<()>;

/// What is taken once from vanilla's `options.txt` besides the mouse, the key bindings,
/// the volumes and Save Unsent Chats: each setting by its section and key in
/// `client.toml`, and how vanilla's value sets it (as `Options`' codecs read it; see
/// [`crate::vanilla_options`]). Percent sliders take the nearest percent.
const IMPORTS: &[(&str, &str, ImportFn)] = &[
    // (`lang`: any text, as `FieldAccess.process(String, String)` reads it.)
    ("language", "code", |v, s| {
        let code = v.raw("lang")?;
        (!code.is_empty() && code.len() <= MAX_LANGUAGE).then_some(())?;
        s.language = code.to_owned();
        Some(())
    }),
    ("language", "force_unicode_font", |v, s| {
        s.force_unicode_font = v.boolean("forceUnicodeFont")?;
        Some(())
    }),
    ("language", "japanese_glyph_variants", |v, s| {
        s.japanese_glyph_variants = v.boolean("japaneseGlyphVariants")?;
        Some(())
    }),
    ("display", "vsync", |v, s| {
        s.vsync = v.boolean("enableVsync")?;
        Some(())
    }),
    ("display", "max_fps", |v, s| {
        let fps = v.max_fps()? as u32;
        s.max_fps = (fps <= FPS_MAX).then_some(fps);
        Some(())
    }),
    ("display", "fullscreen", |v, s| {
        s.fullscreen = v.boolean("fullscreen")?;
        Some(())
    }),
    ("multiplayer", "last_server", |v, s| {
        let address = v.raw("lastServer")?;
        (address.encode_utf16().count() <= MAX_SERVER).then_some(())?;
        s.last_server = address.to_owned();
        Some(())
    }),
    ("multiplayer", "allow_server_listing", |v, s| {
        s.allow_server_listing = v.boolean("allowServerListing")?;
        Some(())
    }),
    ("chat", "visibility", |v, s| {
        s.chat_visibility = CHAT_VISIBILITIES[v.wrapped("chatVisibility", 3)?].0;
        Some(())
    }),
    ("chat", "colors", |v, s| {
        s.chat.colours = v.boolean("chatColors")?;
        Some(())
    }),
    ("chat", "text_background_everywhere", |v, s| {
        s.chat.background_everywhere = !v.boolean("backgroundForChatOnly")?;
        Some(())
    }),
    ("chat", "delay", |v, s| {
        s.chat_delay = v.chat_delay()?;
        Some(())
    }),
    ("chat", "only_show_secure", |v, s| {
        s.only_show_secure_chat = v.boolean("onlyShowSecureChat")?;
        Some(())
    }),
    ("controls", "operator_items_tab", |v, s| {
        s.operator_items_tab = v.boolean("operatorItemsTab")?;
        Some(())
    }),
    ("controls", "advanced_tooltips", |v, s| {
        s.advanced_tooltips = v.plain_boolean("advancedItemTooltips")?;
        Some(())
    }),
    ("controls", "pause_on_lost_focus", |v, s| {
        s.pause_on_lost_focus = v.plain_boolean("pauseOnLostFocus")?;
        Some(())
    }),
    ("controls", "toggle_attack", |v, s| {
        s.toggle_attack = v.boolean("toggleAttack")?;
        Some(())
    }),
    ("controls", "toggle_use", |v, s| {
        s.toggle_use = v.boolean("toggleUse")?;
        Some(())
    }),
    ("controls", "auto_jump", |v, s| {
        s.auto_jump = v.boolean("autoJump")?;
        Some(())
    }),
    ("controls", "sprint_window", |v, s| {
        s.sprint_window = v.int_range("sprintWindow", 0, SPRINT_WINDOW_MAX as i32, 7)? as u32;
        Some(())
    }),
    ("controls", "wheel_sensitivity", |v, s| {
        s.wheel_sensitivity = v.wheel_sensitivity()?;
        Some(())
    }),
    ("controls", "discrete_scroll", |v, s| {
        s.discrete_scroll = v.boolean("discrete_mouse_scroll")?;
        Some(())
    }),
    ("game", "fov", |v, s| {
        s.game.fov = v.fov()? as u32;
        Some(())
    }),
    ("game", "gui_scale", |v, s| {
        // (Vanilla keeps any scale and uses the largest that fits.)
        s.game.gui_scale = (v.gui_scale()? as u32).min(GUI_SCALE_MAX);
        Some(())
    }),
    ("game", "view_bobbing", |v, s| {
        s.game.view_bobbing = v.boolean("bobView")?;
        Some(())
    }),
    ("game", "entity_shadows", |v, s| {
        s.game.entity_shadows = v.boolean("entityShadows")?;
        Some(())
    }),
    ("game", "vignette", |v, s| {
        s.game.vignette = v.boolean("vignette")?;
        Some(())
    }),
    ("game", "attack_indicator", |v, s| {
        s.game.attack_indicator = INDICATORS[v.wrapped("attackIndicator", 3)?].0;
        Some(())
    }),
    ("game", "damage_tilt", |v, s| {
        s.game.damage_tilt = percent_of(v.unit("damageTiltStrength")?);
        Some(())
    }),
    ("game", "fov_effects", |v, s| {
        s.game.fov_effects = percent_of(v.fov_effects()?);
        Some(())
    }),
    ("game", "darkness_effects", |v, s| {
        s.game.darkness_effects = percent_of(v.darkness_effects()?);
        Some(())
    }),
    ("game", "distortion_effects", |v, s| {
        s.game.distortion_effects = percent_of(v.unit("screenEffectScale")?);
        Some(())
    }),
    ("game", "glint_speed", |v, s| {
        s.game.glint_speed = percent_of(v.unit("glintSpeed")?);
        Some(())
    }),
    ("game", "glint_strength", |v, s| {
        s.game.glint_strength = percent_of(v.unit("glintStrength")?);
        Some(())
    }),
    ("game", "clouds", |v, s| {
        s.game.clouds = CLOUDS[v.clouds()?].0;
        Some(())
    }),
    ("game", "cloud_distance", |v, s| {
        s.game.cloud_distance = v.int_range("cloudRange", 2, 128, 128)? as u32;
        Some(())
    }),
    ("game", "weather_radius", |v, s| {
        let r = v.int_range("weatherRadius", 3, 10, 10)? as u32;
        s.game.weather_radius = r.clamp(weather::MIN_RADIUS, weather::MAX_RADIUS);
        Some(())
    }),
    ("game", "particles", |v, s| {
        s.game.particles = PARTICLES[v.wrapped("particles", 3)?].0;
        Some(())
    }),
    ("game", "render_distance", |v, s| {
        s.game.render_distance = v.int_range("renderDistance", 2, 32, 12)? as u32;
        Some(())
    }),
    ("game", "brightness", |v, s| {
        s.game.brightness = v.unit("gamma")?;
        Some(())
    }),
    ("game", "biome_blend", |v, s| {
        s.game.biome_blend = v.int_range("biomeBlendRadius", 0, 7, 2)? as u32;
        Some(())
    }),
    ("game", "entity_distance", |v, s| {
        s.game.entity_distance = v.entity_distance()?;
        Some(())
    }),
    ("game", "chunk_fade", |v, s| {
        s.game.chunk_fade = v.chunk_fade()?;
        Some(())
    }),
    ("game", "smooth_lighting", |v, s| {
        s.game.smooth_lighting = v.boolean("ao")?;
        Some(())
    }),
    ("game", "high_contrast_outline", |v, s| {
        s.game.high_contrast_outline = v.boolean("highContrastBlockOutline")?;
        Some(())
    }),
    ("game", "hide_lightning_flashes", |v, s| {
        s.game.hide_lightning_flashes = v.boolean("hideLightningFlashes")?;
        Some(())
    }),
    ("game", "menu_background_blur", |v, s| {
        let r = v.int_range(
            "menuBackgroundBlurriness",
            0,
            MENU_BLUR_MAX as i32,
            MENU_BLUR_DEFAULT as i32,
        )?;
        s.game.menu_background_blur = r as u32;
        Some(())
    }),
    ("chat", "links", |v, s| {
        s.chat_links = v.boolean("chatLinks")?;
        Some(())
    }),
    ("chat", "links_prompt", |v, s| {
        s.chat_links_prompt = v.boolean("chatLinksPrompt")?;
        Some(())
    }),
    ("chat", "opacity", |v, s| {
        s.chat.opacity = v.unit("chatOpacity")?;
        Some(())
    }),
    ("chat", "text_background_opacity", |v, s| {
        s.chat.background = v.unit("textBackgroundOpacity")?;
        Some(())
    }),
    ("chat", "scale", |v, s| {
        s.chat.scale = v.unit("chatScale")?;
        Some(())
    }),
    ("chat", "line_spacing", |v, s| {
        s.chat.line_spacing = v.unit("chatLineSpacing")?;
        Some(())
    }),
    ("chat", "width", |v, s| {
        s.chat.width = v.unit("chatWidth")?;
        Some(())
    }),
    ("chat", "height_focused", |v, s| {
        s.chat.height_focused = v.unit("chatHeightFocused")?;
        Some(())
    }),
    ("chat", "height_unfocused", |v, s| {
        s.chat.height_unfocused = v.unit("chatHeightUnfocused")?;
        Some(())
    }),
    ("skin", "cape", |v, s| part(v, s, 0)),
    ("skin", "jacket", |v, s| part(v, s, 1)),
    ("skin", "left_sleeve", |v, s| part(v, s, 2)),
    ("skin", "right_sleeve", |v, s| part(v, s, 3)),
    ("skin", "left_pants_leg", |v, s| part(v, s, 4)),
    ("skin", "right_pants_leg", |v, s| part(v, s, 5)),
    ("skin", "hat", |v, s| part(v, s, 6)),
    ("skin", "main_hand", |v, s| {
        s.skin.left_handed = v.named("mainHand", &["left", "right"])? == 0;
        Some(())
    }),
];

/// A skin part's `modelPart_` line (plain `true` or not).
fn part(v: &VanillaOptions, s: &mut Settings, bit: u8) -> Option<()> {
    let name = format!("modelPart_{}", MODEL_PARTS[usize::from(bit)].0);
    let on = v.plain_boolean(&name)?;
    s.skin.parts = s.skin.parts & !(1 << bit) | u8::from(on) << bit;
    Some(())
}

/// A value from 0 to 1 as the nearest step of a slider of percents.
fn percent_step(v: f64) -> usize {
    (v * 100.0).round().clamp(0.0, 100.0) as usize
}

/// A value from 0 to 1 as the nearest percent.
fn percent_of(v: f64) -> u32 {
    (v * 100.0).round().clamp(0.0, 100.0) as u32
}

/// The places in [`IMPORTS`] of the options `text` (a `client.toml`) doesn't set.
fn unset_imports(text: Option<&str>) -> Vec<usize> {
    let table = text.and_then(|t| t.parse::<toml::Table>().ok());
    IMPORTS
        .iter()
        .enumerate()
        .filter(|(_, (section, key, _))| {
            !table
                .as_ref()
                .and_then(|t| t.get(*section))
                .and_then(toml::Value::as_table)
                .is_some_and(|s| s.contains_key(*key))
        })
        .map(|(i, _)| i)
        .collect()
}

impl SettingsFile {
    /// `client.toml` in `data_dir`'s `config` folder.
    pub fn path_in(data_dir: &Path) -> PathBuf {
        data_dir.join("config").join("client.toml")
    }

    /// Defaults, never saved.
    pub fn transient() -> SettingsFile {
        SettingsFile {
            settings: Settings::default(),
            path: None,
            saved: Settings::default(),
            has_mouse: true,
            has_keys: true,
            has_sound: true,
            has_chat_drafts: true,
            unset: Vec::new(),
            has_auto_suggestions: true,
            is_new: false,
            imported: None,
            trouble: None,
            over_broken: false,
            revision: 0,
        }
    }

    /// What was wrong with the file, to tell the player once.
    pub(crate) fn take_trouble(&mut self) -> Option<Trouble> {
        self.trouble.take()
    }

    /// The preset of `tier` on a first launch: what was just taken from vanilla's options
    /// is the player's own choice, and stays.
    pub fn apply_first_tier(&mut self, tier: QualityTier) {
        self.settings.game.apply_tier(tier);
        if let Some((vanilla, taken)) = self.imported.take() {
            let mut with_vanillas = self.settings.clone();
            for i in taken {
                (IMPORTS[i].2)(&vanilla, &mut with_vanillas);
            }
            self.settings.game = with_vanillas.game;
        }
        self.bump_revision();
    }

    /// True when loaded from a path that did not yet exist on disk.
    pub fn is_new(&self) -> bool {
        self.is_new
    }

    /// Current settings revision, bumped whenever settings change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Marks the settings as modified so observers can avoid deep equality checks.
    pub fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Reads `path`. A missing file gives the defaults. A broken one gives what was saved
    /// before it, or else the defaults: a copy of it is kept, and it is not written over
    /// until a setting changes. One that can't be read is left alone.
    pub fn load(path: PathBuf) -> SettingsFile {
        let whole = |text: &str| match text.trim() {
            "" => Err("it is empty".to_owned()),
            _ => Settings::parse(text),
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            // (Not text: broken, as one that doesn't parse.)
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                return SettingsFile::damaged(path, &e.to_string());
            }
            Err(e) => {
                eprintln!(
                    "[ruthenium] could not read {}: {e}; using the default settings, and \
                     changes are not saved",
                    path.display()
                );
                return SettingsFile {
                    trouble: Some(Trouble::Unreadable),
                    ..SettingsFile::transient()
                };
            }
        };
        let settings = match text.as_deref().map(whole) {
            None => Settings::default(),
            Some(Ok(settings)) => settings,
            Some(Err(e)) => return SettingsFile::damaged(path, &e),
        };
        let text = text.as_deref();
        SettingsFile {
            saved: settings.clone(),
            settings,
            path: Some(path),
            has_mouse: text.is_some_and(Settings::has_mouse),
            has_keys: text.is_some_and(Settings::has_keys),
            has_sound: text.is_some_and(Settings::has_sound),
            has_chat_drafts: text.is_some_and(Settings::has_chat_drafts),
            unset: unset_imports(text),
            has_auto_suggestions: text.is_some_and(Settings::has_auto_suggestions),
            is_new: text.is_none(),
            ..SettingsFile::transient()
        }
    }

    /// The settings where the file `path` is broken. Nothing is taken from vanilla's
    /// options: that would write the file.
    fn damaged(path: PathBuf, why: &str) -> SettingsFile {
        let (before, trouble) = recover(&path, |t| Settings::parse(t).ok());
        eprintln!(
            "[ruthenium] {}: {why}; using {}",
            path.display(),
            if before.is_some() {
                "the settings saved before"
            } else {
                "the default settings"
            }
        );
        let settings = before.unwrap_or_default();
        SettingsFile {
            saved: settings.clone(),
            settings,
            path: Some(path),
            over_broken: matches!(trouble, Trouble::Damaged { kept: true, .. }),
            trouble: Some(trouble),
            ..SettingsFile::transient()
        }
    }

    /// Takes from `read` (vanilla's options) each option of [`IMPORTS`] the file didn't
    /// set; they are saved with the next change, or on quitting, so this happens once.
    pub fn import_vanilla(&mut self, read: impl FnOnce() -> Option<(VanillaOptions, PathBuf)>) {
        let unset = std::mem::take(&mut self.unset);
        if unset.is_empty() {
            return;
        }
        if let Some((vanilla, from)) = read() {
            let of = unset.len();
            let taken: Vec<usize> = unset
                .into_iter()
                .filter(|&i| (IMPORTS[i].2)(&vanilla, &mut self.settings).is_some())
                .collect();
            eprintln!(
                "[ruthenium] {} of {of} options from {}{}",
                taken.len(),
                from.display(),
                vanilla
                    .stopped_at
                    .as_ref()
                    .map_or(String::new(), |s| format!(
                        " (vanilla stops reading it at {s})"
                    ))
            );
            self.imported = Some((vanilla, taken));
        }
        // Written even when they are the defaults, so the import happens once.
        self.saved.game.brightness = f64::NAN;
    }

    /// Takes the key bindings, and whether sneak and sprint toggle, from `import`
    /// (vanilla's) if the file had no bindings; they are saved with the next change, or
    /// on quitting.
    pub fn import_keys(&mut self, import: impl FnOnce() -> Option<(VanillaKeys, PathBuf)>) {
        if self.has_keys {
            return;
        }
        self.has_keys = true;
        match import() {
            Some((v, from)) => {
                eprintln!(
                    "[ruthenium] key bindings ({} not vanilla's defaults{}{}) from {}",
                    v.keys.changed(),
                    if v.toggle_sneak {
                        ", sneak toggles"
                    } else {
                        ""
                    },
                    if v.toggle_sprint {
                        ", sprint toggles"
                    } else {
                        ""
                    },
                    from.display()
                );
                self.settings.keys = v.keys;
                self.settings.toggle_sneak = v.toggle_sneak;
                self.settings.toggle_sprint = v.toggle_sprint;
            }
            None => eprintln!("[ruthenium] no key bindings in vanilla's options.txt; the defaults"),
        }
        // Written even when they are the defaults, so the import happens once.
        self.saved.keys.set(Action::Attack, Key::Mouse(i32::MIN));
    }

    /// Takes the mouse options from `import` (vanilla's) if the file didn't set them;
    /// they are saved with the next change, or on quitting.
    pub fn import_mouse(&mut self, import: impl FnOnce() -> Option<(MouseOptions, PathBuf)>) {
        if self.has_mouse {
            return;
        }
        self.has_mouse = true;
        match import() {
            Some((mouse, from)) => {
                eprintln!(
                    "[ruthenium] mouse sensitivity {:?}{}{} from {}",
                    mouse.sensitivity,
                    if mouse.invert_x { ", X inverted" } else { "" },
                    if mouse.invert_y { ", Y inverted" } else { "" },
                    from.display()
                );
                self.settings.mouse = mouse;
            }
            None => eprintln!(
                "[ruthenium] no vanilla options.txt found; mouse sensitivity at vanilla's default"
            ),
        }
        // Written even when it's the default, so the import happens once.
        self.saved.mouse.sensitivity = f64::NAN;
    }

    /// Takes the volumes from `import` (vanilla's) if the file didn't have them; they are
    /// saved with the next change, or on quitting.
    pub fn import_sound(&mut self, import: impl FnOnce() -> Option<(SoundSettings, PathBuf)>) {
        if self.has_sound {
            return;
        }
        self.has_sound = true;
        if let Some((sound, from)) = import() {
            eprintln!("[ruthenium] volumes from {}", from.display());
            self.settings.sound = sound;
        }
        // Written even when it's the default, so the import happens once.
        self.saved.sound.volumes[0] = f64::NAN;
    }

    /// Takes Save Unsent Chats from `import` (vanilla's) if the file didn't set it; it
    /// is saved with the next change, or on quitting.
    pub fn import_chat_drafts(&mut self, import: impl FnOnce() -> Option<(bool, PathBuf)>) {
        if self.has_chat_drafts {
            return;
        }
        self.has_chat_drafts = true;
        if let Some((on, from)) = import() {
            eprintln!(
                "[ruthenium] Save Unsent Chats {} from {}",
                if on { "on" } else { "off" },
                from.display()
            );
            self.settings.save_chat_drafts = on;
        }
        // Written even when it's the default, so the import happens once.
        self.saved.save_chat_drafts = !self.settings.save_chat_drafts;
    }

    /// Takes Command Suggestions from `import` (vanilla's) if the file didn't set it, as
    /// [`SettingsFile::import_chat_drafts`] does.
    pub fn import_auto_suggestions(&mut self, import: impl FnOnce() -> Option<(bool, PathBuf)>) {
        if self.has_auto_suggestions {
            return;
        }
        self.has_auto_suggestions = true;
        if let Some((on, from)) = import() {
            eprintln!(
                "[ruthenium] Command Suggestions {} from {}",
                if on { "on" } else { "off" },
                from.display()
            );
            self.settings.auto_suggestions = on;
        }
        // Written even when it's the default, so the import happens once.
        self.saved.auto_suggestions = !self.settings.auto_suggestions;
    }

    /// Writes the settings if they changed since they were read or last saved.
    pub fn save(&mut self) {
        if self.settings == self.saved {
            return;
        }
        self.bump_revision();
        let Some(path) = &self.path else {
            self.saved = self.settings.clone();
            return;
        };
        match write_over(path, &self.settings.to_toml(), !self.over_broken) {
            Ok(()) => {
                self.saved = self.settings.clone();
                self.over_broken = false;
            }
            Err(e) => eprintln!("[ruthenium] could not save {}: {e}", path.display()),
        }
    }
}

/// Writes `text` to `path` so that a crash or a power cut leaves the old file or the new
/// one, and keeps the old one as `<name>_old`.
pub(crate) fn write_atomically(path: &Path, text: &str) -> std::io::Result<()> {
    write_over(path, text, true)
}

/// As [`write_atomically`]; without `keep`, what `<name>_old` holds stays there.
pub(crate) fn write_over(path: &Path, text: &str, keep: bool) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // (Another client may be writing the same file.)
    let new = beside(path, &format!("_new{}", std::process::id()));
    let written = std::fs::File::create(&new).and_then(|mut f| {
        f.write_all(text.as_bytes())?;
        f.sync_all()
    });
    let moved = written.and_then(|()| {
        if keep && path.exists() {
            let old = beside(path, OLD);
            let _ = std::fs::remove_file(&old);
            if std::fs::hard_link(path, &old).is_err() {
                std::fs::copy(path, &old)?;
            }
        }
        std::fs::rename(&new, path)
    });
    if moved.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_the_file() {
        let s = Settings {
            vsync: false,
            tearing: false,
            vrr_auto_cap: false,
            max_fps: Some(140),
            fullscreen: true,
            quality_tier: QualityPreset::High,
            frame_stats: true,
            menu_size: MenuSize::Larger,
            reduce_motion: true,
            last_server: "play.example.com:25566 \"quoted\"".into(),
            mouse: MouseOptions {
                sensitivity: 0.27464788732394363,
                invert_x: false,
                invert_y: true,
            },
            game: GameOptions {
                fov: 95,
                gui_scale: 3,
                view_bobbing: false,
                entity_shadows: false,
                vignette: false,
                attack_indicator: AttackIndicator::Hotbar,
                damage_tilt: 35,
                fov_effects: 0,
                darkness_effects: 40,
                distortion_effects: 60,
                glint_speed: 100,
                glint_strength: 0,
                clouds: CloudMode::Fast,
                cloud_distance: 12,
                weather: false,
                weather_radius: 5,
                particles: ParticleStatus::Decreased,
                render_distance: 7,
                brightness: 0.3943661971830986,
                biome_blend: 0,
                entity_distance: 3.25,
                chunk_fade: 1.35,
                high_contrast_outline: true,
                hide_lightning_flashes: true,
                smooth_lighting: false,
                menu_background_blur: 0,
            },
            keys: {
                let mut k = KeyBinds::DEFAULT;
                k.set(Action::Attack, Key::Keyboard(13));
                k.set(Action::Use, Key::Mouse(5));
                k.set(Action::Jump, Key::UNBOUND);
                k.set(Action::Hotbar1, Key::Keyboard(300));
                k.set(Action::DebugOverlay, Key::Mouse(9));
                k
            },
            toggle_sneak: true,
            toggle_sprint: false,
            sound: SoundSettings {
                volumes: [
                    0.5,
                    0.0,
                    1.0,
                    0.25,
                    0.3333333333333333,
                    1.0,
                    0.9,
                    0.07,
                    1.0,
                    0.0,
                    0.6,
                ],
                music_frequency: MusicFrequency::Frequent,
                music_toast: MusicToast::PauseAndToast,
            },
            chat_links: false,
            chat_links_prompt: false,
            save_chat_drafts: true,
            auto_suggestions: false,
            only_show_secure_chat: true,
            chat_visibility: ChatVisibility::System,
            chat_delay: 2.5,
            operator_items_tab: true,
            advanced_tooltips: true,
            pause_on_lost_focus: false,
            debug_entries: DebugEntries::load("entity_hitboxes=alwaysOn,fps=inOverlay"),
            debug_gui_scale: 2,
            toggle_attack: true,
            toggle_use: true,
            sprint_window: 0,
            auto_jump: true,
            wheel_sensitivity: crate::vanilla_options::log_mouse(-88),
            discrete_scroll: true,
            skin: SkinOptions {
                parts: 0b101_0110,
                left_handed: true,
            },
            allow_server_listing: false,
            look_for_lan: cfg!(any(windows, target_os = "macos")),
            chat: ChatOptions {
                colours: false,
                background_everywhere: true,
                opacity: 0.3943661971830986,
                background: 0.0,
                scale: 0.75,
                line_spacing: 1.0,
                width: 0.1,
                height_focused: 0.5,
                height_unfocused: 0.0,
            },
            recent_colours: vec![0xFFFF_AA00, 0x4000_FF00],
            hud_profile: "pvp_2".into(),
            hud_editor: HudEditorOptions {
                grid: true,
                grid_size: 16,
                panel: false,
            },
            mods_space: false,
            update_on_restart: false,
            resource_packs: crate::local_packs::Selection {
                packs: vec!["file/Old \"quoted\" \u{e9}.zip".into(), "vanilla".into()],
                incompatible: vec!["file/Old \"quoted\" \u{e9}.zip".into()],
            },
            language: "ja_jp".into(),
            force_unicode_font: true,
            japanese_glyph_variants: !Settings::default().japanese_glyph_variants,
        };
        assert_eq!(Settings::parse(&s.to_toml()), Ok(s.clone()));
        assert!(Settings::has_chat_drafts(&s.to_toml()));
        assert!(Settings::has_auto_suggestions(&s.to_toml()));
        assert!(!Settings::has_chat_drafts("[chat]\n"));
        assert!(!Settings::has_chat_drafts("save_drafts = true\n"));
        assert!(Settings::has_mouse(&s.to_toml()));
        assert!(!Settings::has_mouse(
            "[display]
vsync = true
"
        ));
        // Every double comes back bit for bit, however it prints.
        for v in [0.0, 1.0, 1.0e-5, 0.1 + 0.2, 0.5000000000000001, 5e-324] {
            let mut t = s.clone();
            t.mouse.sensitivity = v;
            let back = Settings::parse(&t.to_toml()).unwrap().mouse.sensitivity;
            assert_eq!(back.to_bits(), v.to_bits(), "{v:?}");
        }
        let d = Settings::default();
        assert_eq!(Settings::parse(&d.to_toml()), Ok(d));
    }

    #[test]
    fn volume_sliders_are_percent_and_keep_vanillas_doubles() {
        let mut s = Settings::default();
        assert_eq!(s.get(Row::Volume(SoundSource::Master)), 100);
        s.set(Row::Volume(SoundSource::Players), 37);
        assert_eq!(s.sound.volumes[SoundSource::Players.index()], 0.37);
        assert_eq!(s.get(Row::Volume(SoundSource::Players)), 37);
        s.set(Row::Volume(SoundSource::Players), 500);
        assert_eq!(s.sound.volumes[SoundSource::Players.index()], 1.0);
        // A value of vanilla's between two steps shows as the nearest.
        s.sound.volumes[SoundSource::Ui.index()] = 0.3943661971830986;
        assert_eq!(s.get(Row::Volume(SoundSource::Ui)), 39);
        assert_eq!(
            s.sound.volumes().get(SoundSource::Ui),
            0.3943661971830986f64 as f32
        );
    }

    #[test]
    fn screen_values_map_to_settings_and_back() {
        let mut s = Settings::default();
        // (Key bindings' rows have no values: they act.)
        // (A row shown in two sections is one setting.)
        let mut rows: Vec<Row> = Vec::new();
        for r in rows_of(&GAME) {
            if !matches!(
                r,
                Row::Key(_) | Row::KeyHeading(_) | Row::Group(_) | Row::ResetKeys | Row::Language
            ) && !rows.contains(&r)
            {
                rows.push(r);
            }
        }
        // Every row keeps what it is set to, and each is a row of its own
        // (except QualityTier, which is a preset that intentionally updates visual rows).
        for (i, &row) in rows.iter().enumerate() {
            let others: Vec<usize> = rows.iter().map(|&r| s.get(r)).collect();
            let new = usize::from(others[i] == 0);
            s.set(row, new);
            if row == Row::QualityTier {
                assert_eq!(s.get(row), new);
                continue;
            }
            for (j, &other) in rows.iter().enumerate() {
                let want = if i == j { new } else { others[j] };
                assert_eq!(s.get(other), want, "{row:?} {other:?}");
            }
        }
        let mut s = Settings::default();
        assert_eq!(
            s.get(Row::MaxFps),
            FPS_STEPS - 1,
            "unlimited is the last step"
        );
        s.set(Row::MaxFps, 0);
        assert_eq!(s.max_fps, Some(10));
        s.set(Row::MaxFps, 11);
        assert_eq!((s.max_fps, s.get(Row::MaxFps)), (Some(120), 11));
        s.set(Row::MaxFps, FPS_STEPS - 1);
        assert_eq!(s.max_fps, None);
        s.set(Row::MenuSize, 3);
        assert_eq!(s.menu_size, MenuSize::Larger);
        // Sliders that start above zero.
        s.set(Row::WeatherRadius, 2);
        s.set(Row::CloudDistance, 10);
        assert_eq!((s.game.weather_radius, s.game.cloud_distance), (5, 12));
        assert_eq!(
            (s.get(Row::WeatherRadius), s.get(Row::CloudDistance)),
            (2, 10)
        );
        assert_eq!(s.get(Row::Fov), 40);
        s.set(Row::Fov, 80);
        assert_eq!(s.game.fov, 110);
        s.set(Row::Fov, 999);
        s.set(Row::DamageTilt, 999);
        assert_eq!((s.game.fov, s.game.damage_tilt), (FOV_MAX, 100));
        // Vanilla's 100% is a half; one between two steps stays as it is until it is set.
        assert_eq!(s.get(Row::Sensitivity), 100);
        s.mouse.sensitivity = 0.274_647_887_323_943_63;
        assert_eq!(s.get(Row::Sensitivity), 55);
        s.set(Row::Sensitivity, 200);
        assert_eq!(s.mouse.sensitivity, 1.0);
        // Out of range in the file.
        let s = Settings::parse(
            "[game]\nfov = 111\ngui_scale = -1\nvignette = 3\nattack_indicator = \"x\"\n\
             damage_tilt = 101\nfov_effects = \"all\"\nglint_speed = 101\nglint_strength = -1\nclouds = true\ncloud_distance = 129\nweather_radius = 2\n\
             menu_background_blur = 11\n",
        )
        .unwrap();
        assert_eq!(s.game, GameOptions::default());
    }

    #[test]
    fn sliders_have_a_label_for_every_step() {
        let s = Settings::default();
        let labels = |row| match s.spec(row).control {
            ControlSpec::Slider(l) => l,
            other => panic!("{other:?}"),
        };
        let fov = labels(Row::Fov);
        assert_eq!([&fov[0], &fov[40], &fov[80]], ["30", "Normal", "Quake Pro"]);
        let scale = labels(Row::GuiScale);
        assert_eq!((scale[0].as_str(), scale.len()), ("Auto", 9));
        let fps = labels(Row::MaxFps);
        assert_eq!((fps[0].as_str(), fps.len()), ("10 fps", FPS_STEPS));
        assert_eq!(labels(Row::Sensitivity).len(), 201);
        assert_eq!(labels(Row::FovEffects)[100], "100%");
        // Glint Speed and Glint Strength: vanilla's defaults, and "Off" at nothing.
        for (row, default) in [(Row::GlintSpeed, 50), (Row::GlintStrength, 75)] {
            let l = labels(row);
            assert_eq!(
                (l[0].as_str(), l[default].as_str(), l.len()),
                ("OFF", &*format!("{default}%"), 101)
            );
            assert_eq!(s.get(row), default);
        }
        // What is shown first is what is set.
        for row in rows_of(&GAME) {
            let spec = s.spec(row);
            let steps = match &spec.control {
                ControlSpec::Switch => 2,
                ControlSpec::Slider(l) | ControlSpec::Choice(l) => l.len(),
                ControlSpec::Key { .. } | ControlSpec::Heading | ControlSpec::Button { .. } => 1,
                ControlSpec::Colour => u32::MAX as usize + 1,
                ControlSpec::Pictures(p) => p.len(),
            };
            assert!(spec.value < steps && !spec.label.is_empty(), "{row:?}");
        }
    }

    #[test]
    fn ruthenium_s_own_settings_are_among_vanilla_s_sections() {
        let game = rows_of(&GAME);
        // Ruthenium's own are among them: the frame statistics with the display's, less
        // motion with what makes the game easier to look at.
        let in_group = |g: &str| GAME.iter().find(|x| x.0 == g).unwrap().1;
        assert!(in_group("Video").contains(&Row::FrameStats));
        assert_eq!(
            in_group("Accessibility")[..2],
            [Row::Group("Motion"), Row::ReduceMotion]
        );
        for row in [
            Row::MenuSize,
            Row::Vsync,
            Row::Tearing,
            Row::MaxFps,
            Row::Fullscreen,
        ] {
            assert!(game.contains(&row));
        }
        // Each is there once, but those vanilla shows on two screens (the chat's look,
        // on Chat Settings and Accessibility Settings).
        let twice = [
            Row::ChatOpacity,
            Row::TextBackgroundOpacity,
            Row::ChatLineSpacing,
            Row::ChatDelay,
        ];
        for (i, r) in game.iter().enumerate() {
            let before = game[..i].iter().filter(|x| *x == r).count();
            let shown_twice = twice.contains(r) || *r == Row::MenuBackgroundBlur;
            assert!(before == 0 || before == 1 && shown_twice, "{r:?}");
        }
        // (Menu Background Blur, on Video Settings and Accessibility Settings.)
        for g in ["Video", "Accessibility"] {
            assert!(in_group(g).contains(&Row::MenuBackgroundBlur), "{g}");
        }
        for g in ["Chat", "Accessibility"] {
            let rows = GAME.iter().find(|x| x.0 == g).unwrap().1;
            assert!(twice.iter().all(|r| rows.contains(r)), "{g}");
        }
        let titles: Vec<&str> = GAME.iter().map(|g| g.0).collect();
        // (The Options window's rail, top to bottom; the last two after a line.)
        let order = [
            "Video",
            "Sound",
            "Controls",
            "Chat",
            "Accessibility",
            "Skin",
            "Language",
            "Resources",
            "Online",
        ];
        assert_eq!(titles, order);
        assert_eq!(titles[GAME_APART], "Resources");
    }

    #[test]
    fn key_bindings_are_kept_by_their_names() {
        let s = Settings::parse(
            "[keys]\n\"key.forward\" = \"key.keyboard.i\"\nkey.attack = \"key.keyboard.j\"\n\
             key.hotbar.1 = \"key.mouse.4\"\n\"key.use\" = \"nonsense\"\n\
             \"key.mystery\" = \"key.keyboard.q\"\n\"key.jump\" = 5\n\
             \"key.sneak\" = \"key.keyboard.unknown\"\n",
        )
        .unwrap();
        let k = &s.keys;
        assert_eq!(k.get(Action::Forward), Key::Keyboard(12));
        assert_eq!(k.get(Action::Attack), Key::Keyboard(13), "a dotted name");
        assert_eq!(k.get(Action::Hotbar1), Key::Mouse(4));
        assert_eq!(k.get(Action::Sneak), Key::UNBOUND);
        // What can't be read keeps the default, and unknown names are dropped.
        assert!(k.is_default(Action::Use) && k.is_default(Action::Jump));
        assert_eq!(k.changed(), 4);
        assert!(!s.to_toml().contains("mystery"));
        // Every binding is written, in options.txt's order, and an empty table is the
        // defaults.
        let text = s.to_toml();
        let at = |name: &str| text.find(&format!("\"{name}\" = ")).unwrap();
        assert!(at("key.attack") < at("key.use") && at("key.use") < at("key.forward"));
        assert!(text.contains("\"key.hotbar.1\" = \"key.mouse.4\"\n"));
        assert_eq!(Settings::parse("[keys]\n").unwrap().keys, KeyBinds::DEFAULT);
        assert!(Settings::has_keys("[keys]\n"));
        assert!(!Settings::has_keys("[controls]\nmouse_sensitivity = 0.5\n"));
        assert!(!Settings::has_keys("keys = 5\n"));
        assert!(Settings::has_keys(&Settings::default().to_toml()));
    }

    #[test]
    fn the_controls_page_lists_every_binding_under_its_heading() {
        let controls = GAME.iter().find(|g| g.0 == "Controls").unwrap();
        let rows = controls.1.to_vec();
        let start = rows.iter().position(|&r| r == Row::ResetKeys).unwrap();
        // Vanilla's mouse settings, then its controls screen's options.
        assert_eq!(rows[..start], CONTROLS_HEAD[..CONTROLS_HEAD.len() - 1]);
        assert_eq!(
            &rows[..6],
            [
                Row::Group("Mouse"),
                Row::Sensitivity,
                Row::WheelSensitivity,
                Row::DiscreteScroll,
                Row::InvertX,
                Row::InvertY,
            ]
        );
        let keys: Vec<Action> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Key(a) => Some(*a),
                _ => None,
            })
            .collect();
        assert_eq!(keys, Action::SORTED);
        let headings: Vec<Category> = rows
            .iter()
            .filter_map(|r| match r {
                Row::KeyHeading(c) => Some(*c),
                _ => None,
            })
            .collect();
        assert_eq!(headings, Category::ALL);
        // Each heading is over its own.
        let mut under = None;
        for r in &rows[start + 1..] {
            match *r {
                Row::KeyHeading(c) => under = Some(c),
                Row::Key(a) => assert_eq!(Some(a.category()), under, "{a:?}"),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn binding_rows_show_their_keys_conflicts_and_resets() {
        let mut s = Settings::default();
        let names = KeyNaming {
            lang: None,
            system: &|v| (v == 26).then(|| "W".to_owned()),
            language: "English (US)",
        };
        let spec = |s: &Settings, r| s.key_spec(r, &names).unwrap();
        let control = |s: &Settings, r| spec(s, r).control;
        assert_eq!(
            control(&s, Row::Key(Action::Forward)),
            ControlSpec::Key {
                key: "W".into(),
                conflict: false,
                reset: false
            }
        );
        assert_eq!(spec(&s, Row::Key(Action::Forward)).label, "Walk Forward");
        assert_eq!(
            spec(&s, Row::KeyHeading(Category::Misc)).label,
            "Miscellaneous"
        );
        assert_eq!(
            control(&s, Row::ResetKeys),
            ControlSpec::Button {
                label: "Reset Keys".into(),
                enabled: false
            }
        );
        s.keys.set(Action::Jump, Key::Keyboard(26));
        let jump = spec(&s, Row::Key(Action::Jump));
        assert_eq!(
            jump.control,
            ControlSpec::Key {
                key: "W".into(),
                conflict: true,
                reset: true
            }
        );
        assert_eq!(jump.detail, "Also used by Walk Forward");
        assert_eq!(
            spec(&s, Row::Key(Action::Forward)).detail,
            "Also used by Jump"
        );
        let reset = spec(&s, Row::ResetKeys);
        assert_eq!(reset.detail, "1 key differs from the default");
        assert!(matches!(
            reset.control,
            ControlSpec::Button { enabled: true, .. }
        ));
        s.keys.set(Action::Use, Key::Mouse(4));
        assert_eq!(
            control(&s, Row::Key(Action::Use)),
            ControlSpec::Key {
                key: "Button 4".into(),
                conflict: false,
                reset: true
            }
        );
        // The game's language names them, where it is loaded.
        let mut lang = std::collections::HashMap::new();
        lang.insert("key.use".to_owned(), "Use Item/Place Block".to_owned());
        lang.insert("key.mouse".to_owned(), "Button %1$s".to_owned());
        let with = KeyNaming {
            lang: Some(&lang),
            ..names
        };
        assert_eq!(
            s.key_spec(Row::Key(Action::Use), &with).unwrap().label,
            "Use Item/Place Block"
        );
        assert_eq!(s.key_spec(Row::Fov, &names), None);
    }

    #[test]
    fn key_bindings_are_imported_once_when_the_file_has_none() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("keys");
        let path = SettingsFile::path_in(&dir);
        let mut imported = KeyBinds::DEFAULT;
        imported.set(Action::Forward, Key::Keyboard(82));
        let vanilla = VanillaKeys {
            keys: imported.clone(),
            toggle_sneak: false,
            toggle_sprint: true,
        };
        let mut f = SettingsFile::load(path.clone());
        f.import_keys(|| Some((vanilla, PathBuf::from("options.txt"))));
        assert_eq!(f.settings.keys, imported);
        assert!(f.settings.toggle_sprint && !f.settings.toggle_sneak);
        // Saved at once, though nothing else changed.
        f.save();
        let again = SettingsFile::load(path.clone());
        assert_eq!(again.settings.keys, imported);
        assert!(again.settings.toggle_sprint);
        // The file has them now: no second import.
        let mut f = again;
        f.import_keys(|| panic!("imported twice"));
        // Nothing to import still writes them, so it is asked once.
        let _ = std::fs::remove_dir_all(&dir);
        let mut f2 = SettingsFile::load(path.clone());
        f2.import_keys(|| None);
        f2.save();
        assert!(std::fs::read_to_string(&path).unwrap().contains("[keys]"));
        let _ = std::fs::remove_dir_all(&dir);
        drop(f);
    }

    #[test]
    fn command_suggestions_are_on_by_default_and_imported_once() {
        let spec = Settings::default().spec(Row::AutoSuggestions);
        assert_eq!(
            (spec.label.as_str(), spec.control, spec.value),
            ("Command Suggestions", ControlSpec::Switch, 1)
        );
        assert!(
            !Settings::parse("[chat]\nauto_suggestions = false\n")
                .unwrap()
                .auto_suggestions
        );
        assert!(Settings::parse("[chat]\n").unwrap().auto_suggestions);
        let tmp = tempfile::tempdir().unwrap();
        let path = SettingsFile::path_in(&tmp.path().join("suggest"));
        // Vanilla's off: taken, and written at once.
        let mut f = SettingsFile::load(path.clone());
        f.import_auto_suggestions(|| Some((false, PathBuf::from("options.txt"))));
        assert!(!f.settings.auto_suggestions);
        f.save();
        let mut again = SettingsFile::load(path.clone());
        assert!(!again.settings.auto_suggestions);
        again.import_auto_suggestions(|| panic!("imported twice"));
        // None to import: the default is written, so it is asked once.
        let path = SettingsFile::path_in(&tmp.path().join("default"));
        let mut f = SettingsFile::load(path.clone());
        f.import_auto_suggestions(|| None);
        f.save();
        let mut again = SettingsFile::load(path);
        assert!(again.settings.auto_suggestions);
        again.import_auto_suggestions(|| panic!("imported twice"));
    }

    #[test]
    fn text_background_is_the_chats_only_until_it_is_everywhere() {
        let mut s = Settings::default();
        let page = GAME.iter().find(|g| g.0 == "Accessibility").unwrap().1;
        let at = page.iter().position(|r| *r == Row::TextBackground).unwrap();
        // (Over its opacity, under the Text heading.)
        assert_eq!(
            page[at - 1..=at + 1],
            [
                Row::Group("Text"),
                Row::TextBackground,
                Row::TextBackgroundOpacity
            ]
        );
        assert_eq!(s.spec(Row::TextBackground).label, "Text Background");
        s.set(Row::TextBackgroundOpacity, 80);
        assert_eq!(
            (s.get(Row::TextBackground), s.chat.background_opacity(0.25)),
            (0, 0.25)
        );
        s.set(Row::TextBackground, 1);
        assert!(s.chat.background_everywhere);
        assert_eq!(s.chat.background_opacity(0.25), 0.8);
        let back = Settings::parse(&s.to_toml()).unwrap();
        assert_eq!(back.get(Row::TextBackground), 1);
    }

    #[test]
    fn the_chat_option_colors_and_delay_are_rows_and_go_to_the_server() {
        let mut s = Settings::default();
        assert_eq!(s.spec(Row::ChatVisibility).label, "Chat");
        assert_eq!(s.get(Row::ChatVisibility), 0);
        s.set(Row::ChatVisibility, 2);
        assert_eq!(s.chat_visibility, ChatVisibility::Hidden);
        s.set(Row::ChatColors, 0);
        assert!(!s.chat.colours);
        let info = s.client_information();
        assert_eq!(
            (info.chat_visibility, info.chat_colors),
            (ChatVisibility::Hidden, false)
        );
        // The delay's slider: None, then tenths of a second up to six.
        let ControlSpec::Slider(steps) = s.spec(Row::ChatDelay).control else {
            panic!()
        };
        assert_eq!(
            (steps.len(), &*steps[0], &*steps[25], &*steps[60]),
            (61, "None", "2.5 s", "6.0 s")
        );
        s.set(Row::ChatDelay, 25);
        assert_eq!((s.chat_delay, s.get(Row::ChatDelay)), (2.5, 25));
        // In the file; odd values left out.
        let again = Settings::parse(&s.to_toml()).unwrap();
        assert_eq!(
            (again.chat_visibility, again.chat.colours, again.chat_delay),
            (ChatVisibility::Hidden, false, 2.5)
        );
        let odd = Settings::parse("[chat]\nvisibility = \"loud\"\ndelay = 9.0\n").unwrap();
        assert_eq!(
            (odd.chat_visibility, odd.chat_delay),
            (ChatVisibility::Full, 0.0)
        );
    }

    #[test]
    fn save_unsent_chats_is_imported_once_and_is_the_chat_pages() {
        let chat = GAME.iter().find(|g| g.0 == "Chat").unwrap();
        // Its switches and choices first, Save Unsent Chats last of them; then how it
        // looks, Chat Delay after the line spacing.
        let look = chat
            .1
            .iter()
            .position(|r| *r == Row::Group("Look"))
            .unwrap();
        assert_eq!(chat.1[look - 1], Row::SaveChatDrafts);
        assert_eq!(
            chat.1[..5],
            [
                Row::Group("Chat"),
                Row::ChatVisibility,
                Row::ChatColors,
                Row::ChatLinks,
                Row::ChatLinksPrompt,
            ]
        );
        let spacing = chat
            .1
            .iter()
            .position(|r| *r == Row::ChatLineSpacing)
            .unwrap();
        assert_eq!(chat.1[spacing + 1], Row::ChatDelay);
        let d = Settings::default();
        assert_eq!(d.spec(Row::ChatLinks).label, "Web Links");
        assert_eq!(d.spec(Row::ChatLinksPrompt).label, "Prompt on Links");
        assert!(d.chat_links && d.chat_links_prompt);
        // (In `ChatOptionsScreen`'s order, among the switches.)
        let at = chat
            .1
            .iter()
            .position(|r| *r == Row::AutoSuggestions)
            .unwrap();
        assert_eq!(
            chat.1[at - 1..look],
            [
                Row::ChatLinksPrompt,
                Row::AutoSuggestions,
                Row::OnlyShowSecureChat,
                Row::SaveChatDrafts
            ]
        );
        let spec = Settings::default().spec(Row::SaveChatDrafts);
        assert_eq!(
            (spec.label.as_str(), spec.control, spec.value),
            ("Save Unsent Chats", ControlSpec::Switch, 0)
        );
        assert!(
            !Settings::parse("[chat]\nsave_drafts = 1\n")
                .unwrap()
                .save_chat_drafts
        );
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("drafts");
        let path = SettingsFile::path_in(&dir);
        // Vanilla's on: taken, and written at once.
        let mut f = SettingsFile::load(path.clone());
        f.import_chat_drafts(|| Some((true, PathBuf::from("options.txt"))));
        assert!(f.settings.save_chat_drafts);
        f.save();
        let mut again = SettingsFile::load(path.clone());
        assert!(again.settings.save_chat_drafts);
        again.import_chat_drafts(|| panic!("imported twice"));
        // Vanilla's off (the default) is written too, so it is asked once.
        let _ = std::fs::remove_dir_all(&dir);
        let mut f = SettingsFile::load(path.clone());
        f.import_chat_drafts(|| Some((false, PathBuf::from("options.txt"))));
        f.save();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("save_drafts = false")
        );
        // No options.txt: the default, written.
        let _ = std::fs::remove_dir_all(&dir);
        let mut f = SettingsFile::load(path.clone());
        f.import_chat_drafts(|| None);
        f.save();
        assert!(Settings::has_chat_drafts(
            &std::fs::read_to_string(&path).unwrap()
        ));
    }

    #[test]
    fn unusable_values_take_their_defaults() {
        let s = Settings::parse(
            "[display]\nvsync = \"yes\"\nmax_fps = 1000\nfullscreen = true\n\
             [interface]\nmenu_size = \"huge\"\n[multiplayer]\nlast_server = 7\n",
        )
        .unwrap();
        assert!(s.vsync && s.fullscreen);
        assert_eq!(s.max_fps, Some(FPS_MAX));
        assert_eq!(s.menu_size, MenuSize::Default);
        assert_eq!(s.last_server, "");
        // Odd rates snap down to the slider's steps; tiny ones go up to the first.
        let rate = |t: &str| Settings::parse(t).unwrap().max_fps;
        assert_eq!(rate("[display]\nmax_fps = 145"), Some(140));
        assert_eq!(rate("[display]\nmax_fps = 3"), Some(FPS_STEP));
        assert_eq!(rate("[display]\nmax_fps = -5"), None);
        assert_eq!(rate(""), None);
        assert!(Settings::parse("[display\n").is_err());
    }

    /// The packs chosen are this client's own: nothing of the launcher's `resourcePacks`
    /// or `incompatibleResourcePacks` is taken, and a file without them has none.
    #[test]
    fn resource_packs_are_never_imported() {
        assert!(
            IMPORTS
                .iter()
                .all(|(section, key, _)| *section != "resource_packs" && !key.contains("pack")),
        );
        let s = Settings::parse("").unwrap();
        assert_eq!(s.resource_packs, crate::local_packs::Selection::default());
        let read = |t: &str| Settings::parse(t).unwrap().resource_packs;
        let r = read(
            "[resource_packs]\nselected = [\"vanilla\", 5, \"file/x\"]\nincompatible = \"x\"\n",
        );
        assert_eq!(r.packs, ["vanilla", "file/x"]);
        assert!(r.incompatible.is_empty());
    }

    /// The modules' Space Style starts on, and is kept off once turned off; a value of
    /// the wrong type reads as on.
    #[test]
    fn the_modules_space_style_is_kept() {
        let s = Settings::default();
        assert!(s.mods_space);
        assert!(s.to_toml().contains("[modules]\n"));
        let off = Settings {
            mods_space: false,
            ..s.clone()
        };
        assert_eq!(Settings::parse(&off.to_toml()), Ok(off));
        let read = |t: &str| Settings::parse(t).unwrap().mods_space;
        assert!(!read("[modules]\nspace_style = false\n"));
        assert!(read("[modules]\nspace_style = 0\n"));
        assert!(read(""));
    }

    #[test]
    fn the_hud_editor_s_grid_and_panel_are_kept_and_odd_sizes_left_out() {
        let s = Settings::default();
        assert_eq!(s.hud_editor, HudEditorOptions::default());
        assert!(s.to_toml().contains("[hud_editor]\n"));
        assert_eq!(Settings::parse(&s.to_toml()), Ok(s.clone()));
        let read = |t: &str| Settings::parse(t).unwrap().hud_editor;
        let o = read("[hud_editor]\ngrid = true\ngrid_size = 32\npanel = false\n");
        assert_eq!((o.grid, o.grid_size, o.panel), (true, 32, false));
        // A size the grid cannot have, or of the wrong type: the default.
        for size in ["7", "-8", "\"8\"", "1e9"] {
            let o = read(&format!("[hud_editor]\ngrid_size = {size}\n"));
            assert_eq!(o.grid_size, 8, "{size}");
        }
    }

    #[test]
    fn the_colours_picked_last_are_kept_newest_first() {
        let mut s = Settings::default();
        assert!(s.to_toml().contains("[colour_picker]\n"));
        s.recent_colours = vec![0xFFCF_2846, 0x80FF_FFFF, 0xFF00_00AA];
        let text = s.to_toml();
        assert!(
            text.contains("recent = [\"#CF2846\", \"#80FFFFFF\", \"#0000AA\"]\n"),
            "{text}"
        );
        assert_eq!(Settings::parse(&text), Ok(s));
        // What is no colour, a colour twice, more than are kept: left out.
        let listed = (0..12).map(|k| format!("\"#0000{k:02X}\""));
        let text = format!(
            "[colour_picker]\nrecent = [\"red\", 3, \"#FFFFFF\", \"#ffffff\", {}]\n",
            listed.collect::<Vec<_>>().join(", ")
        );
        let read = Settings::parse(&text).unwrap().recent_colours;
        assert_eq!(read.len(), RECENT);
        assert_eq!(&read[..3], [0xFFFF_FFFF, 0xFF00_0000, 0xFF00_0001]);
    }

    #[test]
    fn saves_only_changes_and_keeps_the_old_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("settings");
        let path = SettingsFile::path_in(&dir);
        let mut f = SettingsFile::load(path.clone());
        assert_eq!(f.settings, Settings::default());
        f.save();
        assert!(!path.exists(), "nothing changed, nothing written");
        f.settings.vsync = false;
        f.save();
        assert!(!SettingsFile::load(path.clone()).settings.vsync);
        f.settings.max_fps = Some(60);
        f.save();
        let old = std::fs::read_to_string(path.with_file_name("client.toml_old")).unwrap();
        assert!(old.contains("max_fps = \"unlimited\""));
        assert_eq!(SettingsFile::load(path).settings.max_fps, Some(60));
    }

    #[test]
    fn a_broken_file_is_kept_and_what_was_saved_before_it_used() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("client.toml");
        let read = |end: &str| std::fs::read_to_string(beside(&path, end)).ok();
        let none = || -> Option<(VanillaOptions, PathBuf)> { panic!("nothing is imported") };
        let mut f = SettingsFile::load(path.clone());
        f.settings.max_fps = Some(60);
        f.save();
        f.settings.max_fps = Some(70);
        f.save();
        assert_eq!((f.take_trouble(), f.is_new()), (None, true));
        let before = read("_old").unwrap();
        // A mistake in an edit, an empty file, one that isn't text.
        for broken in [&b"[display\nvsync = no"[..], b" \n", b"\0\0\xFF\xFE"] {
            std::fs::write(&path, broken).unwrap();
            let mut f = SettingsFile::load(path.clone());
            assert_eq!(f.settings.max_fps, Some(60), "the one saved before");
            assert!(!f.is_new(), "no preset goes over it");
            f.import_vanilla(none);
            f.save();
            assert_eq!(std::fs::read(&path).unwrap(), broken, "nothing changed");
            assert_eq!(std::fs::read(beside(&path, "_broken")).unwrap(), broken);
            let trouble = f.take_trouble().unwrap();
            assert_eq!(
                trouble,
                Trouble::Damaged {
                    before: true,
                    kept: true
                }
            );
            let (_, message) = trouble.told("Settings", "client.toml");
            assert!(message.contains("client.toml_broken"), "{message}");
            // A change is saved over it, and the good one before it isn't lost for it.
            f.settings.vsync = !f.settings.vsync;
            f.save();
            assert_eq!(read("_old").as_ref(), Some(&before));
            assert_eq!(std::fs::read(beside(&path, "_broken")).unwrap(), broken);
            let again = SettingsFile::load(path.clone());
            assert_eq!((again.settings, again.trouble), (f.settings.clone(), None));
            // And the save after that keeps the one before it again.
            f.settings.vsync = !f.settings.vsync;
            f.save();
            assert_ne!(read("_old").as_ref(), Some(&before));
            std::fs::write(beside(&path, "_old"), &before).unwrap();
        }
        // Nothing before it: the defaults.
        std::fs::remove_file(beside(&path, "_old")).unwrap();
        std::fs::write(&path, "[display").unwrap();
        let mut f = SettingsFile::load(path.clone());
        assert_eq!(f.settings, Settings::default());
        assert!(matches!(
            f.take_trouble(),
            Some(Trouble::Damaged { before: false, .. })
        ));
        assert_eq!(f.take_trouble(), None, "told once");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_left_alone() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("client.toml");
        std::fs::write(&path, "[display]\nvsync = false\n").unwrap();
        let mode = |m| std::fs::set_permissions(&path, PermissionsExt::from_mode(m)).unwrap();
        mode(0);
        if std::fs::read(&path).is_ok() {
            return; // (Root reads anything.)
        }
        let mut f = SettingsFile::load(path.clone());
        assert_eq!(f.take_trouble(), Some(Trouble::Unreadable));
        f.settings.max_fps = Some(60);
        f.save();
        mode(0o600);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "[display]\nvsync = false\n");
    }

    #[test]
    fn writing_leaves_nothing_beside_the_file_but_the_old_one() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.toml");
        for text in ["1", "2", "3"] {
            write_atomically(&path, text).unwrap();
        }
        let mut names: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["a.toml", "a.toml_old"]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "3");
        assert_eq!(std::fs::read_to_string(beside(&path, OLD)).unwrap(), "2");
    }

    #[test]
    fn a_first_launchs_preset_leaves_what_vanilla_had() {
        let tmp = tempfile::tempdir().unwrap();
        let load = |name: &str| SettingsFile::load(tmp.path().join(name));
        let options = "version:4671\nrenderDistance:9\nrenderClouds:\"false\"\nfov:0.5\n";
        let mut f = load("a.toml");
        f.import_vanilla(|| Some((VanillaOptions::read(options), PathBuf::from("options.txt"))));
        // (What a command line sets afterwards is not the game's options: it stays.)
        f.settings.vsync = !Settings::default().vsync;
        f.apply_first_tier(QualityTier::High);
        let g = &f.settings.game;
        assert_eq!((g.render_distance, g.clouds), (9, CloudMode::Off));
        assert_eq!(g.entity_distance, 1.5, "the preset's: vanilla said nothing");
        assert_ne!(f.settings.vsync, Settings::default().vsync);
        // Without vanilla's options it is the preset as it is.
        let mut f = load("b.toml");
        f.import_vanilla(|| None);
        f.apply_first_tier(QualityTier::High);
        let mut preset = GameOptions::default();
        preset.apply_tier(QualityTier::High);
        assert_eq!(f.settings.game, preset);
    }

    #[test]
    fn vanillas_options_are_taken_once_where_the_file_has_none() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("client.toml");
        std::fs::write(&path, "[game]\nfov = 90\n[skin]\nhat = true\n").unwrap();
        let mut f = SettingsFile::load(path.clone());
        let vanilla = "version:4671\nfov:0.5\nrenderDistance:20\ngamma:1.0\nbiomeBlendRadius:5\n\
            entityDistanceScaling:2.5\nchunkSectionFadeInTime:0.25\nhighContrastBlockOutline:true\n\
            hideLightningFlashes:true\n\
            toggleAttack:true\ntoggleUse:true\nsprintWindow:0\nautoJump:true\nmouseWheelSensitivity:2.0\n\
            discrete_mouse_scroll:true\nmodelPart_hat:false\nmodelPart_cape:false\n\
            mainHand:\"left\"\nallowServerListing:false\nmaxFps:260\nenableVsync:false\n\
            glintSpeed:0.3\nrenderClouds:\"fast\"\nparticles:2\nattackIndicator:2\n\
            lastServer:example.org\nadvancedItemTooltips:true\npauseOnLostFocus:false\nguiScale:120\nbobView:false\n\
            fovEffectScale:0.25\ndarknessEffectScale:0.5\ndamageTiltStrength:0.0\nscreenEffectScale:0.75\n\
            operatorItemsTab:true\nao:false\nchatLinks:false\nchatLinksPrompt:false\nonlyShowSecureChat:true\n\
            chatVisibility:4\nchatColors:false\nchatDelay:2.54\nmenuBackgroundBlurriness:2\n";
        f.import_vanilla(|| Some((VanillaOptions::read(vanilla), PathBuf::from("options.txt"))));
        let s = f.settings.clone();
        // What the file had stays.
        assert_eq!(s.game.fov, 90);
        assert_eq!(
            s.skin.parts,
            0x7F & !1,
            "the hat the file's, the cape vanilla's"
        );
        let g = &s.game;
        assert_eq!(
            (
                g.render_distance,
                g.brightness,
                g.biome_blend,
                g.entity_distance,
                g.chunk_fade
            ),
            (20, 1.0, 5, 2.5, 0.25)
        );
        assert!(g.high_contrast_outline && !g.view_bobbing && !g.smooth_lighting);
        assert!(g.hide_lightning_flashes);
        assert_eq!(g.menu_background_blur, 2);
        assert_eq!((g.glint_speed, g.fov_effects, g.damage_tilt), (30, 25, 0));
        // Darkness Pulsing's file holds its slider's place: the square of it.
        assert_eq!(g.darkness_effects, 25);
        assert_eq!(g.distortion_effects, 75);
        assert_eq!(
            (g.clouds, g.particles),
            (CloudMode::Fast, ParticleStatus::Minimal)
        );
        assert_eq!(g.attack_indicator, AttackIndicator::Hotbar);
        assert_eq!(g.gui_scale, GUI_SCALE_MAX, "as large as Ruthenium goes");
        assert!(s.toggle_attack && s.toggle_use && s.discrete_scroll && s.operator_items_tab);
        assert_eq!(s.sprint_window, 0);
        assert!(s.auto_jump);
        assert_eq!(s.wheel_sensitivity, crate::vanilla_options::log_mouse(30));
        assert!(s.skin.left_handed && !s.allow_server_listing && s.only_show_secure_chat);
        // (Vanilla's chat visibility wraps: 4 is Commands Only; the delay goes to tenths.)
        assert_eq!(
            (s.chat_visibility, s.chat.colours, s.chat_delay),
            (ChatVisibility::System, false, 2.5)
        );
        assert_eq!((s.max_fps, s.vsync), (None, false));
        assert_eq!(s.last_server, "example.org");
        assert!(s.advanced_tooltips);
        assert!(!s.pause_on_lost_focus);
        assert!(!s.chat_links && !s.chat_links_prompt);
        // Saved as it is, and never taken again.
        f.save();
        let mut again = SettingsFile::load(path);
        assert_eq!(again.settings, s);
        again.import_vanilla(|| panic!("vanilla's options read twice"));
        // Defaults where vanilla's file says nothing usable.
        let tmp2 = tempfile::TempDir::new().unwrap();
        let mut fresh = SettingsFile::load(tmp2.path().join("client.toml"));
        fresh.import_vanilla(|| Some((VanillaOptions::read("fov:x\n"), PathBuf::from("o"))));
        assert_eq!(fresh.settings, Settings::default());
        fresh.save();
        assert!(
            tmp2.path().join("client.toml").exists(),
            "written once, all the same"
        );
    }

    #[test]
    fn the_server_is_told_the_options_it_reads() {
        use ruthenium_protocol::packets::{ClientInformation, MainHand};
        assert_eq!(
            Settings::default().client_information(),
            ClientInformation::default()
        );
        let mut s = Settings::default();
        s.set(Row::RenderDistance, 30);
        s.set(Row::ModelPart(6), 0);
        s.set(Row::ModelPart(0), 0);
        s.set(Row::MainHand, 0);
        s.set(Row::AllowServerListing, 0);
        s.set(Row::Particles, 2);
        let info = s.client_information();
        assert_eq!(info.view_distance, 32);
        assert_eq!(info.model_parts, 0b011_1110);
        assert_eq!(info.main_hand, MainHand::Left);
        assert!(!info.allows_listing);
        assert_eq!(info.particles, ParticleStatus::Minimal);
        assert_eq!(info.language, "en_us");
    }

    #[test]
    fn the_new_sliders_step_as_vanillas() {
        let mut s = Settings::default();
        // Defaults show where vanilla's do.
        assert_eq!(s.get(Row::RenderDistance), 10, "12 chunks");
        assert_eq!(s.get(Row::Brightness), 50);
        assert_eq!(s.get(Row::BiomeBlend), 2);
        assert_eq!(s.get(Row::EntityDistance), 2, "100%");
        assert_eq!(s.get(Row::ChunkFade), 15, "0.75 s");
        assert_eq!(s.get(Row::SprintWindow), 7);
        assert_eq!(s.get(Row::WheelSensitivity), 200, "1.00");
        assert_eq!(s.get(Row::MainHand), 1, "right");
        // Their values.
        s.set(Row::EntityDistance, 18);
        s.set(Row::ChunkFade, 40);
        s.set(Row::WheelSensitivity, 0);
        s.set(Row::Brightness, 100);
        assert_eq!(
            (
                s.game.entity_distance,
                s.game.chunk_fade,
                s.wheel_sensitivity,
                s.game.brightness
            ),
            (5.0, 2.0, 0.01, 1.0)
        );
        let labels = |s: &Settings, row| match s.spec(row).control {
            ControlSpec::Slider(l) => l,
            other => panic!("{other:?}"),
        };
        let blend = labels(&s, Row::BiomeBlend);
        assert_eq!([&blend[0], &blend[7]], ["OFF (Fastest)", "15x15 (Maximum)"]);
        let gamma = labels(&s, Row::Brightness);
        assert_eq!(
            [&gamma[0], &gamma[50], &gamma[100], &gamma[1]],
            ["Moody", "Default", "Bright", "1"]
        );
        let wheel = labels(&s, Row::WheelSensitivity);
        assert_eq!(
            [&wheel[0], &wheel[200], &wheel[300]],
            ["0.01", "1.00", "10.00"]
        );
        assert_eq!(labels(&s, Row::ChunkFade)[..2], ["None", "0.05 s"]);
        assert_eq!(labels(&s, Row::SprintWindow)[..2], ["OFF", "1"]);
        let blur = labels(&s, Row::MenuBackgroundBlur);
        assert_eq!([&blur[0], &blur[5], &blur[10]], ["OFF", "5", "10"]);
        let sens = labels(&s, Row::Sensitivity);
        assert_eq!(
            [&sens[0], &sens[100], &sens[200]],
            ["*yawn*", "100%", "HYPERSPEED!!!"]
        );
        for row in [
            Row::DamageTilt,
            Row::FovEffects,
            Row::DarknessEffects,
            Row::DistortionEffects,
        ] {
            assert_eq!(labels(&s, row)[0], "OFF", "{row:?}");
        }
        // Vanilla's sections: View Bobbing is Accessibility's, the skin has its own.
        let in_group = |title| GAME.iter().find(|g| g.0 == title).unwrap().1;
        assert!(in_group("Accessibility").contains(&Row::ViewBobbing));
        assert!(!in_group("Video").contains(&Row::ViewBobbing));
        let shown = |g| {
            in_group(g)
                .iter()
                .filter(|r| !matches!(r, Row::Group(_)))
                .count()
        };
        assert_eq!(shown("Skin"), 8);
        assert_eq!(in_group("Online"), [Row::AllowServerListing]);
    }

    /// The language and the fonts' options: vanilla's `lang`, `forceUnicodeFont` and
    /// `japaneseGlyphVariants` taken once, and the language told to the server.
    #[test]
    fn the_language_is_imported_and_told_to_the_server() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("client.toml");
        let mut f = SettingsFile::load(path.clone());
        let vanilla =
            "version:4671\nlang:ja_jp\nforceUnicodeFont:true\njapaneseGlyphVariants:true\n";
        f.import_vanilla(|| Some((VanillaOptions::read(vanilla), PathBuf::from("options.txt"))));
        let s = f.settings.clone();
        assert_eq!(s.language, "ja_jp");
        assert!(s.force_unicode_font && s.japanese_glyph_variants);
        assert_eq!(s.client_information().language, "ja_jp");
        f.save();
        let mut again = SettingsFile::load(path);
        assert_eq!(again.settings, s);
        again.import_vanilla(|| panic!("vanilla's options read twice"));
        // Any code is kept as vanilla keeps it; an empty one is not.
        let odd = VanillaOptions::read("lang:\nforceUnicodeFont:yes\n");
        let mut s = Settings::default();
        for (_, _, import) in IMPORTS {
            import(&odd, &mut s);
        }
        assert_eq!(s.language, "en_us");
        assert!(!s.force_unicode_font);
        // The Language page: the language, then the fonts' two switches.
        let names = KeyNaming {
            language: "Deutsch (Deutschland)",
            ..KeyNaming::PLAIN
        };
        let page = Settings::default().sections_named(&GAME, &names);
        let language = page.iter().find(|p| p.title == "Language").unwrap();
        assert_eq!(language.title, "Language");
        let labels: Vec<&str> = language.settings.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Language",
                "Font",
                "Force Unicode Font",
                "Japanese Glyph Variants"
            ]
        );
        assert_eq!(language.settings[0].detail, "Deutsch (Deutschland)");
        assert!(matches!(
            &language.settings[0].control,
            ControlSpec::Button { label, enabled: true } if label == "Language..."
        ));
    }

    /// With the game's English read, every row, value and page reads as it does with no
    /// language read: the English in the code is vanilla's for every key it names.
    #[test]
    fn the_menus_read_the_same_in_vanillas_english() {
        let Some(game) = crate::language::test_game_dir() else {
            eprintln!("RUTHENIUM_GAME_DIR is not set; skipped");
            return;
        };
        let s = Settings::default();
        let names = KeyNaming::PLAIN;
        ruthenium_ui::lang::set(None);
        let without = s.sections_named(&GAME, &names);
        let en = crate::language::load_vanilla(&game, "en_us").unwrap();
        ruthenium_ui::lang::set(Some(en.lang.clone()));
        let with = s.sections_named(&GAME, &names);
        let de = crate::language::load_vanilla(&game, "de_de").unwrap();
        ruthenium_ui::lang::set(Some(de.lang.clone()));
        let german = s.sections_named(&GAME, &names);
        ruthenium_ui::lang::set(None);
        for (a, b) in with.iter().zip(&without) {
            assert_eq!(a.title, b.title);
            for (x, y) in a.settings.iter().zip(&b.settings) {
                assert_eq!((&x.label, &x.detail), (&y.label, &y.detail), "{}", b.title);
                assert!(x.control == y.control, "{}: {}", b.title, y.label);
            }
        }
        // And in German they read otherwise (the keys are there).
        let video = |p: &[SectionSpec]| p[0].title.clone();
        assert_ne!(video(&german), video(&without));
        let fov = |p: &[SectionSpec]| {
            p.iter()
                .flat_map(|s| &s.settings)
                .find(|r| r.label == "FOV" || r.label == "Sichtfeld")
                .map(|r| r.label.clone())
        };
        assert_eq!(fov(&german).as_deref(), Some("Sichtfeld"));
        for (k, english) in ruthenium_ui::lang::labels() {
            assert_eq!(en.lang.get(k).map(String::as_str), Some(english), "{k}");
        }
    }

    #[test]
    fn quality_tier_detects_gpu_classes() {
        use ruthenium_gpu::DeviceCaps;
        use ruthenium_gpu::vk::PhysicalDeviceType;
        const GIB: u64 = 1 << 30;

        let rtx = DeviceCaps {
            name: "NVIDIA GeForce RTX 4060".into(),
            device_type: PhysicalDeviceType::DISCRETE_GPU,
            ..DeviceCaps::default()
        };
        assert_eq!(QualityTier::detect(&rtx, 8 * GIB), QualityTier::High);

        let low_vram_dgpu = DeviceCaps {
            name: "NVIDIA GeForce GTX 1050".into(),
            device_type: PhysicalDeviceType::DISCRETE_GPU,
            ..DeviceCaps::default()
        };
        assert_eq!(
            QualityTier::detect(&low_vram_dgpu, 2 * GIB),
            QualityTier::Balanced
        );

        let intel_uhd = DeviceCaps {
            name: "Intel(R) UHD Graphics 730 (ADL-S GT0.5)".into(),
            device_type: PhysicalDeviceType::INTEGRATED_GPU,
            ..DeviceCaps::default()
        };
        assert_eq!(QualityTier::detect(&intel_uhd, 16 * GIB), QualityTier::Low);

        let iris_xe = DeviceCaps {
            name: "Intel(R) Iris(R) Xe Graphics".into(),
            device_type: PhysicalDeviceType::INTEGRATED_GPU,
            ..DeviceCaps::default()
        };
        assert_eq!(
            QualityTier::detect(&iris_xe, 8 * GIB),
            QualityTier::Balanced
        );

        let apple_max = DeviceCaps {
            name: "Apple M3 Max".into(),
            vendor_id: 0x106B,
            device_type: PhysicalDeviceType::INTEGRATED_GPU,
            ..DeviceCaps::default()
        };
        assert_eq!(QualityTier::detect(&apple_max, 36 * GIB), QualityTier::High);

        let software = DeviceCaps {
            name: "llvmpipe (LLVM 19.1.7, 256 bits)".into(),
            device_type: PhysicalDeviceType::CPU,
            ..DeviceCaps::default()
        };
        assert_eq!(QualityTier::detect(&software, 16 * GIB), QualityTier::Low);
    }

    #[test]
    fn quality_preset_applies_and_round_trips_toml() {
        let mut s = Settings::default();
        assert_eq!(s.quality_tier, QualityPreset::Auto);
        // Selecting Low applies Low game options.
        s.set(Row::QualityTier, 1);
        assert_eq!(s.quality_tier, QualityPreset::Low);
        assert_eq!(s.game.render_distance, 8);
        assert_eq!(s.game.clouds, CloudMode::Fast);
        assert!(!s.game.vignette);
        assert!(!s.game.smooth_lighting);
        assert_eq!(s.game.biome_blend, 0);
        assert_eq!(s.game.menu_background_blur, 0);

        let parsed = Settings::parse(&s.to_toml()).expect("parse quality_tier");
        assert_eq!(parsed.quality_tier, QualityPreset::Low);
        assert_eq!(parsed.game.render_distance, 8);

        // Selecting High raises render distance and restores Fancy visuals.
        s.set(Row::QualityTier, 3);
        assert_eq!(s.quality_tier, QualityPreset::High);
        assert_eq!(s.game.render_distance, 16);
        assert_eq!(s.game.clouds, CloudMode::Fancy);
        assert!(s.game.vignette);
        assert!(s.game.smooth_lighting);
    }

    #[test]
    fn how_far_clouds_and_weather_go_shows_only_while_they_do() {
        let rows = rows_of(&GAME);
        let conditions = row_conditions(&GAME);
        let of = |row: Row| {
            let at = rows.iter().position(|&r| r == row).unwrap();
            let c: Vec<_> = conditions.iter().filter(|c| c.row == at).collect();
            assert_eq!(c.len(), 1, "{row:?}");
            (rows[c[0].on], c[0].values.clone())
        };
        let mut s = Settings::default();
        for (row, on) in [
            (Row::CloudDistance, Row::Clouds),
            (Row::WeatherRadius, Row::Weather),
        ] {
            let (waits_for, values) = of(row);
            assert_eq!(waits_for, on);
            // Every value but the first, which is off.
            let steps = match s.spec(on).control {
                ControlSpec::Switch => 2,
                ControlSpec::Choice(l) => l.len(),
                other => panic!("{other:?}"),
            };
            assert_eq!(values, (1..steps).collect::<Vec<_>>());
        }
        s.set(Row::Clouds, 0);
        assert_eq!(s.game.clouds, CloudMode::Off);
        // The weather is drawn unless it is turned off; how far it goes is kept.
        assert!(s.game.weather);
        s.set(Row::WeatherRadius, 2);
        s.set(Row::Weather, 0);
        let kept = Settings::parse(&s.to_toml()).unwrap().game;
        assert!(!kept.weather);
        assert_eq!(kept.weather_radius, 5);
    }

    #[test]
    fn video_quality_settings_have_impact_tooltips() {
        let s = Settings::default();
        let sections = s.sections_named(&GAME, &KeyNaming::PLAIN);
        let video = &sections[0];
        let find = |label: &str| {
            video
                .settings
                .iter()
                .find(|r| r.label == label)
                .and_then(|r| r.tooltip.as_ref())
        };
        assert_eq!(
            find("Render Distance").map(|t| t.impact),
            Some(Impact::High)
        );
        assert_eq!(find("Quality Preset").map(|t| t.impact), Some(Impact::High));
        assert_eq!(
            find("Show Vignette").map(|t| t.impact),
            Some(Impact::Moderate)
        );
        assert_eq!(
            find("Biome Blend").map(|t| t.impact),
            Some(Impact::Moderate)
        );
        assert_eq!(find("Clouds").map(|t| t.impact), Some(Impact::Low));
        assert_eq!(find("Smooth Lighting").map(|t| t.impact), Some(Impact::Low));
    }
}
