//! Counted records split a batch's spans without changing their GPU bytes.
use crate::batch::{Batch, CheckedBatch, Pass};

pub(crate) fn draw(pass: &mut Pass<'_>, mut batch: Batch) {
    let (mut pipeline, vertices) = batch.counted.take().expect("a counted batch");
    if batch.range.is_some() || batch.base_vertex != 0 {
        crate::refusal::counted_range();
    }
    let selected = pass.filter.map_or(Some(pipeline.0), |filter| {
        filter(pass.registered, pipeline.0, pass.pass)
    });
    if let Some(selected) = selected {
        pipeline.0 = selected;
    }
    let Some(p) = pass.registered.pipelines.get(pipeline.0 as usize) else {
        crate::refusal::batch_unregistered(pass.registered.name, pass.pass.name);
    };
    if !p.layout.is_empty() || !p.procedural {
        crate::refusal::counted_layout();
    }
    if vertices == 0 {
        crate::refusal::counted_vertices();
    }
    if selected.is_some() || pass.store.seeded(crate::RenderFault::ValidateDeclinedCount) {
        if p.role != pass.pass.role {
            crate::refusal::batch_role(
                pass.registered.name,
                pass.pass.name,
                crate::refusal::role_name(p.role),
                crate::refusal::role_name(pass.pass.role),
            );
        }
        for (_, texture, _) in &p.samples {
            if pass.validate_reads && !pass.pass.reads.contains(texture) {
                crate::refusal::batch_sample(pass.registered.name, pass.pass.name, texture);
            }
        }
    }
    let counts = Counts::new(pass.store.counts(pass.scope, &batch.keys));
    #[cfg(all(test, debug_assertions))]
    let counts = Counts {
        scan: pass.store.seeded(crate::RenderFault::CountPlanningScan),
        ..counts
    };
    let mut plain = Vec::new();
    let mut draws = 0;
    let mut checked = Pass {
        collected: Some(&mut plain),
        draws: &mut draws,
        ..*pass
    };
    checked.ordinary(batch);
    for normal in plain {
        for &(start, end) in &normal.spans {
            let mut at = start;
            while at < end {
                pass.store.planning_step();
                let next = counts.next(at, end);
                let stop = next.map_or(end, |(i, _)| i);
                if at < stop {
                    push(
                        pass,
                        &normal,
                        normal.pipeline,
                        normal.geometry,
                        normal.range,
                        (at, stop),
                    );
                }
                let Some((i, n)) = next else { break };
                let count = vertices
                    .checked_mul(n)
                    .unwrap_or_else(|| crate::refusal::counted_vertices());
                if selected.is_some() {
                    push(
                        pass,
                        &normal,
                        pipeline.0,
                        u32::MAX,
                        (0, count, 0),
                        (i, i + 1),
                    );
                }
                at = i + 1;
            }
        }
    }
    #[cfg(debug_assertions)]
    pass.store
        .planning_steps
        .set(pass.store.planning_steps.get() + counts.index.comparisons());
    #[cfg(all(test, debug_assertions))]
    pass.store
        .planning_steps
        .set(pass.store.planning_steps.get() + counts.probes.get());
}

fn push(
    pass: &mut Pass<'_>,
    normal: &CheckedBatch,
    pipeline: u32,
    geometry: u32,
    range: (u32, u32, i32),
    span: (u32, u32),
) {
    pass.store.planning_step();
    *pass.draws += 1;
    if let Some(out) = &mut pass.collected {
        out.push(CheckedBatch {
            pipeline,
            geometry,
            range,
            spans: vec![span],
            clips: Vec::new(),
            scope: normal.scope,
            indexed: geometry != u32::MAX && normal.indexed,
            deferred: pass.registered.pipelines[pipeline as usize].back_to_front,
        });
    }
}

// The ordered tree costs O(C log C) to index C counted positions and find
// their successors. Position lookup also costs O(log R) for R retained records.
struct Counts {
    index: exact_game_core::data::KeyMap<u32, u32>,
    #[cfg(all(test, debug_assertions))]
    scan: bool,
    #[cfg(all(test, debug_assertions))]
    probes: std::cell::Cell<u64>,
}
impl Counts {
    fn new(values: Vec<(u32, u32)>) -> Self {
        let mut index = exact_game_core::data::KeyMap::new();
        for (i, n) in values {
            index.set(i, n);
        }
        Self {
            index,
            #[cfg(all(test, debug_assertions))]
            scan: false,
            #[cfg(all(test, debug_assertions))]
            probes: Default::default(),
        }
    }
    fn next(&self, at: u32, end: u32) -> Option<(u32, u32)> {
        #[cfg(all(test, debug_assertions))]
        if self.scan {
            return self
                .index
                .iter()
                .filter(|(i, _)| {
                    self.probes.set(self.probes.get() + 1);
                    *i >= at && *i < end
                })
                .min_by_key(|(i, _)| *i)
                .map(|(i, n)| (i, *n));
        }
        self.index
            .lower_bound(at)
            .filter(|(i, _)| *i < end)
            .map(|(i, n)| (i, *n))
    }
}
#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;
    use crate::poses::Instances;
    use crate::producer::{Draw, GeometryId, Pipeline, PipelineId, Registered, Role};
    use crate::records::{Geometry, Store};
    use crate::ScheduledPass;
    use exact_game_core::{Entity, Owner};
    use exact_gpu_device::VertexFormat;

    fn law(seed: bool) -> Result<(), &'static str> {
        let mut excess = false;
        for n in [128u32, 1_024] {
            let mut store = Store::new(4);
            let mut poses = Instances::default();
            for i in (0..2 * n).rev() {
                let mut draw = Draw::new(u64::from(i));
                if i % 2 == 1 {
                    draw = draw.count(4);
                }
                store.set(
                    (
                        None,
                        Owner::Entity(Entity {
                            index: i,
                            generation: 0,
                        }),
                        0,
                    ),
                    &draw,
                    &mut poses,
                    false,
                );
            }
            if seed {
                store.faults |= 1 << crate::RenderFault::CountPlanningScan as u32;
            }
            let layout = [VertexFormat::Float32x2];
            let registered = Registered {
                pipelines: vec![
                    Pipeline::new(Role::Color, "plain", &layout),
                    Pipeline::new(Role::Color, "counted", &[]).procedural(),
                ],
                geometry: vec![Geometry::new("planning", &layout, vec![0; 24], None)],
                ..Registered::default()
            };
            let mut draws = 0;
            let mut collected = Vec::new();
            let before = store.planning_work();
            Pass {
                view_id: exact_game_core::ViewId(0),
                view_pixels: [64, 64],
                filter: None,
                collected: Some(&mut collected),
                store: &store,
                scope: None,
                registered: &registered,
                pass: &ScheduledPass::color(),
                validate_reads: true,
                unchecked: false,
                draws: &mut draws,
            }
            .draw(Batch::new(PipelineId(0), GeometryId(0, 0, 0)).counted(PipelineId(1), 6));
            let after = store.planning_work();
            let (steps, positions) = (after.0 - before.0, after.1 - before.1);
            // Count lookup, position comparisons, index comparisons and span splitting:
            // at most 8 N (1 + ceil(log2(2N))) + 32 visits and comparisons.
            let bound = 8 * u64::from(n) * u64::from(1 + (2 * n).ilog2()) + 32;
            eprintln!("counted N={n}: lookup/index/split={steps}, positions/spans={positions}, total={}, bound={bound}", steps+positions);
            if steps < u64::from(n) || positions < u64::from(n) {
                return Err("planning work is uncounted");
            }
            if steps + positions > bound {
                excess = true;
            }
            assert_eq!(draws, 2 * u64::from(n));
            assert_eq!(
                collected
                    .iter()
                    .map(|b| b.spans.iter().map(|(a, b)| b - a).sum::<u32>())
                    .sum::<u32>(),
                2 * n
            );
        }
        if excess {
            Err("counted planning revisits the count list")
        } else {
            Ok(())
        }
    }
    #[test]
    fn counted_planning_counts_the_complete_path() {
        law(false).unwrap();
    }
    #[test]
    fn seeded_repeated_count_scan_is_refused() {
        assert_eq!(law(true), Err("counted planning revisits the count list"));
    }
}
