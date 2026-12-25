<p align="center">
  <img src="branding/ruthenium.svg" alt="Ruthenium" width="144">
</p>

<h1 align="center">Ruthenium</h1>

<p align="center">
  An open-source PvP client for Minecraft: Java Edition, written in Rust with a Vulkan renderer.
</p>

<p align="center">
  <a href="https://discord.gg/3sZxN3GC6F"><b>Discord</b></a> ·
  <a href="#status">Status</a> ·
  <a href="docs/building.md">Building</a> ·
  <a href="docs/server-policy.md">Server owners</a> ·
  <a href="PRIVACY.md">Privacy</a>
</p>

<p align="center">
  <b>NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.</b>
</p>

> [!NOTE]
> Ruthenium is heavily AI-assisted: most of its code is written with AI tools, under the maintainer's direction. It is also pre-alpha, so expect bugs, and please [report them](#community).

## What it is

Ruthenium is a client of its own for ordinary Minecraft servers (currently version 26.3), not a mod of the Java game. It is aimed at PvP players and built around three goals:

- **Smooth frames.** Consistent frame pacing and strong 1% and 0.1% lows, on weak hardware as well as strong.
- **Vanilla behaviour.** Ticks, physics and outgoing packets match the vanilla client, checked against traces recorded from it, so servers and anticheats see a normal client.
- **Fair-play features only.** No cheats, and nothing that gives information or control vanilla doesn't: no minimap, radar, reach display or freelook. Servers can turn off the optional modules they don't want.

## Status

**Pre-alpha.** There are releases for Windows and Linux: [try it](#trying-it). As of December 2026 it can:

- sign in with Microsoft, and set itself up from the Minecraft you already have installed (or download the game's files from Mojang);
- join Minecraft 26.3 servers: move, fight, build, chat, and use the inventory and containers;
- draw the world, with its terrain, players, mobs, items, particles, weather, clouds and sky, and play its sounds;
- show the game's HUD and screens, behind menus of its own;
- load resource packs, a server's and your own;
- add about forty optional modules (FPS, Ping, Keystrokes, Armour Status, Potion Effects, Zoom and more), placed with a HUD editor;
- install and update itself on Windows and Linux.

Not there yet:

- **A signed macOS app.** Releases after 0.0.3 have a macOS build, which macOS asks you to allow once.
- **The whole game.** The less common screens, mobs and blocks are still being filled in.
- **Other versions.** Only 26.3 servers.

Ruthenium only joins servers. It has no singleplayer.

## Trying it

You need:

- Windows or Linux on x86-64, or macOS 11 or newer (releases after 0.0.3, or from source), and on Windows and Linux a GPU whose driver has Vulkan 1.3, or 1.2 with dynamic rendering and synchronization2 (NVIDIA's Kepler cards, whose last driver is 470, don't);
- a Microsoft account that owns Minecraft: Java Edition.

[Download the latest release](https://github.com/6a0/Ruthenium/releases/latest) and open it: its page says how on each system. It installs itself for your user and keeps itself up to date.

### From source

You also need Rust 1.100 or newer and JDK 25, plus CMake on Windows and macOS, or the SDL3 and ALSA development packages on Linux.

```sh
git clone https://github.com/6a0/Ruthenium.git
cd Ruthenium
cargo xtask fetch-compile-deps     # the official client jar, to compile the exporters against
cargo xtask exporters              # Ruthenium's data exporters
cargo run --release -p ruthenium
```

Either way, the first run asks you to sign in and brings in the game's files. [docs/building.md](docs/building.md) has the details for each platform, the options and the development tools.

## Mojang's content and accounts

- **No Mojang files are shipped.** Ruthenium uses the copy of the game a launcher has already installed, checked by hash, or downloads the same files from Mojang's own servers after you sign in with an account that owns the game. This repository holds no Minecraft textures, sounds, models, shaders, language files or decompiled code, and CI enforces that. See [docs/game-files.md](docs/game-files.md).
- **A genuine Minecraft account is required.** You sign in with Microsoft through Ruthenium's own registered application. Release builds have no offline or cracked mode.
- **Accounts stay on your device.** Tokens are kept in the operating system's credential store. There is no Ruthenium account, no Ruthenium server and no telemetry. See [PRIVACY.md](PRIVACY.md).
- **Mojang's server blocklist is respected,** as it is in vanilla.

The project follows the [Minecraft EULA](https://www.minecraft.net/eula) and [Usage Guidelines](https://www.minecraft.net/usage-guidelines).

## For server owners

Ruthenium sends the client brand `ruthenium`. A server can turn off the modules that give a small edge (Zoom, Fullbright, the Hit Indicator and others) with one plugin message: see [docs/server-policy.md](docs/server-policy.md).

## Community

- **Discord:** [discord.gg/3sZxN3GC6F](https://discord.gg/3sZxN3GC6F), for questions, bug reports and suggestions.
- **Bugs and ideas** are also welcome as [GitHub issues](https://github.com/6a0/Ruthenium/issues).
- **Security issues** are reported privately: see [SECURITY.md](SECURITY.md).
- **Contributing:** see [CONTRIBUTING.md](CONTRIBUTING.md). Commits need a DCO sign-off.

Ruthenium is published by **6a0**. Contact: [sixazero@outlook.com](mailto:sixazero@outlook.com).

## Documentation

| | |
|---|---|
| [docs/building.md](docs/building.md) | Building, running, and the development tools |
| [docs/game-files.md](docs/game-files.md) | How the game's files are found, checked and prepared |
| [docs/server-policy.md](docs/server-policy.md) | For servers: turning modules off |
| [docs/reference-policy.md](docs/reference-policy.md) | How vanilla's behaviour is studied without copying its code |
| [docs/golden-traces.md](docs/golden-traces.md) | The recorded traces of the vanilla client that behaviour is checked against |
| [docs/baseline.md](docs/baseline.md), [world-baseline.md](docs/world-baseline.md), [menu-baseline.md](docs/menu-baseline.md) | Measurements: vanilla, Ruthenium's world renderer, and its window and menus |
| [docs/releasing.md](docs/releasing.md) | How a release is made and signed |
| [docs/dependencies.md](docs/dependencies.md) | How crates and actions are pinned, checked and updated |

## Licence

The application is licensed under [GPL-3.0-or-later](LICENSE). Standalone libraries (for example `ruthenium-javamath`) are licensed MIT OR Apache-2.0, as stated in each crate.

The menus use [Nunito](https://github.com/googlefonts/nunito) by The Nunito Project Authors, bundled under the SIL Open Font License 1.1 (see [crates/ruthenium-ui/fonts](crates/ruthenium-ui/fonts)). `ruthenium licences` prints the licences of all the libraries in a release.

Minecraft is a trademark of Mojang Synergies AB. Ruthenium is not affiliated with or endorsed by Mojang or Microsoft.
