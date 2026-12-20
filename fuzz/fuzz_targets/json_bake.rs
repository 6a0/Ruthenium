//! The input is records with a NUL between them; a record's first byte chooses a JSON file
//! of the seed pack (`json_selector`), the rest replaces it.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ruthenium_fuzz::{files, init, json_files, json_selected, json_selector, load, seed_pack};

/// Each JSON file alone, and the files of each kind together.
fn seeds() -> Vec<Vec<u8>> {
    let record = |n: usize| -> Vec<u8> {
        let (_, bytes) = &files()[json_files()[n]];
        [&[json_selector(n)][..], bytes].concat()
    };
    let mut seeds: Vec<Vec<u8>> = (0..json_files().len()).map(record).collect();
    for kind in [
        "/models/",
        "/blockstates/",
        "/font/",
        "/atlases/",
        ".mcmeta",
    ] {
        let together: Vec<Vec<u8>> = (0..json_files().len())
            .filter(|&n| files()[json_files()[n]].0.contains(kind))
            .map(record)
            .collect();
        seeds.push(together.join(&0));
    }
    seeds
}

fuzz_target!(init: init(seeds), |data: &[u8]| {
    let mut pack = files().to_vec();
    for record in data.split(|&b| b == 0) {
        if let Some((&selector, contents)) = record.split_first() {
            pack[json_selected(selector)].1 = contents.to_vec();
        }
    }
    load(&seed_pack::zip_stored(&pack));
});
