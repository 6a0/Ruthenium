//! Checks against the player's real 26.3 install. Skipped unless
//! `RUTHENIUM_GAME_DIR` names an imported game folder (`<data>/game`, as
//! written by `ruthenium prepare`), because the game files are never in the
//! repository.
//!
//! `RUTHENIUM_MIP_GOLDEN` may also name a file of mip levels written by
//! vanilla's own loader and `MipmapGenerator` (a local, uncommitted dev
//! harness): every level of every sprite in it must match bit for bit.

use std::path::PathBuf;

use ruthenium_assets::atlas::{self, AtlasOptions};
use ruthenium_assets::meta::MipmapStrategy;
use ruthenium_assets::{Id, Image, Pack, Resources, mipmap};

fn vanilla() -> Option<Resources> {
    let dir = PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR")?);
    let version = dir.join("versions/26.3");
    let index = dir.join("assets/indexes/34.json");
    let pack = Pack::vanilla(
        &version.join("client.jar"),
        &index,
        &dir.join("assets/objects"),
    )
    .expect("vanilla pack");
    Some(Resources::new(vec![pack]))
}

/// The menus' Unifont (`include/unifont`) and the game's default font read the same
/// file once: the second load finds the first's glyphs.
#[test]
fn unifont_is_read_once_for_the_menus_and_the_hud() {
    let Some(res) = vanilla() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let timed = |name: &str| {
        let start = std::time::Instant::now();
        let font = ruthenium_assets::Font::load(&res, &Id::minecraft(name).unwrap());
        (font, start.elapsed())
    };
    let (unifont, first) = timed("include/unifont");
    assert!(unifont.warnings.is_empty(), "{:?}", unifont.warnings);
    // A character of Ol Onal (Unicode 16), in no font of this system's; an ideograph
    // with its size override; no private use.
    assert!(unifont.has('\u{1E5D0}') && unifont.has('日'));
    assert_eq!(unifont.glyph('日').advance, 9.0);
    assert!(!unifont.has('\u{E000}'));
    let (default, second) = timed("default");
    assert_eq!(default.glyph('\u{1E5D0}'), unifont.glyph('\u{1E5D0}'));
    let bytes = unifont.unihex_bytes();
    eprintln!(
        "Unifont: {:.1} MiB, read in {first:.0?}; the default font with it in {second:.0?}",
        bytes as f64 / (1024.0 * 1024.0)
    );
    drop((unifont, default));
    let (_, alone) = timed("default");
    eprintln!("the default font alone: {alone:.0?}");
    assert!(second < alone, "{second:?} vs {alone:?}");
}

/// Atlas sizes vanilla 26.3 logs at start-up (`Created: WxHxM`) with default
/// options and no resource packs.
const VANILLA_SIZES: [(&str, u32, u32, u32); 12] = [
    ("particles", 512, 256, 0),
    ("celestials", 256, 128, 0),
    ("decorated_pot", 128, 128, 0),
    ("paintings", 512, 256, 0),
    ("shield_patterns", 1024, 512, 0),
    ("banner_patterns", 1024, 512, 0),
    ("blocks", 2048, 2048, 4),
    ("items", 1024, 512, 0),
    ("gui", 1024, 1024, 0),
    ("map_decorations", 128, 64, 0),
    ("chests", 512, 512, 0),
    ("shulker_boxes", 512, 512, 0),
];

#[test]
fn atlas_sizes_match_vanilla() {
    let Some(res) = vanilla() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let start = std::time::Instant::now();
    let atlases = atlas::build_all(&res, &AtlasOptions::default());
    eprintln!("12 atlases in {:.0?}", start.elapsed());
    for a in atlases {
        let a = a.expect("atlas builds");
        for w in &a.warnings {
            eprintln!("{}: {w}", a.def.name);
        }
        let (_, w, h, m) = VANILLA_SIZES.iter().find(|s| s.0 == a.def.name).unwrap();
        assert_eq!(
            (a.width, a.height, a.max_level),
            (*w, *h, *m),
            "{}",
            a.def.name
        );
        assert_eq!(a.levels.len() as u32, m + 1);
        assert!(a.sprites.contains_key(&atlas::missing_id()));
    }
}

/// The game's own assets fit the limits a server's pack brings to the whole stack: with an
/// (empty) untrusted pack on top, every atlas, model, item and the default font are as
/// they are alone, with no warning more.
#[test]
fn the_games_assets_fit_a_server_packs_limits() {
    let (Some(alone), Some(dir)) = (vanilla(), std::env::var_os("RUTHENIUM_GAME_DIR")) else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let dir = PathBuf::from(dir);
    // A stored zip of one pack.mcmeta.
    let meta = br#"{"pack": {"description": "server"}}"#;
    let mut z = Vec::new();
    let head = |v: &mut Vec<u8>| {
        v.extend_from_slice(&[0; 10]);
        v.extend_from_slice(&(meta.len() as u32).to_le_bytes());
        v.extend_from_slice(&(meta.len() as u32).to_le_bytes());
        v.extend_from_slice(&11u16.to_le_bytes());
    };
    z.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    z.extend_from_slice(&[20, 0, 0, 0]);
    head(&mut z);
    z.extend_from_slice(&[0; 2]);
    z.extend_from_slice(b"pack.mcmeta");
    z.extend_from_slice(meta);
    let cd = z.len() as u32;
    z.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
    z.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
    head(&mut z);
    z.extend_from_slice(&[0; 16]);
    z.extend_from_slice(b"pack.mcmeta");
    let cd_len = z.len() as u32 - cd;
    z.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    z.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0]);
    z.extend_from_slice(&cd_len.to_le_bytes());
    z.extend_from_slice(&cd.to_le_bytes());
    z.extend_from_slice(&[0; 2]);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("empty-server-pack.zip");
    std::fs::write(&path, z).unwrap();
    let server = Pack::open_untrusted(&path, &ruthenium_assets::Limits::untrusted()).unwrap();
    let _ = std::fs::remove_file(&path);
    let version = dir.join("versions/26.3");
    let game = Pack::vanilla(
        &version.join("client.jar"),
        &dir.join("assets/indexes/34.json"),
        &dir.join("assets/objects"),
    )
    .unwrap();
    let stacked = Resources::new(vec![game, server]);
    assert_eq!(stacked.limits(), &ruthenium_assets::Limits::untrusted());
    let opts = AtlasOptions::default();
    let shape = |res: &Resources| {
        let atlases: Vec<_> = atlas::build_all(res, &opts)
            .into_iter()
            .map(|a| a.expect("atlas builds"))
            .collect();
        let sizes: Vec<_> = atlases
            .iter()
            .map(|a| (a.width, a.height, a.sprites.len(), a.warnings.len()))
            .collect();
        let models = ruthenium_assets::BlockModels::bake(res, &atlases[1]);
        let items = ruthenium_assets::item::ItemModels::bake(res, &atlases[1], &atlases[2], None);
        let font = ruthenium_assets::Font::load(res, &Id::minecraft("default").unwrap());
        (
            sizes,
            models.part_count(),
            models.warnings.len(),
            items.counts(),
            items.warnings.len(),
            font.warnings.len(),
            font.unihex_bytes() > 0,
        )
    };
    assert_eq!(shape(&stacked), shape(&alone));
}

struct Reader(Vec<u8>, usize);

impl Reader {
    fn take(&mut self, n: usize) -> &[u8] {
        self.1 += n;
        &self.0[self.1 - n..self.1]
    }
    fn u16(&mut self) -> u16 {
        u16::from_be_bytes(self.take(2).try_into().unwrap())
    }
    fn u32(&mut self) -> u32 {
        u32::from_be_bytes(self.take(4).try_into().unwrap())
    }
    fn utf(&mut self) -> String {
        let n = self.u16() as usize;
        String::from_utf8(self.take(n).to_vec()).unwrap()
    }
    fn done(&self) -> bool {
        self.1 >= self.0.len()
    }
}

#[test]
fn mips_match_vanilla() {
    let (Some(res), Some(golden)) = (vanilla(), std::env::var_os("RUTHENIUM_MIP_GOLDEN")) else {
        eprintln!("RUTHENIUM_GAME_DIR or RUTHENIUM_MIP_GOLDEN not set; skipped");
        return;
    };
    let mut r = Reader(std::fs::read(golden).unwrap(), 0);
    let s2l: Vec<u16> = (0..256).map(|_| r.u16()).collect();
    let l2s = r.take(1024).to_vec();
    assert_eq!(
        &s2l[..],
        &mipmap::srgb_to_linear_table()[..],
        "sRGB to linear table"
    );
    assert_eq!(
        &l2s[..],
        &mipmap::linear_to_srgb_table()[..],
        "linear to sRGB table"
    );
    let (mut checked, mut failed) = (0, Vec::new());
    while !r.done() {
        let file = r.utf();
        let sprite = r.utf();
        let levels = r.u32();
        let strategy = match r.utf().as_str() {
            "auto" => MipmapStrategy::Auto,
            "mean" => MipmapStrategy::Mean,
            "cutout" => MipmapStrategy::Cutout,
            "strict_cutout" => MipmapStrategy::StrictCutout,
            "dark_cutout" => MipmapStrategy::DarkCutout,
            s => panic!("strategy {s}"),
        };
        let bias = f32::from_bits(r.u32());
        let expected: Vec<Image> = (0..r.u32())
            .map(|_| {
                let (w, h) = (r.u32(), r.u32());
                Image {
                    width: w,
                    height: h,
                    pixels: (0..w * h).map(|_| r.u32()).collect(),
                }
            })
            .collect();
        let resource = res
            .get(&Id::minecraft(&file).unwrap())
            .unwrap_or_else(|| panic!("{file}"));
        let meta = resource
            .metadata()
            .unwrap()
            .texture()
            .unwrap()
            .unwrap_or_default();
        assert_eq!(
            (meta.mipmap_strategy, meta.alpha_cutoff_bias),
            (strategy, bias),
            "{file} metadata"
        );
        let image = Image::decode_png(&resource.read().unwrap()).unwrap();
        let t = image.transparency();
        let got = mipmap::generate(&sprite, image, levels, strategy, bias, t);
        if got != expected {
            let level = got.iter().zip(&expected).position(|(a, b)| a != b);
            failed.push(format!("{file} (level {level:?})"));
        }
        checked += 1;
    }
    eprintln!("{checked} sprites checked");
    assert!(
        failed.is_empty(),
        "{} of {checked} differ: {:?}",
        failed.len(),
        &failed[..failed.len().min(20)]
    );
}

/// Bakes every block state's model from the real game and checks facts about a few
/// well-known blocks.
#[test]
fn block_models_bake_from_the_game() {
    use ruthenium_assets::model::{BlockModels, Layer, ModelPart};
    use ruthenium_data::v26_3::Block;
    use ruthenium_data::v26_3::blocks::STATE_COUNT;

    let Some(res) = vanilla() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let blocks = atlas::build(
        &res,
        atlas::atlas_def("blocks").unwrap(),
        &AtlasOptions::default(),
    )
    .expect("the block atlas builds");
    let start = std::time::Instant::now();
    let models = BlockModels::bake(&res, &blocks);
    eprintln!(
        "{} parts for {STATE_COUNT} states in {:.0?}",
        models.part_count(),
        start.elapsed()
    );
    for w in &models.warnings {
        eprintln!("{w}");
    }
    assert!(
        models.warnings.is_empty(),
        "the game's own files bake cleanly"
    );

    let state = |name: &str, values: &[(&str, &str)]| {
        let info = Block::from_name(name).unwrap().info();
        values.iter().fold(info.default_state, |s, (p, v)| {
            info.with_value(s, p, v).unwrap()
        })
    };
    let parts = |s: u32, seed: i64| {
        let mut out: Vec<&ModelPart> = Vec::new();
        models.parts(s, seed, &mut out);
        out
    };
    let sprite = |name: &str| {
        let s = blocks.sprite(&Id::minecraft(name).unwrap()).unwrap();
        let (x, y) = ((s.x + s.padding) as f32, (s.y + s.padding) as f32);
        (x, y, x + s.width as f32, y + s.height as f32)
    };
    let inside = |uv: [f32; 2], s: (f32, f32, f32, f32)| {
        uv[0] >= s.0 && uv[0] <= s.2 && uv[1] >= s.1 && uv[1] <= s.3
    };

    // Stone: one of two variants, six culled solid faces of the stone sprite.
    let stone = parts(state("minecraft:stone", &[]), 0);
    assert_eq!(stone.len(), 1);
    assert!(stone[0].unculled().is_empty());
    for d in 0..6 {
        let q = &stone[0].culled(d)[0];
        assert_eq!(
            (usize::from(q.direction), q.layer, q.tint_index),
            (d, Layer::Solid, -1)
        );
        assert!(q.uvs().iter().all(|uv| inside(*uv, sprite("block/stone"))));
    }
    assert!(stone[0].ambient_occlusion);

    // Air has a model without elements.
    assert!(models.is_empty(state("minecraft:air", &[])));
    assert!(parts(state("minecraft:air", &[]), 0)[0].all().is_empty());

    // A grass block: the top is tinted, and each side has a tinted overlay over it.
    let grass = parts(state("minecraft:grass_block", &[("snowy", "false")]), 3);
    assert_eq!(grass[0].culled(1).len(), 1);
    assert_eq!(grass[0].culled(1)[0].tint_index, 0);
    assert_eq!(grass[0].culled(0)[0].tint_index, -1);
    for d in 2..6 {
        let side = grass[0].culled(d);
        assert_eq!(side.len(), 2);
        assert_eq!((side[0].tint_index, side[0].layer), (-1, Layer::Solid));
        assert_eq!((side[1].tint_index, side[1].layer), (0, Layer::Cutout));
    }
    // Its four variants turn the top's texture: every one is picked by some seed.
    let mut tops: Vec<[u32; 2]> = (0..64)
        .map(|seed| {
            parts(
                state("minecraft:grass_block", &[("snowy", "false")]),
                seed * 104_729,
            )[0]
            .culled(1)[0]
                .uvs()[0]
                .map(f32::to_bits)
        })
        .collect();
    tops.sort_unstable();
    tops.dedup();
    assert_eq!(tops.len(), 4);

    // Short grass: two crossed planes, drawn from both sides, never culled.
    let tuft = parts(state("minecraft:short_grass", &[]), 0);
    assert_eq!(tuft[0].unculled().len(), 4);
    assert_eq!(tuft[0].all().len(), 4);
    assert!(
        tuft[0]
            .unculled()
            .iter()
            .all(|q| q.layer == Layer::Cutout && q.tint_index == 0)
    );
    assert!(!tuft[0].ambient_occlusion);

    // Leaves and a spawner's cage have holes; stained glass and ice are partly
    // transparent, and plain glass, whose texture only has holes, is made translucent
    // by its model ("force_translucent").
    let layer = |name: &str| parts(state(name, &[]), 0)[0].all()[0].layer;
    assert_eq!(layer("minecraft:oak_leaves"), Layer::Cutout);
    assert_eq!(layer("minecraft:spawner"), Layer::Cutout);
    assert_eq!(layer("minecraft:glass"), Layer::Translucent);
    assert_eq!(layer("minecraft:red_stained_glass"), Layer::Translucent);
    assert_eq!(layer("minecraft:ice"), Layer::Translucent);
    assert_eq!(layer("minecraft:oak_planks"), Layer::Solid);

    // A log lying along x: its end faces look west and east.
    let log = parts(state("minecraft:oak_log", &[("axis", "x")]), 0);
    for d in [4, 5] {
        let q = &log[0].culled(d)[0];
        assert!(
            q.uvs()
                .iter()
                .all(|uv| inside(*uv, sprite("block/oak_log_top")))
        );
    }
    assert!(
        log[0].culled(1)[0]
            .uvs()
            .iter()
            .all(|uv| inside(*uv, sprite("block/oak_log")))
    );

    // A bottom slab: its top is half way up and culled with nothing.
    let slab = parts(state("minecraft:oak_slab", &[("type", "bottom")]), 0);
    assert_eq!(slab[0].unculled().len(), 1);
    assert!(
        slab[0].unculled()[0]
            .positions()
            .iter()
            .all(|p| p[1] == 0.5)
    );
    assert_eq!(slab[0].unculled()[0].direction, 1);

    // A fence with two arms: the post and one part per arm.
    let fence = parts(
        state(
            "minecraft:oak_fence",
            &[("north", "true"), ("east", "true")],
        ),
        0,
    );
    assert_eq!(fence.len(), 3);
    // The east arm is the north arm's model turned: it reaches x = 1, not z = 0.
    let reach = |p: &ModelPart, axis: usize, to: f32| {
        p.all()
            .iter()
            .any(|q| q.positions().iter().any(|v| v[axis] == to))
    };
    assert!(reach(fence[1], 2, 0.0) && !reach(fence[1], 0, 1.0));
    assert!(reach(fence[2], 0, 1.0) && !reach(fence[2], 2, 0.0));

    // A torch gives off light by its state, not by its model; a few blocks' models say
    // it themselves.
    let lit = (0..STATE_COUNT as u32)
        .filter(|s| {
            parts(*s, 0)
                .iter()
                .any(|p| p.all().iter().any(|q| q.light_emission > 0))
        })
        .count();
    eprintln!("{lit} states with a light-emitting element");

    // Every state bakes to something consistent.
    // (A multipart state none of whose conditions holds has no part at all.)
    let (mut quads, mut empty, mut translucent) = (0usize, 0usize, 0usize);
    for s in 0..STATE_COUNT as u32 {
        let list = parts(s, 0);
        let n: usize = list.iter().map(|p| p.all().len()).sum();
        assert_eq!(n == 0, models.is_empty(s), "state {s}");
        empty += usize::from(n == 0);
        quads += n;
        for q in list.iter().flat_map(|p| p.all()) {
            translucent += usize::from(q.layer == Layer::Translucent);
            assert!(q.direction < 6);
            for (p, uv) in q.positions().iter().zip(q.uvs()) {
                assert!(
                    p.iter().all(|c| (-1.0..=2.0).contains(c)),
                    "state {s}: {p:?}"
                );
                assert!(
                    uv[0] >= 0.0
                        && uv[0] <= blocks.width as f32
                        && uv[1] >= 0.0
                        && uv[1] <= blocks.height as f32,
                    "state {s}: {uv:?}"
                );
            }
        }
    }
    eprintln!("{quads} quads in all, {translucent} translucent; {empty} states draw nothing");
}

#[test]
fn item_models_bake_from_the_game() {
    use ruthenium_assets::item::{
        ChestHalf, CopperGolemPose, Drawn, HeadKind, Held, ItemModels, LocalTime, Special, Tint,
    };
    let Some(res) = vanilla() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let options = AtlasOptions::default();
    let build = |name: &str| atlas::build(&res, atlas::atlas_def(name).unwrap(), &options).unwrap();
    let (blocks, items) = (build("blocks"), build("items"));
    let start = std::time::Instant::now();
    let models = ItemModels::bake(&res, &blocks, &items, None);
    let (meshes, quads) = models.counts();
    eprintln!(
        "{} item definitions, {meshes} models, {quads} quads in {:.0?}",
        models.len(),
        start.elapsed()
    );
    for w in &models.warnings {
        eprintln!("{w}");
    }
    assert!(models.warnings.is_empty());
    assert!(models.len() > 1500);
    let none = |_: &str, _: bool| false;
    let held = Held {
        context: "thirdperson_righthand",
        left_handed: false,
        using: false,
        use_ticks: 0,
        use_remaining: 0,
        damage: None,
        count: (1, 64),
        charge: "none",
        charge_ticks: 25.0,
        trim_material: None,
        block_state: &[],
        has_component: &none,
        local_time: None,
        custom: ruthenium_assets::item::CustomModelData::default(),
        bundle_fullness: 0.0,
        bundle_selected: false,
        cast: false,
        selected: false,
        carried: false,
        shift: false,
        cooldown: 0.0,
        dimension: None,
        entity_type: None,
        needle: None,
    };
    let resolve = |id: &str, held: &Held<'_>| {
        let mut out = Vec::new();
        models.resolve(id, held, &mut out);
        out.into_iter()
            .map(|d| match d {
                Drawn::Model { mesh, tints, .. } => (mesh, tints.to_vec(), None),
                Drawn::Special { special, base, .. } => (base, Vec::new(), Some(special)),
                Drawn::BundleItem => panic!("no bundle is open"),
            })
            .collect::<Vec<_>>()
    };
    // A sword: one flat model, its picture's front and back and its edges, held as tools
    // are.
    let sword = resolve("minecraft:diamond_sword", &held);
    assert_eq!(sword.len(), 1);
    let mesh = models.mesh(sword[0].0).unwrap();
    assert!(mesh.quads.len() > 40, "{}", mesh.quads.len());
    assert_eq!(mesh.runs.len(), 1);
    assert!(!mesh.runs[0].block_atlas && !mesh.runs[0].translucent);
    assert_eq!(mesh.runs[0].tint_index, 0);
    let right = mesh.hands[0].unwrap();
    assert_eq!(right.rotation, [0.0, -90.0, 55.0]);
    assert_eq!(right.translation, [0.0, 0.25, 0.03125]);
    assert_eq!(right.scale, [0.85; 3]);
    assert_eq!(mesh.hands[1].unwrap().rotation, [0.0, 90.0, -55.0]);
    // Its front spans the model, a sixteenth of a block thick.
    let front = &mesh.quads[0];
    assert!(front.positions.iter().all(|p| p[2] == 8.5 / 16.0));
    assert!(
        front
            .uvs
            .iter()
            .all(|uv| uv.iter().all(|c| (0.0..=1.0).contains(c)))
    );
    // An apple is placed as its parent says: the left hand as the right.
    let apple = models.mesh(resolve("minecraft:apple", &held)[0].0).unwrap();
    assert_eq!(apple.hands[0].unwrap().scale, [0.55; 3]);
    assert_eq!(apple.hands[0], apple.hands[1]);
    assert!(apple.head.is_some());
    // A block: six faces of the block atlas, placed as blocks are.
    let stone = models.mesh(resolve("minecraft:stone", &held)[0].0).unwrap();
    assert_eq!(stone.quads.len(), 6);
    assert!(
        stone
            .runs
            .iter()
            .all(|r| r.block_atlas && r.tint_index == -1)
    );
    assert_eq!(stone.hands[0].unwrap().rotation, [75.0, 45.0, 0.0]);
    assert_eq!(stone.hands[0].unwrap().scale, [0.375; 3]);
    // Grass is coloured by a constant, a potion by its contents, leather by its dye.
    let grass = resolve("minecraft:grass_block", &held);
    assert!(matches!(grass[0].1[..], [Tint::Constant(_)]));
    assert!(
        models
            .mesh(grass[0].0)
            .unwrap()
            .runs
            .iter()
            .any(|r| r.tint_index == 0)
    );
    let potion = resolve("minecraft:potion", &held);
    assert_eq!(potion[0].1, [Tint::Potion(0x38_5DC6)]);
    let potion = models.mesh(potion[0].0).unwrap();
    assert_eq!(
        potion.runs.iter().map(|r| r.tint_index).collect::<Vec<_>>(),
        [0, 1]
    );
    let helmet = resolve("minecraft:leather_helmet", &held);
    assert_eq!(helmet[0].1, [Tint::Dye(0xA0_6540)]);
    // A trimmed one is another model.
    let trimmed = Held {
        trim_material: Some("minecraft:gold"),
        ..held
    };
    assert_ne!(
        resolve("minecraft:leather_helmet", &trimmed)[0].0,
        helmet[0].0
    );
    // A bow is drawn further as it is drawn.
    let bow = resolve("minecraft:bow", &held);
    let pulled = |ticks| {
        let using = Held {
            using: true,
            use_ticks: ticks,
            ..held
        };
        resolve("minecraft:bow", &using)[0].0
    };
    let stages = [pulled(0), pulled(13), pulled(18), pulled(100)];
    assert_eq!(stages[1], pulled(17));
    assert_eq!(stages[2], stages[3]);
    assert!(stages[0] != bow[0].0 && stages[0] != stages[1] && stages[1] != stages[2]);
    // A crossbow by what it is loaded with.
    let loaded = Held {
        charge: "rocket",
        ..held
    };
    assert_ne!(
        resolve("minecraft:crossbow", &loaded)[0].0,
        resolve("minecraft:crossbow", &held)[0].0
    );
    // A shield and a trident in hand are the game's own models, turned over.
    let shield = resolve("minecraft:shield", &held);
    assert_eq!(shield[0].2, Some(Special::Shield));
    let mut out = Vec::new();
    models.resolve("minecraft:trident", &held, &mut out);
    let Drawn::Special {
        special,
        transformation,
        ..
    } = out[0]
    else {
        panic!("{out:?}")
    };
    assert_eq!(special, Special::Trident);
    assert_eq!(transformation[1], [0.0, -1.0, 0.0, 0.0]);
    // Chests, shulker boxes, banners and heads are the block entities' models too.
    let special = |id: &str| resolve(id, &held)[0].2.unwrap();
    let Special::Chest {
        texture,
        half: ChestHalf::Single,
        openness: 0.0,
    } = special("minecraft:chest")
    else {
        panic!()
    };
    assert_eq!(models.name(texture), "chest/normal");
    let Special::Chest { texture, .. } = special("minecraft:waxed_oxidized_copper_chest") else {
        panic!()
    };
    assert_eq!(models.name(texture), "chest/copper_oxidized");
    let Special::ShulkerBox { texture, .. } = special("minecraft:red_shulker_box") else {
        panic!()
    };
    assert_eq!(models.name(texture), "shulker/shulker_red");
    assert_eq!(
        special("minecraft:black_banner"),
        Special::Banner {
            colour: 15,
            wall: false
        }
    );
    assert_eq!(
        special("minecraft:zombie_head"),
        Special::Head {
            kind: HeadKind::Zombie,
            texture: None,
            animation: 0.0
        }
    );
    assert_eq!(special("minecraft:player_head"), Special::PlayerHead);
    assert_eq!(special("minecraft:conduit"), Special::Conduit);
    assert_eq!(special("minecraft:decorated_pot"), Special::DecoratedPot);
    let Special::CopperGolemStatue {
        texture,
        pose: CopperGolemPose::Standing,
    } = special("minecraft:copper_golem_statue")
    else {
        panic!()
    };
    assert_eq!(models.name(texture), "copper_golem/copper_golem");
    let sitting_state = [("copper_golem_pose".to_owned(), "sitting".to_owned())];
    let sitting = Held {
        block_state: &sitting_state,
        ..held
    };
    let Special::CopperGolemStatue {
        texture,
        pose: CopperGolemPose::Sitting,
    } = resolve("minecraft:oxidized_copper_golem_statue", &sitting)[0]
        .2
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(models.name(texture), "copper_golem/copper_golem_oxidized");
    // Christmas chest via local_time (Dec 24-26).
    let xmas = Held {
        local_time: Some(LocalTime {
            year: 2026,
            month: 12,
            day: 25,
            weekday: 5,
            hour: 12,
            minute: 0,
            second: 0,
            utc_offset: 0,
        }),
        ..held
    };
    let Special::Chest { texture, .. } = resolve("minecraft:chest", &xmas)[0].2.unwrap() else {
        panic!()
    };
    assert_eq!(models.name(texture), "chest/christmas");
    let Special::Chest { texture, .. } = resolve("minecraft:trapped_chest", &xmas)[0].2.unwrap()
    else {
        panic!()
    };
    assert_eq!(models.name(texture), "chest/christmas");
    assert_eq!(transformation[2], [0.0, 0.0, -1.0, 0.0]);
    // On the ground it is a flat one.
    let dropped = Held {
        context: "ground",
        ..held
    };
    assert_eq!(resolve("minecraft:trident", &dropped)[0].2, None);
    // Elytra: broken when they have one use left.
    let worn_out = Held {
        damage: Some((431, 432)),
        ..held
    };
    assert_ne!(
        resolve("minecraft:elytra", &worn_out)[0].0,
        resolve("minecraft:elytra", &held)[0].0
    );
}

/// The real game's particles: every kind that has a definition has its pictures in the
/// particle atlas, in the definition's order, and the items have pictures for their
/// pieces.
#[test]
fn particles_have_their_pictures() {
    use ruthenium_assets::atlas::{AtlasOptions, atlas_def, build};
    use ruthenium_assets::particle::{ParticleSprites, PieceSheet};
    use ruthenium_data::v26_3::registries::{Item, ParticleType};
    let Some(res) = vanilla() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let options = AtlasOptions::default();
    let blocks = build(&res, atlas_def("blocks").unwrap(), &options).unwrap();
    let items = build(&res, atlas_def("items").unwrap(), &options).unwrap();
    let p = ParticleSprites::load(&res, &blocks, Some(&items), &options).unwrap();
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    let count = |kind| p.set(kind).len();
    assert_eq!(count(ParticleType::Crit), 1);
    assert_eq!(count(ParticleType::Explosion), 16);
    assert_eq!(count(ParticleType::SweepAttack), 8);
    assert_eq!(count(ParticleType::Splash), 4);
    assert_eq!(count(ParticleType::EntityEffect), 8);
    // A poof starts with the largest of its eight pictures and ends with the smallest.
    let uv = |name: &str| {
        let sprite = p.atlas.sprite(&Id::minecraft(name).unwrap()).unwrap();
        sprite.uv(p.atlas.width, p.atlas.height)
    };
    let poof = p.set(ParticleType::Poof);
    assert_eq!((poof[0], poof[7]), (uv("generic_7"), uv("generic_0")));
    // The kinds made of blocks' and items' pictures, and the emitters, have none.
    for kind in [
        ParticleType::Block,
        ParticleType::Item,
        ParticleType::ItemSlime,
        ParticleType::ExplosionEmitter,
    ] {
        assert_eq!(count(kind), 0, "{kind:?}");
    }
    // An item's pieces come from its own picture, a block item's from the block's.
    let piece = |item: Item| p.items[item as usize];
    assert!(matches!(piece(Item::Apple), Some((PieceSheet::Items, _))));
    assert!(matches!(
        piece(Item::SlimeBall),
        Some((PieceSheet::Items, _))
    ));
    assert!(matches!(piece(Item::Stone), Some((PieceSheet::Blocks, _))));
    let (sheet, stone) = piece(Item::Stone).unwrap();
    let block = blocks
        .sprite(&Id::minecraft("block/stone").unwrap())
        .unwrap();
    assert_eq!(sheet, PieceSheet::Blocks);
    assert_eq!(stone.uv, block.uv(blocks.width, blocks.height));
    let without: Vec<&str> = Item::ALL
        .iter()
        .filter(|i| piece(**i).is_none())
        .map(|i| i.name())
        .collect();
    assert_eq!(without, Vec::<&str>::new());
}
