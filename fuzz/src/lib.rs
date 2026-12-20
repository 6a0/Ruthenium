//! Fuzz targets for what reads a server's resource pack: every byte of one is hostile
//! (`ruthenium_assets::limits`). Each target opens its pack as a server's is opened
//! (`Pack::open_untrusted` under `Limits::untrusted`) and loads everything the client
//! loads from it; a panic, a sum past its type, a read out of bounds, a case that never
//! ends or one that takes more memory than the limits allow is a finding.
//!
//! - `zip_container`: the input is the pack's file itself (the zip directory, the entries'
//!   headers, deflate).
//! - `pack_file`: one file of the seed pack is replaced by the input, in a sound zip (PNG
//!   pictures, sprite metadata, the font's inner zip, JSON).
//! - `json_bake`: several of the seed pack's JSON files are replaced at once (models and
//!   the block states, items and fonts that refer to them), so what one file says of
//!   another changes together. Give it the dictionary.
//! - `sounds_json`: the input is a pack's `sounds.json`; its events are loaded and chosen
//!   from. The dictionary helps here too.
//! - `ogg_decode`: the input is a sound file, decoded whole and as a stream. The decoder
//!   (Symphonia) panics on some broken files, and the client's loader lets such a panic
//!   cost that one sound; so does this target ([`tolerate_panics`]), which leaves it the
//!   cases that never end or take too much memory. Its seeds are the smallest sounds of
//!   the imported game, when `RUTHENIUM_GAME_DIR` names it (`<data>/game`); they are the
//!   game's files and stay in the corpus folder, which is not committed.
//!
//! They need a nightly toolchain and cargo-fuzz (`rustup toolchain install nightly`,
//! `cargo install cargo-fuzz`). From the repository's folder:
//!
//! ```text
//! cargo +nightly fuzz run -s none zip_container --target-dir target/fuzz -- -max_total_time=600
//! cargo +nightly fuzz run -s none pack_file --target-dir target/fuzz -- -max_total_time=600
//! cargo +nightly fuzz run -s none json_bake --target-dir target/fuzz -- -dict=fuzz/json.dict -max_total_time=600
//! cargo +nightly fuzz run -s none sounds_json --target-dir target/fuzz -- -dict=fuzz/json.dict -max_total_time=600
//! RUTHENIUM_GAME_DIR=~/.local/share/ruthenium/game cargo +nightly fuzz run -s none ogg_decode --target-dir target/fuzz -- -max_total_time=600
//! ```
//!
//! `-s none` leaves out the address sanitizer, which cargo-fuzz adds unless told not to:
//! the readers are safe Rust but for the file's map, so it finds little here and makes
//! every input take three times as long. `-fork=8` runs eight at once. An empty corpus folder is given the seed pack's files
//! first ([`init`]). A finding is kept in `fuzz/artifacts/<target>/`; `cargo +nightly fuzz
//! run <target> <file>` runs it again, and it is worth a test in
//! `crates/ruthenium-assets/tests/hostile.rs` with its fix.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[path = "../../crates/ruthenium-assets/tests/seed_pack/mod.rs"]
pub mod seed_pack;

/// Before the first input: one worker thread, so that a run takes the same path through
/// the code each time (`-fork` is what runs inputs side by side), and the seeds into a
/// corpus folder that has nothing yet.
pub fn init(seeds: fn() -> Vec<Vec<u8>>) {
    if std::env::var_os("RAYON_NUM_THREADS").is_none() {
        // SAFETY: called from LLVMFuzzerInitialize, before this process has any other
        // thread that could read the environment.
        unsafe { std::env::set_var("RAYON_NUM_THREADS", "1") };
    }
    ruthenium_assets::workers::prepare();
    // libFuzzer's arguments: its options start with '-', the first other one is the
    // corpus folder it reads next.
    let Some(corpus) = std::env::args()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .map(PathBuf::from)
    else {
        return;
    };
    // With -fork, each job is this program again with a folder of libFuzzer's own making,
    // empty at first: the seeds reach it from the first process.
    let a_jobs_own = corpus
        .components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with("libFuzzerTemp"));
    let empty = std::fs::read_dir(&corpus).is_ok_and(|mut d| d.next().is_none());
    if a_jobs_own || !empty {
        return;
    }
    for (i, seed) in seeds().iter().enumerate() {
        let path = corpus.join(format!("seed-{i:02}"));
        if let Err(e) = std::fs::write(&path, seed) {
            eprintln!("{}: {e}", path.display());
        }
    }
}

/// Lets a panic unwind to whoever catches it instead of ending the run: libFuzzer's hook,
/// set before a target's own `init`, ends the process at the first panic. For a target
/// whose code under test is run by the client inside `catch_unwind`.
pub fn tolerate_panics() {
    std::panic::set_hook(Box::new(|_| {}));
}

/// The `count` smallest sound files of the imported game in `RUTHENIUM_GAME_DIR`, read
/// from its asset objects by the index; none when it is not set or cannot be read.
pub fn game_sounds(count: usize) -> Vec<Vec<u8>> {
    let Some(dir) = std::env::var_os("RUTHENIUM_GAME_DIR").map(PathBuf::from) else {
        eprintln!("RUTHENIUM_GAME_DIR is not set: no sound files to start from");
        return Vec::new();
    };
    let index = std::fs::read(dir.join("assets/indexes/34.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let Some(objects) = index.as_ref().and_then(|i| i["objects"].as_object()) else {
        eprintln!("{}: no asset index", dir.display());
        return Vec::new();
    };
    let mut sounds: Vec<(u64, &str)> = objects
        .iter()
        .filter(|(name, _)| name.starts_with("minecraft/sounds/") && name.ends_with(".ogg"))
        .filter_map(|(_, o)| Some((o["size"].as_u64()?, o["hash"].as_str()?)))
        .filter(|(_, hash)| hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .collect();
    sounds.sort_unstable();
    sounds
        .iter()
        .take(count)
        .filter_map(|(_, hash)| {
            std::fs::read(dir.join("assets/objects").join(&hash[..2]).join(hash)).ok()
        })
        .collect()
}

/// Gives every Ogg page of `bytes` the checksum its bytes have (polynomial 0x04C11DB7,
/// not reflected, over the page with its checksum zeroed). A changed byte otherwise ends
/// at the reader's checksum test and never reaches the decoder; whoever makes a hostile
/// file gives it right checksums. Pages are followed from the start while they fit.
pub fn fix_ogg_checksums(bytes: &mut [u8]) {
    let mut at = 0;
    while let Some(header) = bytes.get(at..at + 27) {
        if &header[..4] != b"OggS" {
            break;
        }
        let segments = usize::from(header[26]);
        let Some(table) = bytes.get(at + 27..at + 27 + segments) else {
            break;
        };
        let len = 27 + segments + table.iter().map(|&s| usize::from(s)).sum::<usize>();
        let Some(page) = bytes.get_mut(at..at + len) else {
            break;
        };
        page[22..26].fill(0);
        let mut crc = 0u32;
        for &b in page.iter() {
            crc ^= u32::from(b) << 24;
            for _ in 0..8 {
                crc = if crc & 0x8000_0000 != 0 {
                    crc << 1 ^ 0x04C1_1DB7
                } else {
                    crc << 1
                };
            }
        }
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        at += len;
    }
}

/// Where this process writes the pack of the input it is on.
fn pack_path() -> &'static Path {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        std::env::temp_dir().join(format!("ruthenium-fuzz-{}.zip", std::process::id()))
    })
}

/// Opens `zip` as a server's pack and loads everything the client loads from it.
pub fn load(zip: &[u8]) {
    if let Some(res) = seed_pack::open_at(zip, pack_path()) {
        seed_pack::load_everything(&res);
    }
}

/// The seed pack's files, once.
pub fn files() -> &'static [(String, Vec<u8>)] {
    static FILES: OnceLock<Vec<(String, Vec<u8>)>> = OnceLock::new();
    FILES.get_or_init(seed_pack::files)
}

/// Which of [`files`] are JSON (`.mcmeta` files too).
pub fn json_files() -> &'static [usize] {
    static JSON: OnceLock<Vec<usize>> = OnceLock::new();
    JSON.get_or_init(|| {
        files()
            .iter()
            .enumerate()
            .filter(|(_, (name, _))| name.ends_with(".json") || name.ends_with(".mcmeta"))
            .map(|(i, _)| i)
            .collect()
    })
}

/// What a record of `json_bake`'s input begins with to replace the `n`th JSON file: a
/// letter, so that an input stays text.
pub fn json_selector(n: usize) -> u8 {
    b'A' + n as u8
}

/// The JSON file a record that begins with `selector` replaces (an index into [`files`]).
pub fn json_selected(selector: u8) -> usize {
    let json = json_files();
    json[usize::from(selector.wrapping_sub(b'A')) % json.len()]
}
