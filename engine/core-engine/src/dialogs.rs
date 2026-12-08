//! Native dialog command carrier (`showModal` / `close`) on [`CoreEngine`].
//! Compiled only under `#[cfg(all(exact_native, not(exact_core_no_std)))]`.
use super::*;
use exact_core::scene_delta::StringProperty;

#[derive(Default)]
pub(super) struct DialogState {
    pub(super) selected: bool,
    pending: Vec<DialogCommand>,
    in_flight: Option<(Acknowledgement, Vec<DialogCommand>)>,
    presented: Vec<Node>,
}

impl DialogState {
    pub(super) fn clear_open(&mut self) {
        self.pending.clear();
        self.in_flight = None;
        self.presented.clear();
    }

    pub(super) fn discard_replay(&mut self) -> bool {
        if !self.selected {
            return false;
        }
        self.pending.clear();
        self.in_flight = None;
        true
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Select native dialog command presentation (`showModal` / `close`) when the plan uses it.
    pub fn select_dialog_commands(&mut self) -> Result<bool, String> {
        let required = exact_core_plan::dialog_commands_required(&self.plan);
        self.dialogs.selected = required;
        Ok(required)
    }

    pub(super) fn drain_dialog_commands(&mut self) {
        if !self.dialogs.selected {
            return;
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let mut commands = Vec::new();
        for args in session.drain_named_commands("showModal") {
            if let Some(id) = args.first().and_then(exact_plan::Value::as_str) {
                commands.push((DialogAction::ShowModal, id.to_owned()));
            }
        }
        for args in session.drain_named_commands("close") {
            if let Some(id) = args.first().and_then(exact_plan::Value::as_str) {
                commands.push((DialogAction::Close, id.to_owned()));
            }
        }
        if commands.is_empty() {
            return;
        }
        let reader = session.reader();
        let mut by_id = std::collections::BTreeMap::new();
        let mut stack: Vec<_> = self.sites.roots.iter().copied().rev().collect();
        while let Some(slot) = stack.pop() {
            if let Some(row) = reader.get(slot) {
                if let Ok(Some(id)) = row.properties.owned(StringProperty::Id) {
                    if let Some(node) = reader.number(slot) {
                        by_id.insert(id, node);
                    }
                }
            }
            let order = reader.child_order(slot);
            for i in (0..order.len()).rev() {
                if let Some(child) = order.get(i) {
                    stack.push(child);
                }
            }
        }
        for (action, id) in commands {
            if let Some(&target) = by_id.get(&id) {
                self.dialogs.pending.push(DialogCommand { target, action });
            }
        }
    }

    pub(super) fn has_pending_dialog_commands(&self) -> bool {
        self.dialogs.selected && !self.dialogs.pending.is_empty()
    }

    pub(super) fn bind_dialog_revision(&mut self, revision: Option<&Revision>) {
        if !self.dialogs.selected {
            return;
        }
        if let Some(rev) = revision {
            let h = rev.header;
            let ack = Acknowledgement::new(h.session, h.revision, h.generation);
            let commands = core::mem::take(&mut self.dialogs.pending);
            self.dialogs.in_flight = Some((ack, commands));
        }
    }

    pub(super) fn clear_dialog_flight(&mut self, shown: Acknowledgement) {
        if self
            .dialogs
            .in_flight
            .as_ref()
            .is_some_and(|(ack, _)| *ack == shown)
        {
            self.dialogs.in_flight = None;
        }
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32> DialogCommands
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn acknowledge_dialogs(
        &mut self,
        shown: Acknowledgement,
    ) -> Result<Vec<DialogCommand>, Verdict> {
        let verdict = self.acknowledge(shown);
        if verdict != Verdict::Accepted {
            return Err(verdict);
        }
        let commands = match self.dialogs.in_flight.take() {
            Some((ack, commands)) if ack == shown => commands,
            Some(other) => {
                self.dialogs.in_flight = Some(other);
                Vec::new()
            }
            None => Vec::new(),
        };
        Ok(commands)
    }

    fn set_presented_dialogs(&mut self, open: &[Node]) {
        self.dialogs.presented = open.to_vec();
    }
}
