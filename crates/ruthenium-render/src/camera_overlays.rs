//! The camera overlays' pictures on the GPU and their quads for a frame
//! (`Hud.extractCameraOverlays`; the layout is `ruthenium_ui::hud::camera_overlays`).
//! Each picture is read from the packs in use when it is first wanted
//! ([`crate::Renderer::camera_overlays_wanted`]), so a resource pack's scope, frost,
//! glow or pumpkin blur is the one drawn, as is a picture a server's item names; the
//! portal's swirl is the nether portal's sprite in the block atlas.

use ruthenium_gpu::{Arrival, SamplerId, TextureDesc, TextureId, TextureTable, UploadRing};
use ruthenium_sim::scene::Frame;
use ruthenium_ui::Quad;
use ruthenium_ui::hud::camera_overlays::{
    NAUSEA_TEXTURE, OverlayBlend, OverlayPicture, OverlayQuad, OverlayState, POWDER_SNOW_TEXTURE,
    SCOPE_TEXTURE, ScopeScale, overlay_quads, overlay_texture_path,
};

use crate::pipelines::PipelineId;
use crate::sky::SkyImage;

/// Pictures kept at most: vanilla's three, and those worn things name (a server may
/// name any number; past this, the rest are not drawn).
const MAX_PICTURES: usize = 32;
/// The file a carved pumpkin's overlay is read from.
#[cfg(test)]
const PUMPKIN_TEXTURE: &str = "minecraft:textures/misc/pumpkinblur.png";

/// A camera overlay's picture as read from the packs: its pixels, and its `.mcmeta`'s
/// `blur` and `clamp` (how it is sampled).
#[derive(Debug)]
pub struct OverlayImage {
    pub image: SkyImage,
    pub blur: bool,
    pub clamp: bool,
}

impl OverlayImage {
    fn sampler(&self) -> SamplerId {
        match (self.blur, self.clamp) {
            (false, true) => SamplerId::NearestClamp,
            (false, false) => SamplerId::NearestRepeat,
            (true, true) => SamplerId::LinearClamp,
            (true, false) => SamplerId::LinearRepeat,
        }
    }
}

#[derive(Debug)]
enum Picture {
    /// Not asked for yet.
    Wanted,
    /// Asked for; its answer has not come.
    Asked,
    /// Read, not yet on the GPU.
    Waiting(OverlayImage),
    Ready(TextureId, SamplerId),
    /// The packs have none (or it could not be read): nothing is drawn of it.
    Missing,
}

/// See the module docs.
#[derive(Debug)]
pub(crate) struct CameraOverlays {
    /// The pictures by file (`minecraft:textures/misc/spyglass_scope.png`), each with the
    /// frame that wanted it last.
    pictures: Vec<(String, Picture, u64)>,
    /// Counts the frames ([`Self::stage`]).
    now: u64,
    scope: ScopeScale,
    layout: Vec<OverlayQuad>,
    /// The frame's quads, each with how it is sampled and the pipeline it is drawn with.
    pub drawn: Vec<(Quad, SamplerId, PipelineId)>,
    /// Whether they are drawn at all (`--camera-overlays`).
    pub shown: bool,
}

impl CameraOverlays {
    /// Camera overlays are requested lazily on first use (saving 1 MiB VRAM and 4
    /// allocations during normal gameplay when spyglass/powder-snow/nausea/pumpkin aren't
    /// active).
    pub fn new() -> CameraOverlays {
        CameraOverlays {
            pictures: Vec::new(),
            now: 0,
            scope: ScopeScale::default(),
            layout: Vec::new(),
            drawn: Vec::new(),
            shown: true,
        }
    }

    /// The picture of file `path`, wanted from now on if it is not known.
    fn picture(&mut self, path: &str) -> Option<&Picture> {
        let at = match self.pictures.iter().position(|(p, ..)| p == path) {
            Some(at) => at,
            None if self.pictures.len() < MAX_PICTURES => {
                self.pictures
                    .push((path.to_owned(), Picture::Wanted, self.now));
                self.pictures.len() - 1
            }
            None => return None,
        };
        self.pictures[at].2 = self.now;
        Some(&self.pictures[at].1)
    }

    /// The files wanted since the last call, each asked for once.
    pub fn wanted(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for (path, p, _) in &mut self.pictures {
            if matches!(p, Picture::Wanted) {
                *p = Picture::Asked;
                out.push(path.clone());
            }
        }
        out
    }

    /// The answer for a file asked for: its picture, or none in the packs.
    pub fn found(&mut self, path: &str, image: Option<OverlayImage>) {
        if let Some((_, p, _)) = self.pictures.iter_mut().find(|(p, ..)| p == path) {
            let whole = |i: &OverlayImage| {
                i.image.width > 0
                    && i.image.rgba.len() == i.image.width as usize * i.image.height as usize * 4
            };
            *p = match image {
                Some(i) if whole(&i) => Picture::Waiting(i),
                _ => Picture::Missing,
            };
        }
    }

    /// The first picture read and not yet on the GPU, taken out (its place says
    /// Missing until it is put back); the others are left as they are.
    fn take_waiting(&mut self) -> Option<(usize, OverlayImage)> {
        let at = (self.pictures.iter()).position(|(_, p, _)| matches!(p, Picture::Waiting(_)))?;
        match std::mem::replace(&mut self.pictures[at].1, Picture::Missing) {
            Picture::Waiting(i) => Some((at, i)),
            _ => None,
        }
    }

    /// Starts the uploads of the pictures read since.
    pub fn stage(&mut self, textures: &mut TextureTable, uploads: &mut UploadRing) {
        self.now += 1;
        while let Some((at, i)) = self.take_waiting() {
            let p = &mut self.pictures[at].1;
            match textures.create_with(
                uploads,
                TextureDesc::rgba8(i.image.width, i.image.height),
                &[&i.image.rgba],
                Arrival::Background,
            ) {
                Ok(id) => *p = Picture::Ready(id, i.sampler()),
                Err(e) if e.try_again() => {
                    *p = Picture::Waiting(i);
                    break;
                }
                Err(_) => {}
            }
        }
    }

    /// Lets go of the pictures not drawn lately, and says how many: worn or looked through
    /// again, they are read again.
    pub fn let_go_unused(&mut self, textures: &mut TextureTable) -> usize {
        let gone = self.take_unused();
        for &id in &gone {
            textures.destroy(id);
        }
        gone.len()
    }

    fn take_unused(&mut self) -> Vec<TextureId> {
        let now = self.now;
        let mut gone = Vec::new();
        self.pictures.retain(|(_, p, used)| match p {
            Picture::Ready(id, _) if used + crate::UNUSED_FRAMES <= now => {
                gone.push(*id);
                false
            }
            _ => true,
        });
        gone
    }

    /// Carries the scope's growth over from the HUD it replaces (its pictures are read
    /// again, from the new packs).
    pub fn continue_from(&mut self, old: &CameraOverlays) {
        self.scope = old.scope;
        self.shown = old.shown;
    }

    pub fn destroy(self, textures: &mut TextureTable) {
        for (_, p, _) in self.pictures {
            if let Picture::Ready(id, _) = p {
                textures.destroy(id);
            }
        }
    }

    /// The texture and sampler of file `path`, if it is on the GPU.
    fn ready(&mut self, path: &str, textures: &TextureTable) -> Option<(u32, SamplerId)> {
        match self.picture(path)? {
            Picture::Ready(id, sampler) if textures.is_ready(*id) => Some((id.index(), *sampler)),
            _ => None,
        }
    }

    /// Lays out the frame's overlays for a GUI of `size` (GUI units), `partial` of the
    /// way through the tick, at clock `millis`. `distortion` is the Distortion Effects
    /// option; `portal` the block atlas and the nether portal's sprite in it.
    #[allow(clippy::too_many_arguments)]
    pub fn gather(
        &mut self,
        frame: &Frame,
        partial: f32,
        size: [i32; 2],
        millis: i64,
        distortion: f32,
        portal: Option<(TextureId, [f32; 4])>,
        textures: &TextureTable,
    ) {
        self.drawn.clear();
        // (The scope grows whether or not anything is drawn.)
        let delta = (self.scope).scope_delta_ticks(millis, frame.hud.tick_rate, !frame.frozen);
        let scope = self.scope.scope_frame(
            delta,
            frame.hud.first_person,
            frame.player.first_person.scoping,
        );
        if !self.shown {
            return;
        }
        let (portal_intensity, nausea, _) = frame.player.screen_warp.at(partial);
        let state = OverlayState {
            width: size[0],
            height: size[1],
            first_person: frame.hud.first_person,
            scope,
            worn: &frame.hud.camera_overlays,
            frozen: frame.hud.frozen,
            portal: portal_intensity,
            nausea,
            distortion,
        };
        let mut layout = std::mem::take(&mut self.layout);
        overlay_quads(&state, &mut layout);
        for q in &layout {
            let picture = match q.picture {
                OverlayPicture::Fill => {
                    Some((ruthenium_ui::draw::NO_TEXTURE, SamplerId::NearestClamp))
                }
                OverlayPicture::Scope => self.ready(SCOPE_TEXTURE, textures),
                OverlayPicture::PowderSnow => self.ready(POWDER_SNOW_TEXTURE, textures),
                OverlayPicture::Nausea => self.ready(NAUSEA_TEXTURE, textures),
                OverlayPicture::Worn(i) => frame
                    .hud
                    .camera_overlays
                    .get(i)
                    .and_then(|id| overlay_texture_path(id))
                    .and_then(|path| self.ready(&path, textures)),
                OverlayPicture::Portal => portal
                    .filter(|(atlas, _)| textures.is_ready(*atlas))
                    .map(|(atlas, _)| (atlas.index(), SamplerId::NearestClamp)),
            };
            let Some((texture, sampler)) = picture else {
                continue;
            };
            let uv = match (q.picture, portal) {
                (OverlayPicture::Portal, Some((_, [u0, v0, u1, v1]))) => [
                    u0 + (u1 - u0) * q.uv[0],
                    v0 + (v1 - v0) * q.uv[1],
                    u0 + (u1 - u0) * q.uv[2],
                    v0 + (v1 - v0) * q.uv[3],
                ],
                _ => q.uv,
            };
            let pipeline = match q.blend {
                OverlayBlend::Translucent => PipelineId::CameraOverlayAlpha,
                OverlayBlend::Additive => PipelineId::CameraOverlayAdd,
            };
            let quad = Quad {
                rect: q.rect,
                uv,
                color: q.color,
                texture,
                slant: [0.0; 2],
            };
            self.drawn.push((quad, sampler, pipeline));
        }
        self.layout = layout;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> OverlayImage {
        OverlayImage {
            image: SkyImage {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            },
            blur: true,
            clamp: false,
        }
    }

    /// A picture is asked for once, the first time it is wanted; one the packs lack is
    /// not asked for again.
    #[test]
    fn each_picture_is_asked_for_once() {
        let mut o = CameraOverlays::new();
        // Lazy on first use: nothing requested before an overlay is active.
        assert!(o.wanted().is_empty());
        for p in [
            SCOPE_TEXTURE,
            POWDER_SNOW_TEXTURE,
            NAUSEA_TEXTURE,
            PUMPKIN_TEXTURE,
        ] {
            assert!(o.picture(p).is_some());
        }
        assert_eq!(
            o.wanted(),
            [
                SCOPE_TEXTURE,
                POWDER_SNOW_TEXTURE,
                NAUSEA_TEXTURE,
                PUMPKIN_TEXTURE
            ]
        );
        assert!(o.wanted().is_empty());
        let custom = "custom:textures/item/mask.png";
        assert!(o.picture(custom).is_some());
        assert!(o.picture(custom).is_some());
        assert_eq!(o.wanted(), vec![custom.to_owned()]);
        assert!(o.wanted().is_empty());
        o.found(SCOPE_TEXTURE, None);
        assert!(matches!(o.picture(SCOPE_TEXTURE), Some(Picture::Missing)));
        assert!(o.wanted().is_empty());
        // A broken picture counts as none.
        let mut broken = image();
        broken.image.rgba.pop();
        o.found(NAUSEA_TEXTURE, Some(broken));
        assert!(matches!(o.picture(NAUSEA_TEXTURE), Some(Picture::Missing)));
        o.found(POWDER_SNOW_TEXTURE, Some(image()));
        assert!(matches!(
            o.picture(POWDER_SNOW_TEXTURE),
            Some(Picture::Waiting(_))
        ));
    }

    /// Only the pictures read are taken for the GPU: one already there, asked for or
    /// missing stays as it is (one on the GPU was once lost on the next frame).
    #[test]
    fn only_read_pictures_are_taken_for_the_gpu() {
        let mut o = CameraOverlays::new();
        for p in [
            SCOPE_TEXTURE,
            POWDER_SNOW_TEXTURE,
            NAUSEA_TEXTURE,
            PUMPKIN_TEXTURE,
        ] {
            o.picture(p);
        }
        o.wanted();
        o.pictures[0].1 = Picture::Ready(TextureId::MISSING, SamplerId::NearestClamp);
        o.found(NAUSEA_TEXTURE, Some(image()));
        o.found(POWDER_SNOW_TEXTURE, None);
        let (at, _) = o.take_waiting().unwrap();
        assert_eq!(o.pictures[at].0, NAUSEA_TEXTURE);
        assert!(o.take_waiting().is_none());
        assert!(matches!(o.pictures[0].1, Picture::Ready(..)));
        assert!(matches!(o.picture(PUMPKIN_TEXTURE), Some(Picture::Asked)));
        assert!(matches!(
            o.picture(POWDER_SNOW_TEXTURE),
            Some(Picture::Missing)
        ));
    }

    /// A picture on the GPU goes once nothing was drawn of it for a while, and is asked for
    /// again when next worn.
    #[test]
    fn a_picture_not_drawn_lately_goes_and_comes_back() {
        let mut o = CameraOverlays::new();
        for p in [SCOPE_TEXTURE, PUMPKIN_TEXTURE] {
            o.picture(p);
        }
        o.wanted();
        for p in &mut o.pictures {
            p.1 = Picture::Ready(TextureId::MISSING, SamplerId::NearestClamp);
        }
        o.now += crate::UNUSED_FRAMES;
        assert!(o.picture(PUMPKIN_TEXTURE).is_some());
        assert_eq!(o.take_unused().len(), 1);
        assert!(o.take_unused().is_empty());
        assert!(matches!(
            o.picture(PUMPKIN_TEXTURE),
            Some(Picture::Ready(..))
        ));
        assert!(matches!(o.picture(SCOPE_TEXTURE), Some(Picture::Wanted)));
        assert_eq!(o.wanted(), [SCOPE_TEXTURE]);
    }

    /// A server naming ever more pictures stops being asked after the limit.
    #[test]
    fn pictures_are_kept_to_a_limit() {
        let mut o = CameraOverlays::new();
        for i in 0..MAX_PICTURES + 5 {
            o.picture(&format!("custom:textures/o{i}.png"));
        }
        assert_eq!(o.wanted().len(), MAX_PICTURES);
        assert!(o.picture("custom:textures/more.png").is_none());
    }

    /// `.mcmeta`'s `blur` and `clamp` choose the sampler.
    #[test]
    fn a_pictures_meta_chooses_its_sampler() {
        let mut i = image();
        assert_eq!(i.sampler(), SamplerId::LinearRepeat);
        i.clamp = true;
        assert_eq!(i.sampler(), SamplerId::LinearClamp);
        i.blur = false;
        assert_eq!(i.sampler(), SamplerId::NearestClamp);
        i.clamp = false;
        assert_eq!(i.sampler(), SamplerId::NearestRepeat);
    }
}
