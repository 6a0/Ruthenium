//! The modules there are: the frame rate, the ping, the keys held and
//! where the player is. Each shows the player only what the client knows of its own
//! doing.

use crate::module::SPACE_STYLE;
use crate::module::{
    Category, DataReq, GLYPH_HEIGHT, HudCtx, HudModule, LINE_HEIGHT, Painter, SettingDef,
    Whereabouts, by_id,
};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;
use ruthenium_sim::precise_ping::PingReading;
use ruthenium_ui::modern::Symbol;

pub(crate) mod combat;
pub(crate) mod container_preview;
pub(crate) mod hitboxes;
pub(crate) mod hits;
pub(crate) mod info;
pub(crate) mod interface;
pub(crate) mod interface_extra;
pub(crate) mod nametags;
pub(crate) mod overlays;
pub(crate) mod readouts;
pub(crate) mod saturation;
mod status;
pub(crate) mod toggle;
pub(crate) mod trackpad;
pub mod view;
pub(crate) mod world_look;
pub(crate) use status::{ArmourStatus, PotionEffects};
mod sight;

pub(crate) use sight::{BlockOverlay, Crosshair};
pub use sight::{OverlayStyle, block_overlay_style, crosshair_style};

/// Text's colour, white until it is set: a colour setting's value is the colour.
const WHITE: u32 = 0xFFFF_FFFF;

/// The colour setting `i` of `values` holds.
fn colour(values: &[usize], i: usize) -> u32 {
    values.get(i).map_or(WHITE, |&v| v as u32)
}

#[cfg(test)]
use crate::module::GROUND;
/// The room between a line of text and the edges of its ground.
const PAD_X: f32 = 3.0;
const PAD_Y: f32 = 2.0;

const BACKGROUND: SettingDef =
    SettingDef::switch("background", "Background", "A dark ground under it", true);
const SHADOW: SettingDef = SettingDef::switch("shadow", "Text Shadow", "", true);
/// (A choice of eight of the game's colours by name before the colour picker: a
/// profile's `color = "gold"` is read as that colour, see `colour::named`.)
const COLOUR: SettingDef = SettingDef::colour("color", "Text Colour", "", WHITE);

/// The settings every one-line module starts with, in this order.
const LINE_SETTINGS: usize = 3;

/// A line of text on its ground, as the first three settings say; its size.
fn line(p: &mut Painter<'_>, text: &str, values: &[usize]) -> [f32; 2] {
    let value = |i: usize| values.get(i).copied().unwrap_or(0);
    let size = [p.width(text) + 2.0 * PAD_X, GLYPH_HEIGHT + 2.0 * PAD_Y];
    if value(0) != 0 {
        p.ground(0.0, 0.0, size[0], size[1]);
    }
    p.text(
        format_args!("{text}"),
        PAD_X,
        PAD_Y,
        colour(values, 2),
        value(1) != 0,
    );
    size
}

#[derive(Debug)]
pub(crate) struct FpsCounter;

impl HudModule for FpsCounter {
    fn id(&self) -> &'static str {
        "fps"
    }
    fn category(&self) -> Category {
        Category::Performance
    }
    fn symbol(&self) -> Symbol {
        Symbol::Gauge
    }
    fn name(&self) -> &'static str {
        "FPS"
    }
    fn about(&self) -> &'static str {
        "Frames drawn a second"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 4.0, 4.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 1 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::switch(
                "lows",
                "1% Low",
                "The rate of the slowest hundredth of the frames, beside the average",
                false,
            ),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let fps = cx.fps.or(cx.preview.then_some(crate::Fps {
            average: 240.0,
            low_1: 180.0,
        }))?;
        let lows = values.get(LINE_SETTINGS).is_some_and(|v| *v != 0);
        let text = if lows {
            format!("{:.0} FPS | 1% {:.0}", fps.average, fps.low_1)
        } else {
            format!("{:.0} FPS", fps.average)
        };
        Some(line(p, &text, values))
    }
}

#[derive(Debug)]
pub(crate) struct Ping;

/// Its settings after the line's three, in order.
const PING_MODE: usize = LINE_SETTINGS;
const PING_SHOW: usize = LINE_SETTINGS + 1;
const PING_JITTER: usize = LINE_SETTINGS + 2;

const PREVIEW_PRECISE: PingReading = PingReading {
    latest: 23.6,
    average: 24.1,
    jitter: 1.3,
};

/// Whether Ping is on in its Precise mode: the session then sends vanilla's ping request
/// every tick, where the server allows it (`precise_ping` in its policy; see
/// [`ruthenium_sim::precise_ping`]).
pub fn precise_ping_on(profile: &Profile) -> bool {
    by_id(Ping.id()).is_some_and(|i| {
        let state = profile.state(i);
        state.enabled && state.values.get(PING_MODE) == Some(&1)
    })
}

/// The Precise mode's words: the second's average or the last round trip, to a tenth of
/// a millisecond, with the jitter after it if asked.
fn precise_text(r: PingReading, values: &[usize]) -> String {
    let value = |i: usize| values.get(i).copied().unwrap_or(0);
    let shown = if value(PING_SHOW) == 1 {
        r.latest
    } else {
        r.average
    };
    if value(PING_JITTER) != 0 {
        format!("{shown:.1} ms \u{b1} {:.1}", r.jitter)
    } else {
        format!("{shown:.1} ms")
    }
}

impl HudModule for Ping {
    fn id(&self) -> &'static str {
        "ping"
    }
    fn category(&self) -> Category {
        Category::Performance
    }
    fn symbol(&self) -> Symbol {
        Symbol::Signal
    }
    fn name(&self) -> &'static str {
        "Ping"
    }
    fn about(&self) -> &'static str {
        "Your latency, as the server's player list has it or timed every tick"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 4.0, 18.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 3 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::choice(
                "mode",
                "Mode",
                "Precise: timed every tick; a server may turn it off",
                &[("list", "Player List"), ("precise", "Precise")],
            ),
            SettingDef::choice(
                "show",
                "Show",
                "The mean of the last second, or the last round trip",
                &[("average", "Average"), ("latest", "Latest")],
            ),
            SettingDef::switch(
                "jitter",
                "Jitter",
                "How much one round trip differs from the next",
                false,
            ),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn shown_when(&self) -> &'static [crate::module::ShownWhen] {
        use crate::module::ShownWhen;
        // Show and Jitter are the Precise mode's.
        &[
            ShownWhen {
                setting: "show",
                on: "mode",
                values: &[1],
            },
            ShownWhen {
                setting: "jitter",
                on: "mode",
                values: &[1],
            },
        ]
    }
    fn limited(&self, values: &[usize], gate: &crate::module::Gate<'_>) -> Option<&'static str> {
        // (The readout is the player list's then: the module still shows.)
        let precise = values.get(PING_MODE) == Some(&1);
        (precise && !gate.server.allows(ruthenium_sim::precise_ping::ID))
            .then_some("Precise mode not allowed on this server")
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        // Precise, once its first echo is back; until then, and where the server turns
        // it off, the player list's.
        if values.get(PING_MODE) == Some(&1)
            && let Some(r) = cx.precise_ping.or(cx.preview.then_some(PREVIEW_PRECISE))
        {
            return Some(line(p, &precise_text(r, values), values));
        }
        let ping = cx.ping.or(cx.preview.then_some(20))?;
        Some(line(p, &format!("{} ms", ping.max(0)), values))
    }
}

#[derive(Debug)]
pub(crate) struct Keystrokes;

/// A key's square, the room between keys, and the lower rows' heights.
const KEY: f32 = 18.0;
const GAP: f32 = 2.0;
const BUTTON_H: f32 = 14.0;
const JUMP_H: f32 = 10.0;
/// A held key's ground and what is written on it.
const HELD_GROUND: u32 = 0xB0FF_FFFF;
const HELD_TEXT: u32 = 0xFF10_1010;

impl Keystrokes {
    const WIDTH: f32 = 3.0 * KEY + 2.0 * GAP;
}

impl HudModule for Keystrokes {
    fn id(&self) -> &'static str {
        "keystrokes"
    }
    fn category(&self) -> Category {
        Category::Input
    }
    fn symbol(&self) -> Symbol {
        Symbol::Keys
    }
    fn name(&self) -> &'static str {
        "Keystrokes"
    }
    fn about(&self) -> &'static str {
        "The movement keys and buttons you hold"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::BottomRight, -4.0, -4.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 5] = [
            SHADOW,
            COLOUR,
            SettingDef::switch("buttons", "Mouse Buttons", "A row for attack and use", true),
            SettingDef::switch("jump", "Jump Bar", "A bar for the jump key", true),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let value = |i: usize| values.get(i).copied().unwrap_or(0);
        let (shadow, text) = (value(0) != 0, colour(values, 1));
        let key = |p: &mut Painter<'_>, x: f32, y: f32, w: f32, h: f32, name: &str, held: bool| {
            if held {
                p.slab(x, y, w, h, HELD_GROUND);
            } else {
                p.ground(x, y, w, h);
            }
            // On whole units, as the game's text is.
            let tx = (x + 0.5 * (w - p.width(name))).floor();
            let ty = (y + 0.5 * (h - GLYPH_HEIGHT)).ceil();
            if held {
                p.text(format_args!("{name}"), tx, ty, HELD_TEXT, false);
            } else {
                p.text(format_args!("{name}"), tx, ty, text, shadow);
            }
        };
        let (k, n) = (cx.keys, cx.key_names);
        let step = KEY + GAP;
        key(p, step, 0.0, KEY, KEY, &n.forward, k.forward);
        key(p, 0.0, step, KEY, KEY, &n.left, k.left);
        key(p, step, step, KEY, KEY, &n.back, k.back);
        key(p, 2.0 * step, step, KEY, KEY, &n.right, k.right);
        let mut y = 2.0 * step;
        if value(2) != 0 {
            let w = 0.5 * (Self::WIDTH - GAP);
            key(p, 0.0, y, w, BUTTON_H, &n.attack, k.attack);
            key(p, w + GAP, y, w, BUTTON_H, &n.use_item, k.use_item);
            y += BUTTON_H + GAP;
        }
        if value(3) != 0 {
            let held = k.jump;
            if held {
                p.slab(0.0, y, Self::WIDTH, JUMP_H, HELD_GROUND);
            } else {
                p.ground(0.0, y, Self::WIDTH, JUMP_H);
            }
            let bar = if held { HELD_TEXT } else { text };
            p.slab(0.25 * Self::WIDTH, y + 4.0, 0.5 * Self::WIDTH, 2.0, bar);
            y += JUMP_H + GAP;
        }
        Some([Self::WIDTH, y - GAP])
    }
}

/// Lines of text on one ground, one under another, as the first three settings say;
/// their size.
fn lines(p: &mut Painter<'_>, texts: &[String], values: &[usize]) -> [f32; 2] {
    let value = |i: usize| values.get(i).copied().unwrap_or(0);
    let widest = texts.iter().map(|t| p.width(t)).fold(0.0, f32::max);
    let rows = texts.len().max(1) as f32;
    let size = [
        widest + 2.0 * PAD_X,
        GLYPH_HEIGHT + (rows - 1.0) * LINE_HEIGHT + 2.0 * PAD_Y,
    ];
    if value(0) != 0 {
        p.ground(0.0, 0.0, size[0], size[1]);
    }
    for (i, text) in texts.iter().enumerate() {
        let y = PAD_Y + i as f32 * LINE_HEIGHT;
        p.text(
            format_args!("{text}"),
            PAD_X,
            y,
            colour(values, 2),
            value(1) != 0,
        );
    }
    size
}

#[derive(Debug)]
pub(crate) struct Coordinates;

/// Its settings past the first three, in order.
const COORDS_LAYOUT: usize = LINE_SETTINGS;
const COORDS_PRECISION: usize = LINE_SETTINGS + 1;
const COORDS_DIRECTION: usize = LINE_SETTINGS + 2;
const COORDS_BIOME: usize = LINE_SETTINGS + 3;

/// `Direction.from2DDataValue`'s order, from south turning west, and which way each
/// runs along its axis.
const FOUR_WAYS: [&str; 4] = ["South (+Z)", "West (-X)", "North (-Z)", "East (+X)"];
const EIGHT_WAYS: [&str; 8] = ["S", "SW", "W", "NW", "N", "NE", "E", "SE"];

/// Which way a yaw faces among `ways` (`Direction.fromYRot` for four).
fn facing(yaw: f32, ways: &[&'static str]) -> &'static str {
    let n = ways.len() as f64;
    let i = (f64::from(yaw) / (360.0 / n) + 0.5).floor() as i64;
    ways[i.rem_euclid(ways.len() as i64) as usize]
}

impl HudModule for Coordinates {
    fn id(&self) -> &'static str {
        "coordinates"
    }
    fn category(&self) -> Category {
        Category::World
    }
    fn symbol(&self) -> Symbol {
        Symbol::Axes
    }
    fn name(&self) -> &'static str {
        "Coordinates"
    }
    fn about(&self) -> &'static str {
        "Where you are, as the debug screen shows it"
    }
    fn requires(&self) -> DataReq {
        DataReq::WORLD_POSITION
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 4.0, 46.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 4 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::choice(
                "layout",
                "Layout",
                "",
                &[("lines", "Lines"), ("row", "One Line")],
            ),
            SettingDef::choice(
                "precision",
                "Precision",
                "Whole blocks, or the position to a fraction of one",
                &[
                    ("block", "Blocks"),
                    ("one", "0.1"),
                    ("two", "0.01"),
                    ("three", "0.001"),
                ],
            ),
            SettingDef {
                default: 1,
                ..SettingDef::choice(
                    "direction",
                    "Direction",
                    "Which way you face",
                    &[
                        ("off", "Off"),
                        ("four", "Four Ways"),
                        ("eight", "Eight Ways"),
                    ],
                )
            },
            SettingDef::switch("biome", "Biome", "The biome you stand in", false),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let at = cx.place.or(cx.preview.then_some(Whereabouts {
            position: [128.5, 64.0, -256.5],
            yaw: 180.0,
            biome: Some("Plains"),
        }))?;
        let value = |i: usize| values.get(i).copied().unwrap_or(0);
        let decimals = value(COORDS_PRECISION).min(3);
        let [x, y, z] = at.position.map(|v| {
            if decimals == 0 {
                format!("{}", v.floor() as i64)
            } else {
                format!("{v:.decimals$}")
            }
        });
        let direction = match value(COORDS_DIRECTION) {
            0 => None,
            1 => Some(facing(at.yaw, &FOUR_WAYS)),
            _ => Some(facing(at.yaw, &EIGHT_WAYS)),
        };
        let biome = (value(COORDS_BIOME) != 0).then_some(at.biome.unwrap_or("?"));
        if value(COORDS_LAYOUT) == 0 {
            let mut texts = vec![format!("X: {x}"), format!("Y: {y}"), format!("Z: {z}")];
            texts.extend(direction.map(|d| format!("Facing: {d}")));
            texts.extend(biome.map(|b| format!("Biome: {b}")));
            Some(lines(p, &texts, values))
        } else {
            let mut text = format!("XYZ: {x} / {y} / {z}");
            for part in [direction, biome].into_iter().flatten() {
                text.push_str(" | ");
                text.push_str(part);
            }
            Some(line(p, &text, values))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::tests::Sixes;
    use crate::module::{KeyNames, Keys, MODULES, by_id};
    use ruthenium_ui::hud::HudExtras;

    fn cx(names: &KeyNames) -> HudCtx<'_> {
        HudCtx::empty(names)
    }

    fn defaults(m: &dyn HudModule) -> Vec<usize> {
        m.settings().iter().map(|s| s.default).collect()
    }

    /// What a module draws with its default settings: its size, its fills as
    /// `(x, y, w, h, colour)` and its texts as `(text, x, y, colour, shadow)`.
    #[allow(clippy::type_complexity)]
    fn drawn(
        id: &str,
        cx: &HudCtx<'_>,
        values: &[usize],
    ) -> (
        Option<[f32; 2]>,
        Vec<([f32; 4], u32)>,
        Vec<(String, f32, f32, u32, bool)>,
    ) {
        let mut out = HudExtras::new();
        let size = MODULES[by_id(id).unwrap()].draw(
            cx,
            values,
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        let fills = out
            .quads()
            .iter()
            .map(|q| {
                let [x0, y0, x1, y1] = q.rect;
                ([x0, y0, x1 - x0, y1 - y0], q.color)
            })
            .collect();
        let texts = out
            .texts()
            .iter()
            .map(|t| (t.text.clone(), t.x, t.y, t.color, t.shadow))
            .collect();
        (size, fills, texts)
    }

    #[test]
    fn one_line_modules_say_what_they_know_on_their_ground() {
        let names = KeyNames::default();
        let fps = MODULES[by_id("fps").unwrap()];
        let known = HudCtx {
            fps: Some(crate::Fps {
                average: 143.6,
                low_1: 97.2,
            }),
            ping: Some(37),
            ..cx(&names)
        };
        let (size, fills, texts) = drawn("fps", &known, &defaults(fps));
        // "144 FPS": seven characters, three units of room each side, two above and below.
        assert_eq!(size, Some([48.0, 12.0]));
        assert_eq!(fills, [([0.0, 0.0, 48.0, 12.0], GROUND)]);
        assert_eq!(texts, [("144 FPS".into(), 3.0, 2.0, 0xFFFF_FFFF, true)]);
        // Without the ground, without the shadow, in gold, with the lows.
        let (size, fills, texts) = drawn("fps", &known, &[0, 0, 0xFFFF_AA00, 1]);
        assert_eq!(size, Some([6.0 * 15.0 + 6.0, 12.0]));
        assert!(fills.is_empty());
        assert_eq!(
            texts,
            [("144 FPS | 1% 97".into(), 3.0, 2.0, 0xFFFF_AA00, false)]
        );
        assert_eq!(drawn("ping", &known, &[1, 1, 0]).2[0].0, "37 ms");
    }

    #[test]
    fn ping_has_a_precise_mode_that_falls_back_to_the_player_lists() {
        use crate::module::{Gate, ServerPolicy, hidden};
        let names = KeyNames::default();
        let reading = PingReading {
            latest: 31.26,
            average: 28.04,
            jitter: 2.55,
        };
        let known = HudCtx {
            ping: Some(37),
            precise_ping: Some(reading),
            ..cx(&names)
        };
        // The player list's by default; Precise: the second's average, to a tenth.
        assert_eq!(drawn("ping", &known, &[1, 1, 0, 0, 0, 0]).2[0].0, "37 ms");
        let (size, _, texts) = drawn("ping", &known, &[1, 1, 0, 1, 0, 0]);
        assert_eq!(texts[0].0, "28.0 ms");
        assert_eq!(size, Some([6.0 * 7.0 + 6.0, 12.0]));
        // The latest, with the jitter.
        assert_eq!(
            drawn("ping", &known, &[1, 1, 0, 1, 1, 1]).2[0].0,
            "31.3 ms \u{b1} 2.5"
        );
        // No echo yet, or the server turned it off (the session then reads none): the
        // player list's.
        let waiting = HudCtx {
            precise_ping: None,
            ..known
        };
        assert_eq!(drawn("ping", &waiting, &[1, 1, 0, 1, 0, 0]).2[0].0, "37 ms");
        // In the editor, Precise's stand-in.
        let preview = HudCtx {
            preview: true,
            ..cx(&names)
        };
        assert_eq!(
            drawn("ping", &preview, &[1, 1, 0, 1, 0, 0]).2[0].0,
            "24.1 ms"
        );
        // The session sends only while Ping is on in Precise mode.
        let mut p = Profile::default();
        let i = by_id("ping").unwrap();
        p.state_mut(i).enabled = true;
        assert!(!precise_ping_on(&p));
        p.state_mut(i).values[PING_MODE] = 1;
        assert!(precise_ping_on(&p));
        p.state_mut(i).enabled = false;
        assert!(!precise_ping_on(&p));
        // Ping itself stays: a server turns off only the mode.
        let off = ServerPolicy::disabling(&["precise_ping", "ping"]);
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server: &off,
        };
        assert_eq!(hidden(MODULES[i], true, &gate), None);
    }

    #[test]
    fn what_is_not_known_shows_nothing_but_in_the_editor() {
        let names = KeyNames::default();
        let unknown = cx(&names);
        for id in ["fps", "ping"] {
            let (size, fills, texts) = drawn(id, &unknown, &[1, 1, 0, 0]);
            assert!(
                size.is_none() && fills.is_empty() && texts.is_empty(),
                "{id}"
            );
        }
        let preview = HudCtx {
            preview: true,
            ..unknown
        };
        assert_eq!(drawn("fps", &preview, &[1, 1, 0, 0]).2[0].0, "240 FPS");
        assert_eq!(drawn("ping", &preview, &[1, 1, 0]).2[0].0, "20 ms");
        // Every module that draws a part of the HUD shows something there (but Zoom,
        // whose text is off until asked for).
        for &m in MODULES.iter().filter(|m| m.on_hud() && m.id() != "zoom") {
            assert!(
                drawn(m.id(), &preview, &defaults(m)).0.is_some(),
                "{}",
                m.id()
            );
        }
    }

    #[test]
    fn coordinates_say_where_the_player_is_and_which_way_it_faces() {
        let names = KeyNames::default();
        let here = HudCtx {
            place: Some(Whereabouts {
                position: [-12.26, 70.0, 300.87],
                yaw: -100.0,
                biome: Some("Dark Forest"),
            }),
            ..cx(&names)
        };
        let coords = MODULES[by_id("coordinates").unwrap()];
        // Lines, whole blocks (the block the feet are in: -12.26 is in -13), the four
        // ways as the debug screen names them, no biome.
        let (size, fills, texts) = drawn("coordinates", &here, &defaults(coords));
        let said: Vec<&str> = texts.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(said, ["X: -13", "Y: 70", "Z: 300", "Facing: East (+X)"]);
        // Four lines, nine units apart, on one ground as wide as the widest.
        let widest = 6.0 * "Facing: East (+X)".len() as f32 + 6.0;
        assert_eq!(size, Some([widest, 8.0 + 3.0 * 9.0 + 4.0]));
        assert_eq!(fills, [([0.0, 0.0, widest, 39.0], GROUND)]);
        assert_eq!((texts[0].1, texts[0].2), (3.0, 2.0));
        assert_eq!((texts[3].1, texts[3].2), (3.0, 29.0));
        // One line, to a hundredth, eight ways, with the biome.
        let (_, _, texts) = drawn("coordinates", &here, &[1, 1, 0, 1, 2, 2, 1]);
        assert_eq!(texts.len(), 1);
        assert_eq!(texts[0].0, "XYZ: -12.26 / 70.00 / 300.87 | E | Dark Forest");
        // No direction; the biome where no chunk is loaded.
        let nowhere = HudCtx {
            place: Some(Whereabouts {
                biome: None,
                ..here.place.unwrap()
            }),
            ..here
        };
        let (_, _, texts) = drawn("coordinates", &nowhere, &[1, 1, 0, 0, 1, 0, 1]);
        let said: Vec<&str> = texts.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(said, ["X: -12.3", "Y: 70.0", "Z: 300.9", "Biome: ?"]);
        // Out of a world, nothing.
        assert!(
            drawn("coordinates", &cx(&names), &defaults(coords))
                .0
                .is_none()
        );
    }

    #[test]
    fn facing_follows_the_games_yaw() {
        // 0 looks south, 90 west, 180 north, -90 east; a half step rounds up.
        assert_eq!(facing(0.0, &FOUR_WAYS), "South (+Z)");
        assert_eq!(facing(90.0, &FOUR_WAYS), "West (-X)");
        assert_eq!(facing(180.0, &FOUR_WAYS), "North (-Z)");
        assert_eq!(facing(-180.0, &FOUR_WAYS), "North (-Z)");
        assert_eq!(facing(-90.0, &FOUR_WAYS), "East (+X)");
        assert_eq!(facing(44.9, &FOUR_WAYS), "South (+Z)");
        assert_eq!(facing(45.0, &FOUR_WAYS), "West (-X)");
        assert_eq!(facing(-45.1, &FOUR_WAYS), "East (+X)");
        assert_eq!(facing(720.0 + 135.0, &EIGHT_WAYS), "NW");
        assert_eq!(facing(-135.0, &EIGHT_WAYS), "NE");
        assert_eq!(facing(-22.4, &EIGHT_WAYS), "S");
        assert_eq!(facing(-22.5, &EIGHT_WAYS), "S");
        assert_eq!(facing(-22.6, &EIGHT_WAYS), "SE");
    }

    #[test]
    fn keystrokes_light_the_keys_that_are_held() {
        let names = KeyNames {
            forward: "Up".into(),
            ..KeyNames::default()
        };
        let held = HudCtx {
            keys: Keys {
                forward: true,
                attack: true,
                jump: true,
                ..Keys::default()
            },
            ..cx(&names)
        };
        let keys = MODULES[by_id("keystrokes").unwrap()];
        let (size, fills, texts) = drawn("keystrokes", &held, &defaults(keys));
        // Three keys wide; two rows of keys, the buttons, the bar.
        assert_eq!(size, Some([58.0, 20.0 + 20.0 + 16.0 + 10.0]));
        // W over A S D, two buttons, the bar's ground and the bar.
        assert_eq!(fills.len(), 8);
        assert_eq!(fills[0], ([20.0, 0.0, 18.0, 18.0], HELD_GROUND));
        assert_eq!(fills[1], ([0.0, 20.0, 18.0, 18.0], GROUND));
        assert_eq!(fills[4], ([0.0, 40.0, 28.0, 14.0], HELD_GROUND));
        assert_eq!(fills[5], ([30.0, 40.0, 28.0, 14.0], GROUND));
        assert_eq!(fills[6], ([0.0, 56.0, 58.0, 10.0], HELD_GROUND));
        assert_eq!(fills[7], ([14.5, 60.0, 29.0, 2.0], HELD_TEXT));
        // The binding's own name, centred on whole units: dark on a held key.
        assert_eq!(texts[0], ("Up".into(), 23.0, 5.0, HELD_TEXT, false));
        assert_eq!(texts[1], ("A".into(), 6.0, 25.0, 0xFFFF_FFFF, true));
        assert_eq!(texts[4].0, "LMB");
        // Without the buttons and the bar: the keys alone.
        let (size, fills, _) = drawn("keystrokes", &held, &[1, 0, 0, 0]);
        assert_eq!((size, fills.len()), (Some([58.0, 38.0]), 4));
    }
}
