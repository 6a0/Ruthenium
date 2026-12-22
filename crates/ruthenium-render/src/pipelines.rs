//! The closed set of pipelines the renderer uses. All of them are built at start-up; adding
//! one means adding an id here and its shaders in `ruthenium-shaders`.

use ruthenium_gpu::{Blend, Depth, GraphicsDesc, VertexAttribute, VertexInput, vk};
use ruthenium_shaders as shaders;

/// Per-instance 104-byte vertex layout for `particle.vert` (binding 0,
/// `VK_VERTEX_INPUT_RATE_INSTANCE`).
pub const PARTICLE_VERTEX: VertexInput = VertexInput {
    stride: 104,
    attributes: &[
        VertexAttribute {
            offset: 0,
            format: vk::Format::R32G32B32A32_SFLOAT,
        },
        VertexAttribute {
            offset: 16,
            format: vk::Format::R32G32B32A32_SFLOAT,
        },
        VertexAttribute {
            offset: 32,
            format: vk::Format::R32G32B32A32_SFLOAT,
        },
        VertexAttribute {
            offset: 56,
            format: vk::Format::R32G32_UINT,
        },
        VertexAttribute {
            offset: 64,
            format: vk::Format::R32G32B32A32_SFLOAT,
        },
        VertexAttribute {
            offset: 80,
            format: vk::Format::R32G32B32A32_SFLOAT,
        },
        VertexAttribute {
            offset: 96,
            format: vk::Format::R32G32_SFLOAT,
        },
        VertexAttribute {
            offset: 48,
            format: vk::Format::R8G8B8A8_UNORM,
        },
        VertexAttribute {
            offset: 52,
            format: vk::Format::R8G8B8A8_UNORM,
        },
    ],
    per_instance: true,
    instance_stride: 0,
    instance_attributes: &[],
};

/// Dual-binding vertex layout for `ModelPlan*` (`PLAN_SSBO`) pipelines: binding 0 carries
/// the 24-byte mesh vertex (`a_position`, `a_uv`, `a_normal`), and binding 1 carries the
/// 16-byte per-instance `PlayerPlanPart` (`uvec4 a_plan` at location 3, and its colour
/// word's bytes read as a colour, `a_plan_colour` at location 4).
pub const MODEL_PLAN_VERTEX: VertexInput = VertexInput {
    stride: crate::block_entity::renderer::MODEL_VERTEX.stride,
    attributes: crate::block_entity::renderer::MODEL_VERTEX.attributes,
    per_instance: false,
    instance_stride: 16,
    instance_attributes: &[
        PLAN_PART,
        VertexAttribute {
            offset: 8,
            format: vk::Format::R8G8B8A8_UNORM,
        },
    ],
};

/// A `PlayerPlanPart`'s four words.
const PLAN_PART: VertexAttribute = VertexAttribute {
    offset: 0,
    format: vk::Format::R32G32B32A32_UINT,
};

/// [`MODEL_PLAN_VERTEX`] without the normal, which `model_plan_outline.vert` does not
/// read: the plan's record is at location 2.
pub const MODEL_PLAN_OUTLINE_VERTEX: VertexInput = VertexInput {
    stride: crate::block_entity::renderer::MODEL_OUTLINE_VERTEX.stride,
    attributes: crate::block_entity::renderer::MODEL_OUTLINE_VERTEX.attributes,
    per_instance: false,
    instance_stride: 16,
    instance_attributes: &[PLAN_PART],
};

/// Position-only vertex layout for `sky_flat.vert` reading from `SKY_VERTEX`'s 24-byte stride.
const SKY_FLAT_POS_VERTEX: VertexInput = VertexInput {
    stride: crate::sky::SKY_VERTEX_BYTES as u32,
    attributes: &[VertexAttribute {
        offset: 0,
        format: vk::Format::R32G32B32_SFLOAT,
    }],
    per_instance: false,
    instance_stride: 0,
    instance_attributes: &[],
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum PipelineId {
    /// Full-screen gradient behind the menus.
    Background,
    /// The menus' blurred backdrop (downsample and Gaussian passes).
    Blur,
    /// GUI quads (ruthenium-ui's draw list), plus flat and uniform-texture fast paths.
    Gui,
    GuiFlat,
    GuiUniform,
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
    TerrainRgssNoFog,
    TerrainRgssCutout,
    TerrainRgssCutoutNoFog,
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
    ModelSolidPlainNoFog,
    ModelSolidMixedPlain,
    ModelSolidMixedPlainNoFog,
    ModelSolidGlint,
    ModelSolidMixedGlint,
    ModelCutout,
    ModelCutoutPlain,
    ModelCutoutPlainNoFog,
    ModelCutoutMixedPlain,
    ModelCutoutMixedPlainNoFog,
    ModelCutoutGlint,
    ModelCutoutMixedGlint,
    ModelCutoutFaces,
    ModelCutoutFacesPlain,
    ModelCutoutFacesPlainNoFog,
    ModelCutoutFacesMixedPlain,
    ModelCutoutFacesMixedPlainNoFog,
    ModelPattern,
    ModelPatternPlain,
    ModelPatternPlainNoFog,
    ModelPatternMixedPlain,
    ModelPatternMixedPlainNoFog,
    ModelTranslucent,
    ModelTranslucentPlain,
    ModelTranslucentPlainNoFog,
    ModelTranslucentUniformPlain,
    ModelTranslucentUniformPlainNoFog,
    ModelTranslucentFront,
    ModelTranslucentFrontPlain,
    ModelTranslucentFrontPlainNoFog,
    ModelTranslucentFrontMixedPlain,
    ModelTranslucentFrontMixedPlainNoFog,
    /// The backs alone of models with holes: a second pass over worn armour, whose fronts
    /// `ModelCutout` drew first.
    ModelCutoutBacks,
    ModelCutoutBacksPlain,
    ModelCutoutBacksPlainNoFog,
    ModelCutoutBacksMixedPlain,
    ModelCutoutBacksMixedPlainNoFog,
    ModelCutoutBacksGlint,
    ModelCutoutBacksMixedGlint,
    /// GPU-side `PersistentPlayerPlan` pipelines reading 16-byte `PlayerPlanPart` from
    /// binding 1 and fetching shared 48-byte limb `Affine` + 4-byte `packed_light` records
    /// from `FrameData` (with full fog support; `limbs_base`/`lights_base` at push bytes 112..120).
    ModelPlanSolid,
    ModelPlanSolidMixed,
    ModelPlanSolidGlint,
    ModelPlanSolidMixedGlint,
    ModelPlanCutout,
    ModelPlanCutoutMixed,
    ModelPlanCutoutGlint,
    ModelPlanCutoutMixedGlint,
    ModelPlanCutoutFaces,
    ModelPlanCutoutFacesMixed,
    ModelPlanTranslucent,
    ModelPlanTranslucentUniform,
    ModelPlanTranslucentFront,
    ModelPlanTranslucentFrontMixed,
    ModelPlanCutoutBacks,
    ModelPlanCutoutBacksMixed,
    ModelPlanCutoutBacksGlint,
    ModelPlanCutoutBacksMixedGlint,
    /// Repeating cutout translucent (wind charge, energy swirl), unshaded emissive eyes
    /// (`RenderPipelines.EYES`: spider, enderman, phantom, copper golem, creaking), and
    /// directionally shaded translucent emissive (`RenderPipelines.ENTITY_TRANSLUCENT_EMISSIVE`:
    /// breeze eyes, warden bioluminescent layers).
    ModelRepeatTranslucent,
    ModelEyes,
    ModelEmissive,
    /// The faces of end portals and end gateways (`RenderPipelines.END_PORTAL`,
    /// `END_GATEWAY`).
    ModelPortal,
    /// What only leaves its depth (`RenderPipelines.WATER_MASK`: a boat's water patch,
    /// which keeps the water out of the boat).
    ModelWaterMask,
    /// Dynamic per-corner lit quads (end crystal beams, paintings, the fire over the view).
    LitQuadSolid,
    LitQuadCutout,
    LitQuadCutoutRepeat,
    LitQuadTranslucent,
    /// Blocks out of their place, falling or moved by pistons (`RenderPipelines.SOLID_BLOCK`,
    /// `CUTOUT_BLOCK`, `TRANSLUCENT_BLOCK`).
    LitBlockSolid,
    LitBlockCutout,
    LitBlockTranslucent,
    /// A beacon's beam, whose picture repeats up it (`RenderPipelines.BEACON_BEAM_OPAQUE`),
    /// and what is seen through around it (`BEACON_BEAM_TRANSLUCENT`: blended, its
    /// depth tested and not written).
    LitQuadBeam,
    LitQuadBeamGlow,
    /// Lightning bolts: coloured quads that add their light to what is behind them
    /// (`RenderPipelines.LIGHTNING`, `BlendFunction.LIGHTNING`), faded out by the fog.
    Lightning,
    /// The text on signs, and what surrounds it where it glows.
    SignText,
    SignTextNoFog,
    SignTextOpaque,
    SignTextOpaqueNoFog,
    SignOutline,
    SignOutlineNoFog,
    SignOutlineOpaque,
    SignOutlineOpaqueNoFog,
    /// The names over heads: where nothing is in front of them, and (text displays' too)
    /// seen through everything.
    NameTag,
    NameTagOpaque,
    NameTagOpaqueNoFog,
    /// The grounds of text displays, whose text is drawn as signs' is.
    DisplayTextBg,
    DisplayTextBgNoFog,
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
    WorldGuiFlatOpaque,
    WorldGuiUniform,
    WorldGuiUniformOpaque,
    WorldGuiUniformPremul,
    WorldShape,
    WorldText,
    WorldOverlay,
    /// GUI quads of the HUD that are not blended as the others are, over the world: the
    /// crosshair, which turns what is behind it to its opposite, and the vignette, which
    /// darkens it.
    Crosshair,
    CrosshairUniform,
    CameraOverlayAlpha,
    /// Nausea's overlay, added to what is behind it (`GUI_NAUSEA_OVERLAY`).
    CameraOverlayAdd,
    Vignette,
    VignetteGray,
    /// Full-screen underwater overlay (`front`): uniform NearestRepeat texture, no discard.
    WaterOverlay,
    /// Fused underwater overlay + grayscale HUD vignette in one Premultiplied pass.
    WaterVignette,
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
    /// The same for the players drawn from the persistent plan: their parts as the plan's
    /// 16-byte records (`model_plan_outline.vert`).
    ModelPlanOutline,
    ModelPlanOutlineFaces,
}

impl PipelineId {
    /// Pipelines needed for the window background, menus, text, overlay, and glass
    /// backdrop before a world or graphics fixture is entered. World pipelines are built
    /// on demand once a world or world fixture starts.
    pub const STARTUP_INDICES: [usize; 9] = [
        PipelineId::Background as usize,
        PipelineId::Blur as usize,
        PipelineId::Gui as usize,
        PipelineId::GuiFlat as usize,
        PipelineId::GuiUniform as usize,
        PipelineId::Shape as usize,
        PipelineId::Text as usize,
        PipelineId::Overlay as usize,
        PipelineId::Layer as usize,
    ];

    pub const ALL: [PipelineId; 155] = [
        PipelineId::Background,
        PipelineId::Blur,
        PipelineId::Gui,
        PipelineId::GuiFlat,
        PipelineId::GuiUniform,
        PipelineId::Shape,
        PipelineId::Text,
        PipelineId::Overlay,
        PipelineId::TerrainNearest,
        PipelineId::TerrainNearestCutout,
        PipelineId::TerrainNearestTranslucent,
        PipelineId::TerrainRgss,
        PipelineId::TerrainRgssNoFog,
        PipelineId::TerrainRgssCutout,
        PipelineId::TerrainRgssCutoutNoFog,
        PipelineId::TerrainRgssTranslucent,
        PipelineId::TerrainRgssReference,
        PipelineId::TerrainRgssReferenceCutout,
        PipelineId::TerrainRgssReferenceTranslucent,
        PipelineId::TerrainPlain,
        PipelineId::TerrainPlainCutout,
        PipelineId::TerrainPlainTranslucent,
        PipelineId::ModelSolid,
        PipelineId::ModelSolidPlain,
        PipelineId::ModelSolidPlainNoFog,
        PipelineId::ModelSolidMixedPlain,
        PipelineId::ModelSolidMixedPlainNoFog,
        PipelineId::ModelSolidGlint,
        PipelineId::ModelSolidMixedGlint,
        PipelineId::ModelCutout,
        PipelineId::ModelCutoutPlain,
        PipelineId::ModelCutoutPlainNoFog,
        PipelineId::ModelCutoutMixedPlain,
        PipelineId::ModelCutoutMixedPlainNoFog,
        PipelineId::ModelCutoutGlint,
        PipelineId::ModelCutoutMixedGlint,
        PipelineId::ModelCutoutFaces,
        PipelineId::ModelCutoutFacesPlain,
        PipelineId::ModelCutoutFacesPlainNoFog,
        PipelineId::ModelCutoutFacesMixedPlain,
        PipelineId::ModelCutoutFacesMixedPlainNoFog,
        PipelineId::ModelPattern,
        PipelineId::ModelPatternPlain,
        PipelineId::ModelPatternPlainNoFog,
        PipelineId::ModelPatternMixedPlain,
        PipelineId::ModelPatternMixedPlainNoFog,
        PipelineId::ModelTranslucent,
        PipelineId::ModelTranslucentPlain,
        PipelineId::ModelTranslucentPlainNoFog,
        PipelineId::ModelTranslucentUniformPlain,
        PipelineId::ModelTranslucentUniformPlainNoFog,
        PipelineId::ModelTranslucentFront,
        PipelineId::ModelTranslucentFrontPlain,
        PipelineId::ModelTranslucentFrontPlainNoFog,
        PipelineId::ModelTranslucentFrontMixedPlain,
        PipelineId::ModelTranslucentFrontMixedPlainNoFog,
        PipelineId::ModelCutoutBacks,
        PipelineId::ModelCutoutBacksPlain,
        PipelineId::ModelCutoutBacksPlainNoFog,
        PipelineId::ModelCutoutBacksMixedPlain,
        PipelineId::ModelCutoutBacksMixedPlainNoFog,
        PipelineId::ModelCutoutBacksGlint,
        PipelineId::ModelCutoutBacksMixedGlint,
        PipelineId::ModelPlanSolid,
        PipelineId::ModelPlanSolidMixed,
        PipelineId::ModelPlanSolidGlint,
        PipelineId::ModelPlanSolidMixedGlint,
        PipelineId::ModelPlanCutout,
        PipelineId::ModelPlanCutoutMixed,
        PipelineId::ModelPlanCutoutGlint,
        PipelineId::ModelPlanCutoutMixedGlint,
        PipelineId::ModelPlanCutoutFaces,
        PipelineId::ModelPlanCutoutFacesMixed,
        PipelineId::ModelPlanTranslucent,
        PipelineId::ModelPlanTranslucentUniform,
        PipelineId::ModelPlanTranslucentFront,
        PipelineId::ModelPlanTranslucentFrontMixed,
        PipelineId::ModelPlanCutoutBacks,
        PipelineId::ModelPlanCutoutBacksMixed,
        PipelineId::ModelPlanCutoutBacksGlint,
        PipelineId::ModelPlanCutoutBacksMixedGlint,
        PipelineId::ModelRepeatTranslucent,
        PipelineId::ModelEyes,
        PipelineId::ModelEmissive,
        PipelineId::ModelPortal,
        PipelineId::ModelWaterMask,
        PipelineId::LitQuadSolid,
        PipelineId::LitQuadCutout,
        PipelineId::LitQuadCutoutRepeat,
        PipelineId::LitQuadTranslucent,
        PipelineId::LitBlockSolid,
        PipelineId::LitBlockCutout,
        PipelineId::LitBlockTranslucent,
        PipelineId::LitQuadBeam,
        PipelineId::LitQuadBeamGlow,
        PipelineId::Lightning,
        PipelineId::SignText,
        PipelineId::SignTextNoFog,
        PipelineId::SignTextOpaque,
        PipelineId::SignTextOpaqueNoFog,
        PipelineId::SignOutline,
        PipelineId::SignOutlineNoFog,
        PipelineId::SignOutlineOpaque,
        PipelineId::SignOutlineOpaqueNoFog,
        PipelineId::NameTag,
        PipelineId::NameTagOpaque,
        PipelineId::NameTagOpaqueNoFog,
        PipelineId::DisplayTextBg,
        PipelineId::DisplayTextBgNoFog,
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
        PipelineId::WorldGuiFlatOpaque,
        PipelineId::WorldGuiUniform,
        PipelineId::WorldGuiUniformOpaque,
        PipelineId::WorldGuiUniformPremul,
        PipelineId::WorldShape,
        PipelineId::WorldText,
        PipelineId::WorldOverlay,
        PipelineId::Crosshair,
        PipelineId::CrosshairUniform,
        PipelineId::CameraOverlayAlpha,
        PipelineId::CameraOverlayAdd,
        PipelineId::Vignette,
        PipelineId::VignetteGray,
        PipelineId::WaterOverlay,
        PipelineId::WaterVignette,
        PipelineId::Layer,
        PipelineId::ParticleSolid,
        PipelineId::ParticleOpaque,
        PipelineId::ParticleTranslucent,
        PipelineId::Post,
        PipelineId::PostOverWorld,
        PipelineId::OutlineComposite,
        PipelineId::ModelOutline,
        PipelineId::ModelOutlineFaces,
        PipelineId::ModelPlanOutline,
        PipelineId::ModelPlanOutlineFaces,
    ];

    /// The pipeline that draws the same in a pass with a depth attachment, for the
    /// ones that have one.
    pub fn over_world(self) -> PipelineId {
        match self {
            PipelineId::Gui => PipelineId::WorldGui,
            PipelineId::GuiFlat => PipelineId::WorldGuiFlat,
            PipelineId::GuiUniform => PipelineId::WorldGuiUniform,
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

    /// The no-fog (`vec2 v_uv`, zero fog branch/math) twin of a plain `Model*` pipeline,
    /// when one exists.
    pub const fn nofog(self) -> Option<PipelineId> {
        match self {
            PipelineId::ModelSolidPlain => Some(PipelineId::ModelSolidPlainNoFog),
            PipelineId::ModelSolidMixedPlain => Some(PipelineId::ModelSolidMixedPlainNoFog),
            PipelineId::ModelCutoutPlain => Some(PipelineId::ModelCutoutPlainNoFog),
            PipelineId::ModelCutoutMixedPlain => Some(PipelineId::ModelCutoutMixedPlainNoFog),
            PipelineId::ModelCutoutFacesPlain => Some(PipelineId::ModelCutoutFacesPlainNoFog),
            PipelineId::ModelCutoutFacesMixedPlain => {
                Some(PipelineId::ModelCutoutFacesMixedPlainNoFog)
            }
            PipelineId::ModelPatternPlain => Some(PipelineId::ModelPatternPlainNoFog),
            PipelineId::ModelPatternMixedPlain => Some(PipelineId::ModelPatternMixedPlainNoFog),
            PipelineId::ModelTranslucentPlain => Some(PipelineId::ModelTranslucentPlainNoFog),
            PipelineId::ModelTranslucentUniformPlain => {
                Some(PipelineId::ModelTranslucentUniformPlainNoFog)
            }
            PipelineId::ModelTranslucentFrontPlain => {
                Some(PipelineId::ModelTranslucentFrontPlainNoFog)
            }
            PipelineId::ModelTranslucentFrontMixedPlain => {
                Some(PipelineId::ModelTranslucentFrontMixedPlainNoFog)
            }
            PipelineId::ModelCutoutBacksPlain => Some(PipelineId::ModelCutoutBacksPlainNoFog),
            PipelineId::ModelCutoutBacksMixedPlain => {
                Some(PipelineId::ModelCutoutBacksMixedPlainNoFog)
            }
            _ => None,
        }
    }

    /// The GPU-side `PersistentPlayerPlan` (`PLAN_SSBO`, 16-byte binding 1, full fog) twin
    /// of a `Model*` pipeline, when one exists.
    pub const fn plan(self) -> Option<PipelineId> {
        match self {
            PipelineId::ModelSolidPlain | PipelineId::ModelSolidPlainNoFog => {
                Some(PipelineId::ModelPlanSolid)
            }
            PipelineId::ModelSolidMixedPlain | PipelineId::ModelSolidMixedPlainNoFog => {
                Some(PipelineId::ModelPlanSolidMixed)
            }
            PipelineId::ModelSolidGlint => Some(PipelineId::ModelPlanSolidGlint),
            PipelineId::ModelSolidMixedGlint => Some(PipelineId::ModelPlanSolidMixedGlint),
            PipelineId::ModelCutoutPlain | PipelineId::ModelCutoutPlainNoFog => {
                Some(PipelineId::ModelPlanCutout)
            }
            PipelineId::ModelCutoutMixedPlain | PipelineId::ModelCutoutMixedPlainNoFog => {
                Some(PipelineId::ModelPlanCutoutMixed)
            }
            PipelineId::ModelCutoutGlint => Some(PipelineId::ModelPlanCutoutGlint),
            PipelineId::ModelCutoutMixedGlint => Some(PipelineId::ModelPlanCutoutMixedGlint),
            PipelineId::ModelCutoutFacesPlain | PipelineId::ModelCutoutFacesPlainNoFog => {
                Some(PipelineId::ModelPlanCutoutFaces)
            }
            PipelineId::ModelCutoutFacesMixedPlain
            | PipelineId::ModelCutoutFacesMixedPlainNoFog => {
                Some(PipelineId::ModelPlanCutoutFacesMixed)
            }
            PipelineId::ModelTranslucentPlain | PipelineId::ModelTranslucentPlainNoFog => {
                Some(PipelineId::ModelPlanTranslucent)
            }
            PipelineId::ModelTranslucentUniformPlain
            | PipelineId::ModelTranslucentUniformPlainNoFog => {
                Some(PipelineId::ModelPlanTranslucentUniform)
            }
            PipelineId::ModelTranslucentFrontPlain
            | PipelineId::ModelTranslucentFrontPlainNoFog => {
                Some(PipelineId::ModelPlanTranslucentFront)
            }
            PipelineId::ModelTranslucentFrontMixedPlain
            | PipelineId::ModelTranslucentFrontMixedPlainNoFog => {
                Some(PipelineId::ModelPlanTranslucentFrontMixed)
            }
            PipelineId::ModelCutoutBacksPlain | PipelineId::ModelCutoutBacksPlainNoFog => {
                Some(PipelineId::ModelPlanCutoutBacks)
            }
            PipelineId::ModelCutoutBacksMixedPlain
            | PipelineId::ModelCutoutBacksMixedPlainNoFog => {
                Some(PipelineId::ModelPlanCutoutBacksMixed)
            }
            PipelineId::ModelCutoutBacksGlint => Some(PipelineId::ModelPlanCutoutBacksGlint),
            PipelineId::ModelCutoutBacksMixedGlint => {
                Some(PipelineId::ModelPlanCutoutBacksMixedGlint)
            }
            _ => None,
        }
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
            PipelineId::TerrainRgssNoFog => (
                "terrain_rgss_nofog",
                &PLAIN,
                &shaders::TERRAIN_RGSS_NOFOG_FRAG,
            ),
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
            PipelineId::TerrainRgssCutoutNoFog => (
                "terrain_rgss_cutout_nofog",
                &PLAIN,
                &shaders::TERRAIN_RGSS_CUTOUT_NOFOG_FRAG,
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
            vertex_input: Some(SKY_FLAT_POS_VERTEX),
            depth,
            cull_back: false,
            cull_front: false,
            vertex_spec0: None,
        };
        // Nothing of the sky is culled: its pieces are seen from inside.
        let sky = |name, blend, depth| GraphicsDesc {
            name,
            vertex: shaders::SKY_TEX_VERT.words(),
            fragment: shaders::SKY_TEX_FRAG.words(),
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
        let model_with =
            |name, vertex: &shaders::Spirv, fragment: &shaders::Spirv, blend, depth, cull_back| {
                GraphicsDesc {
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
                }
            };
        let model = |name, fragment: &shaders::Spirv, blend, depth, cull_back| GraphicsDesc {
            vertex_input: Some(crate::block_entity::renderer::MODEL_VERTEX),
            ..model_with(
                name,
                &shaders::MODEL_VERT,
                fragment,
                blend,
                depth,
                cull_back,
            )
        };
        let model_plan =
            |name, vertex: &shaders::Spirv, fragment: &shaders::Spirv, blend, depth, cull_back| {
                GraphicsDesc {
                    vertex_input: Some(MODEL_PLAN_VERTEX),
                    ..model_with(name, vertex, fragment, blend, depth, cull_back)
                }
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
            vertex_input: Some(PARTICLE_VERTEX),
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
        let plan_glow_shape = |name, cull_back| GraphicsDesc {
            vertex: shaders::MODEL_PLAN_OUTLINE_VERT.words(),
            vertex_input: Some(MODEL_PLAN_OUTLINE_VERTEX),
            ..glow_shape(name, cull_back)
        };
        match self {
            PipelineId::ModelOutline => glow_shape("model_outline", true),
            PipelineId::ModelOutlineFaces => glow_shape("model_outline_faces", false),
            PipelineId::ModelPlanOutline => plan_glow_shape("model_plan_outline", true),
            PipelineId::ModelPlanOutlineFaces => plan_glow_shape("model_plan_outline_faces", false),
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
            PipelineId::ModelSolidPlainNoFog => model_with(
                "model_solid_plain_nofog",
                &shaders::MODEL_PLAIN_NOFOG_VERT,
                &shaders::MODEL_SOLID_PLAIN_NOFOG_FRAG,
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
            PipelineId::ModelSolidMixedPlainNoFog => model_with(
                "model_solid_mixed_plain_nofog",
                &shaders::MODEL_MIXED_PLAIN_NOFOG_VERT,
                &shaders::MODEL_SOLID_MIXED_PLAIN_NOFOG_FRAG,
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
            PipelineId::ModelCutoutPlainNoFog => model_with(
                "model_cutout_plain_nofog",
                &shaders::MODEL_PLAIN_NOFOG_VERT,
                &shaders::MODEL_CUTOUT_PLAIN_NOFOG_FRAG,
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
            PipelineId::ModelCutoutMixedPlainNoFog => model_with(
                "model_cutout_mixed_plain_nofog",
                &shaders::MODEL_MIXED_PLAIN_NOFOG_VERT,
                &shaders::MODEL_CUTOUT_MIXED_PLAIN_NOFOG_FRAG,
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
            PipelineId::ModelCutoutFacesPlainNoFog => model_with(
                "model_cutout_faces_plain_nofog",
                &shaders::MODEL_FACES_UNIFORM_NOFOG_VERT,
                &shaders::MODEL_FACES_UNIFORM_NOFOG_FRAG,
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
            PipelineId::ModelCutoutFacesMixedPlainNoFog => model_with(
                "model_cutout_faces_mixed_plain_nofog",
                &shaders::MODEL_FACES_PLAIN_NOFOG_VERT,
                &shaders::MODEL_FACES_PLAIN_NOFOG_FRAG,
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
                &shaders::MODEL_PATTERN_PLAIN_FRAG,
                Blend::Alpha,
                Depth::Test,
                true,
            ),
            PipelineId::ModelPatternPlainNoFog => model_with(
                "model_pattern_plain_nofog",
                &shaders::MODEL_PLAIN_NOFOG_VERT,
                &shaders::MODEL_PATTERN_PLAIN_NOFOG_FRAG,
                Blend::Alpha,
                Depth::Test,
                true,
            ),
            PipelineId::ModelPatternMixedPlain => model_with(
                "model_pattern_mixed_plain",
                &shaders::MODEL_MIXED_PLAIN_VERT,
                &shaders::MODEL_PATTERN_MIXED_PLAIN_FRAG,
                Blend::Alpha,
                Depth::Test,
                true,
            ),
            PipelineId::ModelPatternMixedPlainNoFog => model_with(
                "model_pattern_mixed_plain_nofog",
                &shaders::MODEL_MIXED_PLAIN_NOFOG_VERT,
                &shaders::MODEL_PATTERN_MIXED_PLAIN_NOFOG_FRAG,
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
            PipelineId::ModelTranslucentPlainNoFog => model_with(
                "model_translucent_plain_nofog",
                &shaders::MODEL_FACES_PLAIN_NOFOG_VERT,
                &shaders::MODEL_FACES_PLAIN_NOFOG_FRAG,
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
            PipelineId::ModelTranslucentUniformPlainNoFog => model_with(
                "model_translucent_uniform_plain_nofog",
                &shaders::MODEL_FACES_UNIFORM_NOFOG_VERT,
                &shaders::MODEL_FACES_UNIFORM_NOFOG_FRAG,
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
            PipelineId::ModelTranslucentFrontPlainNoFog => model_with(
                "model_translucent_front_plain_nofog",
                &shaders::MODEL_PLAIN_NOFOG_VERT,
                &shaders::MODEL_CUTOUT_PLAIN_NOFOG_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelTranslucentFrontMixedPlain => model_with(
                "model_translucent_front_mixed_plain",
                &shaders::MODEL_MIXED_PLAIN_VERT,
                &shaders::MODEL_CUTOUT_MIXED_PLAIN_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelTranslucentFrontMixedPlainNoFog => model_with(
                "model_translucent_front_mixed_plain_nofog",
                &shaders::MODEL_MIXED_PLAIN_NOFOG_VERT,
                &shaders::MODEL_CUTOUT_MIXED_PLAIN_NOFOG_FRAG,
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
            PipelineId::ModelCutoutBacksPlainNoFog => GraphicsDesc {
                cull_front: true,
                ..model_with(
                    "model_cutout_backs_plain_nofog",
                    &shaders::MODEL_PLAIN_BACK_NOFOG_VERT,
                    &shaders::MODEL_CUTOUT_PLAIN_NOFOG_FRAG,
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
            PipelineId::ModelCutoutBacksMixedPlainNoFog => GraphicsDesc {
                cull_front: true,
                ..model_with(
                    "model_cutout_backs_mixed_plain_nofog",
                    &shaders::MODEL_MIXED_PLAIN_BACK_NOFOG_VERT,
                    &shaders::MODEL_CUTOUT_MIXED_PLAIN_NOFOG_FRAG,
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
            PipelineId::ModelPlanSolid => model_plan(
                "model_plan_solid",
                &shaders::MODEL_PLAN_PLAIN_VERT,
                &shaders::MODEL_SOLID_PLAIN_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelPlanSolidMixed => model_plan(
                "model_plan_solid_mixed",
                &shaders::MODEL_PLAN_MIXED_PLAIN_VERT,
                &shaders::MODEL_SOLID_MIXED_PLAIN_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelPlanSolidGlint => model_plan(
                "model_plan_solid_glint",
                &shaders::MODEL_PLAN_GLINT_VERT,
                &shaders::MODEL_SOLID_GLINT_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelPlanSolidMixedGlint => model_plan(
                "model_plan_solid_mixed_glint",
                &shaders::MODEL_PLAN_MIXED_GLINT_VERT,
                &shaders::MODEL_SOLID_MIXED_GLINT_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelPlanCutout => model_plan(
                "model_plan_cutout",
                &shaders::MODEL_PLAN_PLAIN_VERT,
                &shaders::MODEL_CUTOUT_PLAIN_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelPlanCutoutMixed => model_plan(
                "model_plan_cutout_mixed",
                &shaders::MODEL_PLAN_MIXED_PLAIN_VERT,
                &shaders::MODEL_CUTOUT_MIXED_PLAIN_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelPlanCutoutGlint => model_plan(
                "model_plan_cutout_glint",
                &shaders::MODEL_PLAN_GLINT_VERT,
                &shaders::MODEL_CUTOUT_GLINT_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelPlanCutoutMixedGlint => model_plan(
                "model_plan_cutout_mixed_glint",
                &shaders::MODEL_PLAN_MIXED_GLINT_VERT,
                &shaders::MODEL_CUTOUT_MIXED_GLINT_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelPlanCutoutFaces => model_plan(
                "model_plan_cutout_faces",
                &shaders::MODEL_PLAN_FACES_UNIFORM_VERT,
                &shaders::MODEL_FACES_UNIFORM_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                false,
            ),
            PipelineId::ModelPlanCutoutFacesMixed => model_plan(
                "model_plan_cutout_faces_mixed",
                &shaders::MODEL_PLAN_FACES_PLAIN_VERT,
                &shaders::MODEL_FACES_PLAIN_FRAG,
                Blend::Opaque,
                Depth::TestAndWrite,
                false,
            ),
            PipelineId::ModelPlanTranslucent => model_plan(
                "model_plan_translucent",
                &shaders::MODEL_PLAN_FACES_PLAIN_VERT,
                &shaders::MODEL_FACES_PLAIN_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                false,
            ),
            PipelineId::ModelPlanTranslucentUniform => model_plan(
                "model_plan_translucent_uniform",
                &shaders::MODEL_PLAN_FACES_UNIFORM_VERT,
                &shaders::MODEL_FACES_UNIFORM_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                false,
            ),
            PipelineId::ModelPlanTranslucentFront => model_plan(
                "model_plan_translucent_front",
                &shaders::MODEL_PLAN_PLAIN_VERT,
                &shaders::MODEL_CUTOUT_PLAIN_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelPlanTranslucentFrontMixed => model_plan(
                "model_plan_translucent_front_mixed",
                &shaders::MODEL_PLAN_MIXED_PLAIN_VERT,
                &shaders::MODEL_CUTOUT_MIXED_PLAIN_FRAG,
                Blend::Alpha,
                Depth::TestAndWrite,
                true,
            ),
            PipelineId::ModelPlanCutoutBacks => GraphicsDesc {
                cull_front: true,
                ..model_plan(
                    "model_plan_cutout_backs",
                    &shaders::MODEL_PLAN_PLAIN_BACK_VERT,
                    &shaders::MODEL_CUTOUT_PLAIN_FRAG,
                    Blend::Opaque,
                    Depth::TestAndWrite,
                    false,
                )
            },
            PipelineId::ModelPlanCutoutBacksMixed => GraphicsDesc {
                cull_front: true,
                ..model_plan(
                    "model_plan_cutout_backs_mixed",
                    &shaders::MODEL_PLAN_MIXED_PLAIN_BACK_VERT,
                    &shaders::MODEL_CUTOUT_MIXED_PLAIN_FRAG,
                    Blend::Opaque,
                    Depth::TestAndWrite,
                    false,
                )
            },
            PipelineId::ModelPlanCutoutBacksGlint => GraphicsDesc {
                cull_front: true,
                ..model_plan(
                    "model_plan_cutout_backs_glint",
                    &shaders::MODEL_PLAN_GLINT_BACK_VERT,
                    &shaders::MODEL_CUTOUT_GLINT_FRAG,
                    Blend::Opaque,
                    Depth::TestAndWrite,
                    false,
                )
            },
            PipelineId::ModelPlanCutoutBacksMixedGlint => GraphicsDesc {
                cull_front: true,
                ..model_plan(
                    "model_plan_cutout_backs_mixed_glint",
                    &shaders::MODEL_PLAN_MIXED_GLINT_BACK_VERT,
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
            PipelineId::ModelPortal => GraphicsDesc {
                vertex: shaders::MODEL_PORTAL_VERT.words(),
                vertex_input: Some(crate::block_entity::renderer::MODEL_PORTAL_VERTEX),
                ..model(
                    "model_portal",
                    &shaders::MODEL_PORTAL_FRAG,
                    Blend::Opaque,
                    Depth::TestAndWrite,
                    true,
                )
            },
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
            PipelineId::LitBlockSolid => GraphicsDesc {
                name: "lit_block_solid",
                vertex: shaders::LIT_QUAD_VERT.words(),
                fragment: shaders::MODEL_BLOCK_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Opaque,
                vertex_input: None,
                depth: Depth::TestAndWrite,
                cull_back: true,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::LitBlockCutout => GraphicsDesc {
                name: "lit_block_cutout",
                vertex: shaders::LIT_QUAD_VERT.words(),
                fragment: shaders::MODEL_BLOCK_CUTOUT_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Opaque,
                vertex_input: None,
                depth: Depth::TestAndWrite,
                cull_back: true,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::LitBlockTranslucent => GraphicsDesc {
                name: "lit_block_translucent",
                vertex: shaders::LIT_QUAD_VERT.words(),
                fragment: shaders::MODEL_BLOCK_TRANSLUCENT_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Alpha,
                vertex_input: None,
                depth: Depth::TestAndWrite,
                cull_back: true,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::LitQuadBeam => GraphicsDesc {
                name: "lit_quad_beam",
                vertex: shaders::LIT_QUAD_VERT.words(),
                fragment: shaders::MODEL_SOLID_REPEAT_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Opaque,
                vertex_input: None,
                depth: Depth::TestAndWrite,
                cull_back: true,
                cull_front: false,
                vertex_spec0: None,
            },
            PipelineId::LitQuadBeamGlow => GraphicsDesc {
                name: "lit_quad_beam_glow",
                vertex: shaders::LIT_QUAD_VERT.words(),
                fragment: shaders::MODEL_SOLID_REPEAT_FRAG.words(),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                blend: Blend::Alpha,
                vertex_input: None,
                depth: Depth::Test,
                cull_back: true,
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
            PipelineId::SignTextNoFog => GraphicsDesc {
                fragment: shaders::SIGN_TEXT_NOFOG_FRAG.words(),
                ..sign(
                    "sign_text_nofog",
                    &shaders::SIGN_TEXT_NOFOG_VERT,
                    Depth::Decal,
                )
            },
            PipelineId::SignTextOpaque => GraphicsDesc {
                blend: Blend::Opaque,
                ..sign("sign_text_opaque", &shaders::SIGN_TEXT_VERT, Depth::Decal)
            },
            PipelineId::SignTextOpaqueNoFog => GraphicsDesc {
                fragment: shaders::SIGN_TEXT_NOFOG_FRAG.words(),
                blend: Blend::Opaque,
                ..sign(
                    "sign_text_opaque_nofog",
                    &shaders::SIGN_TEXT_NOFOG_VERT,
                    Depth::Decal,
                )
            },
            PipelineId::SignOutline => sign(
                "sign_outline",
                &shaders::SIGN_OUTLINE_VERT,
                Depth::TestAndWrite,
            ),
            PipelineId::SignOutlineNoFog => GraphicsDesc {
                fragment: shaders::SIGN_TEXT_NOFOG_FRAG.words(),
                ..sign(
                    "sign_outline_nofog",
                    &shaders::SIGN_OUTLINE_NOFOG_VERT,
                    Depth::TestAndWrite,
                )
            },
            PipelineId::SignOutlineOpaque => GraphicsDesc {
                blend: Blend::Opaque,
                ..sign(
                    "sign_outline_opaque",
                    &shaders::SIGN_OUTLINE_VERT,
                    Depth::TestAndWrite,
                )
            },
            PipelineId::SignOutlineOpaqueNoFog => GraphicsDesc {
                fragment: shaders::SIGN_TEXT_NOFOG_FRAG.words(),
                blend: Blend::Opaque,
                ..sign(
                    "sign_outline_opaque_nofog",
                    &shaders::SIGN_OUTLINE_NOFOG_VERT,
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
            PipelineId::NameTagOpaqueNoFog => GraphicsDesc {
                fragment: shaders::SIGN_TEXT_NOFOG_FRAG.words(),
                blend: Blend::Opaque,
                ..sign(
                    "name_tag_opaque_nofog",
                    &shaders::SIGN_TEXT_NOFOG_VERT,
                    Depth::TestAndWrite,
                )
            },
            PipelineId::DisplayTextBg => GraphicsDesc {
                fragment: shaders::NAMETAG_BG_FRAG.words(),
                ..sign("display_text_bg", &shaders::SIGN_TEXT_VERT, Depth::Decal)
            },
            PipelineId::DisplayTextBgNoFog => GraphicsDesc {
                fragment: shaders::NAMETAG_BG_NOFOG_FRAG.words(),
                ..sign(
                    "display_text_bg_nofog",
                    &shaders::NAMETAG_BG_NOFOG_VERT,
                    Depth::Decal,
                )
            },
            PipelineId::NameTagSheer => GraphicsDesc {
                fragment: shaders::SIGN_TEXT_NOFOG_FRAG.words(),
                ..sign(
                    "name_tag_sheer",
                    &shaders::SIGN_TEXT_NOFOG_VERT,
                    Depth::Ignore,
                )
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
            | PipelineId::TerrainRgssNoFog
            | PipelineId::TerrainRgssCutout
            | PipelineId::TerrainRgssCutoutNoFog
            | PipelineId::TerrainRgssReference
            | PipelineId::TerrainRgssReferenceCutout
            | PipelineId::TerrainPlain
            | PipelineId::TerrainPlainCutout
            | PipelineId::TerrainNearestTranslucent
            | PipelineId::TerrainRgssTranslucent
            | PipelineId::TerrainRgssReferenceTranslucent
            | PipelineId::TerrainPlainTranslucent => unreachable!("a terrain pipeline"),
            PipelineId::WorldGui => over_world("gui_world", PipelineId::Gui),
            PipelineId::WorldGuiFlat => over_world("gui_world_flat", PipelineId::GuiFlat),
            PipelineId::WorldGuiFlatOpaque => GraphicsDesc {
                blend: Blend::Opaque,
                ..over_world("gui_world_flat_opaque", PipelineId::GuiFlat)
            },
            PipelineId::WorldGuiUniform => over_world("gui_world_uniform", PipelineId::GuiUniform),
            PipelineId::WorldGuiUniformOpaque => GraphicsDesc {
                blend: Blend::Opaque,
                ..over_world("gui_world_uniform_opaque", PipelineId::GuiUniform)
            },
            PipelineId::WorldGuiUniformPremul => GraphicsDesc {
                blend: Blend::Premultiplied,
                ..over_world("gui_world_uniform_premul", PipelineId::GuiUniform)
            },
            PipelineId::WorldShape => over_world("shape_world", PipelineId::Shape),
            PipelineId::WorldText => over_world("text_world", PipelineId::Text),
            PipelineId::WorldOverlay => over_world("overlay_world", PipelineId::Overlay),
            PipelineId::Crosshair => GraphicsDesc {
                blend: Blend::Invert,
                ..over_world("crosshair", PipelineId::Gui)
            },
            PipelineId::CrosshairUniform => GraphicsDesc {
                blend: Blend::Invert,
                ..over_world("crosshair_uniform", PipelineId::GuiUniform)
            },
            PipelineId::CameraOverlayAlpha => GraphicsDesc {
                vertex: shaders::GUI_OVERLAY_VERT.words(),
                fragment: shaders::GUI_OVERLAY_FRAG.words(),
                blend: Blend::Alpha,
                ..over_world("camera_overlay_alpha", PipelineId::Gui)
            },
            PipelineId::CameraOverlayAdd => GraphicsDesc {
                vertex: shaders::GUI_OVERLAY_VERT.words(),
                fragment: shaders::GUI_OVERLAY_FRAG.words(),
                blend: Blend::Add,
                ..over_world("camera_overlay_add", PipelineId::Gui)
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
            PipelineId::GuiFlat => GraphicsDesc::flat(
                "gui_flat",
                shaders::GUI_FLAT_VERT.words(),
                shaders::GUI_FLAT_FRAG.words(),
                Blend::Alpha,
            ),
            PipelineId::GuiUniform => GraphicsDesc::flat(
                "gui_uniform",
                shaders::GUI_UNIFORM_VERT.words(),
                shaders::GUI_UNIFORM_FRAG.words(),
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
/// vertex shader specialization tailored to the active GPU.
///
/// (The boxes of the occlusion test are shaded by `cull_box.frag` on every GPU. A
/// variant that let one fragment of a subgroup write for all of it hid sections that
/// were in view: the one elected can be a fragment the depth test left out, whose
/// write is not made. It saved nothing that could be measured.)
pub fn descs_for(use_terrain_lightmap_lut: bool) -> [GraphicsDesc; PipelineId::ALL.len()] {
    let lut = u32::from(use_terrain_lightmap_lut);
    PipelineId::ALL.map(|id| {
        let mut d = id.desc();
        if id.terrain_stages().is_some() {
            d.vertex_spec0 = Some(lut);
        }
        d
    })
}

/// Descriptions of every pipeline, indexed by [`PipelineId::index`].
#[cfg(test)]
pub fn descs() -> [GraphicsDesc; PipelineId::ALL.len()] {
    descs_for(false)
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

    /// Text displays lie flat on walls (a server's map): without the offset that signs'
    /// text has, they and the wall fight over each pixel.
    #[test]
    fn text_displays_are_drawn_over_the_wall_they_lie_on() {
        for id in [
            PipelineId::SignText,
            PipelineId::SignTextOpaque,
            PipelineId::SignTextOpaqueNoFog,
            PipelineId::DisplayTextBg,
            PipelineId::DisplayTextBgNoFog,
        ] {
            assert_eq!(id.desc().depth, Depth::Decal, "{id:?}");
        }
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

    /// Every shader has a form for a GPU without descriptor indexing: the texture table
    /// as an array of a fixed size, and nothing left that needs the features.
    #[test]
    fn every_shader_can_be_rewritten_for_the_fixed_table() {
        const SLOTS: u32 = ruthenium_gpu::MIN_FIXED_TEXTURE_SLOTS;
        let mut rewritten = 0;
        for s in shaders::ALL {
            let words = ruthenium_gpu::fixed_table_spirv(s.words(), SLOTS)
                .unwrap_or_else(|why| panic!("{}: {why}", s.name));
            rewritten += usize::from(words != s.words());
            assert!(
                !ruthenium_gpu::indexes_non_uniformly(&words),
                "{}: an index is still marked",
                s.name
            );
            let (mut images, mut at) = (Vec::new(), 5);
            while at < words.len() {
                let (op, len) = (words[at] & 0xFFFF, (words[at] >> 16) as usize);
                let i = &words[at..at + len];
                match op {
                    // OpExtension, OpCapability, OpTypeImage, OpTypeRuntimeArray.
                    10 => panic!("{}: an extension is left", s.name),
                    17 => assert!(
                        !(5301..=5312).contains(&i[1]),
                        "{}: capability {}",
                        s.name,
                        i[1]
                    ),
                    25 => images.push(i[1]),
                    29 => assert!(
                        !images.contains(&i[2]),
                        "{}: an array of images without a size",
                        s.name
                    ),
                    _ => {}
                }
                at += len;
            }
        }
        // Most of them declare the table.
        assert!(rewritten > shaders::ALL.len() / 2, "{rewritten} rewritten");
    }

    /// Mesa's vertex compiler for Intel Gen7 (HD 4000) gives `unpackUnorm4x8` and
    /// `unpackSnorm4x8` the first word of a vertex attribute whichever word they are asked
    /// for, so no vertex shader may unpack a later one: its bytes are an attribute instead.
    #[test]
    fn no_vertex_shader_unpacks_a_later_word_of_an_attribute() {
        let mut unpacks = 0;
        for s in shaders::ALL {
            let words = s.words();
            let (mut code, mut at) = (Vec::new(), 5);
            while at < words.len() {
                let len = (words[at] >> 16) as usize;
                code.push((words[at] & 0xFFFF, &words[at + 1..at + len]));
                at += len;
            }
            // OpEntryPoint, Vertex.
            if !code.iter().any(|(op, i)| *op == 15 && i[0] == 0) {
                continue;
            }
            let made = |id: u32| {
                code.iter()
                    .find(|(op, i)| matches!(op, 43 | 59 | 61 | 65 | 81 | 83 | 124) && i[1] == id)
            };
            // OpVariable, Input.
            let is_input = |id| made(id).is_some_and(|(op, i)| *op == 59 && i[2] == 1);
            for (op, i) in &code {
                // OpExtInst: UnpackSnorm4x8, UnpackUnorm4x8.
                if *op != 12 || !matches!(i[3], 63 | 64) {
                    continue;
                }
                unpacks += 1;
                let mut from = vec![i[4]];
                let mut seen = Vec::new();
                while let Some(id) = from.pop() {
                    if seen.contains(&id) {
                        continue;
                    }
                    seen.push(id);
                    let Some((op, i)) = made(id) else {
                        continue;
                    };
                    let word = match op {
                        // OpLoad: of a component, or of a variable and what is stored there.
                        61 => match made(i[2]) {
                            Some((65, chain)) if is_input(chain[2]) => {
                                // OpAccessChain by an OpConstant.
                                made(chain[3]).map(|(_, c)| c[2])
                            }
                            _ => {
                                let stored =
                                    code.iter().filter(|(op, s)| *op == 62 && s[0] == i[2]);
                                from.extend(stored.map(|(_, s)| s[1]));
                                None
                            }
                        },
                        // OpCompositeExtract, of an attribute loaded whole.
                        81 => made(i[2])
                            .filter(|(op, l)| *op == 61 && is_input(l[2]))
                            .map(|_| i[3]),
                        // OpCopyObject, OpBitcast.
                        83 | 124 => {
                            from.push(i[2]);
                            None
                        }
                        _ => None,
                    };
                    assert!(
                        word.is_none_or(|w| w == 0),
                        "{} unpacks word {word:?} of an attribute",
                        s.name
                    );
                }
            }
        }
        assert!(unpacks > 10, "{unpacks} found");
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
