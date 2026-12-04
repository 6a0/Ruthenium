//! Item Physics' tumble: how a dropped item turns over as it flies and comes to rest on
//! the ground, drawn only. None of it is the game's (\`ItemEntityRenderer.submit\` bobs an
//! item over the ground and spins it about the vertical instead) and none of it reaches
//! the server: where the item is stays the server's, only how it is turned is made up
//! here, one entity at a time, from how it moves.
//!
//! In the air an item spins about an axis of its own, the faster the faster it goes. On
//! the ground it keeps its spin, which is held back, while it is pulled onto the side
//! nearest to down (a flat item's front or back, any face of a thick one): it rolls over
//! and rocks a little before it lies still, at whatever yaw it came to. Sliding, it rolls
//! a little the way it goes.
//!
//! A tumble is stepped [\`STEP\`] ticks at a time on the game's clock (its ticks and the
//! partial tick), and a frame is drawn between the last two steps: an item is turned the
//! same at the same moment however many frames there are.

use ruthenium_javamath::random::JavaRandom;

/// A turn: a quaternion of length one, x, y and z, then w.
pub(crate) type Turn = [f32; 4];

/// How long a step is, in ticks.
const STEP: f64 = 0.25;
/// The most ticks a tumble catches up at once: one not drawn for longer has lain still
/// for the rest (it settles in less).
const CATCH_UP: f64 = 20.0;
/// A clock this many ticks behind a tumble's is another level's: it starts again there.
const CLOCK_BACK: f64 = 2.0;
/// How fast an item in the air spins for its speed (radians for each block it goes) and
/// at most (radians a tick), and in how many ticks its spin follows its speed (what is
/// left of the difference shrinks by \`e\` in this many).
const SPIN_PER_BLOCK: f32 = 1.5;
const MOST_SPIN: f32 = 0.5;
const AIR_EASE: f32 = 2.0;
/// On the ground: how hard it is pulled onto a side (for each radian it is tilted, about,
/// radians a tick a tick), how much of its spin is held back each tick, and how far it
/// rolls for each block it slides (radians). The first two leave it rocking a little: a
/// tilt is about a fiftieth of what it was after ten ticks.
const STIFFNESS: f32 = 0.64;
const DAMPING: f32 = 0.8;
const ROLL_PER_BLOCK: f32 = 2.5;
/// Still: on the ground, tilted less than this (radians), spinning slower (radians a
/// tick) and not moving faster (blocks a tick). It is then turned the rest of the way and
/// not stepped until it moves again.
const STILL_TILT: f32 = 0.02;
const STILL_SPIN: f32 = 0.01;
const STILL_SPEED: f32 = 1e-3;
/// How far from level the axis an item spins about in the air may lean, at most (the y of
/// an axis of length about one): it turns over rather than about itself.
const AXIS_LEAN: f32 = 0.35;

const UP: [f32; 3] = [0.0, 1.0, 0.0];

/// What lies on the ground on a side: a flat item (a sprite) on its front or its back, a
/// thick one (a block) on any of its faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    Flat,
    Thick,
}

/// How an item moves this tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Motion {
    /// Blocks a tick (where it is less where it was as the tick began).
    pub velocity: [f32; 3],
    pub on_ground: bool,
}

impl Motion {
    fn moving(&self) -> bool {
        !self.on_ground || level_speed(self.velocity) > STILL_SPEED
    }
}

/// How one item is turned, and how it spins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Tumble {
    /// The turn at the last step but one, and at the last.
    before: Turn,
    now: Turn,
    /// Radians a tick, about an axis in the world.
    spin: [f32; 3],
    /// What it spins about in the air.
    axis: [f32; 3],
    /// The game's clock (in ticks) when it was last drawn, and at its last step.
    clock: f64,
    stepped: f64,
    /// Lying still: not stepped until it moves.
    still: bool,
    /// The renderer's mark for the last gathering that came across it.
    pub(crate) seen: u32,
}

impl Tumble {
    /// The tumble of the entity \`id\` first seen at \`clock\`: one on the ground lies there
    /// as it settles, turned by \`yaw\` (radians, its own); one in the air starts so and
    /// spins already.
    pub(crate) fn new(
        id: i32,
        yaw: f32,
        shape: Shape,
        motion: Motion,
        clock: f64,
        strength: f32,
    ) -> Tumble {
        let turn = rest(yaw, shape);
        let axis = axis_of(id);
        let spin = if motion.on_ground {
            [0.0; 3]
        } else {
            air_spin(axis, motion.velocity, strength)
        };
        Tumble {
            before: turn,
            now: turn,
            spin,
            axis,
            clock,
            stepped: clock,
            still: !motion.moving(),
            seen: 0,
        }
    }

    /// Brings it to \`clock\` (ticks), moving as \`motion\` says all the while, its spins and
    /// rolls as strong as \`strength\` (1: as they are made; 0: it does not turn by itself).
    pub(crate) fn advance(&mut self, clock: f64, motion: Motion, shape: Shape, strength: f32) {
        if clock.is_nan() {
            return;
        }
        if clock < self.clock {
            if clock < self.clock - CLOCK_BACK {
                // Another level's clock: from here on.
                self.clock = clock;
                self.stepped = clock;
                self.before = self.now;
            }
            return;
        }
        if self.still {
            if !motion.moving() {
                self.clock = clock;
                return;
            }
            // From the last frame on: it lay still until then.
            self.still = false;
            self.stepped = self.clock;
        }
        self.clock = clock;
        self.stepped = self.stepped.max(clock - CATCH_UP);
        while self.stepped + STEP <= clock {
            self.stepped += STEP;
            self.before = self.now;
            self.step(motion, shape, strength);
        }
        if !motion.moving() && length(self.spin) < STILL_SPIN {
            let (side, tilt) = nearest_side(self.now, shape);
            if tilt < STILL_TILT {
                self.now = normalize(multiply(level_turn(side), self.now));
                self.before = self.now;
                self.spin = [0.0; 3];
                self.still = true;
            }
        }
    }

    /// One step of [\`STEP\`] ticks.
    fn step(&mut self, motion: Motion, shape: Shape, strength: f32) {
        let h = STEP as f32;
        let v = motion.velocity;
        if motion.on_ground {
            let roll = cross(UP, [v[0], 0.0, v[2]]).map(|c| c * ROLL_PER_BLOCK * strength);
            let (side, _) = nearest_side(self.now, shape);
            let pull = cross(side, UP);
            for i in 0..3 {
                self.spin[i] += ((roll[i] - self.spin[i]) * DAMPING + pull[i] * STIFFNESS) * h;
            }
        } else {
            let target = air_spin(self.axis, v, strength);
            let k = 1.0 - (-h / AIR_EASE).exp();
            for i in 0..3 {
                self.spin[i] += (target[i] - self.spin[i]) * k;
            }
        }
        self.now = normalize(multiply(about(self.spin.map(|c| c * h)), self.now));
    }

    /// How it is turned when drawn: between its last two steps, as far as the clock is.
    pub(crate) fn turn(&self) -> Turn {
        let t = ((self.clock - self.stepped) / STEP).clamp(0.0, 1.0) as f32;
        between(self.before, self.now, t)
    }

    /// Whether it lies still.
    #[cfg(test)]
    fn is_still(&self) -> bool {
        self.still
    }
}

/// How an item lies at rest, turned by \`yaw\`: a flat one on its back, its own z up
/// (its front), a thick one as it stands.
pub(crate) fn rest(yaw: f32, shape: Shape) -> Turn {
    let turned = about([0.0, yaw, 0.0]);
    match shape {
        Shape::Flat => multiply(turned, about([-std::f32::consts::FRAC_PI_2, 0.0, 0.0])),
        Shape::Thick => turned,
    }
}

/// Where a turn takes the item's own x, y and z.
pub(crate) fn columns(q: Turn) -> [[f32; 3]; 3] {
    [
        rotate(q, [1.0, 0.0, 0.0]),
        rotate(q, [0.0, 1.0, 0.0]),
        rotate(q, [0.0, 0.0, 1.0]),
    ]
}

/// The axis the entity \`id\` spins about in the air: of its own, near level.
fn axis_of(id: i32) -> [f32; 3] {
    let mut random = JavaRandom::new(i64::from(id));
    let angle = random.next_float() * std::f32::consts::TAU;
    let lean = (random.next_float() * 2.0 - 1.0) * AXIS_LEAN;
    let (s, c) = angle.sin_cos();
    normalize3([c, lean, s])
}

/// The spin an item in the air goes towards, at this speed.
fn air_spin(axis: [f32; 3], velocity: [f32; 3], strength: f32) -> [f32; 3] {
    let rate = (length(velocity) * SPIN_PER_BLOCK).min(MOST_SPIN) * strength;
    axis.map(|c| c * rate)
}

fn level_speed(v: [f32; 3]) -> f32 {
    v[0].hypot(v[2])
}

/// The side of an item (as a direction in the world, pointing up) that is nearest to
/// up, and how far it is from it (radians): the side opposite is the one it lies on.
fn nearest_side(q: Turn, shape: Shape) -> ([f32; 3], f32) {
    let [x, y, z] = columns(q);
    let candidates: &[[f32; 3]] = match shape {
        Shape::Flat => &[z],
        Shape::Thick => &[x, y, z],
    };
    let mut best = candidates[0];
    for c in candidates {
        if c[1].abs() > best[1].abs() {
            best = *c;
        }
    }
    let side = if best[1] < 0.0 {
        best.map(|c| -c)
    } else {
        best
    };
    (side, side[1].clamp(-1.0, 1.0).acos())
}

/// The turn that takes \`side\` (of length one) straight up, the shortest way.
fn level_turn(side: [f32; 3]) -> Turn {
    let axis = cross(side, UP);
    let s = length(axis);
    if s < 1e-7 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let angle = s.atan2(side[1]);
    about(axis.map(|c| c / s * angle))
}

/// The turn about \`v\` by its length (radians), by the right hand.
fn about(v: [f32; 3]) -> Turn {
    let angle = length(v);
    if angle < 1e-9 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let (s, c) = (angle / 2.0).sin_cos();
    let k = s / angle;
    [v[0] * k, v[1] * k, v[2] * k, c]
}

/// First \`b\`, then \`a\`.
fn multiply(a: Turn, b: Turn) -> Turn {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

fn rotate(q: Turn, v: [f32; 3]) -> [f32; 3] {
    let u = [q[0], q[1], q[2]];
    let t = cross(u, v).map(|c| c * 2.0);
    let ut = cross(u, t);
    std::array::from_fn(|i| v[i] + q[3] * t[i] + ut[i])
}

/// Part of the way from \`a\` to \`b\` (the near way round), kept of length one.
fn between(a: Turn, b: Turn, t: f32) -> Turn {
    let dot: f32 = (0..4).map(|i| a[i] * b[i]).sum();
    let way = if dot < 0.0 { -1.0 } else { 1.0 };
    normalize(std::array::from_fn(|i| a[i] + (b[i] * way - a[i]) * t))
}

fn normalize(q: Turn) -> Turn {
    let n = q.iter().map(|c| c * c).sum::<f32>().sqrt();
    if n < 1e-9 {
        [0.0, 0.0, 0.0, 1.0]
    } else {
        q.map(|c| c / n)
    }
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let n = length(v);
    v.map(|c| c / n)
}

fn length(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const AIR: Motion = Motion {
        velocity: [0.2, -0.3, 0.0],
        on_ground: false,
    };
    const LANDED: Motion = Motion {
        velocity: [0.0; 3],
        on_ground: true,
    };

    fn close(a: Turn, b: Turn, by: f32) -> bool {
        // A turn and its negative are the same turn.
        let dot: f32 = (0..4).map(|i| a[i] * b[i]).sum();
        1.0 - dot.abs() < by
    }

    /// Runs \`t\` from \`from\` to \`to\` ticks in frames \`frame\` ticks long.
    fn run(t: &mut Tumble, from: f64, to: f64, frame: f64, motion: Motion, shape: Shape) {
        let mut clock = from;
        while clock < to {
            clock = (clock + frame).min(to);
            t.advance(clock, motion, shape, 1.0);
        }
    }

    #[test]
    fn turns_compose_and_turn_as_the_right_hand() {
        let q = about([0.0, 0.0, std::f32::consts::FRAC_PI_2]);
        let x = rotate(q, [1.0, 0.0, 0.0]);
        assert!((x[0]).abs() < 1e-6 && (x[1] - 1.0).abs() < 1e-6, "{x:?}");
        let twice = multiply(q, q);
        let y = rotate(twice, [1.0, 0.0, 0.0]);
        assert!((y[0] + 1.0).abs() < 1e-6, "{y:?}");
        // A flat item at rest has its own z up.
        let [_, _, z] = columns(rest(1.3, Shape::Flat));
        assert!((z[1] - 1.0).abs() < 1e-6, "{z:?}");
        let [_, y, _] = columns(rest(1.3, Shape::Thick));
        assert!((y[1] - 1.0).abs() < 1e-6, "{y:?}");
    }

    #[test]
    fn an_item_in_the_air_turns_over() {
        for shape in [Shape::Flat, Shape::Thick] {
            let mut t = Tumble::new(7, 0.4, shape, AIR, 100.0, 1.0);
            let first = t.turn();
            run(&mut t, 100.0, 110.0, 1.0 / 3.0, AIR, shape);
            // Half a radian a tick (the most) for ten ticks: well over.
            assert!(!close(first, t.turn(), 0.05), "{shape:?}");
            assert!(!t.is_still());
            // Not at all with no strength, nor while the game's clock stands.
            let mut calm = Tumble::new(7, 0.4, shape, AIR, 100.0, 0.0);
            for i in 1..=30 {
                calm.advance(100.0 + f64::from(i) / 3.0, AIR, shape, 0.0);
            }
            assert!(close(calm.turn(), rest(0.4, shape), 1e-6));
            let frozen = t.turn();
            t.advance(110.0, AIR, shape, 1.0);
            assert_eq!(t.turn(), frozen);
        }
    }

    #[test]
    fn a_landed_item_rolls_onto_a_side_and_lies_still() {
        for (shape, id) in [
            (Shape::Flat, 3),
            (Shape::Thick, 3),
            (Shape::Flat, 91),
            (Shape::Thick, 1234),
        ] {
            let mut t = Tumble::new(id, 0.0, shape, AIR, 0.0, 1.0);
            // Tumbling as it lands.
            run(&mut t, 0.0, 13.3, 0.31, AIR, shape);
            assert!(length(t.spin) > 0.3, "{shape:?} {id}");
            let landed = t.turn();
            // It does not lie down at once: it rolls on.
            t.advance(13.6, LANDED, shape, 1.0);
            assert!(!t.is_still(), "{shape:?} {id}");
            // Within about half a second (ten ticks) it lies on a side, still.
            run(&mut t, 13.6, 26.0, 0.4, LANDED, shape);
            assert!(t.is_still(), "{shape:?} {id}: {t:?}");
            let (_, tilt) = nearest_side(t.turn(), shape);
            assert!(tilt < 1e-3, "{shape:?} {id}: {tilt}");
            assert!(!close(landed, t.turn(), 1e-3), "{shape:?} {id}");
            // And stays so, its yaw its own.
            let lying = t.turn();
            run(&mut t, 26.0, 60.0, 0.5, LANDED, shape);
            assert_eq!(t.turn(), lying);
        }
    }

    #[test]
    fn the_same_moment_looks_the_same_at_any_frame_rate() {
        // A flight, a landing, a slide, then rest.
        let path = |tick: f64| {
            if tick < 12.0 {
                AIR
            } else if tick < 16.0 {
                Motion {
                    velocity: [0.05, 0.0, 0.02],
                    on_ground: true,
                }
            } else {
                LANDED
            }
        };
        // Frames this long (in ticks), cut where a tick ends (a frame reads the tick it is
        // in), the turn as it is at the end of each tick.
        let fly = |frames: &[f64]| {
            let mut t = Tumble::new(55, 0.9, Shape::Thick, AIR, 0.0, 1.0);
            let (mut clock, mut seen, mut n) = (0.0f64, Vec::new(), 0);
            while clock < 30.0 {
                let tick = clock.floor();
                clock = (clock + frames[n % frames.len()]).min(tick + 1.0);
                n += 1;
                t.advance(clock, path(tick), Shape::Thick, 1.0);
                if clock == tick + 1.0 {
                    seen.push(t.turn());
                }
            }
            seen
        };
        // At 20, 30, 60, 144 and 240 frames a second (a tick is a twentieth of one), and
        // frames of uneven length.
        let want = fly(&[1.0]);
        assert_eq!(want.len(), 30);
        for frames in [
            &[20.0 / 30.0][..],
            &[20.0 / 60.0],
            &[20.0 / 144.0],
            &[20.0 / 240.0],
            &[0.3, 0.05, 0.11, 0.6],
        ] {
            let got = fly(frames);
            assert_eq!(got.len(), want.len(), "{frames:?}");
            for (n, (a, b)) in got.iter().zip(&want).enumerate() {
                assert!(close(*a, *b, 1e-5), "{frames:?}, tick {n}: {a:?} {b:?}");
            }
        }
        // It did turn, and came to rest.
        assert!(!close(want[0], want[29], 1e-3));
        assert_eq!(want[28], want[29]);
    }

    #[test]
    fn a_sliding_item_rolls_with_its_way_and_a_pushed_one_wakes() {
        let mut t = Tumble::new(9, 0.0, Shape::Flat, LANDED, 0.0, 1.0);
        assert!(t.is_still());
        let slide = Motion {
            velocity: [0.1, 0.0, 0.0],
            on_ground: true,
        };
        run(&mut t, 0.0, 3.0, 0.25, slide, Shape::Flat);
        assert!(!t.is_still());
        // Going along x, it rolls about -z: its top goes the way it slides.
        let (side, tilt) = nearest_side(t.turn(), Shape::Flat);
        assert!(tilt > 0.05 && side[0] > 0.0, "{side:?} {tilt}");
        run(&mut t, 3.0, 30.0, 0.25, LANDED, Shape::Flat);
        assert!(t.is_still());
    }

    #[test]
    fn a_clock_from_another_level_starts_again() {
        let mut t = Tumble::new(4, 0.0, Shape::Thick, AIR, 500.0, 1.0);
        run(&mut t, 500.0, 504.0, 0.5, AIR, Shape::Thick);
        let was = t.turn();
        // A little back (a frame's partial tick) changes nothing.
        t.advance(503.5, AIR, Shape::Thick, 1.0);
        assert_eq!(t.turn(), was);
        t.advance(1.0, AIR, Shape::Thick, 1.0);
        run(&mut t, 1.0, 3.0, 0.5, AIR, Shape::Thick);
        assert!(!close(was, t.turn(), 1e-3));
        // A long gap catches up only so far.
        let mut late = t;
        late.advance(1e6, AIR, Shape::Thick, 1.0);
        assert!(late.stepped > 1e6 - STEP);
    }
}
