//! Block entities drawn from models (chests, shulker boxes, skulls, banners and the
//! enchanting table's book), the text on signs, players, and the player's own hands.

pub(crate) mod activation;
pub mod affine;
pub(crate) mod animation;
pub(crate) mod avatar;
pub mod book;
pub(crate) mod cape;
pub mod equipment;
pub(crate) mod hand;
pub mod model;
pub(crate) mod nametag;
pub mod place;
pub mod renderer;
pub(crate) mod shadow;
pub(crate) mod sign;
pub mod skins;
pub(crate) mod trims;
pub(crate) mod tumble;

/// Non-cryptographic FxHash-style hasher for per-frame internal lookup maps.
#[derive(Default)]
pub(super) struct BatchHasher(u64);

impl std::hash::Hasher for BatchHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rest) = bytes.as_chunks::<8>();
        for chunk in chunks {
            self.write_u64(u64::from_ne_bytes(*chunk));
        }
        if !rest.is_empty() {
            let mut tail = 0u64;
            for (i, &b) in rest.iter().enumerate() {
                tail |= u64::from(b) << (i * 8);
            }
            self.write_u64(tail ^ (rest.len() as u64));
        }
    }

    #[inline]
    fn write_u32(&mut self, v: u32) {
        self.write_u64(u64::from(v));
    }

    #[inline]
    fn write_i32(&mut self, v: i32) {
        self.write_u64(v as u32 as u64);
    }

    #[inline]
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }

    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

pub(super) type FastMap<K, V> =
    std::collections::HashMap<K, V, std::hash::BuildHasherDefault<BatchHasher>>;

#[cfg(test)]
mod golden;
#[cfg(test)]
mod player_golden;
#[cfg(test)]
mod sign_golden;

#[cfg(test)]
mod tests {
    use super::model::{Model, ModelSet, Pose};
    use super::place::{Kind, chest_half, transform};

    /// Every state's posed corners against the game's own, which `BlockEntityGolden`
    /// writes. They are the game's geometry, so neither file is ever committed: run with
    /// `RUTHENIUM_MODEL_LAYERS` (the export) and `RUTHENIUM_CORNERS` set.
    #[test]
    #[ignore = "needs the game's own models"]
    fn corners_are_the_games() {
        let read = |var: &str| std::fs::read(std::env::var(var).expect(var)).unwrap();
        let layers =
            ruthenium_prepare::exporters::read_model_layers(&read("RUTHENIUM_MODEL_LAYERS"))
                .unwrap();
        let set = ModelSet::new(&layers).unwrap();
        let bytes = read("RUTHENIUM_CORNERS");
        let words = bytes.as_chunks::<4>().0;
        let (mut at, mut compared, mut worst) = (0, 0u64, 0f32);
        while at < words.len() {
            let state = u32::from_le_bytes(words[at]);
            let p = f32::from_le_bytes(words[at + 1]);
            let count = u32::from_le_bytes(words[at + 2]) as usize;
            let want = &words[at + 3..at + 3 + count];
            at += 3 + count;
            let kind = Kind::of(state).expect("a kind for every state the game has one for");
            let models = match kind {
                Kind::Chest(_) => vec![(chest_half(state).0, Pose::Chest(p))],
                Kind::Shulker(_) => vec![(Model::Shulker, Pose::Shulker(p))],
                Kind::Skull { skull, .. } => vec![(Model::Skull(skull), Pose::Skull(p))],
                // Its text has no model; the book is `book.rs`'s, the ends `portal.rs`'s,
                // and the layers by name `special_blocks.rs`'s.
                Kind::Sign { .. }
                | Kind::EnchantingTable
                | Kind::EndPortal
                | Kind::EndGateway
                | Kind::Bell
                | Kind::Conduit
                | Kind::DecoratedPot
                | Kind::CopperGolemStatue(_) => {
                    continue;
                }
                Kind::Banner { wall: false, .. } => vec![
                    (Model::StandingBanner, Pose::Rest),
                    (Model::StandingFlag, Pose::Flag(p)),
                ],
                Kind::Banner { wall: true, .. } => vec![
                    (Model::WallBanner, Pose::Rest),
                    (Model::WallFlag, Pose::Flag(p)),
                ],
            };
            let outer = transform(kind, state);
            let mut got = Vec::new();
            for (model, pose) in models {
                let mut parts = Vec::new();
                set.draw(model, pose, &mut parts);
                for part in parts {
                    let t = outer.then_inner(part.transform);
                    let first = part.first_quad as usize;
                    for face in &set.quads()[first..first + part.quads as usize] {
                        for c in face.corners {
                            got.extend(t.point([c[0] / 16.0, c[1] / 16.0, c[2] / 16.0]));
                        }
                    }
                }
            }
            assert_eq!(got.len(), want.len(), "state {state}, pose {p}");
            for (g, w) in got.iter().zip(want) {
                worst = worst.max((g - f32::from_le_bytes(*w)).abs());
                compared += 1;
            }
            assert!(worst < 1e-5, "state {state}, pose {p}: off by {worst}");
        }
        assert!(compared > 0);
        eprintln!("{compared} coordinates, the worst off by {worst}");
    }
}
