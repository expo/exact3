//! Collection-certified Arrange. No host clock, motion executor or data preview.
//! A list with a `reorderGroup` adds a target and a hold (`reorder_group.rs`,
//! LLP 1094); every call here keeps the source's token.
use super::reorder_group::Session;
use super::*;
use crate::instance::collection::{
    Collection, ReorderBinding, ReorderFrame, ReorderGeometry, ReorderPhase, ReorderProgress,
    ReorderStart, ReorderToken,
};
use exact_kernel::{Display, NodeKey, NodeType, Op, PropId};
use std::sync::atomic::{AtomicU64, Ordering};
static SERIAL: AtomicU64 = AtomicU64::new(1);

impl<D: DataSource> Runner<D> {
    /// Resolve a strict authored ancestor IDREF, then join only mounted collection
    /// rows. String key, current positive measurement and List handler are required.
    pub fn reorder_binding(&self, handle: NodeKey) -> Option<ReorderBinding> {
        let node = self.kernel.node_by_key(handle)?;
        let name = node.props.str(PropId::ReorderFor)?;
        if name.is_empty()
            || node.props.str(PropId::HeightDragFor).is_some()
            || node.props.str(PropId::TransformDragFor).is_some()
        {
            return None;
        }
        let mut at = node;
        let mut list = None;
        loop {
            if at.style.display == Display::None
                || at.props.bool(PropId::Disabled) == Some(true)
                || at.props.bool(PropId::Inert) == Some(true)
            {
                return None;
            }
            if at.key != handle && at.props.str(PropId::Id) == Some(name) {
                if list.is_some() {
                    return None;
                }
                list = Some(at.key);
            }
            if at.is_root {
                break;
            }
            at = self.kernel.node(at.parent?)?;
        }
        let list = self.kernel.node_by_key(list?)?;
        if list.node_type != NodeType::List
            || !self.handlers_of(list.id).contains(&EventKind::Reorderdrop)
        {
            return None;
        }
        let binding = self
            .links
            .lists?
            .mounted_collection(self.tree.as_ref()?, list.id)?
            .reorder_binding(&self.kernel, handle)?;
        let mut at = node;
        loop {
            if at.style.rotate != 0.0
                || at.style.scale != 1.0
                || (at.key != binding.wrapper
                    && (at.style.translate.x != 0.0
                        || at.style.translate.y != 0.0
                        || at.style.translate_percent.x != 0.0
                        || at.style.translate_percent.y != 0.0))
            {
                return None;
            }
            if at.is_root {
                break;
            }
            at = self.kernel.node(at.parent?)?;
        }
        Some(binding)
    }
    /// Latest accepted scroll facts. Hosts also certify their own viewport mapping.
    pub fn reorder_geometry(&self, list: NodeKey) -> Option<ReorderGeometry> {
        self.reorder_collection(list)?.reorder_geometry(list)
    }
    /// Admit one preview only after the host acquired the existing interaction pin.
    /// Refused identity/facts do not consume a serial or change any styles/pins.
    /// The session stays in its list, a grouped one too; a host that drags
    /// between lists begins with `begin_group_reorder` (LLP 1094 D4).
    pub fn begin_reorder(
        &mut self,
        binding: ReorderBinding,
        geometry: ReorderGeometry,
    ) -> Result<Option<ReorderStart>, RunnerError> {
        self.begin_session(binding, geometry, None, false)
    }
    pub(super) fn begin_session(
        &mut self,
        binding: ReorderBinding,
        geometry: ReorderGeometry,
        group: Option<String>,
        ghost: bool,
    ) -> Result<Option<ReorderStart>, RunnerError> {
        if self.reorder_owner.is_some()
            || self.reorder_binding(binding.handle) != Some(binding)
            || self.reorder_geometry(binding.list).as_ref() != Some(&geometry)
        {
            return Ok(None);
        }
        let serial = SERIAL
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .map_err(|_| reorder_error("reorder serial exhausted"))?;
        let token = ReorderToken {
            list: binding.list,
            serial,
        };
        let handle = self.kernel.node_by_key(binding.handle).unwrap().id;
        let grouped = group.is_some();
        self.in_reorder_txn(|r| {
            let (accepted, ops) = r.edit_reorder(binding.list, |c, u, _| {
                if !c.begin_preview(u, binding, token, handle)? {
                    return Ok(None);
                }
                let item = c.preview_item();
                if grouped {
                    c.set_grouped();
                    if ghost {
                        c.set_hidden(u, item.as_ref().map(|(ident, _)| ident.clone()))?;
                    }
                }
                Ok(item)
            })?;
            let Some(Some((item, key))) = accepted else {
                return Ok(None);
            };
            r.reorder_owner = Some(binding.list);
            r.reorder_session = Some(Box::new(Session {
                reconcile: Self::reconcile_active_reorder,
                needs_reconcile: Self::active_reorder_needs_reconcile,
                token,
                target: binding.list,
                group,
                phase: ReorderPhase::Active,
                ending: None,
                deadline_ms: None,
                item,
                key,
                before: None,
                place: None,
                ghost,
                touched: vec![binding.list],
                warned: false,
            }));
            let receipt = r.apply_reorder_ops(ops)?;
            Ok(Some(ReorderStart { token, receipt }))
        })
    }
    /// True only while the original source binding, pin and action capability live.
    pub fn has_reorder(&self, token: ReorderToken) -> bool {
        let Some(c) = self.reorder_collection(token.list) else {
            return false;
        };
        c.preview_active(token)
            && c.preview_binding()
                .is_some_and(|b| self.reorder_binding(b.handle) == Some(b))
    }
    /// Measured gap selection in unpreviewed content coordinates. No queries,
    /// all-key serialization or destination pin; stale precedes numeric validation.
    pub fn preview_reorder(
        &mut self,
        token: ReorderToken,
        geometry: ReorderGeometry,
        content_y: f64,
    ) -> Result<ReorderProgress, RunnerError> {
        if self.is_grouped(token) {
            return self.preview_reorder_into(token, token.list, geometry, content_y);
        }
        if !self.has_reorder(token) || self.reorder_geometry(token.list).as_ref() != Some(&geometry)
        {
            return Ok(ReorderProgress::Stale);
        }
        if !content_y.is_finite() || content_y.abs() > f32::MAX as f64 {
            return Err(reorder_error("invalid reorder coordinate"));
        }
        self.in_reorder_txn(|r| {
            let (accepted, ops) = r.edit_reorder(token.list, |c, u, _| {
                c.move_preview(u, geometry.clone(), content_y)
            })?;
            if accepted != Some(true) {
                return Ok(ReorderProgress::NeedsMeasurement);
            }
            Ok(ReorderProgress::Accepted {
                receipt: r.apply_reorder_ops(ops)?,
            })
        })
    }
    /// Consume terminal eligibility once and dispatch exact private keys while the
    /// source pin remains owned. Host rebase/end MUST precede `finish_reorder`.
    /// A grouped session's `geometry` is its target's; it drops there and
    /// may hold (`ReorderFrame::phase`, LLP 1094 D8).
    pub fn drop_reorder(
        &mut self,
        token: ReorderToken,
        geometry: ReorderGeometry,
    ) -> Result<Option<CommitReceipt>, RunnerError> {
        self.arrived(|r| r.drop_reorder_now(token, geometry))
    }

    fn drop_reorder_now(
        &mut self,
        token: ReorderToken,
        geometry: ReorderGeometry,
    ) -> Result<Option<CommitReceipt>, RunnerError> {
        if self.is_grouped(token) {
            return self.drop_group(token, geometry);
        }
        if !self.has_reorder(token) || self.reorder_geometry(token.list).as_ref() != Some(&geometry)
        {
            return Ok(None);
        }
        let (event, ops) = self.in_reorder_txn(|r| {
            r.edit_reorder(token.list, |c, u, _| c.preview_drop(u, &geometry))
        })?;
        let Some(Some((item, before))) = event else {
            return Ok(None);
        };
        // Reset targets join the action's one instance commit. The descriptor is
        // already terminal, so reentry cannot dispatch twice or reacquire it.
        self.reorder_ops.extend(ops);
        let queued = &self.reorder_ops;
        self.reorder_kept = exact_kernel::style::wide::Keep::of(|m| {
            exact_kernel::style::wide::Colors::colors(&queued[..], m)
        });
        self.set_phase(token, ReorderPhase::Settling);
        let view = self.kernel.node_by_key(token.list).unwrap().id;
        let result = self.dispatch(view, Event::ReorderDrop { item, before });
        if result.is_err() {
            // Action validation/data refusal may precede apply. Do not leak its
            // queued style operations into a later unrelated user action.
            self.in_reorder_txn(|r| {
                r.edit_reorder(token.list, |c, _, _| {
                    c.settle_drop_anchors(Some(token));
                    Ok(())
                })?;
                let (ops, _kept) = r.take_reorder_ops();
                r.apply_reorder_ops(ops)?;
                Ok(())
            })?;
        } else {
            self.edit_reorder(token.list, |c, _, _| {
                c.settle_drop_anchors(None);
                Ok(())
            })?;
        }
        result.map(Some)
    }
    /// Enter the no-action terminal phase; retain the pin until host hold cleanup.
    /// A hold is past cancelling: its send is out (LLP 1094 D8).
    pub fn cancel_reorder(
        &mut self,
        token: ReorderToken,
    ) -> Result<Option<CommitReceipt>, RunnerError> {
        let Some(c) = self.reorder_collection(token.list) else {
            return Ok(None);
        };
        let active = c.preview_active(token);
        self.in_reorder_txn(|r| {
            r.edit_reorder(token.list, |c, _, _| {
                c.cancel_drop_anchor(token);
                Ok(())
            })?;
            if !active {
                return Ok(None);
            }
            if r.is_grouped(token) {
                let ops = r.end_session(None, false)?;
                return r.apply_reorder_ops(ops);
            }
            let (_, ops) = r.edit_reorder(token.list, |c, u, _| c.end_preview(u))?;
            r.set_phase(token, ReorderPhase::Cancelling);
            r.apply_reorder_ops(ops)
        })
    }
    /// Bounded live wrapper identities/targets for host before/after C0 rebasing.
    /// Current viewport presentation and mapping remain the host's responsibility.
    /// It says where the session stands, its target, and which mounted
    /// wrapper holds the dragged row now (LLP 1094 D4, D8).
    pub fn reorder_frame(&self, token: ReorderToken) -> Option<ReorderFrame> {
        let mut frame = self
            .reorder_collection(token.list)?
            .preview_frame(&self.kernel, token)?;
        let Some(s) = self.reorder_session.as_deref().filter(|s| s.token == token) else {
            return Some(frame);
        };
        frame.phase = s.phase;
        frame.ending = s.ending;
        frame.target = Some(s.target);
        let mut lists = vec![s.target, token.list];
        if let Some(group) = s.group.as_deref() {
            lists.extend(self.group_lists(group));
        }
        frame.row = lists.into_iter().find_map(|list| {
            self.reorder_collection(list)?
                .wrapper_of(&self.kernel, &s.item)
        });
        Some(frame)
    }
    /// Whether `token` is a live session on a grouped list.
    pub(super) fn is_grouped(&self, token: ReorderToken) -> bool {
        self.reorder_session
            .as_deref()
            .is_some_and(|s| s.token == token && s.group.is_some())
    }
    fn set_phase(&mut self, token: ReorderToken, phase: ReorderPhase) {
        if let Some(s) = self
            .reorder_session
            .as_deref_mut()
            .filter(|s| s.token == token)
        {
            s.phase = phase;
        }
    }
    /// Retire the terminal descriptor and only its still-owned interaction pin.
    /// Hosts may defer this through the source return spring; finish only when
    /// presentation no longer needs the pin, or before explicitly replacing it.
    /// A stale token cannot clear a successor; deletion needs no source to survive.
    pub fn finish_reorder(
        &mut self,
        token: ReorderToken,
    ) -> Result<Option<CommitReceipt>, RunnerError> {
        if self.reorder_owner != Some(token.list) {
            return Ok(None);
        }
        let Some(c) = self.reorder_collection(token.list) else {
            self.reorder_owner = None;
            return Ok(None);
        };
        if c.preview_token() != Some(token) {
            return Ok(None);
        }
        self.in_reorder_txn(|r| {
            let (finished, mut ops) = r.edit_reorder(token.list, |c, u, frames| {
                c.finish_preview(u, frames, token)
            })?;
            if finished != Some(true) {
                return Ok(None);
            }
            r.reorder_owner = None;
            // Every row a grouped session hid shows again, and any gap left
            // open closes (LLP 1094 D6).
            if let Some(s) = r.reorder_session.take() {
                for list in s.touched {
                    let (_, o) = r.edit_reorder(list, |c, u, _| {
                        c.close_incoming(u, false)?;
                        c.set_hidden(u, None)
                    })?;
                    ops.extend(o);
                }
            }
            r.apply(ops).map(Some)
        })
    }
    pub(super) fn in_reorder_txn<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, RunnerError>,
    ) -> Result<T, RunnerError> {
        let local_turn = self.turn.is_none();
        if local_turn {
            self.turn = Some(self.open_turn());
        }
        let prior_batch = self.batch;
        let saved_owner = self.reorder_owner;
        let saved_session = self.reorder_session.clone();
        let saved_ops = self.reorder_ops.clone();
        let saved_notes = self.notes.clone();
        let saved_renewed = self.renewed.clone();
        let saved_shown = self.shown.clone();
        let result = f(self);
        let committed = result.is_ok() || self.batch != prior_batch;
        if !committed {
            self.reorder_owner = saved_owner;
            self.reorder_session = saved_session;
            self.restore_reorder_ops(saved_ops);
            self.notes = saved_notes;
            self.renewed = saved_renewed;
            self.shown = saved_shown;
        }
        if local_turn {
            let turn = self.turn.take().expect("opened");
            self.end_turn(turn, committed);
        }
        result
    }
    pub(super) fn reorder_collection(&self, key: NodeKey) -> Option<&Collection> {
        let id = self.kernel.node_by_key(key)?.id;
        self.links
            .lists?
            .mounted_collection(self.tree.as_ref()?, id)
    }
    pub(super) fn edit_reorder<T>(
        &mut self,
        key: NodeKey,
        edit: impl FnMut(&mut Collection, &mut Update<'_>, &[Frame]) -> Result<T, InstanceError>,
    ) -> Result<(Option<T>, Vec<Op>), RunnerError> {
        let Some(id) = self.kernel.node_by_key(key).map(|n| n.id) else {
            return Ok((None, Vec::new()));
        };
        let mut tree = self.tree.take().expect("booted");
        let mut ids = std::mem::take(&mut self.ids);
        let mut turn = self.turn.take();
        if let Some(t) = turn.as_mut() {
            ids.mark(t);
        }
        let (turn, result) = {
            let mut u = Update::new(self.env(&[], &[]), &self.sites, &mut ids);
            u.fonts = Some(self.fonts.clone());
            u.reuse = self.reuse;
            #[cfg(test)]
            {
                u.refusal_fault = self.refusal_fault.clone();
            }
            u.turn = turn;
            let r = tree
                .edit_reorder(id, &mut u, edit)
                .map(|r| (r, u.ops, u.notes, u.renewed, u.shown));
            (u.turn.take(), r)
        };
        self.turn = turn;
        self.tree = Some(tree);
        self.ids = ids;
        let result = result.map(|(r, ops, notes, renewed, shown)| {
            self.notes.extend(notes);
            self.renewed.extend(renewed);
            self.shown.extend(shown);
            (r, ops)
        });
        result.map_err(Into::into)
    }
    /// The queued patches, taken to be applied, and the keep of their
    /// colours, for the caller to hold until its commit marks them.
    pub(super) fn take_reorder_ops(&mut self) -> (Vec<Op>, exact_kernel::style::wide::Keep) {
        (
            std::mem::take(&mut self.reorder_ops),
            std::mem::take(&mut self.reorder_kept),
        )
    }
    /// Restore queued reorder patches together with their wide-colour retention guard.
    pub(super) fn restore_reorder_ops(&mut self, ops: Vec<Op>) {
        self.reorder_ops = ops;
        self.reorder_kept = exact_kernel::style::wide::Keep::of(|m| {
            exact_kernel::style::wide::Colors::colors(&self.reorder_ops[..], m)
        });
    }
    pub(super) fn apply_reorder_ops(
        &mut self,
        ops: Vec<Op>,
    ) -> Result<Option<CommitReceipt>, RunnerError> {
        if ops.is_empty() {
            Ok(None)
        } else {
            self.apply(ops).map(Some)
        }
    }
    /// Whether `ops` (or an active hold/stale state) can make `reconcile_reorder`
    /// produce cleanup ops or clear the reorder session. Ordinary drag updates only
    /// touch row-wrapper styles outside the grip's ancestor geometry/visibility checks,
    /// so they stay on single-phase `apply_document` without staging or snapshotting.
    /// Reached through the session, as the cleanup is: with no session there is
    /// nothing to reconcile, and a plan with no reorder links neither.
    pub(super) fn reorder_needs_reconcile(&self, ops: &[Op]) -> bool {
        self.reorder_session
            .as_ref()
            .is_some_and(|session| (session.needs_reconcile)(self, ops))
    }

    fn active_reorder_needs_reconcile(&self, ops: &[Op]) -> bool {
        let Some(owner) = self.reorder_owner else {
            return false;
        };
        let Some(c) = self.reorder_collection(owner) else {
            return true;
        };
        let Some(token) = c.preview_token() else {
            return true;
        };
        if let Some(s) = self
            .reorder_session
            .as_deref()
            .filter(|s| s.group.is_some())
        {
            match s.phase {
                ReorderPhase::Holding => return true,
                ReorderPhase::Active => {
                    if s.target != token.list && self.reorder_collection(s.target).is_none() {
                        return true;
                    }
                }
                _ => return false,
            }
        } else if !c.preview_active(token) {
            return false;
        }
        if !self.has_reorder(token) {
            return true;
        }
        let Some(binding) = c.preview_binding() else {
            return true;
        };
        let Some(mut cur) = self.kernel.node_by_key(binding.handle) else {
            return true;
        };
        let wrapper_id = self.kernel.node_by_key(binding.wrapper).map(|n| n.id);
        let mut ancestors = Vec::new();
        loop {
            ancestors.push(cur.id);
            if cur.is_root {
                break;
            }
            let Some(parent) = cur.parent.and_then(|p| self.kernel.node(p)) else {
                break;
            };
            cur = parent;
        }
        let style_affects = |id: exact_kernel::ViewId, mask: exact_kernel::StyleMask| {
            if !ancestors.contains(&id) {
                return false;
            }
            if mask.has(exact_kernel::StyleId::Display)
                || mask.has(exact_kernel::StyleId::Rotate)
                || mask.has(exact_kernel::StyleId::Scale)
            {
                return true;
            }
            Some(id) != wrapper_id
                && (mask.has(exact_kernel::StyleId::Translate)
                    || mask.has(exact_kernel::StyleId::TranslatePercent))
        };
        ops.iter().any(|op| match op {
            Op::CreateView { .. }
            | Op::DestroyView { .. }
            | Op::SetChildren { .. }
            | Op::AttachRoot { .. } => true,
            Op::SetProp { prop, .. } | Op::ClearProp { prop, .. } => matches!(
                prop,
                PropId::Id
                    | PropId::ReorderFor
                    | PropId::ReorderGroup
                    | PropId::HeightDragFor
                    | PropId::TransformDragFor
                    | PropId::Disabled
                    | PropId::Inert
            ),
            Op::SetStyle { id, patch } => style_affects(*id, patch.mask),
            Op::ClearStyle { id, mask, .. } => style_affects(*id, *mask),
            Op::SetLooks { .. } => false,
        })
    }
    pub(super) fn reconcile_reorder(&mut self) -> Result<Vec<Op>, RunnerError> {
        let Some(reconcile) = self
            .reorder_session
            .as_ref()
            .map(|session| session.reconcile)
        else {
            return Ok(Vec::new());
        };
        reconcile(self)
    }

    fn reconcile_active_reorder(&mut self) -> Result<Vec<Op>, RunnerError> {
        let Some(owner) = self.reorder_owner else {
            return Ok(Vec::new());
        };
        let Some(c) = self.reorder_collection(owner) else {
            self.reorder_owner = None;
            self.reorder_session = None;
            return Ok(Vec::new());
        };
        let Some(token) = c.preview_token() else {
            self.reorder_owner = None;
            self.reorder_session = None;
            return Ok(Vec::new());
        };
        if self.is_grouped(token) {
            return self.reconcile_group();
        }
        if !c.preview_active(token) || self.has_reorder(token) {
            return Ok(Vec::new());
        }
        self.edit_reorder(owner, |c, u, _| c.end_preview(u))
            .map(|(_, ops)| ops)
    }
}
fn reorder_error(message: &str) -> RunnerError {
    InstanceError::Collection(message.into()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::collection::{CollectionFeedback, RowMeasurement};
    use exact_kernel::Kernel;

    struct ReorderData;
    impl DataSource for ReorderData {
        fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
            match name {
                "left" => Ok(Value::list(
                    ["x", "y", "z"].into_iter().map(Value::str).collect(),
                )),
                "right" => Ok(Value::list(
                    ["p", "q"].into_iter().map(Value::str).collect(),
                )),
                _ => Err(DataError::UnknownSource(name.into())),
            }
        }
    }

    fn arm_apply_fault(runner: &mut Runner<ReorderData>) {
        runner.refusal_fault = Some(std::rc::Rc::new(std::cell::RefCell::new(
            crate::instance::RefusalFault {
                point: "apply",
                skip: 0,
                hits: 0,
                operations: Vec::new(),
            },
        )));
    }

    #[test]
    fn reorder_apply_refusal_rolls_back_session_and_collection_for_retry() {
        let source = r#"component App
  state last = ""
  resource a = left() as shape string[]
  resource b = right() as shape string[]
  action on_drop(item: string, before: option<string>)
    last = item
  view
    column
      list id="src" testId="src" virtualized=true estimated-item-height=40 height=200 reorderGroup="g" reorderdrop=on_drop
        for item in a key=item
          column reorderFor="src" testId=`grip-${item}` height=40
            text item
      list id="dst" testId="dst" virtualized=true estimated-item-height=40 height=200 reorderGroup="g" reorderdrop=on_drop
        for item in b key=item
          column reorderFor="dst" testId=`grip-${item}` height=40
            text item
"#;
        let plan = contract::compile(source).expect("compile");
        let mut runner = Runner::boot(
            plan,
            ReorderData,
            Kernel::with_monospace(),
            Default::default(),
            "/",
        )
        .expect("boot");
        for pass in 0..3 {
            let grip_view = runner
                .kernel
                .find_first_by_test_id("grip-x")
                .and_then(|k| runner.kernel.node_by_key(k))
                .map(|n| n.id);
            let src_id = runner.collections()[0].view;
            for list in runner.collections() {
                let measurements = list
                    .rows
                    .iter()
                    .map(|row| RowMeasurement {
                        view: row.view,
                        epoch: row.epoch,
                        size: 40.0,
                    })
                    .collect();
                runner
                    .collection_feedback(CollectionFeedback {
                        view: list.view,
                        revision: list.revision,
                        scroll_sequence: list.scroll_sequence + 1,
                        offset: 0.0,
                        port_main: 200.0,
                        port_cross: 200.0,
                        cross: 200.0,
                        padding: [0.0, 0.0],
                        measurements,
                        focus_view: None,
                        interaction_view: (pass == 2 && list.view == src_id)
                            .then_some(grip_view)
                            .flatten(),
                    })
                    .expect("measure");
            }
        }
        let lists = runner.collections();
        let src_key = runner.kernel.node(lists[0].view).expect("src").key;
        let dst_key = runner.kernel.node(lists[1].view).expect("dst").key;
        let grip = runner.kernel.find_first_by_test_id("grip-x").expect("grip");
        let binding = runner.reorder_binding(grip).expect("binding");
        let src_geom = runner.reorder_geometry(src_key).expect("src geom");
        let dst_geom = runner.reorder_geometry(dst_key).expect("dst geom");

        // 1. begin_group_reorder refusal at apply rolls back owner, session, and preview.
        let before_tree = runner.tree.as_ref().expect("tree").refusal_bytes();
        let before_kernel = runner.kernel.export(None).expect("kernel");
        arm_apply_fault(&mut runner);
        assert!(runner
            .begin_group_reorder(binding, src_geom.clone(), true)
            .is_err());
        assert!(runner.reorder_owner.is_none());
        assert!(runner.reorder_session.is_none());
        assert!(runner
            .reorder_collection(src_key)
            .unwrap()
            .preview_token()
            .is_none());
        assert_eq!(
            runner.tree.as_ref().expect("tree").refusal_bytes(),
            before_tree
        );
        assert_eq!(runner.kernel.export(None).expect("kernel"), before_kernel);

        // Retrying begin_group_reorder now succeeds cleanly.
        runner.refusal_fault = None;
        let token = runner
            .begin_group_reorder(binding, src_geom, true)
            .expect("retry begin ok")
            .expect("retry begin accepted")
            .token;
        assert_eq!(runner.reorder_owner, Some(src_key));
        assert!(runner.has_reorder(token));

        // 2. preview_reorder_into refusal at apply rolls back target retargeting and incoming gap.
        let before_tree = runner.tree.as_ref().expect("tree").refusal_bytes();
        let before_kernel = runner.kernel.export(None).expect("kernel");
        arm_apply_fault(&mut runner);
        assert!(runner
            .preview_reorder_into(token, dst_key, dst_geom.clone(), 20.0)
            .is_err());
        assert_eq!(
            runner.reorder_frame(token).expect("frame").target,
            Some(src_key)
        );
        assert_eq!(
            runner.tree.as_ref().expect("tree").refusal_bytes(),
            before_tree
        );
        assert_eq!(runner.kernel.export(None).expect("kernel"), before_kernel);

        // Retrying preview_reorder_into succeeds cleanly.
        runner.refusal_fault = None;
        assert!(matches!(
            runner
                .preview_reorder_into(token, dst_key, dst_geom, 20.0)
                .expect("retry preview"),
            ReorderProgress::Accepted { .. }
        ));
        assert_eq!(
            runner.reorder_frame(token).expect("frame").target,
            Some(dst_key)
        );

        // 3. cancel_reorder refusal at apply keeps active session intact so retry cancels cleanly.
        let before_tree = runner.tree.as_ref().expect("tree").refusal_bytes();
        let before_kernel = runner.kernel.export(None).expect("kernel");
        arm_apply_fault(&mut runner);
        assert!(runner.cancel_reorder(token).is_err());
        assert_eq!(
            runner.reorder_frame(token).expect("frame").phase,
            ReorderPhase::Active
        );
        assert_eq!(
            runner.tree.as_ref().expect("tree").refusal_bytes(),
            before_tree
        );
        assert_eq!(runner.kernel.export(None).expect("kernel"), before_kernel);

        runner.refusal_fault = None;
        assert!(runner
            .cancel_reorder(token)
            .expect("retry cancel")
            .is_some());
        assert_eq!(
            runner.reorder_frame(token).expect("frame").phase,
            ReorderPhase::Cancelling
        );

        // 4. finish_reorder refusal at apply retains owner/session so retry finishes cleanly.
        let before_tree = runner.tree.as_ref().expect("tree").refusal_bytes();
        let before_kernel = runner.kernel.export(None).expect("kernel");
        arm_apply_fault(&mut runner);
        assert!(runner.finish_reorder(token).is_err());
        assert_eq!(runner.reorder_owner, Some(src_key));
        assert!(runner.reorder_session.is_some());
        assert_eq!(
            runner.tree.as_ref().expect("tree").refusal_bytes(),
            before_tree
        );
        assert_eq!(runner.kernel.export(None).expect("kernel"), before_kernel);

        runner.refusal_fault = None;
        assert!(runner
            .finish_reorder(token)
            .expect("retry finish")
            .is_some());
        assert!(runner.reorder_owner.is_none());
        assert!(runner.reorder_session.is_none());
    }
}
