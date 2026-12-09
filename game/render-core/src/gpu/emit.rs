//! Render-pass command emission for one producer's batches ([`Emit`]).

use super::*;
use crate::{INPUT_GROUP, PRODUCER_GROUP};

impl Gpu {
    /// What writes one producer's draws of one pass, with generation `now` as the
    /// tick now.
    pub fn emit<'a>(
        &'a self,
        w: &'a mut Writer,
        view: u32,
        i: usize,
        now: usize,
        variant: Option<usize>,
    ) -> Emit<'a> {
        let made = &self.made[i];
        let pipelines = variant
            .and_then(|table| self.variant(i)?.tables[table].as_deref())
            .unwrap_or(&made.pipelines);
        Emit {
            w,
            made,
            pipelines,
            producer: i,
            zero_base: &self.zero_base,
            view,
            now,
            #[cfg(debug_assertions)]
            sampling_bind_comparisons: &self.sampling_bind_comparisons,
            bound: (false, None, None),
            bound_zero: false,
        }
    }
}

/// One producer's draws of one pass, as device commands. It sets a pipeline, a
/// group or a geometry's buffers when the batch before did not.
pub(crate) struct Emit<'a> {
    w: &'a mut Writer,
    made: &'a Made,
    producer: usize,
    zero_base: &'a zero_base::ZeroBase,
    now: usize,
    view: u32,
    pipelines: &'a [MadePipeline],
    #[cfg(debug_assertions)]
    sampling_bind_comparisons: &'a Cell<u64>,
    /// Whether the groups are set, and the pipeline and the geometry that are.
    bound: (bool, Option<u32>, Option<u32>),
    bound_zero: bool,
}

impl Emit<'_> {
    pub fn set_scissor(&mut self, rect: &Rect) {
        self.w.push(Command::SetScissor(rect.clone()));
    }

    fn bind_batch<const FIXED: bool>(
        &mut self,
        pipeline: u32,
        geometry: u32,
    ) -> [Handle<BindGroup>; 2] {
        let (core, mut own) = self.made.groups.expect("prepared");
        if let Some(extra) = &self.made.extra {
            own = (extra.pick)(extra, self.view);
        }
        if !self.bound.0 {
            self.w.push(Command::SetBindGroup(0, core[self.now]));
            self.w.push(Command::SetBindGroup(PRODUCER_GROUP, own));
        }
        if self.bound.1 != Some(pipeline) {
            let pipe = &self.pipelines[pipeline as usize];
            self.w.push(Command::SetPipeline(pipe.handle));
            if !FIXED && pipe.inputs.is_some() {
                let (inputs, _) = self
                    .made
                    .input(
                        self.view,
                        pipeline,
                        #[cfg(debug_assertions)]
                        self.sampling_bind_comparisons,
                    )
                    .expect("prepared sampling inputs");
                self.w.push(Command::SetBindGroup(INPUT_GROUP, *inputs));
            }
        }
        if geometry != u32::MAX && self.bound.2 != Some(geometry) {
            let ((vertices, size), indices) = self.made.geometry[geometry as usize];
            self.w.push(Command::SetVertexBuffer(0, vertices, 0, size));
            if let Some((indices, size)) = indices {
                let format = IndexFormat::Uint32;
                self.w
                    .push(Command::SetIndexBuffer(indices, format, 0, size));
            }
        }
        self.bound = (
            true,
            Some(pipeline),
            if geometry == u32::MAX {
                self.bound.2
            } else {
                Some(geometry)
            },
        );
        core
    }

    fn draw_span(
        &mut self,
        core: [Handle<BindGroup>; 2],
        indexed: bool,
        (first, count, base): (u32, u32, i32),
        (span_start, span_end): (u32, u32),
    ) {
        let instances = if span_start > 0 {
            if let Some(group) = self.zero_base.find(self.producer, span_start, span_end) {
                self.w.push(Command::SetBindGroup(0, group));
                self.bound_zero = true;
                Span {
                    start: 0,
                    end: span_end - span_start,
                }
            } else {
                Span {
                    start: span_start,
                    end: span_end,
                }
            }
        } else {
            if self.bound_zero {
                self.w.push(Command::SetBindGroup(0, core[self.now]));
                self.bound_zero = false;
            }
            Span {
                start: span_start,
                end: span_end,
            }
        };
        let (start, end) = (first, first + count);
        self.w.commands.push(match indexed {
            true => Command::DrawIndexed(Span { start, end }, base, instances),
            false => {
                let from = |vertex: u32| (vertex as i64 + base as i64) as u32;
                let (start, end) = (from(start), from(end));
                Command::Draw(Span { start, end }, instances)
            }
        });
    }

    /// Draws `range` of a geometry (a first element, a count and a base vertex)
    /// through a pipeline, once for each span of instances. The batch was checked.
    #[inline(never)]
    pub fn batch<const FIXED: bool>(
        &mut self,
        pipeline: u32,
        geometry: u32,
        indexed: bool,
        range: (u32, u32, i32),
        spans: &[(u32, u32)],
    ) {
        if spans.is_empty() {
            return;
        }
        let core = self.bind_batch::<FIXED>(pipeline, geometry);
        for &span in spans {
            self.draw_span(core, indexed, range, span);
        }
    }

    /// Draws clip-split spans, emitting `SetScissor` on clip transitions and
    /// skipping spans whose scissor intersection is empty.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub fn batch_clipped<const FIXED: bool>(
        &mut self,
        pipeline: u32,
        geometry: u32,
        indexed: bool,
        range: (u32, u32, i32),
        spans: &[(u32, u32)],
        clips: &[u16],
        scissor: impl Fn(u16) -> Option<Rect>,
        full: &Rect,
        current_clip: &mut u16,
        ignore_clip: bool,
    ) -> u64 {
        if spans.is_empty() {
            return 0;
        }
        let core = self.bind_batch::<FIXED>(pipeline, geometry);
        let mut draws = 0u64;
        for (&span, &clip) in spans.iter().zip(clips) {
            if !ignore_clip {
                if clip == 0 {
                    if *current_clip != 0 {
                        self.w.push(Command::SetScissor(full.clone()));
                        *current_clip = 0;
                    }
                } else {
                    let Some(rect) = scissor(clip) else {
                        continue;
                    };
                    if *current_clip != clip {
                        self.w.push(Command::SetScissor(rect));
                        *current_clip = clip;
                    }
                }
            }
            self.draw_span(core, indexed, range, span);
            draws += 1;
        }
        draws
    }
}
