//! The closed set of pipelines the renderer uses. All of them are built at start-up; adding
//! one means adding an id here and its shaders in `ruthenium-shaders`.

use ruthenium_gpu::{Blend, Depth, GraphicsDesc, vk};
use ruthenium_shaders as shaders;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum PipelineId {
    /// Full-screen gradient behind the menus.
    Background,
    /// The menus' blurred backdrop (downsample and Gaussian passes).
    Blur,
    /// GUI quads (ruthenium-ui's draw list).
    Gui,
    /// Rounded shapes and glass of the modern menus.
    Shape,
    /// Text of the modern menus (distance-field glyphs).
    Text,
    /// The development overlay's rectangles.
    Overlay,
    /// Terrain whose texels are all opaque, terrain with holes (leaves, plants, panes)
    /// and terrain that is seen through (water, stained glass, ice), which is blended
    /// over what is behind it; once for each way the atlas is filtered
    /// ([`crate::terrain::TerrainShader`]): texels with hard edges; far texels averaged,
    /// with the samples that count for nothing left out; the same with every sample
    /// taken; and hard edges without fog or fade.
    TerrainNearest,
    TerrainNearestCutout,
    TerrainNearestTranslucent,
    TerrainRgss,
    TerrainRgssCutout,
    TerrainRgssTranslucent,
    TerrainRgssReference,
    TerrainRgssReferenceCutout,
    TerrainRgssReferenceTranslucent,
    TerrainPlain,
    TerrainPlainCutout,
    TerrainPlainTranslucent,
    /// Models made of parts (block entities): without holes; with holes, seen from the
    /// front; with holes, seen from both sides; what is blended over a model in the
    /// plane it lies in (a banner's patterns); and what is blended over what is behind it
    /// (players and their heads), seen from both sides or (the invisible, as those see
    /// them who do) from the front.
    ModelSolid,
    ModelSolidPlain,
    ModelSolidMixedPlain,
    ModelSolidGlint,
    ModelSolidMixedGlint,
    ModelCutout,
    ModelCutoutPlain,
    ModelCutoutMixedPlain,
    ModelCutoutGlint,
    ModelCutoutMixedGlint,
    ModelCutoutFaces,
    ModelCutoutFacesPlain,
    ModelCutoutFacesMixedPlain,
    ModelPattern,
    ModelPatternPlain,
    ModelPatternMixedPlain,
    ModelTranslucent,
    ModelTranslucentPlain,
    ModelTranslucentUniformPlain,
    ModelTranslucentFront,
    ModelTranslucentFrontPlain,
    /// The backs alone of models with holes: a second pass over worn armour, whose fronts
    /// `ModelCutout` drew first.
    ModelCutoutBacks,
    ModelCutoutBacksPlain,
    ModelCutoutBacksMixedPlain,
    ModelCutoutBacksGlint,
    ModelCutoutBacksMixedGlint,
    /// Repeating cutout translucent (wind charge, energy swirl), unshaded emissive eyes
    /// (`RenderPipelines.EYES`: spider, enderman, phantom, copper golem, creaking), and
    /// directionally shaded translucent emissive (`RenderPipelines.ENTITY_TRANSLUCENT_EMISSIVE`:
    /// breeze eyes, warden bioluminescent layers).
    ModelRepeatTranslucent,
    ModelEyes,
    ModelEmissive,
    /// Additive repeating starfield layers of an end portal or end gateway cube
    /// (`EndCubeSpecialRenderer`), drawn over its opaque base cube.
    ModelPortal,
    /// What only leaves its depth (`RenderPipelines.WATER_MASK`: a boat's water patch,
    /// which keeps the water out of the boat).
    ModelWaterMask,
    /// Dynamic per-corner lit quads (end crystal beams, smoothly lit falling blocks).
    LitQuadSolid,
    LitQuadCutout,
    LitQuadCutoutRepeat,
    LitQuadTranslucent,
    /// Lightning bolts: coloured quads that add their light to what is behind them
    /// (`RenderPipelines.LIGHTNING`, `BlendFunction.LIGHTNING`), faded out by the fog.
    Lightning,
    /// The text on signs, and what surrounds it where it glows.
    SignText,
    SignTextOpaque,
    SignOutline,
    SignOutlineOpaque,
    /// The names over heads: where nothing is in front of them, and seen through
    /// everything.
    NameTag,
    NameTagOpaque,
    NameTagSheer,
    /// The shadows under entities, blended over the ground they lie on.
    Shadow,
    /// The cracks in a block being broken, which darken and lighten the faces they lie
    /// on; and the outline of the block the crosshair is on.
    Crack,
    Outline,
    /// The Block Overlay module's: the outline drawn over what is in front of it, and the
    /// faces of the block's shape tinted, in their planes or over what is in front.
    OutlineThrough,
    OutlineFill,
    OutlineFillThrough,
    /// The sky drawn before the world, over the cleared target: what covers what is
    /// there (the dome), what is blended over it (a sunrise's glow, the End's sky) and
    /// what adds light to it (the sun, the moon, the stars).
    SkyFlat,
    SkyBlend,
    SkyGlow,
    /// The same three drawn after the world's opaque layers, only where nothing was
    /// drawn.
    SkyFlatBehind,
    SkyBlendBehind,
    SkyGlowBehind,
    /// The boxes of the terrain's sections that are tested for being hidden behind
    /// what was drawn: they write neither colour nor depth, and their fragments that
    /// pass the depth test write that the section may be seen (`ruthenium_gpu::Occlusion`).
    CullBox,
    /// Triangles outside the picture, one for each draw command that waits for what
    /// the boxes say: their vertices write it into the commands.
    CullWrite,
    /// The clouds, blended over the world: Fancy cells seen from outside, and Fast
    /// squares seen from both sides.
    CloudsFancy,
    CloudsFast,
    /// Rain and snow, blended over the world, seen from both sides.
    Weather,
    /// The four pipelines that also draw over the world, built for a pass with a depth
    /// attachment (which they neither test nor write).
    WorldGui,
    WorldGuiFlat,
    WorldGuiUniform,
    WorldShape,
    WorldText,
    WorldOverlay,
    /// GUI quads of the HUD that are not blended as the others are, over the world: the
    /// crosshair, which turns what is behind it to its opposite, and the vignette, which
    /// darkens it.
    Crosshair,
    Vignette,
    VignetteGray,
    /// Full-screen underwater overlay (`front`): uniform NearestRepeat texture, no discard.
    WaterOverlay,
    /// Fused underwater overlay + grayscale HUD vignette in one Premultiplied pass.
    WaterVignette,
    /// Nausea's overlay, added to what is behind it (`GUI_NAUSEA_OVERLAY`).
    NauseaOverlay,
    /// A menu's layer laid over the world behind it.
    Layer,
    /// Particles: fully-opaque solid (no discard), cutout opaque, and translucent.
    ParticleSolid,
    ParticleOpaque,
    ParticleTranslucent,
    /// The passes of the post effects' chains (`crate::post`), from one target into
    /// another; the picture they made copied into a pass with a depth attachment (the
    /// window's, or the backdrop's, under the HUD); and the Glowing outline laid over
    /// the world (`RenderPipelines.ENTITY_OUTLINE_BLIT`'s blend, on colour).
    Post,
    PostOverWorld,
    OutlineComposite,
    /// Glowing entities' shapes, flat in their outline's colour, into the outline's
    /// target (no depth: they show through everything): parts seen from the front, and
    /// those seen from both sides.
    ModelOutline,
    ModelOutlineFaces,
}

impl PipelineId {
    /// Pipelines needed for the window background, menus, text, overlay, and glass
    /// backdrop before a world or graphics fixture is entered. World pipelines are built
    /// on demand once a world or world fixture starts.
    pub const STARTUP_INDICES: [usize; 7] = [
        PipelineId::Background as usize,
        PipelineId::Blur as usize,
        PipelineId::Gui as usize,
        PipelineId::Shape as usize,
        PipelineId::Text as usize,
        PipelineId::Overlay as usize,
        PipelineId::Layer as usize,
    ];

    pub const ALL: [PipelineId; 99] = [
        PipelineId::Background,
        PipelineId::Blur,
        PipelineId::Gui,
        PipelineId::Shape,
        PipelineId::Text,
        PipelineId::Overlay,
        PipelineId::TerrainNearest,
        PipelineId::TerrainNearestCutout,
        PipelineId::TerrainNearestTranslucent,
        PipelineId::TerrainRgss,
        PipelineId::TerrainRgssCutout,
        PipelineId::TerrainRgssTranslucent,
        PipelineId::TerrainRgssReference,
        PipelineId::TerrainRgssReferenceCutout,
        PipelineId::TerrainRgssReferenceTranslucent,
        PipelineId::TerrainPlain,
        PipelineId::TerrainPlainCutout,
        PipelineId::TerrainPlainTranslucent,
        PipelineId::ModelSolid,
        PipelineId::ModelSolidPlain,
        PipelineId::ModelSolidMixedPlain,
        PipelineId::ModelSolidGlint,
        PipelineId::ModelSolidMixedGlint,
        PipelineId::ModelCutout,
        PipelineId::ModelCutoutPlain,
        PipelineId::ModelCutoutMixedPlain,
        PipelineId::ModelCutoutGlint,
        PipelineId::ModelCutoutMixedGlint,
        PipelineId::ModelCutoutFaces,
        PipelineId::ModelCutoutFacesPlain,
        PipelineId::ModelCutoutFacesMixedPlain,
        PipelineId::ModelPattern,
        PipelineId::ModelPatternPlain,
        PipelineId::ModelPatternMixedPlain,
        PipelineId::ModelTranslucent,
        PipelineId::ModelTranslucentPlain,
        PipelineId::ModelTranslucentUniformPlain,
        PipelineId::ModelTranslucentFront,
        PipelineId::ModelTranslucentFrontPlain,
        PipelineId::ModelCutoutBacks,
        PipelineId::ModelCutoutBacksPlain,
        PipelineId::ModelCutoutBacksMixedPlain,
        PipelineId::ModelCutoutBacksGlint,
        PipelineId::ModelCutoutBacksMixedGlint,
        PipelineId::ModelRepeatTranslucent,
        PipelineId::ModelEyes,
        PipelineId::ModelEmissive,
        PipelineId::ModelPortal,
        PipelineId::ModelWaterMask,
        PipelineId::LitQuadSolid,
        PipelineId::LitQuadCutout,
        PipelineId::LitQuadCutoutRepeat,
        PipelineId::LitQuadTranslucent,
        PipelineId::Lightning,
        PipelineId::SignText,
        PipelineId::SignTextOpaque,
        PipelineId::SignOutline,
        PipelineId::SignOutlineOpaque,
        PipelineId::NameTag,
        PipelineId::NameTagOpaque,
        PipelineId::NameTagSheer,
        PipelineId::Shadow,
        PipelineId::Crack,
        PipelineId::Outline,
        PipelineId::OutlineThrough,
        PipelineId::OutlineFill,
        PipelineId::OutlineFillThrough,
        PipelineId::SkyFlat,
        PipelineId::SkyBlend,
        PipelineId::SkyGlow,
        PipelineId::SkyFlatBehind,
        PipelineId::SkyBlendBehind,
        PipelineId::SkyGlowBehind,
        PipelineId::CullBox,
        PipelineId::CullWrite,
        PipelineId::CloudsFancy,
        PipelineId::CloudsFast,
        PipelineId::Weather,
        PipelineId::WorldGui,
        PipelineId::WorldGuiFlat,
        PipelineId::WorldGuiUniform,
        PipelineId::WorldShape,
        PipelineId::WorldText,
        PipelineId::WorldOverlay,
        PipelineId::Crosshair,
        PipelineId::Vignette,
        PipelineId::VignetteGray,
        PipelineId::WaterOverlay,
        PipelineId::WaterVignette,
        PipelineId::NauseaOverlay,
        PipelineId::Layer,
        PipelineId::ParticleSolid,
        PipelineId::ParticleOpaque,
        PipelineId::ParticleTranslucent,
        PipelineId::Post,
        PipelineId::PostOverWorld,
        PipelineId::OutlineComposite,
        PipelineId::ModelOutline,
        PipelineId::ModelOutlineFaces,
    ];

    /// The pipeline that draws the same in a pass with a depth attachment, for the
    /// four that have one.
    pub fn over_world(self) -> PipelineId {
        match self {
            PipelineId::Gui => PipelineId::WorldGui,
            PipelineId::Shape => PipelineId::WorldShape,
            PipelineId::Text => PipelineId::WorldText,
            PipelineId::Overlay => PipelineId::WorldOverlay,
            other => other,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    /// Whether this is the pipeline of a translucent terrain layer.
    pub fn is_translucent_terrain(self) -> bool {
        matches!(
            self,
            PipelineId::TerrainNearestTranslucent
                | PipelineId::TerrainRgssTranslucent
                | PipelineId::TerrainRgssReferenceTranslucent
                | PipelineId::TerrainPlainTranslucent
        )
    }

    /// A terrain pipeline's name and its two stages; `None` for the others.
    pub fn terrain_stages(
        self,
    ) -> Option<(
        &'static str,
        &'static shaders::Spirv,
        &'static shaders::Spirv,
    )> {
        use shaders::{
            TERRAIN_MERGED_VERT as FULL_MERGED, TERRAIN_PLAIN_MERGED_VERT as PLAIN_MERGED,
            TERRAIN_PLAIN_VERT as PLAIN, TERRAIN_VERT as FULL,
        };
        Some(match self {
            PipelineId::TerrainNearest => {
                ("terrain_nearest", &FULL, &shaders::TERRAIN_NEAREST_FRAG)
            }
            PipelineId::TerrainNearestCutout => (
                "terrain_nearest_cutout",
                &FULL,
                &shaders::TERRAIN_NEAREST_CUTOUT_FRAG,
            ),
            PipelineId::TerrainNearestTranslucent => (
                "terrain_nearest_translucent",
                &FULL_MERGED,
                &shaders::TERRAIN_NEAREST_TRANSLUCENT_FRAG,
            ),
            PipelineId::TerrainRgss => ("terrain_rgss", &FULL, &shaders::TERRAIN_RGSS_FRAG),
            PipelineId::TerrainRgssTranslucent => (
                "terrain_rgss_translucent",
                &FULL_MERGED,
                &shaders::TERRAIN_RGSS_TRANSLUCENT_FRAG,
            ),
            PipelineId::TerrainRgssReferenceTranslucent => (
                "terrain_rgss_reference_translucent",
                &FULL_MERGED,
                &shaders::TERRAIN_RGSS_REFERENCE_TRANSLUCENT_FRAG,
            ),
            PipelineId::TerrainPlainTranslucent => (
                "terrain_plain_translucent",
                &PLAIN_MERGED,
                &shaders::TERRAIN_PLAIN_TRANSLUCENT_FRAG,
            ),
            PipelineId::TerrainRgssCutout => (
                "terrain_rgss_cutout",
                &FULL,
                &shaders::TERRAIN_RGSS_CUTOUT_FRAG,
            ),
            PipelineId::TerrainRgssReference => (
                "terrain_rgss_reference",
                &FULL,
                &shaders::TERRAIN_RGSS_REFERENCE_FRAG,
            ),
            PipelineId::TerrainRgssReferenceCutout => (
                "terrain_rgss_reference_cutout",
                &FULL,
                &shaders::TERRAIN_RGSS_REFERENCE_CUTOUT_FRAG,
            ),
            PipelineId::TerrainPlain => ("terrain_plain", &PLAIN, &shaders::TERRAIN_PLAIN_FRAG),
            PipelineId::TerrainPlainCutout => (
                "terrain_plain_cutout",
                &PLAIN,
                &shaders::TERRAIN_PLAIN_CUTOUT_FRAG,
            ),
            _ => return None,
        })
    }

    pub(crate) fn desc(self) -> GraphicsDesc {
        // The translucent layer is blended over what is there and writes its depth, as
        // vanilla's translucent terrain pipeline does.
        let terrain =
            |name, vertex: &shaders::Spirv, fragment: &shaders::Spirv, blend| GraphicsDesc {
                name,
                vertex: vertex.words(),
                fragment: fragment.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend,
                vertex_input: Some(crate::terrain_vertex::TERRAIN_VERTEX),
                depth: Depth::TestAndWrite,
                cull_back: true,
                cull_front: false,
                vertex_spec0: None,
            };
        let over_world = |name, of: PipelineId| GraphicsDesc {
            name,
            depth: Depth::Ignore,
            ..of.desc()
        };
        let sky_flat = |name, depth| GraphicsDesc {
            name,
            vertex: shaders::SKY_FLAT_VERT.words(),
            fragment: shaders::SKY_FLAT_FRAG.words(),
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            blend: Blend::Opaque,
            vertex_input: Some(crate::sky::SKY_FLAT_VERTEX),
            depth,
            cull_back: false,
            cull_front: false,
            vertex_spec0: None,
        };
        // Nothing of the sky is culled: its pieces are seen from inside.
        let sky = |name, blend, depth| GraphicsDesc {
            name,
            vertex: shaders::SKY_VERT.words(),
            fragment: shaders::SKY_FRAG.words(),
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            blend,
            vertex_input: Some(crate::sky::SKY_VERTEX),
            depth,
            cull_back: false,
            cull_front: false,
            vertex_spec0: None,
        };
        // The clouds are blended and write their depth, as vanilla's.
        let clouds = |name, cull_back| GraphicsDesc {
            name,
            vertex: shaders::CLOUDS_VERT.words(),
            fragment: shaders::CLOUDS_FRAG.words(),
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            blend: Blend::Alpha,
            vertex_input: Some(crate::clouds::CLOUD_FACE),
            depth: Depth::TestAndWrite,
            cull_back,
            cull_front: false,
            vertex_spec0: None,
        };
        if let Some((name, vertex, fragment)) = self.terrain_stages() {
            let blend = if self.is_translucent_terrain() {
                Blend::Alpha
            } else {
                Blend::Opaque
            };
            return terrain(name, vertex, fragment, blend);
        }
        let model_with = |name,
                          vertex: &shaders::Spirv,
                          fragment: &shaders::Spirv,
                          blend,
                          depth,
                          cull_back| GraphicsDesc {
            name,
            vertex: vertex.words(),
            fragment: fragment.words(),
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            blend,
            vertex_input: Some(crate::block_entity::renderer::MODEL_INSTANCED_VERTEX),
            depth,
            cull_back,
            cull_front: false,
            vertex_spec0: None,
        };
        let model = |name, fragment: &shaders::Spirv, blend, depth, cull_back| GraphicsDesc {
            vertex_input: Some(crate::block_entity::renderer::MODEL_VERTEX),
            ..model_with(name, &shaders::MODEL_VERT, fragment, blend, depth, cull_back)
        };
        let sign = |name, vertex: &shaders::Spirv, depth| GraphicsDesc {
            name,
            vertex: vertex.words(),
            fragment: shaders::SIGN_TEXT_FRAG.words(),
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            blend: Blend::Alpha,
            vertex_input: Some(crate::block_entity::renderer::GLYPH_VERTEX_INPUT),
            depth,
            cull_back: true,
            cull_front: false,
            vertex_spec0: None,
        };
        // The squares face the camera whichever way they are wound.
        let particle = |name, blend| GraphicsDesc {
            name,
            vertex: shaders::PARTICLE_VERT.words(),
            fragment: shaders::PARTICLE_FRAG.words(),
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            blend,
            vertex_input: None,
            depth: Depth::TestAndWrite,
            cull_back: false,
            cull_front: false,
            vertex_spec0: None,
        };
        // The shapes of what glows: no depth attachment, nothing blended.
        let glow_shape = |name, cull_back| GraphicsDesc {
            name,
            vertex: shaders::MODEL_OUTLINE_VERT.words(),
            fragment: shaders::MODEL_OUTLINE_FRAG.words(),
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            blend: Blend::Opaque,
            vertex_input: Some(crate::block_entity::renderer::MODEL_OUTLINE_VERTEX),
            depth: Depth::None,
            cull_back,
            cull_front: false,
            vertex_spec0: None,
        };
        match self {
            PipelineId::ModelOutline => glow_shape("model_outline", true),
            PipelineId::ModelOutlineFaces => glow_shape("model_outline_faces", false),
            PipelineId::Post => GraphicsDesc::flat(
                "post",
                shaders::BACKGROUND_VERT.words(),
                shaders::POST_FRAG.words(),
                Blend::Opaque,
            ),
            PipelineId::PostOverWorld => over_world("post_over_world", PipelineId::Post),
            // (The target's alpha takes the blend too; nothing reads it.)
            PipelineId::OutlineComposite => GraphicsDesc {
                blend: Blend::Alpha,
                ..over_world("outline_composite", PipelineId::Post)
            },
            PipelineId::ParticleSolid => GraphicsDesc {
                fragment: shaders::PARTICLE_SOLID_FRAG.words(),
                ..particle("particle_solid", Blend::Opaque)
            },
            PipelineId::ParticleOpaque => particle("particle_opaque", Blend::Opaque),
            PipelineId::ParticleTranslucent => particle("particle_translucent", Blend::Alpha),
            PipelineId::ModelSolid => model(
                "model_solid",
                &shaders::MODEL_SOLID_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelSolidPlain => model_with(
                "model_solid_plain",
                &shaders::MODEL_PLAIN_VERT,
                &shaders::MODEL_SOLID_PLAIN_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelSolidMixedPlain => model_with(
                "model_solid_mixed_plain",
                &shaders::MODEL_MIXED_PLAIN_VERT,
                &shaders::MODEL_SOLID_MIXED_PLAIN_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelSolidGlint => model_with(
                "model_solid_glint",
                &shaders::MODEL_GLINT_VERT,
                &shaders::MODEL_SOLID_GLINT_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelSolidMixedGlint => model_with(
                "model_solid_mixed_glint",
                &shaders::MODEL_MIXED_GLINT_VERT,
                &shaders::MODEL_SOLID_MIXED_GLINT_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelCutout => model(
                "model_cutout",
                &shaders::MODEL_CUTOUT_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelCutoutPlain => model_with(
                "model_cutout_plain",
                &shaders::MODEL_PLAIN_VERT,
                &shaders::MODEL_CUTOUT_PLAIN_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelCutoutMixedPlain => model_with(
                "model_cutout_mixed_plain",
                &shaders::MODEL_MIXED_PLAIN_VERT,
                &shaders::MODEL_CUTOUT_MIXED_PLAIN_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelCutoutGlint => model_with(
                "model_cutout_glint",
                &shaders::MODEL_GLINT_VERT,
                &shaders::MODEL_CUTOUT_GLINT_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelCutoutMixedGlint => model_with(
                "model_cutout_mixed_glint",
                &shaders::MODEL_MIXED_GLINT_VERT,
                &shaders::MODEL_CUTOUT_MIXED_GLINT_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelCutoutFaces => model(
                "model_cutout_faces",
                &shaders::MODEL_CUTOUT_FACES_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                false,
            ),
            PipelineId::ModelCutoutFacesPlain => model_with(
                "model_cutout_faces_plain",
                &shaders::MODEL_FACES_UNIFORM_VERT,
                &shaders::MODEL_FACES_UNIFORM_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                false,
            ),
            PipelineId::ModelCutoutFacesMixedPlain => model_with(
                "model_cutout_faces_mixed_plain",
                &shaders::MODEL_FACES_PLAIN_VERT,
                &shaders::MODEL_FACES_PLAIN_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                false,
            ),
            PipelineId::ModelPattern => model(
                "model_pattern",
                &shaders::MODEL_SOLID_FRAG,
                Blend::Alpha,
                Depth::Test,
                true,
            ),
            PipelineId::ModelPatternPlain => model_with(
                "model_pattern_plain",
                &shaders::MODEL_PLAIN_VERT,
                &shaders::MODEL_SOLID_PLAIN_FRAG,
                Blend::Alpha,
                Depth::Test,
                true,
            ),
            PipelineId::ModelPatternMixedPlain => model_with(
                "model_pattern_mixed_plain",
                &shaders::MODEL_MIXED_PLAIN_VERT,
                &shaders::MODEL_SOLID_MIXED_PLAIN_FRAG,
                Blend::Alpha,
                Depth::Test,
                true,
            ),
            PipelineId::ModelTranslucent => model(
                "model_translucent",
                &shaders::MODEL_CUTOUT_FACES_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                false,
            ),
            PipelineId::ModelTranslucentPlain => model_with(
                "model_translucent_plain",
                &shaders::MODEL_FACES_PLAIN_VERT,
                &shaders::MODEL_FACES_PLAIN_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                false,
            ),
            PipelineId::ModelTranslucentUniformPlain => model_with(
                "model_translucent_uniform_plain",
                &shaders::MODEL_FACES_UNIFORM_VERT,
                &shaders::MODEL_FACES_UNIFORM_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                false,
            ),
            PipelineId::ModelTranslucentFront => model(
                "model_translucent_front",
                &shaders::MODEL_CUTOUT_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelTranslucentFrontPlain => model_with(
                "model_translucent_front_plain",
                &shaders::MODEL_PLAIN_VERT,
                &shaders::MODEL_CUTOUT_PLAIN_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelCutoutBacks => GraphicsDesc {
                cull_front: true,
                ..model(
                    "model_cutout_backs",
                    &shaders::MODEL_CUTOUT_FACES_FRAG,
                    Blend::Opaque,
                    Depth::TestAndWrite,
                    false,
                )
            },
            PipelineId::ModelCutoutBacksPlain => GraphicsDesc {
                cull_front: true,
                ..model_with(
                    "model_cutout_backs_plain",
                    &shaders::MODEL_PLAIN_BACK_VERT,
                    &shaders::MODEL_CUTOUT_PLAIN_FRAG,
                    Blend::Opaque,
                    Depth::TestAndWrite,
                    false,
                )
            },
            PipelineId::ModelCutoutBacksMixedPlain => GraphicsDesc {
                cull_front: true,
                ..model_with(
                    "model_cutout_backs_mixed_plain",
                    &shaders::MODEL_MIXED_PLAIN_BACK_VERT,
                    &shaders::MODEL_CUTOUT_MIXED_PLAIN_FRAG,
                    Blend::Opaque,
                    Depth::TestAndWrite,
                    false,
                )
            },
            PipelineId::ModelCutoutBacksGlint => GraphicsDesc {
                cull_front: true,
                ..model_with(
                    "model_cutout_backs_glint",
                    &shaders::MODEL_GLINT_BACK_VERT,
                    &shaders::MODEL_CUTOUT_GLINT_FRAG,
                    Blend::Opaque,
                    Depth::TestAndWrite,
                    false,
                )
            },
            PipelineId::ModelCutoutBacksMixedGlint => GraphicsDesc {
                cull_front: true,
                ..model_with(
                    "model_cutout_backs_mixed_glint",
                    &shaders::MODEL_MIXED_GLINT_BACK_VERT,
                    &shaders::MODEL_CUTOUT_MIXED_GLINT_FRAG,
                    Blend::Opaque,
                    Depth::TestAndWrite,
                    false,
                )
            },
            PipelineId::ModelRepeatTranslucent => model(
                "model_repeat_translucent",
                &shaders::MODEL_REPEAT_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                false,
            ),
            PipelineId::ModelEyes => model(
                "model_eyes",
                &shaders::MODEL_SOLID_FRAG,
                // `RenderPipelines.EYES`: `BlendFunction.TRANSLUCENT`.
                Blend::Alpha,
                Depth::Test,
                false,
            ),
            PipelineId::ModelEmissive => model(
                "model_emissive",
                &shaders::MODEL_CUTOUT_FACES_FRAG,
                // `RenderPipelines.ENTITY_TRANSLUCENT_EMISSIVE`: `ALPHA_CUTOUT 0.1`,
                // `PER_FACE_LIGHTING`, `BlendFunction.TRANSLUCENT`, no depth write, no cull.
                Blend::Alpha,
                Depth::Test,
                false,
            ),
            PipelineId::ModelPortal => model(
                "model_portal",
                &shaders::MODEL_REPEAT_FRAG,
                Blend::Glow,
                Depth::Test,
                true,
            ),
            // (Depth tested and written, the back culled: `DepthStencilState.DEFAULT` and
            // the pipeline's own culling; its colour target's write mask is none.)
            PipelineId::ModelWaterMask => model(
                "model_water_mask",
                &shaders::MODEL_SOLID_FRAG,
                Blend::DepthOnly,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::LitQuadSolid => GraphicsDesc {
                name: "lit_quad_solid",
                vertex: shaders::LIT_QUAD_VERT.words(),
                fragment: shaders::MODEL_SOLID_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Opaque,
                vertex_input: None,
                depth: Depth::TestAndWrite,
                cull_back: true,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::LitQuadCutout => GraphicsDesc {
                name: "lit_quad_cutout",
                vertex: shaders::LIT_QUAD_VERT.words(),
                fragment: shaders::MODEL_CUTOUT_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Opaque,
                vertex_input: None,
                depth: Depth::TestAndWrite,
                cull_back: false,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::LitQuadCutoutRepeat => GraphicsDesc {
                name: "lit_quad_cutout_repeat",
                vertex: shaders::LIT_QUAD_VERT.words(),
                fragment: shaders::MODEL_REPEAT_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Opaque,
                vertex_input: None,
                depth: Depth::TestAndWrite,
                cull_back: false,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::LitQuadTranslucent => GraphicsDesc {
                name: "lit_quad_translucent",
                vertex: shaders::LIT_QUAD_VERT.words(),
                fragment: shaders::MODEL_CUTOUT_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Alpha,
                vertex_input: None,
                depth: Depth::TestAndWrite,
                cull_back: false,
                cull_front: false,
                vertex_spec0: None,
            },
            // (`LIGHTNING_SNIPPET`: the default depth test and write, and culling.)
            PipelineId::Lightning => GraphicsDesc {
                name: "lightning",
                vertex: shaders::LIGHTNING_VERT.words(),
                fragment: shaders::LIGHTNING_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Glow,
                vertex_input: None,
                depth: Depth::TestAndWrite,
                cull_back: true,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::SignText => sign("sign_text", &shaders::SIGN_TEXT_VERT, Depth::Decal),
            PipelineId::SignTextOpaque => GraphicsDesc {
                blend: Blend::Opaque,
                ..sign("sign_text_opaque", &shaders::SIGN_TEXT_VERT, Depth::Decal)
            },
            PipelineId::SignOutline => sign(
                "sign_outline",
                &shaders::SIGN_OUTLINE_VERT,
                Depth::TestAndWrite,
            ),
            PipelineId::SignOutlineOpaque => GraphicsDesc {
                blend: Blend::Opaque,
                ..sign(
                    "sign_outline_opaque",
                    &shaders::SIGN_OUTLINE_VERT,
                    Depth::TestAndWrite,
                )
            },
            PipelineId::NameTag => sign("name_tag", &shaders::SIGN_TEXT_VERT, Depth::TestAndWrite),
            PipelineId::NameTagOpaque => GraphicsDesc {
                blend: Blend::Opaque,
                ..sign(
                    "name_tag_opaque",
                    &shaders::SIGN_TEXT_VERT,
                    Depth::TestAndWrite,
                )
            },
            PipelineId::NameTagSheer => GraphicsDesc {
                fragment: shaders::SIGN_TEXT_NOFOG_FRAG.words(),
                ..sign("name_tag_sheer", &shaders::SIGN_TEXT_VERT, Depth::Ignore)
            },
            // Seen from above only, as the game's.
            PipelineId::Shadow => GraphicsDesc {
                name: "shadow",
                vertex: shaders::SHADOW_VERT.words(),
                fragment: shaders::SHADOW_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Alpha,
                vertex_input: None,
                depth: Depth::Test,
                cull_back: true,
                cull_front: false,
                vertex_spec0: None,
            },
            // In the planes of the faces they are on, and a little nearer.
            PipelineId::Crack => GraphicsDesc {
                name: "crack",
                vertex: shaders::CRACK_VERT.words(),
                fragment: shaders::MODEL_REPEAT_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Multiply,
                vertex_input: None,
                depth: Depth::TestDecal,
                cull_back: true,
                cull_front: false,
                vertex_spec0: None,
            },
            // A line's strip faces whichever way its ends lie on the target.
            PipelineId::Outline => GraphicsDesc {
                name: "outline",
                vertex: shaders::OUTLINE_VERT.words(),
                fragment: shaders::OUTLINE_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Alpha,
                vertex_input: None,
                depth: Depth::TestAndWrite,
                cull_back: false,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::OutlineThrough => over_world("outline_through", PipelineId::Outline),
            // Seen from outside only, so that each point of a box is tinted once, and
            // each point of the shape's surface by one box only (outline_fill.frag).
            PipelineId::OutlineFill => GraphicsDesc {
                name: "outline_fill",
                vertex: shaders::OUTLINE_FILL_VERT.words(),
                fragment: shaders::OUTLINE_FILL_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Alpha,
                vertex_input: None,
                depth: Depth::TestDecal,
                cull_back: true,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::OutlineFillThrough => {
                over_world("outline_fill_through", PipelineId::OutlineFill)
            }
            PipelineId::SkyFlat => sky_flat("sky_flat", Depth::Ignore),
            PipelineId::SkyBlend => sky("sky_blend", Blend::Alpha, Depth::Ignore),
            PipelineId::SkyGlow => sky("sky_glow", Blend::Glow, Depth::Ignore),
            PipelineId::SkyFlatBehind => sky_flat("sky_flat_behind", Depth::Test),
            PipelineId::SkyBlendBehind => sky("sky_blend_behind", Blend::Alpha, Depth::Test),
            PipelineId::SkyGlowBehind => sky("sky_glow_behind", Blend::Glow, Depth::Test),
            // A little nearer than the box is, so that the last bit of a depth never
            // hides a section whose mesh would have passed; only the faces towards
            // the camera, which is outside every box that is drawn.
            PipelineId::CullBox => GraphicsDesc {
                name: "cull_box",
                vertex: shaders::CULL_BOX_VERT.words(),
                fragment: shaders::CULL_BOX_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::DepthOnly,
                vertex_input: None,
                depth: Depth::TestDecal,
                cull_back: true,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::CullWrite => GraphicsDesc {
                name: "cull_write",
                vertex: shaders::CULL_WRITE_VERT.words(),
                fragment: &[],
                topology: vk::PrimitiveTopology::POINT_LIST,
                blend: Blend::DepthOnly,
                vertex_input: None,
                depth: Depth::NoAttachments,
                cull_back: false,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::CloudsFancy => clouds("clouds_fancy", true),
            PipelineId::CloudsFast => clouds("clouds_fast", false),
            // Tested against the world's depth, not written, as vanilla's.
            PipelineId::Weather => GraphicsDesc {
                name: "weather",
                vertex: shaders::WEATHER_VERT.words(),
                fragment: shaders::WEATHER_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Alpha,
                vertex_input: None,
                depth: Depth::Test,
                cull_back: false,
                cull_front: false,
                vertex_spec0: None,
            },
            // Handled above.
            PipelineId::TerrainNearest
            | PipelineId::TerrainNearestCutout
            | PipelineId::TerrainRgss
            | PipelineId::TerrainRgssCutout
            | PipelineId::TerrainRgssReference
            | PipelineId::TerrainRgssReferenceCutout
            | PipelineId::TerrainPlain
            | PipelineId::TerrainPlainCutout
            | PipelineId::TerrainNearestTranslucent
            | PipelineId::TerrainRgssTranslucent
            | PipelineId::TerrainRgssReferenceTranslucent
            | PipelineId::TerrainPlainTranslucent => unreachable!("a terrain pipeline"),
            PipelineId::WorldGui => over_world("gui_world", PipelineId::Gui),
            PipelineId::WorldGuiFlat => GraphicsDesc {
                vertex: shaders::GUI_FLAT_VERT.words(),
                fragment: shaders::GUI_FLAT_FRAG.words(),
                ..over_world("gui_world_flat", PipelineId::Gui)
            },
            PipelineId::WorldGuiUniform => GraphicsDesc {
                vertex: shaders::GUI_UNIFORM_VERT.words(),
                fragment: shaders::GUI_UNIFORM_FRAG.words(),
                ..over_world("gui_world_uniform", PipelineId::Gui)
            },
            PipelineId::WorldShape => over_world("shape_world", PipelineId::Shape),
            PipelineId::WorldText => over_world("text_world", PipelineId::Text),
            PipelineId::WorldOverlay => over_world("overlay_world", PipelineId::Overlay),
            PipelineId::Crosshair => GraphicsDesc {
                blend: Blend::Invert,
                ..over_world("crosshair", PipelineId::Gui)
            },
            PipelineId::Vignette => GraphicsDesc {
                vertex: shaders::VIGNETTE_VERT.words(),
                fragment: shaders::VIGNETTE_FRAG.words(),
                blend: Blend::Darken,
                ..over_world("vignette", PipelineId::Gui)
            },
            PipelineId::VignetteGray => GraphicsDesc {
                vertex: shaders::VIGNETTE_VERT.words(),
                fragment: shaders::VIGNETTE_GRAY_FRAG.words(),
                blend: Blend::DarkenAlpha,
                ..over_world("vignette_gray", PipelineId::Gui)
            },
            PipelineId::WaterOverlay => GraphicsDesc {
                vertex: shaders::WATER_OVERLAY_VERT.words(),
                fragment: shaders::WATER_OVERLAY_FRAG.words(),
                blend: Blend::Alpha,
                ..over_world("water_overlay", PipelineId::Gui)
            },
            PipelineId::WaterVignette => GraphicsDesc {
                vertex: shaders::WATER_VIGNETTE_VERT.words(),
                fragment: shaders::WATER_VIGNETTE_FRAG.words(),
                blend: Blend::Premultiplied,
                ..over_world("water_vignette", PipelineId::Gui)
            },
            PipelineId::NauseaOverlay => GraphicsDesc {
                blend: Blend::Add,
                ..over_world("nausea_overlay", PipelineId::Gui)
            },
            PipelineId::Background => GraphicsDesc::flat(
                "background",
                shaders::BACKGROUND_VERT.words(),
                shaders::BACKGROUND_FRAG.words(),
                Blend::Opaque,
            ),
            PipelineId::Blur => GraphicsDesc::flat(
                "blur",
                shaders::BACKGROUND_VERT.words(),
                shaders::BLUR_FRAG.words(),
                Blend::Opaque,
            ),
            PipelineId::Layer => GraphicsDesc::flat(
                "layer",
                shaders::BACKGROUND_VERT.words(),
                shaders::BLUR_FRAG.words(),
                Blend::Premultiplied,
            ),
            PipelineId::Shape => GraphicsDesc::flat(
                "shape",
                shaders::SHAPE_VERT.words(),
                shaders::SHAPE_FRAG.words(),
                Blend::Alpha,
            ),
            PipelineId::Text => GraphicsDesc::flat(
                "text",
                shaders::TEXT_VERT.words(),
                shaders::TEXT_FRAG.words(),
                Blend::Alpha,
            ),
            PipelineId::Gui => GraphicsDesc::flat(
                "gui",
                shaders::GUI_VERT.words(),
                shaders::GUI_FRAG.words(),
                Blend::Alpha,
            ),
            PipelineId::Overlay => GraphicsDesc::flat(
                "overlay",
                shaders::OVERLAY_VERT.words(),
                shaders::OVERLAY_FRAG.words(),
                Blend::Alpha,
            ),
        }
    }
}

/// Descriptions of every pipeline, indexed by [`PipelineId::index`], with terrain
/// vertex shader specialization and subgroup-vote occlusion tailored to the active GPU.
pub fn descs_for(
    use_terrain_lightmap_lut: bool,
    fragment_subgroup_vote: bool,
) -> [GraphicsDesc; PipelineId::ALL.len()] {
    let lut = u32::from(use_terrain_lightmap_lut);
    PipelineId::ALL.map(|id| {
        let mut d = id.desc();
        if id.terrain_stages().is_some() {
            d.vertex_spec0 = Some(lut);
        }
        if id == PipelineId::CullBox && fragment_subgroup_vote {
            d.fragment = shaders::CULL_BOX_VOTE_FRAG.words();
        }
        d
    })
}

/// Descriptions of every pipeline, indexed by [`PipelineId::index`].
#[cfg(test)]
pub fn descs() -> [GraphicsDesc; PipelineId::ALL.len()] {
    descs_for(false, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_index_the_table_in_order() {
        for (i, id) in PipelineId::ALL.iter().enumerate() {
            assert_eq!(id.index(), i);
        }
        let emissive = PipelineId::ModelEmissive.desc();
        assert_eq!(emissive.blend, Blend::Alpha);
        assert_eq!(emissive.depth, Depth::Test);
        assert!(!emissive.cull_back);
    }

    #[test]
    fn pipelines_stay_inside_the_portability_subset() {
        // Triangle lists and point lists only: fans are optional in the subset (triangleFans).
        for d in descs() {
            assert!(
                matches!(
                    d.topology,
                    vk::PrimitiveTopology::TRIANGLE_LIST | vk::PrimitiveTopology::POINT_LIST
                ),
                "{}: {:?}",
                d.name,
                d.topology
            );
        }
    }

    #[test]
    fn push_constant_budgets_agree() {
        assert_eq!(
            ruthenium_gpu::PUSH_CONSTANT_BYTES,
            shaders::PUSH_CONSTANT_BYTES
        );
    }

    /// The value of `#define name value` in a GLSL source.
    fn define(source: &str, name: &str) -> Option<u32> {
        source.lines().find_map(|l| {
            let mut words = l.split_whitespace();
            (words.next() == Some("#define") && words.next() == Some(name))
                .then(|| words.next()?.parse().ok())
                .flatten()
        })
    }

    #[test]
    fn texture_table_indices_agree_with_glsl() {
        let glsl = include_str!("../../ruthenium-shaders/glsl/include/textures.glsl");
        assert_eq!(
            define(glsl, "SAMPLER_COUNT"),
            Some(ruthenium_gpu::SAMPLER_COUNT)
        );
        for s in ruthenium_gpu::SamplerId::ALL {
            assert_eq!(define(glsl, s.glsl_name()), Some(s.index()), "{s:?}");
        }
        assert_eq!(
            define(glsl, "TEXTURE_MISSING"),
            Some(ruthenium_gpu::TextureId::MISSING.index())
        );
        let gui = include_str!("../../ruthenium-shaders/glsl/gui.frag");
        assert!(gui.contains(&format!(
            "#define GUI_NO_TEXTURE {:#X}u",
            ruthenium_ui::NO_TEXTURE
        )));
        let gui_vert = include_str!("../../ruthenium-shaders/glsl/gui.vert");
        assert!(gui_vert.contains(&format!(
            "#define GUI_NO_TEXTURE {:#X}u",
            ruthenium_ui::NO_TEXTURE
        )));
        assert!(gui_vert.contains(&format!(
            "#define GUI_SHAPE {:#X}u",
            ruthenium_ui::SHAPE_QUAD
        )));
        let frame = include_str!("../../ruthenium-shaders/glsl/include/frame.glsl");
        assert_eq!(
            define(frame, "FRAME_DATA_SET"),
            Some(ruthenium_gpu::FRAME_DATA_SET)
        );
        let push = include_str!("../../ruthenium-shaders/glsl/include/push.glsl");
        assert_eq!(
            define(push, "PUSH_CONSTANT_BYTES"),
            Some(ruthenium_gpu::PUSH_CONSTANT_BYTES)
        );
    }
}
