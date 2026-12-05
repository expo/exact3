//! Logical text and key lookups over virtualized lists. LLP 1010 §6.
use super::*;

/// The host's paragraph and `user-select: auto` rules for logical copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListTextPolicy {
    /// DOM paragraphs, with the host stylesheet's unselectable control labels.
    Web,
    /// AppKit labels/chrome are unselectable; native titles have no paragraph.
    MacOS,
}

/// A text position that survives retirement of a list row's native views.
#[derive(Debug, Clone, Copy)]
pub struct ListTextPosition<'a> {
    /// The opaque key published on the row wrapper.
    pub key: &'a str,
    /// Zero-based paragraph within the row.
    pub paragraph: usize,
    /// UTF-16 offset within that paragraph, as on the DOM and Apple text APIs.
    pub offset: usize,
}

impl<D: DataSource> Runner<D> {
    /// Nearest unmounted row snap area in a collection, along its axis, using
    /// its measured sizes or current estimates. At most 64 local rows are
    /// evaluated; no row is mounted. `geometry`: the snapport start's
    /// projected rest, the snapport's length, the least and greatest rests,
    /// and the distance of the nearest mounted target (infinity when there is
    /// none), which bounds the search.
    pub fn collection_snap(&self, view: ViewId, geometry: [f64; 5]) -> Option<f64> {
        let [proposed, port, minimum, maximum, distance] = geometry;
        if ![proposed, port, minimum, maximum]
            .into_iter()
            .all(f64::is_finite)
            || port <= 0.0
            || maximum < minimum
            || distance.is_nan()
            || distance <= 0.0
        {
            return None;
        }
        let mut ids = Ids::default();
        let mut u = Update::new(self.env(&[], &[]), &self.sites, &mut ids);
        u.fonts = Some(self.fonts.clone());
        self.tree
            .as_ref()?
            .collection_snap(&mut u, &self.kernel, view, geometry)
            .ok()
            .flatten()
    }

    /// The positions each unmounted row root with a snap alignment along a
    /// collection's axis rests at, first to last, in
    /// [`Runner::collection_snap`]'s coordinates: of the rows `window` covers,
    /// at most `cap` up to and including the one at `around` and `cap` after
    /// it. `snapport`: its length and the least and greatest positions of its
    /// start. No row is mounted.
    pub fn collection_snap_areas(
        &self,
        view: ViewId,
        (around, window, cap): (f64, [f64; 2], usize),
        snapport: [f64; 3],
    ) -> Vec<(f64, f64, bool)> {
        let [port, minimum, maximum] = snapport;
        if ![around, window[0], window[1], port, minimum, maximum]
            .into_iter()
            .all(f64::is_finite)
            || port <= 0.0
            || maximum < minimum
        {
            return Vec::new();
        }
        let mut ids = Ids::default();
        let mut u = Update::new(self.env(&[], &[]), &self.sites, &mut ids);
        u.fonts = Some(self.fonts.clone());
        self.tree
            .as_ref()
            .and_then(|tree| {
                tree.collection_snap_areas(
                    &mut u,
                    &self.kernel,
                    view,
                    (around, window, cap),
                    snapport,
                )
                .ok()
            })
            .unwrap_or_default()
    }

    /// The first position past `release` toward `rest` an unmounted row
    /// root with `scroll-snap-stop: always` holds a snap at, in
    /// [`Runner::collection_snap`]'s coordinates; `snapport`: its length and
    /// the least and greatest positions of its start. At most 256 rows past
    /// the release are read; no row is mounted.
    pub fn collection_snap_stop(
        &self,
        view: ViewId,
        [release, rest]: [f64; 2],
        snapport: [f64; 3],
    ) -> Option<f64> {
        let [port, minimum, maximum] = snapport;
        if ![release, rest, port, minimum, maximum]
            .into_iter()
            .all(f64::is_finite)
            || port <= 0.0
            || maximum < minimum
        {
            return None;
        }
        let mut ids = Ids::default();
        let mut u = Update::new(self.env(&[], &[]), &self.sites, &mut ids);
        u.fonts = Some(self.fonts.clone());
        self.tree
            .as_ref()?
            .collection_snap_stop(
                &mut u,
                &self.kernel,
                view,
                [release, rest, port, minimum, maximum],
            )
            .ok()
            .flatten()
    }

    /// Resolve an opaque row key without materializing that row.
    pub fn list_index(&self, view: ViewId, key: &str) -> Option<usize> {
        self.tree.as_ref()?.list_index(view, key)
    }

    /// Copy all logical text, or the range between two stable endpoints.
    /// At most one unmounted row is realized at a time; its operations are
    /// never committed. No data query, clock advance, or native view is created.
    pub fn list_text(
        &self,
        view: ViewId,
        range: Option<(ListTextPosition<'_>, ListTextPosition<'_>)>,
        policy: ListTextPolicy,
    ) -> Result<String, RunnerError> {
        let mut ids = Ids::default();
        let mut u = Update::new(self.env(&[], &[]), &self.sites, &mut ids);
        u.fonts = Some(self.fonts.clone());
        Ok(self
            .tree
            .as_ref()
            .expect("booted")
            .list_text(&mut u, view, range, policy)?)
    }
    /// Re-evaluate every site and apply one batch. A failure refuses the
    /// commit; the turn record puts the tree back.
    pub(super) fn update(&mut self) -> Result<CommitReceipt, RunnerError> {
        let requests = std::mem::take(&mut self.into_view);
        if requests.is_empty() {
            return self.update_tree(true, |tree, u| tree.update(u));
        }
        let prior_batch = self.batch;
        self.dispatch_seek(&requests, true).inspect_err(|_| {
            // A finished document has already applied these requests.
            if self.batch == prior_batch {
                self.into_view = requests;
            }
        })
    }

    /// Update and apply; outside a commit, as its own transaction.
    pub(super) fn update_tree(
        &mut self,
        settled: bool,
        update: impl FnOnce(&mut Tree, &mut Update<'_>) -> Result<(), crate::instance::InstanceError>,
    ) -> Result<CommitReceipt, RunnerError> {
        if self.turn.is_some() {
            return self.update_tree_in(settled, update);
        }
        let prior_batch = self.batch;
        self.turn = Some(self.open_turn());
        let result = self.update_tree_in(settled, update);
        let turn = self.turn.take().expect("opened");
        self.end_turn(turn, result.is_ok() || self.batch != prior_batch);
        result
    }

    fn update_tree_in(
        &mut self,
        settled: bool,
        update: impl FnOnce(&mut Tree, &mut Update<'_>) -> Result<(), crate::instance::InstanceError>,
    ) -> Result<CommitReceipt, RunnerError> {
        let prior_batch = self.batch;
        let saved_deferred = self.deferred_edges.clone();
        let saved_held = self.held_edges.clone();
        let saved_shown = self.shown.clone();
        let saved_renewed = self.renewed.clone();
        let saved_notes = self.notes.clone();
        let saved_last_work = self.tree.as_ref().map(|t| t.last_work);
        let result = (|| {
            let (ops, surfaces, _) = self.update_ops(settled, update)?;
            // Only a lists entry holds an edge, and its commit is the entry's.
            if let Some(entry) = self
                .list_feedback
                .filter(|_| settled && !self.held_edges.is_empty())
            {
                return (entry.held)(self, ops, surfaces);
            }
            let receipt = self.apply(ops)?;
            self.publish_surfaces(surfaces);
            Ok(receipt)
        })();
        if result.is_err() && self.batch == prior_batch {
            self.deferred_edges = saved_deferred;
            self.held_edges = saved_held;
            self.shown = saved_shown;
            self.renewed = saved_renewed;
            self.notes = saved_notes;
            if let (Some(tree), Some(last_work)) = (self.tree.as_mut(), saved_last_work) {
                tree.last_work = last_work;
            }
        }
        result
    }

    /// Apply a settled batch when covered-route edges are waiting to wake.
    /// Uses a staged document commit so a refusal while waking held edges rolls
    /// back the kernel, live times, and side channels before any receipt is published.
    pub(super) fn apply_with_held_edges(
        &mut self,
        mut ops: Vec<exact_kernel::Op>,
        surfaces: Vec<crate::instance::SurfaceUpdate>,
    ) -> Result<CommitReceipt, RunnerError> {
        let _roles = self.bind_roles();
        let mut pairs = Vec::new();
        self.take_pairs(&mut pairs);
        let saved_reorder = self.reorder_ops.clone();
        let saved_reorder_owner = self.reorder_owner;
        let saved_reorder_session = self.reorder_session.clone();
        let saved_shown = self.shown.clone();
        let (mut prefix, _queued) = self.take_reorder_ops();
        if !prefix.is_empty() {
            prefix.append(&mut ops);
            ops = prefix;
        }
        let change = match self.router_change() {
            Ok(change) => change,
            Err(error) => {
                self.restore_reorder_ops(saved_reorder);
                return Err(error);
            }
        };
        #[cfg(exact_native)]
        if let Err(error) = self.check_dialog_commands(&ops, false) {
            self.restore_reorder_ops(saved_reorder);
            return Err(error);
        }
        let mut live_undos = vec![self.prepare_live_times(&mut ops)];
        let mut axes = self.prepare_text_axes(&ops);
        let next_batch = self.batch + 1;
        let (language, direction) = self.document_facts();
        let abort = |runner: &mut Self,
                     undos: Vec<super::live_time::LiveUndo>,
                     reorder: Vec<exact_kernel::Op>,
                     shown: crate::instance::collection::shown::RowsShown| {
            runner.abort_staged();
            for undo in undos.into_iter().rev() {
                undo.restore(&mut runner.live_times);
            }
            runner.notes.clear();
            runner.restore_reorder_ops(reorder);
            runner.reorder_owner = saved_reorder_owner;
            runner.reorder_session = saved_reorder_session.clone();
            runner.shown = shown;
        };
        #[cfg(test)]
        if let Err(error) = self.refusal_checkpoint("apply") {
            abort(self, live_undos, saved_reorder, saved_shown);
            return Err(error);
        }
        if let Err(error) =
            self.kernel
                .begin_document_commit(0, next_batch, &ops, Some((&language, direction)))
        {
            abort(self, live_undos, saved_reorder, saved_shown);
            return Err(error.into());
        }
        let stage = self.cleanup_stage();
        let mut cleanup = match self.reconcile_reorder() {
            Ok(cleanup) => cleanup,
            Err(error) => {
                abort(self, live_undos, saved_reorder, saved_shown);
                return Err(error);
            }
        };
        if !cleanup.is_empty() {
            live_undos.push(self.prepare_live_times(&mut cleanup));
            let created = ops
                .iter()
                .filter_map(|op| match op {
                    exact_kernel::Op::CreateView { id, .. } => Some(*id),
                    _ => None,
                })
                .collect();
            axes = super::text_axes::AxesBefore::join(
                axes,
                self.prepare_text_axes(&cleanup),
                &created,
            );
            if let Err(error) = self.stage_cleanup(stage, &cleanup) {
                abort(self, live_undos, saved_reorder, saved_shown);
                return Err(error.into());
            }
            ops.extend(cleanup);
        }
        if let Err(error) = self.release_held_edges() {
            abort(self, live_undos, saved_reorder, saved_shown);
            return Err(error);
        }
        if let Err(error) = self.check_tree(self.tree_check_for(&ops), &[], &ops) {
            abort(self, live_undos, saved_reorder, saved_shown);
            return Err(error);
        }
        let mut receipt = match self.kernel.finish_document_commit() {
            Ok(receipt) => receipt,
            Err(error) => {
                abort(self, live_undos, saved_reorder, saved_shown);
                return Err(error.into());
            }
        };
        self.record_pairs(pairs);
        self.batch = next_batch;
        let shown = std::mem::take(&mut self.shown);
        let renewed = self.settle_shown(shown, &mut receipt);
        self.tally(&ops, &receipt.touched);
        for note in std::mem::take(&mut self.notes) {
            self.log(note);
        }
        let arena = self.kernel.arena();
        receipt.renewed = renewed
            .into_iter()
            .filter_map(|view| arena.key_of(view))
            .collect();
        if !self.kernel.is_detached() && self.ids.remembered() > 2 * self.kernel.live_count() + 256
        {
            let kernel = &self.kernel;
            self.ids.retain(|view| kernel.node(view).is_some());
        }
        self.commit_router(change);
        self.retire_holds();
        self.publish_surfaces(surfaces);
        self.settle_axes_tail(axes, receipt)
    }
    /// Evaluate one phase without publishing it. Ordinary settlement runs once;
    /// a request phase only realizes the requested windows.
    pub(super) fn update_ops(
        &mut self,
        settled: bool,
        update: impl FnOnce(&mut Tree, &mut Update<'_>) -> Result<(), crate::instance::InstanceError>,
    ) -> Result<UpdateOps, RunnerError> {
        let mut tree = self.tree.take().expect("booted");
        let mut ids = std::mem::take(&mut self.ids);
        let rows = std::mem::take(&mut self.row_writes);
        let mut turn = self.turn.take();
        if let Some(turn) = turn.as_mut() {
            ids.mark(turn);
        }
        let (turn, result) = {
            let cell_margins = |view| super::collection::cell_margins(&self.kernel, view);
            let scroll_margin = |view| super::collection::scroll_margin(&self.kernel, view);
            let scroll_padding = |view| super::collection::scroll_padding(&self.kernel, view);
            let mut u = Update::new(self.env(&[], &[]), &self.sites, &mut ids);
            u.fonts = Some(self.fonts.clone());
            u.bootstrap_extent = self
                .reuse
                .rebinds()
                .then_some([self.viewport.height, self.viewport.width]);
            u.scroll_padding = Some(&scroll_padding);
            u.scroll_margin = Some(&scroll_margin);
            if self.kernel.arena().env().cell_spaces {
                u.cell_margins = Some(&cell_margins);
            }
            u.full = self.full;
            u.discard = self.kernel.is_detached();
            u.rows = rows;
            u.reuse = self.reuse;
            #[cfg(test)]
            {
                u.refusal_fault = self.refusal_fault.clone();
            }
            u.turn = turn;
            let result = update(&mut tree, &mut u);
            let turn = u.turn.take();
            (
                turn,
                result.map(|_| (u.ops, u.surfaces, u.notes, u.renewed, u.shown, u.work)),
            )
        };
        self.turn = turn;
        self.ids = ids;
        self.tree = Some(tree);
        self.finish_update_ops(settled, result)
    }

    // The instance evaluation has several callers with distinct update
    // closures. They all hand their records to the same settlement path.
    #[inline(never)]
    fn finish_update_ops(
        &mut self,
        settled: bool,
        result: Result<EvaluatedUpdate, crate::instance::InstanceError>,
    ) -> Result<UpdateOps, RunnerError> {
        let (ops, surfaces, work) = match result {
            Ok((ops, surfaces, notes, renewed, shown, work)) => {
                self.notes = notes;
                self.renewed = renewed;
                self.shown.extend(shown);
                if settled {
                    let tree = self.tree.as_mut().expect("booted");
                    tree.last_work.rows_scanned += self.lookup_rows.take();
                    tree.last_work.derives_evaluated = self.derives_evaluated;
                    tree.last_work.store_bytes_copied =
                        self.store.copied_bytes() - self.copied_at_checkpoint;
                }
                (ops, surfaces, work)
            }
            Err(e) => {
                return Err(e.into());
            }
        };
        // Only ordinary settlement wakes deferred collection edges; geometry-only
        // feedback must not replenish this work.
        if settled {
            self.wake_deferred_edges()?;
        }
        Ok((ops, surfaces, work))
    }
}

type UpdateOps = (
    Vec<exact_kernel::Op>,
    Vec<crate::SurfaceUpdate>,
    crate::instance::InstanceWork,
);

type EvaluatedUpdate = (
    Vec<exact_kernel::Op>,
    Vec<crate::SurfaceUpdate>,
    Vec<String>,
    Vec<ViewId>,
    crate::instance::collection::shown::RowsShown,
    crate::instance::InstanceWork,
);
