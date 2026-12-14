//! The pictures particles are drawn from: the particle atlas (`textures/particle/**`, as
//! `atlases/particles.json` lists it), which of its sprites each kind of particle shows
//! (`particles/<kind>.json`, vanilla's `ParticleResources`), and the picture each item's
//! pieces are taken from.

use ruthenium_data::v26_3::registries::{Item, ParticleType};
use serde_json::Value;

use crate::atlas::{Atlas, AtlasOptions, atlas_def};
use crate::id::Id;
use crate::model::{ParticleSprite, particle_texture};
use crate::resources::Resources;

/// Which atlas a piece's picture is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieceSheet {
    Blocks,
    Items,
}

/// What particles are drawn from.
#[derive(Debug)]
pub struct ParticleSprites {
    /// The particle atlas.
    pub atlas: Atlas,
    /// By particle type id: its pictures in the order its definition lists them, each
    /// `[u0, v0, u1, v1]` in the atlas. A kind without a definition has none.
    pub sets: Vec<Vec<[f32; 4]>>,
    /// By item id: where the item's pieces come from; `None` for an item whose model
    /// names no picture for them.
    pub items: Vec<Option<(PieceSheet, ParticleSprite)>>,
    /// What went wrong on the way, for the log.
    pub warnings: Vec<String>,
}

/// The sprites of a kind's definition (`ParticleDescription.fromJson`): its `textures`
/// list; no list is no sprites.
fn textures(definition: &Value) -> Result<Vec<Id>, String> {
    let Some(list) = definition.get("textures") else {
        return Ok(Vec::new());
    };
    list.as_array()
        .ok_or("textures is not a list")?
        .iter()
        .map(|t| {
            t.as_str()
                .and_then(Id::parse)
                .ok_or_else(|| format!("a texture that is no identifier: {t}"))
        })
        .collect()
}

/// The model an item definition draws first: the one its pieces are taken from. A
/// definition that chooses between models is followed down its first branches.
fn first_model(node: &Value, depth: u32) -> Option<Id> {
    if depth > 16 {
        return None;
    }
    let object = node.as_object()?;
    let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
    let kind = kind.strip_prefix("minecraft:").unwrap_or(kind);
    let follow = |key: &str| object.get(key).and_then(|v| first_model(v, depth + 1));
    // The models of a list: a composite's are the entries themselves, a choice's are
    // each entry's `model`.
    let first_of = |key: &str, inner: bool| {
        object.get(key)?.as_array()?.iter().find_map(|v| {
            let node = if inner { v.get("model")? } else { v };
            first_model(node, depth + 1)
        })
    };
    match kind {
        "model" => object.get("model")?.as_str().and_then(Id::parse),
        "special" => object.get("base")?.as_str().and_then(Id::parse),
        "condition" => follow("on_false").or_else(|| follow("on_true")),
        "composite" => first_of("models", false),
        "select" => follow("fallback").or_else(|| first_of("cases", true)),
        "range_dispatch" => follow("fallback").or_else(|| first_of("entries", true)),
        _ => None,
    }
}

impl ParticleSprites {
    /// Stitches the particle atlas and reads every kind's definition and every item's
    /// particle picture out of `resources`. `blocks` and `items` are the atlases the items'
    /// pictures are in.
    pub fn load(
        resources: &Resources,
        blocks: &Atlas,
        items: Option<&Atlas>,
        options: &AtlasOptions,
    ) -> Result<ParticleSprites, String> {
        let def = atlas_def("particles").ok_or("no particle atlas is defined")?;
        let atlas = crate::atlas::build(resources, def, options).map_err(|e| e.to_string())?;
        let mut warnings = Vec::new();
        let uv = |id: &Id, warnings: &mut Vec<String>| {
            let sprite = atlas.sprite(id).unwrap_or_else(|| {
                warnings.push(format!("no particle sprite {id}"));
                atlas.missing()
            });
            sprite.uv(atlas.width, atlas.height)
        };
        let mut sets = Vec::with_capacity(ParticleType::ALL.len());
        for kind in ParticleType::ALL {
            let mut set = Vec::new();
            let file = Id::parse(kind.name()).map(|id| id.wrap("particles/", ".json"));
            if let Some(resource) = file.and_then(|id| resources.get(&id)) {
                match resource.json().and_then(|v| textures(&v)) {
                    Ok(ids) => {
                        set.extend(ids.iter().map(|id| uv(id, &mut warnings)));
                        // A definition that lists nothing shows the missing sprite.
                        if set.is_empty() {
                            set.push(atlas.missing().uv(atlas.width, atlas.height));
                        }
                    }
                    Err(e) => warnings.push(format!("particle {}: {e}", kind.name())),
                }
            }
            sets.push(set);
            if resources.cancelled() {
                return Err("cancelled".to_owned());
            }
        }
        let mut item_sprites = Vec::with_capacity(Item::ALL.len());
        for item in Item::ALL {
            let sprite = Id::parse(item.name())
                .and_then(|id| resources.get(&id.wrap("items/", ".json")))
                .and_then(|r| r.json().ok())
                .and_then(|v| first_model(v.get("model")?, 0))
                .and_then(|model| particle_texture(resources, &model))
                .and_then(|texture| {
                    let found = |sheet: PieceSheet, atlas: &Atlas| {
                        let s = atlas.sprite(&texture)?;
                        Some((
                            sheet,
                            ParticleSprite {
                                uv: s.uv(atlas.width, atlas.height),
                                translucent: s.transparency.translucent,
                                opaque: s.transparency.is_opaque(),
                                animated_sprite: (sheet == PieceSheet::Blocks)
                                    .then(|| s.animated.and_then(|i| u16::try_from(i).ok()))
                                    .flatten(),
                            },
                        ))
                    };
                    items
                        .and_then(|a| found(PieceSheet::Items, a))
                        .or_else(|| found(PieceSheet::Blocks, blocks))
                });
            item_sprites.push(sprite);
        }
        Ok(ParticleSprites {
            atlas,
            sets,
            items: item_sprites,
            warnings,
        })
    }

    /// A kind's pictures.
    pub fn set(&self, kind: ParticleType) -> &[[f32; 4]] {
        self.sets.get(kind as usize).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_definition_lists_its_sprites_in_order() {
        let v: Value =
            serde_json::from_str(r#"{"textures": ["minecraft:generic_7", "generic_0"]}"#).unwrap();
        let ids = textures(&v).unwrap();
        assert_eq!(
            ids.iter().map(Id::to_string).collect::<Vec<_>>(),
            ["minecraft:generic_7", "minecraft:generic_0"]
        );
        assert!(textures(&serde_json::json!({})).unwrap().is_empty());
        assert!(textures(&serde_json::json!({"textures": 3})).is_err());
        assert!(textures(&serde_json::json!({"textures": ["Not An Id"]})).is_err());
    }

    #[test]
    fn an_items_pieces_come_from_its_first_model() {
        let model = |text: &str| {
            let v: Value = serde_json::from_str(text).unwrap();
            first_model(&v, 0).map(|id| id.to_string())
        };
        assert_eq!(
            model(r#"{"type": "minecraft:model", "model": "minecraft:item/apple"}"#).as_deref(),
            Some("minecraft:item/apple")
        );
        // A shield: the model it has while it is not raised.
        assert_eq!(
            model(
                r#"{"type": "minecraft:condition",
                    "on_false": {"type": "minecraft:special", "base": "minecraft:item/shield",
                                 "model": {"type": "minecraft:shield"}},
                    "on_true": {"type": "minecraft:special", "base": "minecraft:item/shield_blocking",
                                "model": {"type": "minecraft:shield"}}}"#
            )
            .as_deref(),
            Some("minecraft:item/shield")
        );
        assert_eq!(
            model(
                r#"{"type": "select", "cases": [{"when": "a", "model":
                    {"type": "model", "model": "item/first"}}]}"#
            )
            .as_deref(),
            Some("minecraft:item/first")
        );
        // A bed is made of two models: the first.
        assert_eq!(
            model(
                r#"{"type": "minecraft:composite", "models": [
                    {"type": "minecraft:model", "model": "minecraft:block/white_bed_head"},
                    {"type": "minecraft:model", "model": "minecraft:block/white_bed_foot"}]}"#
            )
            .as_deref(),
            Some("minecraft:block/white_bed_head")
        );
        assert_eq!(model(r#"{"type": "minecraft:empty"}"#), None);
    }
}
