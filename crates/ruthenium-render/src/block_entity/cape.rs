//! A cape bends along its length. The shoulders keep the game's rotation (including
//! sideways swing), while each strip follows the pitch with its own damped spring.

use ruthenium_prepare::exporters::ModelFace;

use super::affine::Affine;
use super::avatar::CapePose;

const STRIPS: usize = 12;
const LENGTH: f32 = 1.0 / STRIPS as f32;
/// The longest step back of the clock, in seconds, that is no jump: a tick.
const STEP_BACK: f64 = 0.05;

/// Both controls range from zero to one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapePhysics {
    pub stiffness: f32,
    pub flutter: f32,
}

/// Ranges in the shared model vertex buffer. Adjacent strips share their edge
/// coordinates, including the texture coordinates on the two narrow sides.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Mesh([(u32, u32); STRIPS]);

impl Mesh {
    /// Split the exported cuboid once, keeping only the two outer end caps.
    /// Leave unfamiliar models on the rigid path.
    pub fn bake(quads: &mut Vec<ModelFace>, first: usize) -> Option<Self> {
        let faces: [ModelFace; 6] = quads[first..first + 6].try_into().ok()?;
        let mut ends = [0; 2];
        for face in &faces {
            let y = face.corners.map(|c| c[1]);
            if y == [0.0; 4] {
                ends[0] += 1;
            } else if y == [16.0; 4] {
                ends[1] += 1;
            } else if !y
                .iter()
                .enumerate()
                .all(|(i, &v)| (v == 0.0 || v == 16.0) && v != y[(i + 2) % 4])
            {
                return None;
            }
        }
        if ends != [1, 1] {
            return None;
        }
        Some(Self(std::array::from_fn(|i| {
            let start = quads.len() as u32;
            for face in faces {
                let top = face.corners.iter().all(|c| c[1] == 0.0);
                let bottom = face.corners.iter().all(|c| c[1] == 16.0);
                if top || bottom {
                    if (top && i == 0) || (bottom && i == STRIPS - 1) {
                        quads.push(face);
                    }
                    continue;
                }
                let corners = std::array::from_fn(|j| {
                    let a = face.corners[j];
                    let next = face.corners[(j + 1) % 4];
                    let b = if a[1] == next[1] {
                        face.corners[(j + 3) % 4]
                    } else {
                        next
                    };
                    let (lo, hi, row) = if a[1] == 0.0 {
                        (a, b, i)
                    } else {
                        (b, a, i + 1)
                    };
                    let t = row as f32 * LENGTH;
                    std::array::from_fn(|k| lo[k] + t * (hi[k] - lo[k]))
                });
                quads.push(ModelFace { corners, ..face });
            }
            (start, quads.len() as u32 - start)
        })))
    }

    pub fn strips(&self, bend: &Bend) -> impl Iterator<Item = (u32, u32, Affine)> {
        let (mut down, mut back) = (0.0, 0.0);
        self.0
            .into_iter()
            .zip(bend.0)
            .enumerate()
            .map(move |(i, ((first, count), angle))| {
                // In cape space +y points down, -z away from the back. Keep the
                // thickness vector common to every strip so neither face cracks.
                let (s, c) = (-angle).sin_cos();
                let y = i as f32 * LENGTH;
                let transform = Affine([
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, c, 0.0, down - y * c],
                    [0.0, s, 1.0, back - y * s],
                ]);
                down += c * LENGTH;
                back += s * LENGTH;
                (first, count, transform)
            })
    }
}

/// Strip angles relative to the game's rigid cape, in radians.
pub(super) struct Bend([f32; STRIPS]);

impl Bend {
    /// Angular difference between collar and hem, for render diagnostics.
    pub fn curve_degrees(&self) -> u32 {
        (self.0[0] - self.0[STRIPS - 1]).abs().to_degrees().round() as u32
    }
}

#[derive(Default)]
pub(super) struct Cloth {
    last: Option<(f64, f32)>,
    pitch: [f32; STRIPS],
    speed: [f32; STRIPS],
    airflow: f32,
    phase: f32,
}

impl Cloth {
    /// Actual tick displacement also catches strafing, jumping and running
    /// backwards, where the game's forward cape lean can be zero.
    pub fn advance_player(
        &mut self,
        entity: &ruthenium_sim::scene::EntityRecord,
        time: f64,
        pose: CapePose,
        config: CapePhysics,
        fade: f32,
    ) -> Bend {
        let [dx, dy, dz]: [f32; 3] =
            std::array::from_fn(|i| (entity.position[i] - entity.old_position[i]) as f32);
        let motion = ((dx * dx + dz * dz + 0.4 * dy * dy).sqrt() / 0.28).min(1.0);
        self.advance(time, pose, motion, config, fade)
    }

    /// The collar follows the player's back. A broad pressure wave travels
    /// towards the loose hem. Springs resist local folds and carry momentum
    /// between frames, including after the player stops.
    fn advance(
        &mut self,
        time: f64,
        pose: CapePose,
        motion: f32,
        config: CapePhysics,
        fade: f32,
    ) -> Bend {
        let pitch = pose.pitch();
        let stiffness = config.stiffness.clamp(0.0, 1.0);
        let flutter = config.flutter.clamp(0.0, 1.0);
        // The clock steps back by part of a tick when a late tick comes (the player's own
        // motion had gone on past it) or its wearer starts to ride: the cape waits there
        // instead of starting anew.
        let time = match self.last {
            Some((last, _)) if (0.0..=STEP_BACK).contains(&(last - time)) => last,
            _ => time,
        };
        let last = self.last.replace((time, pitch));
        if let Some((last, previous)) = last.filter(|(t, _)| (0.0..=0.25).contains(&(time - t))) {
            let elapsed = (time - last) as f32;
            let steps = (elapsed * 120.0).ceil().max(1.0) as usize;
            let dt = elapsed / steps as f32;
            for step in 0..steps {
                let t = (step as f32 + 0.5) / steps as f32;
                let drive = previous + (pitch - previous) * t;
                self.airflow += (motion - self.airflow) * (1.0 - (-dt * 10.0).exp());
                let rate = 3.0 + 10.0 * self.airflow;
                let phase = self.phase + 0.5 * dt * rate;
                self.phase = (self.phase + dt * rate) % std::f32::consts::TAU;
                let amplitude = flutter * (0.07 + 1.05 * self.airflow) * (1.15 - stiffness * 0.55);
                let old = self.pitch;
                for i in 0..STRIPS {
                    let depth = i as f32 / (STRIPS - 1) as f32;
                    // A small loss of lift across the entire cloth, not at every hinge.
                    let sag = drive * (1.0 - stiffness) * depth * 0.22;
                    let ripple = (phase - 7.5 * depth).sin() * amplitude * depth;
                    let lift = self.airflow * (0.13 + flutter * 0.19);
                    let target = drive - sag + lift + ripple;
                    // Both neighbours pull a kink straight. The free edge has
                    // no lower neighbour and takes longer to change direction.
                    let above = if i == 0 { target } else { old[i - 1] };
                    let below = old.get(i + 1).copied().unwrap_or(old[i]);
                    let tension = (above + below - 2.0 * old[i]) * (0.35 + stiffness * 0.55);
                    let omega = (42.0 + stiffness * 22.0) / (1.0 + depth * 1.5);
                    let k = 0.5 * dt * omega;
                    let mid = (self.speed[i] + k * omega * (target + tension - old[i]))
                        / (1.0 + k * (1.12 + k));
                    self.speed[i] = 2.0 * mid - self.speed[i];
                    self.pitch[i] = old[i] + dt * mid;
                }
            }
        } else {
            self.pitch.fill(pitch);
            self.speed.fill(0.0);
            self.airflow = motion;
            self.phase = (time * 3.0).rem_euclid(std::f64::consts::TAU) as f32;
        }

        // Constrain the actual position, so a returning fold may point towards
        // the player if there is still clearance behind the back.
        let mut clearance = 0.0_f32;
        Bend(self.pitch.map(|p| {
            let angle = (p - pitch).clamp(-0.85, 0.85) * fade;
            let absolute = pitch + angle;
            let next = clearance + absolute.sin();
            if next < 0.0 {
                let limit = -clearance.asin() - pitch;
                clearance = 0.0;
                limit
            } else {
                clearance = next;
                angle
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOFT: CapePhysics = CapePhysics {
        stiffness: 0.0,
        flutter: 0.0,
    };
    const RUN: CapePose = CapePose {
        lean: 90.0,
        flap: 0.0,
        lean_sideways: 0.0,
    };

    #[test]
    fn hem_lags_then_settles_and_resets_after_a_gap() {
        let mut cloth = Cloth::default();
        cloth.advance(0.0, CapePose::default(), 0.0, SOFT, 1.0);
        let bend = cloth.advance(0.05, RUN, 0.0, SOFT, 1.0);
        assert!(bend.0[STRIPS - 1] < bend.0[0] && bend.0[STRIPS - 1] < -0.3);
        assert_eq!(cloth.advance(0.05, RUN, 0.0, SOFT, 1.0).0, bend.0);
        for i in 2..=40 {
            cloth.advance(i as f64 / 20.0, RUN, 0.0, SOFT, 1.0);
        }
        let hem = cloth.pitch[STRIPS - 1];
        assert!(hem > cloth.pitch[0] * 0.75 && hem < cloth.pitch[0] * 0.85);
        assert_eq!(cloth.advance(2.0, RUN, 0.0, SOFT, 0.0).0, [0.0; STRIPS]);
        for time in [4.0, 0.0] {
            cloth.advance(time, RUN, 0.0, SOFT, 1.0);
            assert_eq!(cloth.pitch, [RUN.pitch(); STRIPS]);
            assert_eq!(cloth.speed, [0.0; STRIPS]);
        }
    }

    #[test]
    fn a_small_step_back_of_the_clock_keeps_the_bend() {
        let mut cloth = Cloth::default();
        cloth.advance(1.0, CapePose::default(), 0.0, SOFT, 1.0);
        let bend = cloth.advance(1.0575, RUN, 0.0, SOFT, 1.0).0;
        assert!((bend[STRIPS - 1] - bend[0]).abs() > 0.1);
        // A tick that came late: 7.5 ms back, then on from there.
        assert_eq!(cloth.advance(1.05, RUN, 0.0, SOFT, 1.0).0, bend);
        let next = cloth.advance(1.06, RUN, 0.0, SOFT, 1.0).0;
        assert!((next[STRIPS - 1] - bend[STRIPS - 1]).abs() < 0.1);
        assert_ne!(next, bend);
        // Further back is another time altogether.
        cloth.advance(0.5, RUN, 0.0, SOFT, 1.0);
        assert_eq!(cloth.pitch, [RUN.pitch(); STRIPS]);
    }

    #[test]
    fn stiffness_and_flutter_change_the_motion_at_different_frame_rates() {
        let sample = |fps, stiffness, flutter| {
            let config = CapePhysics { stiffness, flutter };
            let mut cloth = Cloth::default();
            for frame in 0..=fps {
                cloth.advance(frame as f64 / fps as f64, RUN, 1.0, config, 1.0);
            }
            cloth.pitch[STRIPS - 1]
        };
        let rigid = sample(60, 1.0, 0.0);
        assert!((rigid - RUN.pitch() - 0.13).abs() < 0.001);
        let wind = sample(60, 1.0, 1.0);
        assert!((wind - rigid).abs() > 0.01);
        assert!((sample(30, 1.0, 1.0) - sample(144, 1.0, 1.0)).abs() < 0.02);
        assert!(sample(60, 0.5, 0.0) < rigid);
    }

    #[test]
    fn running_sends_a_wave_down_the_cape_instead_of_holding_one_arc() {
        let config = CapePhysics {
            stiffness: 0.4,
            flutter: 0.4,
        };
        let mut cloth = Cloth::default();
        let mut forward = false;
        let mut backward = false;
        let mut inflection = false;
        for frame in 0..=120 {
            let angles = cloth.advance(frame as f64 / 60.0, RUN, 0.9, config, 1.0).0;
            if frame < 60 {
                continue;
            }
            let hem = angles[STRIPS - 1] - angles[0];
            forward |= hem > 0.15;
            backward |= hem < -0.15;
            let middle = angles[STRIPS / 2];
            inflection |= (middle - angles[0]) * (angles[STRIPS - 1] - middle) < -0.015;
        }
        assert!(forward && backward && inflection);
    }

    #[test]
    fn strips_preserve_uvs_and_meet_on_both_faces() {
        let side = ModelFace {
            normal: [0.0, 0.0, 1.0],
            corners: [
                [0.0, 0.0, 0.0, 0.0, 0.25],
                [1.0, 0.0, 0.0, 1.0, 0.25],
                [1.0, 16.0, 0.0, 1.0, 0.75],
                [0.0, 16.0, 0.0, 0.0, 0.75],
            ],
        };
        let mut faces = vec![side; 6];
        assert!(Mesh::bake(&mut faces, 0).is_none());
        for (i, face) in faces[4..].iter_mut().enumerate() {
            for c in &mut face.corners {
                c[1] = i as f32 * 16.0;
            }
        }
        let mesh = Mesh::bake(&mut faces, 0).unwrap();
        assert_eq!(faces.len(), 6 + STRIPS * 4 + 2);
        let bend = Bend(std::array::from_fn(|i| i as f32 * 0.1 - 0.3));
        let mut prev = Affine::IDENTITY;
        for (i, (first, _, transform)) in mesh.strips(&bend).enumerate() {
            let y = i as f32 * LENGTH;
            let corners = faces[first as usize].corners;
            assert_eq!(corners[0][4], 0.25 + 0.5 * y);
            assert!((corners[3][4] - (0.25 + 0.5 * (y + LENGTH))).abs() < 1e-6);
            for z in [0.0, -1.0 / 16.0] {
                let p = [0.0, y, z];
                for (a, b) in prev.point(p).into_iter().zip(transform.point(p)) {
                    assert!((a - b).abs() < 1e-6);
                }
            }
            prev = transform;
        }
    }
}
