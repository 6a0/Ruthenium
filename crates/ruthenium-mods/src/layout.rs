//! A frame's modules laid out into the HUD's lists.

use ruthenium_ui::hud::{HudExtras, PartPlace};

use crate::module::{Gate, Hidden, HudCtx, MODULES, Measure, Painter, hidden, space_style};
use crate::place::{Rect, on_pixel};
use crate::profile::Profile;

/// The screen the modules are laid out on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// The GUI's size in its own units.
    pub screen: [f32; 2],
    /// Pixels to a GUI unit (the GUI scale): modules start on whole pixels.
    pub px: f32,
    /// The HUD editor is open: every module is laid out, those that do not show faintly.
    pub editing: bool,
}

/// A module as a frame has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// Its place in [`MODULES`].
    pub module: usize,
    /// Where it is on the screen, at its size factor.
    pub rect: Rect,
    /// Its size at a scale of 1.
    pub size: [f32; 2],
    /// Why it would not show outside the editor.
    pub hidden: Option<Hidden>,
}

/// What a frame laid out, for the editor.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    pub screen: [f32; 2],
    pub placed: Vec<Placed>,
    /// Non-module vanilla HUD boxes (`x, y, w, h` in GUI units) currently shown on the
    /// screen: snap targets for drags, never selectable or draggable themselves.
    pub snap_targets: Vec<Rect>,
}

/// How much of a module that does not show is seen in the editor.
const FAINT: f32 = 0.4;

fn fade(color: u32, k: f32) -> u32 {
    let alpha = ((color >> 24) as f32 * k) as u32;
    alpha << 24 | color & 0x00FF_FFFF
}

/// Fast-path layout when no custom HUD module is enabled and the HUD editor is closed:
/// computes only the vanilla interface part placements/hides (`HudParts`) without
/// constructing a live `HudCtx` or running per-module `draw` callbacks.
pub fn interface_parts(
    profile: &Profile,
    gate: &Gate<'_>,
    px: f32,
    utc_offset: i32,
) -> ruthenium_ui::hud::HudParts {
    let mut parts = ruthenium_ui::hud::HudParts {
        px,
        ..Default::default()
    };
    let names = crate::module::KeyNames::default();
    let cx = HudCtx {
        fps: None,
        ping: None,
        keys: Default::default(),
        key_names: &names,
        place: None,
        zoom: None,
        clock: None,
        clock_locale: Default::default(),
        joined: None,
        playtime: None,
        playtime_all: None,
        server_icon: None,
        trackpad: None,
        effects: &[],
        tick_rate: 20.0,
        partial_tick: 0.0,
        equipment: None,
        cooldowns: &[],
        kit: None,
        toggles: None,
        nourishment: None,
        hits: None,
        preview: false,
        hud_parts: Default::default(),
        utc_offset,
        memory: None,
        tps: None,
        precise_ping: None,
        packs: None,
        local_packs: &[],
    };
    for (i, module) in MODULES.iter().enumerate() {
        if !module.default_enabled() {
            continue;
        }
        let state = profile.state(i);
        let why = hidden(*module, state.enabled, gate);
        let unmoved = state.placement == module.default_placement();
        if matches!(why, None | Some(Hidden::HudHidden)) {
            let p = state.placement;
            let place = (!unmoved).then(|| PartPlace {
                unit: p.anchor.unit(),
                offset: p.offset,
                scale: p.scale,
            });
            module.place_part(&cx, &state.values, place, &mut parts);
        }
        if why == Some(Hidden::Off) {
            module.interface_hide_part(&mut parts);
        }
    }
    parts
}

/// Lays the profile's modules out on `view` into `out`, each where its placement puts
/// it, moved onto the screen if that is off it; `layout` is told where each came to
/// stand. Outside the editor only modules that show ([`hidden`]) and have something to
/// show are laid out. `measure` measures the game's font; `space` measures Nunito
/// while the modules' Space Style is on (`None`: every module in the game's look), and
/// a module whose own Space Style is on is then drawn in the space look.
#[allow(clippy::too_many_arguments)]
pub fn lay_out(
    profile: &Profile,
    cx: &HudCtx<'_>,
    gate: &Gate<'_>,
    view: View,
    measure: &dyn Measure,
    space: Option<&dyn Measure>,
    out: &mut HudExtras,
    layout: &mut Layout,
) {
    layout.screen = view.screen;
    layout.placed.clear();
    layout.snap_targets.clear();
    if !gate.hud_hidden {
        for [x, y, w, h] in cx.hud_parts.vanilla.rects() {
            layout.snap_targets.push(Rect { x, y, w, h });
        }
    }
    out.parts.px = view.px;
    // (What the items modules draw show of their cooldowns.)
    out.set_cooldowns(
        cx.cooldowns
            .iter()
            .map(|c| (c.group.as_str(), c.cooldown.percent(cx.partial_tick))),
    );
    for (i, module) in MODULES.iter().enumerate() {
        let state = profile.state(i);
        let why = hidden(*module, state.enabled, gate);
        // (A part's module where it starts is the part where the game puts it.) The HUD
        // hidden, what the game still shows of a part (an open chat's lines) stands where
        // its module put it.
        let unmoved = state.placement == module.default_placement();
        if matches!(why, None | Some(Hidden::HudHidden)) {
            let p = state.placement;
            let place = (!unmoved).then(|| PartPlace {
                unit: p.anchor.unit(),
                offset: p.offset,
                scale: p.scale,
            });
            module.place_part(cx, &state.values, place, &mut out.parts);
        }
        if why == Some(Hidden::Off) {
            module.interface_hide_part(&mut out.parts);
        }
        if why.is_some() && !view.editing {
            continue;
        }
        let (quads, texts, items) = (out.quads().len(), out.texts().len(), out.items().len());
        let (slabs, space_texts) = (out.slabs().len(), out.space_texts().len());
        let hides_effects = out.effects_hide_vanilla;
        let (measure, space) = match space {
            Some(m) if space_style(*module, &state.values) => (m, true),
            _ => (measure, false),
        };
        let painter = &mut Painter {
            measure,
            out,
            space,
        };
        let drawn = module.draw(cx, &state.values, painter);
        // A module that does not show hides nothing of the game's.
        if why.is_some() {
            out.effects_hide_vanilla = hides_effects;
        }
        let Some(size) = drawn else {
            continue;
        };
        let scale = state.placement.scale;
        let mut rect = state.placement.rect(size, view.screen).kept_on(view.screen);
        rect.x = on_pixel(rect.x, view.px);
        rect.y = on_pixel(rect.y, view.px);
        if let Some([x, y]) = unmoved.then(|| module.interface_part_origin(cx)).flatten() {
            (rect.x, rect.y) = (x, y);
        }
        let k = if why.is_some() { FAINT } else { 1.0 };
        for q in &mut out.quads_mut()[quads..] {
            q.place([0.0, 0.0], [rect.x, rect.y], scale);
            q.color = fade(q.color, k);
        }
        let place_text = |t: &mut ruthenium_ui::hud::ExtraText| {
            t.x = rect.x + t.x * scale;
            t.y = rect.y + t.y * scale;
            t.scale *= scale;
            t.color = fade(t.color, k);
        };
        out.texts_mut()[texts..].iter_mut().for_each(place_text);
        out.space_texts_mut()[space_texts..]
            .iter_mut()
            .for_each(place_text);
        for s in &mut out.slabs_mut()[slabs..] {
            let [x0, y0, x1, y1] = s.rect;
            s.rect = [
                rect.x + x0 * scale,
                rect.y + y0 * scale,
                rect.x + x1 * scale,
                rect.y + y1 * scale,
            ];
            s.radius *= scale;
            s.color = fade(s.color, k);
        }
        for item in &mut out.items_mut()[items..] {
            item.x = rect.x + item.x * scale;
            item.y = rect.y + item.y * scale;
            item.scale *= scale;
            item.opacity = why.is_some().then_some(FAINT);
        }
        // What it drew before its first item is under the items.
        if let Some(first) = out.items().get(items).map(|i| i.at) {
            out.sink(quads, first);
        }
        layout.placed.push(Placed {
            module: i,
            rect,
            size,
            hidden: why,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::tests::Sixes;
    use crate::module::{Fps, KeyNames, ServerPolicy, by_id};
    use crate::place::{Anchor, Placement};

    fn lay(profile: &Profile, view: View, hud_hidden: bool) -> (HudExtras, Layout) {
        let names = KeyNames::default();
        let cx = HudCtx {
            fps: Some(Fps {
                average: 120.0,
                low_1: 90.0,
            }),
            preview: view.editing,
            ..HudCtx::empty(&names)
        };
        let server = ServerPolicy::default();
        let gate = Gate {
            hud_hidden,
            reduced_debug_info: false,
            server: &server,
        };
        let (mut out, mut layout) = (HudExtras::new(), Layout::default());
        lay_out(
            profile,
            &cx,
            &gate,
            view,
            &Sixes,
            None,
            &mut out,
            &mut layout,
        );
        (out, layout)
    }

    /// With the space look on, a module whose own Space Style is on draws its ground as
    /// a slab and its words for Nunito, placed and scaled as the rest; with its own off,
    /// or the look off, as the game draws.
    #[test]
    fn the_space_look_draws_slabs_and_nunitos_words_where_both_switches_are_on() {
        let names = KeyNames::default();
        let cx = HudCtx {
            fps: Some(Fps {
                average: 120.0,
                low_1: 90.0,
            }),
            ..HudCtx::empty(&names)
        };
        let server = ServerPolicy::default();
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server: &server,
        };
        /// Every character five units wide: not the game's six.
        struct Fives;
        impl Measure for Fives {
            fn width(&self, text: &str) -> f32 {
                5.0 * text.chars().count() as f32
            }
        }
        let fps = by_id("fps").unwrap();
        let mut p = Profile::default();
        p.state_mut(fps).enabled = true;
        p.state_mut(fps).placement = Placement {
            anchor: Anchor::TopLeft,
            offset: [10.0, 20.0],
            scale: 2.0,
        };
        let lay = |p: &Profile, space: Option<&dyn Measure>| {
            let (mut out, mut layout) = (HudExtras::new(), Layout::default());
            lay_out(p, &cx, &gate, VIEW, &Sixes, space, &mut out, &mut layout);
            (out, layout)
        };
        let (out, layout) = lay(&p, Some(&Fives));
        assert!(out.quads().is_empty() && out.texts().is_empty());
        // "120 FPS" is 35 units wide in Fives, with 3 either side; 2 down and up.
        let [slab] = out.slabs() else {
            panic!("{:?}", out.slabs())
        };
        assert_eq!(
            slab.rect,
            [10.0, 20.0, 10.0 + 2.0 * 41.0, 20.0 + 2.0 * 12.0]
        );
        assert_eq!(slab.radius, 2.0 * crate::module::SPACE_RADIUS);
        assert_eq!(slab.color, crate::module::SPACE_GROUND);
        let [t] = out.space_texts() else {
            panic!("{:?}", out.space_texts())
        };
        assert_eq!(
            (t.text.as_str(), t.x, t.y, t.scale),
            ("120 FPS", 16.0, 24.0, 2.0)
        );
        assert_eq!(layout.placed[0].size, [41.0, 12.0]);
        // Its own switch off: the game's look, measured in the game's font.
        let k = p.state(fps).values.len() - 1;
        p.state_mut(fps).values[k] = 0;
        let (out, layout) = lay(&p, Some(&Fives));
        assert!(out.slabs().is_empty() && out.space_texts().is_empty());
        assert_eq!(out.texts().len(), 1);
        assert_eq!(layout.placed[0].size, [6.0 * 7.0 + 6.0, 12.0]);
        // The look off: the same.
        p.state_mut(fps).values[k] = 1;
        let (out, _) = lay(&p, None);
        assert!(out.slabs().is_empty() && out.space_texts().is_empty());
        assert_eq!(out.texts().len(), 1);
    }

    const VIEW: View = View {
        screen: [480.0, 270.0],
        px: 2.0,
        editing: false,
    };

    #[test]
    fn modules_that_are_on_stand_where_they_are_placed() {
        let mut p = Profile::default();
        // At first only the game's own parts are on, and they draw nothing of their own:
        // the chat is there all the same, as large as it is.
        let (out, layout) = lay(&p, VIEW, false);
        assert!(out.quads().is_empty() && out.texts().is_empty());
        let ids: Vec<&str> = layout
            .placed
            .iter()
            .map(|q| MODULES[q.module].id())
            .collect();
        assert_eq!(ids, ["chat"]);
        for i in 0..MODULES.len() {
            p.state_mut(i).enabled = false;
        }
        // (Off, the game's parts are not drawn: nothing else is said of them.)
        let (out, layout) = lay(&p, VIEW, false);
        assert!(out.quads().is_empty() && out.texts().is_empty() && layout.placed.is_empty());
        assert!(out.parts.off.chat && out.parts.chat.is_none());
        let (fps, ping) = (by_id("fps").unwrap(), by_id("ping").unwrap());
        p.state_mut(fps).enabled = true;
        p.state_mut(ping).enabled = true;
        p.state_mut(fps).placement = Placement {
            anchor: Anchor::BottomRight,
            offset: [-4.0, -4.0],
            scale: 2.0,
        };
        let (out, layout) = lay(&p, VIEW, false);
        // The ping is not known: only the frame rate is there. "120 FPS" is 48 by 12,
        // twice as large from the corner.
        assert_eq!(layout.placed.len(), 1);
        let placed = layout.placed[0];
        assert_eq!((placed.module, placed.size), (fps, [48.0, 12.0]));
        assert_eq!(
            placed.rect,
            Rect {
                x: 380.0,
                y: 242.0,
                w: 96.0,
                h: 24.0
            }
        );
        assert_eq!(out.quads()[0].rect, [380.0, 242.0, 476.0, 266.0]);
        let t = &out.texts()[0];
        assert_eq!((t.x, t.y, t.scale, t.at), (386.0, 246.0, 2.0, 1));
        // Hidden with the HUD.
        let (out, layout) = lay(&p, VIEW, true);
        assert!(out.quads().is_empty() && out.texts().is_empty() && layout.placed.is_empty());
    }

    #[test]
    fn a_module_off_the_screen_is_moved_onto_it_on_whole_pixels() {
        let mut p = Profile::default();
        let fps = by_id("fps").unwrap();
        p.state_mut(fps).enabled = true;
        p.state_mut(fps).placement = Placement::new(Anchor::TopLeft, 470.3, -9.0);
        let (_, layout) = lay(&p, VIEW, false);
        let r = layout.placed[0].rect;
        assert_eq!((r.x, r.y), (432.0, 0.0));
        // On the screen, on the nearest half unit at two pixels a unit.
        p.state_mut(fps).placement = Placement::new(Anchor::TopLeft, 10.3, 7.6);
        let (_, layout) = lay(&p, VIEW, false);
        let r = layout.placed[0].rect;
        assert_eq!((r.x, r.y), (10.5, 7.5));
        // The profile keeps what it was given.
        assert_eq!(p.state(fps).placement.offset, [10.3, 7.6]);
    }

    #[test]
    fn items_stand_with_their_module_over_its_ground() {
        use ruthenium_sim::hud::HudEffect;
        use ruthenium_sim::item::{Components, Stack};
        let helmet = Stack {
            identity: 1,
            item: 5,
            count: 1,
            c: std::sync::Arc::new(Components {
                max_damage: Some(100),
                damage: Some(50),
                ..Components::default()
            }),
            ..Stack::empty()
        };
        let empty = Stack::empty();
        let effects = [crate::StatusEffect {
            effect: HudEffect {
                id: 0,
                amplifier: 0,
                duration: 100,
                ambient: false,
                show_icon: true,
            },
            name: "Speed",
        }];
        let names = KeyNames::default();
        let cx = HudCtx {
            effects: &effects,
            equipment: Some(crate::Equipment {
                armour: [&helmet, &empty, &empty, &empty],
                hands: [&empty, &empty],
                held_counts: [0, 0],
            }),
            ..HudCtx::empty(&names)
        };
        let mut p = Profile::default();
        let armour = by_id("armour_status").unwrap();
        p.state_mut(armour).enabled = true;
        p.state_mut(armour).values[0] = 1;
        p.state_mut(armour).placement = Placement {
            anchor: Anchor::TopLeft,
            offset: [10.0, 20.0],
            scale: 2.0,
        };
        let effects_module = by_id("potion_effects").unwrap();
        let server = ServerPolicy::default();
        let gate = |hud_hidden| Gate {
            hud_hidden,
            reduced_debug_info: false,
            server: &server,
        };
        let lay = |p: &Profile, view: View, hud_hidden: bool| {
            let (mut out, mut layout) = (HudExtras::new(), Layout::default());
            lay_out(
                p,
                &cx,
                &gate(hud_hidden),
                view,
                &Sixes,
                None,
                &mut out,
                &mut layout,
            );
            out
        };
        let out = lay(&p, VIEW, false);
        // The helmet twice as large, three and two units in from the corner, at twice
        // that; its ground under it, its bar over it.
        let item = &out.items()[0];
        assert_eq!((item.x, item.y, item.scale), (16.0, 24.0, 2.0));
        assert_eq!(out.quads()[0].rect[..2], [10.0, 20.0]);
        assert!(out.is_under(0));
        assert!((1..out.quads().len()).all(|i| !out.is_under(i)));
        // The effects are off: the game's icons stay.
        assert!(!out.effects_hide_vanilla);
        p.state_mut(effects_module).enabled = true;
        assert!(lay(&p, VIEW, false).effects_hide_vanilla);
        // In the editor, hidden with the HUD, it shows faintly and hides nothing.
        let editing = View {
            editing: true,
            ..VIEW
        };
        assert!(!lay(&p, editing, true).effects_hide_vanilla);
        assert!(lay(&p, editing, false).effects_hide_vanilla);
        // Its items at their own strength while it shows, at the rest's in the editor
        // while it does not.
        assert_eq!(lay(&p, VIEW, false).items()[0].opacity, None);
        assert_eq!(lay(&p, editing, true).items()[0].opacity, Some(FAINT));
        // A helmet whose group is cooling down, half of it left: the top half of the
        // item clear, the bottom half whitened, over the item, at the module's scale.
        let cooling = [ruthenium_sim::hud::ActiveCooldown {
            group: helmet.cooldown_group(),
            stack: helmet.clone(),
            cooldown: ruthenium_sim::hud::Cooldown {
                left: 10.0,
                of: 20.0,
            },
        }];
        let cooled = HudCtx {
            cooldowns: &cooling,
            ..cx
        };
        let (mut out, mut layout) = (HudExtras::new(), Layout::default());
        lay_out(
            &p,
            &cooled,
            &gate(false),
            VIEW,
            &Sixes,
            None,
            &mut out,
            &mut layout,
        );
        let white = |out: &HudExtras| {
            out.quads()
                .iter()
                .enumerate()
                .filter(|(_, q)| q.color == 0x7FFF_FFFF)
                .map(|(i, q)| (q.rect, out.is_under(i)))
                .collect::<Vec<_>>()
        };
        assert_eq!(white(&out), [([16.0, 40.0, 48.0, 56.0], false)]);
        // None for an item of another group, nor once it is over.
        let other = [ruthenium_sim::hud::ActiveCooldown {
            group: "minecraft:ender_pearl".to_owned(),
            ..cooling[0].clone()
        }];
        let (mut out, mut layout) = (HudExtras::new(), Layout::default());
        let cx_other = HudCtx {
            cooldowns: &other,
            ..cx
        };
        lay_out(
            &p,
            &cx_other,
            &gate(false),
            VIEW,
            &Sixes,
            None,
            &mut out,
            &mut layout,
        );
        assert!(white(&out).is_empty());
    }

    #[test]
    fn the_editor_shows_every_module_and_those_that_are_off_faintly() {
        let mut p = Profile::default();
        let fps = by_id("fps").unwrap();
        p.state_mut(fps).enabled = true;
        let editing = View {
            editing: true,
            ..VIEW
        };
        let (out, layout) = lay(&p, editing, false);
        // (Zoom's text is off until asked for: nothing of it to place.)
        let on_hud = MODULES
            .iter()
            .filter(|m| m.on_hud() && m.id() != "zoom")
            .count();
        assert_eq!(layout.placed.len(), on_hud);
        assert_eq!(layout.placed[fps].hidden, None);
        let ping = by_id("ping").unwrap();
        assert_eq!(layout.placed[ping].hidden, Some(Hidden::Off));
        // The frame rate's ground at its own strength, the ping's (what it could say)
        // at two fifths of it.
        assert_eq!(out.quads()[0].color >> 24, 0x80);
        assert_eq!(out.quads()[1].color >> 24, 0x33);
        assert_eq!(out.texts()[1].text, "20 ms");
        assert_eq!(out.texts()[1].color, 0x66FF_FFFF);
        // With the HUD hidden they are all faint, and said to be hidden.
        let (_, layout) = lay(&p, editing, true);
        assert_eq!(layout.placed[fps].hidden, Some(Hidden::HudHidden));
    }

    #[test]
    fn vanilla_hud_parts_become_snap_targets_when_the_hud_shows() {
        use ruthenium_ui::hud::{PartsShown, VanillaParts};
        let p = Profile::default();
        let names = KeyNames::default();
        let cx = HudCtx {
            preview: true,
            hud_parts: PartsShown {
                vanilla: VanillaParts {
                    hotbar: Some([149.0, 248.0, 182.0, 22.0]),
                    health: Some([149.0, 231.0, 81.0, 9.0]),
                    // Degenerate zero-sized rect is filtered out.
                    armour: Some([149.0, 221.0, 0.0, 9.0]),
                    ..VanillaParts::default()
                },
                ..PartsShown::default()
            },
            ..HudCtx::empty(&names)
        };
        let server = ServerPolicy::default();
        let editing = View {
            editing: true,
            ..VIEW
        };
        let (mut out, mut layout) = (HudExtras::new(), Layout::default());
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server: &server,
        };
        lay_out(&p, &cx, &gate, editing, &Sixes, None, &mut out, &mut layout);
        assert_eq!(
            layout.snap_targets,
            [
                Rect {
                    x: 149.0,
                    y: 248.0,
                    w: 182.0,
                    h: 22.0,
                },
                Rect {
                    x: 149.0,
                    y: 231.0,
                    w: 81.0,
                    h: 9.0,
                },
            ]
        );
        // With the HUD hidden (F1), vanilla HUD parts are not drawn and not snap targets.
        let hidden_gate = Gate {
            hud_hidden: true,
            ..gate
        };
        lay_out(
            &p,
            &cx,
            &hidden_gate,
            editing,
            &Sixes,
            None,
            &mut out,
            &mut layout,
        );
        assert!(layout.snap_targets.is_empty());
    }
}
