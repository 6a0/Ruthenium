//! The HUD editor: what is selected, a drag under way, and what was done, to undo.
//!
//! The pointer picks a module up where it shows (the topmost one), and it follows the
//! pointer, snapping to the screen and to the other modules ([`crate::snap`]) unless it
//! is told not to, and never leaving the screen. Let go, it is placed from the anchor of
//! the ninth of the screen its centre is in. The wheel makes the module under the
//! pointer (or the selected one) larger or smaller about its anchor; the arrow keys nudge
//! the selected one. Every change can be undone and redone: a drag is one step, and so
//! are nudges on end and turns of the wheel on end.
//!
//! The editor reads where the modules are from the last frame's [`Layout`] and writes
//! the [`Profile`]; it draws its marks (outlines, guides, the selected module's name
//! and size) into the HUD's lists after the modules.

use ruthenium_ui::hud::HudExtras;

use crate::layout::Layout;
use crate::module::{MODULES, Measure};
use crate::place::{Placement, Rect};
use crate::profile::{ModuleState, Profile};
use crate::snap::{Guide, snap};

/// What an undo step was made by: steps of the same kind on the same module on end are
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Drag,
    Scale,
    Nudge,
    Toggle,
    Reset,
}

#[derive(Debug, Clone, PartialEq)]
struct Edit {
    module: usize,
    kind: Kind,
    before: ModuleState,
    after: ModuleState,
    /// Taken back and done again together with the step before it (Reset All).
    with_previous: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Drag {
    module: usize,
    /// From the module's corner to where it is held.
    grab: [f32; 2],
    before: ModuleState,
}

/// As many steps back as are kept.
const UNDO_STEPS: usize = 200;

const OUTLINE: u32 = 0x66FF_FFFF;
const OUTLINE_HOVERED: u32 = 0xCCFF_FFFF;
const OUTLINE_SELECTED: u32 = 0xFFD1_DEFF;
const GUIDE: u32 = 0xFFFF_55FF;
const LABEL: u32 = 0xFFFF_FFFF;
const LABEL_FAINT: u32 = 0xFFAA_AAAA;
const LABEL_GROUND: u32 = 0xC000_0000;

/// See the module docs.
#[derive(Debug, Clone, Default)]
pub struct Editor {
    selected: Option<usize>,
    hovered: Option<usize>,
    drag: Option<Drag>,
    guides: Vec<Guide>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// The last step can still take more of its kind.
    open: bool,
}

/// The topmost module at a point: the last laid out.
fn at(layout: &Layout, point: [f32; 2]) -> Option<usize> {
    layout
        .placed
        .iter()
        .rev()
        .find(|p| p.rect.contains(point[0], point[1]))
        .map(|p| p.module)
}

impl Editor {
    pub fn new() -> Editor {
        Editor::default()
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Notes a change of `module` from `before` to what the profile has now; whether
    /// there was one.
    fn record(
        &mut self,
        kind: Kind,
        module: usize,
        before: ModuleState,
        profile: &Profile,
    ) -> bool {
        let after = profile.state(module).clone();
        if after == before {
            return false;
        }
        self.redo.clear();
        let joins = self.open && matches!(kind, Kind::Scale | Kind::Nudge);
        match self.undo.last_mut() {
            Some(last) if joins && last.kind == kind && last.module == module => {
                last.after = after;
                // (Back where it began: no step at all.)
                if last.after == last.before {
                    self.undo.pop();
                }
            }
            _ => {
                if self.undo.len() == UNDO_STEPS {
                    self.undo.remove(0);
                }
                self.undo.push(Edit {
                    module,
                    kind,
                    before,
                    after,
                    with_previous: false,
                });
            }
        }
        self.open = true;
        true
    }

    /// The button went down at `point`: the module there is selected and picked up.
    pub fn pointer_down(&mut self, point: [f32; 2], profile: &Profile, layout: &Layout) {
        self.open = false;
        self.selected = at(layout, point);
        self.drag = layout
            .placed
            .iter()
            .find(|p| Some(p.module) == self.selected)
            .map(|p| Drag {
                module: p.module,
                grab: [point[0] - p.rect.x, point[1] - p.rect.y],
                before: profile.state(p.module).clone(),
            });
    }

    /// The pointer is at `point` (`None`: off the window): a module held follows it,
    /// lining up with what is within `reach` units unless `free`.
    pub fn pointer_moved(
        &mut self,
        point: Option<[f32; 2]>,
        free: bool,
        reach: f32,
        layout: &Layout,
        profile: &mut Profile,
    ) {
        self.guides.clear();
        self.hovered = point.and_then(|p| at(layout, p));
        let (Some(drag), Some(point)) = (&self.drag, point) else {
            return;
        };
        let Some(placed) = layout.placed.iter().find(|p| p.module == drag.module) else {
            return;
        };
        self.hovered = Some(drag.module);
        let held = Rect {
            x: point[0] - drag.grab[0],
            y: point[1] - drag.grab[1],
            ..placed.rect
        };
        // Not before it has moved at all: a click selects and leaves it where it is.
        if profile.state(drag.module) == &drag.before && held == placed.rect {
            return;
        }
        let mut to = held;
        if !free {
            let others: Vec<Rect> = layout
                .placed
                .iter()
                .filter(|p| p.module != drag.module)
                .map(|p| p.rect)
                .collect();
            let snapped = snap(held, &others, layout.screen, reach);
            (to.x, to.y) = (snapped.x, snapped.y);
            self.guides = snapped.guides;
        }
        let on = to.kept_on(layout.screen);
        // (A line it was pushed off of is not one it lines up with.)
        if on != to {
            self.guides.retain(|g| match *g {
                Guide::Vertical { .. } => on.x == to.x,
                Guide::Horizontal { .. } => on.y == to.y,
            });
        }
        let scale = profile.state(drag.module).placement.scale;
        profile.state_mut(drag.module).placement =
            Placement::at([on.x, on.y], placed.size, scale, layout.screen);
    }

    /// The button went up: a module held is let go where it is.
    pub fn pointer_up(&mut self, profile: &Profile) {
        self.guides.clear();
        if let Some(drag) = self.drag.take() {
            self.record(Kind::Drag, drag.module, drag.before, profile);
            self.open = false;
        }
    }

    /// Lets go of a module held, back where it was picked up (the window lost the focus).
    pub fn cancel(&mut self, profile: &mut Profile) {
        self.guides.clear();
        if let Some(drag) = self.drag.take() {
            *profile.state_mut(drag.module) = drag.before;
        }
    }

    /// The module the wheel and the keys act on: the one under the pointer, else the
    /// selected one.
    fn target(&self, point: Option<[f32; 2]>, layout: &Layout) -> Option<usize> {
        point.and_then(|p| at(layout, p)).or(self.selected)
    }

    /// Makes the module at `point` (else the selected one) larger or smaller by `by`.
    pub fn scale(
        &mut self,
        point: Option<[f32; 2]>,
        by: f32,
        layout: &Layout,
        profile: &mut Profile,
    ) {
        let Some(module) = self.target(point, layout).filter(|_| self.drag.is_none()) else {
            return;
        };
        self.selected = Some(module);
        let before = profile.state(module).clone();
        let state = profile.state_mut(module);
        state.placement = state.placement.scaled_to(state.placement.scale + by);
        self.record(Kind::Scale, module, before, profile);
    }

    /// Moves the selected module by so many units, as far as the screen goes.
    pub fn nudge(&mut self, dx: f32, dy: f32, layout: &Layout, profile: &mut Profile) {
        let Some(placed) = layout
            .placed
            .iter()
            .find(|p| Some(p.module) == self.selected && self.drag.is_none())
        else {
            return;
        };
        let before = profile.state(placed.module).clone();
        // From where the profile has it, not from the whole pixels it is drawn on:
        // steps add up exactly. (A part that stands where the game drew it is there.)
        let from = if before.placement == MODULES[placed.module].default_placement() {
            placed.rect
        } else {
            before
                .placement
                .rect(placed.size, layout.screen)
                .kept_on(layout.screen)
        };
        let to = Rect {
            x: from.x + dx,
            y: from.y + dy,
            ..from
        }
        .kept_on(layout.screen);
        profile.state_mut(placed.module).placement = Placement::at(
            [to.x, to.y],
            placed.size,
            before.placement.scale,
            layout.screen,
        );
        self.record(Kind::Nudge, placed.module, before, profile);
    }

    /// Turns the module at `point` (else the selected one) on or off.
    pub fn toggle(&mut self, point: Option<[f32; 2]>, layout: &Layout, profile: &mut Profile) {
        let Some(module) = self.target(point, layout).filter(|_| self.drag.is_none()) else {
            return;
        };
        self.selected = Some(module);
        let before = profile.state(module).clone();
        profile.state_mut(module).enabled = !before.enabled;
        self.record(Kind::Toggle, module, before, profile);
        self.open = false;
    }

    /// Puts the selected module back where it stands by default, at its own size.
    pub fn reset(&mut self, profile: &mut Profile) {
        let Some(module) = self.selected.filter(|_| self.drag.is_none()) else {
            return;
        };
        let before = profile.state(module).clone();
        profile.reset_placement(module);
        self.record(Kind::Reset, module, before, profile);
        self.open = false;
    }

    /// Puts every module back where it stands by default, at its own size: one step.
    pub fn reset_all(&mut self, profile: &mut Profile) {
        if self.drag.is_some() {
            return;
        }
        let mut first = true;
        for module in 0..MODULES.len() {
            let before = profile.state(module).clone();
            profile.reset_placement(module);
            if self.record(Kind::Reset, module, before, profile) {
                if let Some(last) = self.undo.last_mut().filter(|_| !first) {
                    last.with_previous = true;
                }
                first = false;
            }
        }
        self.open = false;
    }

    /// Takes the last step back; whether there was one.
    pub fn undo(&mut self, profile: &mut Profile) -> bool {
        if self.drag.is_some() {
            return false;
        }
        self.open = false;
        let mut any = false;
        while let Some(edit) = self.undo.pop() {
            *profile.state_mut(edit.module) = edit.before.clone();
            self.selected = Some(edit.module);
            let more = edit.with_previous;
            self.redo.push(edit);
            any = true;
            if !more {
                break;
            }
        }
        any
    }

    /// Does the step last taken back again; whether there was one.
    pub fn redo(&mut self, profile: &mut Profile) -> bool {
        if self.drag.is_some() {
            return false;
        }
        self.open = false;
        let mut any = false;
        while let Some(edit) = self.redo.pop() {
            *profile.state_mut(edit.module) = edit.after.clone();
            self.selected = Some(edit.module);
            self.undo.push(edit);
            any = true;
            // (The steps that go with it follow it.)
            if !self.redo.last().is_some_and(|next| next.with_previous) {
                break;
            }
        }
        any
    }

    /// The editor's marks over the modules laid out: an outline around each (brighter
    /// under the pointer and around the selected one), the lines a dragged one lines up
    /// with, and the selected one's name and size (and why it does not show, if so).
    /// `px` is the GUI scale: lines are a pixel or two wide.
    pub fn draw(&self, layout: &Layout, px: f32, measure: &dyn Measure, out: &mut HudExtras) {
        let line = if px >= 3.0 {
            2.0 / px
        } else {
            1.0 / px.max(1.0)
        };
        let outline = |out: &mut HudExtras, r: Rect, color: u32| {
            let (x0, y0, x1, y1) = (r.x - line, r.y - line, r.right() + line, r.bottom() + line);
            out.fill(x0, y0, x1, r.y, color);
            out.fill(x0, r.bottom(), x1, y1, color);
            out.fill(x0, r.y, r.x, r.bottom(), color);
            out.fill(r.right(), r.y, x1, r.bottom(), color);
        };
        for p in &layout.placed {
            if Some(p.module) != self.selected {
                let hovered = Some(p.module) == self.hovered;
                outline(out, p.rect, if hovered { OUTLINE_HOVERED } else { OUTLINE });
            }
        }
        for g in &self.guides {
            match *g {
                Guide::Vertical { x, y0, y1 } => {
                    out.fill(x - 0.5 * line, y0, x + 0.5 * line, y1, GUIDE);
                }
                Guide::Horizontal { y, x0, x1 } => {
                    out.fill(x0, y - 0.5 * line, x1, y + 0.5 * line, GUIDE);
                }
            }
        }
        let Some(p) = layout
            .placed
            .iter()
            .find(|p| Some(p.module) == self.selected)
        else {
            return;
        };
        outline(out, p.rect, OUTLINE_SELECTED);
        // Its name and size over it, or under it where there is no room above.
        let scale = if p.size[0] > 0.0 {
            p.rect.w / p.size[0]
        } else {
            1.0
        };
        let name = MODULES[p.module].name();
        let label = format!("{name} {:.0}%", scale * 100.0);
        let reason = p.hidden.map(|h| h.reason());
        let width = measure
            .width(&label)
            .max(reason.map_or(0.0, |r| measure.width(r)))
            + 4.0;
        let height = if reason.is_some() { 20.0 } else { 11.0 };
        let x = p.rect.x.clamp(0.0, (layout.screen[0] - width).max(0.0));
        let above = p.rect.y - line - 1.0 - height;
        let y = if above >= 0.0 {
            above
        } else {
            (p.rect.bottom() + line + 1.0).min((layout.screen[1] - height).max(0.0))
        };
        out.fill(x, y, x + width, y + height, LABEL_GROUND);
        out.text(format_args!("{label}"), x + 2.0, y + 2.0, LABEL, false);
        if let Some(reason) = reason {
            out.text(
                format_args!("{reason}"),
                x + 2.0,
                y + 11.0,
                LABEL_FAINT,
                false,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Placed;
    use crate::module::by_id;
    use crate::module::tests::Sixes;
    use crate::place::Anchor;

    const SCREEN: [f32; 2] = [480.0, 270.0];
    const SIZE: [f32; 2] = [40.0, 12.0];

    /// Two modules of 40 by 12 where the profile places them, as a frame would lay
    /// them out.
    fn layout(profile: &Profile) -> Layout {
        Layout {
            screen: SCREEN,
            placed: (0..2)
                .map(|module| Placed {
                    module,
                    rect: profile
                        .state(module)
                        .placement
                        .rect(SIZE, SCREEN)
                        .kept_on(SCREEN),
                    size: SIZE,
                    hidden: None,
                })
                .collect(),
        }
    }

    fn profile() -> Profile {
        let mut p = Profile::default();
        p.state_mut(0).placement = Placement::new(Anchor::TopLeft, 100.0, 100.0);
        p.state_mut(1).placement = Placement::new(Anchor::TopLeft, 300.0, 200.0);
        p
    }

    /// Drags from one point to another, a frame laid out after each move.
    fn drag(e: &mut Editor, p: &mut Profile, from: [f32; 2], to: [f32; 2], free: bool) {
        e.pointer_down(from, p, &layout(p));
        e.pointer_moved(Some(to), free, 3.0, &layout(p), p);
        e.pointer_up(p);
    }

    fn rect(p: &Profile, module: usize) -> Rect {
        layout(p).placed[module].rect
    }

    #[test]
    fn a_module_follows_the_pointer_and_is_placed_from_its_ninth() {
        let (mut e, mut p) = (Editor::new(), profile());
        // Picked up five units into it, let go far to the lower right.
        drag(&mut e, &mut p, [105.0, 105.0], [405.0, 245.0], true);
        assert_eq!(e.selected(), Some(0));
        let r = rect(&p, 0);
        assert_eq!((r.x, r.y), (400.0, 240.0));
        let placed = p.state(0).placement;
        assert_eq!(
            (placed.anchor, placed.offset),
            (Anchor::BottomRight, [-40.0, -18.0])
        );
        // On a larger screen it is as far from that corner.
        let r = placed.rect(SIZE, [640.0, 360.0]);
        assert_eq!((640.0 - r.right(), 360.0 - r.bottom()), (40.0, 18.0));
        // A click on nothing selects nothing; one on a module moves nothing.
        let before = p.clone();
        drag(&mut e, &mut p, [20.0, 20.0], [50.0, 50.0], true);
        assert_eq!((e.selected(), &p), (None, &before));
        e.pointer_down([310.0, 205.0], &p, &layout(&p));
        e.pointer_moved(Some([310.0, 205.0]), false, 3.0, &layout(&p), &mut p);
        e.pointer_up(&p);
        assert_eq!((e.selected(), &p), (Some(1), &before));
        assert!(e.can_undo(), "the drag before");
        e.undo(&mut p);
        assert!(!e.can_undo(), "and nothing since");
    }

    #[test]
    fn a_dragged_module_lines_up_unless_it_is_free_and_stays_on_the_screen() {
        let (mut e, mut p) = (Editor::new(), profile());
        // Under the other module, two units off its left edge, a unit under its bottom.
        e.pointer_down([100.0, 100.0], &p, &layout(&p));
        e.pointer_moved(Some([302.0, 213.0]), false, 3.0, &layout(&p), &mut p);
        let r = rect(&p, 0);
        assert_eq!((r.x, r.y), (300.0, 212.0));
        assert_eq!(e.guides.len(), 2);
        let mut marks = HudExtras::new();
        e.draw(&layout(&p), 2.0, &Sixes, &mut marks);
        let guides = marks.quads().iter().filter(|q| q.color == GUIDE).count();
        assert_eq!(guides, 2);
        // Held free, it is where it is held.
        e.pointer_moved(Some([302.0, 213.0]), true, 3.0, &layout(&p), &mut p);
        assert_eq!((rect(&p, 0).x, rect(&p, 0).y), (302.0, 213.0));
        assert!(e.guides.is_empty());
        // Past the corner it stops at the screen's edges.
        e.pointer_moved(Some([900.0, -50.0]), false, 3.0, &layout(&p), &mut p);
        let r = rect(&p, 0);
        assert_eq!((r.right(), r.y), (480.0, 0.0));
        e.pointer_up(&p);
        assert!(!e.dragging() && e.guides.is_empty());
        // The whole drag is one step back.
        assert!(e.undo(&mut p));
        assert_eq!(p, profile());
        assert!(!e.undo(&mut p));
        assert!(e.redo(&mut p));
        assert_eq!(rect(&p, 0).right(), 480.0);
    }

    #[test]
    fn the_wheel_sizes_and_the_arrows_nudge_each_run_one_step_back() {
        let (mut e, mut p) = (Editor::new(), profile());
        // Over the second module, three notches up and one down.
        for by in [0.05, 0.05, 0.05, -0.05] {
            e.scale(Some([310.0, 205.0]), by, &layout(&p), &mut p);
        }
        assert_eq!(e.selected(), Some(1));
        assert_eq!(p.state(1).placement.scale, 1.1);
        // From its top left anchor: the corner stays.
        assert_eq!((rect(&p, 1).x, rect(&p, 1).w), (300.0, 44.0));
        // No further than the largest.
        e.scale(None, 9.0, &layout(&p), &mut p);
        assert_eq!(p.state(1).placement.scale, 3.0);
        // Nudged right twice and down once, then against the screen's edge.
        e.nudge(1.0, 0.0, &layout(&p), &mut p);
        e.nudge(1.0, 0.0, &layout(&p), &mut p);
        e.nudge(0.0, 10.0, &layout(&p), &mut p);
        assert_eq!((rect(&p, 1).x, rect(&p, 1).y), (302.0, 210.0));
        e.nudge(0.0, 500.0, &layout(&p), &mut p);
        assert_eq!(rect(&p, 1).bottom(), 270.0);
        // Two steps: the nudges, then the sizing.
        assert!(e.undo(&mut p));
        assert_eq!(
            (rect(&p, 1).x, rect(&p, 1).y, p.state(1).placement.scale),
            (300.0, 200.0, 3.0)
        );
        assert!(e.undo(&mut p));
        assert_eq!(p, profile());
        assert!(!e.can_undo());
        // A change after going back forgets what was taken back.
        e.nudge(5.0, 0.0, &layout(&p), &mut p);
        assert!(!e.can_redo());
        // A click between two nudges makes them two steps.
        e.pointer_down([310.0, 205.0], &p, &layout(&p));
        e.pointer_up(&p);
        e.nudge(5.0, 0.0, &layout(&p), &mut p);
        assert!(e.undo(&mut p));
        assert_eq!(rect(&p, 1).x, 305.0);
        // Nudged there and back: no step.
        e.nudge(1.0, 0.0, &layout(&p), &mut p);
        e.nudge(-1.0, 0.0, &layout(&p), &mut p);
        assert!(e.undo(&mut p));
        assert_eq!(rect(&p, 1).x, 300.0);
    }

    #[test]
    fn modules_are_turned_on_and_off_and_put_back() {
        let (mut e, mut p) = (Editor::new(), profile());
        e.toggle(Some([105.0, 105.0]), &layout(&p), &mut p);
        assert!(p.state(0).enabled);
        e.toggle(None, &layout(&p), &mut p);
        assert!(
            !p.state(0).enabled,
            "the selected one, with the pointer on none"
        );
        assert!(e.undo(&mut p) && p.state(0).enabled);
        assert!(e.undo(&mut p) && !p.state(0).enabled);
        // Back where it stands by default, at its own size; and undone.
        e.scale(None, 0.5, &layout(&p), &mut p);
        e.reset(&mut p);
        assert_eq!(p.state(0).placement, MODULES[0].default_placement());
        assert!(e.undo(&mut p));
        assert_eq!(p.state(0).placement.scale, 1.5);
        // Losing the focus in a drag puts the module back, with no step.
        let before = p.clone();
        e.pointer_down([105.0, 105.0], &p, &layout(&p));
        e.pointer_moved(Some([200.0, 200.0]), true, 3.0, &layout(&p), &mut p);
        e.cancel(&mut p);
        assert_eq!(p, before);
        assert!(!e.dragging());
    }

    #[test]
    fn the_selected_module_is_named_with_its_size() {
        let (mut e, mut p) = (Editor::new(), profile());
        p.state_mut(0).placement = Placement {
            scale: 1.5,
            ..Placement::new(Anchor::TopLeft, 100.0, 5.0)
        };
        let mut l = layout(&p);
        l.placed[0].hidden = Some(crate::Hidden::Off);
        e.pointer_down([105.0, 8.0], &p, &l);
        e.pointer_up(&p);
        let mut marks = HudExtras::new();
        e.draw(&l, 2.0, &Sixes, &mut marks);
        let fps = by_id("fps").unwrap();
        assert_eq!(fps, 0);
        // Four sides around the other, four around this one, and the label's ground.
        assert_eq!(marks.quads().len(), 9);
        assert_eq!(marks.quads()[0].color, OUTLINE);
        assert_eq!(marks.quads()[4].color, OUTLINE_SELECTED);
        let texts: Vec<&str> = marks.texts().iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["FPS 150%", "Off"]);
        // No room over it at the top of the screen: under it.
        assert!(marks.texts()[0].y > l.placed[0].rect.bottom());
    }

    #[test]
    fn reset_all_is_taken_back_and_done_again_as_one_step() {
        let (mut e, mut p) = (Editor::new(), profile());
        // A step of its own before it.
        drag(&mut e, &mut p, [105.0, 105.0], [105.0, 105.0], true);
        e.nudge(3.0, 0.0, &layout(&p), &mut p);
        let moved = p.clone();
        e.reset_all(&mut p);
        let reset = p.clone();
        for (i, module) in MODULES.iter().enumerate() {
            assert_eq!(reset.state(i).placement, module.default_placement());
        }
        assert!(e.undo(&mut p));
        assert_eq!(p, moved);
        assert!(e.redo(&mut p) && !e.can_redo());
        assert_eq!(p, reset);
        // Back before it, then before the nudge.
        assert!(e.undo(&mut p) && e.undo(&mut p) && !e.can_undo());
        assert_eq!(p, profile());
        // With everything where it stands by default there is nothing to take back.
        let (mut e, mut p) = (Editor::new(), Profile::default());
        e.reset_all(&mut p);
        assert!(!e.can_undo() && p == Profile::default());
    }
}
