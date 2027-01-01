//! The client's maps: `MapItemSavedData` as the client keeps it, one for each map id
//! the server has sent (`ClientLevel.mapData`), and the colours they are drawn in
//! (`MapColor`).
//!
//! The client makes a map's data the first time a `map_item_data` packet names it, with
//! that packet's scale and lock (`MapItemSavedData.createForClient`), and keeps them:
//! later packets change only its decorations and colours
//! (`ClientPacketListener.handleMapItemData`). The maps belong to the level: a new one
//! at the login starts with none, a respawn into another dimension takes them along
//! (`handleRespawn`'s `getAllMapData`/`addMapData`), and the configuration phase drops
//! them with the level. The client never works out a map itself (its centre, dimension
//! and tracking stay the server's), so those are not kept.
//!
//! The colour table is the game's code, not data: 62 colours and four brightnesses
//! (`MapColor`, `MapColor.Brightness`) that no pack or server changes. It is written out
//! here as the potion colours are, and a test holds all 256 packed colours to what
//! `MapColor.getColorFromPackedId` gives on the JVM.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ruthenium_data::v26_3::registries::{DataComponentType as ComponentKind, MapDecorationType};
use ruthenium_protocol::item::Component;
use ruthenium_protocol::map::MapItemData;
use ruthenium_protocol::nbt::Tag;

use crate::item::Stack;

/// A map's side in pixels.
pub const MAP_SIZE: usize = 128;

/// The largest scale (`MapItemSavedData.MAX_SCALE`).
pub const MAX_SCALE: i8 = 4;

/// `MapColor`'s colours by id, `0xRRGGBB` (ids 62 and 63 have none: `NONE`'s).
const BASE_COLOURS: [u32; 62] = [
    0x000000, // none
    0x7FB238, // grass
    0xF7E9A3, // sand
    0xC7C7C7, // wool
    0xFF0000, // fire
    0xA0A0FF, // ice
    0xA7A7A7, // metal
    0x007C00, // plant
    0xFFFFFF, // snow
    0xA4A8B8, // clay
    0x976D4D, // dirt
    0x707070, // stone
    0x4040FF, // water
    0x8F7748, // wood
    0xFFFCF5, // quartz
    0xD87F33, // color_orange
    0xB24CD8, // color_magenta
    0x6699D8, // color_light_blue
    0xE5E533, // color_yellow
    0x7FCC19, // color_light_green
    0xF27FA5, // color_pink
    0x4C4C4C, // color_gray
    0x999999, // color_light_gray
    0x4C7F99, // color_cyan
    0x7F3FB2, // color_purple
    0x334CB2, // color_blue
    0x664C33, // color_brown
    0x667F33, // color_green
    0x993333, // color_red
    0x191919, // color_black
    0xFAEE4D, // gold
    0x5CDBD5, // diamond
    0x4A80FF, // lapis
    0x00D93A, // emerald
    0x815631, // podzol
    0x700200, // nether
    0xD1B1A1, // terracotta_white
    0x9F5224, // terracotta_orange
    0x95576C, // terracotta_magenta
    0x706C8A, // terracotta_light_blue
    0xBA8524, // terracotta_yellow
    0x677535, // terracotta_light_green
    0xA04D4E, // terracotta_pink
    0x392923, // terracotta_gray
    0x876B62, // terracotta_light_gray
    0x575C5C, // terracotta_cyan
    0x7A4958, // terracotta_purple
    0x4C3E5C, // terracotta_blue
    0x4C3223, // terracotta_brown
    0x4C522A, // terracotta_green
    0x8E3C2E, // terracotta_red
    0x251610, // terracotta_black
    0xBD3031, // crimson_nylium
    0x943F61, // crimson_stem
    0x5C191D, // crimson_hyphae
    0x167E86, // warped_nylium
    0x3A8E8C, // warped_stem
    0x562C3E, // warped_hyphae
    0x14B485, // warped_wart_block
    0x646464, // deepslate
    0xD8AF93, // raw_iron
    0x7FA796, // glow_lichen
];

/// `MapColor.Brightness`'s modifiers, by id: `LOW`, `NORMAL`, `HIGH`, `LOWEST`.
const BRIGHTNESS: [u32; 4] = [180, 220, 255, 135];

/// `MapColor.getColorFromPackedId`: the colour a packed map colour (its colour's id
/// times four, plus a brightness) is drawn in, `0xAARRGGBB`. `NONE` (ids 0 to 3, and
/// the unused 248 to 255) is transparent black.
pub fn colour(packed: u8) -> u32 {
    let id = usize::from(packed >> 2);
    let Some(&rgb) = BASE_COLOURS.get(id).filter(|_| id != 0) else {
        return 0;
    };
    // `ARGB.scaleRGB(opaque, modifier)`: each channel times the modifier over 255,
    // rounded down.
    let m = BRIGHTNESS[usize::from(packed & 3)];
    let scale = |shift: u32| ((rgb >> shift & 0xFF) * m / 255) << shift;
    0xFF00_0000 | scale(16) | scale(8) | scale(0)
}

/// `MapDecorationTypes`: each type's name, its sprite in the map decorations atlas
/// (`assetId`), and whether it is drawn where only a framed map's marks are
/// (`showOnItemFrame`: in item frames and in the GUI), by registry id.
const DECORATION_TYPES: [(&str, &str, bool); 40] = [
    ("player", "player", false),
    ("frame", "frame", true),
    ("red_marker", "red_marker", false),
    ("blue_marker", "blue_marker", false),
    ("target_x", "target_x", true),
    ("target_point", "target_point", true),
    ("player_off_map", "player_off_map", false),
    ("player_off_limits", "player_off_limits", false),
    ("mansion", "woodland_mansion", true),
    ("monument", "ocean_monument", true),
    ("banner_white", "white_banner", true),
    ("banner_orange", "orange_banner", true),
    ("banner_magenta", "magenta_banner", true),
    ("banner_light_blue", "light_blue_banner", true),
    ("banner_yellow", "yellow_banner", true),
    ("banner_lime", "lime_banner", true),
    ("banner_pink", "pink_banner", true),
    ("banner_gray", "gray_banner", true),
    ("banner_light_gray", "light_gray_banner", true),
    ("banner_cyan", "cyan_banner", true),
    ("banner_purple", "purple_banner", true),
    ("banner_blue", "blue_banner", true),
    ("banner_brown", "brown_banner", true),
    ("banner_green", "green_banner", true),
    ("banner_red", "red_banner", true),
    ("banner_black", "black_banner", true),
    ("red_x", "red_x", true),
    ("village_desert", "desert_village", true),
    ("village_plains", "plains_village", true),
    ("village_savanna", "savanna_village", true),
    ("village_snowy", "snowy_village", true),
    ("village_taiga", "taiga_village", true),
    ("jungle_temple", "jungle_temple", true),
    ("swamp_hut", "swamp_hut", true),
    ("trial_chambers", "trial_chambers", true),
    ("abandoned_camp", "abandoned_camp", true),
    ("ancient_city", "ancient_city", true),
    ("desert_pyramid", "desert_pyramid", true),
    ("mineshaft", "mineshaft", true),
    ("ocean_ruin_warm", "warm_ocean_ruins", true),
];

/// A mark on a map, as the last packet with decorations left it.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoration {
    pub kind: MapDecorationType,
    /// In half map pixels from the map's centre (-128 to 127).
    pub x: i8,
    pub y: i8,
    /// Sixteenths of a turn.
    pub rot: u8,
    pub name: Option<Arc<Tag>>,
}

impl Decoration {
    /// The sprite it is drawn with, in the `minecraft` namespace of the map decorations
    /// atlas (`getSpriteLocation`).
    pub fn sprite(&self) -> &'static str {
        DECORATION_TYPES[self.kind.id() as usize].1
    }

    /// `renderOnFrame`: it is drawn on a map in an item frame and in the GUI.
    pub fn render_on_frame(&self) -> bool {
        DECORATION_TYPES[self.kind.id() as usize].2
    }
}

/// Counts every change of any map's colours in the process.
static VERSIONS: AtomicU64 = AtomicU64::new(1);
/// Numbers each map store.
static STORES: AtomicU64 = AtomicU64::new(1);

/// One map's data on the client (`MapItemSavedData`).
#[derive(Debug, Clone, PartialEq)]
pub struct MapData {
    /// 0 (one block a pixel) to 4, as the first packet said.
    pub scale: i8,
    pub locked: bool,
    /// Packed colours (see [`colour`]), `x + y * 128`.
    pub colours: Box<[u8]>,
    /// In the order the server listed them (`"icon-" + i` in a linked map).
    pub decorations: Vec<Decoration>,
    /// Which change of the map this is, of its colours or its decorations. Unique in the
    /// process.
    pub version: u64,
    /// The `version` its colours are from: a picture of the map made from another number is
    /// out of date (`MapTextureManager`'s `requiresUpload`).
    pub colours_version: u64,
}

impl MapData {
    /// `MapItemSavedData.createForClient`: no colours (all 0), no decorations.
    pub fn for_client(scale: i8, locked: bool) -> MapData {
        let version = VERSIONS.fetch_add(1, Ordering::Relaxed);
        MapData {
            scale,
            locked,
            colours: vec![0; MAP_SIZE * MAP_SIZE].into_boxed_slice(),
            decorations: Vec::new(),
            version,
            colours_version: version,
        }
    }

    /// `ClientboundMapItemDataPacket.applyToMap`: the decorations, if the packet has
    /// them, take the old ones' place (`addClientSideDecorations`); then the patch's
    /// colours go in (`MapPatch.applyToMap`). A patch reaching past the map's colours, or
    /// with fewer colours than its rectangle, is refused whole: vanilla's throws there,
    /// and the connection ends (`onPacketError`).
    pub fn apply(&mut self, p: &MapItemData) -> Result<(), String> {
        if let Some(patch) = &p.patch {
            let (w, h) = (usize::from(patch.width), usize::from(patch.height));
            // (`setColor` indexes `x + y * 128` as given: a column past 127 is the next
            // row's.)
            let last = usize::from(patch.start_x) + w - 1
                + (usize::from(patch.start_y) + h - 1) * MAP_SIZE;
            if last >= self.colours.len() || patch.colours.len() < w * h {
                return Err(format!(
                    "map {}: a patch of {w} by {h} at {}, {} with {} colours",
                    p.map_id,
                    patch.start_x,
                    patch.start_y,
                    patch.colours.len()
                ));
            }
        }
        if let Some(list) = &p.decorations {
            self.decorations = list
                .iter()
                .map(|d| Decoration {
                    kind: d.kind,
                    x: d.x,
                    y: d.y,
                    rot: d.rot,
                    name: d.name.clone().map(Arc::new),
                })
                .collect();
        }
        self.version = VERSIONS.fetch_add(1, Ordering::Relaxed);
        if let Some(patch) = &p.patch {
            // (`MapTextureManager.update` uploads the picture again for every packet; it is
            // the same one until its colours change.)
            self.colours_version = self.version;
            let (sx, sy) = (usize::from(patch.start_x), usize::from(patch.start_y));
            let w = usize::from(patch.width);
            for y in 0..usize::from(patch.height) {
                for x in 0..w {
                    self.colours[sx + x + (sy + y) * MAP_SIZE] = patch.colours[x + y * w];
                }
            }
        }
        Ok(())
    }

    /// The map's picture, 128 by 128, as bytes of red, green, blue and alpha, rows first
    /// (`MapInstance.updateTextureIfNeeded`).
    pub fn rgba(&self) -> Vec<u8> {
        // Every packed colour's bytes: a wall of maps is some hundred thousand pixels.
        static BYTES: std::sync::LazyLock<[[u8; 4]; 256]> = std::sync::LazyLock::new(|| {
            std::array::from_fn(|c| {
                let [a, r, g, b] = colour(c as u8).to_be_bytes();
                [r, g, b, a]
            })
        });
        let bytes = &*BYTES;
        let mut out = vec![0; self.colours.len() * 4];
        for (pixel, &c) in out.as_chunks_mut::<4>().0.iter_mut().zip(&self.colours) {
            *pixel = bytes[usize::from(c)];
        }
        out
    }
}

/// The maps a frame can be drawn with: those of the level, each as its last packet left
/// it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MapsView {
    /// The store they are of: another store's maps are another level's, and a picture
    /// made of one of them is not this one's (`MapTextureManager.resetData`).
    pub store: u64,
    pub maps: HashMap<i32, Arc<MapData>>,
}

impl MapsView {
    pub fn get(&self, id: i32) -> Option<&Arc<MapData>> {
        self.maps.get(&id)
    }
}

/// The level's maps (`ClientLevel.mapData`).
#[derive(Debug)]
pub struct Maps {
    store: u64,
    maps: HashMap<i32, Arc<MapData>>,
    /// What [`Self::view`] gave out last, until a map changes.
    view: std::sync::Mutex<Option<Arc<MapsView>>>,
}

impl Default for Maps {
    fn default() -> Maps {
        Maps {
            store: STORES.fetch_add(1, Ordering::Relaxed),
            maps: HashMap::new(),
            view: std::sync::Mutex::default(),
        }
    }
}

impl Maps {
    /// `getMapData`.
    pub fn get(&self, id: i32) -> Option<&Arc<MapData>> {
        self.maps.get(&id)
    }

    pub fn len(&self) -> usize {
        self.maps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.maps.is_empty()
    }

    /// `handleMapItemData`: the map's data, made if this is the first packet of it, with
    /// the packet applied.
    pub fn handle(&mut self, p: &MapItemData) -> Result<(), String> {
        let data = self
            .maps
            .entry(p.map_id)
            .or_insert_with(|| Arc::new(MapData::for_client(p.scale, p.locked)));
        // (A frame may still hold the old data: it is copied then.)
        Arc::make_mut(data).apply(p)?;
        *self.view.get_mut().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }

    /// The maps as they are now, for a frame.
    pub fn view(&self) -> Arc<MapsView> {
        self.view
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(|| {
                Arc::new(MapsView {
                    store: self.store,
                    maps: self.maps.clone(),
                })
            })
            .clone()
    }
}

/// Whether the map packets are logged (`RUTHENIUM_MAP_LOG`).
pub fn log_enabled() -> bool {
    static ON: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("RUTHENIUM_MAP_LOG").is_some());
    *ON
}

/// The stack's `map_id` (`stack.get(DataComponents.MAP_ID)`), from its patch: no item
/// has one of its own.
pub fn map_id(stack: &Stack) -> Option<i32> {
    if stack.is_empty() {
        return None;
    }
    let kind = ComponentKind::MapId.id() as i32;
    stack.patch.added.iter().find_map(|(k, c)| match c {
        Component::Other { data, .. } if *k == kind => {
            ruthenium_protocol::wire::Reader::new(data).varint().ok()
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruthenium_protocol::map::{MapDecoration, MapPatch};

    /// All 256 packed colours as `MapColor.getColorFromPackedId` gives them on the JVM
    /// (`MapGolden`).
    const VANILLA: [u32; 256] = [
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0xFF59_7D27,
        0xFF6D_9930,
        0xFF7F_B238,
        0xFF43_5E1D,
        0xFFAE_A473,
        0xFFD5_C98C,
        0xFFF7_E9A3,
        0xFF82_7B56,
        0xFF8C_8C8C,
        0xFFAB_ABAB,
        0xFFC7_C7C7,
        0xFF69_6969,
        0xFFB4_0000,
        0xFFDC_0000,
        0xFFFF_0000,
        0xFF87_0000,
        0xFF70_70B4,
        0xFF8A_8ADC,
        0xFFA0_A0FF,
        0xFF54_5487,
        0xFF75_7575,
        0xFF90_9090,
        0xFFA7_A7A7,
        0xFF58_5858,
        0xFF00_5700,
        0xFF00_6A00,
        0xFF00_7C00,
        0xFF00_4100,
        0xFFB4_B4B4,
        0xFFDC_DCDC,
        0xFFFF_FFFF,
        0xFF87_8787,
        0xFF73_7681,
        0xFF8D_909E,
        0xFFA4_A8B8,
        0xFF56_5861,
        0xFF6A_4C36,
        0xFF82_5E42,
        0xFF97_6D4D,
        0xFF4F_3928,
        0xFF4F_4F4F,
        0xFF60_6060,
        0xFF70_7070,
        0xFF3B_3B3B,
        0xFF2D_2DB4,
        0xFF37_37DC,
        0xFF40_40FF,
        0xFF21_2187,
        0xFF64_5432,
        0xFF7B_663E,
        0xFF8F_7748,
        0xFF4B_3F26,
        0xFFB4_B1AC,
        0xFFDC_D9D3,
        0xFFFF_FCF5,
        0xFF87_8581,
        0xFF98_5924,
        0xFFBA_6D2C,
        0xFFD8_7F33,
        0xFF72_431B,
        0xFF7D_3598,
        0xFF99_41BA,
        0xFFB2_4CD8,
        0xFF5E_2872,
        0xFF48_6C98,
        0xFF58_84BA,
        0xFF66_99D8,
        0xFF36_5172,
        0xFFA1_A124,
        0xFFC5_C52C,
        0xFFE5_E533,
        0xFF79_791B,
        0xFF59_9011,
        0xFF6D_B015,
        0xFF7F_CC19,
        0xFF43_6C0D,
        0xFFAA_5974,
        0xFFD0_6D8E,
        0xFFF2_7FA5,
        0xFF80_4357,
        0xFF35_3535,
        0xFF41_4141,
        0xFF4C_4C4C,
        0xFF28_2828,
        0xFF6C_6C6C,
        0xFF84_8484,
        0xFF99_9999,
        0xFF51_5151,
        0xFF35_596C,
        0xFF41_6D84,
        0xFF4C_7F99,
        0xFF28_4351,
        0xFF59_2C7D,
        0xFF6D_3699,
        0xFF7F_3FB2,
        0xFF43_215E,
        0xFF24_357D,
        0xFF2C_4199,
        0xFF33_4CB2,
        0xFF1B_285E,
        0xFF48_3524,
        0xFF58_412C,
        0xFF66_4C33,
        0xFF36_281B,
        0xFF48_5924,
        0xFF58_6D2C,
        0xFF66_7F33,
        0xFF36_431B,
        0xFF6C_2424,
        0xFF84_2C2C,
        0xFF99_3333,
        0xFF51_1B1B,
        0xFF11_1111,
        0xFF15_1515,
        0xFF19_1919,
        0xFF0D_0D0D,
        0xFFB0_A836,
        0xFFD7_CD42,
        0xFFFA_EE4D,
        0xFF84_7E28,
        0xFF40_9A96,
        0xFF4F_BCB7,
        0xFF5C_DBD5,
        0xFF30_7370,
        0xFF34_5AB4,
        0xFF3F_6EDC,
        0xFF4A_80FF,
        0xFF27_4387,
        0xFF00_9928,
        0xFF00_BB32,
        0xFF00_D93A,
        0xFF00_721E,
        0xFF5B_3C22,
        0xFF6F_4A2A,
        0xFF81_5631,
        0xFF44_2D19,
        0xFF4F_0100,
        0xFF60_0100,
        0xFF70_0200,
        0xFF3B_0100,
        0xFF93_7C71,
        0xFFB4_988A,
        0xFFD1_B1A1,
        0xFF6E_5D55,
        0xFF70_3919,
        0xFF89_461F,
        0xFF9F_5224,
        0xFF54_2B13,
        0xFF69_3D4C,
        0xFF80_4B5D,
        0xFF95_576C,
        0xFF4E_2E39,
        0xFF4F_4C61,
        0xFF60_5D77,
        0xFF70_6C8A,
        0xFF3B_3949,
        0xFF83_5D19,
        0xFFA0_721F,
        0xFFBA_8524,
        0xFF62_4613,
        0xFF48_5225,
        0xFF58_642D,
        0xFF67_7535,
        0xFF36_3D1C,
        0xFF70_3637,
        0xFF8A_4243,
        0xFFA0_4D4E,
        0xFF54_2829,
        0xFF28_1C18,
        0xFF31_231E,
        0xFF39_2923,
        0xFF1E_1512,
        0xFF5F_4B45,
        0xFF74_5C54,
        0xFF87_6B62,
        0xFF47_3833,
        0xFF3D_4040,
        0xFF4B_4F4F,
        0xFF57_5C5C,
        0xFF2E_3030,
        0xFF56_333E,
        0xFF69_3E4B,
        0xFF7A_4958,
        0xFF40_262E,
        0xFF35_2B40,
        0xFF41_354F,
        0xFF4C_3E5C,
        0xFF28_2030,
        0xFF35_2318,
        0xFF41_2B1E,
        0xFF4C_3223,
        0xFF28_1A12,
        0xFF35_391D,
        0xFF41_4624,
        0xFF4C_522A,
        0xFF28_2B16,
        0xFF64_2A20,
        0xFF7A_3327,
        0xFF8E_3C2E,
        0xFF4B_1F18,
        0xFF1A_0F0B,
        0xFF1F_120D,
        0xFF25_1610,
        0xFF13_0B08,
        0xFF85_2122,
        0xFFA3_292A,
        0xFFBD_3031,
        0xFF64_1919,
        0xFF68_2C44,
        0xFF7F_3653,
        0xFF94_3F61,
        0xFF4E_2133,
        0xFF40_1114,
        0xFF4F_1519,
        0xFF5C_191D,
        0xFF30_0D0F,
        0xFF0F_585E,
        0xFF12_6C73,
        0xFF16_7E86,
        0xFF0B_4246,
        0xFF28_6462,
        0xFF32_7A78,
        0xFF3A_8E8C,
        0xFF1E_4B4A,
        0xFF3C_1F2B,
        0xFF4A_2535,
        0xFF56_2C3E,
        0xFF2D_1720,
        0xFF0E_7F5D,
        0xFF11_9B72,
        0xFF14_B485,
        0xFF0A_5F46,
        0xFF46_4646,
        0xFF56_5656,
        0xFF64_6464,
        0xFF34_3434,
        0xFF98_7B67,
        0xFFBA_967E,
        0xFFD8_AF93,
        0xFF72_5C4D,
        0xFF59_7569,
        0xFF6D_9081,
        0xFF7F_A796,
        0xFF43_584F,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
    ];

    #[test]
    fn colours_are_vanillas() {
        for packed in 0..=255u8 {
            assert_eq!(
                colour(packed),
                VANILLA[usize::from(packed)],
                "packed {packed}"
            );
        }
    }

    #[test]
    fn decoration_types_follow_the_registry() {
        assert_eq!(DECORATION_TYPES.len(), MapDecorationType::NAMES.len());
        for (i, (name, _, _)) in DECORATION_TYPES.iter().enumerate() {
            assert_eq!(format!("minecraft:{name}"), MapDecorationType::NAMES[i]);
        }
        let d = |kind| Decoration {
            kind,
            x: 0,
            y: 0,
            rot: 0,
            name: None,
        };
        assert_eq!(d(MapDecorationType::Mansion).sprite(), "woodland_mansion");
        assert_eq!(
            d(MapDecorationType::BannerLightBlue).sprite(),
            "light_blue_banner"
        );
        assert_eq!(
            d(MapDecorationType::OceanRuinWarm).sprite(),
            "warm_ocean_ruins"
        );
        assert!(!d(MapDecorationType::Player).render_on_frame());
        assert!(!d(MapDecorationType::BlueMarker).render_on_frame());
        assert!(d(MapDecorationType::Frame).render_on_frame());
        assert!(d(MapDecorationType::TargetPoint).render_on_frame());
    }

    fn fnv(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    }

    fn packet(id: i32, scale: i8, locked: bool) -> MapItemData {
        MapItemData {
            map_id: id,
            scale,
            locked,
            decorations: None,
            patch: None,
        }
    }

    /// Patches applied one after another as `MapPatch.applyToMap` applies them to a map
    /// the client made (`MapGolden`): the whole map, a small one, one past column 127
    /// (into the next rows), the last row and column, and one starting at column 200.
    #[test]
    fn patches_land_where_vanillas_do() {
        let cases: [([u8; 4], u64, [u8; 2]); 6] = [
            ([0, 0, 128, 128], 0x29f63bb722f60a71, [42, 97]),
            ([5, 6, 7, 8], 0x5acf9b6f358d9993, [42, 97]),
            ([120, 3, 20, 4], 0x4381484563b74790, [6, 45]),
            ([0, 127, 128, 1], 0x87fcc4a26155275d, [6, 45]),
            ([127, 0, 1, 128], 0xfa16323cc0d8adb3, [6, 45]),
            ([200, 100, 55, 2], 0x14eae31f71df68cc, [6, 45]),
        ];
        let mut maps = Maps::default();
        let mut seed: u64 = 12345;
        for ([x, y, w, h], hash, probe) in cases {
            let colours = (0..usize::from(w) * usize::from(h))
                .map(|_| {
                    seed = seed
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    (seed >> 56) as u8
                })
                .collect();
            let p = MapItemData {
                patch: Some(MapPatch {
                    start_x: x,
                    start_y: y,
                    width: w,
                    height: h,
                    colours,
                }),
                ..packet(9, 1, false)
            };
            maps.handle(&p).unwrap();
            let data = maps.get(9).unwrap();
            assert_eq!(fnv(&data.colours), hash, "after the patch at {x}, {y}");
            assert_eq!(
                [data.colours[3 * 128 + 125], data.colours[4 * 128 + 10]],
                probe
            );
        }
    }

    /// The first packet makes the map with its scale and lock, later ones keep them;
    /// decorations are replaced only by a packet that has them; every packet changes the
    /// version; a frame's view stays as it was.
    #[test]
    fn the_first_packet_makes_the_map() {
        let mut maps = Maps::default();
        let decorations = vec![MapDecoration {
            kind: MapDecorationType::Frame,
            x: 4,
            y: -6,
            rot: 12,
            name: Some(Tag::String("Home".into())),
        }];
        maps.handle(&MapItemData {
            decorations: Some(decorations),
            ..packet(3, 2, true)
        })
        .unwrap();
        let first = maps.view();
        let data = maps.get(3).unwrap().clone();
        assert_eq!(
            (data.scale, data.locked, data.decorations.len()),
            (2, true, 1)
        );
        assert!(data.colours.iter().all(|&c| c == 0));
        // A later packet says otherwise: the map is as it was made.
        maps.handle(&packet(3, 4, false)).unwrap();
        let again = maps.get(3).unwrap();
        assert_eq!(
            (again.scale, again.locked, again.decorations.len()),
            (2, true, 1)
        );
        assert_ne!(again.version, data.version);
        // An empty list clears them.
        maps.handle(&MapItemData {
            decorations: Some(Vec::new()),
            ..packet(3, 0, false)
        })
        .unwrap();
        assert!(maps.get(3).unwrap().decorations.is_empty());
        assert_eq!(first.get(3).unwrap().decorations.len(), 1);
        assert!(!Arc::ptr_eq(&first, &maps.view()));
        assert!(Arc::ptr_eq(&maps.view(), &maps.view()));
        assert_eq!(maps.len(), 1);
    }

    /// A patch past the map's end, or short of colours, is refused and changes nothing.
    #[test]
    fn patches_past_the_map_are_refused() {
        let mut maps = Maps::default();
        let patch = |x, y, w, h, n| MapItemData {
            decorations: Some(Vec::new()),
            patch: Some(MapPatch {
                start_x: x,
                start_y: y,
                width: w,
                height: h,
                colours: vec![7; n],
            }),
            ..packet(1, 0, false)
        };
        // The last pixel exactly, then one past it, then too few colours.
        maps.handle(&patch(127, 127, 1, 1, 1)).unwrap();
        assert_eq!(maps.get(1).unwrap().colours[16383], 7);
        assert!(maps.handle(&patch(255, 127, 1, 1, 1)).is_err());
        assert!(maps.handle(&patch(0, 0, 2, 2, 3)).is_err());
        assert_eq!(
            maps.get(1)
                .unwrap()
                .colours
                .iter()
                .filter(|&&c| c == 7)
                .count(),
            1
        );
    }

    #[test]
    fn rgba_is_the_colours_in_order() {
        let mut data = MapData::for_client(0, false);
        data.colours[1] = 4 * 12 + 2; // water, high
        let rgba = data.rgba();
        assert_eq!(rgba.len(), 128 * 128 * 4);
        assert_eq!(&rgba[0..8], &[0, 0, 0, 0, 0x40, 0x40, 0xFF, 0xFF]);
        for c in 0..=255 {
            data.colours[usize::from(c)] = c;
        }
        for (pixel, argb) in data.rgba().chunks(4).zip(VANILLA) {
            let [a, r, g, b] = argb.to_be_bytes();
            assert_eq!(pixel, [r, g, b, a]);
        }
    }

    /// A packet that only moves a mark leaves the map's picture as it is; one with colours
    /// makes it another.
    #[test]
    fn only_a_patch_changes_the_colours_version() {
        let mut maps = Maps::default();
        maps.handle(&packet(1, 0, false)).unwrap();
        let made = maps.get(1).unwrap().clone();
        maps.handle(&MapItemData {
            decorations: Some(Vec::new()),
            ..packet(1, 0, false)
        })
        .unwrap();
        let marked = maps.get(1).unwrap().clone();
        assert_ne!(marked.version, made.version);
        assert_eq!(marked.colours_version, made.colours_version);
        maps.handle(&MapItemData {
            patch: Some(MapPatch {
                start_x: 5,
                start_y: 6,
                width: 1,
                height: 1,
                colours: vec![7],
            }),
            ..packet(1, 0, false)
        })
        .unwrap();
        let painted = maps.get(1).unwrap();
        assert_ne!(painted.version, marked.version);
        assert_ne!(painted.colours_version, marked.colours_version);
        // Another map's never has the same number.
        let other = MapData::for_client(0, false);
        assert_ne!(other.colours_version, painted.colours_version);
    }
}
