//! Measured-leaf facts and pending geometry (LLP 1051.000 D5).
use super::*;

// @ref LLP 1043.000 §3 D3 — keep the proof with Taffy's measured leaf.
#[derive(Default, Clone, Debug)]
pub(super) struct MeasureContext {
    pub(super) slot: u32,
    pub(super) pending: bool,
    pub(super) pending_pass: u64,
    pub(super) asynchronous: bool,
    pub(super) kind: alert::Kind,
    pub(super) pass: u64,
    pub(super) height_measured: bool,
    pub(super) text_item: Option<Frame>,
    // At most LEAF_OFFERS per live leaf; text/style invalidation clears them.
    pub(super) measurements: Vec<Measurement>,
    // @ref LLP 1043.000 §8 — the shapes an admitted auto-height leaf is
    // measured around (border-box coordinates), written only by settle_flow;
    // changing them clears `measurements`, whose key does not include them.
    pub(super) flow: Vec<crate::textflow::FlowShape>,
    // A fitted paragraph's unscaled min-content width (`fit`), cleared with
    // `measurements`.
    pub(super) fit_natural: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Measurement {
    pub(super) width: AxisOffer,
    pub(super) height: AxisOffer,
    pub(super) metrics: TextMetrics,
    // The scale a fitted paragraph was measured at; 1 for any other.
    pub(super) scale: f32,
}

impl MeasureContext {
    pub(super) fn begin(&mut self, pass: u64) {
        if self.pending_pass != pass {
            self.pending_pass = pass;
            self.pending = false;
        }
    }

    pub(super) fn remember(&mut self, measurement: Measurement) {
        if measurement.metrics.pending {
            self.asynchronous = true;
            self.measurements.clear();
        }
        // A worker's current accepted width supersedes historical scalar widths.
        if self.asynchronous {
            return;
        }
        if self.measurements.len() == LEAF_OFFERS {
            self.measurements.remove(0);
        }
        self.measurements.push(measurement);
    }
}

impl LayoutTree {
    #[inline(never)]
    pub(super) fn clear_measurements(&mut self, node: NodeId) {
        if let Some(context) = self.taffy.get_node_context_mut(node) {
            context.measurements.clear();
            context.fit_natural = None;
            context.asynchronous = false;
        }
    }

    /// The scalar answer retained for the leaf's final width.
    pub fn text_measurement(&self, node: NodeId) -> Option<TextMetrics> {
        if self.deferred.contains_key(&node) {
            return None;
        }
        let context = self.taffy.get_node_context(node)?;
        let width = self.taffy.layout(node).ok()?.size.width;
        context
            .measurements
            .iter()
            .rev()
            .find(|m| matches!(m.width, AxisOffer::Definite(w) if (w-width).abs() < 1. / 64.))
            .or_else(|| context.measurements.last())
            .map(|m| m.metrics)
    }

    #[inline(never)]
    pub(super) fn unchanged_text(
        &self,
        node: NodeId,
        root: NodeId,
        arena: &NodeArena,
        measurer: &mut dyn TextMeasurer,
    ) -> bool {
        let Some(context) = self.taffy.get_node_context(node) else {
            return false;
        };
        let [held] = context.measurements.as_slice() else {
            return false;
        };
        let slot = context.slot;
        let flags = arena.flags(slot);
        // One retained offer proves equality only when it could not have
        // evicted any other offer and no source besides text changed.
        let pending_moved = context.pending != held.metrics.pending;
        #[cfg(test)]
        let pending_moved = pending_moved && !self.probes.ignore_published_text_pending;
        if pending_moved
            || !context.flow.is_empty()
            || self.taffy.dirty(root) != Ok(false)
            || self.taffy.dirty(node) != Ok(false)
            || arena.node_type(slot) != NodeType::Text
            || !arena.children(slot).is_empty()
            || flags.0
                & (NodeFlags::TEXT_DIRTY.0
                    | NodeFlags::STYLE_DIRTY.0
                    | NodeFlags::CHILDREN_DIRTY.0
                    | NodeFlags::ATTACHED.0)
                != NodeFlags::TEXT_DIRTY.0
            || !arena.frag.is_empty()
            || arena.style(slot).rare.fit == crate::TextFit::Shrink
            || held.scale != 1.0
            || arena
                .props(slot)
                .get(crate::PropId::TextReservation)
                .is_some()
        {
            return false;
        }
        let bits = |m: TextMetrics| {
            (
                m.width.to_bits(),
                m.height.to_bits(),
                m.first_baseline.map(f32::to_bits),
                m.pending,
            )
        };
        paragraph(
            (arena, slot),
            measurer,
            &mut Vec::new(),
            &mut None,
            (held.width, held.height),
            &[],
            (0.0, 0.0),
        )
        .is_some_and(|metrics| bits(held.metrics) == bits(metrics))
    }

    /// A height-auto query publishes nothing, including pending flags.
    pub(crate) fn restore_text_pending(&mut self) {
        for (node, pending) in self.pending_text_changes.drain() {
            if let Some(context) = self.taffy.get_node_context_mut(node) {
                context.pending = pending;
            }
        }
    }

    pub(crate) fn text_pending(&self, arena: &NodeArena, slot: u32) -> bool {
        arena
            .taffy(slot)
            .into_iter()
            .chain(self.alert_prefixes.get(&slot).copied())
            .any(|node| self.taffy.get_node_context(node).is_some_and(|c| c.pending))
    }
}

/// The ordinary measurement path shared by the solver and the equality proof.
#[inline(never)]
pub(super) fn paragraph<'a>(
    (arena, slot): (&'a NodeArena, u32),
    measurer: &mut dyn TextMeasurer,
    runs: &mut Vec<TextRun<'a>>,
    runs_slot: &mut Option<u32>,
    (width, height): (AxisOffer, AxisOffer),
    flow: &[crate::textflow::FlowShape],
    (left, top): (f32, f32),
) -> Option<TextMetrics> {
    let stamp = arena.paragraph_stamp(slot);
    let flow = if matches!(width, AxisOffer::Definite(_)) {
        flow
    } else {
        &[]
    };
    if let Some(metrics) = stamp
        .as_ref()
        .filter(|_| flow.is_empty())
        .and_then(|stamp| measurer.measure_known(stamp, width, height))
    {
        return Some(metrics);
    }
    if *runs_slot != Some(slot) {
        runs.clear();
        arena.text_runs(slot, runs);
        *runs_slot = Some(slot);
    }
    if runs.is_empty() {
        return None;
    }
    // Flow shapes settle in border-box coordinates. The host measures in content space.
    let shapes: Vec<_> = flow.iter().map(|s| s.translate(-left, -top)).collect();
    let request = fit::request(arena, slot, runs, &shapes, width, height);
    Some(fields::text(
        arena,
        slot,
        measurer,
        stamp.as_ref(),
        &request,
    ))
}
