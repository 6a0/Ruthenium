//! Mouse Movement: a pad with a dot for the mouse. The dot is pushed by the mouse's raw
//! motion (the counts the camera turns by, before the sensitivity), drifts back to the
//! middle while the mouse rests, and slows as it nears the pad's edge without ever
//! reaching it, so a slow turn moves it a little and a flick throws it almost to the
//! edge. Only the player's own input: nothing about the world.

use crate::module::SPACE_STYLE;
use crate::module::{Category, HudCtx, HudModule, Kind, Painter, SettingDef, by_id};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;
use ruthenium_ui::modern::Symbol;

/// Counts of motion (pixels of the mouse's own) that take the dot three quarters of the
/// way to the edge (`tanh(1)`) at the Sensitivity setting's 100%: a quick turn, 36
/// degrees (a tenth of a full one) at the game's default sensitivity's 0.15 degrees a
/// count.
const REACH: f32 = 240.0;
/// The Return Speed setting's rates: the share of the push that goes each second is
/// `1 - exp(-rate)`.
const RATES: [f32; 3] = [3.0, 6.0, 12.0];
/// The trail: a place of the dot every `TRAIL_STEP` seconds, the last `TRAIL_LEN`.
const TRAIL_STEP: f32 = 1.0 / 60.0;
const TRAIL_LEN: usize = 8;

/// The dot's state from frame to frame (see the module docs). The client steps it with
/// each frame's motion ([`Trackpad::frame`]); the module draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct Trackpad {
    /// The push the motion gave, decaying: in counts.
    push: [f32; 2],
    /// Where the dot was lately, oldest first: `trail[..len]`.
    trail: [[f32; 2]; TRAIL_LEN],
    len: usize,
    /// Since the trail last took a place.
    since: f32,
    /// The pad's width over its height: a count of motion moves the dot as far across as
    /// down, so a wide pad gives the side to side turns (most of them) the more room.
    aspect: f32,
}

impl Default for Trackpad {
    fn default() -> Trackpad {
        Trackpad::new()
    }
}

/// Where a push puts the dot: as far as `tanh` of its length lets it.
fn soft_limit(push: [f32; 2]) -> [f32; 2] {
    let r = push[0].hypot(push[1]);
    if !(r > 0.0 && r.is_finite()) {
        return [0.0, 0.0];
    }
    let k = (r / REACH).tanh() / r;
    [push[0] * k, push[1] * k]
}

impl Trackpad {
    pub const fn new() -> Trackpad {
        Trackpad {
            push: [0.0; 2],
            trail: [[0.0; 2]; TRAIL_LEN],
            len: 0,
            since: 0.0,
            aspect: 1.0,
        }
    }

    /// One frame, `dt` seconds after the last: `motion` is the frame's mouse motion
    /// (SDL's `xrel`, `yrel` summed, as the camera has it), and the push decays at
    /// `rate` a second: `exp(-rate * dt)` of it is left, so the drift is the same at
    /// any frame rate.
    pub fn step(&mut self, motion: [f64; 2], dt: f32, rate: f32) {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let left = (-rate * dt).exp();
        for (p, m) in self.push.iter_mut().zip(motion) {
            let m = m as f32;
            *p = *p * left + if m.is_finite() { m } else { 0.0 };
        }
        self.since += dt;
        if self.since >= TRAIL_STEP {
            self.since -= TRAIL_STEP;
            // A slow frame takes one place, not a backlog of them.
            if self.since >= TRAIL_STEP {
                self.since = 0.0;
            }
            if self.len == TRAIL_LEN {
                self.trail.copy_within(1.., 0);
                self.len -= 1;
            }
            self.trail[self.len] = self.dot();
            self.len += 1;
        }
    }

    /// A frame as the profile has Mouse Movement: stepped while it is on, else back in
    /// the middle with no trail (it costs nothing while off).
    pub fn frame(&mut self, profile: &Profile, motion: [f64; 2], dt: f32) {
        let Some(i) = by_id(MouseMovement.id()) else {
            return;
        };
        let state = profile.state(i);
        if !state.enabled {
            if self.len != 0 || self.push != [0.0; 2] {
                *self = Trackpad::new();
            }
            return;
        }
        let rate = RATES[state.values.get(MOUSE_RETURN).copied().unwrap_or(1).min(2)];
        self.aspect = aspect(state.values.get(MOUSE_SHAPE).copied().unwrap_or(0));
        let gain = sensitivity(
            state
                .values
                .get(MOUSE_SENSITIVITY)
                .copied()
                .unwrap_or(SENSITIVITY_DEFAULT),
        );
        self.step(motion.map(|m| m * f64::from(gain)), dt, rate);
    }

    /// Where the dot is: -1 to 1 across and down from the middle, never at the edge (of
    /// a pad [`Trackpad::aspect`] times as wide as high).
    pub fn dot(&self) -> [f32; 2] {
        soft_limit([self.push[0], self.push[1] * self.aspect])
    }

    /// Where it was lately, oldest first.
    pub fn trail(&self) -> &[[f32; 2]] {
        &self.trail[..self.len]
    }
}

/// What the editor shows out of a world: the dot thrown up and to the right.
static PREVIEW: Trackpad = Trackpad {
    // (The push puts the dot at the trail's newest place: 0.8 of `REACH` across.)
    push: [192.0, -96.0],
    trail: [
        [-0.05, 0.02],
        [0.0, 0.0],
        [0.1, -0.04],
        [0.22, -0.1],
        [0.36, -0.17],
        [0.48, -0.23],
        [0.56, -0.27],
        [0.6, -0.29],
    ],
    len: TRAIL_LEN,
    since: 0.0,
    aspect: 1.0,
};

#[derive(Debug)]
pub(crate) struct MouseMovement;

/// Its settings, in order.
const MOUSE_SIZE: usize = 0;
const MOUSE_DOT: usize = 1;
const MOUSE_RETURN: usize = 2;
const MOUSE_SENSITIVITY: usize = 3;
const MOUSE_TRAIL: usize = 4;
const MOUSE_SHAPE: usize = 5;
const MOUSE_POINTER: usize = 6;
const MOUSE_POINTER_SIZE: usize = 7;

/// The Sensitivity setting: how far the dot goes for the same motion, 25% to 400% of
/// [`REACH`]'s; 100% by default.
const SENSITIVITY: Kind = Kind::Slider {
    min: 25,
    max: 400,
    step: 5,
    suffix: "%",
};
const SENSITIVITY_DEFAULT: usize = (100 - 25) / 5;

/// What the motion is multiplied by for the Sensitivity setting's value.
fn sensitivity(value: usize) -> f32 {
    match SENSITIVITY {
        Kind::Slider { min, max, step, .. } => {
            (min + value.min(1000) as i32 * step).clamp(min, max) as f32 / 100.0
        }
        _ => 1.0,
    }
}

/// The Pointer Size setting: whole units from 2 to 10.
const POINTER_SIZE: Kind = Kind::Slider {
    min: 2,
    max: 10,
    step: 1,
    suffix: "",
};

/// The pointer's size in units for the Pointer Size setting's value.
fn pointer_size(value: usize) -> f32 {
    match POINTER_SIZE {
        Kind::Slider { min, max, step, .. } => {
            (min + value.min(64) as i32 * step).clamp(min, max) as f32
        }
        _ => DOT,
    }
}

/// The pointer's shape.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pointer {
    Square,
    Circle,
}

/// The pad's width over its height for each Shape: wide, square.
fn aspect(shape: usize) -> f32 {
    if shape == 0 { 2.0 } else { 1.0 }
}

/// The pointer's size (the Pointer Size setting's default), the room it keeps from the
/// edge, and how wide the streak's sides and a round pointer's edge fade out (so they
/// are not jagged).
const DOT: f32 = 4.0;
const INSET: f32 = 2.0;
const FEATHER: f32 = 0.75;
/// A round pointer in pieces.
const ROUND: usize = 16;
/// The streak's path runs smoothly through the trail's places, each span between two in
/// `SUB` straight pieces.
const SUB: usize = 4;
/// How near the path's points are kept to each other: a fifth of a pixel at the
/// largest GUI scale.
const MERGE: f32 = 0.05;
const PATH: usize = TRAIL_LEN * SUB + 1;
/// `v` at length 1, if it has a length.
fn unit(v: [f32; 2]) -> Option<[f32; 2]> {
    let r = v[0].hypot(v[1]);
    (r > 1e-4).then(|| [v[0] / r, v[1] / r])
}

/// The Catmull-Rom curve through `b` (at 0) and `c` (at 1), `a` before and `d` after,
/// its pull at each end no longer than the span: a short span between long ones (the
/// newest place and the dot, often all but in one spot) would otherwise overshoot
/// into a hook that folds back over itself.
fn curve(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2], s: f32) -> [f32; 2] {
    let span = (c[0] - b[0]).hypot(c[1] - b[1]);
    let pull = |from: [f32; 2], to: [f32; 2]| {
        let m = [0.5 * (to[0] - from[0]), 0.5 * (to[1] - from[1])];
        let k = span / m[0].hypot(m[1]).max(span).max(f32::MIN_POSITIVE);
        [m[0] * k, m[1] * k]
    };
    let (mb, mc) = (pull(a, c), pull(b, d));
    let (s2, s3) = (s * s, s * s * s);
    let (h00, h10, h01, h11) = (
        2.0 * s3 - 3.0 * s2 + 1.0,
        s3 - 2.0 * s2 + s,
        -2.0 * s3 + 3.0 * s2,
        s3 - s2,
    );
    std::array::from_fn(|i| h00 * b[i] + h10 * mb[i] + h01 * c[i] + h11 * mc[i])
}

/// The streak from the oldest of `places` to the newest (the head's), as a smooth path:
/// its points and how far along it each is from the tail (0) to the head (1), as `ends`
/// has the places, and how many there are. Points nearer than [`MERGE`] make one (the
/// way from one to the other is no steady way for the streak to face).
fn streak_path(places: &[[f32; 2]], ends: &[f32]) -> ([[f32; 2]; PATH], [f32; PATH], usize) {
    let (mut at, mut along, mut n) = ([[0.0; 2]; PATH], [0.0; PATH], 0);
    let last = places.len().saturating_sub(1);
    let place = |i: isize| places[i.clamp(0, last as isize) as usize];
    let mut push = |p: [f32; 2], k: f32| {
        if n == 0 || (p[0] - at[n - 1][0]).hypot(p[1] - at[n - 1][1]) >= MERGE {
            at[n] = p;
            along[n] = k;
            n += 1;
        } else {
            // (The newest of the points in that spot stands for them.)
            at[n - 1] = p;
            along[n - 1] = k;
        }
    };
    if last == 0 {
        if let Some(&p) = places.first() {
            push(p, 1.0);
        }
        return (at, along, n);
    }
    for span in 0..last as isize {
        let [a, b, c, d] = [span - 1, span, span + 1, span + 2].map(place);
        for s in 0..SUB {
            let s = s as f32 / SUB as f32;
            let (from, to) = (ends[span as usize], ends[span as usize + 1]);
            push(curve(a, b, c, d, s), from + (to - from) * s);
        }
    }
    push(places[last], 1.0);
    (at, along, n)
}

/// An alpha byte, `k` of the full one.
fn byte(k: f32) -> u8 {
    (255.0 * k.clamp(0.0, 1.0)).round() as u8
}

/// The streak behind the pointer (`size` across, `pointer` shaped): as wide as the
/// pointer across the way it last went where it meets it (under it, from its middle)
/// and narrowing to a point at the tail, fading as it goes, its sides fading out over
/// [`FEATHER`]. `ends`: how far along it each of `places` is (see [`streak_path`]).
fn streak(
    p: &mut Painter<'_>,
    places: &[[f32; 2]],
    ends: &[f32],
    (pointer, size): (Pointer, f32),
    colour: u32,
) {
    let (at, along, n) = streak_path(places, ends);
    if n < 2 {
        return;
    }
    // Across the path at each point, and the streak's half width and alpha there.
    let across = |i: usize| {
        let (a, b) = (at[i.saturating_sub(1)], at[(i + 1).min(n - 1)]);
        let [x, y] = unit([b[0] - a[0], b[1] - a[1]]).unwrap_or([1.0, 0.0]);
        [-y, x]
    };
    // Half the pointer's width across its last way: from side to side through its
    // middle, so the streak's end is all under it.
    let [nx, ny] = across(n - 1);
    let half = match pointer {
        Pointer::Square => 0.5 * size / nx.abs().max(ny.abs()).max(0.5),
        Pointer::Circle => 0.5 * size,
    };
    let side = |i: usize| {
        let w = half * along[i].powf(0.6);
        let f = FEATHER.min(w);
        (w, w - f, byte(along[i].powf(1.2)))
    };
    // How far the streak may reach to each side (across, then the other way) of each
    // point: on the inside of a turn, less than the turn's radius, or its pieces there
    // would fold back over each other and the colour be blended twice where they lie
    // (a brighter spot). Each point keeps its neighbours' limits too, as its corners
    // are theirs.
    let mut turn = [[f32::INFINITY; 2]; PATH];
    for i in 1..n - 1 {
        let (a, b, c) = (at[i - 1], at[i], at[i + 1]);
        let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
        let (cross, dot) = (u[0] * v[1] - u[1] * v[0], u[0] * v[0] + u[1] * v[1]);
        let angle = cross.atan2(dot).abs();
        if angle > 1e-6 {
            let radius = 0.5 * (u[0].hypot(u[1]) + v[0].hypot(v[1])) / angle;
            // Turning towards `across` puts that side inside.
            turn[i][usize::from(cross < 0.0)] = 0.9 * radius;
        }
    }
    let reach: [[f32; 2]; PATH] = std::array::from_fn(|i| {
        let near = [i.saturating_sub(1), i, (i + 1).min(n - 1)];
        [0, 1].map(|side| {
            near.iter()
                .map(|&k| turn[k][side])
                .fold(f32::INFINITY, f32::min)
        })
    });
    let off = |i: usize, d: f32| {
        let [nx, ny] = across(i);
        [at[i][0] + nx * d, at[i][1] + ny * d]
    };
    // A side's reach and solid part at a point: within its limit, the fading edge
    // narrowed with it (so a limited side stays soft rather than ending hard).
    let limited = |i: usize, s: usize, (w, c, _): (f32, f32, u8)| {
        let lw = w.min(reach[i][s]);
        (lw, if w > 0.0 { c * lw / w } else { 0.0 })
    };
    for i in 0..n - 1 {
        let j = i + 1;
        let (si, sj) = (side(i), side(j));
        let (ai, aj) = (si.2, sj.2);
        let ((wi, ci), (wj, cj)) = (limited(i, 0, si), limited(j, 0, sj));
        let ((vi, di), (vj, dj)) = (limited(i, 1, si), limited(j, 1, sj));
        p.shape(
            [off(i, wi), off(i, ci), off(j, wj), off(j, cj)],
            colour,
            [0, ai, 0, aj],
        );
        if ci > 0.0 || cj > 0.0 || di > 0.0 || dj > 0.0 {
            p.shape(
                [off(i, ci), off(i, -di), off(j, cj), off(j, -dj)],
                colour,
                [ai, ai, aj, aj],
            );
        }
        p.shape(
            [off(i, -di), off(i, -vi), off(j, -dj), off(j, -vj)],
            colour,
            [ai, 0, aj, 0],
        );
    }
}

/// A round pointer `size` across at `centre`, its edge fading out over [`FEATHER`] (or
/// half its radius, if that is less).
fn round(p: &mut Painter<'_>, centre: [f32; 2], size: f32, colour: u32) {
    let r = 0.5 * size;
    let core = r - FEATHER.min(0.5 * r);
    let point = |k: usize, r: f32| {
        let a = std::f32::consts::TAU * k as f32 / ROUND as f32;
        [centre[0] + r * a.cos(), centre[1] + r * a.sin()]
    };
    for k in 0..ROUND {
        p.shape(
            [centre, centre, point(k, core), point(k + 1, core)],
            colour,
            [0xFF; 4],
        );
        p.shape(
            [
                point(k, core),
                point(k + 1, core),
                point(k, r),
                point(k + 1, r),
            ],
            colour,
            [0xFF, 0xFF, 0, 0],
        );
    }
}

impl HudModule for MouseMovement {
    fn id(&self) -> &'static str {
        "mouse_movement"
    }
    fn category(&self) -> Category {
        Category::Input
    }
    fn symbol(&self) -> Symbol {
        Symbol::Trackpad
    }
    fn name(&self) -> &'static str {
        "Mouse Movement"
    }
    fn about(&self) -> &'static str {
        "A dot on a pad that moves as your mouse does"
    }
    fn default_placement(&self) -> Placement {
        // Over the keystrokes' default place, at their right edge.
        Placement::new(Anchor::BottomRight, -4.0, -74.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 9] = [
            SettingDef {
                // 58 units: as wide as the keystrokes.
                default: 13,
                ..SettingDef {
                    key: "size",
                    label: "Pad Width",
                    detail: "",
                    kind: Kind::Slider {
                        min: 32,
                        max: 96,
                        step: 2,
                        suffix: "",
                    },
                    default: 0,
                }
            },
            SettingDef::colour("dot_color", "Dot Colour", "", 0xFFFF_A05A),
            SettingDef {
                default: 1,
                ..SettingDef::choice(
                    "return",
                    "Return Speed",
                    "How fast the dot comes back to the middle",
                    &[("slow", "Slow"), ("normal", "Normal"), ("fast", "Fast")],
                )
            },
            SettingDef {
                key: "sensitivity",
                label: "Sensitivity",
                detail: "How far the dot moves for the same turn",
                kind: SENSITIVITY,
                default: SENSITIVITY_DEFAULT,
            },
            SettingDef::switch("trail", "Trail", "Where the dot was a moment ago", true),
            SettingDef::choice(
                "shape",
                "Shape",
                "Wide: half as high, for the side to side turns most are",
                &[("wide", "Wide"), ("square", "Square")],
            ),
            SettingDef::choice(
                "pointer",
                "Pointer",
                "The dot's shape",
                &[("square", "Square"), ("circle", "Circle")],
            ),
            SettingDef {
                // 4 units.
                default: 2,
                ..SettingDef {
                    key: "pointer_size",
                    label: "Pointer Size",
                    detail: "",
                    kind: POINTER_SIZE,
                    default: 0,
                }
            },
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let pad = cx.trackpad.or(cx.preview.then_some(&PREVIEW))?;
        let value = |i: usize| values.get(i).copied();
        let w = 32.0 + 2.0 * value(MOUSE_SIZE).unwrap_or(13).min(32) as f32;
        // (An even number of units high, so its middle is on a whole unit as the
        // width's is.)
        let h = 2.0 * (0.5 * w / aspect(value(MOUSE_SHAPE).unwrap_or(0))).round();
        let colour = value(MOUSE_DOT).map_or(0xFFFF_A05A, |c| c as u32);
        p.ground(0.0, 0.0, w, h);
        let mid = [0.5 * w, 0.5 * h];
        let pointer = match value(MOUSE_POINTER).unwrap_or(0) {
            0 => Pointer::Square,
            _ => Pointer::Circle,
        };
        let size = pointer_size(value(MOUSE_POINTER_SIZE).unwrap_or(2));
        let reach = mid.map(|m| (m - 0.5 * size - INSET).max(0.0));
        let local = |at: [f32; 2]| [0, 1].map(|i| mid[i] + at[i].clamp(-1.0, 1.0) * reach[i]);
        let dot = local(pad.dot());
        if value(MOUSE_TRAIL).unwrap_or(1) != 0 {
            // The trail's places, then the dot's own: the streak ends at the head. How
            // far along each is goes by its age, which grows with every frame (so the
            // streak fades smoothly, not a place at a time): the oldest is always at 0,
            // and the next has come to 0 when the oldest goes.
            let (mut places, mut ends) = ([[0.0; 2]; TRAIL_LEN + 1], [1.0; TRAIL_LEN + 1]);
            let trail = pad.trail();
            let span = (TRAIL_LEN - 1) as f32 * TRAIL_STEP;
            for (i, &at) in trail.iter().enumerate() {
                places[i] = local(at);
                let age = (trail.len() - 1 - i) as f32 * TRAIL_STEP + pad.since;
                ends[i] = (1.0 - age / span).clamp(0.0, 1.0);
            }
            places[trail.len()] = dot;
            let n = trail.len() + 1;
            streak(p, &places[..n], &ends[..n], (pointer, size), colour);
        }
        // The pointer over the streak's end.
        match pointer {
            Pointer::Square => {
                p.fill(dot[0] - 0.5 * size, dot[1] - 0.5 * size, size, size, colour);
            }
            Pointer::Circle => round(p, dot, size, colour),
        }
        Some([w, h])
    }
}

/// The module's place in [`crate::MODULES`], for tests.
#[cfg(test)]
fn index() -> usize {
    by_id("mouse_movement").unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::GROUND;
    use crate::module::tests::Sixes;
    use crate::module::{KeyNames, MODULES};
    use ruthenium_ui::Quad;
    use ruthenium_ui::hud::HudExtras;

    /// The quads drawn, and the size.
    fn drawn(cx: &HudCtx<'_>, values: &[usize]) -> (Option<[f32; 2]>, Vec<Quad>) {
        let mut out = HudExtras::new();
        let size = MODULES[index()].draw(
            cx,
            values,
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        (size, out.quads().to_vec())
    }

    /// A shape's corners' alphas.
    fn alphas(q: &Quad) -> [u8; 4] {
        q.shape_alpha().to_le_bytes()
    }

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
    }

    fn defaults() -> Vec<usize> {
        MouseMovement.settings().iter().map(|s| s.default).collect()
    }

    #[test]
    fn the_dot_follows_the_motion_and_drifts_back_at_any_frame_rate() {
        let mut pad = Trackpad::new();
        assert_eq!(pad.dot(), [0.0, 0.0]);
        // Right and down, as the mouse went (y grows downwards, as SDL's).
        pad.step([60.0, 30.0], 0.0, 6.0);
        let d = pad.dot();
        assert!(
            d[0] > 0.0 && d[1] > 0.0 && (d[0] - 2.0 * d[1]).abs() < 1e-6,
            "{d:?}"
        );
        assert!((d[0].hypot(d[1]) - (60f32.hypot(30.0) / REACH).tanh()).abs() < 1e-6);
        // Resting for half a second at 30 and at 240 frames a second leaves it in the
        // same place: exp(-3) of the push.
        let (mut slow, mut fast) = (pad.clone(), pad.clone());
        for _ in 0..15 {
            slow.step([0.0, 0.0], 1.0 / 30.0, 6.0);
        }
        for _ in 0..120 {
            fast.step([0.0, 0.0], 1.0 / 240.0, 6.0);
        }
        let expected = soft_limit([60.0 * (-3f32).exp(), 30.0 * (-3f32).exp()]);
        for got in [slow.dot(), fast.dot()] {
            assert!((got[0] - expected[0]).abs() < 1e-4, "{got:?} {expected:?}");
            assert!((got[1] - expected[1]).abs() < 1e-4, "{got:?} {expected:?}");
        }
        // A faster return brings it back sooner.
        let mut quick = pad.clone();
        quick.step([0.0, 0.0], 0.5, 12.0);
        assert!(quick.dot()[0] < slow.dot()[0]);
    }

    #[test]
    fn on_a_wide_pad_a_count_moves_the_dot_as_far_across_as_down() {
        let mut profile = Profile::default();
        profile.state_mut(index()).enabled = true;
        let (mut across, mut down) = (Trackpad::new(), Trackpad::new());
        across.frame(&profile, [1.0, 0.0], 0.0);
        down.frame(&profile, [0.0, 1.0], 0.0);
        // The pad is twice as wide as high, so the dot goes half as far of its height
        // across as of its height down: the same in units.
        let (x, y) = (across.dot()[0], down.dot()[1]);
        // (As near as `tanh` is to straight so near the middle.)
        assert!((2.0 * x - y).abs() < 1e-3 * y, "{x} {y}");
        // Square: the same share both ways.
        profile.state_mut(index()).values[MOUSE_SHAPE] = 1;
        let (mut across, mut down) = (Trackpad::new(), Trackpad::new());
        across.frame(&profile, [10.0, 0.0], 0.0);
        down.frame(&profile, [0.0, 10.0], 0.0);
        assert_eq!(across.dot()[0], down.dot()[1]);
    }

    #[test]
    fn a_flick_throws_the_dot_near_the_edge_but_never_past_it() {
        let mut pad = Trackpad::new();
        let mut last = 0.0;
        // Ever larger pushes go ever further, more slowly the further out.
        let mut gains = Vec::new();
        for k in [1.0 / 3.0, 1.0, 8.0 / 3.0, 40.0 / 3.0, 1e5] {
            let push = k * REACH;
            pad.push = [push, 0.0];
            let x = pad.dot()[0];
            // (At the very edge only once `tanh` rounds to 1.)
            assert!(x > last || (x == 1.0 && k >= 40.0 / 3.0), "{push}: {x}");
            assert!(x <= 1.0, "{push}: {x}");
            gains.push(x - last);
            last = x;
        }
        assert!(last > 0.999, "{last}");
        assert!(gains[2] < gains[1], "{gains:?}");
        // Diagonally too: the dot stays within the circle the pad holds.
        let mut pad = Trackpad::new();
        pad.step([-1e6, -1e6], 0.0, 6.0);
        let d = pad.dot();
        assert!(
            d[0].hypot(d[1]) <= 1.0 + 1e-6 && d[0] < -0.5 && d[1] < -0.5,
            "{d:?}"
        );
        // What a broken frame says is not taken.
        pad.step([f64::NAN, f64::INFINITY], f32::NAN, 6.0);
        assert!(pad.dot().iter().all(|v| v.is_finite()));
    }

    #[test]
    fn the_trail_keeps_the_dots_recent_places_by_time() {
        let mut pad = Trackpad::new();
        // At 240 frames a second a place is taken every fourth frame.
        for i in 0..8 {
            pad.step([10.0, 0.0], 1.0 / 240.0, 6.0);
            assert_eq!(pad.trail().len(), (i + 1) / 4, "frame {i}");
        }
        // It keeps the last eight, oldest first.
        for _ in 0..100 {
            pad.step([10.0, 0.0], 1.0 / 60.0, 6.0);
        }
        let trail = pad.trail();
        assert_eq!(trail.len(), TRAIL_LEN);
        assert_eq!(trail[TRAIL_LEN - 1], pad.dot());
        // A slow frame takes one place, not a backlog.
        let before = pad.clone();
        pad.step([0.0, 0.0], 1.0, 6.0);
        assert_eq!(pad.trail()[..TRAIL_LEN - 1], before.trail()[1..]);
        let after = pad.clone();
        pad.step([0.0, 0.0], 1.0 / 240.0, 6.0);
        assert_eq!(pad.trail(), after.trail(), "the next frame takes none");
    }

    #[test]
    fn the_profile_says_whether_and_how_the_pad_moves() {
        let mut profile = Profile::default();
        let mut pad = Trackpad::new();
        // Off: nothing moves, and what moved is forgotten.
        pad.frame(&profile, [80.0, 0.0], 0.1);
        assert_eq!(pad, Trackpad::new());
        profile.state_mut(index()).enabled = true;
        pad.frame(&profile, [80.0, 0.0], 0.1);
        assert!(pad.dot()[0] > 0.0);
        // The return speed is the setting's: Fast leaves less of the push.
        let mut fast = pad.clone();
        let mut fast_profile = profile.clone();
        fast_profile.state_mut(index()).values[MOUSE_RETURN] = 2;
        fast.frame(&fast_profile, [0.0, 0.0], 0.2);
        pad.frame(&profile, [0.0, 0.0], 0.2);
        assert!(fast.dot()[0] < pad.dot()[0]);
        // The sensitivity is the setting's: 100% by default, at 200% a count of motion
        // goes as far as two at 100%.
        let mut once = Trackpad::new();
        once.frame(&profile, [20.0, 0.0], 0.0);
        let mut plain = Trackpad::new();
        plain.step([20.0, 0.0], 0.0, 6.0);
        assert_eq!(once.dot(), plain.dot());
        let mut doubled = profile.clone();
        doubled.state_mut(index()).values[MOUSE_SENSITIVITY] = (200 - 25) / 5;
        let (mut twice, mut double) = (Trackpad::new(), Trackpad::new());
        twice.frame(&doubled, [20.0, 0.0], 0.0);
        double.frame(&profile, [40.0, 0.0], 0.0);
        assert_eq!(twice.dot(), double.dot());
        assert!(twice.dot()[0] > once.dot()[0]);
        assert_eq!([0, 15, 75, 999].map(sensitivity), [0.25, 1.0, 4.0, 4.0]);
        profile.state_mut(index()).enabled = false;
        pad.frame(&profile, [0.0, 0.0], 0.0);
        assert_eq!(pad, Trackpad::new());
        // Its settings come back from the file as they were.
        let mut p = Profile::default();
        let s = p.state_mut(index());
        s.enabled = true;
        s.values = vec![20, 0x80CF_2846, 0, 35, 0, 1, 1, 6, 1];
        let text = p.to_toml();
        assert!(
            text.contains(
                "[hud.mouse_movement]\nenabled = true\nplace = { anchor = \"bottom_right\", offset = [-4.0, -74.0], scale = 1.0 }\nsize = 72\ndot_color = \"#80CF2846\"\nreturn = \"slow\"\nsensitivity = 200\ntrail = false\nshape = \"square\"\npointer = \"circle\"\npointer_size = 8\n"
            ),
            "{text}"
        );
        assert_eq!(Profile::parse(&text), Ok(p));
    }

    #[test]
    fn the_pad_shows_the_dot_where_the_motion_put_it() {
        let names = KeyNames::default();
        let mut pad = Trackpad::new();
        pad.step([1e6, 0.0], 0.0, 6.0);
        let cx = HudCtx {
            trackpad: Some(&pad),
            ..HudCtx::empty(&names)
        };
        let values = defaults();
        let (size, quads) = drawn(&cx, &values);
        // 58 units wide and 30 high on the ground, nothing in the middle, no trail yet:
        // the dot, a square, as far right as the pad lets it, in the middle down.
        assert_eq!(size, Some([58.0, 30.0]));
        assert_eq!(quads.len(), 2);
        assert_eq!(quads[0].rect, [0.0, 0.0, 58.0, 30.0]);
        assert_eq!((quads[0].color, quads[0].is_shape()), (GROUND, false));
        let dot = quads[1];
        assert_eq!((dot.color, dot.is_shape()), (0xFFFF_A05A, false));
        let [x0, y0, x1, y1] = dot.rect;
        let right = 58.0 - INSET;
        assert!((x1 - right).abs() < 0.01 && x1 <= right);
        assert_eq!((y0, x1 - x0, y1 - y0), (13.0, DOT, DOT));

        // A larger pad, another colour, with the trail: a streak from the oldest place
        // to the dot, under it.
        let mut pad = Trackpad::new();
        for _ in 0..TRAIL_LEN {
            pad.step([16.0, -6.0], TRAIL_STEP, 6.0);
        }
        assert_eq!(pad.trail().len(), TRAIL_LEN);
        let cx = HudCtx {
            trackpad: Some(&pad),
            ..HudCtx::empty(&names)
        };
        let (size, quads) = drawn(&cx, &[32, 0xFF55_FF55, 1, 15, 1, 0, 0, 2]);
        assert_eq!(size, Some([96.0, 48.0]));
        // Square, as it was.
        assert_eq!(
            drawn(&cx, &[32, 0xFF55_FF55, 1, 15, 1, 1, 0, 2]).0,
            Some([96.0, 96.0])
        );
        assert!(
            quads
                .iter()
                .all(|q| q.color == GROUND || q.color == 0xFF55_FF55)
        );
        let (streak, head) = (&quads[1..quads.len() - 1], quads[quads.len() - 1]);
        assert!(streak.iter().all(Quad::is_shape) && !head.is_shape());
        assert!(streak.len() >= 3 * 2, "{}", streak.len());
        // Its left side, piece by piece: each begins where the last ended, so the
        // streak is one, not a row of dots.
        let left: Vec<&Quad> = streak
            .iter()
            .filter(|q| {
                let a = alphas(q);
                a[0] == 0 && a[2] == 0 && a[3] > 0
            })
            .collect();
        assert!(left.len() >= 2, "{}", left.len());
        for pair in left.windows(2) {
            let ([_, _, a2, a3], [b0, b1, _, _]) = (pair[0].corners(), pair[1].corners());
            assert!(near(a2, b0) && near(a3, b1), "{pair:?}");
        }
        // A point at the tail, fully faded; whole at the head.
        let [t0, t1, ..] = left[0].corners();
        assert!(near(t0, t1));
        let mid = [48.0, 24.0];
        let reach = mid.map(|m| m - 0.5 * DOT - INSET);
        let oldest = pad.trail()[0];
        assert!(near(
            t0,
            [mid[0] + oldest[0] * reach[0], mid[1] + oldest[1] * reach[1]]
        ));
        assert_eq!(alphas(left[0])[1], 0);
        let last = left.last().unwrap();
        assert_eq!(alphas(last)[3], 0xFF);
        // Fainter the older, and narrower.
        let widths: Vec<f32> = left
            .iter()
            .map(|q| {
                let [_, _, a, b] = q.corners();
                (a[0] - b[0]).hypot(a[1] - b[1])
            })
            .collect();
        assert!(widths.windows(2).all(|w| w[0] <= w[1] + 1e-4), "{widths:?}");
        let along: Vec<u8> = left.iter().map(|q| alphas(q)[3]).collect();
        assert!(along.windows(2).all(|a| a[0] <= a[1]), "{along:?}");
        // It meets the dot as wide as the dot, its end on the square's edge.
        let [x0, y0, x1, y1] = head.rect;
        let centre = [0.5 * (x0 + x1), 0.5 * (y0 + y1)];
        let edge = last.corners()[2];
        let out = (edge[0] - centre[0]).abs().max((edge[1] - centre[1]).abs());
        assert!((out - 0.5 * DOT).abs() < 1e-3, "{out}");
        // As time goes by between places, the tail fades a little every frame.
        let tail = |pad: &Trackpad| {
            let cx = HudCtx {
                trackpad: Some(pad),
                ..HudCtx::empty(&names)
            };
            // The alpha of all the streak's corners, summed.
            let quads = drawn(&cx, &[32, 0xFF55_FF55, 1, 15, 1, 0, 0, 2]).1;
            let streak = &quads[1..quads.len() - 1];
            streak.iter().flat_map(alphas).map(u32::from).sum::<u32>()
        };
        let mut later = pad.clone();
        // (No return either: only the time moves on, not the dot.)
        later.step([0.0, 0.0], 0.25 * TRAIL_STEP, 0.0);
        assert_eq!((later.trail(), later.dot()), (pad.trail(), pad.dot()));
        assert!(tail(&later) < tail(&pad), "{} {}", tail(&later), tail(&pad));
        // Without the trail: the square alone.
        assert_eq!(drawn(&cx, &[32, 0xFF55_FF55, 1, 15, 0, 0, 0, 2]).1.len(), 2);
        // Out of a world nothing, but in the editor, its streak and all.
        let away = HudCtx::empty(&names);
        assert_eq!(drawn(&away, &values).0, None);
        let editing = HudCtx {
            preview: true,
            ..away
        };
        assert!(drawn(&editing, &values).1.len() > 2 + 2 * (PATH / 2));
    }

    #[test]
    fn the_pointer_is_a_square_or_a_round_of_its_size() {
        let names = KeyNames::default();
        let mut pad = Trackpad::new();
        pad.step([1e6, 0.0], 0.0, 6.0);
        let cx = HudCtx {
            trackpad: Some(&pad),
            ..HudCtx::empty(&names)
        };
        let right = 58.0 - INSET;
        // A larger square: 8 units, still as far right as the pad lets it.
        let (_, quads) = drawn(&cx, &[13, 0xFFFF_A05A, 1, 15, 1, 0, 0, 6]);
        assert_eq!(quads.len(), 2);
        let [x0, y0, x1, y1] = quads[1].rect;
        assert_eq!((x1 - x0, y1 - y0), (8.0, 8.0));
        assert!((x1 - right).abs() < 0.01);
        // A round: 8 units across, solid inside, its edge fading out.
        let (_, quads) = drawn(&cx, &[13, 0xFFFF_A05A, 1, 15, 1, 0, 1, 6]);
        assert_eq!(quads.len(), 1 + 2 * ROUND);
        let dot = &quads[1..];
        assert!(dot.iter().all(|q| q.is_shape() && q.color == 0xFFFF_A05A));
        assert!(dot.iter().all(|q| {
            let a = alphas(q);
            a == [0xFF; 4] || a == [0xFF, 0xFF, 0, 0]
        }));
        let corners: Vec<[f32; 2]> = dot.iter().flat_map(|q| q.corners()).collect();
        let max = |axis: usize| corners.iter().map(|c| c[axis]).fold(f32::MIN, f32::max);
        let min = |axis: usize| corners.iter().map(|c| c[axis]).fold(f32::MAX, f32::min);
        assert!((max(0) - right).abs() < 0.01 && max(0) <= right + 1e-4);
        assert!((max(0) - min(0) - 8.0).abs() < 1e-3);
        assert!((max(1) + min(1) - 30.0).abs() < 1e-3);
        // With a streak, which meets it as wide as it is, under it.
        let mut pad = Trackpad::new();
        for _ in 0..TRAIL_LEN {
            pad.step([16.0, -6.0], TRAIL_STEP, 6.0);
        }
        let cx = HudCtx {
            trackpad: Some(&pad),
            ..HudCtx::empty(&names)
        };
        let (_, quads) = drawn(&cx, &[32, 0xFFFF_A05A, 1, 15, 1, 0, 1, 6]);
        let (streak, head) = quads[1..].split_at(quads.len() - 1 - 2 * ROUND);
        let centre = head[0].corners()[0];
        let last = streak
            .iter()
            .rfind(|q| {
                let a = alphas(q);
                a[0] == 0 && a[2] == 0 && a[3] > 0
            })
            .unwrap();
        let edge = last.corners()[2];
        assert!(((edge[0] - centre[0]).hypot(edge[1] - centre[1]) - 4.0).abs() < 1e-3);
        // Sizes out of range are kept to it.
        assert_eq!([0, 2, 8, 99].map(pointer_size), [2.0, 4.0, 10.0, 10.0]);
    }

    /// A pad whose trail is `places` (oldest first) and whose dot is at the last.
    fn pad_through(places: &[[f32; 2]]) -> Trackpad {
        let mut pad = Trackpad::new();
        for (to, &at) in pad.trail.iter_mut().zip(places) {
            *to = at;
        }
        pad.len = places.len();
        let [x, y] = places[places.len() - 1];
        let r = x.hypot(y);
        let k = if r > 0.0 { r.atanh() * REACH / r } else { 0.0 };
        pad.push = [x * k, y * k];
        pad
    }

    #[test]
    fn a_sharp_turn_does_not_fold_the_streak_over_itself() {
        let names = KeyNames::default();
        // Right, then sharply back: a turn far tighter than the streak is wide.
        let pad = pad_through(&[
            [-0.6, 0.0],
            [-0.3, 0.0],
            [0.0, 0.0],
            [0.3, 0.0],
            [0.45, 0.06],
            [0.3, 0.12],
            [0.0, 0.14],
            [-0.3, 0.14],
        ]);
        let cx = HudCtx {
            trackpad: Some(&pad),
            ..HudCtx::empty(&names)
        };
        for pointer in [0, 1] {
            let (_, quads) = drawn(&cx, &[32, 0xFFFF_A05A, 1, 15, 1, 0, pointer, 8]);
            // (The pointer last: a square, or a round's pieces.)
            let head = if pointer == 1 { 2 * ROUND } else { 1 };
            let streak = &quads[1..quads.len() - head];
            // Each of its triangles faces the way an unfolded piece's do (or is a
            // line): one facing the other way lies over its neighbours, and where
            // they overlap the colour is blended twice, brighter than the rest.
            let mut folded = Vec::new();
            for q in streak {
                assert!(q.is_shape());
                let [a, b, c, d] = q.corners();
                for [p, s, u] in [[a, b, c], [c, b, d]] {
                    let area = (s[0] - p[0]) * (u[1] - p[1]) - (s[1] - p[1]) * (u[0] - p[0]);
                    if area < -1e-3 {
                        folded.push(area);
                    }
                }
            }
            assert!(folded.is_empty(), "pointer {pointer}: {folded:?}");
        }
    }
}
