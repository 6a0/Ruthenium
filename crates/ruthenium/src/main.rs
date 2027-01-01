//! Ruthenium: composition root.

#![forbid(unsafe_code)]
// The run summaries are large `json!` literals.
#![recursion_limit = "256"]

mod account;
mod assets_cmd;
mod auth_cmd;
mod cannot_draw;
mod client;
mod connect_cmd;
mod controls;
mod crash;
mod game_files;
mod ingame;
mod input_script;
mod install;
mod join;
mod language;
mod licences;
mod local_packs;
mod menu;
mod prepare_cmd;
mod reload_check;
mod resource_reload;
mod route;
mod servers;
mod settings;
mod skins;
mod sound;
mod telemetry;
#[cfg(test)]
mod test_zip;
mod tooltip_keys;
mod update;
mod vanilla_options;

use std::process::ExitCode;
use std::time::Instant;

/// Printed by `ruthenium version` and at start-up, and for the first-run and About screens
/// (Minecraft Usage Guidelines). Not on the title screen: no launcher puts it there.
pub const DISCLAIMER: &str =
    "NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.";

const USAGE: &str = "\
usage: ruthenium [command]

With no command, opens the game window. Options:
  --vsync | --no-vsync   VSync on or off (tearing, else mailbox) for this run
  --tearing <on|off>     without VSync: show a frame the moment it is done (on), or
                         whole frames only (mailbox, else FIFO), for this run
  --fullscreen <on|off>  fullscreen on the window's display, or a window, for this run
  --render-distance <chunks>
                         the Render Distance setting (2 to 32) for this run
  --fps-cap <fps>        frame limiter (sleep, then spin, to exact deadlines) for
                         this run, until Max Frame Rate changes
  --vrr-cap <auto|on|off>
                         VRR auto-cap just below refresh rate (default auto: on under
                         VSync when a VRR display is detected)
  --present-timing <on|off>
                         use VK_EXT_present_timing when supported (default on)
  --present-backend <auto|comp|dxgi|vulkan>
                         Windows presentation path: auto (on Intel GPUs in a window
                         DXGI flip-discard, else Win11 Composition; otherwise Vulkan
                         WSI), dxgi, comp, or vulkan (other platforms always use vulkan)
  --anti-lag <on|off>    use VK_AMD_anti_lag when supported (default on)
  --quality-tier <auto|low|balanced|high>
                         graphics quality tier for this run (default: saved preset,
                         auto detects from GPU)
  --gpu <name>           prefer a GPU whose name contains <name> (or RUTHENIUM_GPU)
  --validation | --no-validation
                         Vulkan validation layer (default: on in debug builds if
                         installed; RUTHENIUM_VALIDATION=1 requires it)
  --stats                print frame-time statistics every second
  --overlay              start with the frame-stats overlay shown (F3 toggles it)
  --bench-out <file>     write a JSON summary of the run at exit (cargo xtask bench);
                         runs on the default settings
  --frame-log <file>     write a CSV line per frame at exit: its number, when input
                         was sampled, where its main-thread time went, its acquire
                         and its GPU time
  --frame-parts <on|off> keep the world's time by what it was spent on, on the
                         render thread and (by timestamps around its draws) on
                         the GPU, for the frame log and the run summary
                         (default: off; measuring costs a little of both)
  --occlusion-probe <s>  every <s> seconds a frame draws the terrain alone, and how
                         many of the sections drawn its depths hide is printed,
                         with those a frame that leaves sections out
                         (--terrain-occlusion) left out wrongly: the run fails
                         if there were any (development)
  --frames-ahead <0|1>   frames the GPU may still be working on when the next one
                         samples input (default: 0 without VSync, 1 with it)
  --overlap <on|off>     without VSync and no frame ahead: record a frame while the
                         GPU draws the one before, started so late that it is ready
                         as the GPU comes free (default: on; off: start when the
                         GPU is done)
  --handover <after|µs>  how an overlapping frame reaches the GPU: submitted after
                         the frame before has ended, or so many microseconds before
                         its expected end (default: what suits the driver;
                         development)
  --gpu-spin <µs>        how long before the GPU is expected to finish a frame the
                         wait for it stops sleeping and polls (default 250; 0: it
                         sleeps until the GPU is done)
  --empty-window         draw only the background, no menus (benchmarks)
  --quit-after <s>       close after <s> seconds (for benchmarks and tests)
  --acquire-wait <ms|pace>
                         how long a frame waits for a swapchain image before it goes
                         on without presenting: pace (default: until two display or
                         frame-limiter intervals after its input), or <ms> at most
  --swapchain-maintenance <auto|khr|ext|none>
                         use only this swapchain maintenance extension, or none
                         (default auto: KHR, else EXT, else none)
  --exercise-swapchain   resize, toggle VSync, replace the swapchain and capture
                         frames every few frames (development)
  --pretend-srgb-surface <start|recreate>
                         treat the window's surface as offering only sRGB formats,
                         from the start or from the second swapchain (development)
  --exercise-minimize    minimise the window and bring it back every 1.5 s
                         (development; Wayland cannot bring it back)
  --no-pipeline-cache    don't load or save the pipeline cache
  --no-transfer-queue    upload on the graphics queue even if there is a copy queue
  --exercise-uploads     check data pushed through the upload ring every frame
                         (development; a mismatch fails the run)
  --exercise-streaming   stream a texture larger than the upload ring in tiles, with
                         deferred, repeated and cancelled batches, and worker-written
                         blocks through pooled buffer ranges; read everything back
                         (development; a wrong byte or a broken rule fails the run)
  --texture-slots <n>    slots of the texture table to ask the GPU for (default 1024,
                         at least 256; a fixed table at least 96)
  --skin-page-cells <n>  use only the first n of the 64 cells of each page of skins and
                         capes (development: a few skins then take several pages)
  --texture-table <auto|ordinary|update-after-bind|fixed>
                         make the texture table of this kind only (default auto:
                         ordinary, update-after-bind for a larger table, fixed on a GPU
                         without descriptor indexing; fixed on any GPU tests that path)
  --image-copies <auto|split|whole>
                         record each image upload's first column apart from the rest,
                         or as it is (default auto: split on Mesa's driver for Intel
                         GPUs before Broadwell, which copies some wider ones wrongly)
  --hotbar-picture <auto|on|off>
                         show the hotbar's unchanging items from a picture of them, or
                         draw them as models in every frame (default auto: off on
                         Mesa's driver for Intel GPUs before Broadwell, where the
                         picture came out empty)
  --exercise-textures    fill and reload the texture table and read every slot back
                         through the GUI pipeline (development; a wrong slot fails the
                         run)
  --adapter-report <file>
                         write what the GPU reported (limits, optional features, the
                         portability subset, vertex layouts) and what was chosen as JSON
  --exercise-colour      draw a known grey and a translucent swatch over it, off
                         screen and in the window's corner, and read the bytes back
                         (development; an sRGB decode or encode fails the run)
  --exercise-terrain     draw a made-up scene with the terrain pipelines, off screen,
                         and read every pixel back (development; a wrong one fails the
                         run)
  --exercise-sky         draw fogged pieces of sky and cloud faces, off screen, and
                         read every pixel back (development; a wrong one fails the run)
  --exercise-post-effects
                         draw each pass of the post effects' chains over a made-up
                         picture, off screen, and read every pixel back (development;
                         a wrong one fails the run)
  --exercise-reloads     load a world and reload it with vanilla's assets, spoiled so
                         that some loads fail, and back to back on a full upload
                         ring, then quit (development; a texture or vertex range left
                         behind, or a reload put in place in part, never or for good
                         on a full ring, fails the run); runs on a data folder of its
                         own unless --data-dir is given, reading only the game files
  --screenshot <file>    write the window to a PNG, then quit (development); runs
                         on the default settings unless --data-dir is given
  --screenshot-burst <folder>
                         in a world or the first-run setup, write a frame into the
                         folder several times a second, numbered in order
                         (development)
  --screenshot-resize <WxH>
                         with --screenshot: resize the window first, and capture the
                         first frame at the new size
  --data-dir <folder>    Ruthenium's data folder (accounts, servers, settings in
                         config/client.toml); default: the per-user one
  --game-from <folder>   where the first-run setup looks for Minecraft's files: a
                         launcher's folder, instead of the usual ones
  --no-setup             no first-run setup, even if the game files aren't prepared
                         (development)
  --join <address>       join this server at once (development)
  --server-packs <prompt|enabled|disabled>
                         with --join: the server's Server Resource Packs setting, in
                         place of its server list entry's (development)
  --mesh-workers <n>     threads that mesh the world (default: by the machine's size)
  --rejoin-after <s>     with --join: leave after this long and join again (development)
  --rejoin-address <address>
                         with --rejoin-after: join this server the second time (development)
  --rejoins <n>          with --rejoin-after: leave and join again n times, that long
                         apart, logging the resident memory (development; default 1)
  --malloc-defaults      leave glibc's allocator untuned (development, for comparisons)
  --terrain-occlusion <off|on|auto>
                         whether sections hidden behind others are left out, found
                         by drawing their boxes against the depths of what was
                         drawn: never, every frame, or while enough of what is in
                         view is hidden to be worth it (default)
  --terrain-draws <direct|paged|mdi>
                         how the world's sections are drawn: one draw each, nearest
                         first (default); one draw each, a buffer page at a time; or
                         a page's draws in one call that reads them as commands
                         (multi-draw indirect, where the GPU has it)
  --terrain-culling <graph|frustum>
                         what of the world is meshed and drawn: what can be seen
                         from the camera through the sections' open faces (graph, the
                         default), or everything loaded inside the view (frustum)
  --smooth-lighting <on|off>
                         whether corners are lit and darkened by the blocks around
                         them (on, the default) or every face has one light (off)
  --biome-blend <0..7>   over how many columns each way grass, leaves and water take
                         the mean of the biomes' colours (default 2: 5 x 5)
  --terrain-shader <rgss|rgss-reference|nearest|plain>
                         how the terrain's texels are filtered: far ones averaged
                         as vanilla's RGSS does it (rgss, the default; rgss-reference
                         takes every sample the game's shader takes, for the same
                         picture), or all with hard edges (nearest); plain is
                         nearest without fog or fade, to measure those against
  --fog <on|off>         whether the terrain fades into the fog's colour with
                         distance (on, the default)
  --chunk-fade <seconds> how long a section takes to fade in once it has a mesh,
                         0 to 1.5 (default 0.75; 0: it is there at once)
  --sky <late|first|off> when the sky is drawn: after the world's opaque layers,
                         only where they left nothing (late, the default), before
                         the world as vanilla does it (first), or not at all
  --translucent <on|off> whether the world's translucent layer (water, stained glass,
                         ice) is drawn (on, the default); off, to measure it against
  --face-culling <on|off>
                         whether a section's faces that all look away from the camera
                         are left out before the GPU culls them (on, the default; the
                         picture is the same); off, to measure it against
  --block-entities <on|off>
                         whether chests, shulker boxes, skulls and banners are drawn
                         (on, the default); off, to measure it against
  --overlay-fill-each-box
                         the Block Overlay's fill tints each box of a shape alone, the
                         inner faces of stairs too (development: the old way)
  --map-pictures <on|off>
                         whether the maps a GUI shows (the cartography table's) are
                         drawn (on, the default); off, to measure it against
  --players <on|off>     whether other players and mannequins are drawn (on, the
                         default); off, to measure it against
  --entities <on|off>    whether dropped and thrown items, arrows, experience orbs,
                         end crystals, boats, minecarts and the like are drawn (on,
                         the default); off,
                         to measure it against
  --gui-entities <on|off>
                         whether container screens draw the mount beside its
                         inventory and the smithing table's armour stand (on, the
                         default); off, to measure it against
  --entity-shadows <on|off>
                         whether players cast shadows (on, the default)
  --hand <on|off>        whether the player's own hands and what they hold are drawn
                         (on, the default)
  --block-outline <on|off>
                         whether the block the crosshair is on is outlined (on, the
                         default)
  --view-bobbing <on|off>
                         whether the view sways with the player's steps (on, the
                         default), as vanilla's View Bobbing
  --crosshair <on|off>   whether the crosshair is drawn (on, the default)
  --vignette <on|off>    whether the frame's corners darken in the dark (on, the
                         default), as vanilla's Vignette
  --player-list <on|off> whether the player list shows without its key held (off, the
                         default)
  --chat <text>          with --route and --screenshot: type <text> into the chat as
                         the route ends and take the picture a few frames later
                         (development: a command's suggestions beside vanilla's)
  --route-screen <screen>  with --route: have `inventory`, or `chat:<text>` with that
                         text typed, open while the route is measured (development)
  --hud <on|off>         whether the HUD is drawn over the world (on, the default);
                         off, for a picture to hold against another client's without
                         its HUD
  --hud-profile <file>   keep the HUD modules' profile in <file> instead of the data
                         folder's config/profiles/default.toml (development: pictures
                         of the modules and of the HUD editor)
  --animations <on|off>  whether animated textures (water, lava, fire) play (on, the
                         default); off, they show their first frame
  --sound <on|off>       whether there is sound at all (on, the default); off opens no
                         device and decodes nothing
  --sound-wav <file>     write what the mixer makes to a WAV file (32-bit float,
                         stereo, 48 kHz, in real time) instead of playing it
  --font-fallback <on|unifont|off>
                         whether the menus draw what Nunito lacks (small capitals,
                         CJK, symbols) from the system's fonts and then the game's
                         Unifont (on, the default), from Unifont alone (unifont), or
                         leave it out (off), to measure the fonts' loading against
  --glyph-overlaps <on|off>
                         whether the system fonts' glyphs have the parts of their
                         contours that lie inside others cut away before their
                         distance fields are made (on, the default), or are made as
                         they are (off), to measure the cutting's cost against
  --obfuscated <on|still|off>
                         how the menus draw obfuscated text (§k): its characters
                         changing every frame as vanilla's do (on, the default), held
                         on one pick (still), or as plain text (off), to measure its
                         cost against
  --check-packets <on|off>
                         whether every packet sent is checked against vanilla's order
                         and the violations printed (on in development builds, off in
                         release builds)
  --fov-effects <on|off> whether the field of view widens and narrows with speed,
                         flight, bows and fluids (on, the default), as vanilla's FOV
                         Effects at 100% or at 0%
  --chat-hover <on|off>  whether the chat screen looks through its text for the pointer
                         each frame (on, the default): its hover tooltips and clicks
  --dialog-blur <on|off> whether the world is blurred under a server's dialogs by Menu
                         Background Blur (on, the default), as vanilla's screens blur it
  --item-components <on|off>
                         whether a show_item hover's and a dialog's item read the
                         components they name (on, the default), or are their items'
                         own stacks
  --clouds <off|fast|fancy>
                         the clouds, as vanilla's Clouds option (fancy, the default)
  --weather <on|off>     whether rain and snow are drawn (on, the default)
  --weather-time <ticks> scroll rain and snow to that game time, for a picture to hold
                         against another client's
  --cloud-distance <chunks>
                         how far out clouds are drawn, 2 to 128 (128, the default),
                         as vanilla's Cloud Distance
  --cloud-time <ticks>   draw the clouds where they are at that game time, for a
                         picture to hold against another client's
  --tooltip-details <on|off>
                         whether an item's tooltip says more than its name (on, the
                         default), to measure the tooltips' cost against
  --glint-speed <percent>
                         how fast the glint moves, 0 to 100, as vanilla's Glint Speed
                         (the setting's, unless given); at 0 it stands still, and two
                         clients' pictures of it can be held against each other
  --debug-screen <entries>
                         the debug screen (F3) up, with these entries for this run:
                         default, performance, or each one's status
                         (fps=alwaysOn,biome=inOverlay)
  --text-background <percent>
                         Text Background Opacity, 0 to 100, behind all text for this run
                         (Text Background: Everywhere), as the setting would have it
  --gui-glint <on|off>   whether the items a GUI shows (the hotbar, a container's slots,
                         the cursor's stack) have the glint of enchanted things (on,
                         the default), to measure its cost against
  --gui-book <on|off>    whether the enchanting table's screen draws its book (on, the
                         default), to measure its cost against
  --table-book <on|off>  whether enchanting tables draw their books over them in the
                         world (on, the default), to measure their cost against
  --camera-overlays <on|off>
                         whether vanilla's camera overlays are drawn: the spyglass's
                         scope, a carved pumpkin's blur, powder snow's frost, a nether
                         portal's swirl and Nausea's glow (on, the default)
  --particles <on|off>   whether particles are made and drawn (on, the default)
  --local-packs <on|off> whether the packs in the data folder's resourcepacks folder
                         are listed and used (on, the default); off, the resources are
                         vanilla's and a server's
  --packs-screen         open the Resource Packs screen at start-up (screenshots)
  --post-effects <on|off>
                         whether post effects (/posteffect, a spectated creeper's,
                         spider's or enderman's view) and Glowing outlines are drawn
                         (on, the default)
  --outline-regions <on|off>
                         whether the Glowing outline's passes are kept to the parts
                         of the screen its shapes reach (on, the default) or take
                         the whole screen: the picture is the same
  --light-flicker <on|off>
                         whether block light flickers (on, the default); off, two
                         frames of one place and time are the same picture
  --route <file>         with --join: play a route file from cargo xtask bench
                         dedicated once in the world, measure the frames of its
                         capture (for --bench-out, with every frame interval and what
                         the terrain did), and quit when it ends; the run fails unless
                         every tick is the route's. The keyboard and the mouse do
                         nothing in the world meanwhile. With --screenshot, the
                         picture is of the frame after the route's end
  --route-out <file>     write the route's record (positions, chunks, checksums)
  --expect-positions <checksum> | --expect-footprint <checksum>
                         fail unless the route's record ends with these checksums
  --input '<steps>'      once in the world (without --join: once the menus show), press
                         keys and mouse buttons as if by hand
                         (development): steps like key.keyboard.w+@500 (down, 500 ms
                         after the step before), key.mouse.4-@50 (up), hold=ctrl@0 /
                         up=ctrl@50, chords like ctrl+a@50 / ctrl+shift+z@50 /
                         shift+tab@50, type=hello_world@50, move=100,200@50,
                         size=1600x900@50 (resize the window), shot@1000 (the
                         --screenshot); keys go through the key bindings and carry
                         Shift/Ctrl modifier flags
The options above that change a setting override it for the run; it is saved with
them if a setting changes. In the window, F3 toggles the frame-stats overlay and F11
fullscreen (or the keys bound to the debug screen and to fullscreen); Escape always
opens the menu. Key bindings live in config/client.toml's [keys]: an empty [keys]
resets them all, and without one they are imported from vanilla's options.txt again.

commands:
  version
      Print the version and the disclaimer.
  licences
      Print the licences of Ruthenium and of everything in it.
  uninstall [--yes [--delete-data]]
      Remove the installed program and its shortcuts, asking first in a dialog
      (--yes doesn't ask), and if you say so your settings, accounts, screenshots
      and game files too (with --yes, only given --delete-data).
  locate  [--from <folder>]
      List the launcher folders searched for a verified game install.
  prepare [--from <folder>] [--data-dir <folder>] [--java <java>] [--exporters <jar>]
      Import the game files from your launcher into Ruthenium's data folder,
      then run Mojang's data generator and Ruthenium's exporters on them. Runs
      only what is out of date.
  assets  [--data-dir <folder>] [--pack <zip or folder>]... [--mip-levels <0-4>]
          [--dump <folder>]
      Build the sprite atlases from the imported game files and the given
      resource packs (lowest first), print their sizes, and optionally write
      every atlas level as PNG with a sprite index.
  auth login [--device] | list | check [<name>] [--certificates] | logout <name>
      Sign in with a Microsoft account (in the browser, or with a code to enter
      on another device), list the accounts signed in, check one by signing in
      again from its saved sign-in, or sign one out. Saved sign-ins live in the
      system's credential store.
  connect <address> [--seconds <s>] [--data-dir <folder>] [--script '<steps>']
          [--light-out <file>] [--light-against <file>]
          [--route <file> [--route-out <file>] [--expect-positions <checksum>]
           [--expect-footprint <checksum>]] [--sound <on|off>] [--sound-wav <file>]
          [--check-packets <on|off>]
      Join a server without a window, print each step, and disconnect after
      <s> seconds (default 10). Joins as the signed-in account; development
      builds with the dev-offline feature join offline-mode servers on this
      machine or the local network as an offline player. --script plays timed
      input. --sound on plays the session's sounds (off by default here), and
      --sound-wav writes them to a WAV file instead. --light-out writes every
      loaded chunk's light before leaving, and
      --light-against compares it with such a file and fails if a level differs. --route plays a tick-keyed route file from cargo xtask bench
      dedicated instead, leaves when it ends, and fails unless the start, every
      tick and the loaded chunks are what the route and the checksums say.
      --check-packets as for the window.";

fn main() -> ExitCode {
    let started = Instant::now();
    // Before any thread starts (`--malloc-defaults` is the client's development option).
    if !std::env::args().any(|a| a == "--malloc-defaults") {
        ruthenium_platform::tune_allocator();
    }
    crash::install(started);
    install::guard_libraries();
    // Servers on Mojang's list of blocked servers don't resolve, as in the game.
    ruthenium_net::resolve::check_blocked_servers(true);
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("version") => {
            println!("Ruthenium {}", env!("CARGO_PKG_VERSION"));
            println!("{DISCLAIMER}");
            ExitCode::SUCCESS
        }
        Some("licences" | "licenses") => licences::run(),
        Some("locate") => prepare_cmd::locate(&args[1..]),
        Some("prepare") => prepare_cmd::prepare(&args[1..]),
        Some("assets") => assets_cmd::run(&args[1..]),
        Some("auth") => auth_cmd::run(&args[1..]),
        Some("connect") => connect_cmd::run(&args[1..]),
        Some("uninstall") => install::uninstall::run(&args[1..]),
        Some("help" | "--help" | "-h") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        a if a.is_none_or(|a| a.starts_with("--")) => match client::Options::parse(&args) {
            Ok(opts) => {
                println!("Ruthenium {} - {DISCLAIMER}", env!("CARGO_PKG_VERSION"));
                client::run(&opts, started)
            }
            Err(e) => {
                eprintln!("ruthenium: {e}\n\n{USAGE}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}
