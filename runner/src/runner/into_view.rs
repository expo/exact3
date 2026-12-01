//! `scrollIntoView` (LLP 1070.000): the command an action states, and the
//! agent's `tap … into`, both run here, never by a host.
use super::{text_axes::AxesBefore, *};
use crate::instance::collection::{Align, IntoView, IntoViewStatus};

pub(super) const MISSING_SEEK: &str = "missing links: seek; supply the list seek capability link";

impl IntoView {
    pub(super) fn is_list_command(name: &str, arity: usize) -> bool {
        name == "scrollIntoView" && arity == 7
    }

    pub(crate) fn queue_command(requests: &mut Vec<Self>, args: &[Value]) -> Result<(), String> {
        requests.push(Self::from_command(args)?);
        Ok(())
    }

    /// The command's arguments as the compiler orders them: the list's id,
    /// the key, then `block`, `inline`, `behavior`, `row` and `offset`, each `none`
    /// where the author left the default.
    pub(super) fn from_command(args: &[Value]) -> Result<IntoView, String> {
        let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);
        let align = |v: Option<&Value>, default| match text(v) {
            None => Ok(default),
            Some(name) => Align::parse(&name).ok_or(format!("no alignment {name}")),
        };
        let list = text(args.first()).ok_or("the list is named by its id")?;
        let key = args.get(1).cloned().ok_or("a key")?;
        let offset = match args.get(6) {
            None | Some(Value::Option(None) | Value::Unit) => None,
            Some(Value::Number(n)) if n.is_finite() => Some(*n),
            _ => return Err("offset must be a finite number of CSS pixels".into()),
        };
        Ok(IntoView {
            list,
            key,
            offset,
            block: align(args.get(2), Align::Start)?,
            inline: align(args.get(3), Align::Nearest)?,
            row: args
                .get(5)
                .filter(|v| !matches!(v, Value::Option(None) | Value::Unit))
                .cloned(),
            view: None,
            smooth: text(args.get(4)).as_deref() == Some("smooth"),
        })
    }
}

impl<D: DataSource> Runner<D> {
    /// Materialize a logical row for a host's keyboard focus traversal, using
    /// the same nearest alignment as `scrollIntoView`. The host can inspect
    /// the mounted row, focus a descendant, then send its measurement/pin
    /// feedback. No unmounted records or keys cross the host seam.
    /// `None` means that the list or row no longer exists.
    pub fn reveal_collection_index(
        &mut self,
        view: ViewId,
        index: usize,
    ) -> Result<Option<CommitReceipt>, RunnerError> {
        let Some(lists) = self.links.lists else {
            return Ok(None);
        };
        let mut found = false;
        let receipt = self.update_tree(false, |tree, u| {
            found = (lists.reveal_index)(tree, u, view, index)?;
            Ok(())
        })?;
        Ok(found.then_some(receipt))
    }

    /// Bring a virtualized list's row into view by key, as the agent's `tap
    /// <list> into <key>` asks (LLP 1070.000 §5): the same request an
    /// action's command makes, committed now. Its outcome is in `state`.
    pub fn scroll_into_view(&mut self, request: IntoView) -> Result<CommitReceipt, RunnerError> {
        let Some(_) = self.links.lists else {
            let why = "this artifact doesn't link lists".to_string();
            self.record_into_view(&request, Some(IntoViewStatus::Refused(why)));
            return Ok(CommitReceipt::default());
        };
        self.dispatch_seek(&[request], false)
    }

    /// A refusal is journaled and kept for `state` (a request that started
    /// is its list's to report).
    pub(super) fn record_into_view(&mut self, request: &IntoView, status: Option<IntoViewStatus>) {
        if let Some(IntoViewStatus::Refused(why)) = status {
            self.record_refusal(&request.list, why);
        }
    }
    pub(super) fn record_refusal(&mut self, list: &str, why: String) {
        self.log(format!("scrollIntoView {list} refused: {why}"));
        let mut entry = String::from("{\"list\":");
        crate::agent::quote(list, &mut entry);
        entry.push_str(",\"status\":");
        IntoViewStatus::Refused(why).json(&mut entry);
        entry.push('}');
        self.into_view_refused.push_back(entry);
        if self.into_view_refused.len() > 8 {
            self.into_view_refused.pop_front();
        }
    }

    /// The agent's `tap <list> into <key>` (LLP 1070.000 §5): the mounted
    /// list by its view, the key as text, alignments by CSS's names. A product
    /// selected without the seek link refuses it by name; a host that drives
    /// any plan selects every link.
    pub fn scroll_into_view_at(
        &mut self,
        view: ViewId,
        key: &str,
        block: &str,
        inline: &str,
    ) -> Result<CommitReceipt, RunnerError> {
        let bad = |name: &str| {
            RunnerError::Instance(crate::instance::InstanceError::Collection(format!(
                "no alignment {name}: start, center, end or nearest"
            )))
        };
        let request = IntoView {
            list: format!("#{view}"),
            key: Value::str(key),
            block: Align::parse(block).ok_or_else(|| bad(block))?,
            inline: Align::parse(inline).ok_or_else(|| bad(inline))?,
            row: None,
            view: Some(view),
            smooth: false,
            offset: None,
        };
        self.scroll_into_view(request)
    }

    /// What the platform covers of list `view`'s port at its start and end:
    /// UIKit's bars over a list drawn under them, which its host reports as
    /// padding (LLP 1130 D3). A row aligned by `scrollIntoView` or a focus
    /// lands clear of it, as UIKit's `scrollToItem(at:at:animated:)` does.
    /// Nothing moves now. Whether `view` is a mounted list.
    pub fn set_list_covered(&mut self, view: ViewId, covered: [f64; 2]) -> bool {
        match (self.links.lists, self.tree.as_mut()) {
            (Some(lists), Some(tree)) => (lists.covered)(tree, view, covered),
            _ => false,
        }
    }

    /// `state.scrollIntoView`: each list's latest request, then refusals.
    pub fn into_view_json(&self) -> String {
        let seek = self.links.lists.and_then(|lists| lists.seek.as_ref());
        let mut out = match (seek, &self.tree) {
            (Some(seek), Some(tree)) => (seek.json)(tree),
            _ => "[]".to_string(),
        };
        out.pop();
        for entry in &self.into_view_refused {
            if out.len() > 1 {
                out.push(',');
            }
            out.push_str(entry);
        }
        out.push(']');
        out
    }
}

#[doc(hidden)]
pub type SeekDriver<D> =
    fn(&mut Runner<D>, &[IntoView], bool) -> Result<CommitReceipt, RunnerError>;

impl<D: DataSource> Runner<D> {
    #[doc(hidden)]
    pub const fn seek_driver() -> SeekDriver<D> {
        Self::drive_seek
    }

    pub(super) fn dispatch_seek(
        &mut self,
        requests: &[IntoView],
        settled: bool,
    ) -> Result<CommitReceipt, RunnerError> {
        let drive = self
            .seek
            .ok_or_else(|| crate::instance::InstanceError::Collection(MISSING_SEEK.into()))?;
        drive(self, requests, settled)
    }

    /// Compute styles between requested scrollers, but publish one logical
    /// commit. In particular, an outer seek can create the inner list whose
    /// scroll-padding the next step needs. Ordinary updates keep the one-phase
    /// path; only explicit requests pay for continuation state.
    #[cold]
    #[inline(never)]
    pub(super) fn drive_seek(
        &mut self,
        requests: &[IntoView],
        settled: bool,
    ) -> Result<CommitReceipt, RunnerError> {
        let local_turn = self.turn.is_none();
        if local_turn {
            self.turn = Some(self.open_turn());
        }
        let prior_batch = self.batch;
        let saved_reorder = self.reorder_ops.clone();
        let saved_reorder_owner = self.reorder_owner;
        let saved_reorder_session = self.reorder_session.clone();
        let saved_shown = self.shown.clone();
        let saved_renewed = self.renewed.clone();
        let saved_held = self.held_edges.clone();
        let saved_deferred = self.deferred_edges.clone();
        let saved_notes = self.notes.clone();
        let saved_last_work = self.tree.as_ref().map(|t| t.last_work);
        let mut live_undos = Vec::new();
        let result = self.apply_into_views(requests, settled, &mut live_undos);
        let committed = self.batch != prior_batch;
        if result.is_err() && !committed {
            self.abort_staged();
            for undo in live_undos.into_iter().rev() {
                undo.restore(&mut self.live_times);
            }
            self.restore_reorder_ops(saved_reorder);
            self.reorder_owner = saved_reorder_owner;
            self.reorder_session = saved_reorder_session;
            self.shown = saved_shown;
            self.renewed = saved_renewed;
            self.held_edges = saved_held;
            self.deferred_edges = saved_deferred;
            self.notes = saved_notes;
            if let (Some(tree), Some(last_work)) = (self.tree.as_mut(), saved_last_work) {
                tree.last_work = last_work;
            }
        }
        if local_turn {
            let turn = self.turn.take().expect("opened");
            self.end_turn(turn, result.is_ok() || committed);
        }
        result
    }

    fn apply_into_views(
        &mut self,
        requests: &[IntoView],
        settled: bool,
        live_undos: &mut Vec<super::live_time::LiveUndo>,
    ) -> Result<CommitReceipt, RunnerError> {
        let (mut ops, mut surfaces, _) =
            self.update_ops(
                settled,
                |tree, u| {
                    if settled {
                        tree.update(u)
                    } else {
                        Ok(())
                    }
                },
            )?;
        // The queued patches' colours stay kept until this commit marks them.
        let (mut prefix, _queued) = self.take_reorder_ops();
        if !prefix.is_empty() {
            prefix.append(&mut ops);
            ops = prefix;
        }
        let change = self.router_change()?;
        #[cfg(exact_native)]
        self.check_dialog_commands(&ops, true)?;
        // Prepare each phase's live text, progress and font rows as `apply` does.
        // A failed continuation leaves the document open with its earlier changes.
        // A receipt is published only after the last phase.
        live_undos.push(self.prepare_live_times(&mut ops));
        let mut axes = self.prepare_text_axes(&ops);
        let mut created = created_views(&ops);
        let batch = self.batch + 1;
        let (language, direction) = self.document_facts();
        self.kernel
            .begin_document_commit(0, batch, &ops, Some((&language, direction)))?;
        let mut effects = CommitReceipt::default();
        self.settle_into_view_phase(&mut effects);
        let mut notes = std::mem::take(&mut self.notes);
        let mut statuses = Vec::with_capacity(requests.len());
        if !settled {
            self.tree.as_mut().expect("booted").last_work = Default::default();
        }
        for request in requests {
            let mut step = Some(request.clone());
            let mut status = IntoViewStatus::Pending;
            // At most the outer and inner scroller of this request, in order.
            // This is a continuation of the command, not a convergence loop.
            while let Some(request) = step.take() {
                let (mut phase, writes, work) = self.update_ops(false, |tree, u| {
                    status = tree.scroll_into_view(u, &request, &mut step)?;
                    Ok(())
                })?;
                live_undos.push(self.prepare_live_times(&mut phase));
                axes = AxesBefore::join(axes, self.prepare_text_axes(&phase), &created);
                created.extend(created_views(&phase));
                self.kernel.continue_document_commit(&phase)?;
                self.settle_into_view_phase(&mut effects);
                notes.extend(std::mem::take(&mut self.notes));
                surfaces.extend(writes);
                ops.extend(phase);
                let total = &mut self.tree.as_mut().expect("booted").last_work;
                total.nodes_visited += work.nodes_visited;
                total.rows_keyed += work.rows_keyed;
                total.rows_reused += work.rows_reused;
                total.regions_skipped += work.regions_skipped;
                total.bindings_evaluated += work.bindings_evaluated;
                total.rows_scanned += work.rows_scanned;
                total.derives_evaluated += work.derives_evaluated;
                total.store_bytes_copied += work.store_bytes_copied;
                total.rows_rebound += work.rows_rebound;
            }
            statuses.push(status);
        }
        let mut cleanup = self.reconcile_reorder()?;
        if !cleanup.is_empty() {
            live_undos.push(self.prepare_live_times(&mut cleanup));
            axes = AxesBefore::join(axes, self.prepare_text_axes(&cleanup), &created);
            self.kernel.continue_document_commit(&cleanup)?;
            ops.extend(cleanup);
        }
        if settled && !self.held_edges.is_empty() {
            self.release_held_edges()?;
        }
        self.check_tree(self.tree_check_for(&ops), &[], &ops)?;
        let mut receipt = self.kernel.finish_document_commit()?;
        self.batch = batch;
        let arena = self.kernel.arena();
        let live_unique = |keys: Vec<exact_kernel::NodeKey>| {
            let mut slots: Vec<_> = keys
                .into_iter()
                .filter_map(|key| arena.resolve(key))
                .collect();
            // Each live slot has one generation. Its index orders the receipt.
            slots.sort_unstable();
            slots.dedup();
            slots.into_iter().map(|slot| arena.key(slot)).collect()
        };
        receipt.renewed = live_unique(effects.renewed);
        receipt.revealed = live_unique(effects.revealed);
        self.tally(&ops, &receipt.touched);
        for note in notes {
            self.log(note);
        }
        if !self.kernel.is_detached() && self.ids.remembered() > 2 * self.kernel.live_count() + 256
        {
            let kernel = &self.kernel;
            self.ids.retain(|view| kernel.node(view).is_some());
        }
        self.commit_router(change);
        self.retire_holds();
        self.publish_surfaces(surfaces);
        for (request, status) in requests.iter().zip(statuses) {
            self.record_into_view(request, Some(status));
        }
        self.settle_axes_tail(axes, receipt)
    }

    /// Apply awaiting/revealing in phase order: a row awaited by settlement
    /// and revealed by a seek must finish revealed. Only live generations are
    /// published when the logical commit finishes.
    fn settle_into_view_phase(&mut self, effects: &mut CommitReceipt) {
        let shown = std::mem::take(&mut self.shown);
        let renewed = self.settle_shown(shown, effects);
        effects.renewed.extend(
            renewed
                .into_iter()
                .filter_map(|view| self.kernel.arena().key_of(view)),
        );
    }
}

/// The views `ops` create.
fn created_views(ops: &[exact_kernel::Op]) -> std::collections::BTreeSet<ViewId> {
    (ops.iter())
        .filter_map(|op| match op {
            exact_kernel::Op::CreateView { id, .. } => Some(*id),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::collection::{CollectionFeedback, RowMeasurement};

    struct NoData;
    impl DataSource for NoData {
        fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
            Err(DataError::UnknownSource(source.into()))
        }
    }

    const LIST_SOURCE: &str = r#"component App
  action seek
    scrollIntoView("feed", 80)
  view
    list id="feed" virtualized=true height=60 estimated-item-height=20
      for j in range(100) key=j
        text `${j}`
"#;

    fn booted_list() -> (Runner<NoData>, ViewId) {
        let plan = contract::compile(LIST_SOURCE).expect("compile");
        let mut runner = Runner::boot(
            plan,
            NoData,
            Kernel::with_monospace(),
            Default::default(),
            "/",
        )
        .expect("boot");
        let list = runner.collections()[0].clone();
        let measurements = list
            .rows
            .iter()
            .map(|row| RowMeasurement {
                view: row.view,
                epoch: row.epoch,
                size: 20.0,
            })
            .collect();
        runner
            .collection_feedback(CollectionFeedback {
                view: list.view,
                revision: list.revision,
                scroll_sequence: 1,
                offset: 0.0,
                port_main: 60.0,
                port_cross: 200.0,
                cross: 200.0,
                padding: [0.0, 0.0],
                measurements,
                focus_view: None,
                interaction_view: None,
            })
            .expect("measure");
        (runner, list.view)
    }

    #[test]
    fn reveal_collection_index_refusal_rolls_back_and_retries() {
        for point in ["list_window", "create", "apply"] {
            let (mut runner, list_view) = booted_list();
            // Arm an active scrollIntoView target so reveal_collection_index must cancel it
            // and mutate the list before the fault fires.
            runner.act("seek", vec![]).expect("seek");
            let before_batch = runner.batch;
            let before_live = runner.kernel.live_count();
            let before_snap = runner.collection(list_view).expect("list");
            let before_into_view = runner.into_view_json();

            let fault = std::rc::Rc::new(std::cell::RefCell::new(crate::instance::RefusalFault {
                point,
                skip: 0,
                hits: 0,
                operations: Vec::new(),
            }));
            runner.refusal_fault = Some(fault.clone());

            let err = runner
                .reveal_collection_index(list_view, 40)
                .expect_err(point);
            assert!(format!("{err:?}").contains(point), "{point}: {err:?}");
            assert!(fault.borrow().hits >= 1, "{point} was not reached");

            assert_eq!(runner.batch, before_batch, "{point}: batch advanced");
            assert_eq!(
                runner.kernel.live_count(),
                before_live,
                "{point}: leaked views"
            );
            assert_eq!(
                runner.collection(list_view).expect("list"),
                before_snap,
                "{point}: collection state leaked after refusal"
            );
            assert_eq!(
                runner.into_view_json(),
                before_into_view,
                "{point}: into_view status leaked after refusal"
            );

            runner.refusal_fault = None;
            let receipt = runner
                .reveal_collection_index(list_view, 40)
                .expect("retry succeeds")
                .expect("index exists");
            assert_eq!(receipt.batch, before_batch + 1);
            let after = runner.collection(list_view).expect("list");
            assert!(
                after.rows.iter().any(|row| row.index == 40),
                "{point}: row 40 mounted on retry"
            );
        }
    }
}
