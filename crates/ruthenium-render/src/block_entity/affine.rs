//! Affine transforms of models, as three rows of four.

/// Maps a point `p` to `rows * (p, 1)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine(pub [[f32; 4]; 3]);

impl Affine {
    pub const IDENTITY: Affine = Affine([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]);

    /// First `other`, then `self`.
    #[inline]
    pub fn then_inner(self, other: Affine) -> Affine {
        let (a, b) = (self.0, other.0);
        Affine([
            [
                a[0][0] * b[0][0] + a[0][1] * b[1][0] + a[0][2] * b[2][0],
                a[0][0] * b[0][1] + a[0][1] * b[1][1] + a[0][2] * b[2][1],
                a[0][0] * b[0][2] + a[0][1] * b[1][2] + a[0][2] * b[2][2],
                a[0][0] * b[0][3] + a[0][1] * b[1][3] + a[0][2] * b[2][3] + a[0][3],
            ],
            [
                a[1][0] * b[0][0] + a[1][1] * b[1][0] + a[1][2] * b[2][0],
                a[1][0] * b[0][1] + a[1][1] * b[1][1] + a[1][2] * b[2][1],
                a[1][0] * b[0][2] + a[1][1] * b[1][2] + a[1][2] * b[2][2],
                a[1][0] * b[0][3] + a[1][1] * b[1][3] + a[1][2] * b[2][3] + a[1][3],
            ],
            [
                a[2][0] * b[0][0] + a[2][1] * b[1][0] + a[2][2] * b[2][0],
                a[2][0] * b[0][1] + a[2][1] * b[1][1] + a[2][2] * b[2][1],
                a[2][0] * b[0][2] + a[2][1] * b[1][2] + a[2][2] * b[2][2],
                a[2][0] * b[0][3] + a[2][1] * b[1][3] + a[2][2] * b[2][3] + a[2][3],
            ],
        ])
    }

    /// First `other`, then `self`, specialized for a standing/Y-rotated transform whose
    /// `self.0` has `a[0][1] == 0, a[1][0] == 0, a[1][2] == 0, a[2][1] == 0` (cuts 36->20
    /// muls and 27->11 adds on player arm transforms).
    #[inline]
    pub fn then_y_stand(self, other: Affine) -> Affine {
        let (a, b) = (self.0, other.0);
        let (a00, a02, a03) = (a[0][0], a[0][2], a[0][3]);
        let (a11, a13) = (a[1][1], a[1][3]);
        let (a20, a22, a23) = (a[2][0], a[2][2], a[2][3]);
        Affine([
            [
                a00 * b[0][0] + a02 * b[2][0],
                a00 * b[0][1] + a02 * b[2][1],
                a00 * b[0][2] + a02 * b[2][2],
                a00 * b[0][3] + a02 * b[2][3] + a03,
            ],
            [
                a11 * b[1][0],
                a11 * b[1][1],
                a11 * b[1][2],
                a11 * b[1][3] + a13,
            ],
            [
                a20 * b[0][0] + a22 * b[2][0],
                a20 * b[0][1] + a22 * b[2][1],
                a20 * b[0][2] + a22 * b[2][2],
                a20 * b[0][3] + a22 * b[2][3] + a23,
            ],
        ])
    }

    #[inline]
    pub fn translate(mut self, [x, y, z]: [f32; 3]) -> Affine {
        for r in &mut self.0 {
            r[3] += r[0] * x + r[1] * y + r[2] * z;
        }
        self
    }

    #[inline]
    pub fn scale(mut self, [x, y, z]: [f32; 3]) -> Affine {
        for r in &mut self.0 {
            r[0] *= x;
            r[1] *= y;
            r[2] *= z;
        }
        self
    }

    #[inline]
    pub fn rotate_x_sc(self, s: f32, c: f32) -> Affine {
        let a = self.0;
        Affine([
            [
                a[0][0],
                a[0][1] * c + a[0][2] * s,
                a[0][2] * c - a[0][1] * s,
                a[0][3],
            ],
            [
                a[1][0],
                a[1][1] * c + a[1][2] * s,
                a[1][2] * c - a[1][1] * s,
                a[1][3],
            ],
            [
                a[2][0],
                a[2][1] * c + a[2][2] * s,
                a[2][2] * c - a[2][1] * s,
                a[2][3],
            ],
        ])
    }

    #[inline]
    pub fn rotate_x(self, radians: f32) -> Affine {
        let (s, c) = radians.sin_cos();
        self.rotate_x_sc(s, c)
    }

    #[inline]
    pub fn rotate_y_sc(self, s: f32, c: f32) -> Affine {
        let a = self.0;
        Affine([
            [
                a[0][0] * c - a[0][2] * s,
                a[0][1],
                a[0][0] * s + a[0][2] * c,
                a[0][3],
            ],
            [
                a[1][0] * c - a[1][2] * s,
                a[1][1],
                a[1][0] * s + a[1][2] * c,
                a[1][3],
            ],
            [
                a[2][0] * c - a[2][2] * s,
                a[2][1],
                a[2][0] * s + a[2][2] * c,
                a[2][3],
            ],
        ])
    }

    #[inline]
    pub fn rotate_y(self, radians: f32) -> Affine {
        let (s, c) = radians.sin_cos();
        self.rotate_y_sc(s, c)
    }

    #[inline]
    pub fn rotate_z_sc(self, s: f32, c: f32) -> Affine {
        let a = self.0;
        Affine([
            [
                a[0][0] * c + a[0][1] * s,
                a[0][1] * c - a[0][0] * s,
                a[0][2],
                a[0][3],
            ],
            [
                a[1][0] * c + a[1][1] * s,
                a[1][1] * c - a[1][0] * s,
                a[1][2],
                a[1][3],
            ],
            [
                a[2][0] * c + a[2][1] * s,
                a[2][1] * c - a[2][0] * s,
                a[2][2],
                a[2][3],
            ],
        ])
    }

    #[inline]
    pub fn rotate_z(self, radians: f32) -> Affine {
        let (s, c) = radians.sin_cos();
        self.rotate_z_sc(s, c)
    }

    /// A turn about an axis of length one, by the right hand.
    pub fn rotate_axis(self, radians: f32, [x, y, z]: [f32; 3]) -> Affine {
        let (s, c) = radians.sin_cos();
        let t = 1.0 - c;
        self.then_inner(Affine([
            [t * x * x + c, t * x * y - s * z, t * x * z + s * y, 0.0],
            [t * x * y + s * z, t * y * y + c, t * y * z - s * x, 0.0],
            [t * x * z - s * y, t * y * z + s * x, t * z * z + c, 0.0],
        ]))
    }

    /// What takes x, y and z to these three directions.
    pub fn basis(x: [f32; 3], y: [f32; 3], z: [f32; 3]) -> Affine {
        Affine(std::array::from_fn(|i| [x[i], y[i], z[i], 0.0]))
    }

    pub fn point(&self, p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|r| {
            let row = self.0[r];
            row[0] * p[0] + row[1] * p[1] + row[2] * p[2] + row[3]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
    }

    #[test]
    fn what_is_said_last_is_done_first() {
        let t = Affine::IDENTITY
            .translate([1.0, 0.0, 0.0])
            .scale([2.0, 2.0, 2.0]);
        assert_eq!(t.point([1.0, 1.0, 0.0]), [3.0, 2.0, 0.0]);
    }

    #[test]
    fn a_turn_about_an_axis_is_the_turn_about_that_axis() {
        let i = Affine::IDENTITY;
        for (axis, same) in [
            ([1.0, 0.0, 0.0], i.rotate_x(0.7)),
            ([0.0, 1.0, 0.0], i.rotate_y(0.7)),
            ([0.0, 0.0, 1.0], i.rotate_z(0.7)),
        ] {
            let turned = i.rotate_axis(0.7, axis);
            for p in [[1.0, 2.0, 3.0], [-1.0, 0.5, 0.0]] {
                assert!(close(turned.point(p), same.point(p)), "{axis:?}");
            }
        }
        // About the diagonal of x and z, a third of a turn takes y into the plane.
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let p = i
            .rotate_axis(std::f32::consts::FRAC_PI_2, [s, 0.0, s])
            .point([0.0, 1.0, 0.0]);
        assert!(close(p, [-s, 0.0, s]), "{p:?}");
    }

    #[test]
    fn a_basis_takes_the_axes_to_its_directions() {
        let b = Affine::basis([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        assert_eq!(b.point([1.0, 2.0, 3.0]), [3.0, 1.0, 2.0]);
    }

    #[test]
    fn turns_are_right_handed() {
        let i = Affine::IDENTITY;
        assert!(close(
            i.rotate_x(FRAC_PI_2).point([0.0, 1.0, 0.0]),
            [0.0, 0.0, 1.0]
        ));
        assert!(close(
            i.rotate_y(FRAC_PI_2).point([0.0, 0.0, 1.0]),
            [1.0, 0.0, 0.0]
        ));
        assert!(close(
            i.rotate_z(FRAC_PI_2).point([1.0, 0.0, 0.0]),
            [0.0, 1.0, 0.0]
        ));
    }
}
