//! Evaluate an action against the committed snapshot and stage its intents together.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;

impl<const DATA: bool, const SELECT: u32> Session<DATA, SELECT> {
    pub fn action(&mut self, id: ActionsId, params: &[Value]) -> Result<(), ActionError> {
        self.invoke(id, params, Context::default(), |_, _| Ok(()))
            .map(drop)
    }
    pub(super) fn invoke(
        &mut self,
        id: ActionsId,
        params: &[Value],
        context: Context<Value>,
        before_settlement: impl FnOnce(&mut Turn<'_>, &State) -> Result<(), CoreFault>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        // The row outlives this borrow of the session: the settlement below takes it whole.
        let plan = self.plan.clone();
        let row = plan
            .actions
            .get(id.0 as usize)
            .ok_or(ActionError::UnknownAction(id))?;
        if params.len() != row.params.len as usize {
            return Err(ActionError::Arity {
                action: self.plan.str(row.name).into(),
                expected: row.params.len as usize,
                actual: params.len(),
            });
        }
        for (id, value) in row.params.iter().zip(params) {
            let param = self.plan.param(id);
            let name = self.plan.str(param.name);
            check_value(&self.plan, param.ty, value, name.starts_with('@'))
                .map_err(|e| ActionError::argument(e, self.plan.str(row.name), name))?;
        }
        if SELECT & crate::STATEFUL == 0 {
            return Err(ActionError::MissingRouter);
        }
        let state = self.state.as_mut().ok_or(ActionError::MissingRouter)?;
        // Block ALL mutating turns (including slot-only turns) while a within-session
        // `ReconcileBarrier` is active (`LLP 1229.002` D5.3); reads still serve from last snapshot!
        if state.pending_reconcile.is_some() {
            return Err(ActionError::BlockedByReconcile);
        }
        state.next_collection_turn = state.next_collection_turn.wrapping_add(1);
        let turn_id = state.next_collection_turn;
        let snapshot = BTreeMap::new();
        let mut scope = Image::<DATA>::new(state, &snapshot);
        scope.context = context.clone();
        scope.params = params;
        scope.allowed = Some((&plan, row.writes));
        scope.collection_turn_id = turn_id;
        #[cfg(not(exact_core_no_std))]
        {
            state.last_write_pcs.borrow_mut().clear();
            state.running_action.set(Some(id.0));
        }
        #[cfg(not(exact_core_no_std))]
        let hooked = state
            .action_hook
            .as_ref()
            .filter(|h| h.borrow().markers(id).is_some())
            .cloned();
        #[cfg(not(exact_core_no_std))]
        let eval_res = if let Some(hook) = hooked {
            let mut slot_values: Vec<Value> = state
                .graph
                .slots
                .iter()
                .take(plan.slots.len())
                .map(|cell| cell.value.clone())
                .collect();
            for (slot, value) in &state.pending_direct_slots {
                if let Some(cell) = slot_values.get_mut(slot.0 as usize) {
                    *cell = value.clone();
                }
            }
            let mut extra_writes = Vec::new();
            let mut extra_journal = Vec::new();
            let res = hook
                .borrow_mut()
                .eval_marked(
                    &plan,
                    id,
                    &state.actions[id.0 as usize],
                    &mut scope,
                    &slot_values,
                    &mut extra_writes,
                    &mut extra_journal,
                )
                .map_err(ActionError::Trap);
            if res.is_ok() {
                scope.writes.extend(extra_writes);
                scope.journal.extend(extra_journal);
            }
            res
        } else {
            eval(state.run, &state.actions[id.0 as usize], &plan, &mut scope)
                .map(drop)
                .map_err(ActionError::Trap)
        };
        #[cfg(exact_core_no_std)]
        let eval_res = eval(state.run, &state.actions[id.0 as usize], &plan, &mut scope)
            .map(drop)
            .map_err(ActionError::Trap);
        #[cfg(not(exact_core_no_std))]
        state.running_action.set(None);
        if let Err(err) = eval_res {
            if let Some(port) = &state.collection_port {
                port.borrow_mut().rollback_draws(turn_id);
            }
            return Err(err);
        }
        if DATA {
            for send in &scope.sends {
                if let Err(trap) = send.check_arguments() {
                    if let Some(port) = &state.collection_port {
                        port.borrow_mut().rollback_draws(turn_id);
                    }
                    return Err(ActionError::Trap(trap));
                }
            }
        }
        let collection_writes = scope.collection_writes;
        let intents = ActionIntents {
            writes: scope.writes,
            journal: scope.journal,
            refresh: scope.refresh,
            sends: scope.sends,
            commands: scope.commands,
            head: None,
            did_reset: scope.did_reset,
            ..Default::default()
        };
        if !collection_writes.is_empty() {
            // Validate slot types and router admission before entering the commit-gated settlement.
            let mut final_writes = BTreeMap::new();
            for (slot_id, value) in &intents.writes {
                let srow = plan.slot(*slot_id);
                let name = plan.str(srow.name);
                if let Err(e) = check_value(&plan, srow.ty, value, false) {
                    if let Some(port) = &state.collection_port {
                        port.borrow_mut().rollback_draws(turn_id);
                    }
                    return Err(ActionError::write(e, name));
                }
                final_writes.insert(*slot_id, value.clone());
            }
            if !admits(state, &plan, &final_writes) {
                if let Some(port) = &state.collection_port {
                    port.borrow_mut().rollback_draws(turn_id);
                }
                return Err(ActionError::RouterRefused);
            }
            if state.collection_port.is_none() {
                return Err(ActionError::Trap(Trap::CollectionRefused {
                    reason: "no origin collection port attached".into(),
                }));
            }
            let persist_writes: Vec<(SlotsId, Value)> = intents
                .writes
                .iter()
                .filter(|(slot_id, _)| plan.slot(*slot_id).persist)
                .cloned()
                .collect();
            let collection = collection_writes[0].collection;
            let fallback_intents = intents.clone();
            return self.settle_with_collection(
                &context,
                |_, _| Ok(intents),
                before_settlement,
                None,
                Some(hooks::StagedCollectionEdit {
                    turn_id,
                    collection,
                    writes: collection_writes,
                    persist_writes,
                    fallback_intents,
                }),
            );
        }
        self.settle(&context, |_, _| Ok(intents), before_settlement)
    }
}
