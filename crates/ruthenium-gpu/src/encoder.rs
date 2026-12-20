//! The frame encoder: what the renderer records a frame's passes through. It issues the
//! Vulkan commands and owns what they need to be right (command buffer, pipeline layout,
//! image layouts, barriers, attachments, viewport), so the renderer says which target to
//! draw into and which pipeline draws what, and holds no raw handle.
//!
//! It wraps what the menus and the world draw: full-target passes into the window, into a
//! render-target texture of the table or into a read-back target, each with a depth
//! attachment or without; draws that pull everything from push constants, the frame's
//! data and the texture table; indexed draws from a vertex buffer; and many of those in
//! one call, their commands read from the frame's data (multi-draw indirect, where the
//! GPU has it); and a pause in a pass that lets what its draws wrote into buffers
//! settle, for the steps that hide terrain behind terrain ([`Occlusion`]).

use std::sync::Arc;

use ash::vk;

use crate::Error;
use crate::depth::{DEPTH_CLEAR, DEPTH_RANGE, DepthTarget};
use crate::depth_shot::DepthShot;
use crate::device::Gpu;
use crate::frame::{FrameCtx, Target};
use crate::frame_data::FrameData;
use crate::occlusion::Occlusion;
use crate::pipeline::{PUSH_CONSTANT_BYTES, PUSH_CONSTANT_STAGES, PipelineLayout, Pipelines};
use crate::readback::Readback;
use crate::screenshot::Screenshot;
use crate::swapchain::COLOR_RANGE;
use crate::textures::{TextureId, TextureTable};

/// The stages that read and write a depth attachment.
pub(crate) const DEPTH_STAGES: vk::PipelineStageFlags2 = vk::PipelineStageFlags2::from_raw(
    vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS.as_raw()
        | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS.as_raw(),
);

/// The most draws one indirect call may issue: what every GPU with multi-draw indirect
/// takes at least (`maxDrawIndirectCount`'s required minimum).
pub const MAX_INDIRECT_DRAWS: u32 = (1 << 16) - 1;

/// Records the passes of one frame. See the module docs.
pub struct Encoder<'f> {
    gpu: Arc<Gpu>,
    ctx: &'f FrameCtx,
    layout: vk::PipelineLayout,
    /// The frame's copy of the texture table, and what is bound at set 0 now: that, or
    /// on the fixed table its copy that hides the target of the pass begun last
    /// ([`TextureTable::set_for_pass_into`]).
    table: vk::DescriptorSet,
    bound_table: vk::DescriptorSet,
}

impl std::fmt::Debug for Encoder<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Encoder")
            .field("frame", &self.ctx.number)
            .finish_non_exhaustive()
    }
}

impl<'f> Encoder<'f> {
    /// Starts encoding the passes of the frame `ctx` records: binds the frame's copy of
    /// the texture table and the frame's data, which stay bound for every pass.
    ///
    /// # Safety
    /// `layout` was made of `textures.layout()`, `frame_data.layout()` and
    /// `occlusion.layout()`, in that order;
    /// `textures.begin_frame` and `frame_data.begin_frame` have run for this frame; every
    /// [`Pipelines`] this encoder is given was built with `layout`.
    pub unsafe fn begin(
        gpu: &Arc<Gpu>,
        ctx: &'f FrameCtx,
        layout: &PipelineLayout,
        textures: &TextureTable,
        frame_data: &FrameData,
        occlusion: &Occlusion,
    ) -> Encoder<'f> {
        let sets = [textures.set(ctx.slot()), frame_data.set(), occlusion.set()];
        let offsets = [frame_data.dynamic_offset()];
        // SAFETY: ctx is a frame being recorded (only FrameLoop::begin makes one, and
        // submitting consumes it); sets 0, 1 and 2 match the shared pipeline layout.
        unsafe {
            textures.lay_out_fresh_targets(ctx.cmd);
            gpu.device.cmd_bind_descriptor_sets(
                ctx.cmd,
                vk::PipelineBindPoint::GRAPHICS,
                layout.raw(),
                0,
                &sets,
                &offsets,
            );
        }
        Encoder {
            gpu: gpu.clone(),
            ctx,
            layout: layout.raw(),
            table: sets[0],
            bound_table: sets[0],
        }
    }

    /// Binds `set` at set 0 for the pass about to begin, unless it is bound.
    fn bind_table(&mut self, set: vk::DescriptorSet) {
        if self.bound_table == set {
            return;
        }
        self.bound_table = set;
        // SAFETY: the frame is being recorded; `set` is the frame's copy of the texture
        // table or a copy of that, of the layout's set 0, which has no dynamic offsets.
        unsafe {
            self.gpu.device.cmd_bind_descriptor_sets(
                self.ctx.cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.layout,
                0,
                &[set],
                &[],
            );
        }
    }

    /// Draws once with every pipeline into a scratch target, the first time it is called
    /// for `pipelines` (see [`Pipelines::warmed_up`]).
    pub fn warm_up(&mut self, pipelines: &mut Pipelines) -> Result<(), Error> {
        // SAFETY: outside a pass (one borrows the encoder), sets bound, and the pipelines
        // were built with the layout (begin's contract).
        unsafe { pipelines.record_warm_up(self.ctx.cmd, self.layout) }
    }

    /// A pass over the whole window image `target`, whose old contents are not kept (the
    /// draws cover it). Finishing the pass leaves the image ready to present.
    ///
    /// # Panics
    /// If `pipelines` were built for another format than the window's.
    pub fn window_pass<'e>(&'e mut self, pipelines: &'e Pipelines, target: &Target) -> Pass<'e> {
        assert_eq!(
            pipelines.format(),
            target.format,
            "pipelines for the window"
        );
        self.bind_table(self.table);
        // The acquire semaphore is waited at COLOR_ATTACHMENT_OUTPUT, this barrier's
        // source stage, so the transition comes after the image is acquired.
        self.pass(
            pipelines,
            target.image,
            target.view,
            target.extent,
            vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
            None,
            None,
            false,
            End::Window(*target),
        )
    }

    /// A pass over the whole window image, cleared to `clear` (a display-encoded
    /// colour), with `depth` as its depth attachment, cleared to the far distance and
    /// not kept when the pass ends unless `keep_depth` says so (for [`Pass::settle`], and
    /// in development for [`Pass::finish_with_depths`]). Only pipelines built for a
    /// depth attachment draw in it.
    ///
    /// # Panics
    /// If `pipelines` were built for another format than the window's or the depth
    /// image's, or `depth` is not the window's size.
    pub fn window_pass_with_depth<'e>(
        &'e mut self,
        pipelines: &'e Pipelines,
        target: &Target,
        depth: &DepthTarget,
        clear: [f32; 4],
        keep_depth: bool,
    ) -> Pass<'e> {
        assert_eq!(
            pipelines.format(),
            target.format,
            "pipelines for the window"
        );
        self.bind_table(self.table);
        self.pass(
            pipelines,
            target.image,
            target.view,
            target.extent,
            vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
            Some(clear),
            Some(depth),
            keep_depth,
            End::Window(*target),
        )
    }

    /// A pass over the whole render-target texture `id` ([`TextureTable::create_target`]),
    /// whose old contents are not kept. Finishing the pass leaves it ready for sampling.
    ///
    /// # Panics
    /// If `id` is not a live render target, or `pipelines` were built for another format.
    pub fn texture_pass<'e>(
        &'e mut self,
        pipelines: &'e Pipelines,
        textures: &TextureTable,
        id: TextureId,
    ) -> Pass<'e> {
        let (image, view, desc) = textures.target(id);
        self.bind_table(textures.set_for_pass_into(self.ctx.slot(), id));
        assert_eq!(pipelines.format(), desc.format, "pipelines for {id:?}");
        let extent = vk::Extent2D {
            width: desc.width,
            height: desc.height,
        };
        // Earlier fragment-shader reads of the texture finish before it is overwritten.
        self.pass(
            pipelines,
            image,
            view,
            extent,
            vk::PipelineStageFlags2::FRAGMENT_SHADER,
            None,
            None,
            false,
            End::Sampled(image),
        )
    }

    /// [`Self::texture_pass`] cleared to `clear` first.
    ///
    /// # Panics
    /// As [`Self::texture_pass`].
    pub fn texture_pass_cleared<'e>(
        &'e mut self,
        pipelines: &'e Pipelines,
        textures: &TextureTable,
        id: TextureId,
        clear: [f32; 4],
    ) -> Pass<'e> {
        let (image, view, desc) = textures.target(id);
        self.bind_table(textures.set_for_pass_into(self.ctx.slot(), id));
        assert_eq!(pipelines.format(), desc.format, "pipelines for {id:?}");
        let extent = vk::Extent2D {
            width: desc.width,
            height: desc.height,
        };
        self.pass(
            pipelines,
            image,
            view,
            extent,
            vk::PipelineStageFlags2::FRAGMENT_SHADER,
            Some(clear),
            None,
            false,
            End::Sampled(image),
        )
    }

    /// [`Self::texture_pass`] keeping the texture's existing `SHADER_READ_ONLY_OPTIMAL`
    /// contents (`LOAD`), for scissored incremental updates of a cached off-screen layer.
    ///
    /// # Panics
    /// As [`Self::texture_pass`]. The caller must only invoke this after the texture has
    /// already been rendered at least once (so its layout is `SHADER_READ_ONLY_OPTIMAL`).
    pub fn texture_pass_loaded<'e>(
        &'e mut self,
        pipelines: &'e Pipelines,
        textures: &TextureTable,
        id: TextureId,
    ) -> Pass<'e> {
        let (image, view, desc) = textures.target(id);
        self.bind_table(textures.set_for_pass_into(self.ctx.slot(), id));
        assert_eq!(pipelines.format(), desc.format, "pipelines for {id:?}");
        let extent = vk::Extent2D {
            width: desc.width,
            height: desc.height,
        };
        self.pass_loaded(
            pipelines,
            image,
            view,
            extent,
            vk::PipelineStageFlags2::FRAGMENT_SHADER
                | vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
            End::Sampled(image),
        )
    }

    /// [`Self::texture_pass`] cleared to `clear` first, with `depth` as its depth
    /// attachment (see [`Self::window_pass_with_depth`]).
    ///
    /// # Panics
    /// As [`Self::texture_pass`]; or if `depth` is not the texture's size or the
    /// pipelines were built for another depth format.
    pub fn texture_pass_with_depth<'e>(
        &'e mut self,
        pipelines: &'e Pipelines,
        textures: &TextureTable,
        id: TextureId,
        depth: &DepthTarget,
        clear: [f32; 4],
        keep_depth: bool,
    ) -> Pass<'e> {
        let (image, view, desc) = textures.target(id);
        self.bind_table(textures.set_for_pass_into(self.ctx.slot(), id));
        assert_eq!(pipelines.format(), desc.format, "pipelines for {id:?}");
        let extent = vk::Extent2D {
            width: desc.width,
            height: desc.height,
        };
        self.pass(
            pipelines,
            image,
            view,
            extent,
            vk::PipelineStageFlags2::FRAGMENT_SHADER,
            Some(clear),
            Some(depth),
            keep_depth,
            End::Sampled(image),
        )
    }

    /// A pass over the whole read-back target, cleared to transparent black first.
    /// Finishing the pass records the copy back.
    ///
    /// # Panics
    /// If a copy of `target` is still pending, or `pipelines` were built for another
    /// format.
    pub fn readback_pass<'e>(
        &'e mut self,
        pipelines: &'e Pipelines,
        target: &'e mut Readback,
    ) -> Pass<'e> {
        assert!(
            !target.pending(),
            "one copy of a read-back target at a time"
        );
        assert_eq!(
            pipelines.format(),
            target.format(),
            "pipelines for the target"
        );
        let (image, view) = target.image();
        self.bind_table(self.table);
        // After the copy that read the target last.
        self.pass(
            pipelines,
            image,
            view,
            target.extent(),
            vk::PipelineStageFlags2::COPY,
            Some([0.0; 4]),
            None,
            false,
            End::Readback(target),
        )
    }

    /// [`Self::readback_pass`] with `depth` as its depth attachment (see
    /// [`Self::window_pass_with_depth`]).
    ///
    /// # Panics
    /// As [`Self::readback_pass`]; or if `depth` is not the target's size or the
    /// pipelines were built for another depth format.
    pub fn readback_pass_with_depth<'e>(
        &'e mut self,
        pipelines: &'e Pipelines,
        target: &'e mut Readback,
        depth: &DepthTarget,
    ) -> Pass<'e> {
        assert!(
            !target.pending(),
            "one copy of a read-back target at a time"
        );
        assert_eq!(
            pipelines.format(),
            target.format(),
            "pipelines for the target"
        );
        let (image, view) = target.image();
        self.bind_table(self.table);
        self.pass(
            pipelines,
            image,
            view,
            target.extent(),
            vk::PipelineStageFlags2::COPY,
            Some([0.0; 4]),
            Some(depth),
            false,
            End::Readback(target),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn pass<'e>(
        &'e mut self,
        pipelines: &'e Pipelines,
        image: vk::Image,
        view: vk::ImageView,
        extent: vk::Extent2D,
        after: vk::PipelineStageFlags2,
        // The colour the target is cleared to; none: its old contents are not kept
        // and every pixel is drawn.
        clear: Option<[f32; 4]>,
        depth: Option<&DepthTarget>,
        // Whether the depths are kept when the pass ends (for [`Pass::settle`] and
        // [`Pass::finish_with_depths`]).
        keep_depth: bool,
        end: End<'e>,
    ) -> Pass<'e> {
        if let Some(depth) = depth {
            assert_eq!(
                depth.extent(),
                extent,
                "the depth image is the target's size"
            );
            assert_eq!(
                depth.format(),
                pipelines.depth_format(),
                "pipelines for the depth image"
            );
            assert!(
                !depth.transient() || !keep_depth,
                "transient depth target cannot keep depths"
            );
        }
        let mut barriers = [vk::ImageMemoryBarrier2::default(); 2];
        barriers[0] = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(after)
            .src_access_mask(vk::AccessFlags2::NONE)
            .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
            .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
            .old_layout(vk::ImageLayout::UNDEFINED)
            .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .image(image)
            .subresource_range(COLOR_RANGE);
        if let Some(depth) = depth {
            // After the pass that used the depth image last; its old contents go.
            barriers[1] = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(DEPTH_STAGES)
                .src_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE)
                .dst_stage_mask(DEPTH_STAGES)
                .dst_access_mask(
                    vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ
                        | vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
                )
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                .image(depth.image().0)
                .subresource_range(DEPTH_RANGE);
        }
        let to_attachment = &barriers[..1 + usize::from(depth.is_some())];
        let attachments = [vk::RenderingAttachmentInfo::default()
            .image_view(view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(match clear {
                Some(_) => vk::AttachmentLoadOp::CLEAR,
                None => vk::AttachmentLoadOp::DONT_CARE,
            })
            .clear_value(vk::ClearValue {
                color: vk::ClearColorValue {
                    float32: clear.unwrap_or_default(),
                },
            })
            .store_op(vk::AttachmentStoreOp::STORE)];
        let depth_attachment = depth.map(|depth| {
            vk::RenderingAttachmentInfo::default()
                .image_view(depth.image().1)
                .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(if keep_depth {
                    vk::AttachmentStoreOp::STORE
                } else {
                    vk::AttachmentStoreOp::DONT_CARE
                })
                .clear_value(vk::ClearValue {
                    depth_stencil: vk::ClearDepthStencilValue {
                        depth: DEPTH_CLEAR,
                        stencil: 0,
                    },
                })
        });
        let area = vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent,
        };
        let mut rendering = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&attachments);
        if let Some(a) = &depth_attachment {
            rendering = rendering.depth_attachment(a);
        }
        let viewport = vk::Viewport {
            x: 0.0,
            y: 0.0,
            width: extent.width as f32,
            height: extent.height as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        };
        let gpu = &*self.gpu;
        let cmd = self.ctx.cmd;
        // SAFETY: the frame is being recorded and no pass is open (a pass borrows the
        // encoder until it is finished); the images and their views are alive, as their
        // owners (a window target of this frame, the texture table, the read-back
        // target, the depth target, which waits for the GPU before it goes) keep them at
        // least until the frame has finished; leaving UNDEFINED is valid whatever layout
        // an image is in.
        unsafe {
            gpu.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().image_memory_barriers(to_attachment),
            );
            gpu.cmd_begin_rendering(cmd, &rendering);
            gpu.device.cmd_set_viewport(cmd, 0, &[viewport]);
            gpu.device.cmd_set_scissor(cmd, 0, &[area]);
        }
        Pass {
            gpu: &self.gpu,
            ctx: self.ctx,
            layout: self.layout,
            pipelines,
            bound: None,
            bound_vertex: None,
            bound_instance: None,
            bound_index: None,
            depth: depth.is_some(),
            colour: view,
            depth_image: depth.map(DepthTarget::image),
            keep_depth,
            extent,
            depth_range: (0.0, 1.0),
            scissor: area,
            end: Some(end),
        }
    }

    fn pass_loaded<'e>(
        &'e mut self,
        pipelines: &'e Pipelines,
        image: vk::Image,
        view: vk::ImageView,
        extent: vk::Extent2D,
        after: vk::PipelineStageFlags2,
        end: End<'e>,
    ) -> Pass<'e> {
        let barrier = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(after)
            .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
            .dst_access_mask(
                vk::AccessFlags2::COLOR_ATTACHMENT_READ | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
            )
            .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .image(image)
            .subresource_range(COLOR_RANGE);
        let attachments = [vk::RenderingAttachmentInfo::default()
            .image_view(view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let area = vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent,
        };
        let rendering = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&attachments);
        let viewport = vk::Viewport {
            x: 0.0,
            y: 0.0,
            width: extent.width as f32,
            height: extent.height as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        };
        let gpu = &*self.gpu;
        let cmd = self.ctx.cmd;
        // SAFETY: the frame is recording, no pass is open, and `image` is in
        // `SHADER_READ_ONLY_OPTIMAL` from an earlier finished texture pass.
        unsafe {
            gpu.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(std::slice::from_ref(&barrier)),
            );
            gpu.cmd_begin_rendering(cmd, &rendering);
            gpu.device.cmd_set_viewport(cmd, 0, &[viewport]);
            gpu.device.cmd_set_scissor(cmd, 0, &[area]);
        }
        Pass {
            gpu: &self.gpu,
            ctx: self.ctx,
            layout: self.layout,
            pipelines,
            bound: None,
            bound_vertex: None,
            bound_instance: None,
            bound_index: None,
            depth: false,
            colour: view,
            depth_image: None,
            keep_depth: false,
            extent,
            depth_range: (0.0, 1.0),
            scissor: area,
            end: Some(end),
        }
    }
}

/// How a pass leaves its target.
enum End<'e> {
    /// Ready to present, or copied for a screenshot first.
    Window(Target),
    /// Ready for sampling.
    Sampled(vk::Image),
    /// Copied back.
    Readback(&'e mut Readback),
}

/// One pass being recorded: draws into the target it was begun on. Dropping it finishes
/// it, as [`Self::finish`] does.
pub struct Pass<'e> {
    gpu: &'e Arc<Gpu>,
    ctx: &'e FrameCtx,
    layout: vk::PipelineLayout,
    pipelines: &'e Pipelines,
    /// The pipeline bound last.
    bound: Option<usize>,
    /// The vertex, instance, and index buffers bound last.
    bound_vertex: Option<(vk::Buffer, u64)>,
    bound_instance: Option<(vk::Buffer, u64)>,
    bound_index: Option<(vk::Buffer, u64, bool)>,
    /// The pass has a depth attachment.
    depth: bool,
    /// The colour target's view; the depth attachment's image and view, and whether
    /// its depths are kept when the pass ends.
    colour: vk::ImageView,
    depth_image: Option<(vk::Image, vk::ImageView)>,
    keep_depth: bool,
    /// The target's size, active viewport depth range and active scissor rectangle.
    extent: vk::Extent2D,
    depth_range: (f32, f32),
    scissor: vk::Rect2D,
    /// `None` once finished.
    end: Option<End<'e>>,
}

impl std::fmt::Debug for Pass<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pass")
            .field("frame", &self.ctx.number)
            .finish_non_exhaustive()
    }
}

impl Pass<'_> {
    /// Restricts the viewport depth range to `[min_depth, max_depth]`. Partitioning the
    /// reversed-Z `D32_SFLOAT` range across layers (e.g. `[0.0, 0.5]` for the world,
    /// `[0.5, 0.75]` for the hand, `[0.75, 0.875]` for HUD items) lets later layers pass
    /// `GREATER_OR_EQUAL` over earlier ones without mid-pass full-screen depth clears.
    pub fn set_depth_range(&mut self, min_depth: f32, max_depth: f32) {
        if self.depth_range == (min_depth, max_depth) {
            return;
        }
        self.depth_range = (min_depth, max_depth);
        let viewport = vk::Viewport {
            x: 0.0,
            y: 0.0,
            width: self.extent.width as f32,
            height: self.extent.height as f32,
            min_depth,
            max_depth,
        };
        // SAFETY: inside the pass this value began; dynamic viewport state is enabled on
        // every pipeline and `min_depth`/`max_depth` lie in `[0.0, 1.0]`.
        unsafe {
            self.gpu
                .device
                .cmd_set_viewport(self.ctx.cmd, 0, &[viewport]);
        }
    }

    /// Clears the active scissor rectangle of the depth attachment to the far distance:
    /// what is drawn from here on inside that rectangle is in front of everything drawn
    /// before, whatever its depth.
    ///
    /// # Panics
    /// If the pass has no depth attachment.
    pub fn clear_depth(&mut self) {
        assert!(self.depth, "a pass without a depth attachment");
        if self.scissor.extent.width == 0 || self.scissor.extent.height == 0 {
            return;
        }
        let attachment = vk::ClearAttachment {
            aspect_mask: vk::ImageAspectFlags::DEPTH,
            color_attachment: 0,
            clear_value: vk::ClearValue {
                depth_stencil: vk::ClearDepthStencilValue {
                    depth: DEPTH_CLEAR,
                    stencil: 0,
                },
            },
        };
        let rect = vk::ClearRect {
            rect: self.scissor,
            base_array_layer: 0,
            layer_count: 1,
        };
        // SAFETY: inside the pass this value began, whose depth attachment (checked
        // above) covers `extent` (and `self.scissor` is clamped to `extent`).
        unsafe {
            self.gpu
                .device
                .cmd_clear_attachments(self.ctx.cmd, &[attachment], &[rect]);
        }
    }

    /// Ends the colour+depth pass, synchronises storage writes from occlusion-box
    /// fragments, runs `pipeline` (an attachment-less `Depth::NoAttachments`
    /// rasterizer-discard `POINT_LIST` pipeline such as `CullWrite`) inside a zero-
    /// attachment dynamic rendering pass without loading/storing colour or depth
    /// targets, synchronises the written indirect draw commands, and resumes the
    /// colour+depth pass with its existing contents intact.
    ///
    /// Keeps the resumed pass's depth attachment stored; see [`Self::run_cull_write_final`]
    /// to discard depth when nothing reads it after the pass ends.
    ///
    /// # Safety
    /// As [`Self::run_cull_write_final`].
    pub unsafe fn run_cull_write(&mut self, pipeline: usize, push: &[u8], vertices: u32) {
        // SAFETY: forwarded to caller.
        unsafe { self.run_cull_write_final(pipeline, push, vertices, true) }
    }

    /// Like [`Self::run_cull_write`], choosing whether the resumed pass stores its depth
    /// attachment (`keep_depth_after`). Setting `keep_depth_after = false` lets the resumed
    /// pass use `AttachmentStoreOp::DONT_CARE` on depth, saving a full-screen depth writeback
    /// when nothing reads depth after the pass ends.
    ///
    /// # Safety
    /// The pass is being recorded, `pipeline` is a `Depth::NoAttachments` pipeline whose
    /// push constants match `push`, and all buffers it accesses remain valid for this frame.
    ///
    /// # Panics
    /// If the pass has no depth attachment, does not keep its depths, or `pipeline` is
    /// not a `Depth::NoAttachments` pipeline.
    pub unsafe fn run_cull_write_final(
        &mut self,
        pipeline: usize,
        push: &[u8],
        vertices: u32,
        keep_depth_after: bool,
    ) {
        let (_, depth_view) = self.depth_image.expect("a pass with a depth attachment");
        assert!(self.keep_depth, "the pass keeps its depths");
        assert!(
            self.pipelines.is_no_attachments(pipeline),
            "cull write pipeline must use Depth::NoAttachments"
        );
        assert!(
            push.len() <= crate::pipeline::PUSH_CONSTANT_BYTES as usize,
            "push constants {} bytes, limit {}",
            push.len(),
            crate::pipeline::PUSH_CONSTANT_BYTES
        );
        let gpu = self.gpu;
        let cmd = self.ctx.cmd;
        let attachments = [vk::RenderingAttachmentInfo::default()
            .image_view(self.colour)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let depth_attachment = vk::RenderingAttachmentInfo::default()
            .image_view(depth_view)
            .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(if keep_depth_after {
                vk::AttachmentStoreOp::STORE
            } else {
                vk::AttachmentStoreOp::DONT_CARE
            });
        let area = vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent: self.extent,
        };
        let resume_rendering = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&attachments)
            .depth_attachment(&depth_attachment);
        let one = vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent: vk::Extent2D {
                width: 1,
                height: 1,
            },
        };
        let cull_rendering = vk::RenderingInfo::default().render_area(one).layer_count(1);
        type S = vk::PipelineStageFlags2;
        type A = vk::AccessFlags2;
        // 1. Box fragments' SSBO writes -> CullWrite vertex shader SSBO reads.
        let boxes_to_write = [vk::MemoryBarrier2::default()
            .src_stage_mask(S::FRAGMENT_SHADER)
            .src_access_mask(A::SHADER_STORAGE_WRITE)
            .dst_stage_mask(S::VERTEX_SHADER)
            .dst_access_mask(A::SHADER_STORAGE_READ)];
        // 2. CullWrite vertex shader SSBO writes -> indirect draw command & vertex reads.
        let write_to_draw = [vk::MemoryBarrier2::default()
            .src_stage_mask(S::VERTEX_SHADER)
            .src_access_mask(A::SHADER_STORAGE_WRITE)
            .dst_stage_mask(S::DRAW_INDIRECT | S::VERTEX_SHADER)
            .dst_access_mask(A::INDIRECT_COMMAND_READ | A::SHADER_STORAGE_READ)];
        let raw_pipeline = self.pipelines.get(pipeline);
        // SAFETY: inside the pass this value began; ends it, runs the attachment-less
        // rasterizer-discard draw between tight SSBO barriers, and resumes the pass on
        // the same attachments in the layouts it left them in. Dynamic viewport, scissor,
        // vertex, instance, and index buffer bindings persist on the command buffer across
        // dynamic rendering passes and are untouched by `CullWrite`.
        unsafe {
            gpu.cmd_end_rendering(cmd);
            gpu.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().memory_barriers(&boxes_to_write),
            );
            gpu.cmd_begin_rendering(cmd, &cull_rendering);
            gpu.device
                .cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, raw_pipeline);
            if !push.is_empty() {
                gpu.device.cmd_push_constants(
                    cmd,
                    self.layout,
                    crate::pipeline::PUSH_CONSTANT_STAGES,
                    0,
                    push,
                );
            }
            gpu.device.cmd_draw(cmd, vertices, 1, 0, 0);
            gpu.cmd_end_rendering(cmd);
            gpu.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().memory_barriers(&write_to_draw),
            );
            gpu.cmd_begin_rendering(cmd, &resume_rendering);
        }
        self.keep_depth = keep_depth_after;
        // The `NoAttachments` `CullWrite` pipeline is not valid for subsequent draws in
        // the resumed colour+depth pass, so force the next draw to bind its own pipeline.
        self.bound = None;
    }

    /// Lets what the draws so far wrote into buffers settle, so that the draws after
    /// this may read it: what the boxes' fragments wrote of their sections, for the
    /// vertices that write it into draw commands, and what those wrote, for the draws
    /// the commands are of ([`Occlusion`]). The pass is ended and begun again for it:
    /// what was drawn stays, and the pass goes on as before.
    ///
    /// # Safety
    /// The pass is being recorded, as for any draw.
    ///
    /// # Panics
    /// If the pass has no depth attachment or does not keep its depths
    /// ([`Encoder::window_pass_with_depth`]'s `keep_depth`).
    pub unsafe fn settle(&mut self) {
        let (_, depth_view) = self.depth_image.expect("a pass with a depth attachment");
        assert!(self.keep_depth, "the pass keeps its depths");
        let gpu = self.gpu;
        let cmd = self.ctx.cmd;
        // What was drawn is loaded again, and kept as the pass's start said.
        let attachments = [vk::RenderingAttachmentInfo::default()
            .image_view(self.colour)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let depth_attachment = vk::RenderingAttachmentInfo::default()
            .image_view(depth_view)
            .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE);
        let area = vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent: self.extent,
        };
        let rendering = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&attachments)
            .depth_attachment(&depth_attachment);
        let viewport = vk::Viewport {
            x: 0.0,
            y: 0.0,
            width: self.extent.width as f32,
            height: self.extent.height as f32,
            min_depth: self.depth_range.0,
            max_depth: self.depth_range.1,
        };
        type S = vk::PipelineStageFlags2;
        type A = vk::AccessFlags2;
        let written = [vk::MemoryBarrier2::default()
            .src_stage_mask(S::VERTEX_SHADER | S::FRAGMENT_SHADER)
            .src_access_mask(A::SHADER_STORAGE_WRITE)
            .dst_stage_mask(S::DRAW_INDIRECT | S::VERTEX_SHADER | S::FRAGMENT_SHADER)
            .dst_access_mask(
                A::INDIRECT_COMMAND_READ | A::SHADER_STORAGE_READ | A::SHADER_STORAGE_WRITE,
            )];
        // SAFETY: inside the pass this value began, which is ended here and begun
        // again on the same attachments, in the layouts it left them in.
        unsafe {
            gpu.cmd_end_rendering(cmd);
            gpu.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().memory_barriers(&written),
            );
            gpu.cmd_begin_rendering(cmd, &rendering);
            gpu.device.cmd_set_viewport(cmd, 0, &[viewport]);
            gpu.device.cmd_set_scissor(cmd, 0, &[self.scissor]);
        }
        self.bound_vertex = None;
        self.bound_index = None;
    }

    /// Restricts drawing to the pixel rectangle `[x0, y0, x1, y1]`, clamped to the
    /// target's bounds. Returns `false` if the clamped rectangle is empty.
    pub fn set_scissor(&mut self, rect: [i32; 4]) -> bool {
        let max_w = i32::try_from(self.extent.width).unwrap_or(i32::MAX);
        let max_h = i32::try_from(self.extent.height).unwrap_or(i32::MAX);
        let x0 = rect[0].clamp(0, max_w);
        let y0 = rect[1].clamp(0, max_h);
        let x1 = rect[2].clamp(x0, max_w);
        let y1 = rect[3].clamp(y0, max_h);
        let scissor = vk::Rect2D {
            offset: vk::Offset2D { x: x0, y: y0 },
            extent: vk::Extent2D {
                width: (x1 - x0) as u32,
                height: (y1 - y0) as u32,
            },
        };
        if self.scissor != scissor {
            self.scissor = scissor;
            // SAFETY: inside the pass this value began; dynamic scissor state is enabled on
            // every pipeline, and `scissor` has non-negative offset and lies within `extent`.
            unsafe {
                self.gpu.device.cmd_set_scissor(self.ctx.cmd, 0, &[scissor]);
            }
        }
        x1 > x0 && y1 > y0
    }

    /// Clears pixel rectangle `[x0, y0, x1, y1]` of colour attachment 0 to `clear`.
    /// Clamped to the pass's extent; a no-op if the clamped rectangle is empty.
    pub fn clear_color_rect(&mut self, rect: [i32; 4], clear: [f32; 4]) {
        let max_w = i32::try_from(self.extent.width).unwrap_or(i32::MAX);
        let max_h = i32::try_from(self.extent.height).unwrap_or(i32::MAX);
        let x0 = rect[0].clamp(0, max_w);
        let y0 = rect[1].clamp(0, max_h);
        let x1 = rect[2].clamp(x0, max_w);
        let y1 = rect[3].clamp(y0, max_h);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let attachment = vk::ClearAttachment {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            color_attachment: 0,
            clear_value: vk::ClearValue {
                color: vk::ClearColorValue { float32: clear },
            },
        };
        let clear_rect = vk::ClearRect {
            rect: vk::Rect2D {
                offset: vk::Offset2D { x: x0, y: y0 },
                extent: vk::Extent2D {
                    width: (x1 - x0) as u32,
                    height: (y1 - y0) as u32,
                },
            },
            base_array_layer: 0,
            layer_count: 1,
        };
        // SAFETY: inside an active dynamic rendering pass with colour attachment 0 and
        // `clear_rect` clamped inside `self.extent`.
        unsafe {
            self.gpu
                .device
                .cmd_clear_attachments(self.ctx.cmd, &[attachment], &[clear_rect]);
        }
    }

    /// Restores the scissor to the whole target, as the pass's start set it.
    pub fn reset_scissor(&mut self) {
        let area = vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent: self.extent,
        };
        if self.scissor != area {
            self.scissor = area;
            // SAFETY: inside the pass this value began; `area` is the pass's whole target.
            unsafe {
                self.gpu.device.cmd_set_scissor(self.ctx.cmd, 0, &[area]);
            }
        }
    }

    /// Updates push constants starting at byte `offset` without changing the bound pipeline.
    /// Useful for partial per-draw updates (e.g. changing only a texture or base-instance word).
    ///
    /// # Panics
    /// If `offset` or `data.len()` is not a multiple of 4, or `offset + data.len()` exceeds
    /// [`PUSH_CONSTANT_BYTES`].
    pub fn push_constants_at(&mut self, offset: u32, data: &[u8]) {
        assert!(offset.is_multiple_of(4), "push constant offset {offset}");
        assert!(
            data.len().is_multiple_of(4),
            "{} bytes of push constants",
            data.len()
        );
        let end = offset as usize + data.len();
        assert!(
            end <= PUSH_CONSTANT_BYTES as usize,
            "push constants {offset}..{end} exceed limit {PUSH_CONSTANT_BYTES}"
        );
        if data.is_empty() {
            return;
        }
        // SAFETY: inside the pass this value began; `self.layout` declares a single
        // push-constant range `[0, PUSH_CONSTANT_BYTES)` covering `PUSH_CONSTANT_STAGES`,
        // and `offset`/`data` are 4-byte aligned within that range.
        unsafe {
            self.gpu.device.cmd_push_constants(
                self.ctx.cmd,
                self.layout,
                PUSH_CONSTANT_STAGES,
                offset,
                data,
            );
        }
    }

    /// Draws `instances` instances of `vertices` vertices with pipeline `pipeline` (its
    /// index in the set) and `push` as its push constants.
    ///
    /// # Safety
    /// `push` is what the pipeline's shaders expect; every element of the frame's data
    /// they read through it was written this frame; every texture index they sample is
    /// inside the table and not the pass's own target.
    ///
    /// # Panics
    /// If `push` is larger than the layout's range or not whole words, or `pipeline` is
    /// not in the set.
    pub unsafe fn draw(&mut self, pipeline: usize, push: &[u8], vertices: u32, instances: u32) {
        assert!(
            push.len() <= PUSH_CONSTANT_BYTES as usize && push.len().is_multiple_of(4),
            "{} bytes of push constants",
            push.len()
        );
        assert!(
            !self.pipelines.has_vertex_input(pipeline),
            "pipeline {pipeline} reads a vertex buffer: draw_indexed"
        );
        // SAFETY: inside the pass this value began; the pipeline was built with the
        // layout for the target's formats (checked when the pass began and in `bind`);
        // the caller guarantees what the shaders read.
        unsafe {
            self.bind(pipeline, push);
            let d = &self.gpu.device;
            if instances > 1 && self.pipelines.one_instance_per_draw(pipeline) {
                for instance in 0..instances {
                    d.cmd_draw(self.ctx.cmd, vertices, 1, 0, instance);
                }
            } else {
                d.cmd_draw(self.ctx.cmd, vertices, instances, 0, 0);
            }
        }
    }

    /// Whether `pipeline` draws one instance per draw
    /// ([`Pipelines::one_instance_per_draw`]: mixed textures on the fixed texture
    /// table). This pass splits what [`Self::draw`], [`Self::draw_instances`] and
    /// [`Self::draw_indexed_instances`] are given, the instances keeping their numbers;
    /// [`Self::draw_indexed_indirect`] does not take such a pipeline.
    pub fn one_instance_per_draw(&self, pipeline: usize) -> bool {
        self.pipelines.one_instance_per_draw(pipeline)
    }

    /// Draws `vertices` vertices from `first` of the bound vertex buffer, in order, with
    /// pipeline `pipeline` and `push` as its push constants.
    ///
    /// # Safety
    /// As [`Self::draw`]; a vertex buffer is bound, and every vertex the draw reads lies
    /// inside what was written to it.
    ///
    /// # Panics
    /// As [`Self::draw`]; or if `pipeline` reads no vertex buffer.
    pub unsafe fn draw_vertices(
        &mut self,
        pipeline: usize,
        push: &[u8],
        first: u32,
        vertices: u32,
    ) {
        assert!(
            push.len() <= PUSH_CONSTANT_BYTES as usize && push.len().is_multiple_of(4),
            "{} bytes of push constants",
            push.len()
        );
        assert!(
            self.pipelines.has_vertex_input(pipeline),
            "pipeline {pipeline} reads no vertex buffer: draw"
        );
        // SAFETY: as in `draw`; the caller guarantees the vertices.
        unsafe {
            self.bind(pipeline, push);
            self.gpu
                .device
                .cmd_draw(self.ctx.cmd, vertices, 1, first, 0);
        }
    }

    /// Draws `instances` instances of `vertices` vertices, the instances from `first` of
    /// the bound vertex buffer, with pipeline `pipeline`, whose vertex input is per
    /// instance, and `push` as its push constants.
    ///
    /// # Safety
    /// As [`Self::draw`]; a vertex buffer is bound, and every instance the draw reads lies
    /// inside what was written to it.
    ///
    /// # Panics
    /// As [`Self::draw`]; or if `pipeline` reads no vertex buffer.
    pub unsafe fn draw_instances(
        &mut self,
        pipeline: usize,
        push: &[u8],
        vertices: u32,
        first: u32,
        instances: u32,
    ) {
        assert!(
            push.len() <= PUSH_CONSTANT_BYTES as usize && push.len().is_multiple_of(4),
            "{} bytes of push constants",
            push.len()
        );
        assert!(
            self.pipelines.has_vertex_input(pipeline),
            "pipeline {pipeline} reads no vertex buffer: draw"
        );
        // SAFETY: as in `draw`; the caller guarantees the instances.
        unsafe {
            self.bind(pipeline, push);
            let d = &self.gpu.device;
            if instances > 1 && self.pipelines.one_instance_per_draw(pipeline) {
                for instance in first..first + instances {
                    d.cmd_draw(self.ctx.cmd, vertices, 1, 0, instance);
                }
            } else {
                d.cmd_draw(self.ctx.cmd, vertices, instances, 0, first);
            }
        }
    }

    /// Binds `pipeline` if it is not bound and sets `push` if there is any.
    ///
    /// # Safety
    /// Inside the pass; `push` is what the pipeline's shaders expect.
    #[inline]
    unsafe fn bind(&mut self, pipeline: usize, push: &[u8]) {
        let d = &self.gpu.device;
        let cmd = self.ctx.cmd;
        // SAFETY: the caller's.
        unsafe {
            if self.bound != Some(pipeline) {
                assert_eq!(
                    self.pipelines.has_depth(pipeline),
                    self.depth,
                    "pipeline {pipeline} and the pass disagree about a depth attachment"
                );
                let raw = self.pipelines.get(pipeline);
                d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, raw);
                self.bound = Some(pipeline);
            }
            if !push.is_empty() {
                d.cmd_push_constants(cmd, self.layout, PUSH_CONSTANT_STAGES, 0, push);
            }
        }
    }

    /// Binds `buffer` from `offset` as the vertex buffer of the draws that follow.
    ///
    /// # Safety
    /// `buffer` is alive until the frame has finished and was created for vertices; the
    /// bytes the draws read from it were written by copies that this frame may read
    /// ([`crate::UploadRing::is_ready`]).
    pub unsafe fn bind_vertex_buffer(&mut self, buffer: vk::Buffer, offset: u64) {
        if self.bound_vertex == Some((buffer, offset)) {
            return;
        }
        self.bound_vertex = Some((buffer, offset));
        // SAFETY: inside the pass; the rest is the caller's guarantee.
        unsafe {
            self.gpu
                .device
                .cmd_bind_vertex_buffers(self.ctx.cmd, 0, &[buffer], &[offset]);
        }
    }

    /// Binds `buffer` from `offset` as the per-instance vertex buffer (binding 1) of the
    /// draws that follow.
    ///
    /// # Safety
    /// As [`Self::bind_vertex_buffer`].
    pub unsafe fn bind_instance_buffer(&mut self, buffer: vk::Buffer, offset: u64) {
        if self.bound_instance == Some((buffer, offset)) {
            return;
        }
        self.bound_instance = Some((buffer, offset));
        // SAFETY: inside the pass; the rest is the caller's guarantee.
        unsafe {
            self.gpu
                .device
                .cmd_bind_vertex_buffers(self.ctx.cmd, 1, &[buffer], &[offset]);
        }
    }

    /// Binds `buffer` from `offset` as the 16-bit index buffer of the draws that follow.
    ///
    /// # Safety
    /// As [`Self::bind_vertex_buffer`], for indices.
    pub unsafe fn bind_index_buffer(&mut self, buffer: vk::Buffer, offset: u64) {
        // SAFETY: the caller's.
        unsafe { self.bind_index_buffer_of(buffer, offset, false) }
    }

    /// Binds `buffer` from `offset` as the index buffer of the draws that follow: of
    /// 32-bit indices if `wide`, else of 16-bit ones.
    ///
    /// # Safety
    /// As [`Self::bind_vertex_buffer`], for indices.
    pub unsafe fn bind_index_buffer_of(&mut self, buffer: vk::Buffer, offset: u64, wide: bool) {
        if self.bound_index == Some((buffer, offset, wide)) {
            return;
        }
        self.bound_index = Some((buffer, offset, wide));
        let kind = if wide {
            vk::IndexType::UINT32
        } else {
            vk::IndexType::UINT16
        };
        // SAFETY: inside the pass; the rest is the caller's guarantee.
        unsafe {
            self.gpu
                .device
                .cmd_bind_index_buffer(self.ctx.cmd, buffer, offset, kind);
        }
    }

    /// Draws `indices` indices from `first_index` of the bound index buffer, each added
    /// to `vertex_offset` to give a vertex of the bound vertex buffer, with pipeline
    /// `pipeline` and `push` as its push constants (none: those set last stay). The one
    /// instance drawn has the number `instance`, which the shaders may read to find the
    /// draw's own data.
    ///
    /// # Safety
    /// As [`Self::draw`]; a vertex and an index buffer are bound, and every index and
    /// vertex the draw reads lies inside what was written to them.
    ///
    /// # Panics
    /// As [`Self::draw`]; or if `pipeline` reads no vertex buffer.
    pub unsafe fn draw_indexed(
        &mut self,
        pipeline: usize,
        push: &[u8],
        indices: u32,
        first_index: u32,
        vertex_offset: i32,
        instance: u32,
    ) {
        // SAFETY: the caller's.
        unsafe {
            self.draw_indexed_instances(
                pipeline,
                push,
                indices,
                first_index,
                vertex_offset,
                instance,
                1,
            );
        }
    }

    /// [`Self::draw_indexed`] `count` times over, as instances numbered from `instance`.
    ///
    /// # Safety
    /// As [`Self::draw_indexed`], for every instance.
    ///
    /// # Panics
    /// As [`Self::draw_indexed`].
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_indexed_instances(
        &mut self,
        pipeline: usize,
        push: &[u8],
        indices: u32,
        first_index: u32,
        vertex_offset: i32,
        instance: u32,
        count: u32,
    ) {
        assert!(
            push.len() <= PUSH_CONSTANT_BYTES as usize && push.len().is_multiple_of(4),
            "{} bytes of push constants",
            push.len()
        );
        assert!(
            self.bound_index.is_some(),
            "pipeline {pipeline}: no index buffer bound for draw_indexed_instances"
        );
        // SAFETY: as in `draw`.
        unsafe {
            self.bind(pipeline, push);
            let d = &self.gpu.device;
            let cmd = self.ctx.cmd;
            if count > 1 && self.pipelines.one_instance_per_draw(pipeline) {
                for i in instance..instance + count {
                    d.cmd_draw_indexed(cmd, indices, 1, first_index, vertex_offset, i);
                }
            } else {
                d.cmd_draw_indexed(cmd, indices, count, first_index, vertex_offset, instance);
            }
        }
    }

    /// Draws `count` indexed draws in one call, their commands read from `commands` at
    /// `offset` ([`crate::FrameData::alloc_draw_commands`]), with pipeline `pipeline` and
    /// `push` as its push constants (none: those set last stay). Each command is one
    /// [`Self::draw_indexed`]: its first instance is the number the shaders read.
    ///
    /// # Safety
    /// As [`Self::draw_indexed`], for every command; the `count` commands were written
    /// this frame and `commands` is alive until the frame has finished.
    ///
    /// # Panics
    /// As [`Self::draw_indexed`]; or if the GPU cannot draw several commands in a call,
    /// or commands that start at another instance than the first
    /// ([`crate::OptionalFeatures`]); or if `count` is more than every GPU that can
    /// takes ([`MAX_INDIRECT_DRAWS`]); or if `pipeline` draws one instance per draw
    /// ([`Self::one_instance_per_draw`]): what a command draws cannot be seen here, so
    /// such a pipeline's draws come through [`Self::draw_indexed_instances`].
    pub unsafe fn draw_indexed_indirect(
        &mut self,
        pipeline: usize,
        push: &[u8],
        commands: vk::Buffer,
        offset: u64,
        count: u32,
    ) {
        assert!(
            push.len() <= PUSH_CONSTANT_BYTES as usize && push.len().is_multiple_of(4),
            "{} bytes of push constants",
            push.len()
        );
        assert!(
            self.bound_index.is_some(),
            "pipeline {pipeline}: no index buffer bound for draw_indexed_indirect"
        );
        let optional = self.gpu.caps().optional;
        assert!(
            optional.multi_draw_indirect && optional.draw_indirect_first_instance,
            "this GPU has no multi-draw indirect with a first instance"
        );
        assert!(count <= MAX_INDIRECT_DRAWS, "{count} draws in one call");
        assert!(
            !self.pipelines.one_instance_per_draw(pipeline),
            "pipeline {pipeline} draws one instance per draw: draw_indexed_instances"
        );
        // SAFETY: as in `draw`; the commands are the caller's guarantee.
        unsafe {
            self.bind(pipeline, push);
            self.gpu.device.cmd_draw_indexed_indirect(
                self.ctx.cmd,
                commands,
                offset,
                count,
                crate::DRAW_COMMAND_BYTES,
            );
        }
    }

    /// Ends the pass and leaves its target as the pass's kind says.
    pub fn finish(mut self) {
        let _ = self.end_with(false, None);
    }

    /// Ends a window pass and copies the image before it is made ready to present:
    /// `None` if the swapchain cannot be read (or the pass is not a window's).
    pub fn finish_captured(mut self) -> Result<Option<Screenshot>, Error> {
        Ok(self.end_with(true, None)?.0)
    }

    /// Ends a window pass that kept its depths ([`Encoder::window_pass_with_depth`]) and
    /// copies them (development): `None` if they are not 32-bit floats, or the pass is
    /// not a window's.
    ///
    /// # Panics
    /// In debug builds, if the pass did not keep the depths of `depth`.
    pub fn finish_with_depths(mut self, depth: &DepthTarget) -> Result<Option<DepthShot>, Error> {
        debug_assert!(self.depth, "the pass has a depth attachment");
        Ok(self.end_with(false, Some(depth))?.1)
    }

    fn end_with(
        &mut self,
        capture: bool,
        depths: Option<&DepthTarget>,
    ) -> Result<(Option<Screenshot>, Option<DepthShot>), Error> {
        let Some(end) = self.end.take() else {
            return Ok((None, None));
        };
        let gpu = self.gpu;
        let cmd = self.ctx.cmd;
        // SAFETY: the pass was begun by this value and is ended exactly once; its target
        // is in COLOR_ATTACHMENT_OPTIMAL, which the pass began in.
        unsafe {
            gpu.cmd_end_rendering(cmd);
            match end {
                End::Window(target) => {
                    let depths = match depths {
                        // The pass kept them, in the layout it drew them in.
                        Some(depth) => DepthShot::record(gpu, self.ctx, depth)?,
                        None => None,
                    };
                    let shot = if capture {
                        // Makes the transition to PRESENT_SRC itself when it copies.
                        Screenshot::record(gpu, self.ctx, &target)?
                    } else {
                        None
                    };
                    if shot.is_none() {
                        let to_present = [vk::ImageMemoryBarrier2::default()
                            .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                            .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                            .dst_stage_mask(vk::PipelineStageFlags2::NONE)
                            .dst_access_mask(vk::AccessFlags2::NONE)
                            .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                            .new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
                            .image(target.image)
                            .subresource_range(COLOR_RANGE)];
                        gpu.cmd_pipeline_barrier2(
                            cmd,
                            &vk::DependencyInfo::default().image_memory_barriers(&to_present),
                        );
                    }
                    return Ok((shot, depths));
                }
                End::Sampled(image) => {
                    let to_read = [vk::ImageMemoryBarrier2::default()
                        .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                        .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                        .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                        .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                        .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                        .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                        .image(image)
                        .subresource_range(COLOR_RANGE)];
                    gpu.cmd_pipeline_barrier2(
                        cmd,
                        &vk::DependencyInfo::default().image_memory_barriers(&to_read),
                    );
                }
                End::Readback(target) => target.record_copy(self.ctx),
            }
        }
        Ok((None, None))
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        let _ = self.end_with(false, None);
    }
}
