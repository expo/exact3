//! Pass schedule validation, depth attachment resolution, and batch planning.

use super::*;
use crate::producer::{Pass, Sampled};
use crate::schedule::validate_tile_rect;

pub(super) fn depth_ops(
    passes: &[ScheduledPass],
    n: usize,
    source: PassTarget,
    depth_source: impl Fn(usize, &ScheduledPass) -> PassTarget,
    seeded: bool,
) -> Option<(DepthLoad, Keep)> {
    let pass = &passes[n];
    if pass.color_only {
        return None;
    }
    let same_depth = |(at, other): (usize, &ScheduledPass)| {
        !other.color_only && depth_source(at, other) == source
    };
    let load =
        if pass.clear_depth || (!seeded && !passes.iter().enumerate().take(n).any(same_depth)) {
            DepthLoad::Clear(Scalar::new(0.0))
        } else {
            DepthLoad::Load
        };
    let next = passes
        .iter()
        .enumerate()
        .skip(n + 1)
        .find(|&(at, pass)| same_depth((at, pass)));
    let store = if seeded
        || matches!(source, PassTarget::Depth(..))
        || next.is_some_and(|(_, p)| !p.clear_depth)
    {
        Keep::Store
    } else {
        Keep::Discard
    };
    Some((load, store))
}

fn check_depth(passes: &[ScheduledPass], pixels: [u32; 2]) {
    for (at, pass) in passes.iter().enumerate() {
        let Some(source) = pass.depth_from else {
            continue;
        };
        let earlier = passes[..at]
            .iter()
            .rposition(|p| p.target == source && p.depth_from.is_none() && !p.color_only);
        let live = earlier.is_some_and(|first| {
            !passes[first + 1..at]
                .iter()
                .any(|p| p.depth_from == Some(source) && p.clear_depth)
        });
        if !live
            || pass.color_only
            || pass.clear_depth
            || source.extent(pixels) != pass.target.extent(pixels)
        {
            crate::refusal::shared_depth(pass.name);
        }
    }
}

pub(crate) struct Plan {
    pub producer: usize,
    pub batches: Vec<CheckedBatch>,
}

impl CheckedBatch {
    /// Whether the batch draws a primitive. Every pipeline lists triangles, so a
    /// range of fewer than three elements writes no pixel and no depth.
    pub(crate) fn emits(&self) -> bool {
        self.range.1 >= 3 && !self.spans.is_empty()
    }
}

pub(super) fn has_draws(plans: &[Plan]) -> bool {
    plans
        .iter()
        .flat_map(|plan| &plan.batches)
        .any(CheckedBatch::emits)
}

pub(super) fn check_colour_reads(passes: &[ScheduledPass], plans: &[Vec<Plan>]) {
    let mut colour_targets = Vec::new();
    for (pass, draws) in passes.iter().zip(plans) {
        for name in pass.reads {
            if colour_targets.contains(&(*name, false)) {
                crate::refusal::pass_reads_missing(pass.name, name);
            }
        }
        if let PassTarget::Color(name, _) | PassTarget::Linear(name, _) = pass.target {
            let wrote = pass.clear_color.is_some() || has_draws(draws);
            if let Some((_, written)) = colour_targets
                .iter_mut()
                .find(|(target, _)| *target == name)
            {
                *written |= wrote;
            } else {
                colour_targets.push((name, wrote));
            }
        }
    }
}

impl Renderer {
    /// Collects every draw and refuses the schedule before any upload is consumed.
    #[inline(never)]
    pub(super) fn plan<const LIT: bool, const MULTI: bool, const FIXED: bool>(
        &self,
        passes: &[ScheduledPass],
        scopes: &[Scope],
        pixels: [u32; 2],
        lit: bool,
    ) -> Vec<Vec<Plan>> {
        let passes = if FIXED { &SCHEDULE } else { passes };
        if let Some(slot) = self
            .slots
            .iter()
            .find(|slot| slot.registered.passes.as_slice() == ["post.hud"])
        {
            if !passes.iter().any(|pass| pass.name == "post.hud") {
                crate::refusal::hud_pass_missing(slot.registered.name);
            }
        }
        // Both lists are bounded by the declared pass targets (never ordered).
        // A target's kind is 0 for depth, 1 for colour and 2 for linear colour.
        let mut targets: Vec<(&'static str, (u8, [u32; 2]))> = Vec::new();
        if !FIXED {
            check_depth(passes, pixels);
            let mut drawn: Vec<&'static str> = Vec::new();
            for pass in passes {
                let name = pass.name;
                if pass
                    .clear_color
                    .is_some_and(|rgba| !rgba.into_iter().all(f32::is_finite))
                {
                    crate::refusal::pass_clear_nonfinite(name);
                }
                if pass.color_only && pass.role == Role::DepthOnly {
                    crate::refusal::pass_role_target(name, name);
                }
                if let Some(rect) = pass.tile {
                    validate_tile_rect(name, pass.target.extent(pixels), rect);
                }
                let own = match pass.target {
                    PassTarget::View => None,
                    PassTarget::Color(target, size)
                    | PassTarget::Depth(target, size)
                    | PassTarget::Linear(target, size) => {
                        let depth = matches!(pass.target, PassTarget::Depth(..));
                        if (pass.role == Role::DepthOnly) != depth {
                            crate::refusal::pass_role_target(name, target);
                        }
                        if !size.into_iter().all(|n| n > 0) {
                            crate::refusal::pass_target_empty(name, target);
                        }
                        let kind = u8::from(!depth)
                            + u8::from(matches!(pass.target, PassTarget::Linear(..)));
                        let prior = match targets.iter_mut().find(|(k, _)| *k == target) {
                            Some((_, v)) => Some(core::mem::replace(v, (kind, size))),
                            None => {
                                targets.push((target, (kind, size)));
                                None
                            }
                        };
                        if !self.fault(RenderFault::TargetAliases)
                            && prior.is_some_and(|p| p != (kind, size))
                        {
                            crate::refusal::pass_target_redeclared(name, target);
                        }
                        Some(target)
                    }
                };
                if pass.reads.len() > gpu::MAX_READS {
                    crate::refusal::pass_too_many_reads(name, gpu::MAX_READS);
                }
                let depth = pass.depth_from.unwrap_or(pass.target);
                for read in pass.reads {
                    if (pass.role != Role::DepthOnly && own == Some(*read))
                        || (!pass.color_only
                            && matches!(depth, PassTarget::Depth(name, _) if name == *read))
                    {
                        crate::refusal::pass_reads_own(name, read);
                    }
                    if !drawn.contains(read) {
                        crate::refusal::pass_reads_missing(name, read);
                    }
                }
                if let Some(own) = own {
                    let aliases_depth = pass.role == Role::DepthOnly
                        && pass.depth_from.is_some_and(|source| source != pass.target);
                    if !aliases_depth && !drawn.contains(&own) {
                        drawn.push(own);
                    }
                }
            }
        }
        let mut planned = Vec::new();
        for pass in passes {
            let mut drawing = Vec::new();
            if !FIXED && pass.clear_only {
                planned.push(drawing);
                continue;
            }
            for (producer, slot) in self.slots.iter().enumerate() {
                if !slot
                    .registered
                    .draws(pass, self.fault(RenderFault::PassNamesIgnored))
                {
                    continue;
                }
                let (mut batches, mut draws) = (Vec::new(), 0);
                for scope in scopes.iter().filter(|scope| slot.store.len(**scope) > 0) {
                    let mut collect = Pass {
                        filter: if LIT && lit {
                            self.post.and_then(|(_, hooks)| hooks.filter)
                        } else {
                            None
                        },
                        collected: Some(&mut batches),
                        store: &slot.store,
                        scope: *scope,
                        registered: &slot.registered,
                        pass,
                        validate_reads: true,
                        unchecked: self.fault(RenderFault::UncheckedAllocation),
                        draws: &mut draws,
                    };
                    slot.producer.draw(pass.role, &mut collect);
                }
                for batch in &batches {
                    let pipeline = &slot.registered.pipelines[batch.pipeline as usize];
                    let wrong_color = pipeline.role == Role::Color
                        && pipeline.linear
                            != (!FIXED && matches!(pass.target, PassTarget::Linear(..)));
                    let wrong_depth = MULTI
                        && !(pass.color_only && matches!(pass.target, PassTarget::View))
                        && crate::StepPipelines::get(
                            slot.producer.step_pipelines(),
                            batch.pipeline,
                        )
                        .color_only
                            != pass.color_only;
                    if wrong_color || wrong_depth {
                        crate::refusal::pipeline_target(slot.registered.name);
                    }
                    if FIXED {
                        if let Some((_, texture, kind)) = pipeline.samples.first() {
                            crate::refusal::pass_sample_kind(
                                pass.name,
                                texture,
                                crate::refusal::sampled_name(*kind),
                            );
                        }
                    } else {
                        for (_, texture, kind) in &pipeline.samples {
                            let declared = targets
                                .iter()
                                .find(|(k, _)| k == texture)
                                .map(|(_, (kind, _))| *kind == 0);
                            if declared != Some(*kind == Sampled::Depth) {
                                crate::refusal::pass_sample_kind(
                                    pass.name,
                                    texture,
                                    crate::refusal::sampled_name(*kind),
                                );
                            }
                        }
                    }
                }
                if !batches.is_empty() {
                    drawing.push(Plan { producer, batches });
                }
            }
            planned.push(drawing);
        }
        planned
    }
}
