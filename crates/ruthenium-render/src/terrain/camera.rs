//! Where the world is seen from: the matrix that takes blocks to the screen, and which
//! sections it can see.
//!
//! Positions reach the GPU relative to the camera's block, as whole blocks, with the
//! camera's place inside its block taken off afterwards (vanilla's terrain shader does
//! the same): far from the world's origin nothing is lost to the size of the numbers.
//!
//! Depth is reversed and the far plane is at infinity: the near plane is depth 1 and
//! depth falls towards 0 with distance, which with a float depth image spreads
//! precision evenly. A target's y points down, so the projection turns y over.

/// Blocks from the eye to the near plane, as vanilla's.
pub const NEAR_PLANE: f32 = 0.05;

/// Where the camera is and where it looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraPose {
    /// The eye, in blocks.
    pub position: [f64; 3],
    /// Degrees: 0 looks south (+z), 90 west (-x), as an entity's yaw.
    pub y_rot: f32,
    /// Degrees: 90 looks straight down.
    pub x_rot: f32,
    /// The field of view from top to bottom, in degrees.
    pub fov: f32,
}

impl CameraPose {
    /// The directions the camera looks along, has to its right and has above it.
    pub fn axes(&self) -> [[f32; 3]; 3] {
        let (yaw, pitch) = (self.y_rot.to_radians(), self.x_rot.to_radians());
        let forward = [
            -yaw.sin() * pitch.cos(),
            -pitch.sin(),
            yaw.cos() * pitch.cos(),
        ];
        let right = [-yaw.cos(), 0.0, -yaw.sin()];
        let up = [
            right[1] * forward[2] - right[2] * forward[1],
            right[2] * forward[0] - right[0] * forward[2],
            right[0] * forward[1] - right[1] * forward[0],
        ];
        [forward, right, up]
    }
}

/// Pre-folded frustum plane for branchless AABB testing (`min` and `max` relative to
/// `View::block`, with `View::offset` already folded into `two_d`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct CullPlane {
    n: [f32; 3],
    abs_n: [f32; 3],
    two_d: f32,
}

impl CullPlane {
    fn from_plane(p: [f32; 4], offset: [f32; 3]) -> CullPlane {
        let n = [p[0], p[1], p[2]];
        let d = dot(n, offset) + p[3];
        CullPlane {
            n,
            abs_n: [n[0].abs(), n[1].abs(), n[2].abs()],
            two_d: 2.0 * d,
        }
    }
}

/// The frustum's near, left, right, bottom and top planes, pre-folded for branchless
/// culling with the near plane tested first to reject behind-camera boxes immediately.
fn cull_planes(planes: [[f32; 4]; 5], offset: [f32; 3]) -> [CullPlane; 5] {
    [
        CullPlane::from_plane(planes[4], offset),
        CullPlane::from_plane(planes[0], offset),
        CullPlane::from_plane(planes[1], offset),
        CullPlane::from_plane(planes[2], offset),
        CullPlane::from_plane(planes[3], offset),
    ]
}

/// A camera for one frame and one target shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// The block the eye is in.
    pub block: [i32; 3],
    /// Minus the eye's place inside that block: what the shader adds to positions
    /// given relative to `block`.
    pub offset: [f32; 3],
    /// Where the projection's centre is, in blocks from `block`: the eye, moved by how
    /// the view sways ([`Self::moved`]). Which faces are seen from in front is judged
    /// from here.
    pub eye: [f32; 3],
    /// From blocks relative to the eye to clip space, columns first.
    pub view_projection: [f32; 16],
    /// Pre-folded frustum planes (near plane first) for branchless [`Self::sees`].
    planes: [CullPlane; 5],
}

/// A view that is not moved ([`View::moved`]).
const UNMOVED: [[f32; 4]; 3] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `x` with `m x = b` (rows of `m`), by Cramer's rule; `None` if `m` has no inverse.
fn solve(m: [[f32; 3]; 3], b: [f32; 3]) -> Option<[f32; 3]> {
    let det = |m: [[f32; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(m);
    if d.abs() < 1e-12 {
        return None;
    }
    Some(std::array::from_fn(|c| {
        let mut mc = m;
        for r in 0..3 {
            mc[r][c] = b[r];
        }
        det(mc) / d
    }))
}

impl View {
    /// Whether `other` has the exact same frustum planes, anchor block, and eye position
    /// used for section culling, face-direction culling, and occlusion rounds.
    #[inline]
    pub(crate) fn same_cull(&self, other: &View) -> bool {
        self.block == other.block && self.eye == other.eye && self.planes == other.planes
    }

    /// `aspect` is the target's width over its height.
    pub fn new(pose: &CameraPose, aspect: f32) -> View {
        View::moved(pose, aspect, &UNMOVED)
    }

    /// The same, with what is seen moved by `bob` first, in the view's own space (x to the
    /// right, y up, ahead at negative z; three rows of four): how the view sways with
    /// the player's steps and tilts when it is hurt, and how nausea warps it. What the
    /// view sees ([`Self::sees`]) is judged with it. (Vanilla's frustum leaves it out, but
    /// is first moved back until the blocks around the camera fit, which hides that.)
    pub fn moved(pose: &CameraPose, aspect: f32, bob: &[[f32; 4]; 3]) -> View {
        let block = pose.position.map(|c| c.floor() as i32);
        let offset = std::array::from_fn(|i| -(pose.position[i] - f64::from(block[i])) as f32);
        let [forward, right, up] = pose.axes();
        let g = 1.0 / (pose.fov.to_radians() / 2.0).tan();
        let gx = g / aspect;
        // From blocks around the eye to the view's space, then moved.
        let to_view = [right, up, forward.map(|c| -c)];
        let moved: [[f32; 4]; 3] = std::array::from_fn(|r| {
            std::array::from_fn(|c| {
                if c == 3 {
                    bob[r][3]
                } else {
                    (0..3).map(|k| bob[r][k] * to_view[k][c]).sum()
                }
            })
        });
        // Rows: x to the right, y down the target, the near plane's depth, and the
        // distance ahead to divide by.
        let rows = [
            moved[0].map(|c| gx * c),
            moved[1].map(|c| -g * c),
            [0.0, 0.0, 0.0, NEAR_PLANE],
            moved[2].map(|c| -c),
        ];
        let view_projection = std::array::from_fn(|i| rows[i % 4][i / 4]);
        // The point the moved view's space has at its origin: `moved` takes it to 0.
        let linear: [[f32; 3]; 3] = std::array::from_fn(|r| std::array::from_fn(|c| moved[r][c]));
        let centre = solve(linear, std::array::from_fn(|r| -moved[r][3])).unwrap_or([0.0; 3]);
        let eye = std::array::from_fn(|i| centre[i] - offset[i]);
        // What is on the target: across and down it no further from its middle than the
        // distance ahead, which is at least the near plane's.
        let side = |r: usize, sign: f32| std::array::from_fn(|c| rows[3][c] + sign * rows[r][c]);
        let mut near = rows[3];
        near[3] -= NEAR_PLANE;
        let planes = [
            side(0, 1.0),
            side(0, -1.0),
            side(1, -1.0),
            side(1, 1.0),
            near,
        ];
        View {
            block,
            offset,
            eye,
            view_projection,
            planes: cull_planes(planes, offset),
        }
    }

    /// The view of what is placed in the eye's own space (x to the right, y up, ahead at
    /// negative z, the eye at the origin), with a field of view of `fov` degrees from top
    /// to bottom: what vanilla's screen effects are drawn with (a fresh pose stack under
    /// the HUD's projection, `GameRenderer.render3dHud`).
    pub fn eye_space(fov: f32, aspect: f32) -> View {
        let g = 1.0 / (fov.to_radians() / 2.0).tan();
        let gx = g / aspect;
        // As [`Self::moved`]'s with the camera's axes the space's own.
        let rows = [
            [gx, 0.0, 0.0, 0.0],
            [0.0, -g, 0.0, 0.0],
            [0.0, 0.0, 0.0, NEAR_PLANE],
            [0.0, 0.0, -1.0, 0.0],
        ];
        let planes = [
            [gx, 0.0, -1.0, 0.0],
            [-gx, 0.0, -1.0, 0.0],
            [0.0, g, -1.0, 0.0],
            [0.0, -g, -1.0, 0.0],
            [0.0, 0.0, -1.0, -NEAR_PLANE],
        ];
        View {
            block: [0; 3],
            offset: [0.0; 3],
            eye: [0.0; 3],
            view_projection: std::array::from_fn(|i| rows[i % 4][i / 4]),
            planes: cull_planes(planes, [0.0; 3]),
        }
    }

    /// The view of a GUI's models on a target of `size` pixels: positions are pixels from
    /// the target's top left corner, and depths from 1000 behind the screen to 1000 before
    /// it (`GuiItemAtlas`'s projection). Everything is seen.
    pub fn gui(size: [f32; 2]) -> View {
        // Rows: x and y to clip space, the depth (nearer is greater), and no division.
        let rows = [
            [2.0 / size[0], 0.0, 0.0, -1.0],
            [0.0, 2.0 / size[1], 0.0, -1.0],
            [0.0, 0.0, 1.0 / 2000.0, 0.5],
            [0.0, 0.0, 0.0, 1.0],
        ];
        View {
            block: [0; 3],
            offset: [0.0; 3],
            eye: [0.0; 3],
            view_projection: std::array::from_fn(|i| rows[i % 4][i / 4]),
            planes: cull_planes([[0.0, 0.0, 0.0, 1.0]; 5], [0.0; 3]),
        }
    }

    /// Whether any of a box can be on screen. Its corners are in blocks from the
    /// camera's block. A box partly outside counts as seen.
    #[inline]
    pub fn sees(&self, min: [f32; 3], max: [f32; 3]) -> bool {
        let cx = min[0] + max[0];
        let cy = min[1] + max[1];
        let cz = min[2] + max[2];
        let ex = max[0] - min[0];
        let ey = max[1] - min[1];
        let ez = max[2] - min[2];
        for p in &self.planes {
            if cx * p.n[0]
                + cy * p.n[1]
                + cz * p.n[2]
                + ex * p.abs_n[0]
                + ey * p.abs_n[1]
                + ez * p.abs_n[2]
                + p.two_d
                < 0.0
            {
                return false;
            }
        }
        true
    }

    /// Whether any of a box can be on screen, given precomputed `sum = min + max` and
    /// `ext = max - min` (both in blocks from the camera's block).
    #[inline]
    pub fn sees_sum_ext(&self, sum: [f32; 3], ext: [f32; 3]) -> bool {
        for p in &self.planes {
            if sum[0] * p.n[0]
                + sum[1] * p.n[1]
                + sum[2] * p.n[2]
                + ext[0] * p.abs_n[0]
                + ext[1] * p.abs_n[1]
                + ext[2] * p.abs_n[2]
                + p.two_d
                < 0.0
            {
                return false;
            }
        }
        true
    }

    /// Bulk-tests `out_masks.len() * 8` section boxes against the 5 frustum planes in one
    /// SIMD pass (`avx2+fma` > `avx2` > `sse2` > scalar), writing one 8-bit visibility mask
    /// per 8-section chunk into `out_masks`. Amortizes feature detection, plane broadcasts,
    /// and `vzeroupper` across up to 4096 sections per call.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn cull_masks_8(
        &self,
        kx: &[i32],
        ky: &[i32],
        kz: &[i32],
        sx: &[f32],
        sy: &[f32],
        sz: &[f32],
        ex: &[f32],
        ey: &[f32],
        ez: &[f32],
        out_masks: &mut [u8],
    ) {
        let chunks = out_masks.len();
        if chunks == 0 {
            return;
        }
        let n = chunks * 8;
        assert!(
            kx.len() >= n
                && ky.len() >= n
                && kz.len() >= n
                && sx.len() >= n
                && sy.len() >= n
                && sz.len() >= n
                && ex.len() >= n
                && ey.len() >= n
                && ez.len() >= n
        );
        #[cfg(target_arch = "x86_64")]
        {
            if std::arch::is_x86_feature_detected!("avx2")
                && std::arch::is_x86_feature_detected!("fma")
            {
                // SAFETY: AVX2+FMA detected and all slice lengths verified >= chunks * 8.
                unsafe {
                    self.cull_masks_8_avx2_fma(kx, ky, kz, sx, sy, sz, ex, ey, ez, out_masks);
                }
                return;
            }
            if std::arch::is_x86_feature_detected!("avx2") {
                // SAFETY: AVX2 detected and all slice lengths verified >= chunks * 8.
                unsafe {
                    self.cull_masks_8_avx2(kx, ky, kz, sx, sy, sz, ex, ey, ez, out_masks);
                }
                return;
            }
            // SAFETY: SSE2 is guaranteed on x86_64 and slice lengths verified >= chunks * 8.
            unsafe {
                self.cull_masks_8_sse2(kx, ky, kz, sx, sy, sz, ex, ey, ez, out_masks);
            }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            for (c, out) in out_masks.iter_mut().enumerate() {
                let base = c * 8;
                *out = self.sees_batch_8_scalar(
                    kx[base..base + 8].try_into().unwrap(),
                    ky[base..base + 8].try_into().unwrap(),
                    kz[base..base + 8].try_into().unwrap(),
                    sx[base..base + 8].try_into().unwrap(),
                    sy[base..base + 8].try_into().unwrap(),
                    sz[base..base + 8].try_into().unwrap(),
                    ex[base..base + 8].try_into().unwrap(),
                    ey[base..base + 8].try_into().unwrap(),
                    ez[base..base + 8].try_into().unwrap(),
                );
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    #[allow(clippy::too_many_arguments)]
    unsafe fn cull_masks_8_avx2_fma(
        &self,
        kx: &[i32],
        ky: &[i32],
        kz: &[i32],
        sx: &[f32],
        sy: &[f32],
        sz: &[f32],
        ex: &[f32],
        ey: &[f32],
        ez: &[f32],
        out_masks: &mut [u8],
    ) {
        use std::arch::x86_64::*;
        // SAFETY: AVX2+FMA enabled and caller verified all slice lengths >= out_masks.len() * 8.
        unsafe {
            let bx = _mm256_set1_epi32(self.block[0]);
            let by = _mm256_set1_epi32(self.block[1]);
            let bz = _mm256_set1_epi32(self.block[2]);
            let two = _mm256_set1_ps(2.0);
            let zero = _mm256_setzero_ps();
            let planes: [[__m256; 7]; 5] = std::array::from_fn(|i| {
                let p = &self.planes[i];
                [
                    _mm256_set1_ps(p.n[0]),
                    _mm256_set1_ps(p.n[1]),
                    _mm256_set1_ps(p.n[2]),
                    _mm256_set1_ps(p.abs_n[0]),
                    _mm256_set1_ps(p.abs_n[1]),
                    _mm256_set1_ps(p.abs_n[2]),
                    _mm256_set1_ps(p.two_d),
                ]
            });
            for (c, out) in out_masks.iter_mut().enumerate() {
                let off = c * 8;
                let ox = _mm256_cvtepi32_ps(_mm256_sub_epi32(
                    _mm256_slli_epi32::<4>(_mm256_loadu_si256(kx.as_ptr().add(off).cast())),
                    bx,
                ));
                let oy = _mm256_cvtepi32_ps(_mm256_sub_epi32(
                    _mm256_slli_epi32::<4>(_mm256_loadu_si256(ky.as_ptr().add(off).cast())),
                    by,
                ));
                let oz = _mm256_cvtepi32_ps(_mm256_sub_epi32(
                    _mm256_slli_epi32::<4>(_mm256_loadu_si256(kz.as_ptr().add(off).cast())),
                    bz,
                ));
                let cx = _mm256_fmadd_ps(two, ox, _mm256_loadu_ps(sx.as_ptr().add(off)));
                let cy = _mm256_fmadd_ps(two, oy, _mm256_loadu_ps(sy.as_ptr().add(off)));
                let cz = _mm256_fmadd_ps(two, oz, _mm256_loadu_ps(sz.as_ptr().add(off)));
                let vex = _mm256_loadu_ps(ex.as_ptr().add(off));
                let vey = _mm256_loadu_ps(ey.as_ptr().add(off));
                let vez = _mm256_loadu_ps(ez.as_ptr().add(off));
                let mut alive = 0xFFu8;
                for p in &planes {
                    let s0 = _mm256_fmadd_ps(cx, p[0], p[6]);
                    let s1 = _mm256_fmadd_ps(cy, p[1], s0);
                    let s2 = _mm256_fmadd_ps(cz, p[2], s1);
                    let s3 = _mm256_fmadd_ps(vex, p[3], s2);
                    let s4 = _mm256_fmadd_ps(vey, p[4], s3);
                    let sum = _mm256_fmadd_ps(vez, p[5], s4);
                    let outside = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_LT_OQ>(sum, zero)) as u8;
                    alive &= !outside;
                    if alive == 0 {
                        break;
                    }
                }
                *out = alive;
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[allow(clippy::too_many_arguments)]
    unsafe fn cull_masks_8_avx2(
        &self,
        kx: &[i32],
        ky: &[i32],
        kz: &[i32],
        sx: &[f32],
        sy: &[f32],
        sz: &[f32],
        ex: &[f32],
        ey: &[f32],
        ez: &[f32],
        out_masks: &mut [u8],
    ) {
        for (c, out) in out_masks.iter_mut().enumerate() {
            let off = c * 8;
            // SAFETY: AVX2 enabled and caller verified slice lengths >= out_masks.len() * 8.
            *out = unsafe {
                self.sees_batch_8_avx2(
                    kx[off..off + 8].try_into().unwrap(),
                    ky[off..off + 8].try_into().unwrap(),
                    kz[off..off + 8].try_into().unwrap(),
                    sx[off..off + 8].try_into().unwrap(),
                    sy[off..off + 8].try_into().unwrap(),
                    sz[off..off + 8].try_into().unwrap(),
                    ex[off..off + 8].try_into().unwrap(),
                    ey[off..off + 8].try_into().unwrap(),
                    ez[off..off + 8].try_into().unwrap(),
                )
            };
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "sse2")]
    #[allow(clippy::too_many_arguments)]
    unsafe fn cull_masks_8_sse2(
        &self,
        kx: &[i32],
        ky: &[i32],
        kz: &[i32],
        sx: &[f32],
        sy: &[f32],
        sz: &[f32],
        ex: &[f32],
        ey: &[f32],
        ez: &[f32],
        out_masks: &mut [u8],
    ) {
        for (c, out) in out_masks.iter_mut().enumerate() {
            let off = c * 8;
            // SAFETY: SSE2 enabled and caller verified slice lengths >= out_masks.len() * 8.
            *out = unsafe {
                self.sees_batch_8_sse2(
                    kx[off..off + 8].try_into().unwrap(),
                    ky[off..off + 8].try_into().unwrap(),
                    kz[off..off + 8].try_into().unwrap(),
                    sx[off..off + 8].try_into().unwrap(),
                    sy[off..off + 8].try_into().unwrap(),
                    sz[off..off + 8].try_into().unwrap(),
                    ex[off..off + 8].try_into().unwrap(),
                    ey[off..off + 8].try_into().unwrap(),
                    ez[off..off + 8].try_into().unwrap(),
                )
            };
        }
    }

    /// Tests 8 section boxes simultaneously against the 5 frustum planes and returns an
    /// 8-bit mask of visible lanes (bit `i` set iff box `i` intersects the frustum).
    /// `kx/ky/kz` are section coordinates (`SectionKey`), `sx/sy/sz` are `bounds[0] + bounds[1]`,
    /// and `ex/ey/ez` are `bounds[1] - bounds[0]`.
    #[cfg(test)]
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sees_batch_8(
        &self,
        kx: &[i32; 8],
        ky: &[i32; 8],
        kz: &[i32; 8],
        sx: &[f32; 8],
        sy: &[f32; 8],
        sz: &[f32; 8],
        ex: &[f32; 8],
        ey: &[f32; 8],
        ez: &[f32; 8],
    ) -> u8 {
        #[cfg(target_arch = "x86_64")]
        {
            if std::arch::is_x86_feature_detected!("avx2") {
                // SAFETY: runtime AVX2 detection succeeded above.
                return unsafe {
                    self.sees_batch_8_avx2(kx, ky, kz, sx, sy, sz, ex, ey, ez)
                };
            }
            // SAFETY: SSE2 is guaranteed on all x86_64 targets.
            unsafe { self.sees_batch_8_sse2(kx, ky, kz, sx, sy, sz, ex, ey, ez) }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            self.sees_batch_8_scalar(kx, ky, kz, sx, sy, sz, ex, ey, ez)
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    #[allow(clippy::too_many_arguments)]
    fn sees_batch_8_scalar(
        &self,
        kx: &[i32; 8],
        ky: &[i32; 8],
        kz: &[i32; 8],
        sx: &[f32; 8],
        sy: &[f32; 8],
        sz: &[f32; 8],
        ex: &[f32; 8],
        ey: &[f32; 8],
        ez: &[f32; 8],
    ) -> u8 {
        let mut mask = 0u8;
        for i in 0..8 {
            let ox = ((kx[i] << 4) - self.block[0]) as f32;
            let oy = ((ky[i] << 4) - self.block[1]) as f32;
            let oz = ((kz[i] << 4) - self.block[2]) as f32;
            let sum = [2.0 * ox + sx[i], 2.0 * oy + sy[i], 2.0 * oz + sz[i]];
            let ext = [ex[i], ey[i], ez[i]];
            if self.sees_sum_ext(sum, ext) {
                mask |= 1u8 << i;
            }
        }
        mask
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[allow(clippy::too_many_arguments)]
    unsafe fn sees_batch_8_avx2(
        &self,
        kx: &[i32; 8],
        ky: &[i32; 8],
        kz: &[i32; 8],
        sx: &[f32; 8],
        sy: &[f32; 8],
        sz: &[f32; 8],
        ex: &[f32; 8],
        ey: &[f32; 8],
        ez: &[f32; 8],
    ) -> u8 {
        use std::arch::x86_64::*;
        // SAFETY: AVX2 enabled via target_feature; all input references are valid 8-element arrays.
        unsafe {
            let bx = _mm256_set1_epi32(self.block[0]);
            let by = _mm256_set1_epi32(self.block[1]);
            let bz = _mm256_set1_epi32(self.block[2]);
            let two = _mm256_set1_ps(2.0);
            let ox = _mm256_cvtepi32_ps(_mm256_sub_epi32(
                _mm256_slli_epi32::<4>(_mm256_loadu_si256(kx.as_ptr().cast())),
                bx,
            ));
            let oy = _mm256_cvtepi32_ps(_mm256_sub_epi32(
                _mm256_slli_epi32::<4>(_mm256_loadu_si256(ky.as_ptr().cast())),
                by,
            ));
            let oz = _mm256_cvtepi32_ps(_mm256_sub_epi32(
                _mm256_slli_epi32::<4>(_mm256_loadu_si256(kz.as_ptr().cast())),
                bz,
            ));
            let cx = _mm256_add_ps(_mm256_mul_ps(two, ox), _mm256_loadu_ps(sx.as_ptr()));
            let cy = _mm256_add_ps(_mm256_mul_ps(two, oy), _mm256_loadu_ps(sy.as_ptr()));
            let cz = _mm256_add_ps(_mm256_mul_ps(two, oz), _mm256_loadu_ps(sz.as_ptr()));
            let vex = _mm256_loadu_ps(ex.as_ptr());
            let vey = _mm256_loadu_ps(ey.as_ptr());
            let vez = _mm256_loadu_ps(ez.as_ptr());
            let zero = _mm256_setzero_ps();
            let mut alive = 0xFFu8;
            for p in &self.planes {
                let d0 = _mm256_add_ps(
                    _mm256_mul_ps(cx, _mm256_set1_ps(p.n[0])),
                    _mm256_mul_ps(cy, _mm256_set1_ps(p.n[1])),
                );
                let d1 = _mm256_add_ps(
                    _mm256_mul_ps(cz, _mm256_set1_ps(p.n[2])),
                    _mm256_mul_ps(vex, _mm256_set1_ps(p.abs_n[0])),
                );
                let d2 = _mm256_add_ps(
                    _mm256_mul_ps(vey, _mm256_set1_ps(p.abs_n[1])),
                    _mm256_mul_ps(vez, _mm256_set1_ps(p.abs_n[2])),
                );
                let sum = _mm256_add_ps(
                    _mm256_add_ps(d0, d1),
                    _mm256_add_ps(d2, _mm256_set1_ps(p.two_d)),
                );
                let outside = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_LT_OQ>(sum, zero)) as u8;
                alive &= !outside;
                if alive == 0 {
                    return 0;
                }
            }
            alive
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "sse2")]
    #[allow(clippy::too_many_arguments)]
    unsafe fn sees_batch_8_sse2(
        &self,
        kx: &[i32; 8],
        ky: &[i32; 8],
        kz: &[i32; 8],
        sx: &[f32; 8],
        sy: &[f32; 8],
        sz: &[f32; 8],
        ex: &[f32; 8],
        ey: &[f32; 8],
        ez: &[f32; 8],
    ) -> u8 {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 enabled via target_feature; halves read indices 0..4 and 4..8.
        unsafe {
            let mut out = 0u8;
            let bx = _mm_set1_epi32(self.block[0]);
            let by = _mm_set1_epi32(self.block[1]);
            let bz = _mm_set1_epi32(self.block[2]);
            let two = _mm_set1_ps(2.0);
            let zero = _mm_setzero_ps();
            for half in 0..2 {
                let off = half * 4;
                let ox = _mm_cvtepi32_ps(_mm_sub_epi32(
                    _mm_slli_epi32::<4>(_mm_loadu_si128(kx.as_ptr().add(off).cast())),
                    bx,
                ));
                let oy = _mm_cvtepi32_ps(_mm_sub_epi32(
                    _mm_slli_epi32::<4>(_mm_loadu_si128(ky.as_ptr().add(off).cast())),
                    by,
                ));
                let oz = _mm_cvtepi32_ps(_mm_sub_epi32(
                    _mm_slli_epi32::<4>(_mm_loadu_si128(kz.as_ptr().add(off).cast())),
                    bz,
                ));
                let cx = _mm_add_ps(_mm_mul_ps(two, ox), _mm_loadu_ps(sx.as_ptr().add(off)));
                let cy = _mm_add_ps(_mm_mul_ps(two, oy), _mm_loadu_ps(sy.as_ptr().add(off)));
                let cz = _mm_add_ps(_mm_mul_ps(two, oz), _mm_loadu_ps(sz.as_ptr().add(off)));
                let vex = _mm_loadu_ps(ex.as_ptr().add(off));
                let vey = _mm_loadu_ps(ey.as_ptr().add(off));
                let vez = _mm_loadu_ps(ez.as_ptr().add(off));
                let mut alive = 0x0Fu8;
                for p in &self.planes {
                    let d0 = _mm_add_ps(
                        _mm_mul_ps(cx, _mm_set1_ps(p.n[0])),
                        _mm_mul_ps(cy, _mm_set1_ps(p.n[1])),
                    );
                    let d1 = _mm_add_ps(
                        _mm_mul_ps(cz, _mm_set1_ps(p.n[2])),
                        _mm_mul_ps(vex, _mm_set1_ps(p.abs_n[0])),
                    );
                    let d2 = _mm_add_ps(
                        _mm_mul_ps(vey, _mm_set1_ps(p.abs_n[1])),
                        _mm_mul_ps(vez, _mm_set1_ps(p.abs_n[2])),
                    );
                    let sum = _mm_add_ps(
                        _mm_add_ps(d0, d1),
                        _mm_add_ps(d2, _mm_set1_ps(p.two_d)),
                    );
                    let outside = _mm_movemask_ps(_mm_cmplt_ps(sum, zero)) as u8;
                    alive &= !outside;
                    if alive == 0 {
                        break;
                    }
                }
                out |= alive << off;
            }
            out
        }
    }

    /// Whether the entire box lies strictly inside every frustum plane (so every point
    /// and sub-box inside it is guaranteed visible without per-item frustum checks).
    #[inline]
    pub fn sees_all(&self, min: [f32; 3], max: [f32; 3]) -> bool {
        let cx = min[0] + max[0];
        let cy = min[1] + max[1];
        let cz = min[2] + max[2];
        let ex = max[0] - min[0];
        let ey = max[1] - min[1];
        let ez = max[2] - min[2];
        for p in &self.planes {
            if cx * p.n[0]
                + cy * p.n[1]
                + cz * p.n[2]
                - ex * p.abs_n[0]
                - ey * p.abs_n[1]
                - ez * p.abs_n[2]
                + p.two_d
                < 0.0
            {
                return false;
            }
        }
        true
    }

    /// Where a point (in blocks from the eye) lands: x and y from -1 to 1 across the
    /// target (y down), and its depth; `None` behind the eye.
    pub fn project(&self, p: [f32; 3]) -> Option<[f32; 3]> {
        let m = &self.view_projection;
        let row = |r: usize| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r];
        let w = row(3);
        (w > 0.0).then(|| [row(0) / w, row(1) / w, row(2) / w])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(y_rot: f32, x_rot: f32) -> CameraPose {
        CameraPose {
            position: [0.0; 3],
            y_rot,
            x_rot,
            fov: 70.0,
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn the_eye_is_where_the_projection_has_its_centre_however_the_view_sways() {
        // Unmoved, the eye is the pose's own place in its block.
        let mut p = pose(30.0, 20.0);
        p.position = [10.25, 64.5, -3.75];
        let v = View::new(&p, 16.0 / 9.0);
        assert_eq!(v.block, [10, 64, -4]);
        assert_eq!(v.eye, [0.25, 0.5, 0.25]);
        // Swayed and tilted (as `bobView` and `bobHurt` move the view): the eye, given as
        // the shader gives positions (from the block, then `offset` added), is the one
        // point every ray through the screen starts from: its x, y and w are 0.
        for (angle, t) in [
            (0.0f32, [0.05f32, -0.03, 0.0]),
            (0.2, [0.01, 0.07, 0.02]),
            (-0.4, [-0.06, 0.0, 0.03]),
        ] {
            let (s, c) = angle.sin_cos();
            let bob = [[c, -s, 0.0, t[0]], [s, c, 0.0, t[1]], [0.0, 0.0, 1.0, t[2]]];
            let v = View::moved(&p, 16.0 / 9.0, &bob);
            let at: [f32; 3] = std::array::from_fn(|i| v.eye[i] + v.offset[i]);
            let m = v.view_projection;
            let row = |r: usize| m[r] * at[0] + m[4 + r] * at[1] + m[8 + r] * at[2] + m[12 + r];
            for r in [0, 1, 3] {
                assert!(
                    row(r).abs() < 1e-5,
                    "row {r} is {} for {angle} {t:?}",
                    row(r)
                );
            }
            // And it is not the unmoved eye.
            assert!(v.eye != [0.25, 0.5, 0.25]);
        }
    }

    #[test]
    fn the_eyes_own_space_is_a_camera_at_the_origin_looking_north() {
        // Yaw 180 looks north (-z) with east (+x) to its right: the eye's own space.
        let camera = View::new(&pose(180.0, 0.0), 16.0 / 9.0);
        let eye = View::eye_space(70.0, 16.0 / 9.0);
        for (a, b) in eye.view_projection.iter().zip(camera.view_projection) {
            assert!(
                close(*a, b),
                "{:?} vs {:?}",
                eye.view_projection,
                camera.view_projection
            );
        }
        for (a, b) in eye.planes.iter().zip(camera.planes.iter()) {
            let av = [a.n[0], a.n[1], a.n[2], a.abs_n[0], a.abs_n[1], a.abs_n[2], a.two_d];
            let bv = [b.n[0], b.n[1], b.n[2], b.abs_n[0], b.abs_n[1], b.abs_n[2], b.two_d];
            for (x, y) in av.into_iter().zip(bv) {
                assert!(close(x, y), "{:?} vs {:?}", eye.planes, camera.planes);
            }
        }
        assert_eq!(
            (eye.block, eye.offset, eye.eye),
            ([0; 3], [0.0; 3], [0.0; 3])
        );
        // Ahead is seen, behind is not.
        assert!(eye.sees([-0.1, -0.1, -5.0], [0.1, 0.1, -4.0]));
        assert!(!eye.sees([-0.1, -0.1, 4.0], [0.1, 0.1, 5.0]));
        assert!(
            eye.project([0.0, 0.0, -2.0])
                .is_some_and(|p| close(p[0], 0.0) && p[2] > 0.0)
        );
    }

    #[test]
    fn a_guis_view_is_in_pixels_and_sees_everything() {
        let v = View::gui([1920.0, 1080.0]);
        let clip = |p: [f32; 3]| {
            let m = v.view_projection;
            let row = |r: usize| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r];
            [row(0), row(1), row(2), row(3)]
        };
        // The corners of the target, and its middle at the screen's own depth.
        assert_eq!(clip([0.0, 0.0, 0.0]), [-1.0, -1.0, 0.5, 1.0]);
        assert_eq!(clip([1920.0, 1080.0, 0.0]), [1.0, 1.0, 0.5, 1.0]);
        // Nearer is greater, from 1000 behind the screen to 1000 before it.
        assert_eq!(clip([960.0, 540.0, 1000.0])[2], 1.0);
        assert_eq!(clip([960.0, 540.0, -1000.0])[2], 0.0);
        assert!(v.sees([-5000.0; 3], [-4000.0; 3]));
    }

    #[test]
    fn yaw_and_pitch_are_an_entitys() {
        // Yaw 0 looks south: a point to the south is in the middle of the target, one
        // to the west of it (-x... no: to its right, which is west) on the right half.
        let v = View::new(&pose(0.0, 0.0), 16.0 / 9.0);
        let centre = v.project([0.0, 0.0, 10.0]).unwrap();
        assert!(close(centre[0], 0.0) && close(centre[1], 0.0));
        assert!(v.project([0.0, 0.0, -10.0]).is_none());
        assert!(v.project([-1.0, 0.0, 10.0]).unwrap()[0] > 0.0);
        // Up in the world is up on the target, whose y points down.
        assert!(v.project([0.0, 1.0, 10.0]).unwrap()[1] < 0.0);
        // Yaw 90 looks west, yaw -90 east, yaw 180 north.
        for (yaw, ahead) in [
            (90.0, [-10.0, 0.0, 0.0]),
            (-90.0, [10.0, 0.0, 0.0]),
            (180.0, [0.0, 0.0, -10.0]),
        ] {
            let p = View::new(&pose(yaw, 0.0), 1.0).project(ahead).unwrap();
            assert!(close(p[0], 0.0) && close(p[1], 0.0), "yaw {yaw}: {p:?}");
        }
        // Pitch 90 looks down, -90 up.
        let down = View::new(&pose(0.0, 90.0), 1.0);
        assert!(close(down.project([0.0, -5.0, 0.0]).unwrap()[0], 0.0));
        assert!(down.project([0.0, 5.0, 0.0]).is_none());
        // Looking down while facing south, south is at the top of the target.
        assert!(down.project([0.0, -5.0, 1.0]).unwrap()[1] < 0.0);
    }

    #[test]
    fn a_moved_view_sees_everything_moved() {
        let p = pose(30.0, 10.0);
        // Unmoved, it is the view itself, to the bit where nothing is added.
        let plain = View::new(&p, 1.5);
        assert_eq!(View::moved(&p, 1.5, &UNMOVED), plain);
        // Sunk by a tenth of a block: what was at the middle is a tenth lower in the
        // view's space, which is up on... down the target.
        let sunk = View::moved(
            &p,
            1.5,
            &[
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, -0.1],
                [0.0, 0.0, 1.0, 0.0],
            ],
        );
        let [forward, _, up] = p.axes();
        let ahead = forward.map(|c| c * 4.0);
        let middle = sunk.project(ahead).unwrap();
        assert!(close(middle[0], 0.0) && middle[1] > 0.0);
        let raised: [f32; 3] = std::array::from_fn(|i| ahead[i] + up[i] * 0.1);
        let back = sunk.project(raised).unwrap();
        assert!(close(back[0], 0.0) && close(back[1], 0.0));
        // Rolled a quarter turn about the way ahead: what was to the right is below.
        let rolled = View::moved(
            &pose(0.0, 0.0),
            1.0,
            &[
                [0.0, -1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
        );
        let right = rolled.project([-1.0, 0.0, 5.0]).unwrap();
        assert!(close(right[0], 0.0) && right[1] < 0.0);
    }

    /// Whatever a tilted or warped view has on its target is seen by its frustum.
    #[test]
    fn the_frustum_moves_with_the_view() {
        let p = pose(30.0, 10.0);
        let (s, c) = 14.0_f32.to_radians().sin_cos();
        let tilted = [[c, -s, 0.0, 0.0], [s, c, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        // Nausea at its worst: narrower across, wider down, and the other way round.
        let warped =
            |x: f32, y: f32| [[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        for bob in [tilted, warped(0.6, 1.3), warped(1.3, 0.6)] {
            let v = View::moved(&p, 1.5, &bob);
            let (mut on, mut off) = (0, 0);
            for i in 0..40_i32.pow(3) {
                let at = [i % 40, i / 40 % 40, i / 1600].map(|k| (k - 20) as f32 + 0.5);
                let around: [f32; 3] = std::array::from_fn(|a| at[a] - v.offset[a]);
                let seen = v.sees(around.map(|k| k - 0.01), around.map(|k| k + 0.01));
                match v.project(at) {
                    Some([x, y, ..]) if x.abs() <= 1.0 && y.abs() <= 1.0 => {
                        assert!(seen, "{at:?} is at {x}, {y}");
                        on += 1;
                    }
                    Some([x, y, ..]) if x.abs() > 1.1 || y.abs() > 1.1 => {
                        assert!(!seen, "{at:?} is at {x}, {y}");
                        off += 1;
                    }
                    _ => {}
                }
            }
            assert!(on > 500 && off > 500, "{on} {off}");
        }
    }

    #[test]
    fn the_field_of_view_spans_the_targets_height() {
        let v = View::new(&pose(0.0, 0.0), 2.0);
        let t = 35.0_f32.to_radians().tan();
        let top = v.project([0.0, 10.0 * t, 10.0]).unwrap();
        assert!(close(top[1], -1.0));
        // Twice as wide as high: twice as far to the side reaches the edge.
        let side = v.project([-20.0 * t, 0.0, 10.0]).unwrap();
        assert!(close(side[0], 1.0));
    }

    #[test]
    fn depth_is_one_at_the_near_plane_and_falls_towards_zero() {
        let v = View::new(&pose(0.0, 0.0), 1.0);
        let depth = |z: f32| v.project([0.0, 0.0, z]).unwrap()[2];
        assert!(close(depth(NEAR_PLANE), 1.0));
        assert!(close(depth(1.0), 0.05));
        assert!(depth(10.0) > depth(100.0) && depth(100.0) > depth(10_000.0));
        assert!(depth(1.0e6) > 0.0);
        // Depth depends on the distance ahead only, not on where on the target.
        assert!(close(v.project([3.0, -2.0, 10.0]).unwrap()[2], depth(10.0)));
    }

    #[test]
    fn a_face_seen_from_its_front_is_counter_clockwise_on_the_target() {
        // A block's north face (it looks towards -z), in the bakery's vertex order,
        // seen from the north by a camera looking south.
        let v = View::new(&pose(0.0, 0.0), 1.0);
        let quad = [
            [1.0, 1.0, 5.0],
            [1.0, 0.0, 5.0],
            [0.0, 0.0, 5.0],
            [0.0, 1.0, 5.0],
        ];
        let p: Vec<[f32; 3]> = quad.iter().map(|c| v.project(*c).unwrap()).collect();
        // The first corner is at the top left (east is to the left of a camera looking
        // south), the second below it, the third to the right of that: round to the
        // left. In the target's coordinates (x right, y down) such a turn has a negative
        // cross product, and it is what Vulkan calls counter-clockwise.
        assert!(p[0][0] < 0.0 && p[0][1] < 0.0 && p[1][1] > p[0][1] && p[2][0] > p[1][0]);
        let cross = |a: usize, b: usize, c: usize| {
            (p[b][0] - p[a][0]) * (p[c][1] - p[a][1]) - (p[c][0] - p[a][0]) * (p[b][1] - p[a][1])
        };
        assert!(cross(0, 1, 2) < 0.0 && cross(0, 2, 3) < 0.0);
        // Seen from behind (a camera to the south of it looking north), it turns the
        // other way and is culled.
        let behind = View::new(
            &CameraPose {
                position: [0.0, 0.0, 10.0],
                y_rot: 180.0,
                x_rot: 0.0,
                fov: 70.0,
            },
            1.0,
        );
        let p: Vec<[f32; 3]> = quad
            .iter()
            .map(|c| behind.project([c[0], c[1], c[2] - 10.0]).unwrap())
            .collect();
        let cross =
            (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
        assert!(cross > 0.0);
    }

    #[test]
    fn the_camera_block_and_the_offset_make_the_eye() {
        let v = View::new(
            &CameraPose {
                position: [-0.25, 70.62, 1_000_000.5],
                y_rot: 0.0,
                x_rot: 0.0,
                fov: 70.0,
            },
            1.0,
        );
        assert_eq!(v.block, [-1, 70, 1_000_000]);
        assert!(close(v.offset[0], -0.75) && close(v.offset[1], -0.62));
        assert_eq!(v.offset[2], -0.5);
    }

    #[test]
    fn only_boxes_in_the_frustum_are_seen() {
        let v = View::new(
            &CameraPose {
                position: [0.5, 0.5, 0.5],
                y_rot: 0.0,
                x_rot: 0.0,
                fov: 70.0,
            },
            16.0 / 9.0,
        );
        let section = |x: f32, y: f32, z: f32| v.sees([x, y, z], [x + 16.0, y + 16.0, z + 16.0]);
        assert!(section(-8.0, -8.0, 16.0), "ahead");
        assert!(section(-8.0, -8.0, -8.0), "around the eye");
        assert!(!section(-8.0, -8.0, -48.0), "behind");
        assert!(!section(200.0, -8.0, 32.0), "far to the left");
        assert!(!section(-216.0, -8.0, 32.0), "far to the right");
        assert!(!section(-8.0, 200.0, 32.0), "far above");
        assert!(
            section(-8.0, -8.0, 4000.0),
            "far ahead: there is no far plane"
        );
        // A box that only pokes into the view counts.
        assert!(section(40.0, -8.0, 32.0));
        // Turned round, what was behind is ahead.
        let back = View::new(
            &CameraPose {
                position: [0.5, 0.5, 0.5],
                y_rot: 180.0,
                x_rot: 0.0,
                fov: 70.0,
            },
            16.0 / 9.0,
        );
        assert!(back.sees([-8.0, -8.0, -48.0], [8.0, 8.0, -32.0]));
        assert!(!back.sees([-8.0, -8.0, 16.0], [8.0, 8.0, 32.0]));
    }

    #[test]
    fn batch_frustum_cull_matches_scalar_sees() {
        let mut rng = 0x9E37_79B9_u32;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };
        for &(yaw, pitch) in &[(0.0, 0.0), (45.0, 20.0), (-125.0, -35.0), (180.0, 80.0)] {
            let v = View::new(
                &CameraPose {
                    position: [100.3, 64.7, -50.2],
                    y_rot: yaw,
                    x_rot: pitch,
                    fov: 70.0,
                },
                16.0 / 9.0,
            );
            for _ in 0..64 {
                let mut kx = [0i32; 8];
                let mut ky = [0i32; 8];
                let mut kz = [0i32; 8];
                let mut sx = [0f32; 8];
                let mut sy = [0f32; 8];
                let mut sz = [0f32; 8];
                let mut ex = [0f32; 8];
                let mut ey = [0f32; 8];
                let mut ez = [0f32; 8];
                let mut expected = 0u8;
                for i in 0..8 {
                    kx[i] = (next() % 33) as i32 - 10;
                    ky[i] = (next() % 17) as i32 - 4;
                    kz[i] = (next() % 33) as i32 - 20;
                    let b0 = [
                        (next() % 8) as f32 * 0.5,
                        (next() % 8) as f32 * 0.5,
                        (next() % 8) as f32 * 0.5,
                    ];
                    let b1 = [
                        b0[0] + 1.0 + (next() % 12) as f32,
                        b0[1] + 1.0 + (next() % 12) as f32,
                        b0[2] + 1.0 + (next() % 12) as f32,
                    ];
                    sx[i] = b0[0] + b1[0];
                    sy[i] = b0[1] + b1[1];
                    sz[i] = b0[2] + b1[2];
                    ex[i] = b1[0] - b0[0];
                    ey[i] = b1[1] - b0[1];
                    ez[i] = b1[2] - b0[2];
                    let ox = ((kx[i] << 4) - v.block[0]) as f32;
                    let oy = ((ky[i] << 4) - v.block[1]) as f32;
                    let oz = ((kz[i] << 4) - v.block[2]) as f32;
                    if v.sees(
                        [ox + b0[0], oy + b0[1], oz + b0[2]],
                        [ox + b1[0], oy + b1[1], oz + b1[2]],
                    ) {
                        expected |= 1u8 << i;
                    }
                }
                let actual = v.sees_batch_8(&kx, &ky, &kz, &sx, &sy, &sz, &ex, &ey, &ez);
                assert_eq!(actual, expected, "yaw={yaw} pitch={pitch}");
                let mut bulk = [0u8; 1];
                v.cull_masks_8(&kx, &ky, &kz, &sx, &sy, &sz, &ex, &ey, &ez, &mut bulk);
                assert_eq!(bulk[0], expected, "bulk yaw={yaw} pitch={pitch}");
            }
        }
    }
}
