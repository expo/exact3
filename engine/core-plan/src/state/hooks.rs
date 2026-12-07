//! Optional origin action hooks, direct slot settlement, and state inspection helpers
//! on [`Session`] (non-`no_std` builds only; zero cost when unused).
#![cfg(not(exact_core_no_std))]

use super::*;
use alloc::rc::Rc;
use core::cell::RefCell;

/// Hook registered by an origin collection engine to observe marked action write sites
/// and receive per-commit conclusion notifications.
pub trait ActionHook {
    /// Byte offsets (ascending) of marked write sites in `action`, or `None` for plain eval.
    fn markers(&self, action: ActionsId) -> Option<&[u32]>;

    /// Evaluate a marked action with `exact_core_eval::run_marked`, pushing any staged
    /// collection writes (`window`, `pending`, `result`) into `writes` and log lines into `journal`.
    #[allow(clippy::too_many_arguments)]
    fn eval_marked(
        &mut self,
        plan: &Plan,
        action: ActionsId,
        steps: &[Step],
        scope: &mut dyn Scope,
        slot_values: &[Value],
        writes: &mut Vec<(SlotsId, Value)>,
        journal: &mut Vec<String>,
    ) -> Result<(), Trap>;

    /// Invoked once per `settle` commit boundary (`refused == true` when rolled back).
    fn commit_concluded(&mut self, refused: bool);
}

impl<const DATA: bool, const SELECT: u32> Session<DATA, SELECT> {
    /// Install an optional marked-action hook (used by `exact-engine-origin`).
    pub fn set_action_hook(&mut self, hook: Option<Rc<RefCell<dyn ActionHook>>>) {
        if let Some(state) = self.state.as_mut() {
            state.action_hook = hook;
        }
    }

    /// Update the laid-out border-box frames (`[x, y, width, height]`) indexed by element `id`,
    /// used to answer `measure(id)` and `frame(id)` calls during action evaluation.
    pub fn set_geometry_frames(&mut self, frames: BTreeMap<String, [f64; 4]>) {
        if let Some(state) = self.state.as_mut() {
            state.geometry_frames = frames;
        }
    }

    /// Enable account mode (`exactAccount` caching and sealed header handles) on this session.
    pub fn enable_accounts(&mut self) -> Option<String> {
        if !DATA {
            return None;
        }
        self.state
            .as_mut()?
            .data
            .as_mut()
            .map(|d| d.enable_accounts())
    }

    /// Return the 32-hex-digit account header seal when account mode is active.
    pub fn account_seal(&self) -> Option<&str> {
        if !DATA {
            return None;
        }
        self.state.as_ref()?.data.as_ref()?.account_seal()
    }

    /// Settle explicit root-slot writes and journal lines as one transactional turn.
    pub fn write_slots(
        &mut self,
        writes: Vec<(SlotsId, Value)>,
        journal: Vec<String>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        self.settle(
            &Context::default(),
            |_, _| {
                Ok(ActionIntents {
                    writes,
                    journal,
                    ..Default::default()
                })
            },
            |_, _| Ok(()),
        )
    }

    /// Write port facts that stand through a refused publication rollback: immediate reads
    /// observe the new values and the next settled turn propagates them through the graph.
    pub fn set_slots_direct(&mut self, writes: &[(SlotsId, Value)]) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        for (slot, value) in writes {
            if let Some(existing) = state
                .pending_direct_slots
                .iter_mut()
                .find(|(id, _)| id == slot)
            {
                existing.1 = value.clone();
            } else {
                state.pending_direct_slots.push((*slot, value.clone()));
            }
        }
    }

    /// Append a line to the session's journal buffer.
    pub fn push_log(&mut self, line: String) {
        self.journal.push(line);
    }

    /// All journal lines recorded so far on this session.
    pub fn journal_lines(&self) -> &[String] {
        &self.journal
    }

    /// Read a root slot's committed value by its declared Contract name.
    pub fn slot_by_name(&self, name: &str) -> Option<&Value> {
        let (index, _) = self
            .plan
            .slots
            .iter()
            .enumerate()
            .find(|(_, row)| row.owner.is_none() && self.plan.str(row.name) == name)?;
        self.slot(SlotsId(index as u32))
    }

    /// Read a root derive's committed value by its declared Contract name.
    pub fn derive_by_name(&self, name: &str) -> Option<&Value> {
        let (index, _) = self
            .plan
            .derives
            .iter()
            .enumerate()
            .find(|(_, row)| row.owner.is_none() && self.plan.str(row.name) == name)?;
        self.derive(exact_plan::DerivesId(index as u32))
    }

    /// Read a scalar resource's settled value by its declared Contract name.
    pub fn resource_by_name(&self, name: &str) -> Option<&Value> {
        if !DATA {
            return None;
        }
        let state = self.state.as_ref()?;
        let data = state.data.as_ref()?;
        let (index, _) = self
            .plan
            .resources
            .iter()
            .enumerate()
            .find(|(_, row)| self.plan.str(row.name) == name)?;
        let cell = data.cell(index, exact_core_eval::ResourcePart::Value);
        Some(&state.graph.slots.get(cell)?.value)
    }

    /// Return `(resource_name, failure_message)` for every resource currently in a failed state.
    pub fn failed_resources(&self) -> Vec<(String, String)> {
        if !DATA {
            return Vec::new();
        }
        let Some(state) = self.state.as_ref() else {
            return Vec::new();
        };
        let Some(data) = state.data.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (index, row) in self.plan.resources.iter().enumerate() {
            let failed_cell = data.cell(index, exact_core_eval::ResourcePart::Failed);
            let is_failed = state
                .graph
                .slots
                .get(failed_cell)
                .is_some_and(|slot| slot.value == Value::Bool(true));
            if !is_failed {
                continue;
            }
            let message = data
                .failure_cell(index)
                .and_then(|cell| state.graph.slots.get(cell))
                .and_then(|slot| match &slot.value {
                    Value::Option(Some(inner)) => match inner.as_ref() {
                        Value::Record(fields) => fields.get(1).and_then(Value::as_str),
                        _ => None,
                    },
                    _ => None,
                })
                .or_else(|| data.failure_message(index))
                .unwrap_or("failed")
                .to_owned();
            out.push((self.plan.str(row.name).to_owned(), message));
        }
        out
    }
}
