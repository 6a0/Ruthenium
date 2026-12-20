//! A small pack that has a little of everything the client loads, its bytes changed at
//! random (fixed seeds) a few thousand times: inside its files, and in the zip itself.
//! Everything the client loads from it is loaded; nothing may panic, and every case ends.

use ruthenium_assets::atlas::{self, AtlasOptions};
use ruthenium_assets::{BlockModels, Font, Id, Resources};

mod seed_pack;
use seed_pack::{files, load_everything, zip};

fn open(bytes: &[u8], dir: &std::path::Path, case: u64) -> Option<Resources> {
    seed_pack::open_at(bytes, &dir.join(format!("{case}.zip")))
}

/// The 64-bit LCG the golden generators use.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n.max(1)
    }
}

/// Changes a few bytes, inserts or cuts some, or writes a number a reader might trust.
fn mutate(bytes: &mut Vec<u8>, rng: &mut Lcg) {
    for _ in 0..1 + rng.next(4) {
        if bytes.is_empty() {
            bytes.push(0);
        }
        let at = rng.next(bytes.len() as u64) as usize;
        match rng.next(6) {
            0 => bytes[at] = rng.next(256) as u8,
            1 => bytes[at] ^= 1 << rng.next(8),
            2 => {
                let n =
                    [0u32, 1, 0x7FFF_FFFF, 0xFFFF_FFFF, 0x8000_0000, 65535][rng.next(6) as usize];
                let end = (at + 4).min(bytes.len());
                bytes[at..end].copy_from_slice(&n.to_le_bytes()[..end - at]);
            }
            3 => bytes.truncate(at),
            4 => {
                let digit = b"0123456789-e.[{\"]}"[rng.next(18) as usize];
                bytes.insert(at, digit);
            }
            _ => {
                let len = rng.next(16) as usize;
                let end = (at + len).min(bytes.len());
                bytes.drain(at..end);
            }
        }
    }
}

#[test]
fn the_pack_itself_loads() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let res = open(&zip(&files()), dir, 0).expect("the pack opens");
    let opts = AtlasOptions::default();
    let blocks = atlas::build(&res, atlas::atlas_def("blocks").unwrap(), &opts).unwrap();
    assert!(blocks.warnings.is_empty(), "{:?}", blocks.warnings);
    for s in [
        "block/stone",
        "block/lava",
        "block/cut",
        "block/stone_red",
        "entity/x",
    ] {
        assert!(blocks.sprite(&Id::minecraft(s).unwrap()).is_some(), "{s}");
    }
    let font = Font::load(&res, &Id::minecraft("default").unwrap());
    assert!(font.warnings.is_empty(), "{:?}", font.warnings);
    assert!(font.has('A') && font.has('E') && font.has('x'));
    let models = BlockModels::bake(&res, &blocks);
    assert!(models.warnings.is_empty(), "{:?}", models.warnings);
    load_everything(&res);
}

/// Cases per test; each changes the pack's files or its zip. A case takes some 15 ms
/// unoptimised.
const CASES: u64 = if cfg!(debug_assertions) { 1000 } else { 4000 };

#[test]
fn files_changed_at_random_load_without_a_panic() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let base = files();
    let mut rng = Lcg(0x5EED_F11E);
    for case in 0..CASES {
        let mut f = base.clone();
        for _ in 0..1 + rng.next(3) {
            let i = rng.next(f.len() as u64) as usize;
            mutate(&mut f[i].1, &mut rng);
        }
        if let Some(res) = open(&zip(&f), dir, case) {
            load_everything(&res);
        }
    }
}

#[test]
fn zips_changed_at_random_load_without_a_panic() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let base = zip(&files());
    let mut rng = Lcg(0x0123_4567_89AB);
    let mut opened = 0;
    for case in 0..CASES {
        let mut z = base.clone();
        // Mostly the directory and the end record, where the numbers are.
        let tail = rng.next(2) == 0;
        if tail {
            let from = z.len() - z.len() / 8;
            let mut end = z.split_off(from);
            mutate(&mut end, &mut rng);
            z.extend(end);
        } else {
            mutate(&mut z, &mut rng);
        }
        if let Some(res) = open(&z, dir, case) {
            opened += 1;
            load_everything(&res);
        }
    }
    // Most changes leave a pack that opens, with some of its files broken.
    assert!(opened > CASES / 10, "{opened}");
}
