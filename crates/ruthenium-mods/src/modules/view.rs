//! How the world is seen: the field of view and how much each of its causes changes it
//! (FOV Changer), a zoom held on a key (Zoom), dropped items that tumble as they fall
//! and come to rest on a side (Item Physics), and capes that bend and flutter as their
//! wearers move (Capes).
//!
//! These change the camera or the drawing, not the HUD, so they act through the client
//! rather than through [`HudModule::draw`]: it reads [`fov_change`], [`zoom_config`]
//! with a [`ZoomState`], [`item_physics_on`] with [`item_physics_tumble`], and
//! [`cape_config`]. None of it reaches the server: the rotation the server is sent is
//! the camera's as it turns, a dropped item's place is the server's, and a cape is only
//! drawn. The FOV Changer, Item Physics and Capes have no part on the HUD (they draw
//! nothing, the editor included: [`HudModule::on_hud`]); Zoom shows how far it zooms
//! while it does.

use super::{BACKGROUND, COLOUR, LINE_SETTINGS, SHADOW, line};
use crate::module::SPACE_STYLE;
use crate::module::{
    Category, Gate, HudCtx, HudModule, Kind, MODULES, Painter, Policy, SettingDef, by_id, hidden,
};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;
use ruthenium_ui::modern::Symbol;

/// Whether the module `id` acts now: on, and allowed. The HUD being hidden (F1) does not
/// stop what changes the camera.
fn view_active(id: &str, profile: &Profile, gate: &Gate<'_>) -> Option<usize> {
    let i = by_id(id)?;
    let gate = Gate {
        hud_hidden: false,
        ..*gate
    };
    hidden(MODULES[i], profile.state(i).enabled, &gate)
        .is_none()
        .then_some(i)
}

/// A share of a cause, 0 to 100 percent in steps of five; all of it at first.
const fn share(key: &'static str, label: &'static str, detail: &'static str) -> SettingDef {
    SettingDef {
        key,
        label,
        detail,
        kind: Kind::Slider {
            min: 0,
            max: 100,
            step: 5,
            suffix: "%",
        },
        default: 20,
    }
}

/// The FOV Changer's settings, in order.
const FOV_OWN: usize = 0;
const FOV_DEGREES: usize = 1;
const FOV_SPRINT: usize = 2;
const FOV_SPEED: usize = 3;
const FOV_FLYING: usize = 4;
const FOV_BOW: usize = 5;
const FOV_SPYGLASS: usize = 6;
const FOV_FLUID: usize = 7;

/// The game's own range for the FOV option (`Options.fov`: 30 to 110). A field of view
/// beyond it is not to be had.
const FOV_MIN: i32 = 30;
const FOV_MAX: i32 = 110;

#[derive(Debug)]
pub(crate) struct FovChanger;

impl HudModule for FovChanger {
    fn id(&self) -> &'static str {
        "fov"
    }
    fn name(&self) -> &'static str {
        "FOV Changer"
    }
    fn about(&self) -> &'static str {
        "Your field of view, and how much speed, flight, items and water change it"
    }
    fn category(&self) -> Category {
        Category::View
    }
    fn symbol(&self) -> Symbol {
        Symbol::Fov
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 8] = [
            SettingDef::switch(
                "own_fov",
                "Own Field of View",
                "Use the field of view below instead of the game's FOV option",
                false,
            ),
            SettingDef {
                key: "degrees",
                label: "Field of View",
                detail: "In degrees, within the game's own 30 to 110",
                kind: Kind::Slider {
                    min: FOV_MIN,
                    max: FOV_MAX,
                    step: 1,
                    suffix: "",
                },
                // The game's default, 70.
                default: (70 - FOV_MIN) as usize,
            },
            share("sprint", "Sprinting", "How much of its widening is kept"),
            share("speed", "Speed Effects", "Speed, Slowness and the like"),
            share("flying", "Flying", "How much of its widening is kept"),
            share("bow", "Drawing a Bow", "How much of its narrowing is kept"),
            share("spyglass", "Spyglass", "How much of its narrowing is kept"),
            share(
                "fluid",
                "Water and Lava",
                "How much of their narrowing is kept",
            ),
        ];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// How much of each cause of a change in the field of view is kept, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FovShares {
    pub sprint: f32,
    pub speed: f32,
    pub flying: f32,
    pub bow: f32,
    pub spyglass: f32,
    /// The eyes in water or lava (`Camera.modifyFovBasedOnDeathOrFluid`).
    pub fluid: f32,
}

/// What the FOV Changer asks of the camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FovChange {
    /// The field of view in degrees in place of the game's option, if one is set.
    pub degrees: Option<u32>,
    pub shares: FovShares,
}

/// What the FOV Changer asks of the camera now; `None` while it is off (the camera is
/// then vanilla's).
pub fn fov_change(profile: &Profile, gate: &Gate<'_>) -> Option<FovChange> {
    let i = view_active("fov", profile, gate)?;
    let values = &profile.state(i).values;
    let value = |k: usize| {
        values
            .get(k)
            .copied()
            .unwrap_or(FovChanger.settings()[k].default)
    };
    let share = |k: usize| (value(k) * 5).min(100) as f32 / 100.0;
    let degrees = (value(FOV_OWN) != 0)
        .then(|| (FOV_MIN + value(FOV_DEGREES) as i32).clamp(FOV_MIN, FOV_MAX) as u32);
    Some(FovChange {
        degrees,
        shares: FovShares {
            sprint: share(FOV_SPRINT),
            speed: share(FOV_SPEED),
            flying: share(FOV_FLYING),
            bow: share(FOV_BOW),
            spyglass: share(FOV_SPYGLASS),
            fluid: share(FOV_FLUID),
        },
    })
}

/// Zoom's settings past the first three, in order.
const ZOOM_FACTOR: usize = LINE_SETTINGS;
const ZOOM_SMOOTH: usize = LINE_SETTINGS + 1;
const ZOOM_WHEEL: usize = LINE_SETTINGS + 2;
const ZOOM_MOUSE: usize = LINE_SETTINGS + 3;
const ZOOM_CINEMATIC: usize = LINE_SETTINGS + 4;
const ZOOM_READOUT: usize = LINE_SETTINGS + 5;

/// The least and the most a zoom can be (a spyglass's is ten times).
const ZOOM_MIN: f32 = 1.0;
const ZOOM_MAX: f32 = 10.0;
/// A notch of the wheel zooms this many times further, or back.
const ZOOM_NOTCH: f32 = 1.25;
/// How fast a smooth zoom comes to where it goes: what is left of the way shrinks by
/// `e` every this many seconds (so it is nineteen twentieths there in three of them).
const ZOOM_EASE_SECONDS: f32 = 0.05;

#[derive(Debug)]
pub(crate) struct Zoom;

impl HudModule for Zoom {
    fn id(&self) -> &'static str {
        "zoom"
    }
    fn name(&self) -> &'static str {
        "Zoom"
    }
    fn about(&self) -> &'static str {
        "Zooms in while its key is held (C, on the Controls page)"
    }
    fn category(&self) -> Category {
        Category::View
    }
    fn symbol(&self) -> Symbol {
        Symbol::Zoom
    }
    fn policy(&self) -> Policy {
        Policy::ServerDependent { default_on: true }
    }
    fn default_placement(&self) -> Placement {
        // Under the crosshair, clear of the attack indicator under it.
        Placement::new(Anchor::Centre, 0.0, 24.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 6 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef {
                key: "factor",
                label: "Zoom",
                detail: "How many times closer",
                kind: Kind::Slider {
                    min: 2,
                    max: 10,
                    step: 1,
                    suffix: "x",
                },
                // Four times, as zoom mods have it.
                default: 2,
            },
            SettingDef::switch(
                "smooth",
                "Smooth Zoom",
                "Glide in and out instead of jumping",
                true,
            ),
            SettingDef::switch(
                "wheel",
                "Scroll to Zoom",
                "While the key is held the wheel zooms, not the hotbar",
                true,
            ),
            SettingDef::switch(
                "slower_mouse",
                "Slower Mouse",
                "The mouse turns slower the closer you zoom, as with a spyglass",
                true,
            ),
            SettingDef::switch(
                "cinematic",
                "Cinematic Camera",
                "The game's smooth camera while zoomed",
                false,
            ),
            SettingDef::switch(
                "readout",
                "Show Text",
                "\"Zoom 4.0x\" on the HUD while you zoom",
                false,
            ),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        if values.get(ZOOM_READOUT).is_some_and(|v| *v == 0) {
            return None;
        }
        let factor = cx.zoom.or(cx.preview.then_some(4.0))?;
        Some(line(p, &format!("Zoom {factor:.1}x"), values))
    }
}

/// How Zoom zooms, while it is on and allowed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomConfig {
    /// How many times closer, when the key goes down.
    pub factor: f32,
    pub smooth: bool,
    pub wheel: bool,
    pub slower_mouse: bool,
    pub cinematic: bool,
}

/// How Zoom zooms now; `None` while it is off or the server does not allow it.
pub fn zoom_config(profile: &Profile, gate: &Gate<'_>) -> Option<ZoomConfig> {
    let i = view_active("zoom", profile, gate)?;
    let values = &profile.state(i).values;
    let value = |k: usize| values.get(k).copied().unwrap_or(Zoom.settings()[k].default);
    Some(ZoomConfig {
        factor: ((2 + value(ZOOM_FACTOR)) as f32).clamp(ZOOM_MIN, ZOOM_MAX),
        smooth: value(ZOOM_SMOOTH) != 0,
        wheel: value(ZOOM_WHEEL) != 0,
        slower_mouse: value(ZOOM_MOUSE) != 0,
        cinematic: value(ZOOM_CINEMATIC) != 0,
    })
}

/// A zoom as it goes, frame by frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomState {
    /// The key is held (and the module on).
    held: bool,
    /// How many times closer it is to be while held: the setting's when the key went
    /// down, then as the wheel turns it.
    factor: f32,
    /// How many times closer it is now (1: not at all).
    now: f32,
    /// What the frame was zoomed with.
    config: Option<ZoomConfig>,
}

impl Default for ZoomState {
    fn default() -> ZoomState {
        ZoomState {
            held: false,
            factor: 1.0,
            now: 1.0,
            config: None,
        }
    }
}

impl ZoomState {
    /// A frame `seconds` long: the key is `held` (in the world, with no screen open),
    /// the module as `config` says (`None`: off, and the view is the game's at once).
    pub fn frame(&mut self, held: bool, config: Option<ZoomConfig>, seconds: f32) {
        self.config = config;
        let Some(c) = config else {
            *self = ZoomState::default();
            return;
        };
        if held && !self.held {
            self.factor = c.factor;
        }
        self.held = held;
        let target = if held { self.factor } else { 1.0 };
        if !c.smooth {
            self.now = target;
            return;
        }
        // Eased by the logarithm: each doubling takes as long.
        let (at, to) = (self.now.ln(), target.ln());
        let left = (at - to) * (-seconds.max(0.0) / ZOOM_EASE_SECONDS).exp();
        self.now = if left.abs() < 1e-3 {
            target
        } else {
            (to + left).exp()
        };
    }

    /// The wheel turned `notches` (up: closer) in the world: true if the zoom took it
    /// (the hotbar then does not).
    pub fn wheel(&mut self, notches: f32) -> bool {
        if !self.held || !self.config.is_some_and(|c| c.wheel) {
            return false;
        }
        self.factor = (self.factor * ZOOM_NOTCH.powf(notches)).clamp(ZOOM_MIN, ZOOM_MAX);
        true
    }

    /// What the field of view is divided by (1: not zoomed).
    pub fn divisor(&self) -> f32 {
        self.now
    }

    /// How far it zooms while the key is held, for the HUD.
    pub fn shown(&self) -> Option<f32> {
        self.held.then_some(self.factor)
    }

    /// What the mouse's turn is scaled by (1: as the game turns it).
    pub fn turn_scale(&self) -> f64 {
        match self.config {
            Some(c) if c.slower_mouse => 1.0 / f64::from(self.now),
            _ => 1.0,
        }
    }

    /// The game's smooth camera is to turn the view now.
    pub fn cinematic(&self) -> bool {
        self.held && self.config.is_some_and(|c| c.cinematic)
    }
}

#[derive(Debug)]
pub(crate) struct ItemPhysics;

impl HudModule for ItemPhysics {
    fn id(&self) -> &'static str {
        "item_physics"
    }
    fn name(&self) -> &'static str {
        "Item Physics"
    }
    fn about(&self) -> &'static str {
        "Dropped items tumble as they fall and settle flat on the ground"
    }
    fn category(&self) -> Category {
        Category::View
    }
    fn symbol(&self) -> Symbol {
        Symbol::ItemPhysics
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 1] = [SettingDef {
            key: "tumble",
            label: "Tumble",
            detail: "How hard items spin and roll; none lays them flat",
            kind: Kind::Slider {
                min: 0,
                max: 200,
                step: 10,
                suffix: "%",
            },
            // As made, 100%.
            default: 10,
        }];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// Whether dropped items are to tumble and lie flat now.
pub fn item_physics_on(profile: &Profile, gate: &Gate<'_>) -> bool {
    view_active("item_physics", profile, gate).is_some()
}

/// How strongly dropped items tumble with Item Physics on (1: as made, up to 2; 0: they
/// lie flat and still), whether or not it is on.
pub fn item_physics_tumble(profile: &Profile) -> f32 {
    let Some(i) = by_id("item_physics") else {
        return 1.0;
    };
    let value = profile
        .state(i)
        .values
        .first()
        .copied()
        .unwrap_or(ItemPhysics.settings()[0].default);
    (value * 10).min(200) as f32 / 100.0
}

#[derive(Debug)]
pub(crate) struct Capes;

impl HudModule for Capes {
    fn id(&self) -> &'static str {
        "capes"
    }
    fn name(&self) -> &'static str {
        "Capes"
    }
    fn about(&self) -> &'static str {
        "Capes bend and flutter as players move"
    }
    fn category(&self) -> Category {
        Category::View
    }
    fn symbol(&self) -> Symbol {
        Symbol::Capes
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 2] = [
            SettingDef {
                default: 10,
                ..share(
                    "stiffness",
                    "Stiffness",
                    "Higher values keep the cape straighter",
                )
            },
            SettingDef {
                default: 8,
                ..share(
                    "flutter",
                    "Flutter",
                    "How much the cape ripples in the breeze",
                )
            },
        ];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// Fractions of the full slider ranges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CapeConfig {
    pub stiffness: f32,
    pub flutter: f32,
}

pub fn cape_config(profile: &Profile, gate: &Gate<'_>) -> Option<CapeConfig> {
    let values = &profile.state(view_active("capes", profile, gate)?).values;
    let fraction = |i: usize| {
        values
            .get(i)
            .copied()
            .unwrap_or(Capes.settings()[i].default)
            .min(20) as f32
            / 20.0
    };
    Some(CapeConfig {
        stiffness: fraction(0),
        flutter: fraction(1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::tests::Sixes;
    use crate::module::{KeyNames, ServerPolicy};
    use ruthenium_ui::hud::HudExtras;

    fn gate(server: &ServerPolicy) -> Gate<'_> {
        Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server,
        }
    }

    fn on(id: &str) -> (Profile, usize) {
        let mut p = Profile::default();
        let i = by_id(id).unwrap();
        p.state_mut(i).enabled = true;
        (p, i)
    }

    /// The texts a module draws, and its size.
    fn drawn(id: &str, cx: &HudCtx<'_>, values: &[usize]) -> (Option<[f32; 2]>, Vec<String>) {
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
        (size, out.texts().iter().map(|t| t.text.clone()).collect())
    }

    #[test]
    fn the_fov_changer_keeps_the_games_range_and_shares_each_cause() {
        let open = ServerPolicy::default();
        let (mut p, i) = on("fov");
        // Off: the camera is the game's.
        assert_eq!(fov_change(&Profile::default(), &gate(&open)), None);
        // On, as it starts: the game's option, every cause whole.
        let whole = FovShares {
            sprint: 1.0,
            speed: 1.0,
            flying: 1.0,
            bow: 1.0,
            spyglass: 1.0,
            fluid: 1.0,
        };
        assert_eq!(
            fov_change(&p, &gate(&open)),
            Some(FovChange {
                degrees: None,
                shares: whole
            })
        );
        // Its own field of view (the slider's first step is 30, its last 110), the
        // sprint at half and the bow at none.
        let values = &mut p.state_mut(i).values;
        values[FOV_OWN] = 1;
        values[FOV_DEGREES] = 60;
        values[FOV_SPRINT] = 10;
        values[FOV_BOW] = 0;
        values[FOV_FLUID] = 5;
        let change = fov_change(&p, &gate(&open)).unwrap();
        assert_eq!(change.degrees, Some(90));
        assert_eq!(
            change.shares,
            FovShares {
                sprint: 0.5,
                bow: 0.0,
                fluid: 0.25,
                ..whole
            }
        );
        // Nothing past the game's range can be set, by the screen or by the file.
        let def = &FovChanger.settings()[FOV_DEGREES];
        assert_eq!(def.kind.values(), 81);
        p.state_mut(i).values[FOV_DEGREES] = 500;
        assert_eq!(fov_change(&p, &gate(&open)).unwrap().degrees, Some(110));
        let text = "[hud.fov]\nenabled = true\nown_fov = true\ndegrees = 150\nsprint = 35\n";
        let read = Profile::parse(text).unwrap();
        let change = fov_change(&read, &gate(&open)).unwrap();
        assert_eq!(change.degrees, Some(70));
        assert_eq!(change.shares.sprint, 0.35);
        // The HUD hidden does not undo it; a server cannot turn it off.
        let f1 = Gate {
            hud_hidden: true,
            ..gate(&open)
        };
        assert!(fov_change(&p, &f1).is_some());
        let strict = ServerPolicy::disabling(&["fov"]);
        assert!(fov_change(&p, &gate(&strict)).is_some());
    }

    #[test]
    fn view_settings_go_through_the_file_and_back() {
        let (mut p, fov) = on("fov");
        let zoom = by_id("zoom").unwrap();
        p.state_mut(fov).values = vec![1, 15, 0, 7, 20, 3, 12, 4];
        p.state_mut(zoom).enabled = true;
        let n = p.state(zoom).values.len();
        p.state_mut(zoom).values[n - 7..n - 1].copy_from_slice(&[8, 0, 0, 1, 1, 0]);
        let text = p.to_toml();
        assert!(text.contains("degrees = 45"), "{text}");
        assert!(text.contains("speed = 35"), "{text}");
        assert!(text.contains("fluid = 20"), "{text}");
        assert!(text.contains("factor = 10"), "{text}");
        assert!(text.contains("cinematic = true"), "{text}");
        assert_eq!(Profile::parse(&text), Ok(p));
    }

    #[test]
    fn zoom_is_the_servers_to_allow_and_shows_how_far_it_zooms() {
        let open = ServerPolicy::default();
        let (mut p, i) = on("zoom");
        let config = zoom_config(&p, &gate(&open)).unwrap();
        assert_eq!(
            config,
            ZoomConfig {
                factor: 4.0,
                smooth: true,
                wheel: true,
                slower_mouse: true,
                cinematic: false,
            }
        );
        assert_eq!(zoom_config(&Profile::default(), &gate(&open)), None);
        // A server that turns it off has it off; the HUD hidden does not.
        let strict = ServerPolicy::disabling(&["zoom"]);
        assert_eq!(zoom_config(&p, &gate(&strict)), None);
        assert_eq!(
            MODULES[i].policy(),
            Policy::ServerDependent { default_on: true }
        );
        let f1 = Gate {
            hud_hidden: true,
            ..gate(&open)
        };
        assert!(zoom_config(&p, &f1).is_some());
        p.state_mut(i).values[ZOOM_FACTOR] = 8;
        assert_eq!(zoom_config(&p, &gate(&open)).unwrap().factor, 10.0);
        // The readout: only while zooming (and in the editor), on its ground.
        let names = KeyNames::default();
        let defaults: Vec<usize> = Zoom.settings().iter().map(|s| s.default).collect();
        // Off unless asked for.
        assert_eq!(defaults[ZOOM_READOUT], 0);
        let mut shown = defaults.clone();
        shown[ZOOM_READOUT] = 1;
        let defaults = shown;
        let idle = HudCtx::empty(&names);
        assert_eq!(drawn("zoom", &idle, &defaults), (None, vec![]));
        let zooming = HudCtx {
            zoom: Some(6.25),
            ..idle
        };
        let (size, texts) = drawn("zoom", &zooming, &defaults);
        assert_eq!(texts, ["Zoom 6.2x"]);
        assert_eq!(size, Some([6.0 * 9.0 + 6.0, 12.0]));
        let preview = HudCtx {
            preview: true,
            ..idle
        };
        assert_eq!(drawn("zoom", &preview, &defaults).1, ["Zoom 4.0x"]);
        let mut quiet = defaults.clone();
        quiet[ZOOM_READOUT] = 0;
        assert_eq!(drawn("zoom", &zooming, &quiet).0, None);
        assert_eq!(drawn("zoom", &preview, &quiet).0, None);
    }

    const CONFIG: ZoomConfig = ZoomConfig {
        factor: 4.0,
        smooth: false,
        wheel: true,
        slower_mouse: true,
        cinematic: true,
    };

    #[test]
    fn a_zoom_follows_its_key_and_the_wheel_while_it_is_held() {
        let mut z = ZoomState::default();
        z.frame(false, Some(CONFIG), 0.016);
        assert_eq!((z.divisor(), z.shown(), z.turn_scale()), (1.0, None, 1.0));
        assert!(!z.cinematic());
        // Not held, the wheel is the hotbar's.
        assert!(!z.wheel(1.0));
        z.frame(true, Some(CONFIG), 0.016);
        assert_eq!(
            (z.divisor(), z.shown(), z.turn_scale()),
            (4.0, Some(4.0), 0.25)
        );
        assert!(z.cinematic());
        // A notch up: a quarter closer; down twice: back past where it started.
        assert!(z.wheel(1.0));
        z.frame(true, Some(CONFIG), 0.016);
        assert_eq!(z.divisor(), 5.0);
        assert!(z.wheel(-2.0));
        z.frame(true, Some(CONFIG), 0.016);
        assert!((z.divisor() - 3.2).abs() < 1e-5);
        // Never past ten times, nor less than none.
        assert!(z.wheel(40.0));
        z.frame(true, Some(CONFIG), 0.016);
        assert_eq!(z.divisor(), 10.0);
        assert!(z.wheel(-80.0));
        z.frame(true, Some(CONFIG), 0.016);
        assert_eq!(z.divisor(), 1.0);
        // Let go: back at once; pressed again, the setting's zoom again.
        z.frame(false, Some(CONFIG), 0.016);
        assert_eq!((z.divisor(), z.shown()), (1.0, None));
        z.frame(true, Some(CONFIG), 0.016);
        assert_eq!(z.divisor(), 4.0);
        // Without the wheel or the slower mouse.
        let plain = ZoomConfig {
            wheel: false,
            slower_mouse: false,
            cinematic: false,
            ..CONFIG
        };
        z.frame(true, Some(plain), 0.016);
        assert!(!z.wheel(1.0));
        assert_eq!(z.turn_scale(), 1.0);
        assert!(!z.cinematic());
        // The module turned off (or forbidden) while held: the game's view at once.
        z.frame(true, None, 0.016);
        assert_eq!(z, ZoomState::default());
        assert!(!z.wheel(1.0));
    }

    #[test]
    fn a_smooth_zoom_glides_there_and_back() {
        let smooth = ZoomConfig {
            smooth: true,
            ..CONFIG
        };
        let mut z = ZoomState::default();
        z.frame(true, Some(smooth), 0.05);
        // One time constant: e times closer to four times (by the logarithm).
        let one = (4.0f32.ln() * (1.0 - (-1.0f32).exp())).exp();
        assert!((z.divisor() - one).abs() < 1e-4, "{}", z.divisor());
        assert!((z.turn_scale() - 1.0 / f64::from(one)).abs() < 1e-6);
        // Further each frame, and there before long.
        let mut last = z.divisor();
        for _ in 0..10 {
            z.frame(true, Some(smooth), 0.016);
            assert!(z.divisor() > last && z.divisor() <= 4.0);
            last = z.divisor();
        }
        for _ in 0..100 {
            z.frame(true, Some(smooth), 0.016);
        }
        assert_eq!(z.divisor(), 4.0);
        // And back.
        z.frame(false, Some(smooth), 0.05);
        assert!(z.divisor() > 1.0 && z.divisor() < 4.0);
        for _ in 0..100 {
            z.frame(false, Some(smooth), 0.016);
        }
        assert_eq!(z.divisor(), 1.0);
    }

    #[test]
    fn capes_follow_the_profile_even_with_the_hud_hidden() {
        let open = ServerPolicy::default();
        let hidden = Gate {
            hud_hidden: true,
            ..gate(&open)
        };
        assert_eq!(cape_config(&Profile::default(), &hidden), None);
        let (p, _) = on("capes");
        assert_eq!(
            cape_config(&p, &hidden),
            Some(CapeConfig {
                stiffness: 0.5,
                flutter: 0.4
            })
        );
        let read =
            Profile::parse("[hud.capes]\nenabled = true\nstiffness = 75\nflutter = 0\n").unwrap();
        assert_eq!(
            cape_config(&read, &hidden),
            Some(CapeConfig {
                stiffness: 0.75,
                flutter: 0.0
            })
        );
    }

    #[test]
    fn view_modules_without_a_hud_element() {
        let open = ServerPolicy::default();
        assert!(!item_physics_on(&Profile::default(), &gate(&open)));
        let (mut p, i) = on("item_physics");
        assert!(item_physics_on(&p, &gate(&open)));
        // Tumbling as made at first; none to twice as hard, by the screen or the file.
        assert_eq!(item_physics_tumble(&p), 1.0);
        p.state_mut(i).values[0] = 0;
        assert_eq!(item_physics_tumble(&p), 0.0);
        p.state_mut(i).values[0] = 99;
        assert_eq!(item_physics_tumble(&p), 2.0);
        let read = Profile::parse(
            "[hud.item_physics]
enabled = true
tumble = 150
",
        )
        .unwrap();
        assert_eq!(item_physics_tumble(&read), 1.5);
        assert!(item_physics_on(&read, &gate(&open)));
        let names = KeyNames::default();
        let preview = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        for id in ["fov", "item_physics", "capes"] {
            let m = MODULES[by_id(id).unwrap()];
            let values: Vec<usize> = m.settings().iter().map(|s| s.default).collect();
            assert_eq!(drawn(id, &preview, &values), (None, vec![]), "{id}");
            assert_eq!(m.category(), Category::View);
            assert!(!m.on_hud(), "{id}");
        }
        assert!(MODULES[by_id("zoom").unwrap()].on_hud());
    }
}
