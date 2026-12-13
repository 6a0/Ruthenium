//! Joining a server from the menus: who joins (the account's session, or in development
//! builds an offline name), with what (the imported game's language and data packs), and
//! the words the connecting and disconnected screens use.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;

use ruthenium_assets::atlas::AtlasOptions;
use ruthenium_assets::item::ItemModels;
use ruthenium_assets::zip::Zip;
use ruthenium_assets::{AtlasAnimations, BlockModels, Font, Id, Image, Resources};
use ruthenium_net::connection::{Auth, Closed, ConnectOptions, Identity, Local, Reason, Stage};
use ruthenium_protocol::packets::{ClientInformation, KnownPack};
use ruthenium_protocol::text::StyledText;
use ruthenium_render::block_entity::equipment::{self, EquipmentSet};
use ruthenium_render::block_entity::model::ModelSet;
use ruthenium_render::block_entity::renderer::{
    self as block_entity, BlockEntityAssets, VillagerHat,
};
use ruthenium_render::terrain::{BlockTable, ColourMaps};
use ruthenium_render::{MOON_PHASES, SkyImage, SkyImages, WorldAssets};
use ruthenium_sim::blocks::Blocks;
use ruthenium_sim::enchantment::Enchantments;
use ruthenium_sim::entity::EntityTypes;
use ruthenium_sim::item::Items;
use ruthenium_sim::session::{
    DimensionType, KeptPacks, Physics, ServerPackSetup, Session, SessionOptions, Transfer,
};
use ruthenium_sim::use_on::Transformers;

use crate::account::Accounts;
use crate::skins::SkinLoader;

/// The brand Ruthenium sends (PLAN D6).
pub const BRAND: &str = "ruthenium";

/// The folder of Ruthenium's cache that servers' resource packs are downloaded into.
pub const SERVER_PACKS_DIR: &str = "server-packs";

/// Present in development builds that can join offline-mode servers, and only there: CI
/// checks that release binaries don't contain it (PLAN D3).
#[cfg(feature = "dev-offline")]
pub const DEV_OFFLINE_MARKER: &str = "RUTHENIUM-DEV-OFFLINE-BUILD";

const LANG: &str = "assets/minecraft/lang/en_us.json";
const LANG_PATH: &str = "lang/en_us.json";
const DATAPACKS: &str = "data/minecraft/datapacks/";

/// What joining needs from the imported game.
#[derive(Debug, Default)]
pub struct GameData {
    /// English translations, for the servers' messages.
    pub lang: HashMap<String, String>,
    /// Vanilla's data packs at the game's version: `core` and the feature packs in the
    /// jar (`ServerPacksSource.createVanillaTrustedRepository`).
    pub known_packs: Vec<KnownPack>,
    /// What movement needs: the exported block physics and vanilla's dimension heights.
    pub physics: Option<Physics>,
    /// Every block state's sounds (steps, breaking, placing), for the client's own.
    pub block_sounds: Option<Arc<ruthenium_sim::sound::BlockSounds>>,
}

impl GameData {
    /// Reads the imported game in `game`; empty without it.
    pub fn load(game: &Path) -> GameData {
        let version = ruthenium_prepare::supported_version();
        let Some(imported) = ruthenium_prepare::import::open(version, game) else {
            return GameData::default();
        };
        let Ok(jar) = Zip::open(&imported.client_jar) else {
            return GameData::default();
        };
        let mut lang: HashMap<String, String> = jar
            .find(LANG)
            .and_then(|i| jar.read(i).ok())
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| match v {
                serde_json::Value::Object(o) => Some(
                    o.into_iter()
                        .filter_map(|(k, v)| Some((k, v.as_str()?.to_owned())))
                        .collect(),
                ),
                _ => None,
            })
            .unwrap_or_default();
        // The keys the game has renamed since (`ClientLanguage.loadFrom`).
        if let Some(old) = jar
            .find("assets/minecraft/lang/deprecated.json")
            .and_then(|i| jar.read(i).ok())
            .and_then(|b| {
                ruthenium_assets::lang::Deprecated::parse(&String::from_utf8_lossy(&b)).ok()
            })
        {
            old.apply(&mut lang);
        }
        let id = ruthenium_data::v26_3::version::ID;
        let mut known_packs = vec![KnownPack::vanilla("core", id)];
        let mut features: Vec<String> = jar
            .with_prefix(DATAPACKS)
            .filter_map(|i| {
                let rest = jar.name(i).strip_prefix(DATAPACKS)?;
                let (pack, file) = rest.split_once('/')?;
                (file == "pack.mcmeta").then(|| pack.to_owned())
            })
            .collect();
        features.sort();
        features.dedup();
        known_packs.extend(features.iter().map(|f| KnownPack::vanilla(f, id)));
        let exports = ruthenium_prepare::exporters::exports_dir(&imported);
        let physics = match Blocks::load(&exports) {
            Ok(blocks) => {
                // Without entity types the player still moves; it just doesn't see
                // other entities (an export from before they were added, say).
                let entity_types = EntityTypes::load(&exports).unwrap_or_else(|e| {
                    eprintln!(
                        "[ruthenium] no entity types ({e}); run `ruthenium prepare`. Other entities won't push the player"
                    );
                    EntityTypes::default()
                });
                // Without items nothing in the hands can be used.
                let reports = ruthenium_prepare::datagen::reports_dir(&imported);
                let items = Items::load(&exports, &reports).unwrap_or_else(|e| {
                    eprintln!(
                        "[ruthenium] no item data ({e}); run `ruthenium prepare`. Items can't be used"
                    );
                    Items::default()
                });
                Some(Physics {
                    blocks: Arc::new(blocks),
                    entity_types: Arc::new(entity_types),
                    dimension_types: dimension_types(&jar),
                    items: Arc::new(items),
                    block_transformers: Arc::new(block_transformers(&jar)),
                    enchantments: Arc::new(enchantments(&jar)),
                    biomes: biomes(&jar),
                    registries: Arc::new(dialog_registries(
                        &jar,
                        tooltip_registries(&jar, local_registries(&jar)),
                    )),
                })
            }
            Err(e) => {
                eprintln!("[ruthenium] no block physics ({e}); run `ruthenium prepare`");
                None
            }
        };
        let block_sounds = ruthenium_sim::sound::BlockSounds::load(&exports)
            .map(Arc::new)
            .map_err(|e| {
                eprintln!("[ruthenium] no block sounds ({e}); run `ruthenium prepare`");
            })
            .ok();
        GameData {
            lang,
            known_packs,
            physics,
            block_sounds,
        }
    }
}

/// Vanilla's definitions of what a level looks like, as the jar's data pack has them:
/// dimension types, timelines, world clocks, and each biome's attributes, effects and
/// climate (a biome's world generation is left out). A server that names these without sending
/// them means these.
fn local_registries(jar: &Zip) -> ruthenium_sim::environment::LocalRegistries {
    use ruthenium_sim::environment::{BIOME, DIMENSION_TYPE, TIMELINE, WORLD_CLOCK};
    let mut out = ruthenium_sim::environment::LocalRegistries::new();
    for (registry, dir) in [
        (DIMENSION_TYPE, "data/minecraft/dimension_type/"),
        (TIMELINE, "data/minecraft/timeline/"),
        (WORLD_CLOCK, "data/minecraft/world_clock/"),
        (BIOME, "data/minecraft/worldgen/biome/"),
    ] {
        let entries = out.entry(registry.to_owned()).or_default();
        for i in jar.with_prefix(dir) {
            let Some(name) = jar
                .name(i)
                .strip_prefix(dir)
                .and_then(|n| n.strip_suffix(".json"))
            else {
                continue;
            };
            let Some(mut v) = jar
                .read(i)
                .ok()
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            else {
                continue;
            };
            if registry == BIOME
                && let Some(o) = v.as_object_mut()
            {
                o.retain(|k, _| {
                    matches!(
                        k.as_str(),
                        "attributes" | "effects" | "temperature" | "downfall" | "has_precipitation"
                    )
                });
            }
            entries.insert(format!("minecraft:{name}"), v);
        }
    }
    out
}

/// Adds the game's own entries of the registries tooltips read (enchantments, trims,
/// instruments, songs, banner patterns, paintings), as their files have them.
fn tooltip_registries(
    jar: &Zip,
    mut out: ruthenium_sim::environment::LocalRegistries,
) -> ruthenium_sim::environment::LocalRegistries {
    for (registry, dir) in ruthenium_sim::tooltip::LOCAL {
        let entries = out.entry(registry.to_owned()).or_default();
        for i in jar.with_prefix(dir) {
            let name = jar.name(i).strip_prefix(dir);
            let Some(name) = name.and_then(|n| n.strip_suffix(".json")) else {
                continue;
            };
            if let Some(v) = jar
                .read(i)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
            {
                entries.insert(format!("minecraft:{name}"), v);
            }
        }
    }
    out
}

/// Adds the game's own dialogs (`data/minecraft/dialog`: the server links, custom options
/// and quick actions lists), which a server names without sending.
fn dialog_registries(
    jar: &Zip,
    mut out: ruthenium_sim::environment::LocalRegistries,
) -> ruthenium_sim::environment::LocalRegistries {
    const DIR: &str = "data/minecraft/dialog/";
    let entries = out
        .entry(ruthenium_sim::session::DIALOG_REGISTRY.to_owned())
        .or_default();
    for i in jar.with_prefix(DIR) {
        let Some(name) = jar
            .name(i)
            .strip_prefix(DIR)
            .and_then(|n| n.strip_suffix(".json"))
        else {
            continue;
        };
        if let Some(v) = jar
            .read(i)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
        {
            entries.insert(format!("minecraft:{name}"), v);
        }
    }
    out
}

/// Vanilla's dimension types from the jar's data pack: heights and fast lava, by name.
fn dimension_types(jar: &Zip) -> HashMap<String, DimensionType> {
    const DIR: &str = "data/minecraft/dimension_type/";
    jar.with_prefix(DIR)
        .filter_map(|i| {
            let file = jar.name(i).strip_prefix(DIR)?.strip_suffix(".json")?;
            let v: serde_json::Value = serde_json::from_slice(&jar.read(i).ok()?).ok()?;
            let n = |k: &str| v.get(k)?.as_i64().and_then(|n| i32::try_from(n).ok());
            let fast_lava = v["attributes"][DimensionType::FAST_LAVA]
                .as_bool()
                .unwrap_or(false);
            let t = DimensionType {
                min_y: n("min_y")?,
                height: n("height")?,
                fast_lava,
                has_skylight: v.get("has_skylight")?.as_bool()?,
                has_ceiling: v.get("has_ceiling")?.as_bool()?,
            };
            Some((format!("minecraft:{file}"), t))
        })
        .collect()
}

/// Vanilla's biomes' climates from the jar's data pack, by name.
fn biomes(jar: &Zip) -> HashMap<String, ruthenium_sim::biome::Climate> {
    const DIR: &str = "data/minecraft/worldgen/biome/";
    jar.with_prefix(DIR)
        .filter_map(|i| {
            let file = jar.name(i).strip_prefix(DIR)?.strip_suffix(".json")?;
            let v: serde_json::Value = serde_json::from_slice(&jar.read(i).ok()?).ok()?;
            Some((
                format!("minecraft:{file}"),
                ruthenium_sim::biome::Climate::from_json(&v)?,
            ))
        })
        .collect()
}

/// Vanilla's block transformers from the jar's data pack (`data/minecraft/block_transformer`).
fn block_transformers(jar: &Zip) -> Transformers {
    const DIR: &str = "data/minecraft/block_transformer/";
    let files: Vec<(String, std::borrow::Cow<'_, [u8]>)> = jar
        .with_prefix(DIR)
        .filter_map(|i| Some((jar.name(i).to_owned(), jar.read(i).ok()?)))
        .collect();
    Transformers::from_json_files(files)
}

/// Vanilla's enchantments from the jar's data pack (`data/minecraft/enchantment`).
fn enchantments(jar: &Zip) -> Enchantments {
    const DIR: &str = "data/minecraft/enchantment/";
    let files: Vec<(String, std::borrow::Cow<'_, [u8]>)> = jar
        .with_prefix(DIR)
        .filter_map(|i| Some((jar.name(i).to_owned(), jar.read(i).ok()?)))
        .collect();
    Enchantments::from_json_files(files)
}

/// Where the game's own data pack has its block tags. The mesher reads two: `bars`
/// (which bars and panes leave out faces against each other) and `blocks_fluid_flow`
/// (what a fluid's flow, and with it the turn of its texture, takes for a wall).
const BLOCK_TAGS: &str = "data/minecraft/tags/block/";

/// Adds the blocks of a block tag to `out`, with those of the tags it names.
fn block_tag(jar: &Zip, name: &str, out: &mut std::collections::HashSet<String>, depth: u32) {
    // No tag of the game's is nested this deep: one that names itself ends here.
    if depth > 16 {
        return;
    }
    let Some(tag) = jar
        .find(&format!("{BLOCK_TAGS}{name}.json"))
        .and_then(|i| jar.read(i).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    else {
        return;
    };
    let values = tag.get("values").and_then(|v| v.as_array());
    for v in values.into_iter().flatten() {
        // An entry is a name, or a name with a note that it may be missing.
        let Some(id) = v.as_str().or_else(|| v.get("id")?.as_str()) else {
            continue;
        };
        match id.strip_prefix('#') {
            Some(inner) => block_tag(
                jar,
                inner.strip_prefix("minecraft:").unwrap_or(inner),
                out,
                depth + 1,
            ),
            None => {
                out.insert(id.to_owned());
            }
        }
    }
}
/// The colour maps biomes take their grass and foliage colours from. The grass map's
/// default colour tints grass until biomes do.
const GRASS_MAP: &str = "textures/colormap/grass.png";
const FOLIAGE_MAP: &str = "textures/colormap/foliage.png";
const DRY_FOLIAGE_MAP: &str = "textures/colormap/dry_foliage.png";
/// The sky's pictures: the sun, the folder of the moon's phases, the End's sky and its flash.
const SUN: &str = "textures/environment/celestial/sun.png";
const MOON_DIR: &str = "textures/environment/celestial/moon/";
const END_SKY: &str = "textures/environment/end_sky.png";
const END_FLASH: &str = "textures/environment/celestial/end_flash.png";
/// The clouds' cells, and the pictures of rain and snow.
const CLOUDS: &str = "textures/environment/clouds.png";
const RAIN: &str = "textures/environment/rain.png";
const SNOW: &str = "textures/environment/snow.png";
/// What darkens the corners of the frame in the dark.
const VIGNETTE: &str = "textures/misc/vignette.png";
/// What is before a player's eyes in water.
const UNDERWATER: &str = "textures/misc/underwater.png";

/// Builds what drawing a world needs from the imported game in `game` and the resources
/// of `resources` (vanilla's pack, with a server's packs over it or not): the block atlas
/// with its mip levels, and every block state's baked model and drawing rules; the block
/// tags and the exported tables are the game's own. `max_texture` is the largest
/// texture the GPU takes.
/// `cancel` is looked at between the stages: once it is set, the build gives up
/// (`Err`) at the next one.
pub fn load_world_assets_from(
    game: &Path,
    resources: &Resources,
    max_texture: u32,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<WorldAssets, String> {
    let go_on = || {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            Err("cancelled".to_owned())
        } else {
            Ok(())
        }
    };
    let started = std::time::Instant::now();
    let version = ruthenium_prepare::supported_version();
    let imported = ruthenium_prepare::import::open(version, game)
        .ok_or("the game files are not imported; run `ruthenium prepare`")?;
    let def = ruthenium_assets::atlas::atlas_def("blocks").expect("a known atlas");
    let options = AtlasOptions {
        max_size: max_texture,
        ..AtlasOptions::default()
    };
    let mut atlas = ruthenium_assets::atlas::build(resources, def, &options)
        .map_err(|e| format!("the block atlas: {e}"))?;
    let stitched = started.elapsed();
    go_on()?;
    let models = BlockModels::bake(resources, &atlas);
    go_on()?;
    for w in &models.warnings {
        eprintln!("[ruthenium] block models: {w}");
    }
    // The pixel the game reads for a temperature of 0.5 and a downfall of 1
    // (`GrassColor.getDefaultColor`); its own stand-in where the map is missing.
    // Each picture as large as the GPU takes at most (and as its pack's limits allow).
    // (A file in another namespace is named `namespace:path`.)
    let colour_map = |file: &str| {
        resources
            .get(&Id::parse(file)?)
            .and_then(|r| r.image(max_texture).ok())
    };
    let grass_map = colour_map(GRASS_MAP);
    let grass_default = grass_map
        .as_ref()
        .filter(|map| map.width == 256 && map.height == 256)
        .map_or(0xFFFF_00FF, |map| map.get(127, 127));
    // What is held: every item definition's models, with the atlas of the items' own
    // pictures.
    let items_started = std::time::Instant::now();
    let item_atlas = ruthenium_assets::atlas::atlas_def("items").and_then(|def| {
        ruthenium_assets::atlas::build(resources, def, &options)
            .inspect_err(|e| eprintln!("[ruthenium] no item atlas: {e}"))
            .ok()
    });
    let items = item_atlas.as_ref().map(|item_atlas| {
            let models = ItemModels::bake(resources, &atlas, item_atlas, grass_map.as_ref());
            for w in &models.warnings {
                eprintln!("[ruthenium] item models: {w}");
            }
            let (meshes, quads) = models.counts();
            eprintln!(
                "[ruthenium] {} item definitions with {meshes} models of {quads} quads, item atlas {}x{}, in {:.0?}",
                models.len(),
                item_atlas.width,
                item_atlas.height,
                items_started.elapsed(),
            );
            block_entity::ItemAssets {
                models,
                atlas: SkyImage {
                    width: item_atlas.width,
                    height: item_atlas.height,
                    rgba: item_atlas.levels[0].to_rgba8(),
                },
            }
        });
    go_on()?;
    // The sun, the moon and the End's sky, as bytes of red, green, blue and alpha.
    let sky_image = |file: &str| {
        colour_map(file).map(|image| SkyImage {
            width: image.width,
            height: image.height,
            rgba: image
                .pixels
                .iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8])
                .collect(),
        })
    };
    let sky = SkyImages {
        sun: sky_image(SUN),
        moon: MOON_PHASES.map(|phase| sky_image(&format!("{MOON_DIR}{phase}.png"))),
        end_sky: sky_image(END_SKY),
        end_flash: sky_image(END_FLASH),
    };
    let underwater = sky_image(UNDERWATER);
    let pixels = |map: Option<Image>| map.map_or(Vec::new(), |m| m.pixels);
    let colour_maps = ColourMaps {
        grass: pixels(grass_map),
        foliage: pixels(colour_map(FOLIAGE_MAP)),
        dry_foliage: pixels(colour_map(DRY_FOLIAGE_MAP)),
    };
    let jar = Zip::open(&imported.client_jar).ok();
    let tags: Vec<(&str, std::collections::HashSet<String>)> = ["bars", "blocks_fluid_flow"]
        .into_iter()
        .map(|name| {
            let mut blocks = std::collections::HashSet::new();
            if let Some(jar) = &jar {
                block_tag(jar, name, &mut blocks, 0);
            }
            (name, blocks)
        })
        .collect();
    let exports = ruthenium_prepare::exporters::exports_dir(&imported);
    let paintings = ruthenium_assets::atlas::atlas_def("paintings").and_then(|def| {
        let painting_atlas = ruthenium_assets::atlas::build(resources, def, &options)
            .inspect_err(|e| eprintln!("[ruthenium] no paintings atlas: {e}"))
            .ok()?;
        let sprites = painting_atlas
            .sprites
            .iter()
            .map(|(id, s)| {
                (
                    id.to_string(),
                    s.uv(painting_atlas.width, painting_atlas.height),
                )
            })
            .collect();
        let missing = painting_atlas
            .missing()
            .uv(painting_atlas.width, painting_atlas.height);
        Some(block_entity::PaintingAssets {
            atlas: SkyImage {
                width: painting_atlas.width,
                height: painting_atlas.height,
                rgba: painting_atlas.levels[0].to_rgba8(),
            },
            sprites,
            missing,
        })
    });
    go_on()?;
    let mut block_entities = block_entity_assets(&exports, resources, &sky_image)
        .inspect_err(|e| eprintln!("[ruthenium] no block entities: {e}; run `ruthenium prepare`"))
        .ok();
    if let Some(b) = &mut block_entities {
        b.items = items;
        b.paintings = paintings;
    }
    // What particles are drawn from: their own atlas, each kind's pictures in it, and
    // the pictures of the items' pieces (in the two atlases above).
    let particles = ruthenium_assets::particle::ParticleSprites::load(
        resources,
        &atlas,
        item_atlas.as_ref(),
        &options,
    )
    .inspect_err(|e| eprintln!("[ruthenium] no particles: {e}"))
    .ok();
    if let Some(p) = &particles {
        for w in p.warnings.iter().take(8) {
            eprintln!("[ruthenium] particles: {w}");
        }
        eprintln!(
            "[ruthenium] particle atlas {}x{}, {} kinds with pictures",
            p.atlas.width,
            p.atlas.height,
            p.sets.iter().filter(|s| !s.is_empty()).count(),
        );
    }
    go_on()?;
    let fluids = ruthenium_render::terrain::FluidModels::from_atlas(&atlas);
    let table = BlockTable::load(&exports, models, fluids, grass_default, &|tag, block| {
        tags.iter()
            .any(|(name, blocks)| *name == tag && blocks.contains(block))
    })
    .map_err(|e| format!("{e}; run `ruthenium prepare`"))?;
    let animations = AtlasAnimations::take(&mut atlas);
    let atlas_levels: Vec<Vec<u8>> = atlas.levels.into_iter().map(|l| l.to_rgba8()).collect();
    eprintln!(
        "[ruthenium] world assets in {:.0?}: block atlas {}x{} with {} levels ({:.1} MiB, {:.0?}), {} of {} block states drawn from {} model parts",
        started.elapsed(),
        atlas.width,
        atlas.height,
        atlas_levels.len(),
        atlas_levels.iter().map(Vec::len).sum::<usize>() as f64 / f64::from(1 << 20),
        stitched,
        table.drawn_states(),
        ruthenium_data::v26_3::blocks::STATE_COUNT,
        table.part_count(),
    );
    go_on()?;
    // The GUI's sprites, which the HUD is made of.
    let gui = ruthenium_assets::atlas::atlas_def("gui").and_then(|def| {
        ruthenium_assets::atlas::build(resources, def, &options)
            .inspect_err(|e| eprintln!("[ruthenium] no GUI atlas, so no HUD: {e}"))
            .ok()
    });
    // The marks on maps, drawn texel by texel (see ruthenium_ui's map module).
    let map_decorations = ruthenium_assets::atlas::atlas_def("map_decorations").and_then(|def| {
        ruthenium_assets::atlas::build(resources, def, &options)
            .inspect_err(|e| eprintln!("[ruthenium] no map decorations: {e}"))
            .ok()
            .map(|a| ruthenium_ui::hud::MapDecorationSprites::from_atlas(&a))
    });
    // The cracks in a block being broken, a picture for each stage.
    let cracks = (0..ruthenium_render::CRACK_STAGES)
        .map(|stage| {
            sky_image(&format!("textures/block/destroy_stage_{stage}.png")).unwrap_or(SkyImage {
                width: 0,
                height: 0,
                rgba: Vec::new(),
            })
        })
        .collect();
    let assets = WorldAssets {
        table: Arc::new(table),
        atlas_width: atlas.width,
        atlas_height: atlas.height,
        atlas_levels,
        animations,
        underwater,
        colour_maps,
        sky,
        // Its cells here, on the reload's thread: a pack's picture may be large.
        clouds: sky_image(CLOUDS).and_then(|i| {
            ruthenium_render::clouds::CloudCells::from_rgba(i.width, i.height, &i.rgba)
        }),
        rain: sky_image(RAIN),
        snow: sky_image(SNOW),
        block_entities,
        cracks,
        gui,
        vignette: sky_image(VIGNETTE),
        containers: ruthenium_ui::hud::BACKGROUNDS
            .iter()
            .filter_map(|n| {
                let image = sky_image(&ruthenium_ui::hud::background_path(n))?;
                Some(((*n).to_owned(), image))
            })
            .collect(),
        particles,
        map_decorations,
    };
    // Drop clean file-backed pages of the client jar and zip packs from process RSS now
    // that world asset decoding has finished (later on-demand reads re-fault only their page).
    resources.release_pages();
    Ok(assets)
}

/// The models block entities are drawn from, and their pictures (read by `image`, from a
/// file's path in the pack).
fn block_entity_assets(
    exports: &Path,
    resources: &Resources,
    image: &dyn Fn(&str) -> Option<SkyImage>,
) -> Result<BlockEntityAssets, String> {
    let file = exports.join(ruthenium_prepare::exporters::MODEL_LAYERS);
    let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let anim_file = exports.join(ruthenium_prepare::exporters::ANIMATIONS);
    let anim_bytes =
        std::fs::read(&anim_file).map_err(|e| format!("{}: {e}", anim_file.display()))?;
    let models = ModelSet::with_animations(
        &ruthenium_prepare::exporters::read_model_layers(&bytes)?,
        ruthenium_prepare::exporters::read_animations(&anim_bytes)?,
    )?;
    // Cap extra entity/equipment/trim/palette texture counts so an untrusted pack cannot
    // exhaust TextureTable slots or Vulkan allocations during reload.
    const MAX_EXTRA_TEXTURES_PER_DIR: usize = 256;
    const MAX_PALETTE_COLOURS: u64 = 256;
    // The trims' pictures together are held to an atlas's worth (`Limits::trim_texels`:
    // vanilla stitches them all into one), each to the pack's limits on pictures: a pack
    // may draw a few of them finely, as vanilla allows.
    let mut trim_texels_left = resources.limits().trim_texels;

    let mut paths = block_entity::texture_paths();
    for folder in [block_entity::BANNER_DIR, block_entity::SHIELD_DIR] {
        if resources.cancelled() {
            return Err("the load was cancelled".into());
        }
        // In every namespace: a server's own patterns have their pictures in theirs.
        let dir = format!("textures/entity/{folder}");
        paths.extend(
            listed_short(
                resources.list(&dir, |p| p.ends_with(".png")).keys(),
                "textures/entity",
                ".png",
                MAX_EXTRA_TEXTURES_PER_DIR,
            )
            .into_iter()
            .map(|(_, path)| path),
        );
    }
    let textures = paths
        .into_iter()
        .filter_map(|path| {
            if resources.cancelled() {
                return None;
            }
            let picture = image(&entity_file(&path))?;
            Some((path, picture))
        })
        .collect();
    // What is worn: every equipment asset, the pictures of its layers, and the trims with
    // their palettes, in every namespace (`FileToIdConverter.json("equipment")` lists
    // them all: a server's own armour is in its own).
    let listed = |dir: &str, suffix: &str| -> Vec<(Id, String)> {
        listed_short(
            resources.list(dir, |p| p.ends_with(suffix)).keys(),
            dir,
            suffix,
            MAX_EXTRA_TEXTURES_PER_DIR,
        )
    };
    let json = |id: &Id| -> Option<serde_json::Value> { resources.get(id)?.json().ok() };
    let equipment_files: Vec<(String, serde_json::Value)> = listed("equipment", ".json")
        .into_iter()
        .filter_map(|(id, name)| Some((name, json(&id)?)))
        .collect();
    let equipment = EquipmentSet::new(equipment_files.iter().map(|(n, v)| (n.as_str(), v)));
    let mut textures: Vec<(String, SkyImage)> = textures;
    for dir in [
        equipment::HUMANOID_DIR,
        equipment::LEGGINGS_DIR,
        equipment::WINGS_DIR,
    ] {
        for (_, name) in listed(&format!("textures/entity/{dir}"), ".png") {
            if resources.cancelled() {
                return Err("the load was cancelled".into());
            }
            let path = equipment::under(dir, &name);
            if let Some(picture) = image(&entity_file(&path)) {
                textures.push((path, picture));
            }
        }
    }
    let mut trims = Vec::new();
    for kind in ["humanoid", "humanoid_leggings"] {
        let dir = format!("textures/trims/entity/{kind}");
        for (id, name) in listed(&dir, ".png") {
            if resources.cancelled() {
                return Err("the load was cancelled".into());
            }
            let Some(picture) = image(&id.to_string()) else {
                continue;
            };
            if !take_trim_texels(&mut trim_texels_left, picture.width, picture.height) {
                eprintln!(
                    "[ruthenium] {}: past the trims' {} texels; not drawn",
                    id.path(),
                    resources.limits().trim_texels
                );
                continue;
            }
            // The palette its colours are of, from its metadata (bounded by mcmeta_bytes).
            let palette = resources
                .get(&id)
                .and_then(|r| r.metadata().ok())
                .and_then(|m| {
                    let id = m
                        .section("palette")?
                        .get("base_palette")?
                        .as_str()?
                        .to_owned();
                    Some(equipment::short_id(&id)?.to_owned())
                });
            trims.push((
                equipment::under(&format!("trims/entity/{kind}"), &name),
                picture,
                palette,
            ));
        }
    }
    let palettes = listed("textures/palettes", ".png")
        .into_iter()
        .filter_map(|(id, name)| {
            if resources.cancelled() {
                return None;
            }
            let picture = image(&id.to_string())?;
            if u64::from(picture.width) * u64::from(picture.height) > MAX_PALETTE_COLOURS {
                return None;
            }
            Some((name, picture))
        })
        .collect();
    let mut mob_textures: Vec<(String, SkyImage)> = Vec::new();
    for path in ruthenium_render::block_entity::renderer::mob_texture_paths() {
        if resources.cancelled() {
            return Err("the load was cancelled".into());
        }
        if let Some(picture) = image(&format!("textures/entity/{path}.png")) {
            mob_textures.push((path, picture));
        }
    }
    for dir in ruthenium_render::block_entity::renderer::MOB_EQUIPMENT_DIRS {
        for (_, name) in listed(&format!("textures/entity/{dir}"), ".png") {
            if resources.cancelled() {
                return Err("the load was cancelled".into());
            }
            let path = equipment::under(dir, &name);
            if let Some(picture) = image(&entity_file(&path)) {
                mob_textures.push((path, picture));
            }
        }
    }
    let villager_hats = ruthenium_render::block_entity::renderer::villager_hat_paths()
        .into_iter()
        .filter_map(|path| {
            let id = Id::minecraft(&format!("textures/entity/{path}.png"))?;
            let meta = resources.get(&id)?.metadata().ok()?;
            let hat = meta.section("villager")?.get("hat")?.as_str()?;
            Some((path, VillagerHat::parse(hat)))
        })
        .collect();
    let font = Font::load_with(
        resources,
        &Id::minecraft("default").expect("a valid id"),
        crate::language::font_options(),
    );
    for w in &font.warnings {
        eprintln!("[ruthenium] {w}");
    }
    let alt_font = Font::load(resources, &Id::minecraft("alt").expect("a valid id"));
    let mut lang = resources
        .get(&Id::minecraft(LANG_PATH).expect("a valid id"))
        .and_then(|r| ruthenium_assets::lang::read(&r).ok())
        .unwrap_or_default();
    ruthenium_assets::lang::apply_deprecated(resources, &mut lang);
    Ok(BlockEntityAssets {
        models,
        textures,
        mob_textures,
        villager_hats,
        font,
        alt_font,
        lang,
        shadow: image("textures/misc/shadow.png"),
        equipment,
        trims,
        palettes,
        glint: [
            image("textures/misc/enchanted_glint_armor.png"),
            image("textures/misc/enchanted_glint_item.png"),
        ],
        gui_glint_shield: gui_glint_shield_place(resources),
        items: None,
        paintings: None,
    })
}

/// Where the picture of a shield without patterns is in the atlas the game stitches of
/// the shields' pictures (`atlases/shield_patterns.json`), as u0, v0, u1, v1: the game
/// reads an enchanted shield's glint by its coordinates there.
fn gui_glint_shield_place(resources: &Resources) -> Option<[f32; 4]> {
    let def = ruthenium_assets::atlas::atlas_def("shield_patterns")?;
    let atlas = ruthenium_assets::atlas::build(resources, def, &AtlasOptions::default()).ok()?;
    let sprite = atlas.sprite(&Id::minecraft("entity/shield/shield_base_nopattern")?)?;
    Some(sprite.uv(atlas.width, atlas.height))
}

/// The files of `listed` (below `dir`, ending in `suffix`), each with its name below
/// `dir` without the suffix, short (`diamond`, `custom:ruby`: see
/// `equipment::short_id`): the game's own namespace first, then the others in order, at
/// most `most` together, so a pack's many files in other namespaces can't crowd out the
/// game's own.
fn listed_short<'a>(
    listed: impl Iterator<Item = &'a Id> + Clone,
    dir: &str,
    suffix: &str,
    most: usize,
) -> Vec<(Id, String)> {
    let own = listed.clone().filter(|id| id.namespace() == "minecraft");
    let others = listed.filter(|id| id.namespace() != "minecraft");
    own.chain(others)
        .filter_map(|id| {
            let below = id.path().strip_prefix(dir)?.strip_prefix('/')?;
            let below = below.strip_suffix(suffix)?;
            let name = if id.namespace() == "minecraft" {
                below.to_owned()
            } else {
                format!("{}:{below}", id.namespace())
            };
            Some((id.clone(), name))
        })
        .take(most)
        .collect()
}

/// The file of an entity's picture keyed `path` (below `textures/entity`, short:
/// `equipment/humanoid/diamond`, `custom:equipment/humanoid/ruby`).
fn entity_file(path: &str) -> String {
    format!("{}.png", equipment::under("textures/entity", path))
}

/// Takes a trim picture of `width` by `height` from what the trims' pictures have left
/// (`Limits::trim_texels`), or says it doesn't fit and takes nothing.
fn take_trim_texels(left: &mut u64, width: u32, height: u32) -> bool {
    match left.checked_sub(u64::from(width) * u64::from(height)) {
        Some(rest) => {
            *left = rest;
            true
        }
        None => false,
    }
}

/// The longest side a camera overlay's picture may have (vanilla's are 256).
const OVERLAY_MAX_SIDE: u32 = 2048;

/// A camera overlay's picture from `resources` (see [`Joiner::overlay_picture`]): read
/// while the game plays, not from a load's budget.
fn overlay_picture(resources: &Resources, file: &str) -> Option<ruthenium_render::OverlayImage> {
    let r = resources.get(&Id::parse(file)?)?;
    let png = r.read_on_demand().ok()?;
    let side = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
    let (width, height) = (side(16)?, side(20)?);
    if width == 0 || height == 0 || width > OVERLAY_MAX_SIDE || height > OVERLAY_MAX_SIDE {
        return None;
    }
    let image = ruthenium_assets::image::Image::decode_png(&png).ok()?;
    let meta = r.metadata().ok().and_then(|m| m.texture().ok().flatten());
    Some(ruthenium_render::OverlayImage {
        image: SkyImage {
            width: image.width,
            height: image.height,
            rgba: image.to_rgba8(),
        },
        blur: meta.is_some_and(|t| t.blur),
        clamp: meta.is_some_and(|t| t.clamp),
    })
}

/// The game's language as [`Joiner`] keeps it.
#[derive(Debug, Default)]
struct LanguageState {
    /// The language chosen (`en_us` until said).
    code: String,
    /// Whether it has been read since it was chosen.
    started: bool,
    /// The game's own resources' language, and the packs' in use (with them).
    vanilla: Option<Arc<crate::language::Loaded>>,
    server: Option<Arc<crate::language::Loaded>>,
    stack: Option<(Arc<Resources>, usize)>,
    /// English from the game's jar, until a language is read.
    english: Option<Arc<HashMap<String, String>>>,
    loading: Option<JoinHandle<LanguageRead>>,
    /// Chosen again while it was being read: read once more after.
    again: bool,
    generation: u64,
}

/// What the language's thread read: the game's own, and the packs' in use.
type LanguageRead = (
    Option<crate::language::Loaded>,
    Option<(Arc<Resources>, crate::language::Loaded)>,
);

impl LanguageState {
    fn in_use(&self) -> Option<&crate::language::Loaded> {
        self.server.as_deref().or(self.vanilla.as_deref())
    }
}

/// Starts joining servers: loads the game data on a thread meanwhile.
#[derive(Debug)]
pub struct Joiner {
    data: Data,
    game: Option<PathBuf>,
    skins: Option<SkinLoader>,
    /// The packs of the last resource reload, for the skins' loader (none: vanilla's).
    skin_resources: Option<Arc<Resources>>,
    /// The game's language: the one chosen, read from the packs in use.
    language: LanguageState,
    /// For the services' discovery document (online logins) and the skins.
    cache_dir: Option<PathBuf>,
    /// Where the sessions' sounds go.
    sound: ruthenium_audio::SoundHandle,
    /// The options the server is told of at login (`Options.buildPlayerInformation`).
    pub information: ClientInformation,
    /// The signed-in profile's chat key pair, with the access token it is fetched with
    /// (kept across sessions, as vanilla keeps it for the game's run).
    #[cfg(not(feature = "dev-offline"))]
    profile_keys: Option<(String, Arc<ProfileKeySource>)>,
    /// Mojang's services' public keys, fetched from the start as the game fetches them
    /// (none: other players' chat keys aren't checked, and their messages can't be).
    services_keys: Option<Arc<dyn ruthenium_sim::secure_chat::ServicesKeys>>,
}

#[derive(Debug)]
enum Data {
    Loading(JoinHandle<GameData>),
    Ready(Arc<GameData>),
}

impl Joiner {
    /// `game`: the imported game files; `cache_dir`: for the services' discovery document
    /// and the skins.
    pub fn new(game: Option<PathBuf>, cache_dir: Option<PathBuf>) -> Joiner {
        let data = match game.clone() {
            Some(dir) => match std::thread::Builder::new()
                .name("game-data".into())
                .spawn(move || GameData::load(&dir))
            {
                Ok(h) => Data::Loading(h),
                Err(_) => Data::Ready(Arc::default()),
            },
            None => Data::Ready(Arc::default()),
        };
        Joiner {
            data,
            game,
            skins: None,
            skin_resources: None,
            language: LanguageState::default(),
            cache_dir,
            sound: ruthenium_audio::SoundHandle::off(),
            information: ClientInformation::default(),
            #[cfg(not(feature = "dev-offline"))]
            profile_keys: None,
            services_keys: None,
        }
    }

    /// Starts fetching the services' public keys (the game's `Services`, made as it
    /// starts), for the sessions it starts from then on.
    pub fn start_services_keys(&mut self) {
        let discovery = self.cache_dir.as_deref().map(|d| d.join("discovery.json"));
        let keys = ruthenium_auth::services_keys::ServicesKeys::start(
            Box::new(ruthenium_auth::UreqHttp::new()),
            discovery,
        );
        self.services_keys = Some(Arc::new(ServicesKeys(keys)));
    }

    /// The game data, if it has loaded (without waiting for it).
    pub fn data_if_ready(&mut self) -> Option<Arc<GameData>> {
        if matches!(&self.data, Data::Loading(h) if !h.is_finished()) {
            return None;
        }
        Some(self.data())
    }

    /// Where the sessions it starts play their sounds.
    pub fn set_sound(&mut self, sound: ruthenium_audio::SoundHandle) {
        self.sound = sound;
    }

    /// What loads the skins of players, once a world is entered.
    pub fn skins(&mut self) -> &SkinLoader {
        self.skins.get_or_insert_with(|| {
            let loader = SkinLoader::new(self.game.clone(), self.cache_dir.clone());
            if let Some(r) = &self.skin_resources {
                loader.set_resources(r.clone());
            }
            loader
        })
    }

    /// The packs a resource reload put in use, which profiles' own pictures (a
    /// mannequin's `texture`) are read from (`ClientAsset.ResourceTexture`, through the
    /// resource manager).
    pub fn set_skin_resources(&mut self, resources: Arc<Resources>) {
        if let Some(s) = &self.skins {
            s.set_resources(resources.clone());
        }
        self.skin_resources = Some(resources);
    }

    /// A camera overlay's picture (a file such as
    /// `minecraft:textures/misc/spyglass_scope.png`), read from the packs the last
    /// resource reload put in use (vanilla's until there is one), with its `.mcmeta`'s
    /// `blur` and `clamp`; `None` where the packs have none.
    pub fn overlay_picture(&self, file: &str) -> Option<ruthenium_render::OverlayImage> {
        let resources = match &self.skin_resources {
            Some(r) => r.clone(),
            None => crate::game_files::vanilla(self.game.as_deref()?).ok()?,
        };
        overlay_picture(&resources, file)
    }

    /// The imported game's folder.
    pub fn game(&self) -> Option<PathBuf> {
        self.game.clone()
    }

    /// Where the sessions' sounds go.
    pub fn sound(&self) -> &ruthenium_audio::SoundHandle {
        &self.sound
    }

    /// The language a reload read from the packs it put in use (`resources`, the top
    /// `server` of them a server's), or vanilla's own again (`None`). Read again
    /// where it is not of the language chosen now.
    pub fn set_server_language(
        &mut self,
        read: Option<(crate::language::Loaded, Arc<Resources>, usize)>,
    ) {
        let l = &mut self.language;
        l.generation += 1;
        match read {
            Some((loaded, resources, server)) => {
                let stale = loaded.code != l.code;
                l.server = Some(Arc::new(loaded));
                l.stack = Some((resources, server));
                if stale {
                    self.read_language();
                }
            }
            None => {
                l.server = None;
                l.stack = None;
            }
        }
    }

    /// Chooses the game's language (`LanguageManager.setSelected`, then the reload):
    /// it is read on a thread, the game's own resources' and the packs' in use, and is
    /// in use once [`Joiner::poll_language`] says so. The first call reads it at
    /// start-up.
    pub fn set_language(&mut self, code: &str) {
        if self.language.code == code && self.language.started {
            return;
        }
        self.language.code = code.to_owned();
        self.read_language();
    }

    /// The language chosen (its code).
    pub fn language_code(&self) -> &str {
        &self.language.code
    }

    fn read_language(&mut self) {
        let l = &mut self.language;
        l.started = true;
        if l.loading.is_some() {
            l.again = true;
            return;
        }
        let Some(game) = self.game.clone() else {
            return;
        };
        let code = l.code.clone();
        let stack = l.stack.clone();
        let read = move || {
            let vanilla = crate::language::load_vanilla(&game, &code)
                .map_err(|e| eprintln!("[ruthenium] the game's language can't be read: {e}"))
                .ok();
            let packs = stack.map(|(resources, server)| {
                let loaded = crate::language::load(&resources, &code, server);
                (resources, loaded)
            });
            (vanilla, packs)
        };
        l.loading = std::thread::Builder::new()
            .name("language".into())
            .spawn(read)
            .ok();
    }

    /// Puts the language read on its thread in use, once it is: whether it changed.
    pub fn poll_language(&mut self) -> bool {
        let l = &mut self.language;
        if !l.loading.as_ref().is_some_and(JoinHandle::is_finished) {
            return false;
        }
        let Some(Ok((vanilla, packs))) = l.loading.take().map(JoinHandle::join) else {
            return false;
        };
        if let Some(v) = vanilla {
            l.vanilla = Some(Arc::new(v));
        }
        // (Of packs no longer in use: a reload since brought its own.)
        if let Some((resources, loaded)) = packs
            && l.stack
                .as_ref()
                .is_some_and(|(r, _)| Arc::ptr_eq(r, &resources))
        {
            l.server = Some(Arc::new(loaded));
        }
        l.generation += 1;
        if std::mem::take(&mut l.again) {
            self.read_language();
        }
        true
    }

    /// Moves whenever the language in use changes.
    pub fn language_generation(&self) -> u64 {
        self.language.generation
    }

    /// The language in use: the packs' in use (a server's over the player's over
    /// vanilla's), else vanilla's own; until one is read, English from the game's jar.
    /// Server messages, the HUD and the menus read it.
    pub fn server_lang(&mut self) -> Arc<HashMap<String, String>> {
        if let Some(l) = self.language.in_use() {
            return l.lang.clone();
        }
        if self.language.english.is_none() {
            self.language.english = Some(Arc::new(self.data().lang.clone()));
        }
        self.language.english.clone().unwrap_or_default()
    }

    /// The same without waiting for the game's data.
    pub fn lang_if_ready(&mut self) -> Option<Arc<HashMap<String, String>>> {
        if self.language.in_use().is_some() || self.data_if_ready().is_some() {
            return Some(self.server_lang());
        }
        None
    }

    /// The languages the packs in use offer (`getLanguages`), and whether the language
    /// in use runs right to left; English alone until they are read.
    pub fn languages(&self) -> (ruthenium_assets::lang::Languages, bool) {
        self.language
            .in_use()
            .map_or_else(Default::default, |l| (l.languages.clone(), l.rtl))
    }

    /// The game data, waiting for it if it is still loading.
    pub fn data(&mut self) -> Arc<GameData> {
        if let Data::Loading(_) = &self.data {
            let Data::Loading(h) = std::mem::replace(&mut self.data, Data::Ready(Arc::default()))
            else {
                unreachable!()
            };
            self.data = Data::Ready(Arc::new(h.join().unwrap_or_default()));
        }
        match &self.data {
            Data::Ready(d) => d.clone(),
            Data::Loading(_) => unreachable!(),
        }
    }

    /// Starts a session with the server at `address` (as typed), whose server list entry
    /// says `packs` of its resource packs, or says why it can't.
    pub fn join(
        &mut self,
        address: &str,
        accounts: &Accounts,
        packs: ruthenium_net::server_list::PackStatus,
    ) -> Result<Session, String> {
        let address = ruthenium_net::ServerAddress::parse(address);
        self.start(address, None, accounts, packs, KeptPacks::default())
    }

    /// Follows a transfer: a session with the server it names, carrying its state, as
    /// the same player; `packs` is still the setting of the server list entry joined
    /// first (vanilla hands the same `ServerData` on,
    /// `ClientCommonPacketListenerImpl.java:326`). The server packs a transfer in play
    /// kept go on into the new session.
    pub fn join_transfer(
        &mut self,
        transfer: Transfer,
        accounts: &Accounts,
        packs: ruthenium_net::server_list::PackStatus,
    ) -> Result<Session, String> {
        self.start(
            transfer.to,
            Some(transfer.state),
            accounts,
            packs,
            transfer.packs,
        )
    }

    fn start(
        &mut self,
        address: ruthenium_net::ServerAddress,
        transfer: Option<ruthenium_net::connection::TransferState>,
        accounts: &Accounts,
        packs: ruthenium_net::server_list::PackStatus,
        kept: KeptPacks,
    ) -> Result<Session, String> {
        let (identity, auth, local_only) = self.who(accounts)?;
        let profile_keys = self.profile_keys(accounts);
        let data = self.data();
        Session::start(SessionOptions {
            connect: ConnectOptions {
                address,
                identity,
                auth,
                brand: BRAND.into(),
                channels: vec![ruthenium_sim::policy::CHANNEL.into()],
                information: self.information.clone(),
                local_only,
                transfer,
            },
            known_packs: data.known_packs.clone(),
            physics: data.physics.clone(),
            sound: ruthenium_sim::sound::GameSounds::new(
                self.sound.clone(),
                data.block_sounds.clone(),
            ),
            profile_keys,
            services_keys: self.services_keys.clone(),
            server_packs: ServerPackSetup {
                status: packs,
                cache_dir: self.cache_dir.as_deref().map(|d| d.join(SERVER_PACKS_DIR)),
                check: Arc::new(crate::resource_reload::is_loadable),
                kept,
            },
        })
        .map_err(|e| format!("couldn't start the connection: {e}"))
    }

    /// Development builds sign no chat.
    #[cfg(feature = "dev-offline")]
    fn profile_keys(
        &mut self,
        _: &Accounts,
    ) -> Option<Arc<dyn ruthenium_sim::chat::ProfileKeySource>> {
        None
    }

    /// The signed-in account's chat key pair (`Minecraft.getProfileKeyPairManager`): the
    /// same while the account's access token is.
    #[cfg(not(feature = "dev-offline"))]
    fn profile_keys(
        &mut self,
        accounts: &Accounts,
    ) -> Option<Arc<dyn ruthenium_sim::chat::ProfileKeySource>> {
        let session = accounts.session()?;
        if !self
            .profile_keys
            .as_ref()
            .is_some_and(|(token, _)| *token == session.access_token)
        {
            let cache = self.cache_dir.as_deref().map(|d| d.join("discovery.json"));
            let signed_in = session.clone();
            let fetch = Arc::new(move || {
                let mut auth = ruthenium_auth::Auth::new();
                if let Some(c) = &cache {
                    auth = auth.with_discovery_cache(c);
                }
                auth.certificates(&signed_in)
            });
            let keys = ProfileKeySource(ruthenium_auth::ProfileKeys::new(fetch));
            self.profile_keys = Some((session.access_token.clone(), Arc::new(keys)));
        }
        let keys: Arc<dyn ruthenium_sim::chat::ProfileKeySource> =
            self.profile_keys.as_ref()?.1.clone();
        Some(keys)
    }

    /// Development builds join as an offline player, only on this machine or the local
    /// network: `RUTHENIUM_OFFLINE_NAME`, else the account's name, else "Developer".
    #[cfg(feature = "dev-offline")]
    fn who(&self, accounts: &Accounts) -> Result<(Identity, Auth, bool), String> {
        let name = std::env::var("RUTHENIUM_OFFLINE_NAME")
            .ok()
            .or_else(|| accounts.session().map(|s| s.profile.name.clone()))
            .or_else(|| accounts.list().first().map(|a| a.name.clone()))
            .unwrap_or_else(|| "Developer".into());
        if !valid_name(&name) {
            return Err(format!("{name:?} isn't a valid player name"));
        }
        eprintln!("[ruthenium] {DEV_OFFLINE_MARKER}: joining offline as {name}");
        let id = ruthenium_net::crypt::offline_uuid(&name);
        Ok((Identity { name, id }, Auth::Offline, true))
    }

    /// Release builds join as the signed-in account, with its session.
    #[cfg(not(feature = "dev-offline"))]
    fn who(&self, accounts: &Accounts) -> Result<(Identity, Auth, bool), String> {
        let Some(session) = accounts.session() else {
            return Err(match accounts.status() {
                crate::account::AccountStatus::Checking(_) => {
                    "Still signing in, try again in a moment".into()
                }
                crate::account::AccountStatus::Failed { reason, .. } => {
                    format!("Not signed in: {reason}")
                }
                _ => "Sign in with a Microsoft account to play on servers".into(),
            });
        };
        let id = u128::from_str_radix(&session.profile.id, 16)
            .map_err(|_| "the account's profile id isn't a UUID".to_owned())?;
        let join = ruthenium_auth::ServerJoin::new(
            session,
            self.cache_dir
                .as_deref()
                .map(|d| d.join("discovery.json"))
                .as_deref(),
        );
        Ok((
            Identity {
                name: session.profile.name.clone(),
                id,
            },
            Auth::Online(Arc::new(Join(join))),
            false,
        ))
    }
}

/// A name a server accepts (`StringUtil.isValidPlayerName`): at most 16 characters,
/// printable ASCII without spaces.
#[cfg(feature = "dev-offline")]
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 16 && name.bytes().all(|b| (33..127).contains(&b))
}

#[cfg(not(feature = "dev-offline"))]
struct Join(ruthenium_auth::ServerJoin);

/// The services' keys, as sessions check players' chat keys with them. Each look waits
/// for the first fetch to be done, as the game's does.
#[derive(Debug)]
struct ServicesKeys(ruthenium_auth::services_keys::ServicesKeys);

impl ruthenium_sim::secure_chat::ServicesKeys for ServicesKeys {
    fn can_validate(&self) -> bool {
        self.0.get().has_certificate_keys()
    }

    fn verify_profile_key(&self, payload: &[u8], signature: &[u8]) -> Option<bool> {
        self.0.get().verify_certificate(payload, signature)
    }
}

/// The account's key pairs, as sessions take them.
#[cfg(not(feature = "dev-offline"))]
#[derive(Debug)]
struct ProfileKeySource(ruthenium_auth::ProfileKeys);

#[cfg(not(feature = "dev-offline"))]
impl ruthenium_sim::chat::ProfileKeySource for ProfileKeySource {
    fn prepare(&self) {
        self.0.prepare();
    }

    fn poll(&self) -> ruthenium_sim::chat::KeyPoll {
        use ruthenium_sim::chat::{KeyPoll, ProfileKeys};
        match self.0.poll() {
            None => KeyPoll::Pending,
            Some(pair) => KeyPoll::Ready(pair.map(|p| {
                Arc::new(ProfileKeys {
                    private_key: p.private_key.clone(),
                    public_key: p.public_key.clone(),
                    key_signature: p.key_signature.clone(),
                    expires_at: p.expires_at,
                    refresh_after: p.refresh_after,
                })
            })),
        }
    }

    fn should_refresh(&self) -> bool {
        self.0.should_refresh()
    }
}

#[cfg(not(feature = "dev-offline"))]
impl ruthenium_net::connection::SessionJoin for Join {
    fn join(&self, server_hash: &str) -> Result<(), String> {
        self.0.join(server_hash).map_err(|e| e.to_string())
    }
}

/// The connecting screen's line for `stage` (vanilla's `connect.*`).
pub fn stage_text(stage: Stage) -> std::borrow::Cow<'static, str> {
    let (key, english) = match stage {
        Stage::Connecting => ("connect.connecting", "Connecting to the server..."),
        Stage::Transferring => ("connect.transferring", "Transferring to new server..."),
        Stage::Authorizing => ("connect.authorizing", "Logging in..."),
        Stage::Encrypting => ("connect.encrypting", "Encrypting..."),
        Stage::Negotiating => ("connect.negotiating", "Negotiating..."),
        Stage::Joining => ("connect.joining", "Joining world..."),
    };
    ruthenium_ui::lang::tr(key, english)
}

/// The disconnected screen's title and reason; `transferred`: the session followed a
/// transfer (vanilla's `connect.failed.transfer` when its login fails,
/// `ConnectScreen.java:68`, `ClientHandshakePacketListenerImpl.java:206`).
pub fn closed_text(
    c: &Closed,
    lang: &HashMap<String, String>,
    transferred: bool,
) -> (String, String) {
    let (key, english) = match (c.during_login, transferred) {
        (true, false) => ("connect.failed", "Failed to connect to the server"),
        (true, true) => (
            "connect.failed.transfer",
            "Connection failed while transferring to the server",
        ),
        (false, _) => ("disconnect.lost", "Connection Lost"),
    };
    let title = lang.get(key).map_or(english, String::as_str);
    let reason = match &c.reason {
        // Vanilla reads it leniently; what doesn't parse shows as it is.
        Reason::Json(j) => match serde_json::from_str::<serde_json::Value>(j) {
            Ok(v) => StyledText::from_json_in(&v, lang).plain(),
            Err(_) => j.clone(),
        },
        Reason::Text(t) => StyledText::from_nbt_in(t, lang).plain(),
        Reason::Local(l) => l.to_string(),
    };
    (title.into(), reason)
}

/// A text component from the server (a death message, say) as plain text, translated
/// with the game's `en_us.json`.
pub fn plain_text(t: &ruthenium_protocol::nbt::Tag, lang: &HashMap<String, String>) -> String {
    StyledText::from_nbt_in(t, lang).plain()
}

/// Whether the session ended because the player left (no screen to show).
pub fn left_on_purpose(c: &Closed) -> bool {
    c.reason == Reason::Local(Local::Closed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruthenium_protocol::nbt::Tag;

    /// A camera overlay's picture is the packs' (a server's scope over vanilla's, an
    /// item's own in its namespace), sampled as its `.mcmeta` says; one the packs lack,
    /// or one too large, is none.
    #[test]
    fn camera_overlays_are_read_from_the_packs_in_use() {
        use ruthenium_assets::image::argb;
        let dir = std::env::temp_dir().join(format!("ruthenium-overlays-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = |w, h, c| {
            let mut i = Image::new(w, h);
            i.set(0, 0, c);
            i.encode_png()
        };
        let zip = dir.join("pack.zip");
        std::fs::write(
            &zip,
            crate::test_zip::zip(&[
                (
                    "pack.mcmeta",
                    br#"{"pack":{"description":"t","min_format":97,"max_format":97}}"#,
                ),
                (
                    "assets/minecraft/textures/misc/spyglass_scope.png",
                    &png(4, 4, argb(255, 40, 50, 60)),
                ),
                (
                    "assets/custom/textures/item/mask.png",
                    &png(8, 8, argb(128, 1, 2, 3)),
                ),
                (
                    "assets/custom/textures/item/mask.png.mcmeta",
                    br#"{"texture":{"blur":true,"clamp":true}}"#,
                ),
                (
                    "assets/custom/textures/item/huge.png",
                    &png(OVERLAY_MAX_SIDE + 1, 1, 0),
                ),
            ]),
        )
        .unwrap();
        let pack =
            ruthenium_assets::Pack::open_untrusted(&zip, &ruthenium_assets::Limits::untrusted())
                .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let resources = Resources::new(vec![pack]);
        let scope =
            overlay_picture(&resources, "minecraft:textures/misc/spyglass_scope.png").unwrap();
        assert_eq!((scope.image.width, scope.image.height), (4, 4));
        assert_eq!(scope.image.rgba[..4], [40, 50, 60, 255]);
        assert!(!scope.blur && !scope.clamp);
        let mask = overlay_picture(&resources, "custom:textures/item/mask.png").unwrap();
        assert_eq!(mask.image.rgba[..4], [1, 2, 3, 128]);
        assert!(mask.blur && mask.clamp);
        assert!(overlay_picture(&resources, "custom:textures/item/huge.png").is_none());
        assert!(overlay_picture(&resources, "custom:textures/item/none.png").is_none());
        assert!(overlay_picture(&resources, "not an id").is_none());
    }

    /// A server's trims may be as large as its pictures may be (vanilla puts them in an
    /// atlas, of any size it takes), and together no more than the trims' room: of a pack
    /// listing as many 4096 x 4096 trims as it may, four are drawn, and small ones still
    /// fit beside them until the room is used up.
    /// What is worn is found in every namespace, named short (`diamond`,
    /// `custom:ruby`), the game's own first: a pack's many files elsewhere can't push
    /// them past the cap.
    #[test]
    fn worn_things_are_listed_in_every_namespace_the_games_first() {
        let ids: Vec<Id> = [
            "a:equipment/flood_1.json",
            "a:equipment/flood_2.json",
            "custom:equipment/ruby.json",
            "minecraft:equipment/diamond.json",
            "minecraft:equipment/gold.json",
            "minecraft:equipment/other.txt",
        ]
        .iter()
        .map(|s| Id::parse(s).unwrap())
        .collect();
        let names = |most| -> Vec<String> {
            listed_short(ids.iter(), "equipment", ".json", most)
                .into_iter()
                .map(|(_, n)| n)
                .collect()
        };
        assert_eq!(
            names(10),
            ["diamond", "gold", "a:flood_1", "a:flood_2", "custom:ruby"]
        );
        assert_eq!(names(3), ["diamond", "gold", "a:flood_1"]);
        assert_eq!(
            entity_file("custom:equipment/humanoid/ruby"),
            "custom:textures/entity/equipment/humanoid/ruby.png"
        );
        assert_eq!(
            entity_file("equipment/humanoid/diamond"),
            "textures/entity/equipment/humanoid/diamond.png"
        );
    }

    #[test]
    fn trims_take_an_atlas_worth_of_texels() {
        let limits = ruthenium_assets::Limits::untrusted();
        let mut left = limits.trim_texels;
        assert!(take_trim_texels(&mut left, 64, 32), "vanilla's");
        assert!(
            take_trim_texels(&mut left, 1024, 512),
            "past the old 256 x 256"
        );
        let side = (limits.image_texels as f64).sqrt() as u32;
        let big = (0..512)
            .filter(|_| take_trim_texels(&mut left, side, side))
            .count();
        assert_eq!(big, 3, "four would pass the room with the two before");
        assert!(left < u64::from(side) * u64::from(side));
        let fit = left / (64 * 32);
        let small = (0..1_000_000)
            .filter(|_| take_trim_texels(&mut left, 64, 32))
            .count() as u64;
        assert_eq!(small, fit);
        assert!(left < 64 * 32);
        let mut trusted = ruthenium_assets::Limits::trusted().trim_texels;
        assert!(take_trim_texels(&mut trusted, u32::MAX, u32::MAX));
    }

    #[test]
    fn reasons_read_as_text() {
        let mut lang = HashMap::new();
        lang.insert(
            "multiplayer.disconnect.not_whitelisted".to_owned(),
            "You are not white-listed on this server!".to_owned(),
        );
        let c = Closed {
            during_login: true,
            reason: Reason::Json(
                r#"{"translate":"multiplayer.disconnect.not_whitelisted"}"#.into(),
            ),
        };
        assert_eq!(
            closed_text(&c, &lang, false),
            (
                "Failed to connect to the server".into(),
                "You are not white-listed on this server!".into()
            )
        );
        assert_eq!(
            closed_text(&c, &lang, true).0,
            "Connection failed while transferring to the server"
        );
        let c = Closed {
            during_login: false,
            reason: Reason::Text(Tag::String("Server closed".into())),
        };
        assert_eq!(closed_text(&c, &lang, false).1, "Server closed");
        assert_eq!(closed_text(&c, &lang, true).0, "Connection Lost");
        assert!(left_on_purpose(&Closed {
            during_login: false,
            reason: Reason::Local(Local::Closed)
        }));
    }

    /// The language is read on a thread when chosen, and is then what server messages,
    /// the HUD and the menus read; the languages the game offers come with it.
    #[test]
    fn a_chosen_language_is_read_and_put_in_use() {
        let Some(game) = crate::language::test_game_dir() else {
            eprintln!("RUTHENIUM_GAME_DIR is not set; skipped");
            return;
        };
        let mut j = Joiner::new(Some(game), None);
        assert_eq!(j.languages().0.len(), 1, "English alone until read");
        j.set_language("fr_fr");
        let before = j.language_generation();
        let start = std::time::Instant::now();
        while !j.poll_language() {
            assert!(
                start.elapsed().as_secs() < 30,
                "the language was never read"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(j.language_generation() > before);
        assert_eq!(
            j.server_lang().get("gui.done").map(String::as_str),
            Some("Termin\u{e9}")
        );
        let (languages, rtl) = j.languages();
        assert!(languages.len() > 100 && !rtl);
        assert_eq!(
            languages.get("ru_ru").map(|l| l.label()).as_deref(),
            Some(
                "\u{420}\u{443}\u{441}\u{441}\u{43a}\u{438}\u{439} (\u{420}\u{43e}\u{441}\u{441}\u{438}\u{44f})"
            )
        );
        // A server's packs read in it too, and back to the game's own when they go.
        let mut lang = HashMap::new();
        lang.insert("gui.done".to_owned(), "Pack".to_owned());
        let loaded = crate::language::Loaded {
            code: "fr_fr".into(),
            languages: Default::default(),
            lang: Arc::new(lang),
            rtl: false,
        };
        let resources = Arc::new(Resources::new(Vec::new()));
        j.set_server_language(Some((loaded, resources, 1)));
        assert_eq!(
            j.server_lang().get("gui.done").map(String::as_str),
            Some("Pack")
        );
        j.set_server_language(None);
        assert_eq!(
            j.server_lang().get("gui.done").map(String::as_str),
            Some("Termin\u{e9}")
        );
        // Chosen again: the new one is read and put in use.
        j.set_language("de_de");
        let start = std::time::Instant::now();
        while !j.poll_language() {
            assert!(
                start.elapsed().as_secs() < 30,
                "the language was never read"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(j.language_code(), "de_de");
        assert_eq!(
            j.server_lang().get("gui.done").map(String::as_str),
            Some("Fertig")
        );
    }
}
