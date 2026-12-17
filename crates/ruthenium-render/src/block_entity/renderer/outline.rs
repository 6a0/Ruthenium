//! The shapes of glowing entities, for their outline (`OutlineBufferSource`'s part of
//! `FeatureRenderDispatcher`): the parts gathered for an entity with an outline colour
//! drawn again, flat in that colour, into the outline's target.

use ruthenium_gpu::{FrameData, Pass, TextureId, vk};
use ruthenium_shaders::interface::MODEL_PART;

use super::{
    BlockEntityRenderer, EYES, GLINTS, ItemRange, LAYERS, PART_BYTES, PORTAL, RESERVED, WATER_MASK,
    record_colour, write_part,
};
use crate::pipelines::PipelineId;
use crate::terrain::View;
use crate::terrain::world::write_world;

impl BlockEntityRenderer {
    /// The parts gathered from now on are of an entity with this outline colour
    /// (`0xRRGGBB`), or of none.
    pub(super) fn outline_from(&mut self, colour: Option<u32>) {
        if self.outline_marks.last().and_then(|m| m.1) != colour {
            self.outline_marks.push((self.instances.len(), colour));
        }
    }

    /// The parts with an outline, with its colour as a record's: not glowing eyes
    /// (`RenderTypes.eyes` does not affect the outline).
    fn outlined(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
        let ends = self
            .outline_marks
            .iter()
            .skip(1)
            .map(|m| m.0)
            .chain([self.instances.len()]);
        self.outline_marks
            .iter()
            .zip(ends)
            .filter_map(|(&(from, colour), to)| Some((from..to, record_colour(colour?))))
            .flat_map(|(range, colour)| range.map(move |i| (i, colour)))
            // (`RenderTypes.waterMask` has no outline, and `PORTAL` duplicates `EndCube`'s base.)
            .filter(|&(i, _)| !matches!(self.instances[i].batch.0, EYES | PORTAL | WATER_MASK))
    }

    /// Whether this frame has the shape of anything glowing to draw.
    pub fn has_outlines(&self) -> bool {
        self.outlined().next().is_some()
    }

    /// Draws the shapes of what glows into `pass`, the outline's target cleared to
    /// nothing, with no depth: seen through everything (`RenderTypes.outline`'s
    /// `rendertype_outline`: the texture's clear texels left out, the rest the colour).
    /// Before [`Self::draw`], which orders the parts.
    ///
    /// # Safety
    /// As [`Self::draw`].
    pub unsafe fn draw_outlines(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
    ) {
        let Some(range) = self.pool.resolve(self.range).filter(|_| self.ready) else {
            return;
        };
        let vertices = (range.buffer, range.offset);
        // Drawn from both sides where the layer is (`RenderTypes.outline` keeps the
        // part's culling).
        let both_sides = LAYERS.map(|p| !p.desc().cull_back);
        // Each part as a draw wants it: from both sides or the front, its vertices,
        // its quads.
        let mut parts: Vec<(bool, u32, u32, u32, usize, u32)> = self
            .outlined()
            .map(|(i, colour)| {
                let p = &self.instances[i];
                let faces = both_sides[usize::from(p.batch.0)];
                (faces, p.source, p.batch.2, p.quads, i, colour)
            })
            .collect();
        if parts.is_empty() {
            return;
        }
        parts.sort_unstable_by_key(|p| (p.0, p.1, p.2, p.3));
        let Some((world, matrix)) = write_world(frame_data, view, [1.0; 2], lightmap) else {
            return;
        };
        let room = (frame_data.capacity() - frame_data.used()).saturating_sub(RESERVED)
            / u64::from(MODEL_PART.bytes());
        let count = parts.len().min(room as usize);
        let Some((first, bytes)) = frame_data.alloc(count as u32 * MODEL_PART.words(), 4) else {
            return;
        };
        let colour_at = MODEL_PART.offset("colour") as usize * 4;
        for (p, record) in parts[..count]
            .iter()
            .zip(bytes.as_chunks_mut::<PART_BYTES>().0)
        {
            write_part(
                record,
                &self.instances[p.4],
                [0; GLINTS.len()],
                &self.lightmap_rgb,
            );
            record[colour_at..colour_at + 4].copy_from_slice(&p.5.to_ne_bytes());
        }
        let mut push = [0u8; 16];
        for (n, word) in [world, matrix, first, 1].into_iter().enumerate() {
            push[n * 4..n * 4 + 4].copy_from_slice(&word.to_ne_bytes());
        }
        // SAFETY: the push constants are model_outline.vert's and point at the records
        // written just above; the vertices are ready (`ready`, or an item's range that
        // is), every draw reads its part's own quads in pieces the shared indices
        // reach; the textures are of the table and have arrived (`gather`).
        unsafe {
            pass.bind_index_buffer(indices.0, indices.1);
            let mut bound = u32::MAX;
            let mut at = 0;
            while at < count {
                let (faces, source, first_quad, quads, ..) = parts[at];
                let run = parts[at..count]
                    .iter()
                    .take_while(|p| (p.0, p.1, p.2, p.3) == (faces, source, first_quad, quads))
                    .count();
                if source != bound {
                    let from = match source.checked_sub(1) {
                        None => Some(vertices),
                        Some(mesh) => match self.item_ranges.get(&mesh) {
                            Some(&ItemRange::Ready {
                                buffer,
                                base_vertex,
                                ..
                            }) => Some((
                                buffer,
                                base_vertex as u64 * u64::from(super::MODEL_VERTEX.stride),
                            )),
                            _ => None,
                        },
                    };
                    let Some((buffer, offset)) = from else {
                        at += run;
                        continue;
                    };
                    pass.bind_vertex_buffer(buffer, offset);
                    bound = source;
                }
                let pipeline = if faces {
                    PipelineId::ModelOutlineFaces
                } else {
                    PipelineId::ModelOutline
                };
                const QUADS_PER_DRAW: u32 = 1 << 14;
                let mut done = 0u32;
                while done < quads {
                    let piece = (quads - done).min(QUADS_PER_DRAW);
                    pass.draw_indexed_instances(
                        pipeline.index(),
                        &push,
                        piece * 6,
                        0,
                        ((first_quad + done) * 4) as i32,
                        at as u32,
                        run as u32,
                    );
                    self.stats.draws += 1;
                    done += piece;
                }
                at += run;
            }
        }
    }
}
