//! Root revalidation and delta emission (`flush_at`) for `CoreLayoutDriver` (split from `lib.rs`
//! to stay under the 1,500-line source cap).
use super::*;

impl CoreLayoutDriver {
    pub async fn flush_at(
        &mut self,
        text: &TextSource,
        emit: &mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
        slices: &LayoutCheckpoints,
    ) -> Result<DriverStats, CoreFault> {
        unmounted!(self, "flush");
        self.poll_releases();
        self.refresh_queries(slices).await?;
        self.refresh_tables()?;
        *self.measurer.borrow_mut() = text.clone();
        self.flush_dirty_buttons();
        self.summarize_measured_text(slices).await?;
        self.asked.set(0);
        let mut root_specs = Vec::with_capacity(self.roots.len());
        for &slot in &self.roots {
            slices.charge().await;
            let Some(meta) = self.nodes.find(&slot_key(slot)) else {
                continue;
            };
            let Some(viewport) = meta.viewport() else {
                continue;
            };
            let space = meta.root_space().unwrap_or_default();
            let w = LayoutUnit::from_raw(space.width);
            let h = LayoutUnit::from_raw(space.height);
            let cs = ConstraintSpace {
                available: [Available::Definite(w), Available::Definite(h)],
                percent_basis: [Some(w), Some(h)],
                writing: self.job.tree().style(viewport).writing,
                env: self.inline_env_revision(),
                ..Default::default()
            };
            root_specs.push((viewport, cs, Solver::Block));
        }
        let mut dirty_emit: Vec<SlotId> = core::mem::take(&mut self.releafed);
        let mut dirty_seen = FlushMarks(NodeMarks::default(), self.job.arena().clone());
        let mut stats = DriverStats::default();
        let mut remaining = 8;
        let mut released = BTreeMap::new();
        loop {
            let mut res = self
                .job
                .txn_revalidate_roots(&root_specs, slices)
                .await
                .map_err(refused)?;
            let receipts = Receipts(core::mem::take(&mut res.receipts), self.job.arena().clone());

            for index in 0..dirty_emit.len() {
                if index % 32 == 0 {
                    slices.charge().await;
                }
                let slot = dirty_emit[index];
                dirty_seen.0.insert(slot_key(slot));
                let first = self
                    .nodes
                    .get(&slot_key(slot))
                    .and_then(|meta| meta.measured.as_ref());
                if let Some(first) = first.map(|leaf| leaf.first_line.get()) {
                    if self.nodes.find(&slot_key(slot)).unwrap().first_baseline != first {
                        self.save_meta(slot);
                        self.nodes.find_mut(&slot_key(slot)).unwrap().first_baseline = first;
                    }
                }
            }
            let mut any_moved = false;
            let removals = receipts.0.iter().flat_map(|(_, _, receipt)| &receipt.ops);
            let removals = removals.map(|op| match *op {
                ReceiptOp::Remove { key } => Some(key),
                _ => None,
            });
            for (i, key) in res
                .retired
                .iter()
                .copied()
                .map(Some)
                .chain(removals)
                .enumerate()
            {
                if i % 32 == 0 {
                    slices.charge().await;
                }
                let Some(key) = key else { continue };
                let Some(slot) = self.scene_slot(key) else {
                    continue;
                };
                self.save_meta(slot);
                if let Some(meta) = self.nodes.find_mut(&slot_key(slot)) {
                    meta.participates = false;
                    meta.size = LayoutSize::default();
                    meta.placed_offset = LayoutPoint::default();
                    meta.placed_parent = None;
                    meta.baseline = LayoutUnit::ZERO;
                    meta.interior = None;
                }
                self.clear_inline_lines(slot);
                self.set_abs(slot, false);
                if dirty_seen.0.insert(slot_key(slot)) {
                    dirty_emit.push(slot);
                }
            }
            for (receipt_root, is_layout_root, receipt) in &receipts.0 {
                let (receipt_root, is_layout_root) = (*receipt_root, *is_layout_root);
                for (i, op) in receipt.ops.iter().enumerate() {
                    if i % 32 == 0 {
                        slices.charge().await;
                    }
                    let (slot, moved) = self.apply_geometry_op(op, receipt_root, is_layout_root);
                    any_moved |= moved;
                    if let Some(slot) = slot {
                        if dirty_seen.0.insert(slot_key(slot)) {
                            dirty_emit.push(slot);
                        }
                    }
                }
            }
            if any_moved {
                for (i, &slot) in self.abs_nodes.iter().enumerate() {
                    if i % 32 == 0 {
                        slices.charge().await;
                    }
                    if dirty_seen.0.insert(slot_key(slot)) {
                        dirty_emit.push(slot);
                    }
                }
            }

            stats.solver_work += u64::from(res.spent);
            stats.nodes_revalidated += u64::from(res.nodes_revalidated);
            stats.full_roots += u64::from(res.full_roots);
            stats.short_circuits += u64::from(res.short_circuits);
            stats.child_questions += u64::from(res.child_questions);
            #[cfg(debug_assertions)]
            {
                stats.measured_leaf_questions += u64::from(res.measured_leaf_questions);
            }
            if !self
                .refresh_observations(slices, &mut dirty_emit, &mut released)
                .await?
            {
                break;
            }
            // A self-moving inset can oscillate. Refuse the entire turn before emitting any frames.
            remaining -= 1;
            if remaining == 0 {
                return Err(CoreFault::InvalidPlan);
            }
        }
        for (i, slot) in dirty_emit.into_iter().enumerate() {
            if i % 32 == 0 {
                slices.charge().await;
            }
            let offset = self.placed_box_offset(slot);
            let Some(meta) = self.nodes.find(&slot_key(slot)) else {
                continue;
            };
            let delta = if meta.participates {
                LayoutDelta {
                    id: slot,
                    rect: Rect {
                        x: offset.x.raw(),
                        y: offset.y.raw(),
                        width: meta.size.width.raw(),
                        height: meta.size.height.raw(),
                    },
                    baseline: meta.baseline.raw().clamp(0, meta.size.height.raw()),
                    first_line: meta.first_baseline,
                    participates: true,
                    interior: meta.interior.as_deref().copied(),
                }
            } else {
                LayoutDelta {
                    id: slot,
                    rect: Rect::default(),
                    baseline: 0,
                    first_line: 0,
                    participates: false,
                    interior: None,
                }
            };
            if meta.last_delta != Some(delta) {
                self.save_meta(slot);
                self.nodes.find_mut(&slot_key(slot)).unwrap().last_delta = Some(delta);
                emit(delta)?;
            }
        }
        stats.host_measurements = self.asked.get();
        Ok(stats)
    }
}
