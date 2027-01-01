//! The menus' backdrop: the background drawn into an off-screen image the size of the
//! window, and a blurred quarter-size copy, which glass shapes sample (sharp near their
//! rims, frosted inside). The background is static, so both are redrawn only when the
//! window size, the swapchain format or the background changes.

use ruthenium_gpu::{Encoder, Error, Pipelines, TextureId, TextureTable, vk};

use crate::pipelines::PipelineId;
use crate::{Background, BackgroundPart};

#[derive(Debug, Clone, Copy)]
struct Target {
    id: TextureId,
    extent: vk::Extent2D,
}

impl Target {
    fn new(
        textures: &mut TextureTable,
        format: vk::Format,
        extent: vk::Extent2D,
    ) -> Result<Target, Error> {
        let id = textures.create_target(format, extent)?;
        Ok(Target { id, extent })
    }

    fn texel(&self) -> [f32; 2] {
        [
            1.0 / self.extent.width as f32,
            1.0 / self.extent.height as f32,
        ]
    }
}

#[derive(Debug)]
pub(crate) struct Backdrop {
    scene: Target,
    a: Target,
    b: Target,
    format: vk::Format,
    extent: vk::Extent2D,
    /// The background the images hold, once drawn.
    drawn: Option<Background>,
    /// True once `a` has been rendered at least once (so its Vulkan layout is
    /// `SHADER_READ_ONLY_OPTIMAL` and safe to skip blur when no glass shapes exist).
    blurred_once: bool,
}

/// Radius (in quarter-res texels) of the mode-5 17-tap Gaussian filter plus bilinear tap
/// margin (`7.130435 + 1.0`, rounded up conservatively to 9 texels).
const BLUR_HALO: i32 = 9;
/// Quarter-res margin around glass bounds for `SAMPLER_LINEAR_CLAMP` sampling in `shape.frag`.
const GLASS_SAMPLE_PAD: i32 = 2;

/// Union screen-pixel bounds `[x0, y0, x1, y1]` of every visible frosted-glass shape,
/// expanded by each shape's refraction offset + AA fringe and clamped to `extent`.
/// Returns `None` if no glass shape is visible.
pub(crate) fn glass_bounds(
    shapes: &[ruthenium_ui::modern::Shape],
    extent: vk::Extent2D,
) -> Option<[f32; 4]> {
    let fw = extent.width as f32;
    let fh = extent.height as f32;
    let mut min_x = fw;
    let mut min_y = fh;
    let mut max_x = 0.0f32;
    let mut max_y = 0.0f32;
    for s in shapes {
        if !s.glass || s.image.is_some() || s.clip.opacity <= 0.0 {
            continue;
        }
        let x0 = s.rect[0].max(s.clip.rect[0]);
        let y0 = s.rect[1].max(s.clip.rect[1]);
        let x1 = s.rect[2].min(s.clip.rect[2]);
        let y1 = s.rect[3].min(s.clip.rect[3]);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        // Account for rim lensing (`-n * refraction * rim^2`) plus 2 px AA margin.
        let pad = s.refraction.abs() + 2.0;
        min_x = min_x.min((x0 - pad).max(0.0));
        min_y = min_y.min((y0 - pad).max(0.0));
        max_x = max_x.max((x1 + pad).min(fw));
        max_y = max_y.max((y1 + pad).min(fh));
    }
    (max_x > min_x && max_y > min_y).then_some([min_x, min_y, max_x, max_y])
}

/// The pixels `[x0, y0, x1, y1]` that the largest glass shape hides wholly: what shows
/// through glass is read from the backdrop's images, and never from what is drawn under it.
pub(crate) fn hidden_by_glass(shapes: &[ruthenium_ui::modern::Shape]) -> Option<[i32; 4]> {
    shapes
        .iter()
        .filter(|s| s.glass && s.image.is_none() && s.ring <= 0.0)
        .filter(|s| s.clip == ruthenium_ui::Clip::NONE)
        .map(|s| {
            // Within its smoothed edges, and between its rounded corners.
            let [x0, y0, x1, y1] = s.rect;
            let ends = s.radius.max(0.0) + 1.0;
            [
                (x0 + 1.0).ceil() as i32,
                (y0 + ends).ceil() as i32,
                (x1 - 1.0).floor() as i32,
                (y1 - ends).floor() as i32,
            ]
        })
        .filter(|[x0, y0, x1, y1]| x0 < x1 && y0 < y1)
        .max_by_key(|[x0, y0, x1, y1]| i64::from(x1 - x0) * i64::from(y1 - y0))
}

/// All of a target but `hole`, as rectangles that share no pixel (some may be empty).
pub(crate) fn around(hole: [i32; 4], target: vk::Extent2D) -> [[i32; 4]; 4] {
    let [x0, y0, x1, y1] = hole;
    let (w, h) = (target.width as i32, target.height as i32);
    [
        [0, 0, w, y0],
        [0, y0, x0, y1],
        [x1, y0, w, y1],
        [0, y1, w, h],
    ]
}

/// Computes per-pass quarter-res scissor rectangles `(downsample, horiz, vert)` for
/// blurring only the pixels sampled by `glass_rect` (full-res `[x0, y0, x1, y1]`).
/// Returns `None` when the expanded downsample region covers >= 75% of the quarter-res
/// target (full-screen pass is cheaper/simpler).
fn blur_scissors(
    glass_rect: [f32; 4],
    full: vk::Extent2D,
    small: vk::Extent2D,
) -> Option<([i32; 4], [i32; 4], [i32; 4])> {
    let (fw, fh) = (full.width.max(1) as f32, full.height.max(1) as f32);
    let (qw, qh) = (small.width as i32, small.height as i32);
    let qx0 = ((glass_rect[0] * qw as f32 / fw).floor() as i32 - GLASS_SAMPLE_PAD).clamp(0, qw);
    let qy0 = ((glass_rect[1] * qh as f32 / fh).floor() as i32 - GLASS_SAMPLE_PAD).clamp(0, qh);
    let qx1 = ((glass_rect[2] * qw as f32 / fw).ceil() as i32 + GLASS_SAMPLE_PAD).clamp(0, qw);
    let qy1 = ((glass_rect[3] * qh as f32 / fh).ceil() as i32 + GLASS_SAMPLE_PAD).clamp(0, qh);
    if qx1 <= qx0 || qy1 <= qy0 {
        return None;
    }
    let vert = [qx0, qy0, qx1, qy1];
    let horiz = [
        qx0,
        (qy0 - BLUR_HALO).max(0),
        qx1,
        (qy1 + BLUR_HALO).min(qh),
    ];
    let down = [
        (qx0 - BLUR_HALO).max(0),
        horiz[1],
        (qx1 + BLUR_HALO).min(qw),
        horiz[3],
    ];
    let down_area = (down[2] - down[0]) as u64 * (down[3] - down[1]) as u64;
    let total_area = qw as u64 * qh as u64;
    if down_area * 4 >= total_area * 3 {
        return None;
    }
    Some((down, horiz, vert))
}

fn quarter(e: vk::Extent2D) -> vk::Extent2D {
    vk::Extent2D {
        width: (e.width / 4).max(1),
        height: (e.height / 4).max(1),
    }
}

/// Bytes of `blur.frag`'s push constants.
const PUSH: usize = 40;

/// `blur.frag`'s push constants: what every mode has, with nothing graded.
fn blur_push(src: &Target, dir: [f32; 2], mode: u32) -> [u8; PUSH] {
    let mut b = [0u8; PUSH];
    let [tx, ty] = src.texel();
    for (i, v) in [tx, ty, dir[0], dir[1]].iter().enumerate() {
        b[i * 4..i * 4 + 4].copy_from_slice(&v.to_ne_bytes());
    }
    b[16..20].copy_from_slice(&src.id.index().to_ne_bytes());
    b[20..24].copy_from_slice(&mode.to_ne_bytes());
    b[24..28].copy_from_slice(&1f32.to_ne_bytes());
    b[28..32].copy_from_slice(&1f32.to_ne_bytes());
    b
}

/// How the world looks behind a menu, and the menu over it while it comes and goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Veil {
    /// How much of the world's colour is left, and how bright it is (1: as it is).
    pub saturation: f32,
    pub brightness: f32,
    /// How far the world is blurred, in pixels.
    pub blur: f32,
    /// How far the menu is blurred, in pixels, and how opaque it is.
    pub menu_blur: f32,
    pub menu_opacity: f32,
}

impl Veil {
    /// What the shapes' glass and the world's copy are graded by.
    pub fn grade(&self) -> [f32; 2] {
        [self.saturation, self.brightness]
    }

    /// Whether the menu has to be drawn apart, into a layer of its own.
    pub fn wants_layer(&self) -> bool {
        self.menu_blur > 0.0 || self.menu_opacity < 1.0
    }
}

/// Rounds of the layer's blur over its half-size image, and how wide one of them blurs
/// in that image's texels, at a step of one.
const LAYER_ROUNDS: usize = 2;
const LAYER_WIDTH: f32 = 2.0;
/// Below this many pixels the half-size image is too coarse: the sharp layer shows
/// through it, all of it at none.
const LAYER_COARSE: f32 = 4.0;

/// A menu drawn apart while it comes or goes: over nothing, and then blurred.
#[derive(Debug)]
pub(crate) struct Layer {
    full: Target,
    a: Target,
    b: Target,
    format: vk::Format,
    extent: vk::Extent2D,
}

impl Layer {
    /// Creates the images, as [`Backdrop::new`].
    pub fn new(
        textures: &mut TextureTable,
        format: vk::Format,
        extent: vk::Extent2D,
    ) -> Result<Layer, Error> {
        let half = vk::Extent2D {
            width: extent.width.div_ceil(2),
            height: extent.height.div_ceil(2),
        };
        let mut made: Vec<Target> = Vec::with_capacity(3);
        for size in [extent, half, half] {
            match Target::new(textures, format, size) {
                Ok(t) => made.push(t),
                Err(e) => {
                    for t in made {
                        textures.destroy(t.id);
                    }
                    return Err(e);
                }
            }
        }
        Ok(Layer {
            full: made[0],
            a: made[1],
            b: made[2],
            format,
            extent,
        })
    }

    pub fn destroy(self, textures: &mut TextureTable) {
        for t in [self.full, self.a, self.b] {
            textures.destroy(t.id);
        }
    }

    pub fn matches(&self, format: vk::Format, extent: vk::Extent2D) -> bool {
        self.format == format && self.extent == extent
    }

    /// What the menu is drawn into, cleared to nothing first.
    pub fn full(&self) -> TextureId {
        self.full.id
    }

    /// Blurs the menu, which has just been drawn, over `pixels`, in passes of its own.
    pub fn blur(
        &self,
        encoder: &mut Encoder<'_>,
        pipelines: &Pipelines,
        textures: &TextureTable,
        pixels: f32,
    ) {
        if pixels <= 0.0 {
            return;
        }
        // Pixels are half as many texels, spread over the rounds' widths.
        let step = pixels / (2.0 * LAYER_WIDTH * (LAYER_ROUNDS as f32).sqrt());
        let mut pass = |dst: &Target, push: &[u8]| {
            let mut pass = encoder.texture_pass(pipelines, textures, dst.id);
            // SAFETY: the push constants are blur.frag's, which reads no frame data; the
            // textures they name are the layer's other images, never the one drawn into.
            unsafe { pass.draw(PipelineId::Blur.index(), push, 3, 1) };
            pass.finish();
        };
        // Mode 1 with no step is one bilinear tap: at half the size, the mean of four.
        pass(&self.a, &blur_push(&self.full, [0.0, 0.0], 1));
        for _ in 0..LAYER_ROUNDS {
            pass(&self.b, &blur_push(&self.a, [step, 0.0], 1));
            pass(&self.a, &blur_push(&self.b, [0.0, step], 1));
        }
    }

    /// The image the layer's blurred side is read from: the half-size one if [`Self::blur`]
    /// drew it, else the sharp one. (Without a blur, as with Reduce Motion, the half-size
    /// image may never have been drawn, and an image never drawn may not be sampled, even
    /// at a weight of nothing.)
    fn soft_source(&self, veil: &Veil) -> &Target {
        if veil.menu_blur > 0.0 {
            &self.a
        } else {
            &self.full
        }
    }

    /// The push constants that lay it over the window ([`PipelineId::Layer`]).
    pub fn push(&self, veil: &Veil) -> [u8; PUSH] {
        let mut b = blur_push(&self.full, [veil.menu_opacity, 0.0], 4);
        let soft = (veil.menu_blur / LAYER_COARSE).clamp(0.0, 1.0);
        b[32..36].copy_from_slice(&self.soft_source(veil).id.index().to_ne_bytes());
        b[36..40].copy_from_slice(&soft.to_ne_bytes());
        b
    }
}

/// The items a menu shows over the world, drawn over nothing in a pass of their own
/// (one with a depth attachment, which the window's pass lacks while the world is
/// blurred behind a menu) and laid over the menu as its layer is.
#[derive(Debug)]
pub struct Icons {
    target: Target,
    format: vk::Format,
}

impl Icons {
    pub fn new(
        textures: &mut TextureTable,
        format: vk::Format,
        extent: vk::Extent2D,
    ) -> Result<Icons, Error> {
        Ok(Icons {
            target: Target::new(textures, format, extent)?,
            format,
        })
    }

    pub fn destroy(self, textures: &mut TextureTable) {
        textures.destroy(self.target.id);
    }

    pub fn matches(&self, format: vk::Format, extent: vk::Extent2D) -> bool {
        self.format == format && self.target.extent == extent
    }

    /// What the items are drawn into, cleared to nothing first.
    pub fn id(&self) -> TextureId {
        self.target.id
    }

    /// The push constants that lay them over the window ([`PipelineId::Layer`]), opaque
    /// and sharp.
    pub fn push(&self) -> [u8; PUSH] {
        let mut b = blur_push(&self.target, [1.0, 0.0], 4);
        b[32..36].copy_from_slice(&self.target.id.index().to_ne_bytes());
        b[36..40].copy_from_slice(&0f32.to_ne_bytes());
        b
    }
}

impl Backdrop {
    /// Creates the images. Call before the texture table's `begin_frame`, so this frame's
    /// set already holds them.
    pub fn new(
        textures: &mut TextureTable,
        format: vk::Format,
        extent: vk::Extent2D,
    ) -> Result<Backdrop, Error> {
        let scene = Target::new(textures, format, extent)?;
        let small = quarter(extent);
        let a = Target::new(textures, format, small);
        let b = a
            .as_ref()
            .ok()
            .map(|_| Target::new(textures, format, small));
        match (a, b) {
            (Ok(a), Some(Ok(b))) => Ok(Backdrop {
                scene,
                a,
                b,
                format,
                extent,
                drawn: None,
                blurred_once: false,
            }),
            (a, b) => {
                textures.destroy(scene.id);
                if let Ok(a) = &a {
                    textures.destroy(a.id);
                }
                Err(match (a, b) {
                    (Err(e), _) | (_, Some(Err(e))) => e,
                    _ => unreachable!(),
                })
            }
        }
    }

    pub fn destroy(self, textures: &mut TextureTable) {
        for t in [self.scene, self.a, self.b] {
            textures.destroy(t.id);
        }
    }

    pub fn matches(&self, format: vk::Format, extent: vk::Extent2D) -> bool {
        self.format == format && self.extent == extent
    }

    /// Whether the images hold `background`, so shapes may sample them.
    pub fn ready(&self, background: &Background) -> bool {
        self.drawn.as_ref() == Some(background)
    }

    /// The full-size image: what is behind the menus. The caller may draw it itself
    /// (the world) and then call [`Self::blur`].
    pub fn scene(&self) -> TextureId {
        self.scene.id
    }

    /// The push constants that copy the full-size image into the window, behind a menu
    /// as `veil` says.
    pub fn copy_push(&self, veil: Option<&Veil>) -> [u8; PUSH] {
        let Some(veil) = veil else {
            return blur_push(&self.scene, [0.0, 0.0], 2);
        };
        let mut b = blur_push(&self.scene, [veil.blur, 0.0], 3);
        b[24..28].copy_from_slice(&veil.saturation.to_ne_bytes());
        b[28..32].copy_from_slice(&veil.brightness.to_ne_bytes());
        b
    }

    /// `(scene, blurred)` texture indices.
    pub fn textures(&self) -> (TextureId, TextureId) {
        (self.scene.id, self.a.id)
    }

    /// Draws the background and blurs it, if it isn't drawn already, in passes of their
    /// own (so outside any other pass), in a frame begun after these images were created.
    /// Every image ends up ready for sampling. `pipelines` are for this backdrop's format.
    pub fn record(
        &mut self,
        encoder: &mut Encoder<'_>,
        pipelines: &Pipelines,
        textures: &TextureTable,
        background: &Background,
        stars: TextureId,
    ) {
        if self.ready(background) {
            return;
        }
        // The nebula into the small image, which the blur below draws over, then all of it.
        for (dst, part) in [
            (&self.b, BackgroundPart::Nebula),
            (&self.scene, BackgroundPart::Over(self.b.id)),
        ] {
            let mut pass = encoder.texture_pass(pipelines, textures, dst.id);
            // SAFETY: the push constants are background.frag's, which reads no frame data;
            // the textures it names are the starfield and the nebula's, drawn just before.
            unsafe {
                pass.draw(
                    PipelineId::Background.index(),
                    &background.push_constants(stars, part),
                    3,
                    1,
                )
            };
            pass.finish();
        }
        self.blur(encoder, pipelines, textures, None);
        self.drawn = Some(*background);
    }

    /// Blurs the full-size image, which has just been drawn into (and is ready for
    /// sampling), into the quarter-size one, in passes of their own. When `glass_rect` is
    /// `Some(Some(rect))`, each pass is scissored to the exact texel footprint needed by
    /// visible glass panels (falling back to full-screen when coverage is >= 75%). When
    /// `glass_rect` is `Some(None)` (no glass shapes visible this frame) and the blurred
    /// target has already been initialised, the three blur passes are skipped completely.
    pub fn blur(
        &mut self,
        encoder: &mut Encoder<'_>,
        pipelines: &Pipelines,
        textures: &TextureTable,
        glass_rect: Option<Option<[f32; 4]>>,
    ) {
        self.drawn = None;
        let scissors = match glass_rect {
            Some(None) if self.blurred_once => return,
            Some(Some(rect)) if self.blurred_once => {
                blur_scissors(rect, self.extent, self.a.extent)
            }
            _ => None,
        };
        let mut pass =
            |dst: &Target, pipeline: PipelineId, push: &[u8], scissor: Option<[i32; 4]>| {
                let mut pass = encoder.texture_pass(pipelines, textures, dst.id);
                if let Some(rect) = scissor
                    && !pass.set_scissor(rect)
                {
                    pass.finish();
                    return;
                }
                // SAFETY: the push constants are blur.frag's, which reads no frame data; the
                // textures they name are the backdrop's other images, never the one drawn
                // into.
                unsafe { pass.draw(pipeline.index(), push, 3, 1) };
                pass.finish();
            };
        let (s_down, s_h, s_v) = match scissors {
            Some((d, h, v)) => (Some(d), Some(h), Some(v)),
            None => (None, None, None),
        };
        pass(
            &self.a,
            PipelineId::Blur,
            &blur_push(&self.scene, [0.0, 0.0], 0),
            s_down,
        );
        // Mode 5 is the exact 17-tap self-convolution of mode 1, collapsing the former two
        // 9-tap H+V rounds (4 passes + 4 barriers) into one separable H+V pass (2 passes).
        pass(
            &self.b,
            PipelineId::Blur,
            &blur_push(&self.a, [1.0, 0.0], 5),
            s_h,
        );
        pass(
            &self.a,
            PipelineId::Blur,
            &blur_push(&self.b, [0.0, 1.0], 5),
            s_v,
        );
        self.blurred_once = true;
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Veil = Veil {
        saturation: 1.0,
        brightness: 1.0,
        blur: 0.0,
        menu_blur: 0.0,
        menu_opacity: 1.0,
    };

    #[test]
    fn a_menu_is_drawn_apart_only_while_it_comes_or_goes() {
        assert!(!PLAIN.wants_layer());
        let coming = Veil {
            menu_blur: 3.0,
            ..PLAIN
        };
        let faint = Veil {
            menu_opacity: 0.5,
            ..PLAIN
        };
        assert!(coming.wants_layer() && faint.wants_layer());
    }

    fn target(index: u32) -> Target {
        Target {
            id: TextureId::MISSING,
            extent: vk::Extent2D {
                width: 4 * index,
                height: 2,
            },
        }
    }

    fn layer() -> Layer {
        Layer {
            full: target(2),
            a: target(1),
            b: target(1),
            format: vk::Format::B8G8R8A8_UNORM,
            extent: vk::Extent2D {
                width: 8,
                height: 2,
            },
        }
    }

    #[test]
    fn glass_blur_scissors_expand_footprint_and_fallback_when_large() {
        let full = vk::Extent2D {
            width: 1920,
            height: 1080,
        };
        let small = quarter(full); // 480x270
        let make = |rect: [f32; 4], glass: bool, refraction: f32| ruthenium_ui::modern::Shape {
            rect,
            fill: [0.0; 4],
            radius: 8.0,
            glass,
            highlight: 0.0,
            refraction,
            bevel: 0.0,
            image: None,
            ring: 0.0,
            paint: None,
            clip: ruthenium_ui::Clip::NONE,
        };
        let pill = make([800.0, 400.0, 1120.0, 680.0], true, 6.0);
        let flat = make([0.0, 0.0, 1920.0, 1080.0], false, 0.0);
        let bounds = glass_bounds(&[flat, pill], full).unwrap();
        assert_eq!(bounds, [792.0, 392.0, 1128.0, 688.0]);
        let (down, horiz, vert) = blur_scissors(bounds, full, small).unwrap();
        // Vert covers quarter-res [196, 96, 284, 174]; horiz adds +-9 Y; down adds +-9 X.
        assert_eq!(vert, [196, 96, 284, 174]);
        assert_eq!(horiz, [196, 87, 284, 183]);
        assert_eq!(down, [187, 87, 293, 183]);
        // Full-screen glass falls back to un-scissored pass.
        assert!(blur_scissors([0.0, 0.0, 1920.0, 1080.0], full, small).is_none());
        // No glass shapes returns None.
        let flat_only = make([0.0, 0.0, 500.0, 500.0], false, 0.0);
        assert!(glass_bounds(&[flat_only], full).is_none());
    }

    #[test]
    fn only_what_glass_covers_wholly_is_left_out_of_the_copy() {
        let target = vk::Extent2D {
            width: 90,
            height: 70,
        };
        let window = ruthenium_ui::modern::Shape {
            rect: [9.6, 8.3, 78.2, 61.9],
            fill: [0.0, 0.0, 0.0, 0.46],
            radius: 12.5,
            glass: true,
            highlight: 0.6,
            refraction: 6.0,
            bevel: 4.0,
            image: None,
            ring: 0.0,
            paint: None,
            clip: ruthenium_ui::Clip::NONE,
        };
        let pill = ruthenium_ui::modern::Shape {
            rect: [20.0, 20.0, 40.0, 30.0],
            radius: 5.0,
            ..window
        };
        // `shape.frag`'s coverage at a pixel's middle.
        let coverage = |x: i32, y: i32| {
            let [x0, y0, x1, y1] = window.rect;
            let q = [
                (x as f32 + 0.5 - (x0 + x1) / 2.0).abs() - (x1 - x0) / 2.0 + window.radius,
                (y as f32 + 0.5 - (y0 + y1) / 2.0).abs() - (y1 - y0) / 2.0 + window.radius,
            ];
            let d = q[0].max(0.0).hypot(q[1].max(0.0)) + q[0].max(q[1]).min(0.0) - window.radius;
            (0.5 - d).clamp(0.0, 1.0)
        };
        let hole = hidden_by_glass(&[pill, window, pill]).unwrap();
        let within = |[x0, y0, x1, y1]: [i32; 4], x: i32, y: i32| {
            (x0..x1).contains(&x) && (y0..y1).contains(&y)
        };
        for (x, y) in (0..70).flat_map(|y| (0..90).map(move |x| (x, y))) {
            let copied = around(hole, target)
                .into_iter()
                .filter(|r| within(*r, x, y))
                .count();
            let hidden = within(hole, x, y);
            assert_eq!(copied, usize::from(!hidden), "{x}, {y}");
            assert!(!hidden || coverage(x, y) == 1.0, "{x}, {y}");
        }
        // With nothing hidden the first draw left is the whole target.
        let whole: Vec<_> = around([0; 4], target)
            .into_iter()
            .filter(|[x0, y0, x1, y1]| x0 < x1 && y0 < y1)
            .collect();
        assert_eq!(whole, [[0, 0, 90, 70]]);

        // What lies under these shows, at least in part.
        let clip = |clip| ruthenium_ui::modern::Shape { clip, ..window };
        let shown = [
            clip(ruthenium_ui::Clip {
                opacity: 0.99,
                ..ruthenium_ui::Clip::NONE
            }),
            clip(ruthenium_ui::Clip::rect([0.0, 0.0, 50.0, 50.0])),
            ruthenium_ui::modern::Shape {
                glass: false,
                ..window
            },
            ruthenium_ui::modern::Shape {
                ring: 2.0,
                ..window
            },
            ruthenium_ui::modern::Shape {
                radius: 40.0,
                ..window
            },
        ];
        assert_eq!(hidden_by_glass(&shown), None);
    }

    #[test]
    fn push_constants_are_laid_out_as_the_shader_says() {
        let layer = layer();
        let float = |b: &[u8], at: usize| f32::from_ne_bytes(b[at..at + 4].try_into().unwrap());
        let mode = |b: &[u8]| u32::from_ne_bytes(b[20..24].try_into().unwrap());
        let b = layer.push(&Veil {
            menu_blur: 1.0,
            menu_opacity: 0.5,
            ..PLAIN
        });
        assert_eq!((float(&b, 0), float(&b, 4)), (0.125, 0.5));
        assert_eq!((float(&b, 8), mode(&b), float(&b, 36)), (0.5, 4, 0.25));
        // As blurred as it gets, and not at all.
        let soft = |menu_blur| float(&layer.push(&Veil { menu_blur, ..PLAIN }), 36);
        assert_eq!([soft(0.0), soft(20.0)], [0.0, 1.0]);
        let backdrop = Backdrop {
            scene: target(1),
            a: target(1),
            b: target(1),
            format: vk::Format::B8G8R8A8_UNORM,
            extent: vk::Extent2D {
                width: 4,
                height: 2,
            },
            drawn: None,
            blurred_once: false,
        };
        assert_eq!(mode(&backdrop.copy_push(None)), 2);
        let b = backdrop.copy_push(Some(&Veil {
            saturation: 0.25,
            brightness: 0.75,
            blur: 2.0,
            ..PLAIN
        }));
        assert_eq!(
            (mode(&b), float(&b, 8), float(&b, 24), float(&b, 28)),
            (3, 2.0, 0.25, 0.75)
        );
    }

    #[test]
    fn an_unblurred_layer_reads_no_image_it_did_not_draw() {
        // Reduce Motion fades the menu without a blur: the half-size image is never drawn
        // (it is undefined, and may not be sampled), so the sharp one stands in for it.
        let layer = layer();
        let fading = Veil {
            menu_opacity: 0.5,
            ..PLAIN
        };
        assert!(std::ptr::eq(layer.soft_source(&fading), &layer.full));
        let blurred = Veil {
            menu_blur: 0.5,
            ..fading
        };
        assert!(std::ptr::eq(layer.soft_source(&blurred), &layer.a));
    }

    #[test]
    fn push_constants_fit_what_the_shaders_declare() {
        let block = |source: &str| {
            let at = source.find("uniform Push").unwrap();
            let body = &source[at..];
            let body = &body[body.find('{').unwrap() + 1..body.find('}').unwrap()];
            body.lines()
                .filter_map(|l| l.split_whitespace().next())
                .map(|t| match t {
                    "vec2" => 8,
                    "uint" | "float" => 4,
                    _ => 0,
                })
                .sum::<usize>()
        };
        let blur = include_str!("../../ruthenium-shaders/glsl/blur.frag");
        assert_eq!(block(blur), PUSH);
        let shape = include_str!("../../ruthenium-shaders/glsl/shape.frag");
        assert_eq!(block(shape), crate::SHAPE_PUSH);
    }
}
