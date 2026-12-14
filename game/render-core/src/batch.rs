//! Validated batches and their draw spans.
use crate::poses::Scope;
use crate::producer::{GeometryId, PipelineId, Registered};
use crate::records::Store;
use crate::ScheduledPass;
use std::ops::Range;

/// One draw of a pass: a range of a geometry, drawn once for each record of a
/// span, through a pipeline. It is made by [`Batch::new`] and its methods.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Batch {
    pub pipeline: PipelineId,
    /// The optional pipeline and vertices per counted repetition.
    pub counted: Option<(PipelineId, u32)>,
    draw_counted: Option<fn(&mut Pass<'_>, Batch)>,
    pub geometry: GeometryId,
    /// The first index and how many, or vertices of a geometry with no indices.
    /// `None`: all of them.
    pub range: Option<(u32, u32)>,
    /// Added to each index, or the first vertex of a geometry with no indices.
    pub base_vertex: i32,
    /// The records drawn: those whose sort keys are in this range, which are
    /// together in the draw order.
    pub keys: Range<u64>,
}

impl PartialEq for Batch {
    fn eq(&self, other: &Self) -> bool {
        self.pipeline == other.pipeline
            && self.counted == other.counted
            && self.geometry == other.geometry
            && self.range == other.range
            && self.base_vertex == other.base_vertex
            && self.keys == other.keys
    }
}
impl Eq for Batch {}

impl Batch {
    /// The whole of a geometry, once for every record.
    pub fn new(pipeline: PipelineId, geometry: GeometryId) -> Batch {
        Batch {
            pipeline,
            counted: None,
            draw_counted: None,
            geometry,
            range: None,
            base_vertex: 0,
            keys: 0..u64::MAX,
        }
    }

    /// Supplies the vertex-index-only pipeline for records made `Draw::count`.
    /// The pass refuses a vertex layout, a range, or a nonzero base vertex.
    pub fn counted(mut self, pipeline: PipelineId, vertices: u32) -> Batch {
        self.counted = Some((pipeline, vertices));
        self.draw_counted = Some(crate::counted::draw);
        self
    }

    pub fn range(mut self, first: u32, count: u32) -> Batch {
        self.range = Some((first, count));
        self
    }

    pub fn base_vertex(mut self, base: i32) -> Batch {
        self.base_vertex = base;
        self
    }

    pub fn keys(mut self, keys: Range<u64>) -> Batch {
        self.keys = keys;
        self
    }
}

pub(crate) type TargetFilter = fn(&Registered, u32, &ScheduledPass) -> Option<u32>;

pub(crate) struct CheckedBatch {
    pub pipeline: u32,
    pub geometry: u32,
    pub indexed: bool,
    pub range: (u32, u32, i32),
    pub spans: Vec<(u32, u32)>,
    /// Per-span clip slot (`0` unclipped, `1..=64` live clip); empty when unclipped.
    pub clips: Vec<u16>,
    pub scope: Scope,
    /// Drawn in the blended phase, not with the batches that are not.
    pub deferred: bool,
}

impl CheckedBatch {
    pub(crate) fn ranges(&self) -> impl Iterator<Item = Range<u32>> + '_ {
        self.spans.iter().map(|&(a, b)| a..b)
    }
    pub(crate) fn draws(&self, phased: bool) -> u64 {
        if phased && self.deferred {
            self.ranges().map(|r| u64::from(r.end - r.start)).sum()
        } else {
            self.spans.len() as u64
        }
    }
}

/// One pass, as one producer draws into it.
///
/// It draws batches of the producer's own records and issues nothing else: no
/// device command is reachable through it, and the core checks each batch against
/// what the producer registered before it writes a command.
pub struct Pass<'a> {
    pub(crate) view_id: exact_game_core::ViewId,
    pub(crate) view_pixels: [u32; 2],
    pub(crate) filter: Option<TargetFilter>,
    pub(crate) collected: Option<&'a mut Vec<CheckedBatch>>,
    pub(crate) store: &'a Store,
    pub(crate) scope: Scope,
    pub(crate) registered: &'a Registered,
    /// The pass of the schedule this is.
    pub(crate) pass: &'a ScheduledPass,
    pub(crate) validate_reads: bool,
    pub(crate) unchecked: bool,
    pub(crate) draws: &'a mut u64,
}

impl Pass<'_> {
    /// The name the schedule gave the pass: a producer that is drawn in several
    /// tells them apart by it.
    pub fn name(&self) -> &'static str {
        self.pass.name
    }

    /// What the pass draws into.
    pub fn target(&self) -> crate::PassTarget {
        self.pass.target
    }

    /// This full-screen pass's effect ordinal, when it is a post pass.
    pub fn post(&self) -> Option<u32> {
        self.pass.effect_ordinal()
    }

    /// Whether the pass reads the named target.
    pub fn reads(&self, name: &str) -> bool {
        self.pass.reads.contains(&name)
    }

    /// How many of the producer's records this call draws: the world's, or the
    /// view's overlay.
    pub fn records(&self) -> u32 {
        self.store.len(self.scope)
    }

    /// The view being rendered, for both world and overlay records.
    pub fn view_id(&self) -> exact_game_core::ViewId {
        self.view_id
    }

    /// The current view's size in pixels, as in [`crate::FrameAt::pixels`].
    /// An offscreen [`Self::target`] can have a different size.
    pub fn view_pixels(&self) -> [u32; 2] {
        self.view_pixels
    }

    /// The record scope. Returns `None` for world records and the owning view
    /// for overlay records. Use [`Self::view_id`] for the view drawing them.
    pub fn view(&self) -> Option<exact_game_core::ViewId> {
        self.scope
    }

    /// Draws a batch: one device draw for each chunk of the order its records
    /// are in. The shader finds an instance's record with `exact_record`.
    ///
    /// # Panics
    /// When the pipeline is not of the pass's role, the geometry is not of the
    /// pipeline's layout, the range or the base vertex reaches past the geometry,
    /// or the pipeline samples a texture the pass does not declare it reads.
    /// Reporting counts draws without validating texture bindings.
    pub fn draw(&mut self, batch: Batch) {
        if batch.counted.is_some() {
            let draw = batch
                .draw_counted
                .expect("install the counted planner with Batch::counted");
            draw(self, batch);
            return;
        }
        if let Some(seams) = &self.store.seams {
            seams.check(self.store, self.scope, &batch.keys);
        }
        self.ordinary(batch);
    }

    pub(crate) fn count_batches(
        &mut self,
        slot: &crate::renderer::Slot,
        phased: bool,
        mut filter: impl FnMut(&mut CheckedBatch),
    ) {
        let mut batches = Vec::new();
        slot.producer.draw(
            self.pass.role,
            &mut Pass {
                collected: Some(&mut batches),
                draws: &mut 0,
                ..*self
            },
        );
        for mut batch in batches {
            filter(&mut batch);
            *self.draws += batch.draws(phased);
        }
    }

    pub(crate) fn ordinary(&mut self, mut batch: Batch) {
        let (name, pass) = (self.registered.name, self.pass.name);
        if !self.unchecked && batch.geometry.2 != self.registered.renderer {
            crate::refusal::batch_renderer(name, pass);
        }
        let pipeline = self.registered.pipelines.get(batch.pipeline.0 as usize);
        let geometry = self
            .registered
            .geometry
            .get(batch.geometry.0 as usize)
            .filter(|_| batch.geometry.1 == self.registered.owner);
        let (Some(_), Some(geometry)) = (pipeline, geometry) else {
            crate::refusal::batch_unregistered(name, pass);
        };
        if let Some(filter) = self.filter {
            let Some(pipeline) = filter(self.registered, batch.pipeline.0, self.pass) else {
                return;
            };
            batch.pipeline = PipelineId(pipeline);
        }
        let pipeline = &self.registered.pipelines[batch.pipeline.0 as usize];
        if pipeline.role != self.pass.role {
            crate::refusal::batch_role(
                name,
                pass,
                crate::refusal::role_name(pipeline.role),
                crate::refusal::role_name(self.pass.role),
            );
        }
        if pipeline.layout != geometry.layout {
            crate::refusal::batch_layout(
                name,
                pass,
                crate::refusal::VertexFormats(&geometry.layout),
                crate::refusal::VertexFormats(&pipeline.layout),
            );
        }
        let elements = geometry.elements;
        let (first, count) = batch.range.unwrap_or((0, elements));
        let indexed = geometry.indices.is_some();
        let end = first.checked_add(count);
        let inside = end.is_some_and(|end| end <= elements);
        let (lowest, highest) = match inside && count > 0 {
            true => geometry.reach(first, count),
            false => (0, 0),
        };
        let vertices = geometry.vertices.len() as i64;
        let base = batch.base_vertex as i64;
        if !(inside && lowest as i64 + base >= 0 && (highest as i64 + base) < vertices) {
            crate::refusal::batch_range(name, pass, count, first, base, elements, vertices);
        }
        for (_, texture, _) in &pipeline.samples {
            if self.validate_reads && !self.pass.reads.contains(texture) {
                crate::refusal::batch_sample(name, pass, texture);
            }
        }
        let raw_spans = self.store.spans(self.scope, &batch.keys);
        let (spans, clips) = match self.store.clip_hooks {
            Some(hooks) => (hooks.split)(self.store, raw_spans),
            None => (raw_spans, Vec::new()),
        };
        *self.draws += spans.len() as u64;
        if let Some(collected) = &mut self.collected {
            collected.push(CheckedBatch {
                pipeline: batch.pipeline.0,
                geometry: batch.geometry.0,
                indexed,
                range: (first, count, batch.base_vertex),
                spans,
                clips,
                scope: self.scope,
                deferred: pipeline.back_to_front,
            });
        }
    }
}
