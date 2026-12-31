//! The client's main loop: window, GPU, and a paced frame loop.
//!
//! Each frame does, in this order (research 04 §5.4):
//! 1. **Wait**, the only intentional wait: the frame limiter's deadline (FPS cap), then the
//!    GPU governor, so input is never sampled and then left queued behind the GPU. Without
//!    VSync the governor lets the frame start while the GPU still draws the one before,
//!    just so early that it is ready as the GPU comes free (`FrameLoop::set_overlap`).
//! 2. **Input**: drain SDL's events.
//! 3. **Simulation** (not yet: ticks, packets, camera turn).
//! 4. **Render**: record, acquire the swapchain image late, submit, present.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use ruthenium_audio::SoundSource;
use ruthenium_gpu::{
    ACQUIRE_TIMEOUT, DisplayTiming, GpuOptions, PresentPolicy, Presented, PretendSrgb,
    SwapchainMaintenance, TextureTablePath, Validation,
};
use ruthenium_platform::{DEFAULT_SIZE, Event, Platform, Sleeper, next_deadline};
use ruthenium_render::{
    Background, FrameTimes, OverlayStats, Renderer, Summary, TerrainBands, TerrainDraws,
    TerrainOcclusion, WorldFrame, create_gpu,
};
use ruthenium_ui::modern::Action;
use serde_json::{Value, json};

use crate::menu::Menu;
use crate::route::{Expected, Route, RoutePlayer, Terrain};
use crate::settings::{GameOptions, QualityPreset, QualityTier, Settings, SettingsFile};
use crate::telemetry::{FrameEvents, FrameSample, Marks, RunInfo, Startup, Telemetry};
use ruthenium_sim::keybinds::{Action as Binding, Key};

/// SDL scancode of Escape: it always opens the menu, whatever is bound to it.
const SCANCODE_ESCAPE: u32 = 41;
/// How long a fullscreen request waits for the window manager to confirm it; events
/// meanwhile are the window catching up with earlier requests.
const FULLSCREEN_PENDING: Duration = Duration::from_secs(2);
/// Vanilla throttles a minimised window to 10 FPS (`FramerateLimitTracker.java:30`).
const HIDDEN_FRAME: Duration = Duration::from_millis(100);
/// `--exercise-minimize` minimises the window, and brings it back, this often.
const MINIMIZE_EVERY: Duration = Duration::from_millis(1500);
/// An acquire may block until this many pacing intervals (the longer of the frame limiter's
/// and the display's) after the frame sampled its input, and at least this long. Then the
/// frame goes on without an image, and the loop is back at its events.
const PACE_INTERVALS: u32 = 2;
const PACE_FLOOR: Duration = Duration::from_millis(8);
/// The display's refresh rate when the window system doesn't say.
const ASSUMED_REFRESH_HZ: f32 = 60.0;
/// Frames before this are start-up noise and left out of the run summary.
const WARMUP: Duration = Duration::from_secs(1);
/// Deep space: near-black blue at the top, a hint of violet at the bottom.
const BACKGROUND: Background = Background {
    top: [0.010, 0.010, 0.030, 1.0],
    bottom: [0.060, 0.030, 0.090, 1.0],
};

/// How long a frame may wait for a swapchain image before it goes on without one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AcquireWait {
    /// This long in the acquire call.
    Fixed(Duration),
    /// Until [`PACE_INTERVALS`] pacing intervals after the frame's input was sampled.
    Pace,
}

/// How VRR auto-capping behaves: automatic (caps just below refresh under VSync when a
/// VRR display is detected), forced on, or forced off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VrrCapMode {
    Auto,
    On,
    Off,
}

/// What `--route-screen` opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteScreen {
    /// The chat, with this typed into it.
    Chat(String),
    Inventory,
}

#[derive(Debug)]
pub struct Options {
    /// VSync on or off for this run, over the saved setting.
    pub vsync: Option<bool>,
    /// `--tearing on|off`: the Tearing setting for this run.
    pub tearing: Option<bool>,
    /// `--render-distance <chunks>`: the Render Distance setting for this run.
    pub render_distance: Option<u32>,
    /// VRR auto-cap mode (`--vrr-cap auto|on|off`).
    pub vrr_cap: VrrCapMode,
    /// Enable `VK_EXT_present_timing` when supported (`--present-timing on|off`).
    pub present_timing: bool,
    /// Enable `VK_AMD_anti_lag` when supported (`--anti-lag on|off`).
    pub anti_lag: bool,
    /// Graphics quality preset override for this run (`--quality-tier auto|low|balanced|high`).
    pub quality_tier: Option<QualityPreset>,
    /// Fullscreen on or off for this run, over the saved setting.
    pub fullscreen: Option<bool>,
    /// A frame limiter for this run, over the saved setting (until it changes).
    pub fps_cap: Option<f64>,
    pub gpu: Option<String>,
    pub validation: Validation,
    pub quit_after: Option<Duration>,
    pub stats: bool,
    /// Start with the frame-stats overlay shown, over the saved setting (F3 toggles it).
    pub overlay: bool,
    /// Development: resize the window and toggle VSync every few frames, to exercise
    /// swapchain recreation (run it under validation).
    pub exercise_swapchain: bool,
    /// Keep the pipeline cache on disk (off: every launch compiles from scratch).
    pub pipeline_cache: bool,
    /// Write a JSON summary of the run (after warm-up) here at exit, for `cargo xtask
    /// bench ab`.
    pub bench_out: Option<std::path::PathBuf>,
    /// Upload buffers on the graphics queue even if the GPU has a transfer queue.
    pub no_transfer_queue: bool,
    /// Development: push checked data through the upload ring every frame (run it under
    /// validation); a mismatch fails the run.
    pub exercise_uploads: bool,
    /// Development: stream a texture larger than the upload ring, worker-written blocks
    /// and pooled ranges every frame (run it under validation); a wrong byte or a broken
    /// rule fails the run.
    pub exercise_streaming: bool,
    /// Development: write the window's contents to this PNG once the menus show, then quit.
    pub screenshot: Option<std::path::PathBuf>,
    /// Development: while in a world, write a frame into this folder every so often,
    /// numbered in order.
    pub screenshot_burst: Option<std::path::PathBuf>,
    /// Development: wait this long after the menus show before the screenshot.
    pub screenshot_after: Duration,
    /// Ruthenium's data folder (default: the per-user one): accounts, servers.
    pub data_dir: Option<std::path::PathBuf>,
    /// Where the setup looks for the game files instead of the launchers' usual folders.
    pub game_from: Option<std::path::PathBuf>,
    /// Development: no setup screen, even when the game files aren't prepared.
    pub no_setup: bool,
    /// The server list file (default: `servers.dat` in Ruthenium's data folder).
    pub servers_file: Option<std::path::PathBuf>,
    /// Development: the HUD profile's file, whatever the data folder (pictures of the
    /// HUD's modules run on a profile of their own).
    pub hud_profile: Option<std::path::PathBuf>,
    /// Development: start on this menu screen (`servers`, `add`, `direct`, `delete`,
    /// `accounts`, `sign-in`, `code`, `sign-in-failed`, `sign-out`, `settings`, `language`,
    /// `language-page`; during the first-run setup, its sign-in at `setup-sign-in`,
    /// `setup-code`, `setup-sign-in-failed` or `setup-no-game`; the offer to install at
    /// `install`, `install-outside` (started outside Downloads) or `install-update`,
    /// which install nothing).
    pub screen: Option<String>,
    /// Started with no arguments, as a player starts it: a release build may offer to
    /// install itself ([`crate::install`]). Development: `RUTHENIUM_AS_STARTED=1` counts
    /// any start as one, to check the installer with `--input` and `--screenshot`.
    pub bare: bool,
    /// Development: the game's language for this run (`--language de_de`), as if chosen.
    pub language: Option<String>,
    /// Development: select this server (or account) in the list, or focus this setting.
    pub select: Option<usize>,
    /// Development: with `--screen settings` and `--select`, that key binding's row
    /// awaits a key.
    pub capture: bool,
    /// Development: keys and buttons pressed once in the world (`crate::input_script`).
    pub input: Option<crate::input_script::InputScript>,
    /// The window's starting size in points.
    pub window_size: (u32, u32),
    /// Development: join this server (an address as typed) from the server list at once.
    pub join: Option<String>,
    /// With `join`: the server's Server Resource Packs setting, in place of its server
    /// list entry's (development).
    pub server_packs: Option<ruthenium_net::server_list::PackStatus>,
    /// With `rejoin_after`: join this server instead of the first (development).
    pub rejoin_address: Option<String>,
    /// Benchmarks: how many frames the GPU may still be working on when the next one
    /// samples input (0 or 1), over what the present policy would choose.
    pub frames_ahead: Option<u64>,
    /// `--overlap on|off`: whether, without VSync, a frame is recorded while the GPU draws
    /// the one before (`FrameLoop::set_overlap`; on unless said).
    pub overlap: Option<bool>,
    /// `--handover after|<µs>`: how an overlapping frame is handed to the GPU, instead of
    /// what suits the driver (`ruthenium_gpu::Handover`; development).
    pub handover: Option<ruthenium_gpu::Handover>,
    /// `--pacing on|off`: whether frames start further apart where the display path takes
    /// fewer than the GPU draws (`FrameLoop::set_pacing`; on unless said).
    pub pacing: bool,
    /// Benchmarks: draw only the background, no menus (an empty window's cost).
    pub empty_window: bool,
    /// Benchmarks: write a CSV line per frame here at exit.
    pub frame_log: Option<std::path::PathBuf>,
    /// Benchmarks: optional slow-frame threshold in milliseconds (`None`: automatic top-K
    /// slowest measured frames).
    pub slow_frame_ms: Option<Duration>,
    /// Benchmarks: write captured slow frames as JSON here at exit.
    pub slow_frames: Option<std::path::PathBuf>,
    /// Development: minimise the window and bring it back every 1.5 s.
    pub exercise_minimize: bool,
    /// Use only this swapchain maintenance extension, or none (default: the best the GPU
    /// has), to test each way of retiring swapchains.
    pub swapchain_maintenance: Option<SwapchainMaintenance>,
    /// How long a frame waits for a swapchain image.
    pub acquire_wait: AcquireWait,
    /// How long before the GPU is expected to be done the wait for it polls instead of
    /// sleeping (zero: it sleeps).
    pub gpu_spin: Option<Duration>,
    /// Minimum swapchain images to request (clamped to surface caps).
    pub swapchain_images: Option<u32>,
    /// Override Vulkan present mode when supported (`immediate`, `mailbox`, `fifo`).
    pub present_mode: Option<ruthenium_gpu::vk::PresentModeKHR>,
    /// Presentation backend (`auto`, `comp`, `dxgi`, `vulkan`; Windows flip-model interop
    /// vs standard Vulkan WSI).
    pub present_backend: ruthenium_gpu::PresentBackendChoice,
    /// Development: pretend the window's surface offers only sRGB formats.
    pub pretend_srgb: PretendSrgb,
    /// Development: with `--screenshot`, resize the window to this size in points once
    /// the menus show, and take the screenshot of the first frame at the new size.
    pub screenshot_resize: Option<(u32, u32)>,
    /// Texture-table slots to ask the GPU for (default: the GPU crate's).
    pub texture_slots: Option<u32>,
    /// Development: the cells of a page of skins and capes that are used (default all
    /// 64), so that a few skins take several pages.
    pub skin_page_cells: Option<u32>,
    /// Make the texture table of this kind of descriptor set only (default: ordinary
    /// sets, update-after-bind when that gives a larger table).
    pub texture_table: Option<TextureTablePath>,
    /// Record every image upload as copies no driver widens, or as it is (default: by
    /// the driver).
    pub split_image_copies: Option<bool>,
    /// Whether the hotbar's unchanging items are shown from a picture of them (`None`:
    /// by the driver).
    pub hotbar_picture: Option<bool>,
    /// Development: fill, reload and read back the texture table every frame (run it
    /// under validation); a wrong slot fails the run.
    pub exercise_textures: bool,
    /// Development: draw a known grey and a translucent swatch over it every frame, off
    /// screen and into the window, and read the bytes back; a wrong byte fails the run.
    pub exercise_colour: bool,
    /// Development: draw a made-up scene with the terrain pipelines every frame, off
    /// screen, and read it back; a wrong pixel fails the run.
    pub exercise_terrain: bool,
    /// Development: draw pieces of fogged sky and cloud faces every frame, off screen,
    /// and read them back; a wrong pixel fails the run.
    pub exercise_sky: bool,
    /// Development: draw each pass of the post effects' chains over a made-up picture
    /// every frame, off screen, and read it back; a wrong pixel fails the run.
    pub exercise_post_effects: bool,
    /// Development: load a world and reload it with vanilla's assets, some spoiled so
    /// that the load fails; a texture or vertex range left behind fails the run.
    pub exercise_reloads: bool,
    /// Write what the GPU reported and what was chosen from it to this JSON file, once the
    /// renderer exists.
    pub adapter_report: Option<std::path::PathBuf>,
    /// Threads that mesh the world's sections (default: by the machine's size).
    pub mesh_workers: Option<usize>,
    /// Development: with `--join`, leave the server this long after the start and join
    /// it again at once, in the same run.
    pub rejoin_after: Option<Duration>,
    /// Development: with `rejoin_after`, leave and join again this many times, that
    /// long apart (default 1), logging the resident memory each time.
    pub rejoins: u32,
    /// Benchmarks: with `--join`, play this route file once in the world
    /// ([`crate::route`]), measure the frames of its capture and quit when it ends.
    pub route: Option<std::path::PathBuf>,
    /// Write the route's record here.
    pub route_out: Option<std::path::PathBuf>,
    /// The checksums the route's record must end with.
    pub expected: Expected,
    /// How the terrain's sections are drawn (default: one direct draw each, nearest
    /// first).
    pub terrain_draws: Option<TerrainDraws>,
    pub terrain_bands: Option<TerrainBands>,
    /// Whether sections hidden behind others are left out (default: while that hides
    /// enough).
    pub terrain_occlusion: Option<TerrainOcclusion>,
    /// Whether only what can be seen from the camera is meshed and drawn (cave
    /// culling: the default) or everything loaded inside the view.
    pub terrain_culling: Option<bool>,
    /// Smooth Lighting: corners lit by the blocks around them (the default), or off.
    pub smooth_lighting: Option<bool>,
    /// Biome Blend: over how many columns each way biome colours are the mean (0 to 7;
    /// default 2).
    pub biome_blend: Option<u8>,
    /// How the terrain's texels are filtered (default: as vanilla's RGSS).
    pub terrain_shader: Option<ruthenium_render::TerrainShader>,
    /// Whether the terrain is fogged (the default) or not.
    pub fog: Option<bool>,
    /// Chunk Fade: how long a section takes to fade in, in milliseconds (default 750).
    pub chunk_fade_ms: Option<u32>,
    /// When the sky is drawn (default: after the world's opaque layers).
    pub sky: Option<ruthenium_render::SkyOrder>,
    /// Whether block light flickers (the default) or holds still.
    pub light_flicker: Option<bool>,
    /// Whether the terrain's translucent layer is drawn (the default) or left out.
    pub translucent: Option<bool>,
    /// Whether the terrain's groups of quads facing away from the camera are left out
    /// (the default) or drawn for the GPU to cull.
    pub face_culling: Option<bool>,
    /// Whether block entities (chests, skulls, banners, the text of signs) are drawn (the default).
    pub block_entities: Option<bool>,
    /// Whether the world's time is kept by its parts, on the render thread and on the GPU.
    pub frame_parts: bool,
    /// Development: every so often a frame draws the terrain alone, and what its depths
    /// hide of the sections drawn is printed.
    pub occlusion_probe: Option<Duration>,
    /// Whether the maps a GUI shows are drawn (the default).
    pub map_pictures: Option<bool>,
    /// The Block Overlay's fill tints each box of a shape alone (development).
    pub overlay_fill_each_box: bool,
    pub players: Option<bool>,
    /// Whether dropped and thrown items, arrows, orbs and the like are drawn (the
    /// default).
    pub entities: Option<bool>,
    /// Whether container screens draw the mount and the smithing table's armour stand
    /// beside their slots (the default).
    pub gui_entities: Option<bool>,
    /// Whether entities cast shadows (the default).
    pub entity_shadows: Option<bool>,
    /// Whether the player's own hands are drawn, the block the crosshair is on is
    /// outlined, and the view bobs with the player's steps (the defaults).
    pub hand: Option<bool>,
    pub block_outline: Option<bool>,
    pub view_bobbing: Option<bool>,
    /// Whether the crosshair is drawn (the default), and the HUD at all (the default).
    pub crosshair: Option<bool>,
    pub hud: Option<bool>,
    /// `--gui-glint`: whether the items a GUI shows glint.
    pub gui_glint: Option<bool>,
    /// `--gui-book`: whether the enchanting table screen's book is drawn.
    pub gui_book: Option<bool>,
    /// `--table-book`: whether enchanting tables' books are drawn in the world.
    pub table_book: Option<bool>,
    /// `--advancements`: whether the advancements screen opens and toasts show.
    pub advancements: Option<bool>,
    /// `--camera-overlays`: whether vanilla's camera overlays are drawn (the spyglass's
    /// scope, a carved pumpkin's blur, frost, a portal's swirl, Nausea's glow).
    pub camera_overlays: Option<bool>,
    /// `--tooltip-details`: whether an item's tooltip says more than its name.
    pub tooltip_details: Option<bool>,
    /// `--glint-speed`: the Glint Speed option, in percent.
    pub gui_glint_speed: Option<u32>,
    /// `--text-background`: Text Background Opacity, in percent, for everything (Text
    /// Background: Everywhere) for this run.
    pub text_background: Option<u32>,
    /// `--debug-screen`: the debug screen up, with these entries (as the settings keep
    /// them: a profile's name, or `fps=alwaysOn,...`).
    pub debug_screen: Option<String>,
    /// Whether the frame's corners darken in the dark (the default).
    pub vignette: Option<bool>,
    /// Where sound goes: the device (the default), nowhere, or a WAV file.
    pub sound: crate::sound::SoundMode,
    /// Development: show the Game Menu as soon as the world is there.
    pub game_menu: Option<crate::menu::ShownMenu>,
    /// Show the player list without its key (default: no).
    pub player_list: Option<bool>,
    /// Development: with `--route` and `--screenshot`, type this into the chat as the
    /// route ends, and take the picture a few frames later (its suggestions showing).
    pub chat: Option<String>,
    /// Development: with `--route`, the screen that is open while it is measured.
    pub route_screen: Option<RouteScreen>,
    /// Whether animated textures play (the default) or hold still.
    pub animations: Option<bool>,
    /// Whether the field of view narrows in water and lava (the default).
    pub fov_effects: Option<bool>,
    /// Whether the chat screen looks through its text for the pointer (the default).
    pub chat_hover: Option<bool>,
    /// Whether the world is blurred under a dialog's screens (the default, by Menu
    /// Background Blur).
    pub dialog_blur: Option<bool>,
    /// Whether a hover event's or a dialog's item reads its components (the default).
    pub item_components: Option<bool>,
    /// The Clouds option for the run, and a game time to draw the clouds at.
    pub clouds: Option<ruthenium_render::clouds::CloudMode>,
    pub cloud_time: Option<i64>,
    /// The Cloud Distance option for the run, in chunks.
    pub cloud_distance: Option<u32>,
    /// Whether rain and snow are drawn (the default), and a game time to scroll them to.
    pub weather: Option<bool>,
    pub weather_time: Option<i64>,
    /// Whether particles are made and drawn (the default) or left out.
    pub particles: Option<bool>,
    /// --local-packs: whether the player's packs folder is read (on, the default).
    pub local_packs: Option<bool>,
    /// --packs-screen: the Resource Packs screen opens at start-up.
    pub packs_screen: bool,
    /// Whether post effects and Glowing outlines are drawn (the default) or left out.
    pub post_effects: Option<bool>,
    /// Whether the Glowing outline's passes are kept to the tiles of the screen its
    /// shapes reach (the default) or take the whole screen: the same picture.
    pub outline_regions: Option<bool>,
}

impl Options {
    pub fn parse(args: &[String]) -> Result<Options, String> {
        let mut o = Options {
            vsync: None,
            tearing: None,
            render_distance: None,
            vrr_cap: VrrCapMode::Auto,
            present_timing: true,
            anti_lag: true,
            quality_tier: None,
            fullscreen: None,
            fps_cap: None,
            gpu: std::env::var("RUTHENIUM_GPU").ok(),
            validation: match std::env::var("RUTHENIUM_VALIDATION").as_deref() {
                Ok("1") => Validation::Required,
                Ok("0") => Validation::Off,
                _ if cfg!(debug_assertions) => Validation::IfAvailable,
                _ => Validation::Off,
            },
            quit_after: None,
            stats: false,
            overlay: false,
            exercise_swapchain: false,
            pipeline_cache: true,
            no_transfer_queue: false,
            exercise_uploads: false,
            exercise_streaming: false,
            bench_out: None,
            screenshot: None,
            screenshot_burst: None,
            screenshot_after: Duration::ZERO,
            data_dir: None,
            game_from: None,
            no_setup: false,
            bare: args.is_empty() || std::env::var_os("RUTHENIUM_AS_STARTED").is_some(),
            servers_file: None,
            hud_profile: None,
            screen: None,
            language: None,
            select: None,
            capture: false,
            input: None,
            window_size: DEFAULT_SIZE,
            join: None,
            server_packs: None,
            rejoin_address: None,
            frames_ahead: None,
            overlap: None,
            handover: None,
            pacing: true,
            empty_window: false,
            frame_log: None,
            slow_frame_ms: None,
            slow_frames: None,
            exercise_minimize: false,
            swapchain_maintenance: None,
            acquire_wait: AcquireWait::Pace,
            gpu_spin: None,
            swapchain_images: None,
            present_mode: None,
            present_backend: ruthenium_gpu::PresentBackendChoice::Auto,
            pretend_srgb: PretendSrgb::Never,
            screenshot_resize: None,
            texture_slots: None,
            skin_page_cells: None,
            texture_table: None,
            split_image_copies: None,
            hotbar_picture: None,
            exercise_textures: false,
            exercise_colour: false,
            exercise_terrain: false,
            exercise_sky: false,
            exercise_post_effects: false,
            exercise_reloads: false,
            adapter_report: None,
            mesh_workers: None,
            rejoin_after: None,
            rejoins: 1,
            route: None,
            route_out: None,
            expected: Expected::default(),
            terrain_draws: None,
            terrain_bands: None,
            terrain_occlusion: None,
            terrain_culling: None,
            smooth_lighting: None,
            biome_blend: None,
            terrain_shader: None,
            fog: None,
            chunk_fade_ms: None,
            sky: None,
            light_flicker: None,
            translucent: None,
            face_culling: None,
            block_entities: None,
            frame_parts: false,
            occlusion_probe: None,
            map_pictures: None,
            overlay_fill_each_box: false,
            players: None,
            entities: None,
            gui_entities: None,
            entity_shadows: None,
            hand: None,
            block_outline: None,
            view_bobbing: None,
            crosshair: None,
            hud: None,
            gui_glint: None,
            gui_book: None,
            table_book: None,
            advancements: None,
            camera_overlays: None,
            tooltip_details: None,
            gui_glint_speed: None,
            text_background: None,
            debug_screen: None,
            vignette: None,
            sound: crate::sound::SoundMode::Device,
            game_menu: None,
            player_list: None,
            chat: None,
            route_screen: None,
            animations: None,
            fov_effects: None,
            chat_hover: None,
            dialog_blur: None,
            item_components: None,
            clouds: None,
            cloud_time: None,
            cloud_distance: None,
            weather: None,
            weather_time: None,
            particles: None,
            local_packs: None,
            packs_screen: false,
            post_effects: None,
            outline_regions: None,
        };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let mut value = |what: &str| it.next().cloned().ok_or(format!("{a} needs {what}"));
            match a.as_str() {
                "--vsync" => o.vsync = Some(true),
                "--no-vsync" => o.vsync = Some(false),
                "--tearing" => match value("on or off")?.as_str() {
                    "on" => o.tearing = Some(true),
                    "off" => o.tearing = Some(false),
                    v => return Err(format!("--tearing takes on or off, not {v:?}")),
                },
                "--render-distance" => {
                    let v = value("a number of chunks, 2 to 32")?;
                    let chunks = v
                        .parse::<u32>()
                        .ok()
                        .filter(|n| (2..=32).contains(n))
                        .ok_or_else(|| format!("--render-distance: not 2 to 32: {v}"))?;
                    o.render_distance = Some(chunks);
                }
                "--fullscreen" => match value("on or off")?.as_str() {
                    "on" => o.fullscreen = Some(true),
                    "off" => o.fullscreen = Some(false),
                    v => return Err(format!("--fullscreen takes on or off, not {v:?}")),
                },
                "--fps-cap" => {
                    let v = value("a frame rate")?;
                    let fps: f64 = v
                        .parse()
                        .map_err(|_| format!("--fps-cap: not a number: {v}"))?;
                    if !(1.0..=10_000.0).contains(&fps) {
                        return Err("--fps-cap must be between 1 and 10000".into());
                    }
                    o.fps_cap = Some(fps);
                }
                "--gpu" => o.gpu = Some(value("a GPU name")?),
                "--validation" => o.validation = Validation::Required,
                "--no-validation" => o.validation = Validation::Off,
                "--quit-after" => {
                    let v = value("a number of seconds")?;
                    let s: f64 = v
                        .parse()
                        .map_err(|_| format!("--quit-after: not a number: {v}"))?;
                    o.quit_after = Some(Duration::from_secs_f64(s.max(0.0)));
                }
                "--sound" => {
                    o.sound = match value("on or off")?.as_str() {
                        "on" => crate::sound::SoundMode::Device,
                        "off" => crate::sound::SoundMode::Off,
                        v => return Err(format!("--sound: not on or off: {v}")),
                    }
                }
                "--sound-wav" => {
                    o.sound =
                        crate::sound::SoundMode::Wav(std::path::PathBuf::from(value("a file")?));
                }
                "--stats" => o.stats = true,
                "--overlay" => o.overlay = true,
                "--exercise-swapchain" => o.exercise_swapchain = true,
                "--exercise-minimize" => o.exercise_minimize = true,
                "--frames-ahead" => {
                    let v = value("0 or 1")?;
                    o.frames_ahead = match v.as_str() {
                        "0" => Some(0),
                        "1" => Some(1),
                        _ => return Err(format!("--frames-ahead: not 0 or 1: {v}")),
                    };
                }
                "--overlap" => match value("on or off")?.as_str() {
                    "on" => o.overlap = Some(true),
                    "off" => o.overlap = Some(false),
                    v => return Err(format!("--overlap: not on or off: {v}")),
                },
                "--pacing" => match value("on or off")?.as_str() {
                    "on" => o.pacing = true,
                    "off" => o.pacing = false,
                    v => return Err(format!("--pacing: not on or off: {v}")),
                },
                "--handover" => {
                    let v = value("after, or microseconds before the end")?;
                    o.handover = Some(match v.as_str() {
                        "after" => ruthenium_gpu::Handover::AfterEnd,
                        us => ruthenium_gpu::Handover::BeforeEnd(Duration::from_micros(
                            us.parse().map_err(|_| {
                                format!("--handover: not after or microseconds: {v}")
                            })?,
                        )),
                    });
                }
                "--present-backend" => {
                    let v = value("auto, comp, dxgi or vulkan")?;
                    o.present_backend = match v.as_str() {
                        "auto" => ruthenium_gpu::PresentBackendChoice::Auto,
                        "comp" | "composition" => ruthenium_gpu::PresentBackendChoice::Composition,
                        "dxgi" => ruthenium_gpu::PresentBackendChoice::Dxgi,
                        "vulkan" | "wsi" => ruthenium_gpu::PresentBackendChoice::Vulkan,
                        _ => {
                            return Err(format!(
                                "--present-backend: not auto, comp, dxgi or vulkan: {v}"
                            ));
                        }
                    };
                }
                "--empty-window" => o.empty_window = true,
                "--frame-log" => o.frame_log = Some(value("a file")?.into()),
                "--slow-frame-ms" => {
                    let v = value("milliseconds")?;
                    let ms: f64 = v
                        .parse()
                        .map_err(|_| format!("--slow-frame-ms: {v:?} is not a number"))?;
                    if !ms.is_finite() || ms < 0.0 {
                        return Err(format!("--slow-frame-ms: must be non-negative: {v}"));
                    }
                    o.slow_frame_ms = (ms > 0.0).then(|| Duration::from_secs_f64(ms / 1e3));
                }
                "--slow-frames" => o.slow_frames = Some(value("a file")?.into()),
                "--frame-parts" => match value("on or off")?.as_str() {
                    "on" => o.frame_parts = true,
                    "off" => o.frame_parts = false,
                    v => return Err(format!("--frame-parts takes on or off, not {v:?}")),
                },
                "--occlusion-probe" => {
                    let v = value("seconds between probes")?;
                    let s: f64 = v
                        .parse()
                        .map_err(|_| format!("--occlusion-probe: {v:?} is not a number"))?;
                    o.occlusion_probe = Some(Duration::from_secs_f64(s.clamp(0.1, 600.0)));
                }
                "--no-pipeline-cache" => o.pipeline_cache = false,
                "--no-transfer-queue" => o.no_transfer_queue = true,
                "--overlay-fill-each-box" => o.overlay_fill_each_box = true,
                "--exercise-uploads" => o.exercise_uploads = true,
                "--exercise-streaming" => o.exercise_streaming = true,
                "--bench-out" => o.bench_out = Some(value("a file")?.into()),
                "--screenshot" => o.screenshot = Some(value("a file")?.into()),
                "--screenshot-burst" => o.screenshot_burst = Some(value("a folder")?.into()),
                "--chat" => o.chat = Some(value("the text")?),
                "--route-screen" => {
                    let v = value("inventory or chat:<text>")?;
                    o.route_screen = Some(match v.split_once(':') {
                        Some(("chat", text)) => RouteScreen::Chat(text.into()),
                        None if v == "inventory" => RouteScreen::Inventory,
                        _ => {
                            return Err(format!(
                                "--route-screen takes inventory or chat:<text>, not {v:?}"
                            ));
                        }
                    });
                }
                "--screenshot-after" => {
                    let v = value("a number of seconds")?;
                    let s: f64 = v
                        .parse()
                        .map_err(|_| format!("--screenshot-after: not a number: {v}"))?;
                    o.screenshot_after = Duration::from_secs_f64(s.clamp(0.0, 600.0));
                }
                "--window-size" => {
                    let v = value("a size like 1280x720")?;
                    o.window_size =
                        parse_size(&v).ok_or(format!("--window-size: not a size: {v}"))?;
                }
                "--screenshot-resize" => {
                    let v = value("a size like 1280x720")?;
                    o.screenshot_resize = Some(
                        parse_size(&v).ok_or(format!("--screenshot-resize: not a size: {v}"))?,
                    );
                }
                "--swapchain-maintenance" => {
                    let v = value("auto, khr, ext or none")?;
                    o.swapchain_maintenance = match v.as_str() {
                        "auto" => None,
                        "khr" => Some(SwapchainMaintenance::Khr),
                        "ext" => Some(SwapchainMaintenance::Ext),
                        "none" => Some(SwapchainMaintenance::None),
                        _ => {
                            return Err(format!(
                                "--swapchain-maintenance: not auto, khr, ext or none: {v}"
                            ));
                        }
                    };
                }
                // A process-wide switch, set as soon as it is read.
                "--font-fallback" => {
                    use ruthenium_ui::text::fallback::{Mode, set_mode};
                    match value("on, unifont or off")?.as_str() {
                        "on" => set_mode(Mode::On),
                        "unifont" => set_mode(Mode::Unifont),
                        "off" => set_mode(Mode::Off),
                        v => return Err(format!("--font-fallback: not on, unifont or off: {v}")),
                    }
                }
                "--glyph-overlaps" => match value("on or off")?.as_str() {
                    "on" => ruthenium_ui::text::overlap::set_enabled(true),
                    "off" => ruthenium_ui::text::overlap::set_enabled(false),
                    v => return Err(format!("--glyph-overlaps: not on or off: {v}")),
                },
                "--obfuscated" => {
                    use ruthenium_ui::text::{ObfMode, obf_set_mode};
                    match value("on, still or off")?.as_str() {
                        "on" => obf_set_mode(ObfMode::Animated),
                        "still" => obf_set_mode(ObfMode::Still),
                        "off" => obf_set_mode(ObfMode::Off),
                        v => return Err(format!("--obfuscated: not on, still or off: {v}")),
                    }
                }
                // A process-wide switch (`ruthenium_sim::packet_check`), set as it is read.
                "--check-packets" => match value("on or off")?.as_str() {
                    "on" => ruthenium_sim::packet_check::set_enabled(true),
                    "off" => ruthenium_sim::packet_check::set_enabled(false),
                    v => return Err(format!("--check-packets: not on or off: {v}")),
                },
                "--gpu-spin" => {
                    let v = value("microseconds")?;
                    let us: u64 = v
                        .parse()
                        .map_err(|_| format!("--gpu-spin: not microseconds: {v}"))?;
                    o.gpu_spin = Some(Duration::from_micros(us));
                }
                "--swapchain-images" => {
                    let v = value("image count (2..=8)")?;
                    let n: u32 = v
                        .parse()
                        .ok()
                        .filter(|n| (2..=8).contains(n))
                        .ok_or_else(|| format!("--swapchain-images: not 2 to 8: {v}"))?;
                    o.swapchain_images = Some(n);
                }
                "--present-mode" => {
                    let v = value("auto, immediate, mailbox or fifo")?;
                    o.present_mode = match v.as_str() {
                        "auto" => None,
                        "immediate" => Some(ruthenium_gpu::vk::PresentModeKHR::IMMEDIATE),
                        "mailbox" => Some(ruthenium_gpu::vk::PresentModeKHR::MAILBOX),
                        "fifo" => Some(ruthenium_gpu::vk::PresentModeKHR::FIFO),
                        _ => {
                            return Err(format!(
                                "--present-mode: not auto, immediate, mailbox or fifo: {v}"
                            ));
                        }
                    };
                }
                "--vrr-cap" => {
                    let v = value("auto, on or off")?;
                    o.vrr_cap = match v.as_str() {
                        "auto" => VrrCapMode::Auto,
                        "on" => VrrCapMode::On,
                        "off" => VrrCapMode::Off,
                        _ => return Err(format!("--vrr-cap: not auto, on or off: {v}")),
                    };
                }
                "--present-timing" => match value("on or off")?.as_str() {
                    "on" => o.present_timing = true,
                    "off" => o.present_timing = false,
                    v => return Err(format!("--present-timing: not on or off: {v}")),
                },
                "--anti-lag" => match value("on or off")?.as_str() {
                    "on" => o.anti_lag = true,
                    "off" => o.anti_lag = false,
                    v => return Err(format!("--anti-lag: not on or off: {v}")),
                },
                "--quality-tier" => {
                    let v = value("auto, low, balanced or high")?;
                    o.quality_tier = Some(QualityPreset::parse_key(&v).ok_or_else(|| {
                        format!("--quality-tier: not auto, low, balanced or high: {v}")
                    })?);
                }
                "--acquire-wait" => {
                    let v = value("milliseconds, or pace")?;
                    o.acquire_wait = if v == "pace" {
                        AcquireWait::Pace
                    } else {
                        let ms: f64 = v
                            .parse()
                            .ok()
                            .filter(|ms| (0.0..=100.0).contains(ms))
                            .ok_or(format!("--acquire-wait: not pace or 0 to 100 ms: {v}"))?;
                        AcquireWait::Fixed(Duration::from_secs_f64(ms / 1e3))
                    };
                }
                "--pretend-srgb-surface" => {
                    let v = value("start or recreate")?;
                    o.pretend_srgb = match v.as_str() {
                        "start" => PretendSrgb::Always,
                        "recreate" => PretendSrgb::OnRecreation,
                        _ => {
                            return Err(format!(
                                "--pretend-srgb-surface: not start or recreate: {v}"
                            ));
                        }
                    };
                }
                "--texture-slots" => {
                    let v = value("a number of slots")?;
                    let range =
                        ruthenium_gpu::MIN_FIXED_TEXTURE_SLOTS..=ruthenium_gpu::MAX_TEXTURE_SLOTS;
                    o.texture_slots =
                        Some(v.parse().ok().filter(|n| range.contains(n)).ok_or(format!(
                            "--texture-slots: not {} to {}: {v}",
                            range.start(),
                            range.end()
                        ))?);
                }
                "--skin-page-cells" => {
                    let v = value("a number of cells")?;
                    o.skin_page_cells = Some(
                        v.parse()
                            .ok()
                            .filter(|n| (1..=64).contains(n))
                            .ok_or(format!("--skin-page-cells: not 1 to 64: {v}"))?,
                    );
                }
                "--texture-table" => {
                    let v = value("auto, ordinary, update-after-bind or fixed")?;
                    o.texture_table = match v.as_str() {
                        "auto" => None,
                        "ordinary" => Some(TextureTablePath::Ordinary),
                        "update-after-bind" => Some(TextureTablePath::UpdateAfterBind),
                        "fixed" => Some(TextureTablePath::Fixed),
                        _ => {
                            return Err(format!(
                                "--texture-table: not auto, ordinary, update-after-bind or fixed: {v}"
                            ));
                        }
                    };
                }
                "--image-copies" => {
                    let v = value("auto, split or whole")?;
                    o.split_image_copies = match v.as_str() {
                        "auto" => None,
                        "split" => Some(true),
                        "whole" => Some(false),
                        _ => return Err(format!("--image-copies: not auto, split or whole: {v}")),
                    };
                }
                "--hotbar-picture" => {
                    let v = value("auto, on or off")?;
                    o.hotbar_picture = match v.as_str() {
                        "auto" => None,
                        "on" => Some(true),
                        "off" => Some(false),
                        _ => return Err(format!("--hotbar-picture: not auto, on or off: {v}")),
                    };
                }
                "--exercise-textures" => o.exercise_textures = true,
                "--exercise-colour" => o.exercise_colour = true,
                "--exercise-terrain" => o.exercise_terrain = true,
                "--exercise-sky" => o.exercise_sky = true,
                "--exercise-post-effects" => o.exercise_post_effects = true,
                "--exercise-reloads" => o.exercise_reloads = true,
                "--adapter-report" => o.adapter_report = Some(value("a file")?.into()),
                "--data-dir" => o.data_dir = Some(value("a folder")?.into()),
                "--game-from" => o.game_from = Some(value("a folder")?.into()),
                "--no-setup" => o.no_setup = true,
                "--join" => o.join = Some(value("a server address")?),
                "--rejoin-address" => o.rejoin_address = Some(value("a server address")?),
                "--server-packs" => {
                    use ruthenium_net::server_list::PackStatus;
                    o.server_packs = Some(match value("prompt, enabled or disabled")?.as_str() {
                        "prompt" => PackStatus::Prompt,
                        "enabled" => PackStatus::Enabled,
                        "disabled" => PackStatus::Disabled,
                        v => {
                            return Err(format!(
                                "--server-packs: not prompt, enabled or disabled: {v}"
                            ));
                        }
                    });
                }
                "--rejoin-after" => {
                    let v = value("a number of seconds")?;
                    let s: f64 = v
                        .parse()
                        .map_err(|_| format!("--rejoin-after: not a number: {v}"))?;
                    o.rejoin_after = Some(Duration::from_secs_f64(s.max(0.0)));
                }
                // Read in `main`, before the options: glibc's allocator left untuned.
                "--malloc-defaults" => {}
                "--rejoins" => {
                    let v = value("a number of rejoins")?;
                    o.rejoins = v
                        .parse()
                        .ok()
                        .filter(|n| *n >= 1)
                        .ok_or(format!("--rejoins: not a whole number from 1: {v}"))?;
                }
                "--mesh-workers" => {
                    let v = value("a number of threads")?;
                    o.mesh_workers = Some(
                        v.parse()
                            .ok()
                            .filter(|n| (1..=64).contains(n))
                            .ok_or(format!("--mesh-workers: not 1 to 64: {v}"))?,
                    );
                }
                "--route" => o.route = Some(value("a route file")?.into()),
                "--route-out" => o.route_out = Some(value("a file")?.into()),
                "--expect-positions" => o.expected.positions = Some(value("a checksum")?),
                "--expect-footprint" => o.expected.footprint = Some(value("a checksum")?),
                "--terrain-draws" => {
                    let v = value("direct, paged or mdi")?;
                    o.terrain_draws = Some(
                        TerrainDraws::parse(&v)
                            .ok_or(format!("--terrain-draws: not direct, paged or mdi: {v}"))?,
                    );
                }
                "--terrain-bands" => {
                    let v = value("2, 3, 3n, 4, 6 or 8")?;
                    o.terrain_bands = Some(
                        TerrainBands::parse(&v)
                            .ok_or(format!("--terrain-bands: not 2, 3, 3n, 4, 6 or 8: {v}"))?,
                    );
                }
                "--terrain-occlusion" => {
                    let v = value("off, on or auto")?;
                    o.terrain_occlusion = Some(
                        TerrainOcclusion::parse(&v)
                            .ok_or(format!("--terrain-occlusion: not off, on or auto: {v}"))?,
                    );
                }
                "--terrain-culling" => {
                    o.terrain_culling = Some(match value("graph or frustum")?.as_str() {
                        "graph" => true,
                        "frustum" => false,
                        v => return Err(format!("--terrain-culling: not graph or frustum: {v}")),
                    });
                }
                "--smooth-lighting" => {
                    o.smooth_lighting = Some(match value("on or off")?.as_str() {
                        "on" => true,
                        "off" => false,
                        v => return Err(format!("--smooth-lighting: not on or off: {v}")),
                    });
                }
                "--biome-blend" => {
                    let v = value("a radius from 0 to 7")?;
                    o.biome_blend = Some(
                        v.parse()
                            .ok()
                            .filter(|r| *r <= ruthenium_render::terrain::MAX_BLEND_RADIUS)
                            .ok_or(format!("--biome-blend: not a radius from 0 to 7: {v}"))?,
                    );
                }
                "--terrain-shader" => {
                    let v = value("rgss, rgss-reference, nearest or plain")?;
                    o.terrain_shader =
                        Some(ruthenium_render::TerrainShader::parse(&v).ok_or(format!(
                            "--terrain-shader: not rgss, rgss-reference, nearest or plain: {v}"
                        ))?);
                }
                "--fog" | "--light-flicker" | "--translucent" | "--animations"
                | "--fov-effects" | "--block-entities" | "--players" | "--entities"
                | "--entity-shadows" | "--hand" | "--block-outline" | "--view-bobbing"
                | "--crosshair" | "--hud" | "--vignette" | "--player-list" | "--weather"
                | "--face-culling" | "--gui-glint" | "--tooltip-details" | "--particles"
                | "--local-packs" | "--post-effects" | "--outline-regions" | "--chat-hover"
                | "--gui-book" | "--advancements" | "--camera-overlays" | "--dialog-blur"
                | "--gui-entities" | "--map-pictures" | "--item-components" | "--table-book" => {
                    let on = match value("on or off")?.as_str() {
                        "on" => true,
                        "off" => false,
                        v => return Err(format!("{a}: not on or off: {v}")),
                    };
                    match a.as_str() {
                        "--fog" => o.fog = Some(on),
                        "--light-flicker" => o.light_flicker = Some(on),
                        "--animations" => o.animations = Some(on),
                        "--fov-effects" => o.fov_effects = Some(on),
                        "--block-entities" => o.block_entities = Some(on),
                        "--map-pictures" => o.map_pictures = Some(on),
                        "--players" => o.players = Some(on),
                        "--entities" => o.entities = Some(on),
                        "--gui-entities" => o.gui_entities = Some(on),
                        "--entity-shadows" => o.entity_shadows = Some(on),
                        "--hand" => o.hand = Some(on),
                        "--block-outline" => o.block_outline = Some(on),
                        "--view-bobbing" => o.view_bobbing = Some(on),
                        "--crosshair" => o.crosshair = Some(on),
                        "--hud" => o.hud = Some(on),
                        "--gui-glint" => o.gui_glint = Some(on),
                        "--gui-book" => o.gui_book = Some(on),
                        "--table-book" => o.table_book = Some(on),
                        "--advancements" => o.advancements = Some(on),
                        "--camera-overlays" => o.camera_overlays = Some(on),
                        "--tooltip-details" => o.tooltip_details = Some(on),
                        "--vignette" => o.vignette = Some(on),
                        "--player-list" => o.player_list = Some(on),
                        "--weather" => o.weather = Some(on),
                        "--particles" => o.particles = Some(on),
                        "--local-packs" => o.local_packs = Some(on),
                        "--post-effects" => o.post_effects = Some(on),
                        "--outline-regions" => o.outline_regions = Some(on),
                        "--chat-hover" => o.chat_hover = Some(on),
                        "--dialog-blur" => o.dialog_blur = Some(on),
                        "--item-components" => o.item_components = Some(on),
                        "--face-culling" => o.face_culling = Some(on),
                        _ => o.translucent = Some(on),
                    }
                }
                "--glint-speed" => {
                    let v = value("percent from 0 to 100")?;
                    let percent = v.parse::<u32>().ok().filter(|p| *p <= 100);
                    o.gui_glint_speed =
                        Some(percent.ok_or(format!("--glint-speed: not 0 to 100: {v}"))?);
                }
                "--debug-screen" => {
                    o.debug_screen = Some(value("profile or entries")?);
                }
                "--text-background" => {
                    let v = value("percent from 0 to 100")?;
                    let percent = v.parse::<u32>().ok().filter(|p| *p <= 100);
                    o.text_background =
                        Some(percent.ok_or(format!("--text-background: not 0 to 100: {v}"))?);
                }
                "--chunk-fade" => {
                    let v = value("seconds from 0 to 1.5")?;
                    let seconds: f64 = v
                        .parse()
                        .ok()
                        .filter(|s| (0.0..=1.5).contains(s))
                        .ok_or(format!("--chunk-fade: not seconds from 0 to 1.5: {v}"))?;
                    // Whole milliseconds, as the game counts the fade.
                    o.chunk_fade_ms = Some((seconds * 1000.0) as u32);
                }
                "--clouds" => {
                    use ruthenium_render::clouds::CloudMode;
                    o.clouds = Some(match value("off, fast or fancy")?.as_str() {
                        "off" => CloudMode::Off,
                        "fast" => CloudMode::Fast,
                        "fancy" => CloudMode::Fancy,
                        v => return Err(format!("--clouds: not off, fast or fancy: {v}")),
                    });
                }
                "--cloud-distance" => {
                    let v = value("chunks from 2 to 128")?;
                    o.cloud_distance = Some(
                        v.parse()
                            .ok()
                            .filter(|c| (2..=128).contains(c))
                            .ok_or(format!("--cloud-distance: not 2 to 128 chunks: {v}"))?,
                    );
                }
                "--weather-time" => {
                    let v = value("game ticks")?;
                    o.weather_time = Some(
                        v.parse()
                            .ok()
                            .filter(|t| *t >= 0)
                            .ok_or(format!("--weather-time: not a game time in ticks: {v}"))?,
                    );
                }
                "--cloud-time" => {
                    let v = value("game ticks")?;
                    o.cloud_time = Some(
                        v.parse()
                            .ok()
                            .filter(|t| *t >= 0)
                            .ok_or(format!("--cloud-time: not a game time in ticks: {v}"))?,
                    );
                }
                "--sky" => {
                    let v = value("late, first or off")?;
                    o.sky = Some(
                        ruthenium_render::SkyOrder::parse(&v)
                            .ok_or(format!("--sky: not late, first or off: {v}"))?,
                    );
                }
                "--servers-file" => o.servers_file = Some(value("a file")?.into()),
                "--hud-profile" => o.hud_profile = Some(value("a file")?.into()),
                "--game-menu" => {
                    let v = value("0 to 1, ruthenium, mc or mc:<page>")?;
                    o.game_menu = Some(crate::menu::ShownMenu::parse(&v).ok_or(format!(
                        "--game-menu: not 0 to 1, ruthenium, ruthenium:<modules|settings|info|crowd|a module's id>, mc or mc:<page>: {v}"
                    ))?);
                }
                "--screen" => o.screen = Some(value("a screen name")?),
                "--language" => o.language = Some(value("a language code")?),
                "--packs-screen" => o.packs_screen = true,
                "--capture" => o.capture = true,
                "--input" => {
                    o.input = Some(crate::input_script::InputScript::parse(&value("steps")?)?)
                }
                "--select" => {
                    let v = value("a server number")?;
                    o.select = Some(
                        v.parse()
                            .map_err(|_| format!("--select: not a number: {v}"))?,
                    );
                }
                other => return Err(format!("unknown option {other}")),
            }
        }
        if o.route.is_some() && (o.join.is_none() || o.rejoin_after.is_some()) {
            return Err("--route plays in the one session --join starts: give --join, and no --rejoin-after".into());
        }
        if o.route.is_none()
            && (o.route_out.is_some()
                || o.expected.positions.is_some()
                || o.expected.footprint.is_some())
        {
            return Err("--route-out and --expect-... are for a --route".into());
        }
        if o.exercise_streaming && (o.exercise_uploads || o.exercise_textures) {
            return Err(
                "--exercise-streaming needs the upload ring to itself: run it without --exercise-uploads and --exercise-textures"
                    .into(),
            );
        }
        Ok(o)
    }
}

/// The binding a key or button presses whatever shows (`handleGlobalKeyPress`):
/// fullscreen; and the debug screen (the frame stats), but not while a key is being bound.
fn global(menu: &Menu, key: Key) -> Option<Binding> {
    let binds = menu.binds();
    if binds.matches(Binding::Fullscreen, key) {
        return Some(Binding::Fullscreen);
    }
    (!menu.capturing() && binds.matches(Binding::DebugOverlay, key))
        .then_some(Binding::DebugOverlay)
}

/// Whether a keyboard key pressed at `now` toggles fullscreen: the fullscreen key, but
/// not within 20 ms of a key bound on the Controls page (`KeyboardHandler.keyPress`),
/// when it goes to the page. `after_bound`: how long after a key press earlier in the
/// same batch of events that a row awaiting a key takes (handed to the menu after them).
fn fullscreen_key(menu: &Menu, scancode: u32, now: Instant, after_bound: Option<Duration>) -> bool {
    global(menu, Key::scancode(scancode)) == Some(Binding::Fullscreen)
        && !after_bound.is_some_and(Menu::within_capture_grace)
        && !menu.key_capture_grace(now)
        && scancode != SCANCODE_ESCAPE
}

fn parse_size(v: &str) -> Option<(u32, u32)> {
    v.split_once('x')
        .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
        .filter(|&(w, h)| (64..=16384).contains(&w) && (64..=16384).contains(&h))
}

/// The latest moment an acquire may still be waiting, for a frame whose input was sampled
/// at `input`. An acquire can take a whole refresh of the display with VSync, and the
/// frame limiter may be slower still, so the longer of the two is the pacing interval.
fn pace_deadline(input: Instant, limiter: Option<Duration>, refresh_hz: Option<f32>) -> Instant {
    let refresh = Duration::from_secs_f32(1.0 / refresh_hz.unwrap_or(ASSUMED_REFRESH_HZ));
    let interval = limiter.map_or(refresh, |p| p.max(refresh));
    input
        + (interval * PACE_INTERVALS)
            .max(PACE_FLOOR)
            .min(ACQUIRE_TIMEOUT)
}

pub fn run(opts: &Options, started: Instant) -> ExitCode {
    let mut update = None;
    // Whether the main loop had begun.
    let mut running = false;
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_inner(opts, started, &mut update, &mut running)
    }));
    let stopped = match ended {
        Ok(Ok(code)) => {
            // Restart to Update: now that the window and the threads are gone.
            if let Some(here) = update
                && let Err(e) = crate::update::on_request(&here)
            {
                eprintln!("[ruthenium] couldn't start again: {e}");
                return ExitCode::FAILURE;
            }
            return code;
        }
        Ok(Err(e)) => {
            eprintln!("ruthenium: {e}");
            // (The window is gone by now: the dialog shows alone.)
            if let Some(c) = e.downcast_ref::<crate::cannot_draw::CannotDraw>() {
                c.tell();
                return ExitCode::FAILURE;
            }
            crate::crash::Stopped::Error(e)
        }
        // (The panic has been printed and written down.)
        Err(_) => crate::crash::Stopped::Broke,
    };
    if !unattended(opts) {
        stopped.tell(running);
    }
    ExitCode::FAILURE
}

/// Whether nobody may be there to close a dialog: a benchmark, a picture or a check.
fn unattended(opts: &Options) -> bool {
    opts.quit_after.is_some()
        || opts.bench_out.is_some()
        || opts.screenshot.is_some()
        || opts.route.is_some()
        || opts.exercise_reloads
}

/// The menu for as long as the main loop runs: however the loop ends (a graphics error, a
/// panic), what the player has set is saved, and before anything of the GPU is taken
/// down.
struct SavedAtExit(Menu);

impl Drop for SavedAtExit {
    fn drop(&mut self) {
        // (A panic in here while another unwinds would end the process.)
        let save = std::panic::AssertUnwindSafe(|| self.0.save_at_exit());
        let _ = std::panic::catch_unwind(save);
    }
}

impl std::ops::Deref for SavedAtExit {
    type Target = Menu;

    fn deref(&self) -> &Menu {
        &self.0
    }
}

impl std::ops::DerefMut for SavedAtExit {
    fn deref_mut(&mut self) -> &mut Menu {
        &mut self.0
    }
}

/// Applies explicit command-line visual overrides on top of `game`.
fn apply_cli_game_overrides(game: &mut GameOptions, opts: &Options) {
    game.render_distance = opts.render_distance.unwrap_or(game.render_distance);
    game.vignette = opts.vignette.unwrap_or(game.vignette);
    game.entity_shadows = opts.entity_shadows.unwrap_or(game.entity_shadows);
    game.view_bobbing = opts.view_bobbing.unwrap_or(game.view_bobbing);
    if let Some(on) = opts.fov_effects {
        game.fov_effects = if on { 100 } else { 0 };
    }
    game.glint_speed = opts.gui_glint_speed.unwrap_or(game.glint_speed);
    game.clouds = opts.clouds.unwrap_or(game.clouds);
    game.biome_blend = opts.biome_blend.map_or(game.biome_blend, u32::from);
    game.smooth_lighting = opts.smooth_lighting.unwrap_or(game.smooth_lighting);
    if let Some(ms) = opts.chunk_fade_ms {
        game.chunk_fade = f64::from(ms) / 1000.0;
    }
    game.cloud_distance = opts.cloud_distance.unwrap_or(game.cloud_distance);
    game.weather = opts.weather.unwrap_or(game.weather);
}

/// Resolves the active graphics quality tier. Benchmarks and screenshots without an
/// explicit `--quality-tier` stay on `Balanced` so matched-Fancy runs are never silently
/// downgraded on weak GPUs.
fn resolve_quality_tier(
    preset: QualityPreset,
    cli: Option<QualityPreset>,
    detected: QualityTier,
    kept: bool,
) -> QualityTier {
    if let Some(p) = cli {
        return p.explicit().unwrap_or(detected);
    }
    if let Some(t) = preset.explicit() {
        return t;
    }
    if kept {
        detected
    } else {
        QualityTier::Balanced
    }
}

/// Applies renderer-level quality-tier knobs (shader filter and worn-armour back culling),
/// respecting an explicit `--terrain-shader` override.
fn apply_quality_tier_renderer(
    renderer: &mut Renderer,
    tier: QualityTier,
    terrain_shader_override: Option<ruthenium_render::TerrainShader>,
) {
    let default_shader = match tier {
        QualityTier::Low => ruthenium_render::TerrainShader::Nearest,
        QualityTier::Balanced | QualityTier::High => ruthenium_render::TerrainShader::Rgss,
    };
    renderer.set_terrain_shader(terrain_shader_override.unwrap_or(default_shader));
    renderer.set_cull_model_backs(tier == QualityTier::Low);
}

/// The game's options the renderer keeps (the menu hands over the others every frame).
fn apply_game_options(renderer: &mut Renderer, game: &crate::settings::GameOptions) {
    renderer.set_entity_shadows(game.entity_shadows);
    renderer.set_fov_effects(game.fov_effects as f32 / 100.0);
    renderer.set_gui_glint(
        game.glint_strength as f32 / 100.0,
        f64::from(game.glint_speed) / 100.0,
    );
    renderer.set_clouds(ruthenium_render::clouds::CloudOptions {
        mode: game.clouds,
        range: game.cloud_distance,
    });
    renderer.set_weather(game.weather);
    renderer.set_weather_radius(game.weather_radius);
    renderer.set_view_options(ruthenium_render::ViewOptions {
        bobbing: game.view_bobbing,
        damage_tilt: game.damage_tilt as f32 / 100.0,
    });
    let mut air = renderer.atmosphere_options();
    air.brightness = game.brightness as f32;
    air.darkness_effects = game.darkness_effects as f32 / 100.0;
    air.hide_lightning_flashes = game.hide_lightning_flashes;
    renderer.set_atmosphere_options(air);
    renderer.set_distortion_effects(game.distortion_effects as f32 / 100.0);
    renderer.set_biome_blend(game.biome_blend as u8);
    renderer.set_smooth_lighting(game.smooth_lighting);
    renderer.set_chunk_fade_ms((game.chunk_fade * 1000.0).round() as u32);
    renderer.set_entity_distance(game.entity_distance);
    renderer.set_high_contrast_outline(game.high_contrast_outline);
}

fn policy(vsync: bool) -> PresentPolicy {
    if vsync {
        PresentPolicy::VSync
    } else {
        PresentPolicy::NoVSync
    }
}

/// Target frame period on a Variable Refresh Rate display: just below maximum refresh so
/// frames stay inside the VRR window without hitting FIFO backpressure or tearing.
/// Adds 3% of the refresh cycle clamped to [250 µs, 750 µs] (~58.2 FPS @ 60 Hz,
/// ~116.5 @ 120 Hz, ~139.0 @ 144 Hz, ~226.4 @ 240 Hz, ~330.3 @ 360 Hz).
fn vrr_cap_period(refresh: Duration) -> Duration {
    let margin = Duration::from_secs_f64((refresh.as_secs_f64() * 0.03).clamp(0.000_25, 0.000_75));
    refresh + margin
}

/// Computes the effective frame-limiter period and whether VRR auto-capping is actively
/// governing the frame rate.
fn effective_frame_period(
    cli_fps_cap: Option<f64>,
    settings_max_fps: Option<u32>,
    policy: PresentPolicy,
    vrr_mode: VrrCapMode,
    settings_vrr_auto_cap: bool,
    display_timing: Option<DisplayTiming>,
    window_refresh_hz: Option<f32>,
) -> (Option<Duration>, bool) {
    let user_period = cli_fps_cap
        .or_else(|| settings_max_fps.map(f64::from))
        .map(|f| Duration::from_secs_f64(1.0 / f));
    let vrr_engaged = match vrr_mode {
        VrrCapMode::Off => false,
        VrrCapMode::On => true,
        VrrCapMode::Auto => {
            policy == PresentPolicy::VSync
                && settings_vrr_auto_cap
                && display_timing.is_some_and(|t| t.vrr)
        }
    };
    if !vrr_engaged {
        return (user_period, false);
    }
    let refresh = display_timing
        .filter(|t| t.refresh_duration_ns > 0)
        .map(|t| Duration::from_nanos(t.refresh_duration_ns))
        .or_else(|| window_refresh_hz.map(|hz| Duration::from_secs_f64(1.0 / f64::from(hz))));
    let Some(refresh) = refresh else {
        return (user_period, false);
    };
    let vrr_period = vrr_cap_period(refresh);
    let capped_by_vrr = user_period.is_none_or(|u| vrr_period > u);
    let period = Some(user_period.map_or(vrr_period, |u| u.max(vrr_period)));
    (period, capped_by_vrr)
}

/// How many frames the GPU may still be working on when the next frame samples input.
fn frames_ahead(policy: PresentPolicy, vrr_capped: bool) -> u64 {
    match policy {
        // Under VRR auto-cap, the display refreshes on demand below max refresh, so 0
        // frames ahead gives the lowest input-to-photon latency without missing a vblank.
        PresentPolicy::VSync if vrr_capped => 0,
        // Fixed-refresh FIFO paces at the display; one frame of overlap keeps the GPU busy.
        PresentPolicy::VSync => 1,
        // Uncapped or capped: hold the next frame until the GPU finishes the previous one.
        PresentPolicy::NoVSync => 0,
    }
}

/// `update`: set when the player asked for the restart that installs a new version, for
/// when this has returned.
fn run_inner(
    opts: &Options,
    started: Instant,
    update: &mut Option<crate::update::Here>,
    running: &mut bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    #[cfg(feature = "tracy")]
    profiling::tracy_client::Client::start();

    let env = ruthenium_prepare::discover::Env::from_process();
    // The downloaded program: installs itself, or opens the copy already installed.
    let mut install_offer = None;
    if cfg!(feature = "self-install") && opts.bare {
        match crate::install::check(&env) {
            crate::install::Start::Run => {}
            crate::install::Start::Offer(plan) => install_offer = Some(plan),
            crate::install::Start::OpenInstalled { installed, remove } => {
                match crate::install::open_installed(&installed, remove.as_deref()) {
                    Ok(()) => return Ok(ExitCode::SUCCESS),
                    Err(e) => eprintln!("[ruthenium] couldn't open the installed copy: {e}"),
                }
            }
        }
    }
    // The installed program: a new version goes in before anything else starts.
    let mut updater = None;
    if opts.bare
        && let Some(here) = crate::update::Here::find(&env)
    {
        here.finish(&env);
        let on = ruthenium_prepare::default_data_dir(&env)
            .map(|d| SettingsFile::load(SettingsFile::path_in(&d)))
            .is_none_or(|f| f.settings.update_on_restart);
        if crate::update::at_start(&here, on) {
            return Ok(ExitCode::SUCCESS);
        }
        updater = Some(crate::update::Updater::new(here, Instant::now()));
    }
    // Development: the offer's screens, installing nothing.
    if let Some(kind) = opts
        .screen
        .as_deref()
        .and_then(|n| n.strip_prefix("install"))
    {
        install_offer = Some(crate::install::preview_plan(
            &env,
            kind.trim_start_matches('-'),
        ));
    }
    // --exercise-reloads writes none of the user's files: without --data-dir it runs on
    // a folder of its own (removed when the run ends), reading only the game files of
    // the per-user one.
    let reload_data = match (opts.exercise_reloads, &opts.data_dir) {
        (true, None) => Some(crate::reload_check::CheckData::new()?),
        _ => None,
    };
    let reload_game = crate::reload_check::game_dir(
        opts.data_dir.as_deref(),
        ruthenium_prepare::default_data_dir(&env).as_deref(),
    );
    let data_dir = opts
        .data_dir
        .clone()
        .or_else(|| reload_data.as_ref().map(|d| d.path().to_owned()))
        .or_else(|| ruthenium_prepare::default_data_dir(&env));
    let servers_file = opts
        .servers_file
        .clone()
        .or_else(|| data_dir.as_ref().map(|d| d.join("servers.dat")));
    // The account in use signs in again on the accounts thread meanwhile.
    let accounts = crate::account::Accounts::start(
        data_dir.clone(),
        ruthenium_prepare::default_cache_dir(&env).as_deref(),
    );
    // Benchmarks run on the defaults, and so do screenshots unless given a data folder.
    let kept = opts.bench_out.is_none() && (opts.screenshot.is_none() || opts.data_dir.is_some());
    if let Some(d) = data_dir.as_ref().filter(|_| kept) {
        crate::crash::set_data_dir(d);
    }
    let mut settings = match &data_dir {
        Some(d) if kept => {
            let mut f = SettingsFile::load(SettingsFile::path_in(d));
            f.import_mouse(crate::controls::vanilla_mouse);
            f.import_keys(crate::controls::vanilla_keys);
            f.import_sound(crate::sound::vanilla_volumes);
            f.import_chat_drafts(crate::controls::vanilla_chat_drafts);
            f.import_vanilla(crate::controls::vanilla_options);
            f.import_auto_suggestions(crate::controls::vanilla_auto_suggestions);
            f
        }
        _ => SettingsFile::transient(),
    };
    let is_new_settings = settings.is_new();
    // Command-line options override the saved settings for this run (and are saved
    // with them if a setting changes).
    if let Some(preset) = opts.quality_tier {
        settings.settings.quality_tier = preset;
        if let Some(tier) = preset.explicit() {
            settings.settings.game.apply_tier(tier);
        }
    }
    if let Some(v) = opts.vsync {
        settings.settings.vsync = v;
    }
    if let Some(v) = opts.tearing {
        settings.settings.tearing = v;
    }
    if let Some(on) = opts.fullscreen {
        settings.settings.fullscreen = on;
    }
    if opts.overlay {
        settings.settings.frame_stats = true;
    }
    if let Some(saved) = &opts.debug_screen {
        let entries = &mut settings.settings.debug_entries;
        *entries = ruthenium_sim::debug_screen::DebugEntries::load(saved);
        entries.set_overlay(true);
    }
    if let Some(percent) = opts.text_background {
        settings.settings.chat.background_everywhere = true;
        settings.settings.chat.background = f64::from(percent) / 100.0;
    }
    apply_cli_game_overrides(&mut settings.settings.game, opts);
    let mut menu = Menu::new_with_cache(
        servers_file,
        accounts,
        settings,
        ruthenium_prepare::default_cache_dir(&env),
    );
    // The first run: the game files are prepared before the title shows. Not for
    // benchmarks, nor pictures on the defaults (they have no data folder of their own).
    if let Some(d) = data_dir
        .as_ref()
        .filter(|_| kept && !opts.no_setup && reload_data.is_none())
    {
        let request = ruthenium_prepare::job::Request {
            version: ruthenium_prepare::supported_version(),
            cache: d.join("game"),
            env: env.clone(),
            from: opts.game_from.clone(),
            java: None,
            exporters: None,
            // Signing in comes first in the setup; builds for offline servers don't.
            download: (!cfg!(feature = "dev-offline"))
                .then(ruthenium_prepare::download::Source::mojang),
        };
        let prepared = ruthenium_prepare::job::prepared(&request).is_some();
        match install_offer {
            Some(plan) => {
                let folder = crate::install::place_shown(&plan.to, &env);
                menu.start_setup_install(
                    request,
                    crate::menu::SetupOffer { plan, folder },
                    prepared,
                );
            }
            None if !prepared => menu.start_setup(request),
            None => {}
        }
    }
    crate::menu::load_unifont(data_dir.as_ref().map(|d| d.join("game")));
    menu.set_command_history(data_dir.as_ref().map(|d| d.join("command_history.txt")));
    // The HUD's modules are off unless a profile says otherwise: none is read where
    // the settings are not.
    let kept_in = data_dir.as_ref().filter(|_| kept);
    match (&opts.hud_profile, kept_in) {
        // (One file, named: the profiles beside it can be switched to.)
        (Some(path), _) => menu.set_hud_profile(Some(path.clone())),
        (None, Some(d)) => menu.set_hud_profiles(crate::menu::hud_profiles_dir(d)),
        (None, None) => menu.set_hud_profile(None),
    }
    menu.set_playtime_path(kept_in.map(|d| crate::menu::playtime_path(d)));
    // F3 + S writes under the data folder (`gameDirectory`).
    menu.debug_set_folder(kept_in.cloned());
    // The player's packs are where the settings are (none for benchmarks).
    menu.set_pack_folder(
        kept_in
            .filter(|_| opts.local_packs != Some(false))
            .map(|d| d.join(crate::local_packs::FOLDER)),
    );
    ruthenium_sim::menu::creative::hotbars::set_path(
        data_dir.as_ref().map(|d| d.join("hotbar.nbt")),
    );
    if let Some(n) = opts.mesh_workers {
        menu.set_mesh_workers(n);
    }
    if let Some(on) = opts.crosshair {
        menu.set_crosshair(on);
    }
    if let Some(s) = opts.server_packs {
        menu.set_server_packs(s);
    }
    if let Some(on) = opts.hud {
        menu.set_hud(on);
    }
    if let Some(on) = opts.tooltip_details {
        menu.tooltip_set_details(on);
    }
    if let Some(shown) = opts.game_menu {
        menu.show_menu(shown);
    }
    if let Some(on) = opts.player_list {
        menu.set_player_list(on);
    }
    if let Some(on) = opts.chat_hover {
        menu.set_chat_hover(on);
    }
    if let Some(on) = opts.dialog_blur {
        menu.set_dialog_blur(on);
    }
    if let Some(on) = opts.advancements {
        menu.advancement_set_enabled(on);
    }
    if let Some(on) = opts.item_components {
        menu.set_item_components(on);
    }
    if let Some(path) = &opts.route {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let route = Route::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        menu.set_route(RoutePlayer::new(route, opts.expected.clone()));
    }
    let started_epoch_ms =
        crate::route::epoch_ms().saturating_sub(started.elapsed().as_millis() as u64);
    let mut audio = crate::sound::start(
        &opts.sound,
        data_dir.as_ref().map(|d| d.join("game")),
        menu.settings().sound.volumes(),
    );
    let mut sound_preview = crate::sound::Preview::default();
    let mut sound_ticked = Instant::now();
    let mut joiner = crate::join::Joiner::new(
        data_dir.as_ref().map(|d| d.join("game")),
        ruthenium_prepare::default_cache_dir(&env),
    );
    joiner.set_sound(audio.handle());
    joiner.start_services_keys();
    joiner.drawn = true;
    if let Some(code) = &opts.language {
        menu.set_language_for_run(code);
    }
    menu.set_joiner(joiner);
    if let Some(mut engine) = audio.handle().lock() {
        engine.music_start_with(menu.settings().sound.music_frequency);
    }
    let mut applied: Settings = menu.settings().clone();
    let mut applied_settings_rev = menu.settings_revision();
    let mut last_keys_ptr: usize = 0;
    let _render_thread_boost = ruthenium_platform::boost_render_thread();
    let mut platform = Platform::init(env!("CARGO_PKG_VERSION"))
        .map_err(crate::cannot_draw::CannotDraw::platform)?;
    menu.set_key_names(Box::new(ruthenium_platform::key_name));
    let window = platform
        .create_window("Ruthenium", opts.window_size.0, opts.window_size.1)
        .map_err(crate::cannot_draw::CannotDraw::window)?;
    // A fullscreen request waiting for the window manager: what was asked, and when.
    let mut fullscreen_pending: Option<(bool, Instant)> = None;
    // When the occlusion probe last asked for a frame.
    let mut probed_at: Option<Instant> = None;
    // The sections its reports found left out though they were in view: the run fails.
    let mut wrongly_hidden = 0u64;
    if applied.fullscreen {
        window.set_fullscreen(true);
        fullscreen_pending = Some((true, Instant::now()));
    }
    let mut startup = Startup {
        window_ms: started.elapsed().as_secs_f64() * 1e3,
        ..Startup::default()
    };
    let gpu = create_gpu(
        &platform,
        &window,
        opts.validation,
        &GpuOptions {
            prefer: opts.gpu.clone(),
            no_transfer_queue: opts.no_transfer_queue,
            swapchain_maintenance: opts.swapchain_maintenance,
            pretend_srgb: opts.pretend_srgb,
            texture_slots: opts.texture_slots,
            texture_table: opts.texture_table,
            split_image_copies: opts.split_image_copies,
        },
    )
    .map_err(crate::cannot_draw::CannotDraw::gpu)?;
    {
        let c = gpu.caps();
        crate::crash::set_graphics(format!("{}, driver {}", c.name, c.driver));
        eprintln!(
            "[ruthenium] GPU: {} ({:?}), Vulkan {}, driver {}{}",
            c.name,
            c.device_type,
            ruthenium_gpu::version_string(c.api_version),
            c.driver,
            if c.portability_subset {
                ", portability subset"
            } else {
                ""
            }
        );
        eprintln!(
            "[ruthenium] swapchain maintenance: {} (KHR {}, EXT {}); finished presents are known from {}",
            c.swapchain_maintenance.name(),
            if c.swapchain_maintenance_khr {
                "usable"
            } else {
                "missing"
            },
            if c.swapchain_maintenance_ext {
                "usable"
            } else {
                "missing"
            },
            match c.swapchain_maintenance {
                SwapchainMaintenance::None => "the fences of later acquires",
                _ => "present fences",
            }
        );
        let optional = c
            .optional
            .named()
            .map(|(name, on)| format!("{name} {}", if on { "on" } else { "missing" }));
        eprintln!("[ruthenium] optional features: {}", optional.join(", "));
    }
    startup.gpu_ms = started.elapsed().as_secs_f64() * 1e3;
    // Declared after `window`, so it is dropped first: the surface must go before the window.
    let cache_dir = opts
        .pipeline_cache
        .then(|| {
            ruthenium_prepare::default_cache_dir(&ruthenium_prepare::discover::Env::from_process())
        })
        .flatten();
    let gpu_display = gpu.caps().name.clone();
    let gpu_name = gpu_display.to_uppercase();
    let mut renderer = Renderer::new_with_window(
        gpu,
        window.pixel_size(),
        policy(applied.vsync),
        window.win32_hwnd(),
        opts.present_backend,
        applied.fullscreen,
        cache_dir.as_deref(),
    )
    .map_err(|e| crate::cannot_draw::CannotDraw::gpu(Box::new(e)))?;
    let device_local_bytes: u64 = renderer
        .gpu()
        .memory_report()
        .heaps
        .iter()
        .filter(|h| h.device_local)
        .map(|h| h.size)
        .sum();
    let detected_quality_tier = QualityTier::detect(renderer.gpu().caps(), device_local_bytes);
    let mut cli_quality_tier = opts.quality_tier;
    let apply_detected_to_game = opts.quality_tier == Some(QualityPreset::Auto)
        || (kept
            && is_new_settings
            && opts.quality_tier.is_none()
            && applied.quality_tier == QualityPreset::Auto);
    menu.set_detected_quality_tier(detected_quality_tier, apply_detected_to_game);
    // (Not where it was asked for, nor in the timed checks, which run on llvmpipe too.)
    if renderer.gpu().caps().device_type == ruthenium_gpu::vk::PhysicalDeviceType::CPU
        && opts.gpu.is_none()
        && opts.quit_after.is_none()
    {
        menu.notice_software_gpu(renderer.gpu().skipped());
    }
    if apply_detected_to_game {
        menu.update_game_options(|g| apply_cli_game_overrides(g, opts));
        applied = menu.settings().clone();
        applied_settings_rev = menu.settings_revision();
    }
    let mut active_quality_tier = resolve_quality_tier(
        applied.quality_tier,
        cli_quality_tier,
        detected_quality_tier,
        kept,
    );
    eprintln!(
        "[ruthenium] quality tier: {} (preset {}, detected {})",
        active_quality_tier.label(),
        applied.quality_tier.label(),
        detected_quality_tier.label(),
    );
    apply_quality_tier_renderer(&mut renderer, active_quality_tier, opts.terrain_shader);
    startup.renderer_ms = started.elapsed().as_secs_f64() * 1e3;
    {
        let layouts = renderer.vertex_layout_checks();
        for (name, c) in &layouts {
            // Worth a line only where the device changes or refuses a layout.
            if c.stride != c.bytes || !c.usable() {
                eprintln!(
                    "[ruthenium] vertex layout {name}: stride {} for {} bytes{}{}",
                    c.stride,
                    c.bytes,
                    if c.unsupported.is_empty() {
                        String::new()
                    } else {
                        format!(", cannot read {:?}", c.unsupported)
                    },
                    if c.beyond_stride {
                        ", an attribute reaches past the vertex"
                    } else {
                        ""
                    }
                );
            }
        }
        if let Some(path) = &opts.adapter_report {
            let report = crate::telemetry::adapter_report(
                renderer.gpu().caps(),
                renderer.gpu().transfer_family().is_some(),
                renderer.frames().swapchain_info(),
                &layouts,
            );
            if let Err(e) = std::fs::write(path, report) {
                eprintln!("[ruthenium] could not write {}: {e}", path.display());
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    renderer.overlay_mut().set_visible(applied.frame_stats);
    if let Some(draws) = opts.terrain_draws {
        renderer.set_terrain_draws(draws);
    }
    if let Some(bands) = opts.terrain_bands {
        renderer.set_terrain_bands(bands);
    }
    if let Some(occlusion) = opts.terrain_occlusion {
        renderer.set_terrain_occlusion(occlusion);
    }
    if let Some(culling) = opts.terrain_culling {
        renderer.set_terrain_culling(culling);
    }
    if let Some(smooth) = opts.smooth_lighting {
        renderer.set_smooth_lighting(smooth);
    }
    if let Some(radius) = opts.biome_blend {
        renderer.set_biome_blend(radius);
    }
    if let Some(shader) = opts.terrain_shader {
        renderer.set_terrain_shader(shader);
    }
    if let Some(ms) = opts.chunk_fade_ms {
        renderer.set_chunk_fade_ms(ms);
    }
    if let Some(order) = opts.sky {
        renderer.set_sky_order(order);
    }
    renderer.set_cloud_time(opts.cloud_time);
    if let Some(on) = opts.particles {
        renderer.set_particles(on);
        menu.set_particles_on(on);
    }
    renderer.set_weather_time(opts.weather_time);
    if let Some(on) = opts.post_effects {
        renderer.set_post_effects(on);
    }
    if let Some(on) = opts.outline_regions {
        renderer.set_outline_regions(on);
    }
    if let Some(cells) = opts.skin_page_cells {
        renderer.set_skin_page_cells(cells);
    }
    if let Some(on) = opts.translucent {
        renderer.set_translucent(on);
    }
    if let Some(on) = opts.face_culling {
        renderer.set_face_culling(on);
    }
    renderer.set_frame_parts(opts.frame_parts);
    // Do not accumulate warm-up frames into GPU zone averages; collection starts once
    // measurement begins (route capture or post-warmup).
    renderer.set_gpu_zones_collecting(false);
    if let Some(on) = opts.block_entities {
        renderer.set_block_entities(on);
    }
    if let Some(on) = opts.map_pictures {
        renderer.set_map_pictures(on);
    }
    if opts.overlay_fill_each_box {
        renderer.set_overlay_fill_each_box(true);
    }
    if let Some(on) = opts.players {
        renderer.set_players(on);
    }
    if let Some(on) = opts.entities {
        renderer.set_entities(on);
    }
    if let Some(on) = opts.gui_entities {
        renderer.set_gui_entities(on);
    }
    apply_game_options(&mut renderer, &applied.game);
    if let Some(on) = opts.gui_glint {
        renderer.set_gui_glint_shown(on);
    }
    if let Some(on) = opts.gui_book {
        renderer.set_gui_book_shown(on);
    }
    if let Some(on) = opts.table_book {
        renderer.enchant_set_book_shown(on);
    }
    if let Some(on) = opts.camera_overlays {
        renderer.set_camera_overlays_shown(on);
    }
    if let Some(on) = opts.hand {
        renderer.set_hand(on);
    }
    if let Some(on) = opts.hotbar_picture {
        renderer.set_hotbar_picture(on);
    }
    if let Some(on) = opts.block_outline {
        renderer.set_block_outline(on);
    }
    if let Some(on) = opts.animations {
        renderer.set_animate(on);
    }
    {
        let mut air = renderer.atmosphere_options();
        air.fog = opts.fog.unwrap_or(air.fog);
        air.flicker = opts.light_flicker.unwrap_or(air.flicker);
        renderer.set_atmosphere_options(air);
    }
    let mut mode_name = String::with_capacity(32);
    if opts.exercise_uploads {
        renderer.enable_upload_check()?;
    }
    if opts.exercise_streaming {
        renderer.enable_stream_check()?;
    }
    if opts.exercise_colour {
        renderer.enable_colour_check()?;
    }
    if opts.exercise_terrain {
        renderer.enable_terrain_check()?;
    }
    if opts.exercise_sky {
        renderer.enable_sky_check()?;
    }
    if opts.exercise_post_effects {
        renderer.enable_post_check()?;
    }
    if opts.exercise_textures {
        renderer.enable_table_check()?;
    }
    let mut reload_check = match reload_game {
        Some(game) if opts.exercise_reloads => Some(crate::reload_check::ReloadCheck::new(game)),
        None if opts.exercise_reloads => {
            return Err("--exercise-reloads needs a data folder".into());
        }
        _ => None,
    };
    if opts.exercise_swapchain {
        renderer.exercise_recreation();
    }
    let mut refresh_hz = window.refresh_rate();
    let acquire_wait = match opts.acquire_wait {
        AcquireWait::Fixed(d) => format!("{} ms", d.as_secs_f64() * 1e3),
        AcquireWait::Pace => "pace".to_owned(),
    };
    if let AcquireWait::Fixed(d) = opts.acquire_wait {
        renderer.frames_mut().set_acquire_limit(d, None);
    }
    if let Some(d) = opts.gpu_spin {
        renderer.frames_mut().set_gpu_spin(d);
    }
    if opts.swapchain_images.is_some() {
        renderer
            .frames_mut()
            .set_swapchain_images(opts.swapchain_images);
    }
    renderer.frames_mut().set_tearing(applied.tearing);
    if opts.present_mode.is_some() {
        renderer
            .frames_mut()
            .set_present_mode_override(opts.present_mode);
    }
    if !opts.present_timing {
        renderer.frames_mut().set_present_timing_enabled(false);
    }
    if !opts.anti_lag {
        renderer.frames_mut().set_anti_lag_enabled(false);
    }
    if let Some(ahead) = opts.frames_ahead {
        renderer.frames_mut().set_frames_ahead_hint(ahead);
    }
    if let Some(on) = opts.overlap {
        renderer.frames_mut().set_overlap(on);
    }
    if let Some(handover) = opts.handover {
        renderer.frames_mut().set_handover(handover);
    }
    renderer.frames_mut().set_pacing(opts.pacing);

    let mut sleeper = Sleeper::new();
    let mut deadline = Instant::now();
    // The command line's cap holds until the Max Frame Rate setting changes.
    let mut cli_fps_cap = opts.fps_cap;
    let mut last_display_timing = renderer.frames().display_timing();
    let (mut period, mut vrr_capped) = effective_frame_period(
        cli_fps_cap,
        applied.max_fps,
        renderer.frames().policy(),
        opts.vrr_cap,
        applied.vrr_auto_cap,
        last_display_timing,
        refresh_hz,
    );
    renderer.frames_mut().set_vrr_cap_active(vrr_capped);
    if vrr_capped && let Some(p) = period {
        eprintln!("[ruthenium] VRR auto-cap: {:.1} fps", 1.0 / p.as_secs_f64());
    }
    if opts.frames_ahead.is_none() {
        let p = renderer.frames().policy();
        renderer
            .frames_mut()
            .set_frames_ahead_hint(frames_ahead(p, vrr_capped));
    }

    let mut interval = FrameTimes::new(1 << 13);
    let mut cpu = FrameTimes::new(1 << 13);
    let mut gpu_times = FrameTimes::new(1 << 13);
    // The run after warm-up, for the summary at exit.
    let mut telemetry = Telemetry::new(opts.frame_log.is_some(), opts.route.is_some());
    telemetry.set_frame_parts(opts.frame_parts);
    telemetry.set_slow_frame_threshold(opts.slow_frame_ms);
    // A route's capture: whether its ticks are being played, what the terrain and the
    // uploads had done when it began and when it ended, and its frames that were held
    // back because the window was hidden or covered.
    let mut capturing = false;
    let mut was_measuring = false;
    let mut prev_sim_ticks: u64 = 0;
    let mut frames_after_route = 0u32;
    let mut capture: [Option<Value>; 2] = [None, None];
    let mut throttled: u64 = 0;
    let mut last_present: Option<Instant> = None;
    let mut last_render: Option<Instant> = None;
    let mut last_report = Instant::now();
    let mut first_frame: Option<Duration> = None;

    let mut quit = false;
    let mut visible = true;
    let mut occluded = false;
    let mut resized = None;
    // Development: --exercise-swapchain flips VSync (without touching the setting).
    let mut toggle_vsync = false;
    let mut toggle_overlay = false;
    let mut tooltip_keys = crate::tooltip_keys::TooltipKeys::default();
    // The debug keys pressed this frame (F3 + H, F3 + T, ...).
    let mut debug_pressed: Vec<crate::tooltip_keys::DebugKey> = Vec::new();
    let mut toggle_fullscreen = false;
    let mut fullscreen_event: Option<bool> = None;
    // Left mouse button changes (down, x, y, shift) and keys (scancode, down, repeat,
    // shift, shortcut), handed to the menu after the events are drained, and typed text.
    let mut clicks: Vec<(bool, f32, f32, bool)> = Vec::with_capacity(4);
    let mut keys: Vec<(u32, bool, bool, bool, bool)> = Vec::with_capacity(4);
    let mut input = opts.input.clone();
    let mut typed = String::new();
    let mut shift_held = false;
    // Where `--input`'s pointer is (its `move=` steps), in window coordinates.
    let mut script_pointer = (0.0f32, 0.0f32);
    let mut script_moved = false;
    // Modifier keys currently held down by `--input` (for its keys and clicks).
    let mut script_mods = crate::input_script::ScriptModifiers::default();
    let mut text_input = false;
    let mut mouse_grabbed = false;
    let mut screenshot_requested = false;
    // --screenshot-burst: when the last frame was asked for, and how many are written.
    let mut burst: (Option<Instant>, u32) = (None, 0);
    let mut text_shown: Option<Instant> = None;
    let mut start_screen = opts.screen.clone().filter(|n| !n.starts_with("install"));
    let mut packs_screen = opts.packs_screen;
    let mut start_join = opts.join.clone();
    // --rejoin-after: when to leave and join again next, and how many times are left.
    let mut rejoin_at = opts.rejoin_after.map(|a| started + a);
    let mut rejoins_left = opts.rejoins;
    let mut frames: u64 = 0;
    // --exercise-minimize: whether the window was last asked to minimise.
    let mut minimize_asked = false;
    // When input was last sampled by a frame that was not throttled afterwards.
    let mut last_input: Option<Instant> = None;
    // --screenshot-resize: the resize has been asked for.
    let mut resize_asked = false;
    // --exercise-swapchain: screenshots read back, and those of a swapchain's first frame.
    let mut captures = (0u32, 0u32);

    let mut menu = SavedAtExit(menu);
    *running = true;
    loop {
        profiling::scope!("frame");
        // 1. Wait.
        let t_limiter = Instant::now();
        if let Some(p) = period {
            deadline = next_deadline(deadline, p, t_limiter);
            sleeper.sleep_until(deadline);
        }
        let t_governor = Instant::now();
        let ahead = opts
            .frames_ahead
            .unwrap_or_else(|| frames_ahead(renderer.frames().policy(), vrr_capped));
        renderer.frames_mut().wait_for_gpu(ahead)?;
        // Refresh VRR auto-cap if `VK_EXT_present_timing` learned or updated display timing.
        let now_display_timing = renderer.frames().display_timing();
        if now_display_timing != last_display_timing {
            last_display_timing = now_display_timing;
            let cur_policy = renderer.frames().policy();
            let (new_period, new_vrr) = effective_frame_period(
                cli_fps_cap,
                applied.max_fps,
                cur_policy,
                opts.vrr_cap,
                applied.vrr_auto_cap,
                last_display_timing,
                refresh_hz,
            );
            if new_vrr != vrr_capped || new_period != period {
                if new_vrr
                    && !vrr_capped
                    && let Some(p) = new_period
                {
                    eprintln!("[ruthenium] VRR auto-cap: {:.1} fps", 1.0 / p.as_secs_f64());
                }
                period = new_period;
                vrr_capped = new_vrr;
                renderer.frames_mut().set_vrr_cap_active(vrr_capped);
                if opts.frames_ahead.is_none() {
                    renderer
                        .frames_mut()
                        .set_frames_ahead_hint(frames_ahead(cur_policy, vrr_capped));
                }
            }
        }

        // 2. Input.
        let t_input = Instant::now();
        let event_gap = last_input.map(|prev| (t_input - prev).as_nanos() as u64);
        last_input = Some(t_input);
        // When a key press this frame was taken by a row awaiting a key (SDL's clock).
        let mut bound_at: Option<u64> = None;
        platform.poll_events(|e| match e {
            Event::Quit | Event::CloseRequested => quit = true,
            Event::PixelSizeChanged { width, height } => resized = Some((width, height)),
            Event::Minimized | Event::Hidden => visible = false,
            Event::Restored | Event::Shown => {
                visible = true;
                occluded = false;
            }
            Event::Occluded => occluded = true,
            Event::Exposed => occluded = false,
            Event::FocusGained => {
                occluded = false;
                menu.focus(true);
            }
            // (Scripted input plays on whatever has the focus.)
            Event::FocusLost if input.is_none() => menu.focus(false),
            Event::FocusLost => {}
            Event::Fullscreen(on) => fullscreen_event = Some(on),
            Event::FilesDropped => menu.files_dropped(ruthenium_platform::take_dropped_files()),
            // The debug modifier and the debug keys (F3 + H, F3 + T, ...): a press that
            // is a debug action goes nowhere else; the modifier itself goes on to what
            // else it does. The debug screen's key shows and hides it.
            Event::Key {
                scancode,
                down,
                repeat: false,
                ..
            } if {
                let taken = tooltip_keys.key(
                    menu.binds(),
                    menu.capturing(),
                    Key::scancode(scancode),
                    down,
                    &menu.debug_state(),
                );
                toggle_overlay ^= tooltip_keys.overlay();
                taken
            } =>
            {
                debug_pressed.extend_from_slice(tooltip_keys.pressed());
            }
            // The fullscreen key works everywhere (`handleGlobalKeyPress`) but just after a
            // key was bound.
            Event::Key {
                scancode,
                down: true,
                repeat: false,
                timestamp_ns,
                ..
            } if fullscreen_key(
                &menu,
                scancode,
                Instant::now(),
                bound_at.map(|t| Duration::from_nanos(timestamp_ns.saturating_sub(t))),
            ) =>
            {
                toggle_fullscreen = true
            }
            // In the world, buttons bound to them too.
            Event::MouseButton {
                button, down: true, ..
            } if menu.in_world() && global(&menu, Key::button(button)).is_some() => {
                match global(&menu, Key::button(button)) {
                    Some(Binding::Fullscreen) => toggle_fullscreen = true,
                    _ => toggle_overlay = true,
                }
            }
            Event::Key {
                scancode,
                down,
                repeat,
                shift,
                shortcut,
                timestamp_ns,
            } => {
                shift_held = shift;
                // A press a row awaiting a key will take: the grace after it starts.
                if down && !repeat && menu.capturing() && bound_at.is_none() {
                    bound_at = Some(timestamp_ns);
                }
                keys.push((scancode, down, repeat, shift, shortcut));
            }
            Event::TextInput { .. } => typed.push_str(e.text()),
            // (Once `--input` has moved the pointer, the real one is not followed.)
            Event::MouseMotion { .. } | Event::MouseLeft if script_moved => {}
            Event::MouseMotion { x, y, dx, dy } => menu.mouse_moved(x, y, dx, dy),
            Event::MouseLeft => menu.mouse_left(),
            Event::MouseWheel { y, raw_x, raw_y } => menu.wheel(y, (raw_x, raw_y)),
            Event::MouseButton {
                button: 1,
                down,
                x,
                y,
                ..
            } => clicks.push((down, x, y, shift_held)),
            Event::MouseButton { button, down, .. } => menu.other_mouse_button(button, down),
        });
        if let Some(script) = &mut input {
            let started = script.started();
            // (Without --join, it plays on the menus once they show.)
            let ready = menu.in_world() || (opts.join.is_none() && menu.text_ready());
            let steps = script.due(Instant::now(), ready);
            if !started && script.started() {
                eprintln!("[ruthenium] --input: in the world");
            }
            for step in steps {
                use crate::input_script::Step;
                eprintln!("[ruthenium] --input: {step:?}");
                match step {
                    Step::Key { scancode, down, .. }
                        if {
                            let taken = tooltip_keys.key(
                                menu.binds(),
                                menu.capturing(),
                                Key::scancode(scancode),
                                down,
                                &menu.debug_state(),
                            );
                            toggle_overlay ^= tooltip_keys.overlay();
                            taken
                        } =>
                    {
                        debug_pressed.extend_from_slice(tooltip_keys.pressed())
                    }
                    Step::Key {
                        scancode,
                        down,
                        mods,
                    } => {
                        let (shift, shortcut) = script_mods.key(scancode, down, mods);
                        keys.push((scancode, down, false, shift, shortcut));
                    }
                    Step::Button {
                        button: 1,
                        down,
                        mods,
                    } => {
                        let (x, y) = script_pointer;
                        clicks.push((down, x, y, script_mods.click_shift(mods)));
                    }
                    Step::Move(x, y) => {
                        let (dx, dy) = (x - script_pointer.0, y - script_pointer.1);
                        script_pointer = (x, y);
                        script_moved = true;
                        menu.mouse_moved(x, y, dx, dy);
                    }
                    Step::Button { button, down, .. } => menu.other_mouse_button(button, down),
                    Step::Text(text) => typed.push_str(&text),
                    Step::Size(w, h) => window.request_size(w, h),
                    Step::Wheel(notches) => menu.wheel(notches, (0.0, notches)),
                    Step::Shot => {
                        renderer.request_screenshot();
                        screenshot_requested = true;
                    }
                }
            }
        }
        let mut actions: Vec<Action> = if clicks.is_empty() {
            Vec::new()
        } else {
            clicks
                .drain(..)
                .filter_map(|(down, x, y, shift)| {
                    menu.mouse_button(
                        down,
                        x,
                        y,
                        shift,
                        window.pixel_size(),
                        window.size(),
                        &mut renderer,
                        &window,
                    )
                })
                .collect()
        };
        if !keys.is_empty() {
            for (code, down, repeat, shift, shortcut) in keys.drain(..) {
                actions.extend(menu.key(code, down, repeat, shift, shortcut, &window));
            }
        }
        for _ in 0..menu.take_clicks() {
            crate::sound::click(&audio.handle(), started.elapsed().as_nanos() as i64);
        }
        for _ in 0..menu.take_page_turns() {
            crate::sound::page_turn(&audio.handle(), started.elapsed().as_nanos() as i64);
        }
        for s in menu.take_toast_sounds() {
            crate::sound::toast(
                &audio.handle(),
                s.event(),
                started.elapsed().as_nanos() as i64,
            );
        }
        // Outside a session nothing else ticks the music and the sounds
        // (`Minecraft.tick`): the menus' music.
        if !menu.in_session() && sound_ticked.elapsed() >= Duration::from_millis(50) {
            sound_ticked = Instant::now();
            let sound = audio.handle();
            if let Some(mut engine) = sound.lock() {
                engine.music_tick(Some(&ruthenium_audio::music::Music::MENU), 1.0, false);
            }
            sound.tick(false, &|_| None);
        }
        if !typed.is_empty() {
            menu.text_input(&typed);
            typed.clear();
        }
        if menu.wants_mouse_grab() != mouse_grabbed {
            mouse_grabbed = !mouse_grabbed;
            if !window.set_mouse_grabbed(mouse_grabbed) {
                eprintln!("[ruthenium] the mouse couldn't be grabbed or freed");
            }
        }
        if menu.wants_text_input() != text_input {
            text_input = !text_input;
            if text_input {
                window.start_text_input();
            } else {
                window.stop_text_input();
            }
        }
        for action in actions {
            match action {
                Action::Quit => quit = true,
                Action::InstallUpdate => {
                    *update = updater.as_ref().map(|u| u.here().clone());
                    quit = true;
                }
                Action::ChooseFolder => window.choose_folder(menu.setup_folder_hint().as_deref()),
                other => eprintln!("[ruthenium] {other:?}: not there yet"),
            }
        }
        match ruthenium_platform::take_chosen_folder() {
            Some(ruthenium_platform::Chosen::Folder(folder)) => menu.setup_use_folder(folder),
            Some(ruthenium_platform::Chosen::Failed(e)) => {
                eprintln!("[ruthenium] no folder picker: {e}");
            }
            Some(ruthenium_platform::Chosen::Cancelled) | None => {}
        }
        // The setup has prepared the game files: what reads them starts again.
        if menu.take_game_files_ready() {
            let game = data_dir.as_ref().map(|d| d.join("game"));
            crate::menu::load_unifont(game.clone());
            audio = crate::sound::start(&opts.sound, game.clone(), menu.settings().sound.volumes());
            let mut joiner =
                crate::join::Joiner::new(game, ruthenium_prepare::default_cache_dir(&env));
            joiner.set_sound(audio.handle());
            joiner.start_services_keys();
            joiner.drawn = true;
            menu.set_joiner(joiner);
            if let Some(mut engine) = audio.handle().lock() {
                engine.music_start_with(menu.settings().sound.music_frequency);
            }
        }
        // Checked here, not after the frame: a minimised window never gets that far.
        if quit || opts.quit_after.is_some_and(|q| started.elapsed() >= q) {
            break;
        }
        if let Some(c) = &mut reload_check {
            c.step(&mut renderer);
            quit |= c.done();
        }
        // The game's frame runs every time round, drawn or not, as vanilla's `runTick`.
        let t_game = Instant::now();
        menu.game_frame_at(&|| Some(terrain_state(&renderer)), t_game);
        let mut type_chat = false;
        if let Some(route) = menu.route() {
            if route.outcome().is_some() {
                // With --screenshot, the frame after the route's end is captured (the
                // player at rest, everything loaded with its mesh): the loop ends when
                // the picture is written, or when it cannot be had.
                frames_after_route += 1;
                if opts.screenshot.is_none() || frames_after_route > 200 {
                    break;
                }
                // --chat: the text typed first, the picture four frames on.
                type_chat = opts.chat.is_some() && frames_after_route == 1;
                let typed = opts.chat.is_none() || frames_after_route > 5;
                if typed && !screenshot_requested {
                    renderer.request_screenshot();
                    screenshot_requested = true;
                }
            }
            if route.capturing() != capturing {
                capturing = !capturing;
                capture[usize::from(!capturing)] = Some(capture_state(&renderer));
                if capturing {
                    match &opts.route_screen {
                        Some(RouteScreen::Chat(text)) => menu.dev_chat(text),
                        Some(RouteScreen::Inventory) => menu.dev_inventory(),
                        None => {}
                    }
                    renderer.reset_world_latencies();
                    renderer.reset_gpu_zones();
                    renderer.set_gpu_zones_collecting(true);
                } else {
                    renderer.set_gpu_zones_collecting(false);
                }
            }
        }
        if type_chat && let Some(text) = &opts.chat {
            menu.dev_chat(text);
        }
        if let Some(size) = resized.take() {
            renderer.frames_mut().resize(size);
            refresh_hz = window.refresh_rate();
            let cur_policy = renderer.frames().policy();
            let (new_period, new_vrr) = effective_frame_period(
                cli_fps_cap,
                applied.max_fps,
                cur_policy,
                opts.vrr_cap,
                applied.vrr_auto_cap,
                last_display_timing,
                refresh_hz,
            );
            period = new_period;
            vrr_capped = new_vrr;
            renderer.frames_mut().set_vrr_cap_active(vrr_capped);
            if resize_asked && !screenshot_requested {
                // The frame about to be drawn is the first at the new size.
                renderer.request_screenshot();
                screenshot_requested = true;
            }
        }
        if let Some(every) = opts.occlusion_probe {
            if menu.in_world()
                && renderer.world_ready()
                && probed_at.is_none_or(|at| at.elapsed() >= every)
            {
                renderer.request_occlusion_probe();
                probed_at = Some(Instant::now());
            }
            if let Some(report) = renderer.take_occlusion_report()? {
                eprintln!("[ruthenium] occlusion probe: {report}");
                if let Some((_, wrongly)) = report.gpu {
                    wrongly_hidden += u64::from(wrongly.sections);
                }
            }
        }
        if std::mem::take(&mut toggle_overlay) {
            menu.debug_toggle_overlay();
        }
        for key in debug_pressed.drain(..) {
            menu.debug_key(key, tooltip_keys.shift(), &mut renderer);
        }
        if let Some(step) = tooltip_keys.crash_tick(t_game) {
            menu.debug_crash(step);
        }
        menu.debug_frame();
        if std::mem::take(&mut toggle_fullscreen) {
            menu.toggle_fullscreen();
        }
        if let Some(on) = fullscreen_event.take() {
            // The window confirming a request (or catching up with an earlier one) changes
            // nothing; a change of its own (the window manager's) is the new setting.
            match fullscreen_pending {
                Some((asked, at)) if at.elapsed() < FULLSCREEN_PENDING => {
                    if asked == on {
                        fullscreen_pending = None;
                    }
                }
                _ => {
                    fullscreen_pending = None;
                    applied.fullscreen = on;
                    menu.set_fullscreen(on);
                }
            }
            // Switch the Windows auto presenter only after SDL confirms the fullscreen
            // transition and updates the HWND size, so we never build an intermediate
            // fullscreen Vulkan swapchain at the old windowed dimensions.
            let cur_size = window.pixel_size();
            if cur_size.0 > 0 && cur_size.1 > 0 {
                renderer.frames_mut().resize(cur_size);
            }
            renderer.frames_mut().set_fullscreen(on);
        }
        let settings_rev = menu.settings_revision();
        if settings_rev != applied_settings_rev {
            applied_settings_rev = settings_rev;
            let wanted = menu.settings();
            if *wanted != applied {
                let mut pacing_changed = false;
                if wanted.vsync != applied.vsync {
                    let p = policy(wanted.vsync);
                    renderer.frames_mut().set_policy(p);
                    pacing_changed = true;
                }
                if wanted.tearing != applied.tearing {
                    renderer.frames_mut().set_tearing(wanted.tearing);
                }
                if wanted.max_fps != applied.max_fps {
                    cli_fps_cap = None;
                    pacing_changed = true;
                }
                if wanted.vrr_auto_cap != applied.vrr_auto_cap {
                    pacing_changed = true;
                }
                if pacing_changed {
                    let p = renderer.frames().policy();
                    let (new_period, new_vrr) = effective_frame_period(
                        cli_fps_cap,
                        wanted.max_fps,
                        p,
                        opts.vrr_cap,
                        wanted.vrr_auto_cap,
                        last_display_timing,
                        refresh_hz,
                    );
                    period = new_period;
                    vrr_capped = new_vrr;
                    renderer.frames_mut().set_vrr_cap_active(vrr_capped);
                    let ahead = opts
                        .frames_ahead
                        .unwrap_or_else(|| frames_ahead(p, vrr_capped));
                    renderer.frames_mut().set_frames_ahead_hint(ahead);
                }
                if wanted.fullscreen != applied.fullscreen {
                    window.set_fullscreen(wanted.fullscreen);
                    fullscreen_pending = Some((wanted.fullscreen, Instant::now()));
                }
                if wanted.frame_stats != applied.frame_stats {
                    renderer.overlay_mut().set_visible(wanted.frame_stats);
                }
                if wanted.quality_tier != applied.quality_tier {
                    cli_quality_tier = None;
                    active_quality_tier = resolve_quality_tier(
                        wanted.quality_tier,
                        cli_quality_tier,
                        detected_quality_tier,
                        kept,
                    );
                    apply_quality_tier_renderer(
                        &mut renderer,
                        active_quality_tier,
                        opts.terrain_shader,
                    );
                }
                if wanted.game != applied.game {
                    apply_game_options(&mut renderer, &wanted.game);
                }
                if wanted.sound != applied.sound {
                    let sound = audio.handle();
                    sound.set_volumes(wanted.sound.volumes());
                    crate::sound::music_options_changed(&sound, &wanted.sound, &applied.sound);
                    // Outside a world, the slider moved plays its category's sound.
                    let moved = SoundSource::ALL.into_iter().find(|s| {
                        wanted.sound.volumes[s.index()] != applied.sound.volumes[s.index()]
                    });
                    if let Some(s) = moved
                        && !menu.in_session()
                    {
                        let volume = wanted.sound.volumes[s.index()] as f32;
                        sound_preview.slider_moved(
                            &sound,
                            s,
                            volume,
                            started.elapsed().as_nanos() as i64,
                        );
                    }
                }
                applied = wanted.clone();
            }
        }
        if std::mem::take(&mut toggle_vsync) {
            let next = match renderer.frames().policy() {
                PresentPolicy::VSync => PresentPolicy::NoVSync,
                PresentPolicy::NoVSync => PresentPolicy::VSync,
            };
            renderer.frames_mut().set_policy(next);
            let (new_period, new_vrr) = effective_frame_period(
                cli_fps_cap,
                applied.max_fps,
                next,
                opts.vrr_cap,
                applied.vrr_auto_cap,
                last_display_timing,
                refresh_hz,
            );
            period = new_period;
            vrr_capped = new_vrr;
            renderer.frames_mut().set_vrr_cap_active(vrr_capped);
            let ahead = opts
                .frames_ahead
                .unwrap_or_else(|| frames_ahead(next, vrr_capped));
            renderer.frames_mut().set_frames_ahead_hint(ahead);
            eprintln!("[ruthenium] {next:?}");
        }
        if opts.exercise_minimize {
            let minimize = (started.elapsed().as_millis() / MINIMIZE_EVERY.as_millis()) % 2 == 1;
            if minimize != minimize_asked {
                minimize_asked = minimize;
                if minimize {
                    window.minimize();
                } else {
                    window.restore();
                }
            }
        }
        if !visible {
            // Nothing is shown: tick at 10 FPS without presenting.
            throttled += u64::from(capturing);
            std::thread::sleep(HIDDEN_FRAME);
            last_present = None;
            last_render = None;
            last_input = None;
            continue;
        }

        frames += 1;
        if opts.exercise_swapchain {
            // A new swapchain in the first frame, with its warm-up draws, and then three
            // frames running now and then: each is replaced after one present.
            if frames == 1 || frames % 60 < 3 {
                renderer.frames_mut().invalidate();
            }
            // A capture of a swapchain's first frame.
            if frames % 60 == 1 && opts.screenshot.is_none() {
                renderer.request_screenshot();
            }
            if frames.is_multiple_of(40) {
                toggle_vsync = true;
            }
            if frames.is_multiple_of(25) {
                let big = (frames / 25) % 2 == 1;
                let (w, h) = if big { (1100, 620) } else { DEFAULT_SIZE };
                window.request_size(w, h);
            }
        }

        // 3. Simulation: nothing yet.

        if let Some(u) = &mut updater
            && let Some(version) = u.tick(menu.in_session(), Instant::now())
        {
            eprintln!("[ruthenium] version {version} is ready to install");
            menu.offer_update(&version);
        }
        // 4. Render.
        if std::mem::take(&mut packs_screen) {
            menu.open_packs_screen(window.pixel_size());
        }
        if let Some(name) = start_screen.take() {
            if name == "language" {
                menu.open_language_named(window.pixel_size());
            } else if name == "language-page" {
                menu.open_language_page_named(window.pixel_size());
            } else if name == "settings" {
                menu.open_settings_named(window.pixel_size(), opts.select);
                if opts.capture {
                    menu.capture_focused();
                }
            } else if let Some(file) = name.strip_prefix("conduct") {
                // `conduct`: a long sample; `conduct=<file>`: that file's text.
                let text = match file.strip_prefix('=') {
                    Some(path) => std::fs::read_to_string(path)
                        .map_err(|e| format!("--screen conduct: can't read {path}: {e}"))?,
                    None => crate::menu::sample_conduct(),
                };
                menu.open_conduct_named(&text, window.pixel_size());
            } else if name == "update" {
                menu.offer_update("9.9.9");
            } else if let Some(stage) = name.strip_prefix("setup-") {
                menu.preview_setup_sign_in(stage);
            } else if matches!(
                name.as_str(),
                "accounts" | "sign-in" | "code" | "sign-in-failed" | "sign-out"
            ) {
                menu.open_accounts_named(&name, window.pixel_size());
                if let Some(i) = opts.select {
                    menu.select_account(i);
                }
            } else {
                menu.open_servers(window.pixel_size());
                if let Some(i) = opts.select {
                    menu.select_server(i);
                }
                menu.open_form_named(&name, window.pixel_size());
            }
        }
        // (Once the account's sign-in at start-up has ended, one way or the other: before
        // that there is no session to join with.)
        if !menu.signing_in()
            && let Some(address) = start_join.take()
        {
            menu.open_servers(window.pixel_size());
            menu.join_now(&address, window.pixel_size());
        }
        if let (Some(at), Some(address)) = (rejoin_at, &opts.join)
            && Instant::now() >= at
        {
            // Joining again drops the session there is, which disconnects it.
            rejoins_left -= 1;
            rejoin_at = opts
                .rejoin_after
                .filter(|_| rejoins_left > 0)
                .map(|a| Instant::now() + a);
            let address = opts.rejoin_address.as_ref().unwrap_or(address);
            let resident = ruthenium_platform::resident_bytes().unwrap_or(0) >> 20;
            eprintln!("[ruthenium] leaving and joining {address} ({resident} MiB resident)");
            menu.join_now(address, window.pixel_size());
        }
        let t_gui = Instant::now();
        // The world as the game thread last published it, seen from where the mouse
        // has turned to: taken before the menus borrow themselves for the frame.
        let worlds_cleared = renderer.worlds_cleared();
        let world = menu.world_view_at(t_gui);
        if let Some(w) = &world {
            audio.set_listener(&crate::sound::listener(&w.camera));
        }
        let hud = menu.hud_params_at(t_gui);
        let bound_keys = menu.bound_keys();
        let keys_ptr = std::sync::Arc::as_ptr(&bound_keys) as usize;
        if keys_ptr != last_keys_ptr {
            last_keys_ptr = keys_ptr;
            renderer.set_key_bindings(bound_keys);
        }
        // What a dialog's or book's screen copied (the frame before), to the window's clipboard.
        if let Some(text) = menu.dialog_take_clipboard() {
            window.set_clipboard_text(&text);
        }
        if let Some(text) = menu.book_take_clipboard() {
            window.set_clipboard_text(&text);
        }
        // What a debug key copied (F3 + C, F3 + I).
        if let Some(text) = menu.debug_take_clipboard() {
            window.set_clipboard_text(&text);
        }
        let gui = if opts.empty_window {
            None
        } else {
            let text_ready = menu.text_ready();
            if text_ready && text_shown.is_none() {
                text_shown = Some(t_gui);
            }
            menu.debug_set_refresh(refresh_hz);
            let frame_px = window.pixel_size();
            // Keep the swapchain's pending resize in lockstep with the pixel size handed to
            // `menu.frame_at` so a size change can never lay out the UI at the new GUI scale
            // one frame before the swapchain resizes (which visibly pops the UI larger).
            if fullscreen_pending.is_none() && frame_px.0 > 0 && frame_px.1 > 0 {
                renderer.frames_mut().resize(frame_px);
            }
            let gui = menu.frame_at(&mut renderer, frame_px, window.size(), t_gui, |rgba| {
                window.set_icon(rgba, crate::menu::ICON_SIZE)
            });
            if opts.screenshot.is_some()
                && opts.route.is_none()
                && input.is_none()
                && !screenshot_requested
                && !resize_asked
                && text_ready
                // (A drawn world has no text over it unless the statistics are on.)
                && (!gui.glyphs.is_empty() || renderer.world_ready())
                && text_shown.is_some_and(|t| t.elapsed() >= opts.screenshot_after)
            {
                match opts.screenshot_resize {
                    // The screenshot follows when the new size arrives.
                    Some((w, h)) => {
                        window.request_size(w, h);
                        resize_asked = true;
                    }
                    None => {
                        renderer.request_screenshot();
                        screenshot_requested = true;
                    }
                }
            }
            Some(gui)
        };
        let t_render = Instant::now();
        if renderer.world_initial_load_done()
            && let Some(prev) = last_render
        {
            renderer.pace_uploads(t_render.saturating_duration_since(prev), period, None);
        }
        last_render = Some(t_render);
        if opts.acquire_wait == AcquireWait::Pace {
            let effective_hz = last_display_timing
                .and_then(|t| t.refresh_hz())
                .map(|hz| hz as f32)
                .or(refresh_hz);
            let deadline = pace_deadline(t_input, period, effective_hz);
            renderer
                .frames_mut()
                .set_acquire_limit(ACQUIRE_TIMEOUT, Some(deadline));
        }
        // The session can have ended while the menus took in its news: the renderer has
        // forgotten its world by now, and isn't to be given it again.
        let world = world.filter(|_| renderer.worlds_cleared() == worlds_cleared);
        // A level that has just started waits to see the camera's section drawn.
        let awaiting = world
            .as_ref()
            .filter(|w| w.frame.awaiting_section != 0)
            .map(|w| (w.frame.awaiting_section, w.frame.epoch, w.camera.position));
        renderer.set_shift(shift_held);
        let world = world.as_ref().map(|w| WorldFrame {
            scene: &w.scene,
            camera: w.camera,
            fov_option: w.fov_option,
            view_distance: w.view_distance,
            frame: &w.frame,
            partial_tick: w.partial_tick,
            unfrozen_partial_tick: w.unfrozen_partial_tick,
            motion_tick: w.motion_tick,
            others_tick: w.others_tick,
            hud,
            covered: w.covered,
        });
        let report = renderer.render(&BACKGROUND, world, gui)?;
        // (After the frame, which took the level in: `LevelRenderer.java:315-320`.)
        if let Some((wait, epoch, position)) = awaiting
            && renderer.camera_section_shows(epoch, position)
        {
            menu.camera_section_shown(wait);
        }
        if let Some(dir) = &opts.screenshot_burst
            && opts.screenshot.is_none()
        {
            if let Some((w, h, rgba)) = renderer.take_screenshot()? {
                // Off the main thread: encoding a frame takes longer than a tick.
                let path = dir.join(format!("{:04}.png", burst.1));
                std::thread::spawn(move || {
                    let png = ruthenium_assets::Image {
                        width: w,
                        height: h,
                        pixels: rgba
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|p| {
                                ruthenium_assets::image::argb(
                                    255,
                                    p[0].into(),
                                    p[1].into(),
                                    p[2].into(),
                                )
                            })
                            .collect(),
                    }
                    .encode_png();
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let _ = std::fs::write(path, png);
                });
                burst.1 += 1;
            }
            if (menu.in_world() && renderer.world_ready() || menu.setup_showing())
                && burst
                    .0
                    .is_none_or(|at| at.elapsed() >= Duration::from_millis(120))
            {
                renderer.request_screenshot();
                burst.0 = Some(Instant::now());
            }
        }
        if opts.exercise_swapchain
            && opts.screenshot.is_none()
            && let Some((w, h, rgba)) = renderer.take_screenshot()?
        {
            if rgba.len() != w as usize * h as usize * 4 {
                return Err(format!("a {w}x{h} capture has {} bytes", rgba.len()).into());
            }
            captures.0 += 1;
            captures.1 += u32::from(renderer.screenshot_of().is_some_and(|s| s.2));
        }
        if let Some(path) = &opts.screenshot
            && let Some((w, h, rgba)) = renderer.take_screenshot()?
        {
            let png = ruthenium_assets::Image {
                width: w,
                height: h,
                pixels: rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    // Opaque, as the window shows the frame (and as the game saves its
                    // screenshots): the frame's own alpha is what was last drawn there,
                    // a cut-out texel's among others.
                    .map(|p| {
                        ruthenium_assets::image::argb(255, p[0].into(), p[1].into(), p[2].into())
                    })
                    .collect(),
            }
            .encode_png();
            std::fs::write(path, png)?;
            eprintln!("[ruthenium] screenshot written to {}", path.display());
            if let Some((frame, generation, first)) = renderer.screenshot_of() {
                eprintln!(
                    "[ruthenium] it is {w}x{h} pixels, of frame {frame}, {} drawn to swapchain {generation}",
                    if first { "the first" } else { "not the first" }
                );
            }
            break;
        }
        let now = Instant::now();
        profiling::finish_frame!();

        let presented = report.presented == Presented::Yes;
        let overlay_visible = renderer.overlay_mut().visible();
        let need_live_stats =
            opts.stats || overlay_visible || menu.wants_fps() || menu.debug_wants_stats();
        let mut interval_ns = 0;
        if presented {
            if first_frame.is_none() {
                first_frame = Some(started.elapsed());
                eprintln!(
                    "[ruthenium] window after {:.0} ms, first frame after {:.0} ms",
                    startup.window_ms,
                    started.elapsed().as_secs_f64() * 1e3
                );
            }
            if let Some(prev) = last_present {
                interval_ns = (now - prev).as_nanos() as u64;
                if need_live_stats {
                    interval.push(interval_ns);
                }
                renderer.overlay_mut().push_frame(interval_ns as f32 / 1e6);
                menu.debug_frame_time(interval_ns as i64);
            }
            last_present = Some(now);
        }
        // A route says which frames count; without one, those after the start-up.
        let measuring = match menu.route() {
            Some(_) => capturing,
            None => started.elapsed() > WARMUP + first_frame.unwrap_or(Duration::MAX / 4),
        };
        if menu.route().is_none() && measuring != was_measuring {
            was_measuring = measuring;
            if measuring {
                renderer.reset_gpu_zones();
            }
            renderer.set_gpu_zones_collecting(measuring);
        }
        let sim_ticks_now = menu.sim_ticks();
        let sim_ticks = sim_ticks_now.saturating_sub(prev_sim_ticks) as u32;
        prev_sim_ticks = sim_ticks_now;
        let marks = Marks {
            started,
            limiter: t_limiter,
            governor: t_governor,
            input: t_input,
            game: t_game,
            gui: t_gui,
            render: t_render,
            end: now,
        };
        let sample = FrameSample::new(
            &marks,
            renderer.frames().timings(),
            renderer.world_times(),
            presented,
            interval_ns,
        );
        let events = FrameEvents {
            diag: renderer.frame_diagnostics(),
            sim_ticks,
        };
        debug_assert_eq!(sample.frame, report.frame);
        if need_live_stats {
            cpu.push(sample.cpu_ns);
        }
        telemetry.frame_with_events(&sample, events, measuring);
        telemetry.present_timing_samples(
            renderer.frames().drained_display_intervals(),
            renderer.frames().drained_queue_to_display(),
            measuring,
        );
        if let Some(gap) = event_gap {
            telemetry.event_gap(gap, measuring);
        }
        if let Some(g) = report.gpu_time {
            if need_live_stats {
                gpu_times.push(g.nanos);
            }
            telemetry.gpu_time(g, measuring);
        }

        if now - last_report >= Duration::from_secs(1) {
            if need_live_stats {
                let (f, c, g) = (interval.summary(), cpu.summary(), gpu_times.summary());
                let mode = renderer.frames().present_mode();
                if opts.stats {
                    let memory = (
                        ruthenium_platform::resident_bytes(),
                        renderer.gpu().allocated_bytes(),
                    );
                    print_line(&f, &c, &g, mode, memory);
                }
                if f.samples > 0 {
                    menu.set_fps(f.fps() as f32, f.low_1_percent_fps() as f32);
                    let gpu_share = 100.0 * g.p50_ms / f.p50_ms.max(1e-3);
                    menu.debug_set_stats(f.fps() as f32, gpu_share);
                }
                if overlay_visible && f.samples > 0 {
                    use std::fmt::Write as _;
                    mode_name.clear();
                    let _ = write!(mode_name, "{:?}", mode.unwrap_or_default());
                    renderer.overlay_mut().set_stats(&OverlayStats {
                        fps: f.fps(),
                        low_1: f.low_1_percent_fps(),
                        low_01: f.low_01_percent_fps(),
                        frame_ms: f.p50_ms,
                        cpu_ms: c.p50_ms,
                        gpu_ms: g.p50_ms,
                        p999_over_median: f.p999_ms / f.p50_ms,
                        max_ms: f.max_ms,
                        present: &mode_name,
                        gpu: &gpu_name,
                    });
                }
                interval.clear();
                cpu.clear();
                gpu_times.clear();
            }
            last_report = now;
        }
        if occluded {
            // Covered by other windows: keep presenting (so the compositor can tell us when
            // it is visible again) but only at 10 FPS.
            throttled += u64::from(capturing);
            std::thread::sleep(HIDDEN_FRAME);
            last_present = None;
            last_render = None;
            last_input = None;
        }
    }

    menu.save_at_exit();
    // A route's record, and how it ended.
    let mut failed = false;
    if let Some(c) = &reload_check {
        if !c.done() {
            eprintln!("[ruthenium] the reload check was not run to its end");
        }
        failed |= !c.done() || !c.failures().is_empty();
    }
    let route_run = menu.route().map(RoutePlayer::record);
    if let Some(route) = menu.route() {
        match route.outcome() {
            Some(Ok(())) => {}
            Some(Err(e)) => {
                eprintln!("[ruthenium] the {} route failed: {e}", route.route().name);
                failed = true;
            }
            None => {
                eprintln!(
                    "[ruthenium] the {} route was not played to its end",
                    route.route().name
                );
                failed = true;
            }
        }
        if throttled > 0 {
            eprintln!(
                "[ruthenium] {throttled} frames of the route's capture were held back: the window was hidden or covered"
            );
            failed = true;
        }
    }
    if let (Some(path), Some(record)) = (&opts.route_out, &route_run)
        && let Err(e) = std::fs::write(path, record.to_string())
    {
        eprintln!("[ruthenium] could not write {}: {e}", path.display());
        return Ok(ExitCode::FAILURE);
    }
    let run = telemetry.interval.summary();
    if run.samples > 0 {
        eprintln!(
            "[ruthenium] run: {} frames, {:.1} fps, median {:.3} ms, 1% low {:.1} fps, 0.1% low {:.1} fps, max {:.2} ms; 0.1%/median = {:.2}",
            run.samples,
            run.fps(),
            run.p50_ms,
            run.low_1_percent_fps(),
            run.low_01_percent_fps(),
            run.max_ms,
            run.p999_ms / run.p50_ms
        );
    }
    let counters = *renderer.frames().counters();
    if telemetry.frames > 0 {
        eprintln!("[ruthenium] {}", telemetry.main_thread_line(&counters));
        if (opts.slow_frame_ms.is_some() || opts.slow_frames.is_some())
            && let Some(line) = telemetry.slow_frame_line()
        {
            eprintln!("[ruthenium] {line}");
        }
    }
    if let Some(path) = &opts.frame_log
        && let Err(e) = telemetry.write_log(path)
    {
        eprintln!("[ruthenium] could not write {}: {e}", path.display());
        return Ok(ExitCode::FAILURE);
    }
    if let Some(path) = &opts.slow_frames
        && let Err(e) = telemetry.write_slow_frames(path)
    {
        eprintln!("[ruthenium] could not write {}: {e}", path.display());
        return Ok(ExitCode::FAILURE);
    }
    if let Some(path) = &opts.bench_out {
        startup.first_frame_ms = first_frame.map(|d| d.as_secs_f64() * 1e3);
        startup.text_ready_ms = text_shown.map(|t| (t - started).as_secs_f64() * 1e3);
        let policy = renderer.frames().policy();
        let world = renderer.world_stats().map(|_| {
            let [at_start, at_end] = &capture;
            let session = menu.session_stats().map(|(handoff, dirty)| {
                json!({
                    "input_frames": handoff.frames,
                    "input_queue_high_water": handoff.high_water,
                    "oldest_input_ms": handoff.oldest_age.as_secs_f64() * 1e3,
                    "main_thread_waits": handoff.stalls,
                    "main_thread_wait_ms": handoff.stall_time.as_secs_f64() * 1e3,
                    "longest_wait_ms": handoff.longest_stall.as_secs_f64() * 1e3,
                    "dirty_queue_high_water": dirty.high_water,
                    "dirty_queue_overflows": dirty.overflows,
                    "dirty_keys": dirty.queued,
                    "dirty_keys_coalesced": dirty.coalesced,
                })
            });
            json!({
                "draws": renderer.terrain_draws().name(),
                "occlusion": renderer.terrain_occlusion().name(),
                "culling": if renderer.terrain_culling() { "graph" } else { "frustum" },
                "smooth_lighting": renderer.smooth_lighting(),
                "biome_blend": renderer.biome_blend(),
                "shader": renderer.terrain_shader().name(),
                "fog": renderer.atmosphere_options().fog,
                "chunk_fade_ms": renderer.chunk_fade_ms(),
                "sky": renderer.sky_order().name(),
                "translucent": renderer.translucent(),
                "block_entities": renderer.block_entities(),
                "players": renderer.players(),
                "entity_shadows": renderer.entity_shadows(),
                "gui_glint": renderer.gui_glint_options().gui,
                "gui_book": renderer.gui_book_shown(),
                "table_book": renderer.enchant_book_shown(),
                "camera_overlays": renderer.camera_overlays_shown(),
                "hand": renderer.hand(),
                "block_outline": renderer.block_outline(),
                "view_bobbing": renderer.view_options().bobbing,
                "animations": renderer.animate(),
                "fov_effects": renderer.fov_effects(),
                "light_flicker": renderer.atmosphere_options().flicker,
                "particles": renderer.particles(),
                "mesh_workers": menu.mesh_workers(),
                "envelope_bytes": renderer
                    .world_stats()
                    .map_or(ruthenium_render::terrain::POOL_ENVELOPE, |s| s.envelope_bytes),
                "at_capture_start": at_start,
                "at_capture_end": at_end,
                "at_exit": capture_state(&renderer),
                "latency": renderer.world_latencies().map(|l| json!({
                    "first_mesh": latency_json(&l.first),
                    "server_change": latency_json(&l.changed),
                    "own_change": latency_json(&l.own),
                })),
                "session": session,
            })
        });
        let json = telemetry.bench_json(&RunInfo {
            started_epoch_ms,
            world,
            route_run,
            throttled_frames: throttled,
            gpu_zones: renderer.gpu_zones(),
            gpu_zone_frames: renderer.gpu_zone_frames(),
            scene: match menu.route() {
                Some(r) => r.route().name.as_str(),
                None if opts.empty_window => "empty",
                None => "menu",
            },
            caps: renderer.gpu().caps(),
            transfer_queue: renderer.gpu().transfer_family().is_some(),
            policy,
            frames_ahead: opts
                .frames_ahead
                .unwrap_or_else(|| frames_ahead(policy, vrr_capped)),
            overlap: renderer.frames().overlap(),
            acquire_wait: &acquire_wait,
            fps_cap: period.map(|p| 1.0 / p.as_secs_f64()),
            vrr_cap_active: vrr_capped,
            present_timing_active: renderer.frames().present_timing_active(),
            anti_lag_active: renderer.frames().anti_lag_available(),
            quality_tier: active_quality_tier.key(),
            display_timing: renderer.frames().display_timing(),
            swapchain: renderer.frames().swapchain_info(),
            window_points: window.size(),
            window_pixels: window.pixel_size(),
            startup,
            counters,
            memory: renderer.gpu().memory_report(),
            frame_data_peak_bytes: renderer.frame_data_peak_bytes(),
            textures: renderer.texture_stats(),
            pipeline_cache: renderer.pipeline_cache(),
        });
        if let Err(e) = std::fs::write(path, json) {
            eprintln!("[ruthenium] could not write {}: {e}", path.display());
            return Ok(ExitCode::FAILURE);
        }
    }
    if let Some((c, deferred, transferred)) = renderer.upload_check() {
        eprintln!(
            "[ruthenium] upload check: {} chunks ({:.1} MiB) compared, {} mismatched; ready after {:.2} frames on average; {} texture read-backs ({} rectangles written, {} destroyed before arriving), {} mismatched, {} late; {} retries when full, {} deferred transfer submits, {} images on the transfer queue",
            c.chunks,
            c.bytes as f64 / f64::from(1 << 20),
            c.mismatches,
            c.mean_latency_frames(),
            c.textures,
            c.texture_rects,
            c.orphans,
            c.texture_mismatches,
            c.late_textures,
            c.retries,
            deferred,
            transferred
        );
        if c.texture_mismatches > 0 {
            let kind = |x: usize, w: usize| {
                format!(
                    "{} ({} wrong)",
                    c.rect_kinds[x][w], c.wrong_rect_kinds[x][w]
                )
            };
            eprintln!(
                "[ruthenium] upload check, rectangles by x and width: even and even {}, even and odd {}, odd and even {}, odd and odd {}; {} wrong texels outside their round's rectangles",
                kind(1, 1),
                kind(1, 0),
                kind(0, 1),
                kind(0, 0),
                c.wrong_texels_elsewhere
            );
        }
        failed |= c.mismatches > 0
            || c.chunks == 0
            || c.texture_mismatches > 0
            || c.late_textures > 0
            || c.textures == 0;
    }
    if let Some((c, ring, pool, limit_hits)) = renderer.stream_check() {
        eprintln!(
            "{}",
            crate::telemetry::stream_check_lines(&c, &ring, &pool, limit_hits)
        );
        match c.missing() {
            Some(what) => eprintln!("[ruthenium] streaming check: the run did not get to {what}"),
            None if limit_hits == 0 => {
                eprintln!("[ruthenium] streaming check: no reservation was ever refused")
            }
            None => {}
        }
        failed |= !c.passed() || limit_hits == 0;
    }
    let table = renderer.texture_stats();
    eprintln!(
        "[ruthenium] texture table: at most {} of {} slots taken ({} live, {} being freed){}",
        table.peak_taken,
        table.capacity,
        table.peak_live,
        table.peak_retiring,
        match table.refused {
            0 => String::new(),
            n => format!("; {n} creations refused when full"),
        }
    );
    if table.peak_taken * 2 >= table.capacity {
        eprintln!(
            "[ruthenium] its textures at the end, by what made them: {}",
            renderer.texture_census()
        );
    }
    if let Some(c) = renderer.table_check() {
        eprintln!(
            "[ruthenium] texture table check ({} slots, {} sets): {} grids, {} slots compared, {} wrong; {} textures created, table full {} times{}, {} reloads, {} creations deferred while slots were freed, {} stuck",
            table.capacity,
            renderer.gpu().caps().texture_table.name(),
            c.grids,
            c.slots,
            c.mismatches,
            c.created,
            c.exhausted,
            if c.capped {
                " (larger than the check fills)"
            } else {
                ""
            },
            c.reloads,
            c.deferred,
            c.stuck
        );
        failed |= !c.passed();
    }
    if let Some(c) = renderer.colour_check() {
        eprintln!(
            "[ruthenium] colour check ({:?}): grey and a swatch blended over it read back {} times off screen and {} times from the window, {} wrong{}",
            renderer
                .frames()
                .swapchain_info()
                .map(|s| s.format)
                .unwrap_or_default(),
            c.offscreen,
            c.window,
            c.mismatches,
            match c.window_unreadable {
                0 => String::new(),
                n => format!("; the window could not be read in {n} frames"),
            }
        );
        failed |= !c.passed();
    }
    if let Some(s) = renderer.world_stats() {
        for line in crate::ingame::terrain_lines(&s).lines() {
            eprintln!("[ruthenium] {line}");
        }
    }
    if let Some(s) = renderer.hud_cache_stats().filter(|s| s.frames > 0) {
        let share = |n: u64| 100.0 * n as f64 / s.frames as f64;
        let reasons: Vec<String> = (s.reasons().iter())
            .map(|(why, n)| format!("{why} {:.1}%", share(*n)))
            .collect();
        eprintln!(
            "[ruthenium] HUD: kept from the frame before in {:.1}% of {} frames; laid out for: {}",
            share(s.kept),
            s.frames,
            if reasons.is_empty() {
                "nothing".to_owned()
            } else {
                reasons.join(", ")
            }
        );
    }
    if let Some(c) = renderer.terrain_check() {
        eprintln!(
            "[ruthenium] terrain check: {} frames of {} rectangles compared, {} wrong",
            c.compared, c.probes, c.mismatches
        );
        failed |= !c.passed();
    }
    if let Some(c) = renderer.sky_check() {
        eprintln!(
            "[ruthenium] sky check: {} frames of {} squares compared, {} wrong",
            c.compared, c.probes, c.mismatches
        );
        failed |= !c.passed();
    }
    if let Some(c) = renderer.post_check() {
        eprintln!(
            "[ruthenium] post effects check: {} passes compared ({} kinds), {} wrong",
            c.compared, c.passes, c.mismatches
        );
        failed |= !c.passed();
    }
    if opts.exercise_swapchain {
        let fallbacks = renderer.glass_fallbacks();
        eprintln!(
            "[ruthenium] swapchain exercise: {} created, {} destroyed while running, at most {} waiting at once; {} captures read back, {} of a swapchain's first frame; {} frames drew glass without its backdrop",
            counters.swapchains,
            counters.swapchains_destroyed,
            counters.retired_peak,
            captures.0,
            captures.1,
            fallbacks
        );
        // Each replaced swapchain must go while the client runs, and the backdrop must be
        // there in a swapchain's first frame.
        // (With --exercise-textures the table is full on purpose, and a backdrop remade
        // for a new size waits for a slot like any other texture.)
        failed |= (fallbacks > 0 && !opts.exercise_textures)
            || captures.0 == 0
            || counters.swapchains_destroyed + 8 < counters.swapchains;
    }
    let validation = ruthenium_gpu::validation_messages();
    if validation > 0 {
        eprintln!("[ruthenium] {validation} Vulkan validation message(s)");
        failed = true;
    }
    if wrongly_hidden > 0 {
        eprintln!(
            "[ruthenium] the occlusion probe found sections left out that were in view, {wrongly_hidden} time(s)"
        );
        failed = true;
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// What a route waits for and records of the terrain: whether everything loaded has
/// its mesh on the GPU, and the numbers of the moment.
fn terrain_state(renderer: &Renderer) -> Terrain {
    let Some(s) = renderer.world_stats() else {
        return Terrain {
            pending: Some("the world's models and textures are still being prepared".into()),
            mark: Value::Null,
        };
    };
    let pending = if !renderer.world_ready() {
        Some(
            "the block atlas, the light map or the quad indices are on their way to the GPU".into(),
        )
    } else if s.dirty + s.jobs_out + s.pending > 0 {
        Some(format!(
            "sections are still being built: {} wait for a mesh, {} are with a worker, {} on their way to the GPU",
            s.dirty, s.jobs_out, s.pending
        ))
    } else if s.graph_behind {
        Some("what the new meshes let the camera see is still being worked out".into())
    } else {
        None
    };
    Terrain {
        pending,
        mark: terrain_json(&s),
    }
}

/// The terrain's numbers of the moment.
fn terrain_json(s: &ruthenium_render::WorldStats) -> Value {
    json!({
        "sections": s.sections,
        "meshed": s.meshed,
        "dirty": s.dirty,
        "jobs_out": s.jobs_out,
        "pending": s.pending,
        "jobs": s.tracker.jobs,
        "own_change_jobs": s.tracker.urgent_jobs,
        "stale_results": s.tracker.stale,
        "jobs_by_cause": ruthenium_render::terrain::CAUSES
            .iter()
            .zip(s.tracker.causes)
            .map(|(name, n)| ((*name).to_owned(), json!(n)))
            .collect::<serde_json::Map<String, Value>>(),
        "rescans": s.tracker.rescans,
        "installed": s.installed,
        "installed_quads": s.installed_quads,
        "installed_bytes": s.installed_bytes,
        "mesh_micros": s.mesh_micros,
        "slowest_mesh_micros": s.slowest_mesh_micros,
        "slowest_install_ms": s.slowest_install_ms,
        "translucent_quads": s.translucent_quads,
        "translucent_sorts": s.sorts,
        "translucent_quads_drawn": s.translucent_drawn,
        "translucent_sections_drawn": s.translucent_sections,
        "occluding": s.occluding,
        "occluded_sections": s.occluded,
        "occluded_quads": s.occluded_quads,
        "block_entities_drawn": s.block_entities.drawn,
        "players_drawn": s.block_entities.players,
        "capes_bent": s.block_entities.flexible_capes,
        "cape_bend_degrees": s.block_entities.cape_curve_degrees,
        "names_drawn": s.block_entities.names,
        "shadow_pieces": s.block_entities.shadows,
        "block_entity_parts": s.block_entities.parts,
        "hand_parts": s.block_entities.hand_parts,
        "sign_texts": s.block_entities.texts,
        "sign_glyphs": s.block_entities.glyphs,
        "block_entity_draws": s.block_entities.draws,
        "block_entity_parts_overflowed": s.block_entities.overflowed,
        "animated_sprites": s.animated_sprites,
        "animation_ticks": s.animation_ticks,
        "animation_writes": s.animation_writes,
        "animation_bytes": s.animation_bytes,
        "animation_waits": s.animation_waits,
        "slowest_animation_micros": s.slowest_animation_micros,
        "out_of_range": s.out_of_range,
        "meshes_dropped": s.dropped,
        "sections_overflowed": s.overflowed,
        "mesh_bytes": s.mesh_bytes,
        "culling": s.culling,
        "reached": s.reached,
        "hidden_meshes": s.hidden,
        "graph_updates": s.graph_updates,
        "graph_walks": s.graph_walks,
        "graph_micros": s.graph_micros,
        "slowest_graph_micros": s.slowest_graph_micros,
        "tested": s.tested,
        "visible": s.visible,
        "quads": s.quads,
        "draws": s.draws,
        "calls": s.calls,
        "binds": s.binds,
        "pool": {
            "pages": s.pool.pages,
            "reserved_bytes": s.pool.reserved_bytes,
            "payload_bytes": s.pool.payload_bytes,
            "retiring_bytes": s.pool.retiring_bytes,
            "alignment_waste": s.pool.alignment_waste,
            "free_bytes": s.pool.free_bytes,
            "largest_free": s.pool.largest_free,
            "live": s.pool.live,
            "retiring": s.pool.retiring,
            "failures": s.pool.failures,
            "failures_with_space": s.pool.failures_with_space,
            "peak_reserved_bytes": s.pool.peak_reserved_bytes,
            "peak_payload_bytes": s.pool.peak_payload_bytes,
            "pages_added": s.pool.pages_added,
            "pages_released": s.pool.pages_released,
        },
    })
}

/// The terrain and the upload ring as they stand: taken when a route's capture begins
/// and ends, so that what happened in between is the difference.
fn capture_state(renderer: &Renderer) -> Value {
    let u = renderer.upload_stats();
    json!({
        "terrain": renderer.world_stats().map(|s| terrain_json(&s)),
        "block_marks": renderer.mark_stats().map(|s| json!({
            "outline_edges": s.lines, "cracked_blocks": s.cracked, "crack_quads": s.cracks
        })),
        "uploads": {
            "render_memcpy_bytes": u.render_memcpy_bytes,
            "worker_write_bytes": u.worker_write_bytes,
            "gpu_copies": u.gpu_copies,
            "gpu_copy_bytes": u.gpu_copy_bytes,
            "ring_occupied": u.ring_occupied,
            "ring_peak": u.ring_peak,
            "oldest_wait": u.oldest_wait,
            "oldest_reservation_wait": u.oldest_reservation_wait,
            "copy_submissions": u.copy_submissions,
            "deferred": u.deferred,
            "budget_refusals": u.budget_refusals,
            "reservations": u.reservations,
            "reservations_refused": u.reservations_refused,
            "reservations_peak": u.reservations_peak,
            "worker_bytes_peak": u.worker_bytes_peak,
        },
        "memory": {
            "gpu_only": renderer.gpu().memory_report().gpu_only,
            "upload": renderer.gpu().memory_report().upload,
            "dynamic": renderer.gpu().memory_report().dynamic,
        },
    })
}

fn latency_json(l: &ruthenium_render::LatencySummary) -> Value {
    json!({
        "samples": l.samples,
        "p50_ms": l.p50_ms,
        "p99_ms": l.p99_ms,
        "max_ms": l.max_ms,
        "p50_frames": l.p50_frames,
        "p99_frames": l.p99_frames,
        "max_frames": l.max_frames,
    })
}

fn print_line(
    frame: &Summary,
    cpu: &Summary,
    gpu: &Summary,
    mode: Option<ruthenium_gpu::vk::PresentModeKHR>,
    (resident, gpu_allocated): (Option<u64>, u64),
) {
    eprintln!(
        "[stats] {:7.1} fps | frame p50 {:6.3} ms, 1% low {:7.1}, 0.1% low {:7.1} | cpu p50 {:.3} ms | gpu p50 {:.3} ms | {:?} | memory {} MiB, graphics {} MiB",
        frame.fps(),
        frame.p50_ms,
        frame.low_1_percent_fps(),
        frame.low_01_percent_fps(),
        cpu.p50_ms,
        gpu.p50_ms,
        mode.unwrap_or_default(),
        resident.map_or_else(|| "?".to_owned(), |b| (b >> 20).to_string()),
        gpu_allocated >> 20,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_and_the_frame_stats_follow_their_keys() {
        let mut settings = SettingsFile::transient();
        settings
            .settings
            .keys
            .set(Binding::DebugOverlay, Key::Keyboard(66));
        let mut m = Menu::new(None, crate::account::Accounts::disabled(), settings);
        assert_eq!(global(&m, Key::Keyboard(68)), Some(Binding::Fullscreen));
        assert_eq!(global(&m, Key::Keyboard(66)), Some(Binding::DebugOverlay));
        assert_eq!(global(&m, Key::Keyboard(60)), None, "F3 is free now");
        assert_eq!(global(&m, Key::Mouse(1)), None);
        // While a row awaits a key the debug screen's is the row's; fullscreen is not.
        let key_row = crate::settings::rows_of(&crate::settings::GAME)
            .iter()
            .position(|r| *r == crate::settings::Row::Key(Binding::Forward));
        m.open_settings_named((1600, 900), key_row);
        m.capture_focused();
        assert!(m.capturing());
        assert_eq!(global(&m, Key::Keyboard(66)), None);
        assert_eq!(global(&m, Key::Keyboard(68)), Some(Binding::Fullscreen));
    }

    /// The fullscreen key works everywhere but within 20 ms of a key bound on the
    /// Controls page (`KeyboardHandler.keyPress`, `lastKeySelection`), whether that key
    /// came in an earlier frame or earlier in the same batch of events.
    #[test]
    fn fullscreen_waits_20_ms_after_a_key_is_bound() {
        struct NoClipboard;
        impl crate::menu::Clipboard for NoClipboard {
            fn get(&self) -> Option<String> {
                None
            }
            fn set(&self, _: &str) {}
        }
        let mut m = Menu::new(
            None,
            crate::account::Accounts::disabled(),
            SettingsFile::transient(),
        );
        let f11 = 68;
        let now = Instant::now();
        assert!(fullscreen_key(&m, f11, now, None));
        assert!(!fullscreen_key(&m, 4, now, None));
        // A key earlier in the batch that a row takes.
        assert!(!fullscreen_key(
            &m,
            f11,
            now,
            Some(Duration::from_millis(19))
        ));
        assert!(fullscreen_key(
            &m,
            f11,
            now,
            Some(Duration::from_millis(20))
        ));
        let key_row = crate::settings::rows_of(&crate::settings::GAME)
            .iter()
            .position(|r| *r == crate::settings::Row::Key(Binding::Jump));
        m.open_settings_named((1600, 900), key_row);
        m.capture_focused();
        // Awaiting a key, it still toggles fullscreen (the row never hears it).
        assert!(fullscreen_key(&m, f11, Instant::now(), None));
        m.key(4, true, false, false, false, &NoClipboard);
        assert!(!m.capturing());
        assert_eq!(m.binds().get(Binding::Jump), Key::Keyboard(4));
        // Just after, it goes to the page; later it works again.
        assert!(!fullscreen_key(&m, f11, Instant::now(), None));
        assert!(fullscreen_key(
            &m,
            f11,
            Instant::now() + Duration::from_millis(20),
            None
        ));
    }

    #[test]
    fn an_acquire_may_wait_two_pacing_intervals() {
        let t = Instant::now();
        let after = |limiter: Option<f64>, hz: Option<f32>| {
            let d = pace_deadline(t, limiter.map(Duration::from_secs_f64), hz) - t;
            (d.as_secs_f64() * 1e3).round() as u32
        };
        // The display's interval, twice; 60 Hz when it is unknown.
        assert_eq!(after(None, Some(60.0)), 33);
        assert_eq!(after(None, None), 33);
        // A limiter slower than the display counts instead; a faster one doesn't, as with
        // VSync an acquire still takes up to a refresh.
        assert_eq!(after(Some(1.0 / 30.0), Some(60.0)), 67);
        assert_eq!(after(Some(1.0 / 240.0), Some(60.0)), 33);
        // Never less than the floor, nor more than the longest an acquire may block.
        assert_eq!(after(None, Some(240.0)), 8);
        assert_eq!(after(None, Some(500.0)), 8);
        assert_eq!(after(Some(1.0), Some(60.0)), 100);
    }

    #[test]
    fn vrr_auto_cap_stays_below_refresh_and_respects_policies() {
        // 60 Hz -> ~58.2 FPS, 120 Hz -> ~116.5 FPS, 144 Hz -> ~139.0 FPS, 240 Hz -> ~226.4 FPS.
        let fps = |hz: f64| 1.0 / vrr_cap_period(Duration::from_secs_f64(1.0 / hz)).as_secs_f64();
        assert!((fps(60.0) - 58.25).abs() < 0.1);
        assert!((fps(120.0) - 116.5).abs() < 0.1);
        assert!((fps(144.0) - 139.0).abs() < 0.1);
        assert!((fps(240.0) - 226.4).abs() < 0.2);
        assert!((fps(360.0) - 330.3).abs() < 0.2);

        let vrr_240 = Some(DisplayTiming::from_raw(4_166_667, u64::MAX));
        let fixed_240 = Some(DisplayTiming::from_raw(4_166_667, 4_166_667));

        // Auto + VSync + VRR display -> caps just below 240 Hz and uses frames_ahead = 0.
        let (p, capped) = effective_frame_period(
            None,
            None,
            PresentPolicy::VSync,
            VrrCapMode::Auto,
            true,
            vrr_240,
            Some(240.0),
        );
        assert!(capped);
        assert!((1.0 / p.unwrap().as_secs_f64() - 226.4).abs() < 0.2);
        assert_eq!(frames_ahead(PresentPolicy::VSync, true), 0);
        assert_eq!(frames_ahead(PresentPolicy::VSync, false), 1);

        // Auto + NoVSync stays uncapped even on a VRR display (benchmarks stay uncapped).
        let (p, capped) = effective_frame_period(
            None,
            None,
            PresentPolicy::NoVSync,
            VrrCapMode::Auto,
            true,
            vrr_240,
            Some(240.0),
        );
        assert_eq!((p, capped), (None, false));

        // Auto + fixed-refresh display -> does not cap.
        let (p, capped) = effective_frame_period(
            None,
            None,
            PresentPolicy::VSync,
            VrrCapMode::Auto,
            true,
            fixed_240,
            Some(240.0),
        );
        assert_eq!((p, capped), (None, false));

        // Lower user cap wins over VRR cap.
        let (p, capped) = effective_frame_period(
            None,
            Some(120),
            PresentPolicy::VSync,
            VrrCapMode::Auto,
            true,
            vrr_240,
            Some(240.0),
        );
        assert!(!capped);
        assert!((1.0 / p.unwrap().as_secs_f64() - 120.0).abs() < 0.01);

        // Explicit --vrr-cap on forces VRR cap even on fixed display using window refresh rate.
        let (p, capped) = effective_frame_period(
            None,
            None,
            PresentPolicy::NoVSync,
            VrrCapMode::On,
            false,
            None,
            Some(144.0),
        );
        assert!(capped);
        assert!((1.0 / p.unwrap().as_secs_f64() - 139.0).abs() < 0.2);

        // Explicit --vrr-cap off disables it even on VRR display.
        let (p, capped) = effective_frame_period(
            None,
            None,
            PresentPolicy::VSync,
            VrrCapMode::Off,
            true,
            vrr_240,
            Some(240.0),
        );
        assert_eq!((p, capped), (None, false));
    }

    /// Whatever ends the main loop, an error or a panic, what the player had set is saved.
    #[test]
    fn a_main_loop_that_ends_badly_saves_the_settings() {
        for breaks in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let path = SettingsFile::path_in(tmp.path());
            let menu = Menu::new(
                None,
                crate::account::Accounts::disabled(),
                SettingsFile::load(path.clone()),
            );
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut menu = SavedAtExit(menu);
                menu.update_game_options(|g| g.render_distance = 7);
                assert!(!breaks, "broken on purpose");
                Err::<(), _>("the device is lost")
            }));
            assert_eq!(ended.is_err(), breaks);
            let saved = SettingsFile::load(path).settings;
            assert_eq!(saved.game.render_distance, 7);
        }
    }

    #[test]
    fn quality_tier_resolution_respects_bench_parity_and_cli() {
        // Normal gameplay (kept = true) uses detected tier under Auto.
        assert_eq!(
            resolve_quality_tier(QualityPreset::Auto, None, QualityTier::Low, true),
            QualityTier::Low
        );
        assert_eq!(
            resolve_quality_tier(QualityPreset::Auto, None, QualityTier::High, true),
            QualityTier::High
        );
        // Benchmarks/screenshots (kept = false) stay on Balanced under Auto unless overridden.
        assert_eq!(
            resolve_quality_tier(QualityPreset::Auto, None, QualityTier::Low, false),
            QualityTier::Balanced
        );
        // Explicit --quality-tier auto uses detected tier even in bench mode.
        assert_eq!(
            resolve_quality_tier(
                QualityPreset::Auto,
                Some(QualityPreset::Auto),
                QualityTier::Low,
                false
            ),
            QualityTier::Low
        );
        // Explicit preset or CLI overrides detected tier.
        assert_eq!(
            resolve_quality_tier(QualityPreset::High, None, QualityTier::Low, true),
            QualityTier::High
        );
        assert_eq!(
            resolve_quality_tier(
                QualityPreset::High,
                Some(QualityPreset::Low),
                QualityTier::High,
                true
            ),
            QualityTier::Low
        );
        // CLI parsing.
        let opts = Options::parse(&["--quality-tier".into(), "low".into()]).unwrap();
        assert_eq!(opts.quality_tier, Some(QualityPreset::Low));
        assert!(Options::parse(&["--quality-tier".into(), "ultra".into()]).is_err());
    }
}
