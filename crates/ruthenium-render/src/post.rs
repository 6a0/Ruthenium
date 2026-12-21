//! Vanilla's post effects, drawn natively: the chains of `assets/minecraft/post_effect`
//! (`blur`, `creeper`, `spider`, `invert` and `entity_outline`), each a fixed list of
//! passes of Ruthenium's own `post.frag` with vanilla's numbers. Nothing of a pack's
//! `post_effect/` or `shaders/` is read, and no GLSL a pack brings is ever compiled: an
//! id with no native chain (a server naming its pack's own effect) is left out, as
//! vanilla leaves out the effects that failed to load (`GameRenderer.preparePostEffects`).
//!
//! Every target is the window's size and format (vanilla's internal targets have no
//! size of their own in these five, so they are the screen's), made when a frame first
//! needs it and let go when one no longer does.

use std::collections::HashSet;

use ruthenium_gpu::{Encoder, Error, Pipelines, TextureId, TextureTable, vk};

use crate::pipelines::PipelineId;

/// One of vanilla's post effects that can be applied over the world
/// (`LevelTargetBundle.MAIN_TARGETS`: `entity_outline` cannot; it is drawn apart).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Effect {
    Blur,
    Creeper,
    Spider,
    Invert,
}

impl Effect {
    /// The native effect of a post effect's id (`minecraft:creeper`, or `creeper` read
    /// as vanilla reads an id without a namespace).
    pub fn from_id(id: &str) -> Option<Effect> {
        let path = match id.split_once(':') {
            Some(("minecraft", path)) => path,
            Some(_) => return None,
            None => id,
        };
        Some(match path {
            "blur" => Effect::Blur,
            "creeper" => Effect::Creeper,
            "spider" => Effect::Spider,
            "invert" => Effect::Invert,
            _ => return None,
        })
    }

    /// The targets its chain draws into or reads besides the main one.
    fn targets(self) -> &'static [Slot] {
        match self {
            Effect::Blur | Effect::Creeper | Effect::Invert => &[Slot::Swap],
            Effect::Spider => &[Slot::Swap, Slot::Temp, Slot::LargeBlur, Slot::SmallBlur],
        }
    }
}

/// The post effects a frame asks for, as vanilla takes them each frame: the requested
/// ids in order, without those that failed (`GameRenderer.extract`), each looked up once
/// (`preparePostEffects`). An id with no native effect fails, and is said once.
#[derive(Debug, Default)]
pub struct Requests {
    failed: HashSet<String>,
}

impl Requests {
    /// The native effects of `ids`, in order; ids with none are left out, and said when
    /// they are first asked for.
    pub fn resolve<'a>(
        &mut self,
        ids: impl IntoIterator<Item = &'a str, IntoIter: Clone>,
    ) -> Vec<Effect> {
        let ids = ids.into_iter();
        // Those no longer asked for are let go: a server can name any number of them.
        if !self.failed.is_empty() {
            self.failed.retain(|f| ids.clone().any(|id| id == f));
        }
        let mut out = Vec::new();
        for id in ids {
            match Effect::from_id(id) {
                Some(e) => out.push(e),
                None => {
                    if self.failed.insert(id.to_owned()) {
                        eprintln!("[render] no native post effect {id}: left out");
                    }
                }
            }
        }
        out
    }
}

/// Where a pass reads or draws: the picture of the world (`minecraft:main`), the
/// chains' own targets, and the outline's (`minecraft:entity_outline`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Slot {
    Main,
    Swap,
    Temp,
    LargeBlur,
    SmallBlur,
    Outline,
}

const SLOTS: usize = 6;

impl Slot {
    fn index(self) -> usize {
        self as usize
    }
}

/// What `post.frag` does in a pass (its `MODE_` constants).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Mode {
    BoxBlur = 1,
    OutlineBlur = 2,
    Sobel = 3,
    Convolve = 4,
    Bits = 5,
    Invert = 6,
    Blit = 7,
    Spider = 8,
    Copy = 9,
}

/// One pass of a chain: what it reads (and whether with bilinear filtering), what it
/// draws, and its numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Step {
    pub mode: Mode,
    pub src: Slot,
    pub linear: bool,
    pub second: Option<Slot>,
    pub out: Slot,
    pub params: [[f32; 4]; 4],
}

impl Step {
    const fn new(mode: Mode, src: Slot, linear: bool, out: Slot) -> Step {
        Step {
            mode,
            src,
            linear,
            second: None,
            out,
            params: [[0.0; 4]; 4],
        }
    }

    const fn with(mut self, p0: [f32; 4]) -> Step {
        self.params[0] = p0;
        self
    }
}

/// `box_blur` along `dir` over `radius` texels each side.
const fn blur(src: Slot, out: Slot, dir: [f32; 2], radius: f32) -> Step {
    Step::new(Mode::BoxBlur, src, true, out).with([dir[0], dir[1], radius, 0.0])
}

const H: [f32; 2] = [1.0, 0.0];
const V: [f32; 2] = [0.0, 1.0];

/// The blur's radius when a pass asks for none (`Radius` below 0.5: `box_blur.fsh`'s
/// `MenuBlurRadius`, the Menu Background Blur option, 5 by default). The level's `blur`
/// effect takes vanilla's default; the dialogs' blur takes the option
/// ([`menu_blur_chain`]); Ruthenium's own menus blur in their own way.
pub(crate) const MENU_BLUR_RADIUS: f32 = 5.0;

/// `box_blur`'s radius: `Radius` rounded, or the menus' when it is below one half.
pub(crate) fn blur_radius(radius: f32) -> f32 {
    if radius >= 0.5 {
        radius.round()
    } else {
        MENU_BLUR_RADIUS
    }
}

/// Vanilla's menu blur (`GameRenderer.processBlurEffect`: the `blur` chain, three rounds
/// across and down) at Menu Background Blur's `radius` (`MenuBlurRadius`, from 1), over
/// the picture of the world and the HUD in `Swap` (`GuiRenderer`'s "GUI before blur"),
/// through `Main` and back into `Swap`.
pub(crate) fn menu_blur_chain(radius: u32) -> Vec<Step> {
    use Slot::*;
    let r = blur_radius(radius as f32);
    [(Swap, Main, H), (Main, Swap, V)]
        .into_iter()
        .cycle()
        .take(6)
        .map(|(src, out, dir)| blur(src, out, dir, r))
        .collect()
}

/// One of the spider's lenses (`rotscale` with `spiderclip`): its window's scale,
/// offset and turn in degrees, and where it is cut and faded.
#[allow(clippy::too_many_arguments)]
fn lens(
    src: Slot,
    second: Slot,
    out: Slot,
    scale: [f32; 2],
    offset: [f32; 2],
    turn: f32,
    cut: [f32; 4],
    fade: [f32; 4],
) -> Step {
    Step {
        mode: Mode::Spider,
        src,
        linear: false,
        second: Some(second),
        out,
        params: [
            [scale[0], scale[1], offset[0], offset[1]],
            [turn, 0.0, 0.0, 0.0],
            cut,
            fade,
        ],
    }
}

/// The passes of an effect, in order (`post_effect/<id>.json`).
pub(crate) fn chain(effect: Effect) -> Vec<Step> {
    use Slot::*;
    match effect {
        // Three rounds across and down, at the menus' radius (`Radius` 0).
        Effect::Blur => {
            let r = blur_radius(0.0);
            [(Main, Swap, H), (Swap, Main, V)]
                .into_iter()
                .cycle()
                .take(6)
                .map(|(src, out, dir)| blur(src, out, dir, r))
                .collect()
        }
        // Only green, from brightness, pushed; then mosaic cells of four in sixteen
        // levels.
        Effect::Creeper => vec![
            Step {
                params: [
                    [0.0, 0.0, 0.0, 0.0],
                    [0.3, 0.59, 0.11, 0.0],
                    [0.0, 0.0, 0.0, 0.0],
                    [1.8, 0.0, 0.0, 0.0],
                ],
                ..Step::new(Mode::Convolve, Main, false, Swap)
            },
            Step::new(Mode::Bits, Swap, false, Main).with([16.0, 4.0, 1.5, 0.0]),
        ],
        Effect::Invert => vec![
            Step::new(Mode::Invert, Main, false, Swap).with([0.8, 0.0, 0.0, 0.0]),
            Step::new(Mode::Blit, Swap, false, Main).with([1.0; 4]),
        ],
        // Eight eyes: a wide and a narrow blur of the world, the world through a large
        // lens over the wide one, four small lenses over that, tinted red.
        Effect::Spider => {
            let whole = [0.0, 0.0, 1.0, 1.0];
            let narrow = [0.21, 0.0, 0.79, 1.0];
            let fade = [0.31, 0.1, 0.69, 0.9];
            vec![
                blur(Main, Temp, H, 15.0),
                blur(Temp, LargeBlur, V, 15.0),
                blur(Main, Temp, H, 7.0),
                blur(Temp, SmallBlur, V, 7.0),
                lens(
                    Main,
                    LargeBlur,
                    Temp,
                    [1.25, 2.0],
                    [-0.125, -0.1],
                    0.0,
                    whole,
                    [0.1, 0.1, 0.9, 0.9],
                ),
                lens(
                    SmallBlur,
                    Temp,
                    Swap,
                    [2.35, 4.2],
                    [-1.1, -1.5],
                    -45.0,
                    narrow,
                    fade,
                ),
                lens(
                    SmallBlur,
                    Swap,
                    Temp,
                    [2.35, 4.2],
                    [0.45, -4.45],
                    45.0,
                    narrow,
                    fade,
                ),
                lens(
                    SmallBlur,
                    Temp,
                    Swap,
                    [2.35, 2.35],
                    [-0.385, -1.29],
                    0.0,
                    whole,
                    fade,
                ),
                lens(
                    SmallBlur,
                    Swap,
                    Temp,
                    [2.35, 2.35],
                    [-0.965, -1.29],
                    0.0,
                    whole,
                    fade,
                ),
                Step::new(Mode::Blit, Temp, false, Main).with([1.0, 0.8, 0.8, 1.0]),
            ]
        }
    }
}

/// The outline's chain (`post_effect/entity_outline.json`): the edges of the shapes
/// drawn into the outline's target, blurred across and down, back into it.
pub(crate) const OUTLINE_CHAIN: [Step; 4] = [
    Step::new(Mode::Sobel, Slot::Outline, false, Slot::Swap),
    Step::new(Mode::OutlineBlur, Slot::Swap, true, Slot::Outline).with([1.0, 0.0, 2.0, 0.0]),
    Step::new(Mode::OutlineBlur, Slot::Outline, true, Slot::Swap).with([0.0, 1.0, 2.0, 0.0]),
    Step::new(Mode::Blit, Slot::Swap, false, Slot::Outline).with([1.0; 4]),
];

/// The outline's chain as it is drawn: the shapes go into the chain's own target, so
/// each pass draws into the other of the two and the blurred edges end in the outline's
/// target with no copy back (vanilla's last pass, which changes nothing).
pub(crate) fn outline_steps() -> [Step; 3] {
    let other = |s: Slot| match s {
        Slot::Outline => Slot::Swap,
        Slot::Swap => Slot::Outline,
        s => s,
    };
    [OUTLINE_CHAIN[0], OUTLINE_CHAIN[1], OUTLINE_CHAIN[2]].map(|s| Step {
        src: other(s.src),
        out: other(s.out),
        ..s
    })
}

/// Where [`outline_steps`] wants the shapes drawn.
pub(crate) const OUTLINE_SHAPES: Slot = Slot::Swap;

/// Bytes of `post.frag`'s push constants.
pub(crate) const PUSH: usize = 96;

/// The push constants of a pass reading `src` (and `second`) into a target of `size`
/// pixels, all of the same size.
pub(crate) fn push(step: &Step, ids: impl Fn(Slot) -> TextureId, size: [f32; 2]) -> [u8; PUSH] {
    let mut b = [0u8; PUSH];
    let mut put = |at: usize, word: [u8; 4]| b[at..at + 4].copy_from_slice(&word);
    put(0, size[0].to_ne_bytes());
    put(4, size[1].to_ne_bytes());
    put(8, size[0].to_ne_bytes());
    put(12, size[1].to_ne_bytes());
    put(16, ids(step.src).index().to_ne_bytes());
    put(20, step.second.map_or(0, |s| ids(s).index()).to_ne_bytes());
    put(24, (step.mode as u32).to_ne_bytes());
    put(28, u32::from(step.linear).to_ne_bytes());
    for (i, v) in step.params.as_flattened().iter().enumerate() {
        put(32 + i * 4, v.to_ne_bytes());
    }
    b
}

/// The push constants that copy `src` texel for texel (into a target of its size).
pub(crate) fn copy_push(src: TextureId, size: [f32; 2]) -> [u8; PUSH] {
    push(&copy_step(), |_| src, size)
}

/// The pass that copies a target texel for texel.
pub(crate) fn copy_step() -> Step {
    Step::new(Mode::Copy, Slot::Main, false, Slot::Main)
}

/// The targets the post effects draw into, made as frames need them.
#[derive(Debug)]
pub(crate) struct Targets {
    slots: [Option<TextureId>; SLOTS],
    format: vk::Format,
    extent: vk::Extent2D,
}

impl Targets {
    pub fn new(format: vk::Format, extent: vk::Extent2D) -> Targets {
        Targets {
            slots: [None; SLOTS],
            format,
            extent,
        }
    }

    pub fn matches(&self, format: vk::Format, extent: vk::Extent2D) -> bool {
        self.format == format && self.extent == extent
    }

    /// Makes those of `wanted` that are not there and lets the others go. Call before
    /// the texture table's `begin_frame`, so that the frame's set holds them. On an
    /// error the targets made so far stay.
    pub fn keep_only(&mut self, textures: &mut TextureTable, wanted: &[Slot]) -> Result<(), Error> {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if !wanted.iter().any(|w| w.index() == i)
                && let Some(id) = slot.take()
            {
                textures.destroy(id);
            }
        }
        for w in wanted {
            if self.slots[w.index()].is_none() {
                self.slots[w.index()] = Some(textures.create_target(self.format, self.extent)?);
            }
        }
        Ok(())
    }

    pub fn destroy(self, textures: &mut TextureTable) {
        for id in self.slots.into_iter().flatten() {
            textures.destroy(id);
        }
    }

    /// The target of `slot`, if it was made.
    pub fn get(&self, slot: Slot) -> Option<TextureId> {
        self.slots[slot.index()]
    }

    /// Whether every target `steps` read or draw is there.
    pub fn has(&self, steps: &[Step]) -> bool {
        steps.iter().all(|s| {
            [Some(s.src), s.second, Some(s.out)]
                .into_iter()
                .flatten()
                .all(|t| self.get(t).is_some())
        })
    }

    pub fn size(&self) -> [f32; 2] {
        [self.extent.width as f32, self.extent.height as f32]
    }

    /// Records `steps`, a pass each, outside any other pass. Every target they name is
    /// there ([`Self::has`]) and was drawn into before it is read.
    pub fn record(
        &self,
        encoder: &mut Encoder<'_>,
        pipelines: &Pipelines,
        textures: &TextureTable,
        steps: &[Step],
    ) {
        self.record_within(encoder, pipelines, textures, steps, None);
    }

    /// [`Self::record`], each pass drawing only inside `within` (rectangles of pixels
    /// that share none) if that is given: the rest of each target stays as it was, or
    /// becomes anything.
    pub fn record_within(
        &self,
        encoder: &mut Encoder<'_>,
        pipelines: &Pipelines,
        textures: &TextureTable,
        steps: &[Step],
        within: Option<&[[i32; 4]]>,
    ) {
        let ids = |s: Slot| self.get(s).unwrap_or(TextureId::MISSING);
        for step in steps {
            let push = push(step, ids, self.size());
            let mut pass = encoder.texture_pass(pipelines, textures, ids(step.out));
            // SAFETY: the push constants are post.frag's, which reads no frame data; the
            // textures it names are these targets, drawn into earlier this frame, and
            // none is the one drawn into (no chain reads what it writes).
            unsafe {
                match within {
                    None => pass.draw(PipelineId::Post.index(), &push, 3, 1),
                    Some(rects) => {
                        for &rect in rects {
                            if pass.set_scissor(rect) {
                                pass.draw(PipelineId::Post.index(), &push, 3, 1);
                            }
                        }
                    }
                }
            };
            pass.finish();
        }
    }
}

/// The targets the outline and `effects` need, besides the main one for the effects.
pub(crate) fn wanted(outline: bool, effects: &[Effect]) -> Vec<Slot> {
    let mut out: Vec<Slot> = Vec::new();
    let mut add = |s: Slot| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    if outline {
        add(Slot::Outline);
        add(Slot::Swap);
    }
    if !effects.is_empty() {
        add(Slot::Main);
    }
    for e in effects {
        for &s in e.targets() {
            add(s);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_name_the_native_effects() {
        assert_eq!(Effect::from_id("minecraft:creeper"), Some(Effect::Creeper));
        assert_eq!(Effect::from_id("spider"), Some(Effect::Spider));
        assert_eq!(Effect::from_id("minecraft:invert"), Some(Effect::Invert));
        assert_eq!(Effect::from_id("minecraft:blur"), Some(Effect::Blur));
        // Not over the world (its target is the outline's), not vanilla's, a pack's.
        assert_eq!(Effect::from_id("minecraft:entity_outline"), None);
        assert_eq!(Effect::from_id("minecraft:end_of_frame"), None);
        assert_eq!(Effect::from_id("pack:creeper"), None);
    }

    /// The names chat suggests (`ruthenium_sim::command::source::POST_EFFECTS`) are the
    /// effects drawn here, and the outline's (drawn on its own target).
    #[test]
    fn the_suggested_names_are_the_native_effects() {
        for id in ruthenium_sim::command::source::POST_EFFECTS {
            assert!(
                Effect::from_id(id).is_some() || id == "minecraft:entity_outline",
                "{id} is suggested but has no native chain"
            );
        }
        let suggested = ruthenium_sim::command::source::POST_EFFECTS;
        for e in ["blur", "creeper", "spider", "invert"] {
            assert!(
                suggested.contains(&format!("minecraft:{e}").as_str()),
                "{e} is not suggested"
            );
        }
    }

    #[test]
    fn requests_keep_their_order_and_leave_out_what_has_no_chain() {
        let mut r = Requests::default();
        let got = r.resolve([
            "minecraft:invert",
            "pack:glow",
            "minecraft:creeper",
            "minecraft:invert",
        ]);
        assert_eq!(got, [Effect::Invert, Effect::Creeper, Effect::Invert]);
        assert!(r.failed.contains("pack:glow"));
        // Left out again, said once.
        assert_eq!(r.resolve(["pack:glow"]), []);
        assert_eq!(r.failed.len(), 1);
        // However many a server names, only those asked for now are kept.
        for i in 0..100 {
            let id = format!("pack:{i}");
            assert_eq!(r.resolve(["pack:glow", id.as_str()]), []);
        }
        assert_eq!(r.failed.len(), 2);
        assert_eq!(r.resolve([]), []);
        assert!(r.failed.is_empty());
    }

    #[test]
    fn the_dialogs_blur_takes_the_option_and_ends_in_the_swap_target() {
        for radius in [1, 5, 10] {
            let steps = menu_blur_chain(radius);
            assert_eq!(steps.len(), 6);
            assert_eq!(steps[0].src, Slot::Swap);
            assert_eq!(steps[5].out, Slot::Swap);
            for (i, s) in steps.iter().enumerate() {
                assert_ne!(s.src, s.out);
                assert_eq!(s.params[0][2], radius as f32);
                assert_eq!(s.params[0][..2], if i % 2 == 0 { H } else { V });
            }
        }
    }

    #[test]
    fn blur_radius_is_rounded_or_the_menus() {
        assert_eq!(blur_radius(0.0), MENU_BLUR_RADIUS);
        assert_eq!(blur_radius(0.49), MENU_BLUR_RADIUS);
        assert_eq!(blur_radius(0.5), 1.0);
        assert_eq!(blur_radius(7.0), 7.0);
        assert_eq!(blur_radius(14.6), 15.0);
    }

    #[test]
    fn chains_end_in_the_main_target_and_never_read_what_they_draw() {
        for e in [
            Effect::Blur,
            Effect::Creeper,
            Effect::Spider,
            Effect::Invert,
        ] {
            let c = chain(e);
            assert_eq!(c.last().unwrap().out, Slot::Main, "{e:?}");
            for s in &c {
                assert_ne!(s.src, s.out, "{e:?}");
                assert_ne!(s.second, Some(s.out), "{e:?}");
                for t in [Some(s.src), s.second, Some(s.out)].into_iter().flatten() {
                    assert!(t == Slot::Main || e.targets().contains(&t), "{e:?} {t:?}");
                }
            }
        }
        assert_eq!(OUTLINE_CHAIN.last().unwrap().out, Slot::Outline);
        // As drawn: vanilla's passes but the copy back, between the same two targets the
        // other way round, from where the shapes are to where the outline is read.
        let drawn = outline_steps();
        assert_eq!(drawn[0].src, OUTLINE_SHAPES);
        assert_eq!(drawn.last().unwrap().out, Slot::Outline);
        assert_eq!(OUTLINE_CHAIN[3].mode, Mode::Blit);
        assert_eq!(OUTLINE_CHAIN[3].params[0], [1.0; 4]);
        for (ours, theirs) in drawn.iter().zip(&OUTLINE_CHAIN) {
            assert_ne!(ours.src, ours.out);
            assert_eq!(
                (ours.mode, ours.linear, ours.second, ours.params),
                (theirs.mode, theirs.linear, theirs.second, theirs.params)
            );
            assert_eq!((ours.src, ours.out), (theirs.out, theirs.src));
        }
        for pair in drawn.windows(2) {
            assert_eq!(pair[0].out, pair[1].src);
        }
    }

    #[test]
    fn targets_are_wanted_only_for_what_is_drawn() {
        assert!(wanted(false, &[]).is_empty());
        assert_eq!(wanted(true, &[]), [Slot::Outline, Slot::Swap]);
        let w = wanted(false, &[Effect::Spider, Effect::Invert]);
        for s in [
            Slot::Main,
            Slot::Swap,
            Slot::Temp,
            Slot::LargeBlur,
            Slot::SmallBlur,
        ] {
            assert!(w.contains(&s));
        }
        assert!(!w.contains(&Slot::Outline));
    }

    #[test]
    fn push_constants_are_laid_out_as_post_frag_declares() {
        let source = include_str!("../../ruthenium-shaders/glsl/post.frag");
        let at = source.find("uniform Push").unwrap();
        let body = &source[at..];
        let body = &body[body.find('{').unwrap() + 1..body.find('}').unwrap()];
        let bytes: usize = body
            .lines()
            .filter_map(|l| l.split_whitespace().next())
            .map(|t| match t {
                "vec4" => 16,
                "vec2" => 8,
                "uint" | "float" => 4,
                _ => 0,
            })
            .sum();
        assert_eq!(bytes, PUSH);
        // The modes agree with the shader's.
        for (name, mode) in [
            ("MODE_BOX_BLUR", Mode::BoxBlur),
            ("MODE_OUTLINE_BLUR", Mode::OutlineBlur),
            ("MODE_SOBEL", Mode::Sobel),
            ("MODE_CONVOLVE", Mode::Convolve),
            ("MODE_BITS", Mode::Bits),
            ("MODE_INVERT", Mode::Invert),
            ("MODE_BLIT", Mode::Blit),
            ("MODE_SPIDER", Mode::Spider),
            ("MODE_COPY", Mode::Copy),
        ] {
            assert!(
                source.contains(&format!("#define {name} {}u", mode as u32)),
                "{name}"
            );
        }
        let step = lens(
            Slot::SmallBlur,
            Slot::Temp,
            Slot::Swap,
            [2.35, 4.2],
            [-1.1, -1.5],
            -45.0,
            [0.21, 0.0, 0.79, 1.0],
            [0.31, 0.1, 0.69, 0.9],
        );
        let ids = |s: Slot| match s {
            Slot::SmallBlur => TextureId::MISSING,
            _ => TextureId::MISSING,
        };
        let b = push(&step, ids, [640.0, 360.0]);
        let f = |at: usize| f32::from_ne_bytes(b[at..at + 4].try_into().unwrap());
        let u = |at: usize| u32::from_ne_bytes(b[at..at + 4].try_into().unwrap());
        assert_eq!((f(0), f(4), f(8), f(12)), (640.0, 360.0, 640.0, 360.0));
        assert_eq!((u(24), u(28)), (Mode::Spider as u32, 0));
        assert_eq!((f(32), f(36), f(40), f(44)), (2.35, 4.2, -1.1, -1.5));
        assert_eq!(f(48), -45.0);
        assert_eq!((f(64), f(76)), (0.21, 1.0));
        assert_eq!((f(80), f(92)), (0.31, 0.9));
        assert!(PUSH <= ruthenium_gpu::PUSH_CONSTANT_BYTES as usize);
    }

    /// The chains against vanilla's own `post_effect/*.json` in the player's game
    /// (`RUTHENIUM_GAME_DIR`): the same passes in order, reading and drawing the same
    /// targets, filtered alike, with the same numbers.
    #[test]
    fn chains_are_vanillas() {
        use ruthenium_assets::{Id, Pack, Resources};
        let Some(dir) = std::env::var_os("RUTHENIUM_GAME_DIR").map(std::path::PathBuf::from) else {
            eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
            return;
        };
        let pack = Pack::vanilla(
            &dir.join("versions/26.3/client.jar"),
            &dir.join("assets/indexes/34.json"),
            &dir.join("assets/objects"),
        )
        .expect("vanilla pack");
        let res = Resources::new(vec![pack]);
        let slot = |t: &str| match t {
            "minecraft:main" => Slot::Main,
            "minecraft:entity_outline" => Slot::Outline,
            "swap" => Slot::Swap,
            "temp" => Slot::Temp,
            "large_blur" => Slot::LargeBlur,
            "small_blur" => Slot::SmallBlur,
            other => panic!("target {other}"),
        };
        let floats = |v: &serde_json::Value| -> Vec<f32> {
            match v {
                serde_json::Value::Array(a) => {
                    a.iter().map(|x| x.as_f64().unwrap() as f32).collect()
                }
                x => vec![x.as_f64().unwrap() as f32],
            }
        };
        let cases: [(&str, Vec<Step>); 5] = [
            ("blur", chain(Effect::Blur)),
            ("creeper", chain(Effect::Creeper)),
            ("spider", chain(Effect::Spider)),
            ("invert", chain(Effect::Invert)),
            ("entity_outline", OUTLINE_CHAIN.to_vec()),
        ];
        for (name, ours) in cases {
            let id = Id::minecraft(&format!("post_effect/{name}.json")).unwrap();
            let json = res.get(&id).expect(name).json().expect(name);
            let passes = json["passes"].as_array().unwrap();
            assert_eq!(passes.len(), ours.len(), "{name}");
            for (i, (p, s)) in passes.iter().zip(&ours).enumerate() {
                let at = format!("{name} pass {i}");
                let fragment = p["fragment_shader"].as_str().unwrap();
                let mode = match fragment {
                    "minecraft:post/box_blur" => Mode::BoxBlur,
                    "minecraft:post/entity_outline_box_blur" => Mode::OutlineBlur,
                    "minecraft:post/entity_sobel" => Mode::Sobel,
                    "minecraft:post/color_convolve" => Mode::Convolve,
                    "minecraft:post/bits" => Mode::Bits,
                    "minecraft:post/invert" => Mode::Invert,
                    "minecraft:post/blit" => Mode::Blit,
                    "minecraft:post/spiderclip" => Mode::Spider,
                    other => panic!("{at}: {other}"),
                };
                assert_eq!(s.mode, mode, "{at}");
                let inputs = p["inputs"].as_array().unwrap();
                let input = |name: &str| inputs.iter().find(|x| x["sampler_name"] == name);
                let main = input("In").unwrap();
                assert_eq!(s.src, slot(main["target"].as_str().unwrap()), "{at}");
                assert_eq!(
                    s.linear,
                    main["bilinear"].as_bool().unwrap_or(false),
                    "{at}"
                );
                let second = input("Blur");
                assert_eq!(
                    s.second,
                    second.map(|b| slot(b["target"].as_str().unwrap())),
                    "{at}"
                );
                // (The lens's blurred side is read without filtering, as post.frag does.)
                if let Some(b) = second {
                    assert!(!b["bilinear"].as_bool().unwrap_or(false), "{at}");
                }
                assert_eq!(s.out, slot(p["output"].as_str().unwrap()), "{at}");
                let uniform = |group: &str, name: &str| -> Vec<f32> {
                    let list = p["uniforms"][group]
                        .as_array()
                        .unwrap_or_else(|| panic!("{at}: {group}"));
                    floats(&list.iter().find(|u| u["name"] == name).unwrap()["value"])
                };
                let [p0, p1, p2, p3] = s.params;
                match mode {
                    Mode::BoxBlur => {
                        assert_eq!(&p0[..2], &uniform("BlurConfig", "BlurDir")[..], "{at}");
                        assert_eq!(
                            p0[2],
                            blur_radius(uniform("BlurConfig", "Radius")[0]),
                            "{at}"
                        );
                    }
                    // Its radius is the shader's own two, whatever the pass says.
                    Mode::OutlineBlur => {
                        assert_eq!(&p0[..2], &uniform("BlurConfig", "BlurDir")[..], "{at}");
                    }
                    Mode::Convolve => {
                        assert_eq!(&p0[..3], &uniform("ColorConfig", "RedMatrix")[..], "{at}");
                        assert_eq!(&p1[..3], &uniform("ColorConfig", "GreenMatrix")[..], "{at}");
                        assert_eq!(&p2[..3], &uniform("ColorConfig", "BlueMatrix")[..], "{at}");
                        // `color_convolve.fsh`'s own saturation.
                        assert_eq!(p3[0], 1.8, "{at}");
                    }
                    Mode::Bits => {
                        assert_eq!(p0[0], uniform("BitsConfig", "Resolution")[0], "{at}");
                        assert_eq!(p0[1], uniform("BitsConfig", "MosaicSize")[0], "{at}");
                        // `bits.fsh`'s own saturation.
                        assert_eq!(p0[2], 1.5, "{at}");
                    }
                    Mode::Invert => {
                        assert_eq!(p0[0], uniform("InvertConfig", "InverseAmount")[0], "{at}");
                    }
                    Mode::Blit => {
                        let modulate = p["uniforms"]["BlitConfig"]
                            .as_array()
                            .map_or(vec![1.0; 4], |_| uniform("BlitConfig", "ColorModulate"));
                        assert_eq!(&p0[..], &modulate[..], "{at}");
                    }
                    Mode::Spider => {
                        assert_eq!(p["vertex_shader"], "minecraft:post/rotscale", "{at}");
                        assert_eq!(&p0[..2], &uniform("RotScaleConfig", "InScale")[..], "{at}");
                        assert_eq!(&p0[2..], &uniform("RotScaleConfig", "InOffset")[..], "{at}");
                        assert_eq!(p1[0], uniform("RotScaleConfig", "InRotation")[0], "{at}");
                        assert_eq!(&p2[..], &uniform("SpiderConfig", "Scissor")[..], "{at}");
                        assert_eq!(&p3[..], &uniform("SpiderConfig", "Vignette")[..], "{at}");
                    }
                    Mode::Sobel | Mode::Copy => {}
                }
                if mode != Mode::Spider {
                    assert_eq!(p["vertex_shader"], "minecraft:core/screenquad", "{at}");
                }
            }
            // Each internal target the chain names is one of ours for it.
            for t in json["targets"].as_object().unwrap().keys() {
                let s = slot(t);
                match Effect::from_id(name) {
                    Some(e) => assert!(e.targets().contains(&s), "{name} {t}"),
                    None => assert_eq!(s, Slot::Swap, "{name} {t}"),
                }
            }
        }
    }
}
