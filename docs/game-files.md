# Game files

Ruthenium ships none of Minecraft's files. It uses the ones on your machine, or gets them from Mojang, and checks every one.

## Where they come from

- **A launcher you already use.** Ruthenium looks in the folders of the official launcher, Prism, MultiMC, Modrinth App, ATLauncher and GDLauncher for Minecraft 26.3: the client jar, its libraries, the asset index and the asset files. Install and play 26.3 once in your launcher and they are there.
- **Mojang, when no launcher has them.** The same files are downloaded from Mojang's own servers, as launchers do, only after you have signed in with an account that owns the game.

Either way a file is accepted only if its hash is the official one. The client jar must have the SHA-1 of the 26.3 release, and every library and asset file is checked the same way. The asset index is checked entry by entry, except for the translations: Mojang republishes those after a release, so each is checked only against the hash its own index names.

Verified files are hard-linked (or copied) into Ruthenium's data folder. Ruthenium reads the game's files and Java runtimes in a launcher's folder, and nothing else there: see [PRIVACY.md](../PRIVACY.md).

## Preparing

The first-run setup does all of this in the window. From a terminal:

```sh
cargo run -p ruthenium -- locate    # list the launcher folders searched
cargo run -p ruthenium -- prepare   # import the files, then run the two Java steps
```

`prepare` runs only what is out of date. Pass `--from <folder>` for a launcher folder that isn't found automatically.

The two Java steps read what the game defines in code, on your machine and from your own copy:

1. **Mojang's data generator**, run from the client jar.
2. **Ruthenium's exporters**: original Java classes that read data such as entity sizes and models from the game. A release build carries them. A development build needs them compiled first: see [building.md](building.md#the-exporter-bundle).

They run on a Java already on your machine (one a launcher installed, `JAVA_HOME`, or `java` on the `PATH`), or else on Mojang's Java runtime for the version, downloaded for the purpose. `--java <java>` names one. What they write stays in the data folder and is never redistributed.

## Looking at the result

```sh
cargo run -p ruthenium -- assets --dump <folder>
```

`assets` builds the game's sprite atlases from the imported files, read in place, and `--dump` writes them out as PNGs. Add `--pack <zip or folder>` for resource packs.

The atlas tests in `crates/ruthenium-assets/tests/vanilla.rs` run against your import when `RUTHENIUM_GAME_DIR` points at it.
