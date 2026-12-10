//! The spectator menu's page and line as `SpectatorGui` lays them out.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ruthenium_assets::Font;
use ruthenium_assets::font::Glyph;
use ruthenium_assets::meta::GuiScaling;
use ruthenium_protocol::nbt::Tag;
use ruthenium_sim::avatar::SkinSource;
use ruthenium_sim::hud::HudRecord;
use ruthenium_sim::spectator_menu::{SpectatorIcon, SpectatorMenuRecord, SpectatorSlot};

use super::super::text::HudMemory;
use super::super::{HudHealth, HudLayout, HudOptions, HudSprites, HudView};
use crate::draw::SpriteInfo;

struct Laid {
    layout: HudLayout,
    names: Vec<String>,
}

impl Laid {
    /// Each quad over the items: its sprite (nothing for a fill), its place, colour.
    fn over(&self) -> Vec<(String, [i32; 4], u32)> {
        let quads = self.layout.over.quads().iter();
        quads
            .map(|q| {
                let name = if q.texture == crate::NO_TEXTURE {
                    String::new()
                } else {
                    self.names[q.uv[0].floor() as usize].clone()
                };
                let [x0, y0, x1, y1] = q.rect.map(|v| v as i32);
                (name, [x0, y0, x1 - x0, y1 - y0], q.color)
            })
            .filter(|(name, ..)| {
                name.is_empty() || name.starts_with("spectator/") || name.starts_with("hud/hotbar")
            })
            .collect()
    }

    /// Each text: its characters, where, its colour.
    fn texts(&self) -> Vec<(String, [i32; 2], u32)> {
        let texts = self.layout.texts().iter();
        texts
            .map(|t| {
                let line = t.line.as_ref().unwrap();
                let says = line.chars.iter().map(|c| c.0).collect();
                (says, [t.x as i32, t.y as i32], t.color)
            })
            .collect()
    }
}

/// A spectator's HUD of 427 by 240 at `now`, every character 6 wide.
fn lay(hud: &HudRecord, now: Instant, options: HudOptions) -> Laid {
    let names = RefCell::new(Vec::new());
    let sprites = HudSprites::with(7, |id| {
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
    let font = Font::of_glyphs((' '..='~').map(|c| {
        let glyph = Glyph {
            advance: 6.0,
            ..Glyph::MISSING
        };
        (c, glyph)
    }));
    let view = HudView {
        hud,
        partial: 0.0,
        width: 427,
        height: 240,
        millis: 0,
        now,
        options,
        chat: None,
        extras: None,
    };
    let mut layout = HudLayout::new();
    let (mut health, mut memory) = (HudHealth::default(), HudMemory::default());
    layout.build(&sprites, &font, &(), &view, &mut health, &mut memory);
    Laid {
        layout,
        names: names.into_inner(),
    }
}

fn skin() -> Arc<SkinSource> {
    Arc::new(SkinSource::Player {
        id: 9,
        textures: None,
    })
}

/// The players' page, the second slot chosen: a player, one who is not to be chosen,
/// a team of no colour, then the close item.
fn menu(last_selection: Instant) -> HudRecord {
    let mut slots: [SpectatorSlot; 9] = Default::default();
    let slot = |icon, enabled| SpectatorSlot { icon, enabled };
    slots[0] = slot(SpectatorIcon::Player(skin()), true);
    slots[1] = slot(SpectatorIcon::Player(skin()), false);
    slots[2] = slot(SpectatorIcon::TeleportToTeam, false);
    slots[7] = slot(SpectatorIcon::ScrollRight, true);
    slots[8] = slot(SpectatorIcon::Close, true);
    HudRecord {
        spectator: true,
        spectator_menu: Some(SpectatorMenuRecord {
            last_selection,
            selected: 1,
            slots,
            line: Arc::new(Tag::String("Steve".into())),
            line_shown: true,
        }),
        ..HudRecord::default()
    }
}

#[test]
fn the_page_stands_in_the_hotbars_place() {
    let now = Instant::now();
    let l = lay(&menu(now), now, HudOptions::default());
    let white = 0xFFFF_FFFF;
    // (¤colorFromFloat¤ floors: a quarter is 63.)
    let dark = 0xFF3F_3F3F;
    assert_eq!(
        l.over(),
        [
            ("hud/hotbar".into(), [122, 218, 182, 22], white),
            ("hud/hotbar_selection".into(), [141, 217, 24, 23], white),
            (
                "spectator/teleport_to_team".into(),
                [165, 221, 16, 16],
                dark
            ),
            ("spectator/scroll_right".into(), [265, 221, 16, 16], white),
            ("spectator/close".into(), [285, 221, 16, 16], white),
        ]
    );
    // The faces at 2 in, 12 wide, with their hats; a player not to be chosen is no
    // darker (`PlayerMenuItem.extractIcon` ignores the brightness).
    let faces: Vec<_> = l
        .layout
        .faces
        .iter()
        .map(|f| (f.x, f.y, f.size, f.hat, f.flipped, f.color, f.at))
        .collect();
    assert_eq!(
        faces,
        [
            (127.0, 223.0, 12.0, true, false, white, 2),
            (147.0, 223.0, 12.0, true, false, white, 2),
        ]
    );
    // The enabled items' keys, at their slots' right; the line over the page, the
    // shadow's ground off while Text Background is for the chat only.
    let at = |slot: i32| 213 - 90 + slot * 20 + 2 + 19 - 2 - 6;
    assert_eq!(
        l.texts(),
        [
            ("1".into(), [at(0), 230], white),
            ("8".into(), [at(7), 230], white),
            ("9".into(), [at(8), 230], white),
            ("Steve".into(), [(427 - 30) / 2, 205], white),
        ]
    );
}

#[test]
fn it_slides_down_as_it_fades_and_its_line_has_a_ground() {
    let then = Instant::now();
    // Four seconds on: halfway faded (whole from 3 s, gone at 5 s).
    let now = then + Duration::from_secs(4);
    let mut options = HudOptions::default();
    options.chat.background_everywhere = true;
    let l = lay(&menu(then), now, options);
    let over = l.over();
    let half = 0x7FFF_FFFF;
    assert_eq!(over[0], ("hud/hotbar".into(), [122, 229, 182, 22], half));
    // The line's ground two units round it, as clear as its words.
    let ground = over.iter().find(|q| q.0.is_empty()).unwrap();
    assert_eq!(ground.1, [(427 - 30) / 2 - 2, 203, 34, 13]);
    assert_eq!(ground.2 >> 24, 0x7F * 0x7F / 0xFF);
    assert!(l.texts().iter().all(|t| t.2 == half));
    // Faded out: nothing at all.
    let l = lay(
        &menu(then),
        then + Duration::from_secs(5),
        HudOptions::default(),
    );
    assert!(l.over().is_empty() && l.texts().is_empty() && l.layout.faces.is_empty());
    // A spectator without the menu has no hotbar.
    let none = HudRecord {
        spectator: true,
        ..HudRecord::default()
    };
    assert!(lay(&none, then, HudOptions::default()).over().is_empty());
}

#[test]
fn a_teams_face_is_dimmed_and_its_ground_is_never_seen() {
    let now = Instant::now();
    let mut hud = menu(now);
    let m = hud.spectator_menu.as_mut().unwrap();
    m.slots[3] = SpectatorSlot {
        icon: SpectatorIcon::Team {
            skin: skin(),
            colour: Some(0xFF5555),
        },
        enabled: false,
    };
    let l = lay(&hud, now, HudOptions::default());
    assert_eq!(l.layout.faces[2].color, 0xFF3F_3F3F);
    assert_eq!(l.layout.faces[2].x, 187.0);
    assert!(l.over().iter().all(|q| !q.0.is_empty()));
}
