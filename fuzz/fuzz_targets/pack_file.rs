//! The input's first byte chooses a file of the seed pack, the rest replaces it.
#![no_main]

use libfuzzer_sys::fuzz_target;
use ruthenium_fuzz::{files, init, load, seed_pack};

fn seeds() -> Vec<Vec<u8>> {
    files()
        .iter()
        .enumerate()
        .map(|(i, (_, bytes))| [&[i as u8][..], bytes].concat())
        .collect()
}

fuzz_target!(init: init(seeds), |data: &[u8]| {
    let Some((&which, contents)) = data.split_first() else {
        return;
    };
    let mut pack = files().to_vec();
    let i = usize::from(which) % pack.len();
    pack[i].1 = contents.to_vec();
    load(&seed_pack::zip_stored(&pack));
});
