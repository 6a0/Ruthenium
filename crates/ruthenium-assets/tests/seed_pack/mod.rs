//! A small pack that has a little of everything the client loads, and the loading of it.
//! Shared by the tests that change its bytes at random (`tests/fuzz.rs`) and by the
//! fuzz targets (`fuzz/`), which include this file by its path.

use ruthenium_assets::atlas::{self, AtlasOptions};
use ruthenium_assets::item::ItemModels;
use ruthenium_assets::{AtlasAnimations, BlockModels, Font, Id, Image, Limits, Pack, Resources};

pub fn png(w: u32, h: u32, seed: u32) -> Vec<u8> {
    let mut i = Image::new(w, h);
    for (n, p) in i.pixels.iter_mut().enumerate() {
        let v = (n as u32).wrapping_mul(2654435761) ^ seed;
        *p = if v.is_multiple_of(5) {
            0
        } else {
            v | 0x8000_0000
        };
    }
    i.encode_png()
}

pub fn stored_zip(name: &str, data: &[u8]) -> Vec<u8> {
    zip(&[(name.to_owned(), data.to_vec())])
}

/// A zip of these files, deflated.
pub fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    write_zip(files, true)
}

/// A zip of these files as they are, not deflated: for the fuzz targets that change a
/// file's contents many times a second and have no use for deflating the pack each time.
#[allow(dead_code)]
pub fn zip_stored(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    write_zip(files, false)
}

fn write_zip(files: &[(String, Vec<u8>)], deflate: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, contents) in files {
        let data = if deflate {
            miniz_oxide::deflate::compress_to_vec(contents, 6)
        } else {
            contents.clone()
        };
        let method: u16 = if deflate { 8 } else { 0 };
        let offset = out.len() as u32;
        let header = |out: &mut Vec<u8>| {
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(contents.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        };
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&[20, 0, 0, 0]);
        header(&mut out);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&data);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
        header(&mut central);
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// The files of the pack: a little of everything.
pub fn files() -> Vec<(String, Vec<u8>)> {
    let t = |s: &str| s.as_bytes().to_vec();
    let a = "assets/minecraft/";
    let hex: String = (0x41..0x60)
        .map(|c| format!("{c:04X}:{}\n", "3C".repeat(16)))
        .collect();
    vec![
        (
            "pack.mcmeta".into(),
            t(
                r#"{"pack": {"description": "fuzz", "min_format": 97, "max_format": 100}, "filter": {"block": [{"namespace": "minecraft", "path": "nothing"}]}, "overlays": {"entries": [{"directory": "over", "min_format": 97, "max_format": 100}]}}"#,
            ),
        ),
        (
            format!("{a}atlases/blocks.json"),
            t(
                r#"{"sources": [{"type": "directory", "source": "block", "prefix": "block/"}, {"type": "single", "resource": "entity/x"}, {"type": "unstitch", "resource": "block/stone", "divisor_x": 16, "divisor_y": 16, "regions": [{"sprite": "block/cut", "x": 0, "y": 0, "width": 16, "height": 16}]}, {"type": "paletted_permutations", "textures": ["block/stone"], "palette_key": "block/key", "permutations": {"red": "block/red"}}, {"type": "filter", "pattern": {"path": "nothing"}}]}"#,
            ),
        ),
        (
            format!("{a}atlases/items.json"),
            t(r#"{"sources": [{"type": "directory", "source": "item", "prefix": "item/"}]}"#),
        ),
        (
            format!("{a}atlases/gui.json"),
            t(r#"{"sources": [{"type": "directory", "source": "gui/sprites", "prefix": ""}]}"#),
        ),
        (format!("{a}textures/block/stone.png"), png(16, 16, 1)),
        (format!("{a}textures/block/lava.png"), png(16, 64, 2)),
        (
            format!("{a}textures/block/lava.png.mcmeta"),
            t(
                r#"{"animation": {"frametime": 2, "interpolate": true, "frames": [0, {"index": 2, "time": 3}, 1, 3]}, "texture": {"mipmap_strategy": "cutout", "alpha_cutoff_bias": 0.2}}"#,
            ),
        ),
        (format!("{a}textures/entity/x.png"), png(16, 16, 3)),
        (format!("{a}textures/palettes/block/key.png"), png(4, 1, 4)),
        (format!("{a}textures/palettes/block/red.png"), png(4, 1, 5)),
        (format!("{a}textures/item/stick.png"), png(16, 16, 6)),
        (
            format!("{a}textures/gui/sprites/button.png"),
            png(20, 20, 7),
        ),
        (
            format!("{a}textures/gui/sprites/button.png.mcmeta"),
            t(
                r#"{"gui": {"scaling": {"type": "nine_slice", "width": 200, "height": 20, "border": {"left": 3, "top": 3, "right": 3, "bottom": 4}}}}"#,
            ),
        ),
        (format!("{a}textures/gui/sprites/tile.png"), png(8, 8, 8)),
        (
            format!("{a}textures/gui/sprites/tile.png.mcmeta"),
            t(r#"{"gui": {"scaling": {"type": "tile", "width": 8, "height": 8}}}"#),
        ),
        (
            format!("{a}blockstates/stone.json"),
            t(
                r#"{"variants": {"": [{"model": "block/stone"}, {"model": "block/stone", "y": 90, "weight": 3}]}}"#,
            ),
        ),
        (
            format!("{a}blockstates/oak_fence.json"),
            t(
                r#"{"multipart": [{"apply": {"model": "block/post"}}, {"when": {"north": "true"}, "apply": {"model": "block/side", "uvlock": true}}, {"when": {"OR": [{"east": "true"}, {"west": "true|false"}]}, "apply": {"model": "block/side", "y": 90}}]}"#,
            ),
        ),
        (
            format!("{a}blockstates/redstone_wire.json"),
            t(
                r#"{"multipart": [{"when": {"AND": [{"north": "side|up"}, {"power": "!0"}]}, "apply": {"model": "block/post"}}]}"#,
            ),
        ),
        (
            format!("{a}models/block/cube.json"),
            t(
                r##"{"textures": {"particle": "#all"}, "elements": [{"from": [0, 0, 0], "to": [16, 16, 16], "faces": {"down": {"texture": "#all", "cullface": "down"}, "up": {"texture": "#all"}, "north": {"texture": "#all", "uv": [0, 0, 16, 16], "rotation": 90}, "south": {"texture": "#all", "tintindex": 0}, "west": {"texture": "#all"}, "east": {"texture": "#all"}}}]}"##,
            ),
        ),
        (
            format!("{a}models/block/stone.json"),
            t(r#"{"parent": "block/cube", "textures": {"all": "block/stone"}}"#),
        ),
        (
            format!("{a}models/block/post.json"),
            t(
                r##"{"textures": {"t": "block/lava"}, "ambientocclusion": false, "elements": [{"from": [6, 0, 6], "to": [10, 16, 10], "rotation": {"origin": [8, 8, 8], "axis": "y", "angle": 22.5, "rescale": true}, "shade_direction_override": "up", "light_emission": 4, "faces": {"north": {"texture": "#t"}, "up": {"texture": "#t"}}}]}"##,
            ),
        ),
        (
            format!("{a}models/block/side.json"),
            t(
                r##"{"parent": "block/post", "elements": [{"from": [7, 12, 0], "to": [9, 15, 9], "rotation": {"origin": [8, 8, 8], "x": 10, "y": 20, "z": 30}, "faces": {"north": {"texture": "#t"}}}]}"##,
            ),
        ),
        (
            format!("{a}items/stick.json"),
            t(
                r#"{"model": {"type": "select", "property": "display_context", "cases": [{"when": ["gui", "fixed"], "model": {"type": "model", "model": "item/stick", "tints": [{"type": "constant", "value": [1, 0.5, 0]}]}}], "fallback": {"type": "range_dispatch", "property": "damage", "entries": [{"threshold": 0.5, "model": {"type": "composite", "models": [{"type": "model", "model": "block/stone"}]}}], "fallback": {"type": "condition", "property": "broken", "on_true": {"type": "special", "base": "item/stick", "model": {"type": "shield"}}, "on_false": {"type": "model", "model": "item/stick", "transformation": {"scale": [2, 2, 2]}}}}}, "swap_animation_scale": 2}"#,
            ),
        ),
        (
            format!("{a}models/item/stick.json"),
            t(
                r#"{"parent": "item/generated", "textures": {"layer0": "item/stick", "layer1": "block/lava"}, "display": {"gui": {"rotation": [30, 45, 0], "scale": [0.6, 0.6, 0.6]}}}"#,
            ),
        ),
        (
            format!("{a}models/item/generated.json"),
            t(r#"{"parent": "builtin/generated", "gui_light": "front"}"#),
        ),
        (
            format!("{a}font/default.json"),
            t(
                r#"{"providers": [{"type": "space", "advances": {" ": 4, "‌": 0}}, {"type": "bitmap", "file": "minecraft:font/ascii.png", "ascent": 7, "chars": ["AB", "CD"]}, {"type": "reference", "id": "minecraft:other"}, {"type": "unihex", "hex_file": "minecraft:font/u.zip", "size_overrides": [{"from": "E", "to": "F", "left": 1, "right": 6}]}]}"#,
            ),
        ),
        (
            format!("{a}font/other.json"),
            t(
                r#"{"providers": [{"type": "space", "filter": {"uniform": false}, "advances": {"x": 2}}]}"#,
            ),
        ),
        (format!("{a}textures/font/ascii.png"), png(16, 16, 9)),
        (
            format!("{a}font/u.zip"),
            stored_zip("u.hex", hex.as_bytes()),
        ),
        (
            format!("{a}lang/en_us.json"),
            t(r#"{"a.b": "A %s B", "c": "C"}"#),
        ),
        (
            format!("{a}equipment/iron.json"),
            t(r#"{"layers": {"humanoid": [{"texture": "minecraft:iron"}]}}"#),
        ),
        (
            format!("{a}textures/entity/equipment/humanoid/iron.png"),
            png(64, 32, 10),
        ),
        (format!("{a}textures/colormap/grass.png"), png(256, 256, 11)),
        (
            "over/assets/minecraft/textures/block/stone.png".into(),
            png(16, 16, 12),
        ),
    ]
}

/// What the client loads from a stack, as the world's assets and the menus load it.
pub fn load_everything(res: &Resources) {
    let opts = AtlasOptions {
        max_size: 4096,
        ..AtlasOptions::default()
    };
    let mut atlases = atlas::build_all(res, &opts);
    if let (Ok(blocks), Ok(items)) = (&atlases[1], &atlases[2]) {
        let models = BlockModels::bake(res, blocks);
        let mut parts = Vec::new();
        for state in [0, 1, 100, 5000] {
            models.parts(state, 42, &mut parts);
            models.is_empty(state);
        }
        let items = ItemModels::bake(res, blocks, items, None);
        let _ = items.counts();
    }
    for a in atlases.iter_mut().flatten() {
        let mut anim = AtlasAnimations::take(a);
        let (mut rects, mut texels) = (Vec::new(), Vec::new());
        for _ in 0..5 {
            anim.tick();
            let mut at = 0;
            while let Some(s) = anim.next_stale(at) {
                anim.compose(s, &mut rects, &mut texels);
                anim.written(s);
                at = s + 1;
            }
        }
        for s in a.sprites.values() {
            let _ = (s.uv(a.width, a.height), s.gui);
        }
    }
    let font = Font::load(res, &Id::minecraft("default").unwrap());
    for c in ['A', 'B', 'E', 'x', ' ', '\u{4e00}'] {
        let _ = (font.glyph(c), font.texels(c));
    }
    for advance in 0..10 {
        let _ = font.of_advance(advance);
    }
    if let Some(r) = res.get(&Id::minecraft("lang/en_us.json").unwrap()) {
        let _ = ruthenium_assets::lang::read(&r);
    }
    for (_, r) in res.list("equipment", |p| p.ends_with(".json")) {
        let _ = r.json();
    }
    for (_, r) in res.list("textures", |p| p.ends_with(".png")) {
        let _ = (
            r.image(4096),
            r.metadata().map(|m| (m.animation(), m.texture(), m.gui())),
        );
    }
}

/// Writes `bytes` to `path` and opens them as a server's pack would be opened (the file is
/// removed again; the pack keeps its map of it). None when the pack is refused.
pub fn open_at(bytes: &[u8], path: &std::path::Path) -> Option<Resources> {
    std::fs::write(path, bytes).unwrap();
    let pack = Pack::open_untrusted(path, &Limits::untrusted());
    // The cheap check before a reload passes whatever the full opening takes.
    let checked = Pack::check_untrusted(path, &Limits::untrusted());
    if pack.is_ok() {
        assert!(checked.is_ok(), "{}: {checked:?}", path.display());
    }
    let _ = std::fs::remove_file(path);
    Some(Resources::new(vec![pack.ok()?]))
}
