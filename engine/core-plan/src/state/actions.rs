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
        #[cfg(not(exact_core_no_std))]
        {
            if SELECT & crate::STATEFUL == 0 {
                return Err(ActionError::MissingRouter);
            }
            let state = self.state.as_mut().ok_or(ActionError::MissingRouter)?;
            state.next_collection_turn = state.next_collection_turn.wrapping_add(1);
            let turn_id = state.next_collection_turn;
            let snapshot = BTreeMap::new();
            let mut scope = Image::<DATA>::new(state, &snapshot);
            scope.context = context.clone();
            scope.params = params;
            scope.allowed = Some((&plan, row.writes));
            scope.collection_turn_id = turn_id;
            let eval_res = eval(state.run, &state.actions[id.0 as usize], &plan, &mut scope)
                .map_err(ActionError::Trap);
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
            };
            if !collection_writes.is_empty() {
                // Validate slot types and router admission before submitting to the durable store.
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
                if state.pending_reconcile.is_some() {
                    if let Some(port) = &state.collection_port {
                        port.borrow_mut().rollback_draws(turn_id);
                    }
                    return Err(ActionError::Trap(Trap::CollectionRefused {
                        reason: "an origin collection edit is awaiting reconciliation".into(),
                    }));
                }
                let Some(port) = state.collection_port.clone() else {
                    return Err(ActionError::Trap(Trap::CollectionRefused {
                        reason: "no origin collection port attached".into(),
                    }));
                };
                let collection = collection_writes[0].collection;
                let delivery =
                    port.borrow_mut()
                        .submit_edit(turn_id, collection, &collection_writes);
                match delivery {
                    hooks::CollectionEditDelivery::Committed => {
                        return self.settle(&context, |_, _| Ok(intents), before_settlement);
                    }
                    hooks::CollectionEditDelivery::Refused { reason } => {
                        let mut p = port.borrow_mut();
                        p.rollback_draws(turn_id);
                        p.commit_concluded(true);
                        return Err(ActionError::Trap(Trap::CollectionRefused { reason }));
                    }
                    hooks::CollectionEditDelivery::Reconcile { op } => {
                        state.pending_reconcile = Some(Box::new(hooks::PendingReconcile {
                            op,
                            turn_id,
                            context,
                            intents,
                        }));
                        return Ok(Vec::new());
                    }
                }
            }
            return self.settle(&context, |_, _| Ok(intents), before_settlement);
        }
        #[cfg(exact_core_no_std)]
        {
            let writes = |plan: &Plan, state: &State| {
                let snapshot = BTreeMap::new();
                let mut scope = Image::<DATA>::new(state, &snapshot);
                scope.context = context.clone();
                scope.params = params;
                scope.allowed = Some((plan, row.writes));
                eval(state.run, &state.actions[id.0 as usize], plan, &mut scope)
                    .map_err(ActionError::Trap)?;
                if DATA {
                    for send in &scope.sends {
                        send.check_arguments().map_err(ActionError::Trap)?;
                    }
                }
                Ok(ActionIntents {
                    writes: scope.writes,
                    journal: scope.journal,
                    refresh: scope.refresh,
                    sends: scope.sends,
                    commands: scope.commands,
                    head: None,
                    did_reset: scope.did_reset,
                })
            };
            self.settle(&context, writes, before_settlement)
        }
    }
}
