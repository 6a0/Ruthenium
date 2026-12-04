//! Mouse Movement: a pad with a dot for the mouse. The dot is pushed by the mouse's raw
//! motion (the counts the camera turns by, before the sensitivity), drifts back to the
//! middle while the mouse rests, and slows as it nears the pad's edge without ever
//! reaching it, so a slow turn moves it a little and a flick throws it almost to the
//! edge. Only the player's own input: nothing about the world.

use super::GROUND;
use crate::module::{Category, HudCtx, HudModule, Kind, Painter, SettingDef, by_id};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;
use ruthenium_ui::modern::Symbol;

/// Counts of motion (pixels of the mouse's own) that take the dot three quarters of the
/// way to the edge (`tanh(1)`): a quick turn, about a twentieth of a full one at the
/// default sensitivity.
const REACH: f32 = 150.0;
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
        self.step(motion, dt, rate);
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
    push: [120.0, -60.0],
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
const MOUSE_TRAIL: usize = 3;
const MOUSE_SHAPE: usize = 4;

/// The pad's width over its height for each Shape: wide, square.
fn aspect(shape: usize) -> f32 {
    if shape == 0 { 2.0 } else { 1.0 }
}

/// The dot's side, the room it keeps from the edge, and the middle's mark.
const DOT: f32 = 4.0;
const INSET: f32 = 2.0;
const MARK: f32 = 7.0;
const MARK_COLOUR: u32 = 0x40FF_FFFF;

/// `argb` with its alpha times `k`.
fn faded(argb: u32, k: f32) -> u32 {
    let a = ((argb >> 24) as f32 * k.clamp(0.0, 1.0)).round() as u32;
    a << 24 | argb & 0x00FF_FFFF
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
        const SETTINGS: [SettingDef; 5] = [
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
            SettingDef::switch("trail", "Trail", "Where the dot was a moment ago", true),
            SettingDef::choice(
                "shape",
                "Shape",
                "Wide: half as high, for the side to side turns most are",
                &[("wide", "Wide"), ("square", "Square")],
            ),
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
        p.fill(0.0, 0.0, w, h, GROUND);
        // The middle: a small cross.
        let mid = [0.5 * w, 0.5 * h];
        p.fill(mid[0] - 0.5, mid[1] - 0.5 * MARK, 1.0, MARK, MARK_COLOUR);
        p.fill(
            mid[0] - 0.5 * MARK,
            mid[1] - 0.5,
            0.5 * (MARK - 1.0),
            1.0,
            MARK_COLOUR,
        );
        p.fill(
            mid[0] + 0.5,
            mid[1] - 0.5,
            0.5 * (MARK - 1.0),
            1.0,
            MARK_COLOUR,
        );
        let reach = mid.map(|m| m - 0.5 * DOT - INSET);
        let square = |p: &mut Painter<'_>, at: [f32; 2], d: f32, c: u32| {
            p.fill(
                mid[0] + at[0] * reach[0] - 0.5 * d,
                mid[1] + at[1] * reach[1] - 0.5 * d,
                d,
                d,
                c,
            );
        };
        if value(MOUSE_TRAIL).unwrap_or(1) != 0 {
            let trail = pad.trail();
            for (i, &at) in trail.iter().enumerate() {
                // Smaller and fainter the older.
                let k = (i + 1) as f32 / (trail.len() + 1) as f32;
                square(p, at, DOT * (0.4 + 0.5 * k), faded(colour, 0.6 * k));
            }
        }
        square(p, pad.dot(), DOT, colour);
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
    use crate::module::tests::Sixes;
    use crate::module::{KeyNames, MODULES};
    use ruthenium_ui::hud::HudExtras;

    /// Fills as `(x, y, w, h)` and their colours.
    type Fills = Vec<([f32; 4], u32)>;

    fn drawn(cx: &HudCtx<'_>, values: &[usize]) -> (Option<[f32; 2]>, Fills) {
        let mut out = HudExtras::new();
        let size = MODULES[index()].draw(
            cx,
            values,
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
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
        (size, fills)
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
        for push in [50.0, 150.0, 400.0, 2000.0, 1e7] {
            pad.push = [push, 0.0];
            let x = pad.dot()[0];
            // (At the very edge only once `tanh` rounds to 1.)
            assert!(x > last || (x == 1.0 && push >= 2000.0), "{push}: {x}");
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
        profile.state_mut(index()).enabled = false;
        pad.frame(&profile, [0.0, 0.0], 0.0);
        assert_eq!(pad, Trackpad::new());
        // Its settings come back from the file as they were.
        let mut p = Profile::default();
        let s = p.state_mut(index());
        s.enabled = true;
        s.values = vec![20, 0x80CF_2846, 0, 0, 1];
        let text = p.to_toml();
        assert!(
            text.contains(
                "[hud.mouse_movement]\nenabled = true\nplace = { anchor = \"bottom_right\", offset = [-4.0, -74.0], scale = 1.0 }\nsize = 72\ndot_color = \"#80CF2846\"\nreturn = \"slow\"\ntrail = false\nshape = \"square\"\n"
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
        let (size, fills) = drawn(&cx, &values);
        // 58 units wide and 30 high on the ground, the middle's cross in three pieces,
        // no trail yet, the dot last: as far right as the pad lets it, in the middle
        // down.
        assert_eq!(size, Some([58.0, 30.0]));
        assert_eq!(fills.len(), 5);
        assert_eq!(fills[0], ([0.0, 0.0, 58.0, 30.0], GROUND));
        let (rect, colour) = fills[4];
        assert_eq!(colour, 0xFFFF_A05A);
        let right = 58.0 - INSET;
        assert!((rect[0] + rect[2] - right).abs() < 0.01 && rect[0] + rect[2] <= right);
        assert_eq!((rect[1], rect[2], rect[3]), (13.0, DOT, DOT));
        // A larger pad, another colour, with the trail: older places smaller and fainter.
        for _ in 0..3 {
            pad.step([0.0, 0.0], TRAIL_STEP, 6.0);
        }
        let cx = HudCtx {
            trackpad: Some(&pad),
            ..HudCtx::empty(&names)
        };
        let (size, fills) = drawn(&cx, &[32, 0xFF55_FF55, 1, 1, 0]);
        assert_eq!(size, Some([96.0, 48.0]));
        // Square, as it was.
        assert_eq!(
            drawn(&cx, &[32, 0xFF55_FF55, 1, 1, 1]).0,
            Some([96.0, 96.0])
        );
        assert_eq!(fills.len(), 4 + 3 + 1);
        let trail = &fills[4..7];
        assert!(trail[0].0[2] < trail[2].0[2]);
        assert!(trail[0].1 >> 24 < trail[2].1 >> 24 && trail[2].1 >> 24 < 0xFF);
        assert!(trail.iter().all(|f| f.1 & 0x00FF_FFFF == 0x0055_FF55));
        assert_eq!(fills[7].1, 0xFF55_FF55);
        // Without the trail: none of it.
        assert_eq!(drawn(&cx, &[32, 0xFF55_FF55, 1, 0, 0]).1.len(), 5);
        // Out of a world nothing, but in the editor.
        let away = HudCtx::empty(&names);
        assert_eq!(drawn(&away, &values).0, None);
        let editing = HudCtx {
            preview: true,
            ..away
        };
        assert_eq!(drawn(&editing, &values).1.len(), 4 + TRAIL_LEN + 1);
    }
}
