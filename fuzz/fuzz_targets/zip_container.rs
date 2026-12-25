//! The input is the pack's file.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ruthenium_fuzz::{files, init, load, seed_pack};

/// The whole seed pack, and smaller packs of its smaller files: what is changed most
/// often should be the zip's own numbers, not a picture's bytes.
fn seeds() -> Vec<Vec<u8>> {
    let small = |most: usize| -> Vec<(String, Vec<u8>)> {
        files()
            .iter()
            .filter(|(_, bytes)| bytes.len() <= most)
            .cloned()
            .collect()
    };
    vec![
        seed_pack::zip(files()),
        seed_pack::zip(&small(1024)),
        seed_pack::zip(&small(200)),
        seed_pack::zip(&files()[..1]),
    ]
}

fuzz_target!(init: init(seeds), |data: &[u8]| {
    load(data);
});
