//! Vanilla's camera overlays (`Hud.extractCameraOverlays`, Hud.java:270-310), laid out
//! in GUI units: what is drawn over the world before the crosshair and the rest of the
//! HUD, after the vignette. In first person, the spyglass's scope while scoping
//! (`extractSpyglassOverlay`), else the picture of anything worn whose `equippable`
//! names a `camera_overlay` (a carved pumpkin's blur); in any view, the powder snow
//! outline while freezing; and a nether portal's swirl, or else Nausea's green glow when
//! the Distortion Effects option is under 100% (the view's warp, which the option
//! scales, is the renderer's).
//!
//! Each picture is the resource pack's (`textures/misc/*.png`, the portal block's
//! particle sprite), so a pack changes them; the renderer finds them by
//! [`OverlayPicture`].

use std::sync::Arc;

use ruthenium_javamath::mth;

/// The spyglass's scope (`SPYGLASS_SCOPE_LOCATION`).
pub const SCOPE_TEXTURE: &str = "minecraft:textures/misc/spyglass_scope.png";
/// The frost at the edges of the view (`POWDER_SNOW_OUTLINE_LOCATION`).
pub const POWDER_SNOW_TEXTURE: &str = "minecraft:textures/misc/powder_snow_outline.png";
/// Nausea's glow (`NAUSEA_LOCATION`).
pub const NAUSEA_TEXTURE: &str = "minecraft:textures/misc/nausea.png";
/// The overlay a carved pumpkin names (its `equippable`'s default `camera_overlay`).
pub const PUMPKIN_OVERLAY: &str = "minecraft:misc/pumpkinblur";
/// The block whose particle picture the portal overlay is (`getParticleMaterial` of
/// `Blocks.NETHER_PORTAL.defaultBlockState()`).
pub const PORTAL_BLOCK: &str = "minecraft:nether_portal";

/// `PORTAL_OVERLAY_ALPHA_MIN`.
const PORTAL_ALPHA_MIN: f32 = 0.2;
/// What the scope grows to, and where it starts each time the spyglass is raised.
const SCOPE_FULL: f32 = 1.125;
const SCOPE_START: f32 = 0.5;
/// `fill`'s black, around the scope.
const BLACK: u32 = 0xFF00_0000;

/// The file a `camera_overlay` id names (`withPath(p -> "textures/" + p + ".png")`):
/// `minecraft:misc/pumpkinblur` is `minecraft:textures/misc/pumpkinblur.png`. `None`
/// for an id that is not one.
pub fn overlay_texture_path(id: &str) -> Option<String> {
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    if namespace.is_empty() || path.is_empty() {
        return None;
    }
    Some(format!("{namespace}:textures/{path}.png"))
}

/// The picture an overlay quad is drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayPicture {
    /// [`SCOPE_TEXTURE`].
    Scope,
    /// The camera overlay of the worn stack at this index of [`OverlayState::worn`].
    Worn(usize),
    /// [`POWDER_SNOW_TEXTURE`].
    PowderSnow,
    /// The nether portal's particle sprite, in the block atlas (its `uv` is the
    /// sprite's own corners).
    Portal,
    /// [`NAUSEA_TEXTURE`].
    Nausea,
    /// No picture: a plain fill (the black around the scope).
    Fill,
}

/// How an overlay quad is laid over what is behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayBlend {
    /// `GUI_TEXTURED` and `GUI`: straight alpha.
    Translucent,
    /// `GUI_NAUSEA_OVERLAY`: added (`BlendFunction.ADDITIVE`, one and one).
    Additive,
}

/// One quad of the camera overlays, in GUI units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayQuad {
    pub picture: OverlayPicture,
    /// `x0, y0, x1, y1`.
    pub rect: [f32; 4],
    /// `u0, v0, u1, v1` in the picture (for [`OverlayPicture::Portal`], 0 to 1 across
    /// the sprite).
    pub uv: [f32; 4],
    /// `0xAARRGGBB`, multiplied with the picture.
    pub color: u32,
    pub blend: OverlayBlend,
}

/// `Hud.scopeScale`: how far the scope has grown since the spyglass was raised. It
/// eases toward 1.125 every frame by half the frame's ticks (`getGameTimeDeltaTicks`),
/// and starts again from 0.5 every frame of first person without scoping; in third
/// person it keeps easing, so the scope is already grown when the view goes back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScopeScale {
    pub scale: f32,
    /// `DeltaTracker.Timer.lastMs`: the clock (milliseconds) at the last frame.
    last_millis: Option<i64>,
}

impl Default for ScopeScale {
    /// A new HUD's: 0 (a field never set).
    fn default() -> ScopeScale {
        ScopeScale {
            scale: 0.0,
            last_millis: None,
        }
    }
}

impl ScopeScale {
    /// `advanceGameTime`'s `deltaTicks`: the frame's whole milliseconds since the last
    /// one, over the milliseconds a tick takes (`getTickTargetMillis`: the server's
    /// tick, but never under 50, and 50 while the game is frozen).
    pub fn scope_delta_ticks(&mut self, millis: i64, tick_rate: f32, runs_normally: bool) -> f32 {
        let elapsed = self.last_millis.map_or(0, |last| millis - last);
        self.last_millis = Some(millis);
        let default = 1000.0f32 / 20.0;
        let target = if runs_normally {
            default.max(1000.0 / tick_rate)
        } else {
            default
        };
        elapsed as f32 / target
    }

    /// One frame of it (Hud.java:276-283): eased on by `delta_ticks`; the scale the
    /// scope is drawn at while scoping in first person, else `None` (and, in first
    /// person, back to its start).
    pub fn scope_frame(
        &mut self,
        delta_ticks: f32,
        first_person: bool,
        scoping: bool,
    ) -> Option<f32> {
        self.scale = mth::lerp(0.5 * delta_ticks, self.scale, SCOPE_FULL);
        if !first_person {
            return None;
        }
        if scoping {
            Some(self.scale)
        } else {
            self.scale = SCOPE_START;
            None
        }
    }
}

/// What the camera overlays are laid out from, for one frame.
#[derive(Debug, Clone, Copy)]
pub struct OverlayState<'a> {
    /// The GUI's size (`guiWidth`, `guiHeight`).
    pub width: i32,
    pub height: i32,
    /// The camera is in the eyes (`CameraType.isFirstPerson`).
    pub first_person: bool,
    /// The scope's scale this frame ([`ScopeScale::scope_frame`]): `Some` while it is
    /// drawn, in place of anything worn.
    pub scope: Option<f32>,
    /// The worn stacks' camera overlays, in `EquipmentSlot` order.
    pub worn: &'a [Arc<str>],
    /// `getPercentFrozen`: drawn above 0 (`getTicksFrozen() > 0`).
    pub frozen: f32,
    /// The portal effect's intensity between the last two ticks
    /// (`oPortalEffectIntensity` to `portalEffectIntensity`).
    pub portal: f32,
    /// `getEffectBlendFactor(NAUSEA)` between the last two ticks.
    pub nausea: f32,
    /// The Distortion Effects option (`screenEffectScale`), 0 to 1.
    pub distortion: f32,
}

/// `ARGB.as8BitChannel`: `Mth.floor(v * 255)`.
fn channel(v: f32) -> u32 {
    mth::floor_f32(v * 255.0) as u32 & 0xFF
}

/// `ARGB.white(alpha)`.
fn white(alpha: f32) -> u32 {
    channel(alpha) << 24 | 0x00FF_FFFF
}

/// `fill`: the rectangle between two corners, whichever way round they are given.
fn fill(x0: i32, y0: i32, x1: i32, y1: i32) -> [f32; 4] {
    [
        x0.min(x1) as f32,
        y0.min(y1) as f32,
        x0.max(x1) as f32,
        y0.max(y1) as f32,
    ]
}

/// The whole GUI.
fn whole(s: &OverlayState<'_>) -> [f32; 4] {
    [0.0, 0.0, s.width as f32, s.height as f32]
}

/// `extractSpyglassOverlay` (Hud.java:1036): the scope, a square as large as the
/// GUI's short side times `scale`, centred, and black around it.
pub fn overlay_scope(width: i32, height: i32, scale: f32, out: &mut Vec<OverlayQuad>) {
    let src = width.min(height) as f32;
    let ratio = (width as f32 / src).min(height as f32 / src) * scale;
    let w = mth::floor_f32(src * ratio);
    let h = mth::floor_f32(src * ratio);
    let left = (width - w) / 2;
    let top = (height - h) / 2;
    let right = left + w;
    let bottom = top + h;
    out.push(OverlayQuad {
        picture: OverlayPicture::Scope,
        rect: [left as f32, top as f32, right as f32, bottom as f32],
        uv: [0.0, 0.0, 1.0, 1.0],
        color: u32::MAX,
        blend: OverlayBlend::Translucent,
    });
    for rect in [
        fill(0, bottom, width, height),
        fill(0, 0, width, top),
        fill(0, top, left, bottom),
        fill(right, top, width, bottom),
    ] {
        out.push(OverlayQuad {
            picture: OverlayPicture::Fill,
            rect,
            uv: [0.0; 4],
            color: BLACK,
            blend: OverlayBlend::Translucent,
        });
    }
}

/// `extractPortalOverlay`'s alpha (Hud.java:1100): under 1, the intensity to the
/// fourth power, lifted to at least 0.2.
pub fn overlay_portal_alpha(intensity: f32) -> f32 {
    let mut alpha = intensity;
    if alpha < 1.0 {
        alpha *= alpha;
        alpha *= alpha;
        alpha = alpha * (1.0 - PORTAL_ALPHA_MIN) + PORTAL_ALPHA_MIN;
    }
    alpha
}

/// `extractConfusionOverlay` (Hud.java:1112): the glow, from twice the GUI's size at
/// the least `strength` down to the GUI's own at full, centred, its colour the
/// strength's share of a dim green.
pub fn overlay_confusion(width: i32, height: i32, strength: f32) -> OverlayQuad {
    let size = mth::lerp(strength, 2.0, 1.0);
    let (cx, cy) = (width as f32 / 2.0, height as f32 / 2.0);
    // translate(c), scale(size), translate(-c), as the pose's floats take a corner.
    let x = |v: f32| cx + size * (v - cx);
    let y = |v: f32| cy + size * (v - cy);
    let color = 0xFF00_0000
        | channel(0.2 * strength) << 16
        | channel(0.4 * strength) << 8
        | channel(0.2 * strength);
    OverlayQuad {
        picture: OverlayPicture::Nausea,
        rect: [x(0.0), y(0.0), x(width as f32), y(height as f32)],
        uv: [0.0, 0.0, 1.0, 1.0],
        color,
        blend: OverlayBlend::Additive,
    }
}

/// The frame's camera overlays after the vignette, in the order they are drawn.
pub fn overlay_quads(s: &OverlayState<'_>, out: &mut Vec<OverlayQuad>) {
    out.clear();
    if s.width <= 0 || s.height <= 0 {
        return;
    }
    if s.first_person {
        if let Some(scale) = s.scope {
            overlay_scope(s.width, s.height, scale, out);
        } else {
            // `extractTextureOverlay(..., 1.0F)` for each.
            out.extend((0..s.worn.len()).map(|i| OverlayQuad {
                picture: OverlayPicture::Worn(i),
                rect: whole(s),
                uv: [0.0, 0.0, 1.0, 1.0],
                color: white(1.0),
                blend: OverlayBlend::Translucent,
            }));
        }
    }
    if s.frozen > 0.0 {
        out.push(OverlayQuad {
            picture: OverlayPicture::PowderSnow,
            rect: whole(s),
            uv: [0.0, 0.0, 1.0, 1.0],
            color: white(s.frozen),
            blend: OverlayBlend::Translucent,
        });
    }
    if s.portal > 0.0 {
        out.push(OverlayQuad {
            picture: OverlayPicture::Portal,
            rect: whole(s),
            uv: [0.0, 0.0, 1.0, 1.0],
            color: white(overlay_portal_alpha(s.portal)),
            blend: OverlayBlend::Translucent,
        });
    } else if s.nausea > 0.0 && s.distortion < 1.0 {
        out.push(overlay_confusion(
            s.width,
            s.height,
            s.nausea * (1.0 - s.distortion),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud::camera_overlays_golden::{FRAMES, PORTAL};

    fn picture_name(q: &OverlayQuad, worn: &[Arc<str>]) -> String {
        match q.picture {
            OverlayPicture::Scope => SCOPE_TEXTURE.to_owned(),
            OverlayPicture::Worn(i) => overlay_texture_path(&worn[i]).unwrap(),
            OverlayPicture::PowderSnow => POWDER_SNOW_TEXTURE.to_owned(),
            OverlayPicture::Nausea => NAUSEA_TEXTURE.to_owned(),
            OverlayPicture::Portal => "portal".to_owned(),
            OverlayPicture::Fill => "fill".to_owned(),
        }
    }

    /// Frame after frame, what is drawn is what 26.3's own `Hud.extractCameraOverlays`
    /// drew for the same frames: the scope as it grows (and starts over, and keeps
    /// growing in third person), the black around it at every GUI size, what is worn in
    /// its own slot, frost, the portal's swirl over Nausea's glow, the glow only under
    /// Distortion Effects of 100%, and nothing of the first person's in third person.
    #[test]
    fn the_overlays_are_vanillas_frame_after_frame() {
        let mut scope = ScopeScale::default();
        let mut out = Vec::new();
        let mut shown = [0usize; 6];
        for (n, f) in FRAMES.iter().enumerate() {
            let worn: Vec<Arc<str>> = f.worn.iter().map(|w| Arc::from(*w)).collect();
            let s = OverlayState {
                width: f.gui.0,
                height: f.gui.1,
                first_person: f.first_person,
                scope: scope.scope_frame(f.delta_ticks, f.first_person, f.scoping),
                worn: &worn,
                // `getPercentFrozen`, as the HUD's record takes it.
                frozen: f.ticks_frozen.min(140) as f32 / 140.0,
                portal: mth::lerp(f.partial, f.portal[0], f.portal[1]),
                nausea: f.nausea,
                distortion: f.distortion,
            };
            overlay_quads(&s, &mut out);
            assert_eq!(out.len(), f.drawn.len(), "frame {n}: {out:?}");
            for (q, (name, corners, uv, color)) in out.iter().zip(f.drawn) {
                assert_eq!(picture_name(q, &worn), *name, "frame {n}");
                // A fill's corners either way round (`fill` swaps them).
                let want = if *name == "fill" {
                    let [x0, y0, x1, y1] = *corners;
                    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
                } else {
                    *corners
                };
                for (a, b) in q.rect.iter().zip(want) {
                    assert!(
                        (a - b).abs() < 1e-3,
                        "frame {n} {name}: {:?} vs {want:?}",
                        q.rect
                    );
                }
                if *name != "fill" {
                    assert_eq!(q.uv, *uv, "frame {n} {name}");
                }
                assert_eq!(q.color, *color, "frame {n} {name}: {:08X}", q.color);
                assert_eq!(
                    q.blend == OverlayBlend::Additive,
                    q.picture == OverlayPicture::Nausea
                );
                let kind = match q.picture {
                    OverlayPicture::Scope => 0,
                    OverlayPicture::Worn(_) => 1,
                    OverlayPicture::PowderSnow => 2,
                    OverlayPicture::Portal => 3,
                    OverlayPicture::Nausea => 4,
                    OverlayPicture::Fill => 5,
                };
                shown[kind] += 1;
            }
        }
        // Every kind of overlay was among them.
        assert!(shown.iter().all(|n| *n > 10), "{shown:?}");
    }

    /// The portal effect eases as 26.3's `LocalPlayer.handlePortalTransitionEffect`
    /// eased it, tick after tick in and out of a portal: up by 0.0125, down by 0.05.
    #[test]
    fn the_portal_effect_eases_as_vanillas() {
        let mut p = ruthenium_sim::portal::PortalState::default();
        for (n, (inside, before, after)) in PORTAL.iter().enumerate() {
            if *inside {
                p.set_as_inside([0, 64, 0]);
            }
            p.tick();
            assert_eq!(
                (p.o_effect_intensity.to_bits(), p.effect_intensity.to_bits()),
                (before.to_bits(), after.to_bits()),
                "tick {n}"
            );
        }
    }

    /// The scope at a few GUI sizes: a square of the short side times its scale,
    /// centred, the black filling the rest, the halves taken whole (towards zero once
    /// the scope is larger than the GUI).
    #[test]
    fn the_scope_is_laid_out_at_each_gui_size() {
        let mut out = Vec::new();
        overlay_scope(480, 270, 0.5, &mut out);
        assert_eq!(out[0].rect, [172.0, 67.0, 307.0, 202.0]);
        assert_eq!(out[1].rect, [0.0, 202.0, 480.0, 270.0]);
        assert_eq!(out[2].rect, [0.0, 0.0, 480.0, 67.0]);
        assert_eq!(out[3].rect, [0.0, 67.0, 172.0, 202.0]);
        assert_eq!(out[4].rect, [307.0, 67.0, 480.0, 202.0]);
        out.clear();
        // Fully grown: 303 of 270, so the top is -16 (-33 / 2 taken towards zero).
        overlay_scope(480, 270, 1.125, &mut out);
        assert_eq!(out[0].rect, [88.0, -16.0, 391.0, 287.0]);
        assert!(
            out[1..]
                .iter()
                .all(|q| q.color == BLACK && q.picture == OverlayPicture::Fill)
        );
        out.clear();
        // Upright: the width is the short side.
        overlay_scope(320, 480, 1.0, &mut out);
        assert_eq!(out[0].rect, [0.0, 80.0, 320.0, 400.0]);
        assert_eq!(out[3].rect, [0.0, 80.0, 0.0, 400.0]);
    }

    /// The scope grows half a frame's ticks of the way to 1.125, starts over at 0.5 in
    /// first person without a spyglass, and goes on growing in third person.
    #[test]
    fn the_scope_grows_and_starts_over() {
        let mut s = ScopeScale::default();
        assert_eq!(s.scope_frame(1.0, true, false), None);
        assert_eq!(s.scale, 0.5);
        assert_eq!(s.scope_frame(1.0, true, true), Some(0.8125));
        assert_eq!(s.scope_frame(0.0, false, true), None);
        assert_eq!(s.scale, 0.8125);
        assert_eq!(s.scope_frame(2.0, false, false), None);
        assert_eq!(s.scale, 1.125);
        assert_eq!(s.scope_frame(0.0, true, true), Some(1.125));
    }

    /// A frame's ticks: its whole milliseconds over the tick's, never under 50, and 50
    /// while the game is frozen.
    #[test]
    fn a_frames_ticks_follow_the_servers_tick() {
        let mut s = ScopeScale::default();
        assert_eq!(s.scope_delta_ticks(1000, 20.0, true), 0.0);
        assert_eq!(s.scope_delta_ticks(1025, 20.0, true), 0.5);
        // A faster server's ticks are not taken as shorter.
        assert_eq!(s.scope_delta_ticks(1050, 40.0, true), 0.5);
        assert_eq!(s.scope_delta_ticks(1150, 10.0, true), 1.0);
        assert_eq!(s.scope_delta_ticks(1200, 10.0, false), 1.0);
    }

    #[test]
    fn a_camera_overlays_file_is_under_textures() {
        assert_eq!(
            overlay_texture_path(PUMPKIN_OVERLAY).as_deref(),
            Some("minecraft:textures/misc/pumpkinblur.png")
        );
        assert_eq!(
            overlay_texture_path("custom:item/mask").as_deref(),
            Some("custom:textures/item/mask.png")
        );
        assert_eq!(
            overlay_texture_path("misc/x").as_deref(),
            Some("minecraft:textures/misc/x.png")
        );
        assert_eq!(overlay_texture_path("custom:"), None);
        assert_eq!(overlay_texture_path(":x"), None);
    }

    /// The portal's alpha: the fourth power lifted to at least 0.2 under 1, 1 at 1.
    #[test]
    fn the_portals_alpha_is_lifted() {
        assert_eq!(overlay_portal_alpha(1.0), 1.0);
        assert_eq!(overlay_portal_alpha(0.0), 0.2);
        assert!((overlay_portal_alpha(0.5) - (0.0625 * 0.8 + 0.2)).abs() < 1e-7);
    }
}
