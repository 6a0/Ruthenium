//! The loom's pictures on its screen: the pattern buttons' banners and where the
//! renderer draws the banner the loom makes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use ruthenium_assets::font::Glyph;
use ruthenium_assets::meta::GuiScaling;
use ruthenium_protocol::nbt::Tag;
use ruthenium_sim::item::{Components, Stack};
use ruthenium_sim::menu::work::loom::Loom;
use ruthenium_sim::menu::work::{self, BannerPattern, KindState, Station, WorkData};
use ruthenium_sim::menu::{Kind, Menu};
use ruthenium_sim::session::ContainerView;

use super::super::text::HudMemory;
use super::super::{HudLayout, HudSprites, WHITE};
use super::{ContainerDraw, GuiBannerPictures, gui_banner_result};
use crate::NO_TEXTURE;
use crate::draw::SpriteInfo;
use ruthenium_assets::Font;

/// Each pattern's picture by its asset id, as the renderer would have them.
#[derive(Debug)]
struct Pictures(HashMap<&'static str, u32>);

impl GuiBannerPictures for Pictures {
    fn gui_banner_pattern(&self, asset: &str) -> Option<u32> {
        self.0.get(asset).copied()
    }
}

/// The GUI atlas's texture in these tests, its sprites told apart by their `u0`.
const ATLAS: u32 = 7;

fn font() -> Font {
    let glyph = |advance| Glyph {
        advance,
        ..Glyph::MISSING
    };
    Font::of_glyphs((' '..='~').map(|c| (c, glyph(if c == ' ' { 4.0 } else { 6.0 }))))
}

/// A loom offering `patterns` (registry ids), the `selected` one picked, scrolled down
/// `start_row` rows, holding a banner and a dye.
fn loom(patterns: Vec<i32>, selected: i32, start_row: i32) -> ContainerView {
    let kind = Kind::Station(Station::Loom);
    let menu = Menu::new(kind, 1);
    let (image_width, image_height) = ruthenium_sim::menu::screen::image_size(kind);
    let names = ["creeper", "skull", "flower", "border", "bricks", "globe"];
    let data = WorkData {
        banner_patterns: names
            .iter()
            .map(|n| BannerPattern {
                id: format!("minecraft:{n}"),
                asset: format!("minecraft:{n}"),
                translation_key: format!("block.minecraft.banner.{n}"),
            })
            .collect(),
        ..Default::default()
    };
    let state = work::State {
        data: Arc::new(data),
        player: Default::default(),
        outbox: Vec::new(),
        container_id: 1,
        kind: KindState::Loom(Box::new(Loom {
            patterns,
            display_patterns: true,
            start_row,
            ..Default::default()
        })),
    };
    let mut stacks = vec![Stack::empty(); menu.slots.len()];
    stacks[0] = held("minecraft:white_banner", &["BannerItem"]);
    stacks[1] = held("minecraft:red_dye", &["DyeItem"]);
    ContainerView {
        serial: 1,
        kind,
        title: Some(Arc::new(Tag::String("Loom".into()))),
        image_width,
        image_height,
        slots: menu.slots.iter().map(|s| (s.x, s.y, s.rule)).collect(),
        stacks,
        carried: Stack::empty(),
        tooltip: None,
        recipe_book: None,
        screen: ruthenium_sim::menu::screen::View {
            left: 0,
            top: 0,
            hovered: None,
            quick_craft: None,
        },
        data: vec![selected],
        cooldowns: vec![Default::default(); menu.slots.len()],
        creative: None,
        station: None,
        work: Some(Arc::new(state)),
    }
}

fn held(name: &'static str, classes: &[&str]) -> Stack {
    let c = Components {
        name,
        classes: classes.iter().map(|c| c.to_string()).collect(),
        ..Default::default()
    };
    Stack {
        item: 1,
        count: 1,
        c: Arc::new(c),
        ..Stack::empty()
    }
}

/// Lays `v` out on a 400 by 300 GUI, the pointer far off; the layout, the sprites'
/// names in the order they were looked up, and the window's corner.
fn draw(v: &ContainerView, pictures: Option<&Pictures>) -> (HudLayout, Vec<String>, (i32, i32)) {
    let names = RefCell::new(Vec::new());
    let sprites = HudSprites::with(ATLAS, |id| {
        let mut names = names.borrow_mut();
        names.push(id.path().to_owned());
        let n = (names.len() - 1) as f32;
        SpriteInfo {
            uv: [n, 0.0, n + 1.0, 1.0],
            width: 16,
            height: 16,
            scaling: GuiScaling::Stretch,
        }
    });
    let (font, alt) = (font(), font());
    let mut layout = HudLayout::default();
    let d = ContainerDraw {
        view: v,
        width: 400,
        height: 300,
        mouse: (-100, -100),
        background: Some(3),
        recipe_book_background: None,
        partial: 0.0,
        alt_font: Some(&alt),
        preview: None,
        gui_banner_pictures: pictures.map(|p| p as &dyn GuiBannerPictures),
        map_pictures: None,
    };
    layout.container(
        &sprites,
        &font,
        &(),
        &mut HudMemory::default(),
        &d,
        &mut Vec::new(),
        &mut HudLayout::default(),
    );
    let corner = ((400 - v.image_width) / 2, (300 - v.image_height) / 2);
    (layout, names.into_inner(), corner)
}

/// `DyeColor.GRAY.getTextureDiffuseColor()`.
const GRAY: u32 = 0xFF47_4F52;

#[test]
fn each_pattern_button_shows_its_patterns_picture_on_a_grey_banner() {
    let pictures = Pictures(HashMap::from([
        ("minecraft:creeper", 40),
        ("minecraft:skull", 41),
        ("minecraft:flower", 42),
        ("minecraft:border", 43),
        ("minecraft:bricks", 44),
        ("minecraft:globe", 45),
    ]));
    // Six patterns, the third picked: one row of four and one of two.
    let v = loom(vec![0, 1, 2, 3, 4, 5], 2, 0);
    let (layout, names, (left, top)) = draw(&v, Some(&pictures));
    let quads = layout.under.quads();
    let rect = |q: &crate::Quad| q.rect.map(|c| c as i32);
    let banners: Vec<_> = quads.iter().filter(|q| q.color == GRAY).collect();
    let fronts: Vec<_> = quads
        .iter()
        .filter(|q| (40..=45).contains(&q.texture))
        .collect();
    assert_eq!(banners.len(), 6);
    assert_eq!(fronts.len(), 6);
    for (i, (banner, front)) in banners.iter().zip(&fronts).enumerate() {
        let (px, py) = (
            left + 60 + (i as i32 % 4) * 14,
            top + 13 + (i as i32 / 4) * 14,
        );
        // A grey banner five by ten, two down and four in.
        assert_eq!(banner.texture, NO_TEXTURE);
        assert_eq!(rect(banner), [px + 4, py + 2, px + 9, py + 12]);
        // Its pattern's picture over it, white, the flag's front of a 64 by 64 picture.
        assert_eq!(front.texture, 40 + i as u32, "button {i}");
        assert_eq!(front.color, WHITE);
        assert_eq!(rect(front), [px + 4, py + 2, px + 9, py + 12]);
        assert_eq!(front.uv, [0.0, 1.0 / 64.0, 21.0 / 64.0, 41.0 / 64.0]);
    }
    // Each picture lies over its own grey banner.
    let at = |q: &crate::Quad| quads.iter().position(|o| std::ptr::eq(o, q)).unwrap();
    for (banner, front) in banners.iter().zip(&fronts) {
        assert!(at(banner) < at(front));
    }
    // The picked one's button is lit; the rest are plain.
    let button = |name: &str| {
        let n = names.iter().position(|s| s == name).unwrap() as f32;
        (quads.iter())
            .filter(|q| q.texture == ATLAS && q.uv[0] == n)
            .map(rect)
            .collect::<Vec<_>>()
    };
    let (px, py) = (left + 60 + 2 * 14, top + 13);
    assert_eq!(
        button("container/loom/pattern_selected"),
        [[px, py, px + 14, py + 14]]
    );
    assert_eq!(button("container/loom/pattern").len(), 5);
}

#[test]
fn a_scrolled_grid_shows_the_patterns_of_its_rows() {
    let pictures = Pictures(HashMap::from([
        ("minecraft:creeper", 40),
        ("minecraft:globe", 45),
    ]));
    // Twenty patterns (five rows), scrolled one row down: the first shown is the fifth.
    let patterns: Vec<i32> = (0..20).map(|i| i % 6).collect();
    let v = loom(patterns, -1, 1);
    let (layout, _, (left, top)) = draw(&v, Some(&pictures));
    let fronts: Vec<_> = (layout.under.quads().iter())
        .filter(|q| q.texture == 40 || q.texture == 45)
        .map(|q| (q.texture, q.rect[0] as i32, q.rect[1] as i32))
        .collect();
    // Shown: patterns 4 to 19, that is ids 4, 5, 0, 1, 2, 3, 4, 5, 0, ... by index.
    let expected: Vec<_> = (4..20)
        .filter_map(|index: i32| {
            let texture = match index % 6 {
                0 => 40,
                5 => 45,
                _ => return None,
            };
            let slot = index - 4;
            Some((
                texture,
                left + 60 + (slot % 4) * 14 + 4,
                top + 13 + (slot / 4) * 14 + 2,
            ))
        })
        .collect();
    assert_eq!(fronts, expected);
    // Without the renderer's pictures, the grey banners alone.
    let (layout, _, _) = draw(&v, None);
    assert!(
        layout
            .under
            .quads()
            .iter()
            .all(|q| q.texture != 40 && q.texture != 45)
    );
    assert_eq!(
        layout
            .under
            .quads()
            .iter()
            .filter(|q| q.color == GRAY)
            .count(),
        16
    );
}

#[test]
fn the_banner_a_loom_makes_is_drawn_in_its_box_while_there_is_room_for_it() {
    let mut v = loom(vec![0, 1], 0, 0);
    // Nothing in the result slot: nothing drawn.
    assert!(gui_banner_result(&v, 400, 300).is_none());
    v.stacks[3] = held(
        "minecraft:white_banner",
        &["BannerItem", "StandingAndWallBlockItem"],
    );
    let (left, top) = ((400 - v.image_width) / 2, (300 - v.image_height) / 2);
    let (rect, stack) = gui_banner_result(&v, 400, 300).unwrap();
    assert_eq!(rect, [left + 141, top + 8, left + 161, top + 48]);
    assert_eq!(stack.c.name, "minecraft:white_banner");
    // A banner of six layers already: the error sprite instead.
    let mut full = (*v.work.clone().unwrap()).clone();
    if let KindState::Loom(l) = &mut full.kind {
        l.has_max_patterns = true;
    }
    v.work = Some(Arc::new(full));
    assert!(gui_banner_result(&v, 400, 300).is_none());
    // Not a loom: no banner.
    let mut other = loom(vec![], -1, 0);
    other.kind = Kind::Station(Station::Stonecutter);
    other.stacks[3] = v.stacks[3].clone();
    assert!(gui_banner_result(&other, 400, 300).is_none());
}
