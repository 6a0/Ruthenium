//! Llama spit and shulker bullets (`LlamaSpitRenderer`, `ShulkerBulletRenderer`): the game's
//! own small models, turned as the entity is. A bullet also tumbles by its age, in full
//! block light, inside a larger see-through copy of itself.

use ruthenium_javamath::mth;

use super::entities::DEGREES;
use super::*;
use crate::block_entity::model::Moved;

/// Their pictures, below `textures/entity` (loaded when first drawn, as the mobs' are).
pub(super) const SPIT_TEXTURE: &str = "llama/llama_spit";
pub(super) const BULLET_TEXTURE: &str = "shulker/spark";
/// The colour of a bullet's larger copy (ShulkerBulletRenderer.java:45): white, a seventh
/// seen.
const BULLET_GLOW: u32 = 0x26FF_FFFF;

/// Where llama spit turned so (y, x) is drawn (`LlamaSpitRenderer.submit`).
pub(super) fn spit_at(base: Affine, (y, x): (f32, f32)) -> Affine {
    base.translate([0.0, 0.15, 0.0])
        .rotate_y((y - 90.0) * DEGREES)
        .rotate_z(x * DEGREES)
}

/// Where a shulker bullet so many ticks old is drawn (`ShulkerBulletRenderer.submit`): it
/// tumbles about all three axes.
pub(super) fn bullet_at(base: Affine, age: f32) -> Affine {
    let (slow, fast) = (f64::from(age * 0.1), f64::from(age * 0.15));
    base.translate([0.0, 0.15, 0.0])
        .rotate_y(mth::sin(slow) * 180.0 * DEGREES)
        .rotate_x(mth::cos(slow) * 180.0 * DEGREES)
        .rotate_z(mth::sin(fast) * 360.0 * DEGREES)
        .scale([-0.5, -0.5, 0.5])
}

/// Where its larger copy is drawn: half as large again.
pub(super) fn bullet_glow_at(at: Affine) -> Affine {
    at.scale([1.5; 3])
}

/// Moves a part of a shulker bullet's model (`ShulkerBulletModel.setupAnim`): all of it
/// turned as the entity is (y, x).
pub(super) fn bullet_part(name: &str, m: &mut Moved, (y, x): (f32, f32)) -> bool {
    if name == "main" {
        m.rotation[0] = x * DEGREES;
        m.rotation[1] = y * DEGREES;
    }
    true
}

impl BlockEntityRenderer {
    /// Llama spit, turned so (y, x) (`entityCutout`).
    pub(super) fn add_llama_spit(
        &mut self,
        base: Affine,
        turned: (f32, f32),
        light: u32,
        textures: &TextureTable,
    ) {
        let Some(texture) = self.mob_texture(SPIT_TEXTURE, textures) else {
            return;
        };
        self.add_model(
            Model::LlamaSpit,
            spit_at(base, turned),
            (CUTOUT, texture, WHITE, Glint::None),
            light,
            |_, _| true,
        );
    }

    /// A shulker bullet so many ticks old, turned so (y, x): its model (`entityCutout`),
    /// then the larger copy (`entityTranslucent`, sorted with what is seen through).
    pub(super) fn add_shulker_bullet(
        &mut self,
        base: Affine,
        age: f32,
        turned: (f32, f32),
        light: u32,
        textures: &TextureTable,
    ) {
        let Some(texture) = self.mob_texture(BULLET_TEXTURE, textures) else {
            return;
        };
        let at = bullet_at(base, age);
        self.add_model(
            Model::ShulkerBullet,
            at,
            (CUTOUT, texture, WHITE, Glint::None),
            light,
            |name, m| bullet_part(name, m, turned),
        );
        self.add_model(
            Model::ShulkerBullet,
            bullet_glow_at(at),
            (SKIN_SORTED, texture, BULLET_GLOW, Glint::None),
            light,
            |name, m| bullet_part(name, m, turned),
        );
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ruthenium_prepare::exporters::ModelPart as LayerPart;

    use super::super::entities::tests::close;
    use super::super::spit_bullet_golden as golden;
    use super::*;

    /// The models with the parts the game's tool listed (the others empty).
    fn models() -> ModelSet {
        fn build(model: &str, path: &str) -> LayerPart {
            let rest = |p: &&(&str, &str, [f32; 9])| p.0 == model;
            let (_, _, n) = golden::REST
                .iter()
                .filter(rest)
                .find(|p| p.1 == path)
                .expect("the part is listed");
            let children = golden::REST
                .iter()
                .filter(rest)
                .filter(|p| {
                    p.1.strip_prefix(path)
                        .and_then(|below| below.strip_prefix('/'))
                        .is_some_and(|name| !name.contains('/'))
                })
                .map(|p| {
                    let name = p.1.rsplit('/').next().unwrap_or_default();
                    (name.to_owned(), build(model, p.1))
                })
                .collect();
            LayerPart {
                position: [n[0], n[1], n[2]],
                rotation: [n[3], n[4], n[5]],
                scale: [n[6], n[7], n[8]],
                faces: Vec::new(),
                children,
            }
        }
        let empty = LayerPart {
            position: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            faces: Vec::new(),
            children: Vec::new(),
        };
        let mut layers = BTreeMap::new();
        for m in Model::ALL {
            layers.insert(m.layer().to_owned(), empty.clone());
        }
        for (layer, path, _) in golden::REST {
            if path.is_empty() {
                assert!(layers.contains_key(*layer), "{layer} is a model here");
                layers.insert((*layer).to_owned(), build(layer, ""));
            }
        }
        ModelSet::new(&layers.into_iter().collect()).unwrap()
    }

    fn parts_are(
        set: &ModelSet,
        model: Model,
        at: Affine,
        want: golden::Parts,
        what: &str,
        mut moves: impl FnMut(&str, &mut Moved),
    ) {
        assert!(!want.is_empty(), "{what}");
        for (path, rows) in want {
            let name = path.rsplit('/').next().unwrap_or_default();
            let part = set
                .part_transform(model, name, &mut moves)
                .unwrap_or_else(|| panic!("{what}: no part {name}"));
            close(at.then_inner(part), rows, &format!("{what} {path}"));
        }
    }

    #[test]
    fn spit_and_bullets_are_posed_as_the_games() {
        let set = models();
        let i = Affine::IDENTITY;
        for (n, ([y, x], want)) in golden::SPITS.iter().enumerate() {
            parts_are(
                &set,
                Model::LlamaSpit,
                spit_at(i, (*y, *x)),
                want,
                &format!("spit {n}"),
                |_, _| {},
            );
        }
        for (n, ([age, y, x], own, glow)) in golden::BULLETS.iter().enumerate() {
            let at = bullet_at(i, *age);
            let moves = |name: &str, m: &mut Moved| {
                bullet_part(name, m, (*y, *x));
            };
            parts_are(
                &set,
                Model::ShulkerBullet,
                at,
                own,
                &format!("bullet {n}"),
                moves,
            );
            parts_are(
                &set,
                Model::ShulkerBullet,
                bullet_glow_at(at),
                glow,
                &format!("bullet {n}, its copy"),
                moves,
            );
        }
        assert_eq!(BULLET_GLOW, golden::BULLET_GLOW);
    }
}
