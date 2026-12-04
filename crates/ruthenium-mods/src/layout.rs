//! A frame's modules laid out into the HUD's lists.

use ruthenium_ui::hud::{HudExtras, PartPlace};

use crate::module::{Gate, Hidden, HudCtx, MODULES, Measure, Painter, hidden};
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
}

/// How much of a module that does not show is seen in the editor.
const FAINT: f32 = 0.4;

fn fade(color: u32, k: f32) -> u32 {
    let alpha = ((color >> 24) as f32 * k) as u32;
    alpha << 24 | color & 0x00FF_FFFF
}

/// Lays the profile's modules out on `view` into `out`, each where its placement puts
/// it, moved onto the screen if that is off it; `layout` is told where each came to
/// stand. Outside the editor only modules that show ([`hidden`]) and have something to
/// show are laid out.
pub fn lay_out(
    profile: &Profile,
    cx: &HudCtx<'_>,
    gate: &Gate<'_>,
    view: View,
    measure: &dyn Measure,
    out: &mut HudExtras,
    layout: &mut Layout,
) {
    layout.screen = view.screen;
    layout.placed.clear();
    out.parts.px = view.px;
    for (i, module) in MODULES.iter().enumerate() {
        let state = profile.state(i);
        let why = hidden(*module, state.enabled, gate);
        if why.is_none() {
            // (A part's module where it starts is the part where the game puts it.)
            let p = state.placement;
            let place = (p != module.default_placement()).then(|| PartPlace {
                unit: p.anchor.unit(),
                offset: p.offset,
                scale: p.scale,
            });
            module.place_part(cx, &state.values, place, &mut out.parts);
        }
        if why.is_some() && !view.editing {
            continue;
        }
        let (quads, texts) = (out.quads().len(), out.texts().len());
        let Some(size) = module.draw(cx, &state.values, &mut Painter { measure, out }) else {
            continue;
        };
        let scale = state.placement.scale;
        let mut rect = state.placement.rect(size, view.screen).kept_on(view.screen);
        rect.x = on_pixel(rect.x, view.px);
        rect.y = on_pixel(rect.y, view.px);
        let k = if why.is_some() { FAINT } else { 1.0 };
        for q in &mut out.quads_mut()[quads..] {
            let [x0, y0, x1, y1] = q.rect;
            q.rect = [
                rect.x + x0 * scale,
                rect.y + y0 * scale,
                rect.x + x1 * scale,
                rect.y + y1 * scale,
            ];
            q.color = fade(q.color, k);
        }
        for t in &mut out.texts_mut()[texts..] {
            t.x = rect.x + t.x * scale;
            t.y = rect.y + t.y * scale;
            t.scale *= scale;
            t.color = fade(t.color, k);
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
        lay_out(profile, &cx, &gate, view, &Sixes, &mut out, &mut layout);
        (out, layout)
    }

    const VIEW: View = View {
        screen: [480.0, 270.0],
        px: 2.0,
        editing: false,
    };

    #[test]
    fn modules_that_are_on_stand_where_they_are_placed() {
        let mut p = Profile::default();
        // Nothing is on at first.
        let (out, layout) = lay(&p, VIEW, false);
        assert!(out.is_empty() && layout.placed.is_empty());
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
        assert!(out.is_empty() && layout.placed.is_empty());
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
    fn the_editor_shows_every_module_and_those_that_are_off_faintly() {
        let mut p = Profile::default();
        let fps = by_id("fps").unwrap();
        p.state_mut(fps).enabled = true;
        let editing = View {
            editing: true,
            ..VIEW
        };
        let (out, layout) = lay(&p, editing, false);
        let on_hud = MODULES
            .iter()
            .filter(|m| crate::view::view_draws(m.id()))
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
}
