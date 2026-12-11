//! The HUD editor: what is selected, a drag under way, and what was done, to undo.
//!
//! The pointer picks a module up where it shows (the topmost one), and it follows the
//! pointer, snapping to the screen and to the other modules ([`crate::snap`]), and to
//! the grid while it is on, unless it is told not to, and never leaving the screen. Let
//! go, it is placed from the anchor of the ninth of the screen its centre is in.
//!
//! Several modules can be selected together: a drag from empty space draws a marquee
//! and selects what it touches, Shift and a click adds a module or takes it away again,
//! and [`Editor::select_all`] takes every module shown. A drag of one of them moves them
//! all, snapping by the box round them; each is then placed from its own ninth. The
//! wheel makes the module under the pointer (or the selected ones) larger or smaller
//! about its anchor; the arrow keys nudge the selected ones (from one line of the grid
//! to the next while it is on); they can be lined up by an edge or a middle
//! ([`Align`]) and spread out with equal gaps between them ([`Editor::distribute`]).
//!
//! Every change can be undone and redone. A drag is one step, an action on the whole
//! selection is one, and so are nudges on end, turns of the wheel on end and changes of
//! one setting on end (a slider dragged), until something else is done
//! ([`Editor::seal`]).
//!
//! The editor reads where the modules are from the last frame's [`Layout`] and writes
//! the [`Profile`]; it draws its marks (the grid, outlines, guides, the marquee, the
//! selected module's name and size) into the HUD's lists after the modules.

use ruthenium_ui::hud::HudExtras;

use crate::layout::{Layout, Placed};
use crate::module::{MODULES, Measure, SPACE_RADIUS};
use crate::place::{Placement, Rect, SCALE_MIN, clamp_scale};
use crate::profile::{ModuleState, Profile};
use crate::snap::{Guide, snap};

/// What an undo step was made by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Drag,
    Scale,
    Nudge,
    Toggle,
    Reset,
    Align,
    /// A setting of the module, by its place among its settings.
    Setting(usize),
}

impl Kind {
    /// Steps of this kind on the same modules on end are one.
    fn joins(self) -> bool {
        matches!(self, Kind::Scale | Kind::Nudge | Kind::Setting(_))
    }
}

/// One module's state before a step and after it.
#[derive(Debug, Clone, PartialEq)]
struct Change {
    module: usize,
    before: ModuleState,
    after: ModuleState,
}

#[derive(Debug, Clone, PartialEq)]
struct Edit {
    kind: Kind,
    /// The modules it acted on (whether they changed or not), to tell whether the next
    /// step joins it.
    on: Vec<usize>,
    changes: Vec<Change>,
    /// What was selected when it was made: selected again when it is taken back or done
    /// again, to show what it was done to.
    selected: Vec<usize>,
}

/// A module moving with a drag.
#[derive(Debug, Clone, PartialEq)]
struct Held {
    module: usize,
    /// From the corner of the box round everything held to the module's corner.
    offset: [f32; 2],
    before: ModuleState,
}

#[derive(Debug, Clone, PartialEq)]
struct Drag {
    held: Vec<Held>,
    /// From the corner of the box round everything held to where it is held.
    grab: [f32; 2],
    /// Where the button went down, and whether the pointer has left it since.
    start: [f32; 2],
    moved: bool,
    /// The module the button went down on, without Shift: a click on it (no drag) leaves
    /// it selected alone.
    clicked: Option<usize>,
}

/// A marquee being drawn: from where the button went down to where the pointer is,
/// over what was selected before it (kept with Shift).
#[derive(Debug, Clone, PartialEq)]
struct Marquee {
    from: [f32; 2],
    to: [f32; 2],
    base: Vec<usize>,
}

impl Marquee {
    fn rect(&self) -> Rect {
        let (x0, x1) = (self.from[0].min(self.to[0]), self.from[0].max(self.to[0]));
        let (y0, y1) = (self.from[1].min(self.to[1]), self.from[1].max(self.to[1]));
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }
}

/// A module being resized by its handle: the corner across from the handle stays where
/// it is.
#[derive(Debug, Clone, PartialEq)]
struct Resize {
    module: usize,
    /// The corner that stays, and which way the handle is from it (1 or -1 across and
    /// down).
    fixed: [f32; 2],
    way: [f32; 2],
    /// Its size at a scale of 1.
    size: [f32; 2],
    before: ModuleState,
}

/// How selected modules are lined up: by their left edges, their middles across or
/// their right edges, or by their tops, their middles down or their bottoms, at those of
/// the box round them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
    Top,
    Middle,
    Bottom,
}

impl Align {
    pub const ALL: [Align; 6] = [
        Align::Left,
        Align::Centre,
        Align::Right,
        Align::Top,
        Align::Middle,
        Align::Bottom,
    ];
}

/// As many steps back as are kept.
const UNDO_STEPS: usize = 200;
/// The arrow keys' step in GUI units, and with Shift; with the grid on, Shift moves
/// this many of its lines.
const NUDGE: f32 = 1.0;
const NUDGE_FAR: f32 = 10.0;
const GRID_FAR: f32 = 4.0;
/// The resize handle's side in GUI units, and how far round it a press still takes it.
const HANDLE: f32 = 5.0;
const HANDLE_REACH: f32 = 1.5;

const OUTLINE: u32 = 0x66FF_FFFF;
const OUTLINE_HOVERED: u32 = 0xCCFF_FFFF;
const OUTLINE_SELECTED: u32 = 0xFFD1_DEFF;
const GUIDE: u32 = 0xFFFF_55FF;
const GRID: u32 = 0x1CFF_FFFF;
const MARQUEE: u32 = 0xCCD1_DEFF;
const MARQUEE_FILL: u32 = 0x1CD1_DEFF;
const LABEL: u32 = 0xFFFF_FFFF;
const LABEL_FAINT: u32 = 0xFFAA_AAAA;
const LABEL_GROUND: u32 = 0xC000_0000;
/// The label's glass in the space look: as the modules' grounds, but nearly opaque, so the
/// faint words of a module that is off under it do not show through.
const SPACE_LABEL_GROUND: u32 = 0xE80C_0F1C;
const HANDLE_GROUND: u32 = 0xE01A_1E2E;

/// See the module docs.
#[derive(Debug, Clone, Default)]
pub struct Editor {
    /// In the order they were selected.
    selected: Vec<usize>,
    hovered: Option<usize>,
    drag: Option<Drag>,
    marquee: Option<Marquee>,
    resize: Option<Resize>,
    /// The pointer is over the resize handle.
    handle_hovered: bool,
    guides: Vec<Guide>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// The last step can still take more of its kind.
    open: bool,
    /// The grid's lines are so many GUI units apart, while it is on.
    grid: Option<f32>,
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

/// The box round these rectangles (none: `None`).
fn bounds(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
    rects.into_iter().reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Rect {
            x,
            y,
            w: a.right().max(b.right()) - x,
            h: a.bottom().max(b.bottom()) - y,
        }
    })
}

/// Whether two rectangles overlap or meet.
fn touches(a: Rect, b: Rect) -> bool {
    a.x <= b.right() && b.x <= a.right() && a.y <= b.bottom() && b.y <= a.bottom()
}

/// Which way a module's resize handle is from its middle: toward the screen's middle,
/// where there is room to grow (1 or -1 across and down).
fn handle_way(r: Rect, screen: [f32; 2]) -> [f32; 2] {
    let c = r.centre();
    [
        if c[0] <= 0.5 * screen[0] { 1.0 } else { -1.0 },
        if c[1] <= 0.5 * screen[1] { 1.0 } else { -1.0 },
    ]
}

/// The corner of `r` that way (1: right or bottom).
fn corner(r: Rect, way: [f32; 2]) -> [f32; 2] {
    [
        if way[0] > 0.0 { r.right() } else { r.x },
        if way[1] > 0.0 { r.bottom() } else { r.y },
    ]
}

impl Editor {
    pub fn new() -> Editor {
        Editor::default()
    }

    /// The module selected, when it is the only one.
    pub fn selected(&self) -> Option<usize> {
        match self.selected[..] {
            [one] => Some(one),
            _ => None,
        }
    }

    /// Every module selected, in the order they were.
    pub fn selection(&self) -> &[usize] {
        &self.selected
    }

    /// Selects these modules (none: nothing), ending a marquee.
    pub fn select(&mut self, modules: &[usize]) {
        self.marquee = None;
        self.open = false;
        self.selected.clear();
        for &m in modules {
            if !self.selected.contains(&m) {
                self.selected.push(m);
            }
        }
    }

    /// Tab: the next module laid out (`forwards` false: the one before), in reading
    /// order (by its top, then its left), selected alone; the first (or the last) when
    /// none is selected.
    pub fn select_next(&mut self, forwards: bool, layout: &Layout) {
        if self.dragging() || self.marquee.is_some() || layout.placed.is_empty() {
            return;
        }
        let mut order: Vec<&Placed> = layout.placed.iter().collect();
        order.sort_by(|a, b| (a.rect.y.total_cmp(&b.rect.y)).then(a.rect.x.total_cmp(&b.rect.x)));
        let n = order.len();
        let at = self
            .selected
            .last()
            .and_then(|m| order.iter().position(|p| p.module == *m));
        let to = match (at, forwards) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(k), true) => (k + 1) % n,
            (Some(k), false) => (k + n - 1) % n,
        };
        self.select(&[order[to].module]);
    }

    /// The right button at `point` (`None`: the menu key) opens a menu: a module there
    /// that is not selected is selected alone. Whether the menu is the selection's (the
    /// pointer is on a module, or a key opened it with something selected), else the
    /// editor's own.
    pub fn menu_target(&mut self, point: Option<[f32; 2]>, layout: &Layout) -> bool {
        if self.dragging() || self.marquee.is_some() {
            return false;
        }
        match point.and_then(|p| at(layout, p)) {
            Some(m) => {
                if !self.selected.contains(&m) {
                    self.select(&[m]);
                }
                true
            }
            None => point.is_none() && !self.selected.is_empty(),
        }
    }

    /// Selects every module laid out.
    pub fn select_all(&mut self, layout: &Layout) {
        if self.drag.is_none() {
            let all: Vec<usize> = layout.placed.iter().map(|p| p.module).collect();
            self.select(&all);
        }
    }

    /// Modules are held: dragged, or one resized by its handle.
    pub fn dragging(&self) -> bool {
        self.drag.is_some() || self.resize.is_some()
    }

    /// A module is being resized by its handle.
    pub fn resizing(&self) -> bool {
        self.resize.is_some()
    }

    /// A marquee is being drawn.
    pub fn selecting(&self) -> bool {
        self.marquee.is_some()
    }

    /// The marquee being drawn, if one is.
    pub fn marquee(&self) -> Option<Rect> {
        self.marquee.as_ref().map(Marquee::rect)
    }

    /// The selected module's resize handle, when one module alone is selected and
    /// nothing else is under way: the module, and where the handle is (a square on its
    /// corner toward the screen's middle).
    pub fn handle(&self, layout: &Layout) -> Option<(usize, Rect)> {
        if self.drag.is_some() || self.marquee.is_some() {
            return None;
        }
        let m = self.resize.as_ref().map(|r| r.module).or(self.selected())?;
        let p = layout.placed.iter().find(|p| p.module == m)?;
        let [x, y] = corner(p.rect, handle_way(p.rect, layout.screen));
        let half = 0.5 * HANDLE;
        Some((
            m,
            Rect {
                x: x - half,
                y: y - half,
                w: HANDLE,
                h: HANDLE,
            },
        ))
    }

    /// Whether `point` takes the resize handle.
    fn on_handle(&self, point: [f32; 2], layout: &Layout) -> Option<usize> {
        let (m, r) = self.handle(layout)?;
        let near = point[0] >= r.x - HANDLE_REACH
            && point[0] <= r.right() + HANDLE_REACH
            && point[1] >= r.y - HANDLE_REACH
            && point[1] <= r.bottom() + HANDLE_REACH;
        near.then_some(m)
    }

    /// Whether the pointer is over the resize handle (or resizing by it).
    pub fn over_handle(&self) -> bool {
        self.handle_hovered || self.resize.is_some()
    }

    /// The grid's lines `size` GUI units apart (`None`: no grid).
    pub fn set_grid(&mut self, size: Option<f32>) {
        self.grid = size.filter(|s| *s > 0.0);
    }

    pub fn grid(&self) -> Option<f32> {
        self.grid
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The last step takes no more of its kind: what comes next is a step of its own.
    pub fn seal(&mut self) {
        self.open = false;
    }

    /// Notes a change of the modules in `befores` from how they were there to what the
    /// profile has now; whether there was one.
    fn record(
        &mut self,
        kind: Kind,
        befores: Vec<(usize, ModuleState)>,
        profile: &Profile,
    ) -> bool {
        let on: Vec<usize> = befores.iter().map(|b| b.0).collect();
        let joins = self.open && kind.joins();
        let mut any = false;
        match self.undo.last_mut() {
            Some(last) if joins && last.kind == kind && last.on == on => {
                for (module, before) in befores {
                    let after = profile.state(module);
                    match last.changes.iter_mut().find(|c| c.module == module) {
                        Some(c) if c.after != *after => {
                            c.after = after.clone();
                            any = true;
                        }
                        None if *after != before => {
                            last.changes.push(Change {
                                module,
                                before,
                                after: after.clone(),
                            });
                            any = true;
                        }
                        _ => {}
                    }
                }
                // (Back where it began: no step at all.)
                last.changes.retain(|c| c.before != c.after);
                if last.changes.is_empty() {
                    self.undo.pop();
                }
            }
            _ => {
                let changes: Vec<Change> = befores
                    .into_iter()
                    .filter_map(|(module, before)| {
                        let after = profile.state(module).clone();
                        (after != before).then_some(Change {
                            module,
                            before,
                            after,
                        })
                    })
                    .collect();
                if changes.is_empty() {
                    return false;
                }
                if self.undo.len() == UNDO_STEPS {
                    self.undo.remove(0);
                }
                self.undo.push(Edit {
                    kind,
                    on,
                    changes,
                    selected: self.selected.clone(),
                });
                any = true;
            }
        }
        if any {
            self.redo.clear();
            self.open = true;
        }
        any
    }

    /// How these modules are now, to note a step by.
    fn befores(modules: &[usize], profile: &Profile) -> Vec<(usize, ModuleState)> {
        modules
            .iter()
            .map(|&m| (m, profile.state(m).clone()))
            .collect()
    }

    /// The selected modules as the layout has them.
    fn placed<'a>(&self, layout: &'a Layout) -> Vec<&'a Placed> {
        layout
            .placed
            .iter()
            .filter(|p| self.selected.contains(&p.module))
            .collect()
    }

    /// The button went down at `point` (`add`: with Shift). On the selected module's
    /// handle, it is resized (see [`Self::pointer_moved`]). On a module, it is selected
    /// (Shift: added, or taken away if it was) and what is selected is picked up; on
    /// nothing, a marquee starts, and without Shift nothing is selected any more.
    pub fn pointer_down(&mut self, point: [f32; 2], add: bool, profile: &Profile, layout: &Layout) {
        self.open = false;
        self.marquee = None;
        // The selected module's handle resizes it.
        if !add
            && self.drag.is_none()
            && let Some(m) = self.on_handle(point, layout)
            && let Some(p) = layout.placed.iter().find(|p| p.module == m)
            && p.size[0] > 0.0
            && p.size[1] > 0.0
        {
            let way = handle_way(p.rect, layout.screen);
            self.resize = Some(Resize {
                module: m,
                fixed: corner(p.rect, [-way[0], -way[1]]),
                way,
                size: p.size,
                before: profile.state(m).clone(),
            });
            return;
        }
        let Some(module) = at(layout, point) else {
            if !add {
                self.selected.clear();
            }
            self.marquee = Some(Marquee {
                from: point,
                to: point,
                base: self.selected.clone(),
            });
            return;
        };
        if add {
            if let Some(k) = self.selected.iter().position(|&m| m == module) {
                self.selected.remove(k);
                return;
            }
            self.selected.push(module);
        } else if !self.selected.contains(&module) {
            self.selected = vec![module];
        }
        let held = self.placed(layout);
        let Some(b) = bounds(held.iter().map(|p| p.rect)) else {
            return;
        };
        self.drag = Some(Drag {
            held: held
                .iter()
                .map(|p| Held {
                    module: p.module,
                    offset: [p.rect.x - b.x, p.rect.y - b.y],
                    before: profile.state(p.module).clone(),
                })
                .collect(),
            grab: [point[0] - b.x, point[1] - b.y],
            start: point,
            moved: false,
            clicked: (!add).then_some(module),
        });
    }

    /// The pointer is at `point` (`None`: off the window): a marquee takes in what it
    /// touches, and what is held follows the pointer, lining up with what is within
    /// `reach` units (or the grid) unless `free`.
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
        self.handle_hovered = point.is_some_and(|p| self.on_handle(p, layout).is_some());
        if let (Some(r), Some(point)) = (&self.resize, point) {
            // As large as reaches the pointer from the corner that stays, either way,
            // in steps of a hundredth, and no larger than the screen has room for.
            let reach = [
                ((point[0] - r.fixed[0]) * r.way[0]).max(0.0),
                ((point[1] - r.fixed[1]) * r.way[1]).max(0.0),
            ];
            let room = |k: usize| {
                let room = if r.way[k] > 0.0 {
                    layout.screen[k] - r.fixed[k]
                } else {
                    r.fixed[k]
                };
                room / r.size[k]
            };
            let wanted = (reach[0] / r.size[0]).max(reach[1] / r.size[1]);
            let scale = clamp_scale((wanted * 100.0).round() / 100.0).min(room(0).min(room(1)));
            let scale = scale.max(SCALE_MIN.min(room(0).min(room(1))));
            let (w, h) = (r.size[0] * scale, r.size[1] * scale);
            let at = [
                if r.way[0] > 0.0 {
                    r.fixed[0]
                } else {
                    r.fixed[0] - w
                },
                if r.way[1] > 0.0 {
                    r.fixed[1]
                } else {
                    r.fixed[1] - h
                },
            ];
            profile.state_mut(r.module).placement = Placement::at(at, r.size, scale, layout.screen);
            return;
        }
        if let (Some(m), Some(point)) = (&mut self.marquee, point) {
            m.to = point;
            let area = m.rect();
            let mut selected = m.base.clone();
            for p in &layout.placed {
                if touches(area, p.rect) && !selected.contains(&p.module) {
                    selected.push(p.module);
                }
            }
            self.selected = selected;
            return;
        }
        let (Some(drag), Some(point)) = (&mut self.drag, point) else {
            return;
        };
        // Not before it has moved at all: a click selects and leaves it where it is.
        if !drag.moved && point == drag.start {
            return;
        }
        drag.moved = true;
        let now = |m: usize| layout.placed.iter().find(|p| p.module == m);
        // The box round them as they are drawn now (a module's size may change as it
        // goes).
        let (mut w, mut h) = (0.0f32, 0.0f32);
        for held in &drag.held {
            if let Some(p) = now(held.module) {
                w = w.max(held.offset[0] + p.rect.w);
                h = h.max(held.offset[1] + p.rect.h);
            }
        }
        let held = Rect {
            x: point[0] - drag.grab[0],
            y: point[1] - drag.grab[1],
            w,
            h,
        };
        let mut to = held;
        if !free {
            let others: Vec<Rect> = layout
                .placed
                .iter()
                .filter(|p| !drag.held.iter().any(|h| h.module == p.module))
                .map(|p| p.rect)
                .chain(
                    layout
                        .snap_targets
                        .iter()
                        .copied()
                        .filter(|r| r.w > 0.0 && r.h > 0.0),
                )
                .collect();
            let snapped = snap(held, &others, layout.screen, reach, self.grid);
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
        for held in &drag.held {
            let Some(p) = now(held.module) else {
                continue;
            };
            let scale = profile.state(held.module).placement.scale;
            let corner = [on.x + held.offset[0], on.y + held.offset[1]];
            profile.state_mut(held.module).placement =
                Placement::at(corner, p.size, scale, layout.screen);
        }
    }

    /// The button went up: what is held is let go where it is, a marquee ends.
    pub fn pointer_up(&mut self, profile: &Profile) {
        self.guides.clear();
        self.marquee = None;
        if let Some(r) = self.resize.take() {
            self.record(Kind::Scale, vec![(r.module, r.before)], profile);
            self.open = false;
            return;
        }
        if let Some(drag) = self.drag.take() {
            if !drag.moved
                && let Some(m) = drag.clicked
            {
                self.selected = vec![m];
            }
            let befores = drag
                .held
                .into_iter()
                .map(|h| (h.module, h.before))
                .collect();
            self.record(Kind::Drag, befores, profile);
            self.open = false;
        }
    }

    /// Lets go of what is held, back where it was picked up, and of a marquee, with
    /// what was selected before it (the window lost the focus).
    pub fn cancel(&mut self, profile: &mut Profile) {
        self.guides.clear();
        if let Some(m) = self.marquee.take() {
            self.selected = m.base;
        }
        if let Some(r) = self.resize.take() {
            *profile.state_mut(r.module) = r.before;
        }
        if let Some(drag) = self.drag.take() {
            for held in drag.held {
                *profile.state_mut(held.module) = held.before;
            }
        }
    }

    /// The modules the wheel and the right button act on: the selected ones when the
    /// pointer is over one of them or over none, else the one under it, selected alone.
    fn targets(&mut self, point: Option<[f32; 2]>, layout: &Layout) -> Vec<usize> {
        match point.and_then(|p| at(layout, p)) {
            Some(m) if !self.selected.contains(&m) => {
                self.selected = vec![m];
                vec![m]
            }
            _ => self.selected.clone(),
        }
    }

    /// Makes the module at `point` larger or smaller by `by`, or every one selected
    /// (each about its own anchor) when it is one of them or there is none.
    pub fn scale(
        &mut self,
        point: Option<[f32; 2]>,
        by: f32,
        layout: &Layout,
        profile: &mut Profile,
    ) {
        if self.dragging() {
            return;
        }
        let modules = self.targets(point, layout);
        let befores = Self::befores(&modules, profile);
        for &m in &modules {
            let state = profile.state_mut(m);
            state.placement = state.placement.scaled_to(state.placement.scale + by);
        }
        self.record(Kind::Scale, befores, profile);
    }

    /// The selected modules' places (each with its size at a scale of 1) as the profile
    /// has them, not as the whole pixels they are drawn on: nudges add up exactly. (A
    /// part that stands where the game drew it is there.)
    fn places(&self, layout: &Layout, profile: &Profile) -> Vec<(usize, Rect, [f32; 2])> {
        self.placed(layout)
            .into_iter()
            .map(|p| {
                let placement = profile.state(p.module).placement;
                let rect = if placement == MODULES[p.module].default_placement() {
                    p.rect
                } else {
                    placement.rect(p.size, layout.screen).kept_on(layout.screen)
                };
                (p.module, rect, p.size)
            })
            .collect()
    }

    /// Moves the selected modules by so many units together, as far as the screen goes.
    pub fn nudge(&mut self, dx: f32, dy: f32, layout: &Layout, profile: &mut Profile) {
        if self.dragging() {
            return;
        }
        let places = self.places(layout, profile);
        let Some(b) = bounds(places.iter().map(|p| p.1)) else {
            return;
        };
        let to = Rect {
            x: b.x + dx,
            y: b.y + dy,
            ..b
        }
        .kept_on(layout.screen);
        let modules: Vec<usize> = places.iter().map(|p| p.0).collect();
        let befores = Self::befores(&modules, profile);
        for (m, r, size) in places {
            let scale = profile.state(m).placement.scale;
            let corner = [r.x + to.x - b.x, r.y + to.y - b.y];
            profile.state_mut(m).placement = Placement::at(corner, size, scale, layout.screen);
        }
        self.record(Kind::Nudge, befores, profile);
    }

    /// An arrow key: the selected modules move one unit that way (`far`: ten), or with
    /// the grid on, the box round them to the next line of the grid (`far`: the fourth).
    pub fn nudge_toward(
        &mut self,
        way: [f32; 2],
        far: bool,
        layout: &Layout,
        profile: &mut Profile,
    ) {
        let Some(g) = self.grid else {
            let by = if far { NUDGE_FAR } else { NUDGE };
            self.nudge(way[0] * by, way[1] * by, layout, profile);
            return;
        };
        let places = self.places(layout, profile);
        let Some(b) = bounds(places.iter().map(|p| p.1)) else {
            return;
        };
        let lines = if far { GRID_FAR } else { 1.0 };
        // (A hair off a line counts as on it.)
        let next = |v: f32, way: f32| {
            if way > 0.0 {
                ((v / g + 1e-3).floor() + lines) * g - v
            } else if way < 0.0 {
                ((v / g - 1e-3).ceil() - lines) * g - v
            } else {
                0.0
            }
        };
        self.nudge(next(b.x, way[0]), next(b.y, way[1]), layout, profile);
    }

    /// Turns the module at `point` on or off, or every one selected when it is one of
    /// them or there is none: all as the first is not.
    pub fn toggle(&mut self, point: Option<[f32; 2]>, layout: &Layout, profile: &mut Profile) {
        if self.dragging() {
            return;
        }
        let modules = self.targets(point, layout);
        let first = point
            .and_then(|p| at(layout, p))
            .filter(|m| modules.contains(m))
            .or(modules.first().copied());
        let Some(first) = first else {
            return;
        };
        let on = !profile.state(first).enabled;
        let befores = Self::befores(&modules, profile);
        for &m in &modules {
            profile.state_mut(m).enabled = on;
        }
        self.record(Kind::Toggle, befores, profile);
        self.open = false;
    }

    /// Puts the selected modules back where they stand by default, at their own size.
    pub fn reset(&mut self, profile: &mut Profile) {
        if self.dragging() {
            return;
        }
        let modules = self.selected.clone();
        let befores = Self::befores(&modules, profile);
        for &m in &modules {
            profile.reset_placement(m);
        }
        self.record(Kind::Reset, befores, profile);
        self.open = false;
    }

    /// Puts every module back where it stands by default, at its own size: one step.
    pub fn reset_all(&mut self, profile: &mut Profile) {
        if self.dragging() {
            return;
        }
        let modules: Vec<usize> = (0..MODULES.len()).collect();
        let befores = Self::befores(&modules, profile);
        for m in modules {
            profile.reset_placement(m);
        }
        self.record(Kind::Reset, befores, profile);
        self.open = false;
    }

    /// Lines the selected modules up `how` says, at the box round them; at least two.
    pub fn align(&mut self, how: Align, layout: &Layout, profile: &mut Profile) {
        let placed = self.placed(layout);
        let Some(b) = bounds(placed.iter().map(|p| p.rect)).filter(|_| placed.len() >= 2) else {
            return;
        };
        if self.dragging() {
            return;
        }
        let modules: Vec<usize> = placed.iter().map(|p| p.module).collect();
        let befores = Self::befores(&modules, profile);
        for p in placed {
            let r = p.rect;
            let corner = match how {
                Align::Left => [b.x, r.y],
                Align::Centre => [b.x + 0.5 * (b.w - r.w), r.y],
                Align::Right => [b.right() - r.w, r.y],
                Align::Top => [r.x, b.y],
                Align::Middle => [r.x, b.y + 0.5 * (b.h - r.h)],
                Align::Bottom => [r.x, b.bottom() - r.h],
            };
            let scale = profile.state(p.module).placement.scale;
            profile.state_mut(p.module).placement =
                Placement::at(corner, p.size, scale, layout.screen);
        }
        self.record(Kind::Align, befores, profile);
        self.open = false;
    }

    /// Whether the selected modules can be spread out: three or more are laid out.
    pub fn can_distribute(&self, layout: &Layout) -> bool {
        self.placed(layout).len() >= 3
    }

    /// Spreads the selected modules out across (`across`) or down with gaps as large
    /// between each and the next, in the order their middles stand: the first and the
    /// last stay where they are. Three or more.
    pub fn distribute(&mut self, across: bool, layout: &Layout, profile: &mut Profile) {
        let mut placed = self.placed(layout);
        if placed.len() < 3 || self.dragging() {
            return;
        }
        let along = |r: &Rect| if across { (r.x, r.w) } else { (r.y, r.h) };
        placed.sort_by(|a, b| {
            let (a, b) = (along(&a.rect), along(&b.rect));
            (a.0 + 0.5 * a.1).total_cmp(&(b.0 + 0.5 * b.1))
        });
        let start = placed
            .iter()
            .map(|p| along(&p.rect).0)
            .fold(f32::MAX, f32::min);
        let end = placed
            .iter()
            .map(|p| {
                let (at, size) = along(&p.rect);
                at + size
            })
            .fold(f32::MIN, f32::max);
        let sizes: f32 = placed.iter().map(|p| along(&p.rect).1).sum();
        let gap = (end - start - sizes) / (placed.len() - 1) as f32;
        let modules: Vec<usize> = placed.iter().map(|p| p.module).collect();
        let befores = Self::befores(&modules, profile);
        let mut next = start;
        for p in placed {
            let r = p.rect;
            let corner = if across { [next, r.y] } else { [r.x, next] };
            next += along(&r).1 + gap;
            let scale = profile.state(p.module).placement.scale;
            profile.state_mut(p.module).placement =
                Placement::at(corner, p.size, scale, layout.screen);
        }
        self.record(Kind::Align, befores, profile);
        self.open = false;
    }

    /// Module `module` was changed outside the editor's own ways (its settings, its
    /// switch, on the editor's panel) from `before` to what the profile has now: a step,
    /// which further changes of the same setting join until [`Self::seal`]
    /// (`setting`: `None` for the switch, a step of its own). Whether it changed.
    pub fn changed(
        &mut self,
        module: usize,
        setting: Option<usize>,
        before: ModuleState,
        profile: &Profile,
    ) -> bool {
        let kind = setting.map_or(Kind::Toggle, Kind::Setting);
        self.record(kind, vec![(module, before)], profile)
    }

    /// Takes the last step back, selecting what was selected when it was taken; whether
    /// there was one.
    pub fn undo(&mut self, profile: &mut Profile) -> bool {
        if self.dragging() {
            return false;
        }
        self.open = false;
        let Some(edit) = self.undo.pop() else {
            return false;
        };
        for c in &edit.changes {
            *profile.state_mut(c.module) = c.before.clone();
        }
        self.selected.clone_from(&edit.selected);
        self.redo.push(edit);
        true
    }

    /// Does the step last taken back again, selecting what was selected when it was
    /// taken; whether there was one.
    pub fn redo(&mut self, profile: &mut Profile) -> bool {
        if self.dragging() {
            return false;
        }
        self.open = false;
        let Some(edit) = self.redo.pop() else {
            return false;
        };
        for c in &edit.changes {
            *profile.state_mut(c.module) = c.after.clone();
        }
        self.selected.clone_from(&edit.selected);
        self.undo.push(edit);
        true
    }

    /// The editor's marks over the modules laid out: the grid while it is on, an outline
    /// around each module (brighter under the pointer and around the selected ones), the
    /// lines a dragged one lines up with, the marquee, and the selected module's name and
    /// size (and why it does not show, if so) when it is the only one. `px` is the GUI
    /// scale: lines are a pixel or two wide. `space`: the label is in Ruthenium's space
    /// look (a slab of dark glass and Nunito, which `measure` measures), as the modules
    /// are while their Space Style is on.
    pub fn draw(
        &self,
        layout: &Layout,
        px: f32,
        measure: &dyn Measure,
        space: bool,
        out: &mut HudExtras,
    ) {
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
        if let Some(g) = self.grid {
            // (A pixel wide whatever the scale: the grid stays faint.)
            let thin = 1.0 / px.max(1.0);
            let [w, h] = layout.screen;
            let mut x = g;
            while x < w {
                out.fill(x - 0.5 * thin, 0.0, x + 0.5 * thin, h, GRID);
                x += g;
            }
            let mut y = g;
            while y < h {
                out.fill(0.0, y - 0.5 * thin, w, y + 0.5 * thin, GRID);
                y += g;
            }
        }
        for p in &layout.placed {
            if !self.selected.contains(&p.module) {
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
        for p in self.placed(layout) {
            outline(out, p.rect, OUTLINE_SELECTED);
        }
        // The handle: a dark square in a light ring, lit under the pointer.
        if let Some((_, r)) = self.handle(layout) {
            let ring = if self.over_handle() {
                OUTLINE_HOVERED | 0xFF00_0000
            } else {
                OUTLINE_SELECTED
            };
            out.fill(r.x, r.y, r.right(), r.bottom(), ring);
            out.fill(
                r.x + line,
                r.y + line,
                r.right() - line,
                r.bottom() - line,
                HANDLE_GROUND,
            );
        }
        if let Some(r) = self.marquee() {
            out.fill(r.x, r.y, r.right(), r.bottom(), MARQUEE_FILL);
            let thin = 1.0 / px.max(1.0);
            let inner = Rect {
                x: r.x + thin,
                y: r.y + thin,
                w: (r.w - 2.0 * thin).max(0.0),
                h: (r.h - 2.0 * thin).max(0.0),
            };
            out.fill(r.x, r.y, r.right(), inner.y, MARQUEE);
            out.fill(r.x, inner.bottom(), r.right(), r.bottom(), MARQUEE);
            out.fill(r.x, inner.y, inner.x, inner.bottom(), MARQUEE);
            out.fill(inner.right(), inner.y, r.right(), inner.bottom(), MARQUEE);
        }
        let Some(p) = self
            .selected()
            .and_then(|m| layout.placed.iter().find(|p| p.module == m))
        else {
            return;
        };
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
        let words = |out: &mut HudExtras, text: &str, dy: f32, colour: u32| {
            let text = format_args!("{text}");
            if space {
                out.space_text(text, x + 2.0, y + dy, colour, false);
            } else {
                out.text(text, x + 2.0, y + dy, colour, false);
            }
        };
        if space {
            // (Over the words of the modules under it, which are drawn after all slabs.)
            out.begin_space_top();
            out.slab(
                x,
                y,
                x + width,
                y + height,
                SPACE_RADIUS,
                SPACE_LABEL_GROUND,
            );
        } else {
            out.fill(x, y, x + width, y + height, LABEL_GROUND);
        }
        words(out, &label, 2.0, LABEL);
        if let Some(reason) = reason {
            words(out, reason, 11.0, LABEL_FAINT);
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
        laid(profile, 2)
    }

    /// The first `n` modules, 40 by 12 each, where the profile places them.
    fn laid(profile: &Profile, n: usize) -> Layout {
        Layout {
            screen: SCREEN,
            placed: (0..n)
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
            snap_targets: Vec::new(),
        }
    }

    fn profile() -> Profile {
        let mut p = Profile::default();
        p.state_mut(0).placement = Placement::new(Anchor::TopLeft, 100.0, 100.0);
        p.state_mut(1).placement = Placement::new(Anchor::TopLeft, 300.0, 200.0);
        p
    }

    /// The two, and a third above between them: at (160, 40).
    fn three() -> Profile {
        let mut p = profile();
        p.state_mut(2).placement = Placement::new(Anchor::TopLeft, 160.0, 40.0);
        p
    }

    /// Drags from one point to another, a frame laid out after each move.
    fn drag(e: &mut Editor, p: &mut Profile, from: [f32; 2], to: [f32; 2], free: bool) {
        e.pointer_down(from, false, p, &layout(p));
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
        e.pointer_down([310.0, 205.0], false, &p, &layout(&p));
        e.pointer_moved(Some([310.0, 205.0]), false, 3.0, &layout(&p), &mut p);
        e.pointer_up(&p);
        assert_eq!((e.selected(), &p), (Some(1), &before));
        assert!(e.can_undo(), "the drag before");
        e.undo(&mut p);
        assert!(!e.can_undo(), "and nothing since");
    }

    #[test]
    fn the_selected_module_s_corner_resizes_it_from_the_corner_across() {
        let (mut e, mut p) = (Editor::new(), profile());
        // No handle until one module alone is selected.
        assert_eq!(e.handle(&layout(&p)), None);
        drag(&mut e, &mut p, [105.0, 105.0], [105.0, 105.0], true);
        // Up and left of the middle: its handle is on its lower right corner.
        let (m, h) = e.handle(&layout(&p)).unwrap();
        assert_eq!((m, h.centre()), (0, [140.0, 112.0]));
        // Dragged out: twice as large, the upper left corner where it was.
        e.pointer_down([141.0, 113.0], false, &p, &layout(&p));
        assert!(e.dragging() && e.resizing());
        e.pointer_moved(Some([180.0, 100.0]), false, 3.0, &layout(&p), &mut p);
        let r = rect(&p, 0);
        assert_eq!((r.x, r.y, r.w, r.h), (100.0, 100.0, 80.0, 24.0));
        // Further down than across: the height decides.
        e.pointer_moved(Some([150.0, 136.0]), false, 3.0, &layout(&p), &mut p);
        assert_eq!(p.state(0).placement.scale, 3.0);
        e.pointer_moved(Some([180.0, 112.0]), false, 3.0, &layout(&p), &mut p);
        e.pointer_up(&p);
        assert!(!e.dragging());
        assert_eq!(p.state(0).placement.scale, 2.0);
        // One step back, whatever it went through.
        e.undo(&mut p);
        assert_eq!(p.state(0).placement.scale, 1.0);
        assert_eq!((rect(&p, 0).x, rect(&p, 0).y), (100.0, 100.0));
        // Down and right of the middle: the upper left corner, and the lower right stays.
        drag(&mut e, &mut p, [305.0, 205.0], [305.0, 205.0], true);
        let (_, h) = e.handle(&layout(&p)).unwrap();
        assert_eq!(h.centre(), [300.0, 200.0]);
        e.pointer_down([300.0, 200.0], false, &p, &layout(&p));
        e.pointer_moved(Some([330.0, 211.0]), false, 3.0, &layout(&p), &mut p);
        let r = rect(&p, 1);
        assert_eq!((r.right(), r.bottom(), r.w), (340.0, 212.0, 20.0));
        // Never past the screen's edge: no larger than there is room for.
        e.pointer_moved(Some([-500.0, -500.0]), false, 3.0, &layout(&p), &mut p);
        assert_eq!(p.state(1).placement.scale, 3.0);
        // Let go of (the window lost the focus): as it was.
        e.cancel(&mut p);
        assert_eq!(p.state(1).placement.scale, 1.0);
        // Another module's corner is that module's, picked up.
        e.select(&[0]);
        e.pointer_down([300.0, 200.0], false, &p, &layout(&p));
        assert!(!e.resizing() && e.dragging() && e.selected() == Some(1));
        e.pointer_up(&p);
        // Drawn while one is selected: a square at the corner.
        let mut marks = HudExtras::new();
        e.draw(&layout(&p), 2.0, &Sixes, false, &mut marks);
        assert!(marks.quads().iter().any(|q| q.color == HANDLE_GROUND));
    }

    #[test]
    fn tab_goes_through_the_modules_in_reading_order_and_the_menu_picks_its_module() {
        let (mut e, p) = (Editor::new(), three());
        let l = laid(&p, 3);
        // (100, 100), (300, 200) and (160, 40): the top one first.
        e.select_next(true, &l);
        assert_eq!(e.selection(), [2]);
        e.select_next(true, &l);
        e.select_next(true, &l);
        assert_eq!(e.selection(), [1]);
        e.select_next(true, &l);
        assert_eq!(e.selection(), [2]);
        e.select_next(false, &l);
        assert_eq!(e.selection(), [1]);
        e.select(&[]);
        e.select_next(false, &l);
        assert_eq!(e.selection(), [1]);
        // The right button on another module: it alone; on one of several selected:
        // all of them; on nothing: the editor's own menu, the selection kept.
        assert!(e.menu_target(Some([105.0, 105.0]), &l));
        assert_eq!(e.selection(), [0]);
        e.select(&[0, 1]);
        assert!(e.menu_target(Some([305.0, 205.0]), &l));
        assert_eq!(e.selection(), [0, 1]);
        assert!(!e.menu_target(Some([5.0, 5.0]), &l));
        assert_eq!(e.selection(), [0, 1]);
        // The menu key: the selection's while there is one.
        assert!(e.menu_target(None, &l));
        e.select(&[]);
        assert!(!e.menu_target(None, &l));
    }

    #[test]
    fn a_dragged_module_lines_up_unless_it_is_free_and_stays_on_the_screen() {
        let (mut e, mut p) = (Editor::new(), profile());
        // Under the other module, two units off its left edge, a unit under its bottom.
        e.pointer_down([100.0, 100.0], false, &p, &layout(&p));
        e.pointer_moved(Some([302.0, 213.0]), false, 3.0, &layout(&p), &mut p);
        let r = rect(&p, 0);
        assert_eq!((r.x, r.y), (300.0, 212.0));
        assert_eq!(e.guides.len(), 2);
        let mut marks = HudExtras::new();
        e.draw(&layout(&p), 2.0, &Sixes, false, &mut marks);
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
        e.pointer_down([310.0, 205.0], false, &p, &layout(&p));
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
        e.pointer_down([105.0, 105.0], false, &p, &layout(&p));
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
        e.pointer_down([105.0, 8.0], false, &p, &l);
        e.pointer_up(&p);
        let mut marks = HudExtras::new();
        e.draw(&l, 2.0, &Sixes, false, &mut marks);
        let fps = by_id("fps").unwrap();
        assert_eq!(fps, 0);
        // Four sides around the other, four around this one, its handle (two), and the
        // label's ground.
        assert_eq!(marks.quads().len(), 11);
        assert_eq!(marks.quads()[0].color, OUTLINE);
        assert_eq!(marks.quads()[4].color, OUTLINE_SELECTED);
        let texts: Vec<&str> = marks.texts().iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["FPS 150%", "Off"]);
        // No room over it at the top of the screen: under it.
        assert!(marks.texts()[0].y > l.placed[0].rect.bottom());
        assert!(marks.slabs().is_empty() && marks.space_texts().is_empty());
        // In the space look: the same words over a slab of glass, none in the game's font.
        let mut space = HudExtras::new();
        e.draw(&l, 2.0, &Sixes, true, &mut space);
        assert_eq!(space.quads().len(), 10);
        assert!(space.texts().is_empty());
        let texts: Vec<(&str, f32)> = space
            .space_texts()
            .iter()
            .map(|t| (t.text.as_str(), t.y))
            .collect();
        let y = marks.texts()[0].y;
        assert_eq!(texts, [("FPS 150%", y), ("Off", y + 9.0)]);
        let [slab] = space.slabs() else {
            panic!("{:?}", space.slabs())
        };
        assert_eq!(
            (slab.color, slab.radius),
            (SPACE_LABEL_GROUND, SPACE_RADIUS)
        );
        assert_eq!(slab.rect[1], y - 2.0);
        // On the top layer: over the modules' words.
        assert_eq!(space.space_top(), [0, 0]);
        assert_eq!(marks.space_top(), [0, 0]);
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

    #[test]
    fn a_marquee_selects_what_it_touches_and_shift_adds_or_takes_away() {
        let (mut e, mut p) = (Editor::new(), three());
        let l = laid(&p, 3);
        // From empty space over the first and the third: both, as the layout has them.
        e.pointer_down([90.0, 30.0], false, &p, &l);
        e.pointer_moved(Some([170.0, 105.0]), false, 3.0, &l, &mut p);
        assert!(e.selecting());
        assert_eq!(e.selection(), [0, 2]);
        assert_eq!(
            e.marquee(),
            Some(Rect {
                x: 90.0,
                y: 30.0,
                w: 80.0,
                h: 75.0
            })
        );
        // Drawn back smaller: only what it touches now.
        e.pointer_moved(Some([120.0, 105.0]), false, 3.0, &l, &mut p);
        assert_eq!(e.selection(), [0]);
        e.pointer_up(&p);
        assert!(!e.selecting() && e.marquee().is_none());
        assert_eq!(e.selected(), Some(0));
        // With Shift, a marquee over the second adds it.
        e.pointer_down([290.0, 190.0], true, &p, &l);
        e.pointer_moved(Some([310.0, 205.0]), false, 3.0, &l, &mut p);
        e.pointer_up(&p);
        assert_eq!(e.selection(), [0, 1]);
        assert_eq!(e.selected(), None, "not one alone");
        // Shift and a click takes one away; another adds it again, last.
        e.pointer_down([105.0, 105.0], true, &p, &l);
        e.pointer_up(&p);
        assert_eq!(e.selection(), [1]);
        e.pointer_down([105.0, 105.0], true, &p, &l);
        e.pointer_up(&p);
        assert_eq!(e.selection(), [1, 0]);
        // A click on empty space selects nothing; the keys select every one shown.
        e.pointer_down([20.0, 250.0], false, &p, &l);
        e.pointer_up(&p);
        assert!(e.selection().is_empty());
        e.select_all(&l);
        assert_eq!(e.selection(), [0, 1, 2]);
        // Losing the focus in a marquee leaves what was selected before it.
        e.select(&[1]);
        e.pointer_down([20.0, 250.0], true, &p, &l);
        e.pointer_moved(Some([170.0, 30.0]), false, 3.0, &l, &mut p);
        assert_eq!(e.selection(), [1, 0, 2]);
        e.cancel(&mut p);
        assert_eq!(e.selection(), [1]);
        // Nothing moved, and there is nothing to take back.
        assert_eq!(p, three());
        assert!(!e.can_undo());
    }

    #[test]
    fn a_selection_moves_together_snapping_by_the_box_round_it_as_one_step() {
        let (mut e, mut p) = (Editor::new(), three());
        e.select(&[0, 2]);
        // Picked up by the first, five units into it: the box round both is from
        // (100, 40) to (200, 112), held 5 by 65 units into it.
        e.pointer_down([105.0, 105.0], false, &p, &laid(&p, 3));
        assert_eq!(e.selection(), [0, 2], "still both");
        // The box's right edge comes 1.5 units from the second module's left edge: it
        // meets it, and both go along.
        e.pointer_moved(Some([206.5, 150.0]), false, 3.0, &laid(&p, 3), &mut p);
        let l = laid(&p, 3);
        assert_eq!((l.placed[0].rect.x, l.placed[0].rect.y), (200.0, 145.0));
        assert_eq!((l.placed[2].rect.x, l.placed[2].rect.y), (260.0, 85.0));
        assert_eq!(
            e.guides,
            [Guide::Vertical {
                x: 300.0,
                y0: 85.0,
                y1: 212.0
            }]
        );
        // Past the screen's edge the box stops at it, both on the screen.
        e.pointer_moved(Some([600.0, 150.0]), true, 3.0, &laid(&p, 3), &mut p);
        let l = laid(&p, 3);
        assert_eq!(
            (l.placed[0].rect.x, l.placed[2].rect.right()),
            (380.0, 480.0)
        );
        e.pointer_up(&p);
        // Each from its own ninth.
        assert_eq!(p.state(0).placement.anchor, Anchor::Right);
        assert_eq!(p.state(2).placement.anchor, Anchor::Right);
        // One step back puts both where they were, selected.
        assert!(e.undo(&mut p));
        assert_eq!(p, three());
        assert_eq!(e.selection(), [0, 2]);
        assert!(!e.can_undo());
        // A click (no drag) on one of several leaves it selected alone.
        e.pointer_down([105.0, 105.0], false, &p, &laid(&p, 3));
        e.pointer_up(&p);
        assert_eq!(e.selection(), [0]);
        assert!(!e.can_undo());
    }

    #[test]
    fn the_wheel_the_arrows_the_right_button_and_r_act_on_the_whole_selection() {
        let (mut e, mut p) = (Editor::new(), three());
        e.select(&[0, 1]);
        // The wheel over one of them: both larger, each about its own anchor.
        e.scale(Some([105.0, 105.0]), 0.5, &laid(&p, 3), &mut p);
        let scales = [0, 1, 2].map(|m| p.state(m).placement.scale);
        assert_eq!(scales, [1.5, 1.5, 1.0]);
        assert_eq!(p.state(0).placement.offset, [100.0, 100.0]);
        // Nudged together (Shift: ten units); against the screen's edge the box
        // stops, the two as far apart as they were.
        e.nudge_toward([1.0, 0.0], true, &laid(&p, 3), &mut p);
        let l = laid(&p, 3);
        assert_eq!((l.placed[0].rect.x, l.placed[1].rect.x), (110.0, 310.0));
        e.nudge(0.0, 100.0, &laid(&p, 3), &mut p);
        let l = laid(&p, 3);
        assert_eq!(
            (l.placed[0].rect.y, l.placed[1].rect.bottom()),
            (152.0, 270.0)
        );
        // The right button over one of them: both on, as the first was not.
        e.toggle(Some([115.0, 160.0]), &laid(&p, 3), &mut p);
        assert!(p.state(0).enabled && p.state(1).enabled && !p.state(2).enabled);
        // Over one not selected: that one, alone.
        e.toggle(Some([165.0, 45.0]), &laid(&p, 3), &mut p);
        assert_eq!(e.selection(), [2]);
        assert!(p.state(2).enabled);
        // R: the selected ones back where they stand by default.
        e.select(&[0, 1]);
        e.reset(&mut p);
        for m in [0, 1] {
            assert_eq!(p.state(m).placement, MODULES[m].default_placement());
        }
        // Each a step: R, the two right clicks, the nudges on end, the wheel.
        for _ in 0..4 {
            assert!(e.undo(&mut p));
        }
        let mut sized = three();
        sized.state_mut(0).placement.scale = 1.5;
        sized.state_mut(1).placement.scale = 1.5;
        assert_eq!(p, sized);
        assert!(e.undo(&mut p) && !e.can_undo());
        assert_eq!(p, three());
    }

    #[test]
    fn selected_modules_line_up_and_spread_out_with_equal_gaps() {
        let (mut e, mut p) = (Editor::new(), three());
        let x = |p: &Profile, m: usize| laid(p, 3).placed[m].rect.x;
        let y = |p: &Profile, m: usize| laid(p, 3).placed[m].rect.y;
        // Two: lined up, but not spread out.
        e.select(&[0, 1]);
        assert!(!e.can_distribute(&laid(&p, 3)));
        e.distribute(true, &laid(&p, 3), &mut p);
        assert!(!e.can_undo(), "three or more");
        e.align(Align::Right, &laid(&p, 3), &mut p);
        assert_eq!((x(&p, 0), x(&p, 1), y(&p, 0)), (300.0, 300.0, 100.0));
        // The box from 100 to 212 down: both in its middle.
        e.align(Align::Middle, &laid(&p, 3), &mut p);
        assert_eq!((y(&p, 0), y(&p, 1)), (150.0, 150.0));
        assert!(e.undo(&mut p));
        assert!(e.undo(&mut p) && !e.can_undo());
        assert_eq!(p, three());
        // Three across: the first (from 100) and the last (to 340) stay, the one between
        // goes where the gaps are equal.
        e.select_all(&laid(&p, 3));
        assert!(e.can_distribute(&laid(&p, 3)));
        e.distribute(true, &laid(&p, 3), &mut p);
        assert_eq!((x(&p, 0), x(&p, 2), x(&p, 1)), (100.0, 200.0, 300.0));
        // Down, in the order of their middles: the third, the first, the second.
        e.distribute(false, &laid(&p, 3), &mut p);
        assert_eq!((y(&p, 2), y(&p, 0), y(&p, 1)), (40.0, 120.0, 200.0));
        // The other ways of lining up.
        e.align(Align::Bottom, &laid(&p, 3), &mut p);
        assert_eq!([0, 1, 2].map(|m| y(&p, m)), [200.0; 3]);
        e.align(Align::Left, &laid(&p, 3), &mut p);
        assert_eq!([0, 1, 2].map(|m| x(&p, m)), [100.0; 3]);
        assert!(e.undo(&mut p) && e.undo(&mut p));
        e.align(Align::Top, &laid(&p, 3), &mut p);
        assert_eq!([0, 1, 2].map(|m| y(&p, m)), [40.0; 3]);
        e.align(Align::Centre, &laid(&p, 3), &mut p);
        assert_eq!([0, 1, 2].map(|m| x(&p, m)), [200.0; 3]);
        // Every one a step of its own.
        let mut steps = 0;
        while e.undo(&mut p) {
            steps += 1;
        }
        assert_eq!((steps, &p), (4, &three()));
    }

    #[test]
    fn with_the_grid_on_drags_and_nudges_go_by_its_lines() {
        let (mut e, mut p) = (Editor::new(), profile());
        e.set_grid(Some(8.0));
        assert_eq!(e.grid(), Some(8.0));
        // Held at (117, 113), far from any other line: the left edge goes 3 units onto
        // a line (the right is as far from one, but second), the top 1.
        drag(&mut e, &mut p, [105.0, 105.0], [122.0, 118.0], false);
        assert_eq!((rect(&p, 0).x, rect(&p, 0).y), (120.0, 112.0));
        // The other module's left edge within reach wins across; down, the bottom edge
        // is nearer a line than the top.
        drag(&mut e, &mut p, [125.0, 115.0], [307.0, 150.0], false);
        assert_eq!((rect(&p, 0).x, rect(&p, 0).y), (300.0, 148.0));
        // Free: where it is held.
        drag(&mut e, &mut p, [305.0, 150.0], [306.0, 153.0], true);
        assert_eq!((rect(&p, 0).x, rect(&p, 0).y), (301.0, 151.0));
        // The arrows: to the next line (its left edge), Shift the fourth.
        e.nudge_toward([1.0, 0.0], false, &layout(&p), &mut p);
        assert_eq!(rect(&p, 0).x, 304.0);
        e.nudge_toward([1.0, 0.0], false, &layout(&p), &mut p);
        e.nudge_toward([0.0, -1.0], true, &layout(&p), &mut p);
        assert_eq!((rect(&p, 0).x, rect(&p, 0).y), (312.0, 120.0));
        // The grid off: a unit.
        e.set_grid(None);
        e.nudge_toward([-1.0, 0.0], false, &layout(&p), &mut p);
        assert_eq!(rect(&p, 0).x, 311.0);
        // It is drawn while it is on: a line every 8 units, 59 across and 33 down.
        let count = |e: &Editor, p: &Profile, color| {
            let mut marks = HudExtras::new();
            e.draw(&layout(p), 2.0, &Sixes, false, &mut marks);
            marks.quads().iter().filter(|q| q.color == color).count()
        };
        assert_eq!(count(&e, &p, GRID), 0);
        e.set_grid(Some(8.0));
        assert_eq!(count(&e, &p, GRID), 92);
        e.set_grid(Some(0.0));
        assert_eq!(e.grid(), None);
        // A marquee: its ground and four sides.
        e.pointer_down([10.0, 10.0], false, &p, &layout(&p));
        e.pointer_moved(Some([50.0, 40.0]), false, 3.0, &layout(&p), &mut p);
        let marquee = (count(&e, &p, MARQUEE_FILL), count(&e, &p, MARQUEE));
        assert_eq!(marquee, (1, 4));
        e.pointer_up(&p);
        assert_eq!(count(&e, &p, MARQUEE), 0);
    }

    #[test]
    fn a_setting_changed_on_end_is_one_step_until_sealed() {
        let (mut e, mut p) = (Editor::new(), profile());
        assert!(!MODULES[0].settings().is_empty());
        e.select(&[0]);
        let set = |p: &mut Profile, v: usize| {
            let before = p.state(0).clone();
            p.state_mut(0).values[0] = v;
            before
        };
        // A slider dragged: one step.
        for v in [3, 4, 5] {
            let before = set(&mut p, v);
            assert!(e.changed(0, Some(0), before, &p));
        }
        e.seal();
        let before = set(&mut p, 6);
        e.changed(0, Some(0), before, &p);
        // The switch, on and off: a step each.
        for on in [true, false] {
            let before = p.state(0).clone();
            p.state_mut(0).enabled = on;
            e.changed(0, None, before, &p);
        }
        // Taken back, each selects what was selected then.
        e.select(&[]);
        assert!(e.undo(&mut p) && p.state(0).enabled);
        assert_eq!(e.selection(), [0]);
        assert!(e.undo(&mut p) && !p.state(0).enabled);
        assert!(e.undo(&mut p));
        assert_eq!(p.state(0).values[0], 5);
        assert!(e.undo(&mut p) && !e.can_undo());
        assert_eq!(p, profile());
        // Nothing changed: no step.
        let before = p.state(0).clone();
        assert!(!e.changed(0, Some(0), before, &p));
        assert!(!e.can_undo() && e.can_redo());
    }

    #[test]
    fn drags_and_group_drags_snap_to_vanilla_hud_parts_unless_free() {
        let hotbar = Rect {
            x: 149.0,
            y: 248.0,
            w: 182.0,
            h: 22.0,
        };
        let health = Rect {
            x: 149.0,
            y: 231.0,
            w: 81.0,
            h: 9.0,
        };
        let with_vanilla = |p: &Profile, n: usize| Layout {
            snap_targets: vec![hotbar, health],
            ..laid(p, n)
        };
        let (mut e, mut p) = (Editor::new(), three());
        // Vanilla parts are never selectable, draggable, or outlined.
        let l = with_vanilla(&p, 3);
        e.pointer_down([160.0, 255.0], false, &p, &l);
        assert!(e.selection().is_empty() && !e.dragging());
        e.pointer_up(&p);
        let mut marks = HudExtras::new();
        e.draw(&l, 2.0, &Sixes, false, &mut marks);
        // Only the 3 modules' outlines (4 sides each = 12 quads), never vanilla parts.
        assert_eq!(marks.quads().len(), 12);

        // Single drag: left edge near hotbar's left edge (149) and bottom near health's top (231).
        // Module 0 is 40x12 at (100, 100); grab at top-left (100, 100).
        // Moving to (148, 217): left is 1 from 149 (nearer than right 188 is to health centre 189.5),
        // and bottom (229) is 2 from health top (231).
        e.set_grid(Some(16.0));
        e.pointer_down([100.0, 100.0], false, &p, &with_vanilla(&p, 3));
        e.pointer_moved(
            Some([148.0, 217.0]),
            false,
            3.0,
            &with_vanilla(&p, 3),
            &mut p,
        );
        let r = rect(&p, 0);
        // Guides beat the 16-unit grid.
        assert_eq!((r.x, r.y), (149.0, 219.0));
        assert_eq!(e.guides.len(), 2);
        let mut marks = HudExtras::new();
        e.draw(&with_vanilla(&p, 3), 2.0, &Sixes, false, &mut marks);
        assert_eq!(marks.quads().iter().filter(|q| q.color == GUIDE).count(), 2);

        // Middle-to-middle alignment with health (health centre x = 189.5, y = 235.5).
        // Module 0 is 40x12, so centre aligns at x = 169.5, y = 229.5.
        e.pointer_moved(
            Some([171.0, 229.0]),
            false,
            3.0,
            &with_vanilla(&p, 3),
            &mut p,
        );
        let r = rect(&p, 0);
        assert_eq!((r.x, r.y), (169.5, 229.5));
        assert_eq!(e.guides.len(), 2);

        // Alt (`free = true`) bypasses vanilla HUD part snapping and clears guides.
        e.pointer_moved(
            Some([151.0, 217.0]),
            true,
            3.0,
            &with_vanilla(&p, 3),
            &mut p,
        );
        let r = rect(&p, 0);
        assert_eq!((r.x, r.y), (151.0, 217.0));
        assert!(e.guides.is_empty());
        e.pointer_up(&p);

        // Group drag: select modules 0 and 2, drag group box's right edge near hotbar's right (331).
        let mut p = three();
        e.set_grid(None);
        e.select(&[0, 2]);
        // Group box is (100, 40) to (200, 112), width 100, height 72; grab at (100, 100) -> grab=(0, 60).
        // Group box x = ptr.x, right = ptr.x + 100; bottom = ptr.y - 60 + 72 = ptr.y + 12.
        // Put right near 331 (ptr.x = 233 -> right = 333, 2 from 331) and bottom near hotbar top 248 (ptr.y = 234 -> bottom = 246, 2 from 248).
        e.pointer_down([100.0, 100.0], false, &p, &with_vanilla(&p, 3));
        e.pointer_moved(
            Some([233.0, 234.0]),
            false,
            3.0,
            &with_vanilla(&p, 3),
            &mut p,
        );
        let l = with_vanilla(&p, 3);
        assert_eq!(l.placed[2].rect.right(), 331.0);
        assert_eq!(l.placed[0].rect.bottom(), 248.0);
        assert_eq!(e.guides.len(), 2);
        e.pointer_up(&p);
    }
}
