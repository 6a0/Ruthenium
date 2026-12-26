# Building and running

For what the first run does with the game's files, see [game-files.md](game-files.md).

## What you need

| | |
|---|---|
| Everywhere | Rust 1.100 or newer (`rustup`) |
| Windows, macOS | CMake: SDL3 is built from source and linked statically |
| Linux | The SDL3 and ALSA development packages (Fedora `SDL3-devel alsa-lib-devel`, Debian and Ubuntu `libsdl3-dev libasound2-dev`) |
| To prepare the game | JDK 25, to compile the [exporter bundle](#the-exporter-bundle) |

On a Linux without an SDL3 package (Ubuntu 24.04, for one), build SDL3 from source with `--features ruthenium/sdl-static`. That needs CMake and the X11 and Wayland development headers; `.github/workflows/ci.yml` has the list CI installs on Ubuntu.

The window and input use SDL3. Rendering uses Vulkan 1.2 with dynamic rendering and synchronization2 (both in 1.3); on macOS, Vulkan runs on Metal through MoltenVK. Sound goes out through ALSA on Linux (PipeWire and PulseAudio take it through their ALSA plugins).

Building needs no game files, no shader compiler and no Vulkan SDK: the per-version tables and the compiled shaders are committed.

## Build, test, run

```sh
cargo build
cargo test --workspace
cargo run -p ruthenium              # add --release to play
cargo run -p ruthenium -- --help    # every option and command
```

With no command, `ruthenium` opens the game window. If the game's files aren't prepared yet, the first-run setup signs you in and prepares them, which needs the exporter bundle below.

Some options that help while developing:

| | |
|---|---|
| `--stats` | print frame-time statistics every second (Frame Stats in the options shows them in the window) |
| `--no-vsync`, `--fps-cap 240` | uncapped, or with the frame limiter |
| `--gpu <name>` | prefer a GPU whose name contains `<name>` |
| `--data-dir <folder>` | a data folder other than the per-user one (accounts, servers, settings) |
| `--validation` | the Vulkan validation layer (see [below](#validation-and-profiling)) |

## The exporter bundle

Entity models, block shapes and similar data are defined in the game's code, not its files. Ruthenium reads them on your machine from your own install, with original Java classes in `tools/java/exporters` ([reference-policy.md](reference-policy.md)). A development build looks for the compiled bundle in `target/java/`:

```sh
cargo xtask fetch-compile-deps   # the official client jar and its libraries, pinned by SHA-1, into cache/
cargo xtask exporters            # compile target/java/ruthenium-exporters.jar (JDK 25)
```

The jar is compile-time input only, kept in the git-ignored `cache/`. A local `reference/26.3` copy is used instead when there is one.

## Cargo features

All are features of the `ruthenium` crate (`--features ruthenium/<name>`).

| Feature | What it does |
|---|---|
| `sdl-static` | Build SDL3 from source and link it statically (always on for Windows and macOS) |
| `tracy` | Stream CPU and GPU zones to the Tracy profiler |
| `dev-offline` | Development only: join offline-mode servers on this machine or the local network without an account. CI checks that no release build has it |
| `bundled-exporters` | Carry the exporter bundle inside the executable (build the bundle first) |
| `bundled-licences` | Carry the licences of everything in the build, for `ruthenium licences` (run `cargo xtask licences` first) |
| `self-install` | The build players download: it carries the bundle and the licences, installs itself when started with no arguments (with an app menu entry and, if asked, a desktop shortcut) and updates itself. `ruthenium uninstall` removes it again |

## Shaders

Shaders are GLSL in `crates/ruthenium-shaders/glsl`, compiled to SPIR-V that is committed. After editing one, run:

```sh
cargo xtask shaders
```

It uses the `glslc` of a pinned Vulkan SDK release. On Linux x86-64 that is downloaded once into `cache/`; elsewhere, install that SDK and pass `--glslc <path>`. CI fails if the committed SPIR-V differs from what that compiler produces (`cargo xtask shaders --check`).

## Generated tables

The per-version tables in `crates/ruthenium-data` (packet ids, registries, block states, entity-data serializer ids) are generated and committed. To regenerate them, run `cargo xtask codegen`. It needs JDK 25 and the official client jar, and runs Mojang's data generator from that jar.

## Validation and profiling

Debug builds turn on the Vulkan validation layer if it is installed (Fedora `vulkan-validation-layers`, Debian and Ubuntu `vulkan-validationlayers`). `--validation` asks for it in any build, and `RUTHENIUM_VALIDATION=1` makes it required.

To profile, build with `--features ruthenium/tracy` and connect the [Tracy](https://github.com/wolfpld/tracy) profiler, version **0.14.0** (it must match the Tracy client Ruthenium links). It shows CPU zones on every thread and GPU zones from timestamp queries on the graphics queue. `TRACY_NO_EXIT=1` keeps the process alive at exit until the profiler has all its data.

## macOS

`cargo xtask bundle`, after `cargo xtask exporters` and `cargo xtask licences`, builds `target/bundle/Ruthenium.app` with a pinned MoltenVK inside (downloaded once into `cache/`, checked by SHA-256), so the app needs no Vulkan SDK. It is signed ad hoc; `--sign "Developer ID Application: …"` signs it with that identity and the hardened runtime instead. Releases carry a universal build for Apple silicon and Intel ([releasing.md](releasing.md)).

## Before you push

CI runs these on every change ([CONTRIBUTING.md](../CONTRIBUTING.md) has the rules behind them):

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --workspace
cargo xtask check-content     # no Mojang content in the tree
cargo xtask shaders --check   # after touching a shader
cargo xtask fixtures          # the renderer's own checks, one short run each (needs a display)
```

## Measuring

```sh
cargo xtask bench ab     # compare HEAD with the working tree (release builds, A B B A)
cargo xtask bench menu   # what the window and menus cost
```

Two more tools run the vanilla 26.3 client from your own install, in offline developer mode, in singleplayer or on a local server the tool starts itself. Your account is never used.

```sh
cargo xtask trace                           # record golden traces of scripted scenarios
cargo xtask bench setup                     # create the benchmark world, then:
cargo xtask bench run                       # frame times, memory and launch time on OpenGL and Vulkan
cargo xtask bench run --gpu intel           # on a hybrid laptop: pin the game to one GPU
cargo xtask bench dedicated --accept-eula   # the world scenes on a local dedicated server
```

They load Fabric Loader and Ruthenium's own small development mods (`tools/java/`). They need JDK 25 to compile the mods, and a desktop session, since a game window opens. `bench dedicated` also needs the 26.3 `server.jar`. See [golden-traces.md](golden-traces.md) and [baseline.md](baseline.md); `cargo xtask` with no task lists every option.
