//! Prepare the graph, work and mounted scene in the same core turn.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;

impl<const DATA: bool, const SELECT: u32> Session<DATA, SELECT> {
    pub(super) fn settle(
        &mut self,
        context: &Context<Value>,
        writes: impl FnOnce(&Plan, &State) -> Result<ActionIntents, ActionError>,
        before_settlement: impl FnOnce(&mut Turn<'_>, &State) -> Result<(), CoreFault>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        self.settle_with_reply(context, writes, before_settlement, None)
    }
    pub(super) fn settle_with_reply(
        &mut self,
        context: &Context<Value>,
        writes: impl FnOnce(&Plan, &State) -> Result<ActionIntents, ActionError>,
        before_settlement: impl FnOnce(&mut Turn<'_>, &State) -> Result<(), CoreFault>,
        reply: Option<(exact_core_data::Capability, exact_core_data::Answer)>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        self.settle_with_collection(context, writes, before_settlement, reply, None)
    }
    pub(super) fn settle_with_collection(
        &mut self,
        context: &Context<Value>,
        writes: impl FnOnce(&Plan, &State) -> Result<ActionIntents, ActionError>,
        before_settlement: impl FnOnce(&mut Turn<'_>, &State) -> Result<(), CoreFault>,
        reply: Option<(exact_core_data::Capability, exact_core_data::Answer)>,
        staged_collection: Option<hooks::StagedCollectionEdit>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        if SELECT & crate::STATEFUL == 0 {
            return Err(ActionError::MissingRouter);
        }
        let state = self.state.as_mut().ok_or(ActionError::MissingRouter)?;
        let paint_rows = self.styles.as_ref().and_then(|s| s.paint());
        let publish_row =
            crate::field::repeated::<SELECT>(&self.plan, state.columns::<SELECT>(), paint_rows);
        let mut refusal = None;
        let mut turn_did_reset = false;
        let mut next_settled_guard_resources = state.settled_guard_resources.clone();
        let mut refuse = |error, fault| {
            refusal = Some(error);
            fault
        };
        let (cap, reply) = if DATA {
            (reply.as_ref().map(|(cap, _)| *cap), reply)
        } else {
            (None, None)
        };
        // The target comes from the live issuing record, and the value is checked
        // against it, before anything is reserved or staged.
        let target = match (cap, delivered::door(&reply, &self.core)) {
            (Some(cap), Some((_, value))) => {
                use exact_core::door::DoorVerdict;
                let data = state.data.as_mut().ok_or(ActionError::MissingRouter)?;
                let target = data.target(cap).ok_or(ActionError::Core(CoreVerdict::Door(
                    DoorVerdict::InvalidIdentity,
                )))?;
                let ty = data.reply_type(&self.plan, target);
                if value.as_ref().is_ok_and(|v| !v.conforms(&self.plan, ty)) {
                    return Err(ActionError::Core(CoreVerdict::Door(
                        DoorVerdict::WrongClass,
                    )));
                }
                data.reserve_failure()
                    .map_err(|_| ActionError::Core(CoreVerdict::ResourceExhausted))?;
                Some(target)
            }
            _ => None,
        };
        let reply_outcome = match &reply {
            Some((_, Ok(_))) => Ok(()),
            Some((_, Err(cause))) => Err(cause.message().map(str::to_owned)),
            None => Err(None),
        };
        #[cfg(not(exact_core_no_std))]
        let account_landed = match (target, &reply) {
            (Some(crate::WorkTarget::Resource(resource)), Some((_, Ok(value))))
                if DATA
                    && self.plan.str(self.plan.resources[resource].source) == "exactAccount" =>
            {
                Some((resource, value.clone()))
            }
            _ => None,
        };
        let mut staged_collection = staged_collection;
        let port_opt = state.collection_port.clone();
        let mut immediate_slate: Option<slate_runtime::HeldSlateTarget> = None;
        let operation = |turn: &mut Turn<'_>| {
            let ActionIntents {
                mut writes,
                mut journal,
                mut refresh,
                sends,
                commands,
                head,
                did_reset: action_did_reset,
                non_interactive,
                slate_send_faulted,
                slate_load_faulted,
                slate_bump_send,
            } = writes(&self.plan, state).map_err(|e| refuse(e, CoreFault::InvalidPlan))?;
            if !state.pending_direct_slots.is_empty() {
                let mut merged = state.pending_direct_slots.clone();
                merged.extend(writes);
                writes = merged;
            }
            let (reply, mutation_reply, member_reply) = match (reply, target) {
                (Some((cap, value)), Some(crate::WorkTarget::Mutation { .. })) => {
                    (None, Some((cap, value)), None)
                }
                (Some((_, value)), Some(crate::WorkTarget::Resource(resource))) => {
                    (Some((resource, value)), None, None)
                }
                (Some((_, value)), Some(crate::WorkTarget::Member { family, id })) => {
                    (None, None, Some((family, id, value)))
                }
                _ => (None, None, None),
            };
            let has_slate_send = sends.iter().any(|s| {
                self.plan
                    .mutation_policy_for(0, exact_plan::MutationsId(s.index as u32))
                    .is_some()
            });
            let first_send_pc = sends.first().map_or(0, |s| s.pc);
            let held_sends = state
                .slate
                .as_deref()
                .map(slate_runtime::SlateState::held_send_counts)
                .unwrap_or_default();
            let mutation_changes = if DATA {
                match state.data.as_ref().map(|data| {
                    data.mutations(
                        &self.plan,
                        sends,
                        &writes,
                        head,
                        mutation_reply,
                        &held_sends,
                    )
                }) {
                    Some(Ok(changes)) => changes,
                    Some(Err(CoreFault::BudgetExceeded)) if has_slate_send => {
                        let trap = if non_interactive {
                            Trap::QueueFull { pc: first_send_pc }
                        } else {
                            Trap::TurnAborted { pc: first_send_pc }
                        };
                        return Err(refuse(ActionError::Trap(trap), CoreFault::BudgetExceeded));
                    }
                    Some(Err(fault)) => return Err(fault),
                    None => None,
                }
            } else {
                None
            };
            if let (true, Some(mutations)) = (DATA, &mutation_changes) {
                writes.extend(mutations.value.clone());
                refresh.extend(mutations.refresh.iter().copied());
            }
            let mut final_writes = BTreeMap::new();
            let mut locals = LocalWrites::new();
            for (id, value) in writes {
                let row = self.plan.slot(id);
                let name = self.plan.str(row.name);
                check_value(&self.plan, row.ty, &value, false)
                    .map_err(|e| refuse(ActionError::write(e, name), CoreFault::TypeMismatch))?;
                final_writes.insert(id, value);
            }
            // Check router admission on direct writes before staging.
            if !admits(state, &self.plan, &final_writes) {
                return Err(refuse(ActionError::RouterRefused, CoreFault::InvalidPlan));
            }
            // Detect whether this turn's action committed a `reset` (evaluated `reset(...)` AND
            // committed disjoint VisitIds strictly above the prior `next` counter across
            // every retained tab; LLP 1212.000 D4).
            let mut did_reset = action_did_reset
                && self
                    .plan
                    .router
                    .and_then(|slot| {
                        let next_val = final_writes.get(&slot)?;
                        let routes = state.routes.as_ref()?;
                        let old_r = routes.router(&state.graph.slots[slot.0 as usize].value)?;
                        let new_r = routes.router(next_val)?;
                        let disjoint = new_r.next > old_r.next
                            && new_r
                                .tabs
                                .iter()
                                .flat_map(|t| t.stack.iter())
                                .all(|e| e.id >= old_r.next);
                        Some(disjoint)
                    })
                    .unwrap_or(false);
            // Pre-commit `openWindow` validation (`LLP 1212.000` D3, P13): canonicalize and
            // refuse invalid URLs before commit; drop `openWindow` in the same turn as a
            // fencing `reset` (`!route_guards.is_empty()`).
            let mut commands = commands;
            if let Some(routes) = state.routes.as_ref() {
                for (cmd, args) in &mut commands {
                    if cmd == "openWindow" {
                        let Some(raw) = args.first().and_then(Value::as_str) else {
                            return Err(refuse(ActionError::RouterRefused, CoreFault::InvalidPlan));
                        };
                        let canon = routes.canonical_url(raw).map_err(|_| {
                            refuse(ActionError::RouterRefused, CoreFault::InvalidPlan)
                        })?;
                        args[0] = Value::str(&canon);
                    }
                }
            }
            let clock = state.graph.clock_source();
            let clock_changed = state.now_ms != state.settled_ms;
            let mut affected = state.graph.clock_readers(clock_changed);
            let mut candidate = Candidate::default();
            let mut slate_cand = state
                .slate
                .is_some()
                .then(slate_runtime::SlateCandidate::default);
            let slate_hold = state.slate.as_deref().is_some_and(|s| s.hidden_paused)
                || state.pending_reconcile.is_some();
            let mut questions = BTreeMap::new();
            let mut settled_view = state.settled_guard_resources.clone();
            if did_reset && !self.plan.route_guards.is_empty() {
                settled_view.clear();
            }
            if let Some(sc) = slate_cand.as_mut() {
                if let (Some((idx, faulted)), Some(slate)) =
                    (slate_send_faulted, state.slate.as_deref())
                {
                    if let Some(mut next) = sc.send(slate, idx).cloned() {
                        next.faulted = faulted;
                        next.gen = next.gen.wrapping_add(1);
                        let (cell, gen) = (next.state_cell, next.gen);
                        sc.sends.insert(idx, next);
                        candidate.stage(
                            &state.graph,
                            turn,
                            cell,
                            Value::Int(gen),
                            &mut affected,
                            exact_core_eval::equivalent,
                        )?;
                    }
                }
                if let (Some((idx, faulted)), Some(slate)) =
                    (slate_load_faulted, state.slate.as_deref())
                {
                    if let Some(mut next) = sc.load(slate, idx).cloned() {
                        next.faulted = faulted;
                        next.gen = next.gen.wrapping_add(1);
                        let (cell, gen) = (next.state_cell, next.gen);
                        sc.loads.insert(idx, next);
                        candidate.stage(
                            &state.graph,
                            turn,
                            cell,
                            Value::Int(gen),
                            &mut affected,
                            exact_core_eval::equivalent,
                        )?;
                    }
                }
                if let (Some(idx), Some(slate)) = (slate_bump_send, state.slate.as_deref()) {
                    if let Some(mut next) = sc.send(slate, idx).cloned() {
                        next.gen = next.gen.wrapping_add(1);
                        let (cell, gen) = (next.state_cell, next.gen);
                        sc.sends.insert(idx, next);
                        candidate.stage(
                            &state.graph,
                            turn,
                            cell,
                            Value::Int(gen),
                            &mut affected,
                            exact_core_eval::equivalent,
                        )?;
                    }
                }
            }
            if let (true, Some(mutations)) = (DATA, &mutation_changes) {
                data::stage_mutations(state, turn, &mut candidate, &mut affected, mutations)?;
                if let Some(sc) = slate_cand.as_mut() {
                    sc.stage_mutations(
                        state,
                        turn,
                        &mut candidate,
                        &mut affected,
                        mutations,
                        slate_hold,
                    )?;
                }
            }
            if let (true, Some(data)) = (DATA, &state.data) {
                affected.extend(refresh.iter().map(|&resource| data.binding(resource)));
                for (target, _, cause) in data.pending_failures() {
                    let crate::WorkTarget::Resource(resource) = *target else {
                        continue;
                    };
                    settled_view.insert(resource);
                    let err_ans = Err(cause.clone());
                    if let Some(sc) = slate_cand.as_mut() {
                        sc.stage_load_reply(
                            &self.plan,
                            state,
                            turn,
                            &mut candidate,
                            &mut affected,
                            resource,
                            &err_ans,
                            slate_hold,
                        )?;
                    }
                    data::stage_reply(
                        &self.plan,
                        state,
                        turn,
                        &mut candidate,
                        &mut affected,
                        resource,
                        err_ans,
                    )?;
                }
            }
            if let (true, Some(data)) = (DATA, &state.data) {
                let owed = data
                    .pending_failures()
                    .iter()
                    .filter_map(|(target, _, cause)| match *target {
                        crate::WorkTarget::Member { family, id } => {
                            Some((family, id, Err(cause.clone())))
                        }
                        _ => None,
                    });
                for (family, id, answer) in owed.chain(member_reply) {
                    let question =
                        data.member_answer(family, id, answer, questions.remove(&family));
                    data::stage_question(
                        &self.plan,
                        state,
                        turn,
                        &mut candidate,
                        &mut affected,
                        family,
                        &question,
                    )?;
                    questions.insert(family, question);
                }
            }
            if let (true, Some((resource, value))) = (DATA, reply) {
                settled_view.insert(resource);
                if let Some(sc) = slate_cand.as_mut() {
                    let landed = delivered::landed_answer::<SELECT>(&self.plan, state, &value);
                    sc.stage_load_reply(
                        &self.plan,
                        state,
                        turn,
                        &mut candidate,
                        &mut affected,
                        resource,
                        landed.as_ref().unwrap_or(&value),
                        slate_hold,
                    )?;
                }
                delivered::staged::<SELECT>()(
                    &self.plan,
                    state,
                    turn,
                    &mut candidate,
                    &mut affected,
                    resource,
                    value,
                )?;
            }
            for (id, value) in final_writes {
                if self.plan.slot(id).owner.is_none() {
                    candidate.stage(
                        &state.graph,
                        turn,
                        id.0 as usize,
                        value,
                        &mut affected,
                        exact_core_eval::equivalent,
                    )?;
                } else {
                    context.stage(&mut locals, id.0, value, exact_core_eval::equivalent)?;
                }
            }
            let mut names = self.mounted.names.clone();
            let mut runs = 0;

            // Phase 1 & 2 for guarded plans (`LLP 1212.001` D1/D2):
            // Settle non-router root derives affected by slot/reply writes BEFORE evaluating
            // `route_guards`, then re-stage any router/`@route_hold` changes before Phase 3
            // runs lifted `Destination::Resource` and regions.
            if !state.route_guards.is_empty() {
                let router_slot_idx = self.plan.router.map(|s| s.0 as usize);
                let hold_slot_idx = guards::hold_slot(&state.route_guards).map(|s| s.0 as usize);
                let mut deferred = Vec::new();
                while let Some(index) = affected.pop_first() {
                    let binding = &state.graph.bindings[index];
                    let is_pre_guard_derive = matches!(binding.target, Destination::Derive(..))
                        && !binding
                            .reads
                            .iter()
                            .any(|&r| Some(r) == router_slot_idx || Some(r) == hold_slot_idx);
                    if !is_pre_guard_derive {
                        deferred.push(index);
                        continue;
                    }
                    runs += 1;
                    let mut scope = Image::<DATA>::new(state, &candidate.changes);
                    scope.questions = Some(&questions);
                    scope.slate_candidate = slate_cand.as_ref();
                    let invalid = Trap::TypeMismatch {
                        pc: binding.body.last().map_or(0, |s| s.pc),
                        op: Opcode::Return,
                    };
                    let Destination::Derive(slot, ty, id) = binding.target else {
                        unreachable!();
                    };
                    if state.order_members {
                        scope.deriving = id.0;
                    }
                    let v =
                        eval(state.run, &binding.body, &self.plan, &mut scope).map_err(|trap| {
                            refuse(
                                ActionError::Trap(trap.at(ReadSite::Derive(id))),
                                CoreFault::InvalidPlan,
                            )
                        })?;
                    journal.append(&mut scope.journal);
                    candidate.subscribe(&state.graph, index, scope.reads);
                    if !v.conforms(&self.plan, ty) {
                        let cause = if v.typed(&self.plan, ty) {
                            let name = self.plan.str(self.plan.derive(id).name);
                            ActionError::NonFiniteDerive { name: name.into() }
                        } else {
                            ActionError::Trap(invalid.at(ReadSite::Derive(id)))
                        };
                        return Err(refuse(cause, CoreFault::TypeMismatch));
                    }
                    candidate.stage(
                        &state.graph,
                        turn,
                        slot.0 as usize,
                        v,
                        &mut affected,
                        exact_core_eval::equivalent,
                    )?;
                }
                affected.extend(deferred);
                if let Some(router_slot) = self.plan.router {
                    let current_router = candidate
                        .changes
                        .get(&(router_slot.0 as usize))
                        .or_else(|| {
                            state
                                .graph
                                .slots
                                .get(router_slot.0 as usize)
                                .map(|s| &s.value)
                        })
                        .cloned();
                    if let Some(router_val) = current_router {
                        let was_holding = hold_slot_idx
                            .and_then(|idx| {
                                candidate
                                    .changes
                                    .get(&idx)
                                    .or_else(|| state.graph.slots.get(idx).map(|s| &s.value))
                            })
                            .is_some_and(|v| matches!(v, Value::Bool(true)));
                        match guards::evaluate_active_and_tabs::<DATA>(
                            &self.plan,
                            state,
                            &candidate.changes,
                            &settled_view,
                            &router_val,
                            was_holding,
                        ) {
                            guards::GuardEval::Refused => {
                                return Err(refuse(
                                    ActionError::RouterRefused,
                                    CoreFault::InvalidPlan,
                                ));
                            }
                            guards::GuardEval::Hold { hold_slot } => {
                                if let Some(slot) = hold_slot {
                                    candidate.stage(
                                        &state.graph,
                                        turn,
                                        slot.0 as usize,
                                        Value::Bool(true),
                                        &mut affected,
                                        exact_core_eval::equivalent,
                                    )?;
                                }
                            }
                            guards::GuardEval::Allow { hold_slot } => {
                                if let Some(slot) = hold_slot {
                                    if was_holding {
                                        candidate.stage(
                                            &state.graph,
                                            turn,
                                            slot.0 as usize,
                                            Value::Bool(false),
                                            &mut affected,
                                            exact_core_eval::equivalent,
                                        )?;
                                    }
                                }
                            }
                            guards::GuardEval::Redirect {
                                router,
                                hold_slot,
                                is_reset,
                            } => {
                                let mut check = BTreeMap::new();
                                check.insert(router_slot, router.clone());
                                if !admits(state, &self.plan, &check) {
                                    return Err(refuse(
                                        ActionError::RouterRefused,
                                        CoreFault::InvalidPlan,
                                    ));
                                }
                                candidate.stage(
                                    &state.graph,
                                    turn,
                                    router_slot.0 as usize,
                                    router,
                                    &mut affected,
                                    exact_core_eval::equivalent,
                                )?;
                                if let Some(slot) = hold_slot {
                                    if was_holding {
                                        candidate.stage(
                                            &state.graph,
                                            turn,
                                            slot.0 as usize,
                                            Value::Bool(false),
                                            &mut affected,
                                            exact_core_eval::equivalent,
                                        )?;
                                    }
                                }
                                if is_reset {
                                    did_reset = true;
                                    settled_view.clear();
                                }
                            }
                        }
                    }
                }
            }
            if did_reset && !self.plan.route_guards.is_empty() {
                commands.retain(|(cmd, _)| cmd != "openWindow");
            }
            turn_did_reset = did_reset;
            next_settled_guard_resources = settled_view;

            while let Some(index) = affected.pop_first() {
                runs += 1;
                let binding = &state.graph.bindings[index];
                let mut scope = Image::<DATA>::new(state, &candidate.changes);
                scope.questions = Some(&questions);
                scope.slate_candidate = slate_cand.as_ref();
                if let (true, Destination::Resource(resource)) = (DATA, &binding.target) {
                    let resource = *resource;
                    let question = data::ask(
                        &self.plan,
                        state,
                        resource,
                        &mut scope,
                        refresh.contains(&resource),
                        questions.get(&resource),
                    )
                    .map_err(|e| {
                        refuse(
                            ActionError::Trap(e.at(ReadSite::Resource(resource))),
                            CoreFault::InvalidPlan,
                        )
                    })?;
                    candidate.subscribe(&state.graph, index, scope.reads);
                    if let Some(question) = question {
                        if let Some(sc) = slate_cand.as_mut() {
                            sc.stage_load_question(
                                state,
                                turn,
                                &mut candidate,
                                &mut affected,
                                resource,
                                &question,
                            )?;
                        }
                        data::stage_question(
                            &self.plan,
                            state,
                            turn,
                            &mut candidate,
                            &mut affected,
                            resource,
                            &question,
                        )?;
                        questions.insert(resource, question);
                    }
                    continue;
                }
                let invalid = Trap::TypeMismatch {
                    pc: binding.body.last().map_or(0, |s| s.pc),
                    op: Opcode::Return,
                };
                if state.order_members {
                    if let Destination::Derive(_, _, id) = binding.target {
                        scope.deriving = id.0;
                    }
                }
                let outcome = eval(state.run, &binding.body, &self.plan, &mut scope);
                let value = match outcome {
                    Err(e)
                        if e.refused()
                            && matches!(binding.target, Destination::Property(_, f, _) if f.unsets_on_refusal()) =>
                    {
                        None
                    }
                    other => Some(other.map_err(|trap| {
                        let site = match binding.target {
                            Destination::Property(.., id) | Destination::Style(.., id) => {
                                ReadSite::Binding(id)
                            }
                            Destination::Derive(.., id) => ReadSite::Derive(id),
                            Destination::Resource(i) => ReadSite::Resource(i),
                        };
                        refuse(ActionError::Trap(trap.at(site)), CoreFault::InvalidPlan)
                    })?),
                };
                journal.append(&mut scope.journal);
                candidate.subscribe(&state.graph, index, scope.reads);
                match binding.target {
                    Destination::Resource(_) => unreachable!("settled resource question"),
                    Destination::Property(node, field, _) => {
                        let value = match state.theme {
                            Some(t) => value.map(|v| (t.themed)(&self.plan, field, v)),
                            None => value,
                        };
                        crate::field::publish::<SELECT>(
                            state.columns::<SELECT>(),
                            field,
                            turn,
                            &mut names,
                            node,
                            value.as_ref(),
                            Some(&mut journal),
                        )?;
                    }
                    Destination::Style(..) if SELECT & crate::BOUND_STYLE == 0 => {
                        return Err(CoreFault::InvalidPlan);
                    }
                    Destination::Style(site, field, ref forms, view, _) => forms.publish(
                        &self.plan,
                        paint_rows,
                        turn,
                        site,
                        field,
                        value.as_ref().ok_or(CoreFault::TypeMismatch)?,
                        &mut journal,
                        view,
                    )?,
                    Destination::Derive(slot, ty, id) => {
                        let v = value.ok_or(CoreFault::TypeMismatch)?;
                        if !v.conforms(&self.plan, ty) {
                            // A number of the derive's type that is not finite is refused
                            // by name, as the reference states it; any other value is the
                            // body's type mismatch.
                            let cause = if v.typed(&self.plan, ty) {
                                let name = self.plan.str(self.plan.derive(id).name);
                                ActionError::NonFiniteDerive { name: name.into() }
                            } else {
                                ActionError::Trap(invalid.at(ReadSite::Derive(id)))
                            };
                            return Err(refuse(cause, CoreFault::TypeMismatch));
                        }
                        candidate.stage(
                            &state.graph,
                            turn,
                            slot.0 as usize,
                            v,
                            &mut affected,
                            exact_core_eval::equivalent,
                        )?;
                    }
                }
            }
            turn.table_work().count(|c| c.bindings_run += runs as u64);
            let mut region_reads = None;
            if let Some(region) = &state.region {
                use exact_core_regions::template::Sole;
                let mut changed: BTreeSet<usize> = candidate.changes.keys().copied().collect();
                if clock_changed {
                    changed.insert(clock);
                }
                let windows = if const { SELECT & crate::WINDOWS != 0 } {
                    region.windows()
                } else {
                    None
                };
                let outer = windows.filter(|_| !locals.is_empty()).map(|windows| {
                    locals
                        .iter()
                        .filter(|(address, _)| windows.write_owner(address).is_none())
                        .map(|(address, values)| (address.clone(), values.clone()))
                        .collect()
                });
                let outer = outer.as_ref().unwrap_or(&locals);
                let touched = match &region.rows {
                    Some((k, rows)) => {
                        !outer.is_empty() || (k.fns.reads_any)(rows.as_ref(), &changed)
                    }
                    None => !outer.is_empty() || changed.iter().any(|id| region.reads.contains(id)),
                };
                if touched || windows.is_some() {
                    let mut image = Image::<DATA>::new(state, &candidate.changes);
                    image.questions = Some(&questions);
                    image.slate_candidate = slate_cand.as_ref();
                    let base = region.links.kept.map(|links| rows::Program {
                        member_questions: if DATA && !questions.is_empty() {
                            state.data.as_deref().map(|book| (book, &questions))
                        } else {
                            None
                        },
                        links,
                        program: region.program::<SELECT>(),
                        theme: state.theme,
                        positions: region.positions,
                        publish: &publish_row,
                        hook: None,
                        enclosing: &[],
                    });
                    let sites = windows.map(|windows| {
                        core::cell::RefCell::new(windows.sites(
                            base.expect("window link"),
                            &changed,
                            &locals,
                            region.rows.as_ref().map(|(_, kept)| kept.as_ref()),
                        ))
                    });
                    if let Some(sites) = &sites {
                        sites.borrow_mut().prepare_budget(turn.table_work());
                    }
                    let program = base.map(|mut program| {
                        program.hook = sites.as_ref().map(|sites| sites as &dyn rows::WindowHook);
                        program
                    });
                    let whole;
                    if touched {
                        let kept = match (&region.rows, &program) {
                            (Some((k, rows)), Some(program)) => (k.fns.turn)(
                                rows.as_ref(),
                                program,
                                &self.plan,
                                turn,
                                region.position.parent,
                                &mut image,
                                &changed,
                                &region.live,
                                outer,
                            )
                            .map_err(|e| match e {
                                rows::Failure::Trap(e) => {
                                    refuse(region_refusal(&self.plan, e), CoreFault::InvalidPlan)
                                }
                                rows::Failure::Fault(f) => f,
                            })?
                            .map(|patch| (*k, patch)),
                            _ => None,
                        };
                        whole = kept.is_none();
                        let change = match kept {
                            Some((_k, patch)) => {
                                #[cfg(test)]
                                {
                                    runs += (_k.fns.rendered)(patch.as_ref());
                                }
                                RegionChange::Rows(patch)
                            }
                            None => {
                                if let Some(sites) = &sites {
                                    sites.borrow_mut().begin();
                                }
                                let (change, rendered) = region
                                    .render_whole::<DATA, SELECT>(
                                        &self.plan,
                                        program.as_ref(),
                                        state.theme,
                                        &mut image,
                                        outer,
                                        turn,
                                        sites.as_ref(),
                                        &publish_row,
                                    )
                                    .map_err(|e| region_fault(&self.plan, e, &mut refuse))?;
                                if cfg!(test) {
                                    runs += rendered;
                                }
                                change
                            }
                        };
                        region_reads = Some(change);
                    } else {
                        whole = false;
                    }
                    if let Some(sites) = sites {
                        let (change, rendered) = region
                            .finish_windows::<DATA, SELECT>(
                                &self.plan,
                                base.expect("window link"),
                                &mut image,
                                outer,
                                turn,
                                sites,
                                &mut region_reads,
                                whole,
                            )
                            .map_err(|e| region_fault(&self.plan, e, &mut refuse))?;
                        if cfg!(test) {
                            runs += rendered;
                        }
                        if !change.is_empty() {
                            region_reads =
                                Some(RegionChange::WithWindows(Box::new((region_reads, change))));
                        }
                    }
                    journal.append(&mut image.journal);
                }
            }
            if let Some(columns) = state.columns::<SELECT>() {
                (columns.store.lines)(turn, &mut journal);
            }
            let live_times = if let Some(lt) = state.live_times.as_deref() {
                let (next, _) = lt.stage(turn, &mut names, state.now_ms, &lt.context)?;
                Some(Box::new(next))
            } else {
                None
            };
            let lines = once(journal);
            self.journal
                .try_reserve(lines.len())
                .map_err(|_| CoreFault::AllocationRefused)?;
            // The host journal records a changed encoded value. A sign change
            // across zero still reaches demand readers.
            let written = candidate
                .written(self.plan.slots.len())
                .filter(|&slot| {
                    state.graph.slots[slot as usize].value != candidate.changes[&(slot as usize)]
                })
                .map(SlotsId)
                .collect();
            let timer_updates = if const { SELECT & crate::TIMERS != 0 } && !state.timers.is_empty()
            {
                timers::gate_step::<DATA>(
                    &self.plan,
                    state,
                    &candidate.changes,
                    Some(&questions),
                    state.now_ms,
                )
                .map_err(|e| refuse(e, CoreFault::InvalidPlan))?
            } else {
                Vec::new()
            };
            let work = if !DATA || (questions.is_empty() && mutation_changes.is_none()) {
                None
            } else {
                Some(state.data.as_mut().ok_or(CoreFault::InvalidPlan)?.prepare(
                    &self.plan,
                    turn,
                    questions,
                    mutation_changes,
                    &|i| data::root_reads(&state.graph, Some(&candidate), i),
                )?)
            };
            // Every write, reader, ticket, cancellation and writer count is staged here.
            before_settlement(turn, state)?;
            if state.validate_dialog_commands {
                for (name, args) in &commands {
                    if name == "showModal" || (name == "close" && !args.is_empty()) {
                        let valid = args.first().and_then(Value::as_str).is_some_and(|id| {
                            turn.has_dialog_target(id, crate::vocab::PropId::Popover as u16)
                        });
                        if !valid {
                            return Err(CoreFault::InvalidPlan);
                        }
                    }
                }
            }
            if !self.plan.route_splits.is_empty() {
                if let Some(geom) = state.split_geometry {
                    let staged_router = self
                        .plan
                        .router
                        .and_then(|slot| candidate.changes.get(&(slot.0 as usize)));
                    splits::apply_column_styles(&self.plan, state, staged_router, turn, geom)?;
                }
            }
            immediate_slate = slate_cand
                .as_mut()
                .and_then(|sc| sc.immediate_continuation.take());
            let effects = (!commands.is_empty()
                || !timer_updates.is_empty()
                || live_times.is_some()
                || slate_cand.is_some())
            .then(|| {
                Box::new(PreparedEffects {
                    commands,
                    timer_updates,
                    live_times,
                    slate: slate_cand,
                })
            });
            Ok((
                Prepared {
                    candidate,
                    region_reads,
                    names,
                    runs,
                    lines,
                    work,
                    effects,
                },
                written,
            ))
        };
        let baked = self.styles.as_ref().and_then(|s| s.values());
        let publish = |turn: &mut Turn<'_>| turn.with_baked_styles(baked, operation);
        let mut collection_refused: Option<String> = None;
        let mut collection_reconcile: Option<u64> = None;
        let result = if let Some(cap) = cap {
            use exact_core::door::{CapabilityClass, Completion};
            self.core.deliver(
                cap.record(),
                Completion {
                    class: CapabilityClass::Resource,
                    seq: None,
                },
                publish,
            )
        } else if let Some(staged) = staged_collection.as_ref() {
            self.core.turn_with_commit_gate(publish, |_| {
                let Some(port) = &port_opt else {
                    collection_refused = Some("no origin collection port attached".into());
                    return Err(CoreFault::InvalidPlan);
                };
                match port.borrow_mut().submit_edit(
                    staged.turn_id,
                    staged.collection,
                    &staged.writes,
                ) {
                    hooks::CollectionEditDelivery::Committed => Ok(()),
                    hooks::CollectionEditDelivery::Refused { reason } => {
                        collection_refused = Some(reason);
                        Err(CoreFault::InvalidPlan)
                    }
                    hooks::CollectionEditDelivery::Reconcile { op } => {
                        collection_reconcile = Some(op);
                        Err(CoreFault::InvalidPlan)
                    }
                }
            })
        } else {
            self.core.turn(publish)
        };
        if let (Some(cap), Some(data)) = (cap, state.data.as_mut()) {
            if matches!(result, Ok(_) | Err(CoreVerdict::Refused(_))) {
                let cause = result.as_ref().err().map(|verdict| {
                    let message = match refusal.as_ref() {
                        Some(
                            ActionError::NonFiniteDerive { name }
                            | ActionError::NonFiniteValue { name },
                        ) => format!("NonFiniteValue {{ name: {name:?} }}"),
                        Some(ActionError::Trap(trap)) => trap.request_message(&self.plan),
                        Some(other) => format!("{other:?}"),
                        None => match verdict {
                            CoreVerdict::Refused(exact_core::RefusalCause::Fault(
                                CoreFault::LayoutRefused(key),
                            )) => format!("{}: {}", key.key(), key.fix()),
                            _ => format!("{verdict:?}"),
                        },
                    };
                    exact_core_data::Failure::new("error", &message, "")
                });
                let outcome = match (&result, &reply_outcome) {
                    (Ok(_), Ok(())) => Ok(()),
                    (Ok(_), Err(msg)) => Err(msg.as_deref()),
                    _ => Err(None),
                };
                data.spent(cap, cause, outcome);
            }
        }
        // Within-session `ReconcileBarrier` (`LLP 1229.002` D5.3): keep draws and last committed
        // snapshot intact; mint a one-shot P14 capability ID for runner delivery.
        if let Some(op) = collection_reconcile {
            if let Some(staged) = staged_collection.take() {
                state.next_reconcile_cap = state.next_reconcile_cap.wrapping_add(1).max(1);
                let cap_id = state.next_reconcile_cap;
                state.pending_reconcile = Some(Box::new(hooks::PendingReconcile {
                    cap_id,
                    cap_taken: false,
                    op,
                    turn_id: staged.turn_id,
                    context: context.clone(),
                    intents: staged.fallback_intents,
                    persist_writes: staged.persist_writes,
                }));
                return Ok(Vec::new());
            }
        }
        if result.is_err() {
            if let (Some(staged), Some(port)) = (&staged_collection, &state.collection_port) {
                port.borrow_mut().rollback_draws(staged.turn_id);
            }
        }
        if let Some(port) = &state.collection_port {
            port.borrow_mut().commit_concluded(result.is_err());
        }
        #[cfg(not(exact_core_no_std))]
        if let Some(hook) = &state.action_hook {
            hook.borrow_mut().commit_concluded(result.is_err());
        }
        if let Some(reason) = collection_refused {
            return Err(ActionError::Trap(Trap::CollectionRefused { reason }));
        }
        let (prepared, mut written) =
            result.map_err(|v| refusal.unwrap_or(ActionError::Core(v)))?;
        state.pending_direct_slots.clear();
        #[cfg(not(exact_core_no_std))]
        {
            if let (Some((resource, value)), Some(data)) = (account_landed, state.data.as_mut()) {
                data.note_account_answer(resource, &value);
            }
        }
        state.last_turn_reset = turn_did_reset;
        state.settled_guard_resources = next_settled_guard_resources;
        let commit =
            || install::<DATA, SELECT>(state, &mut self.mounted, &mut self.journal, prepared);
        #[cfg(test)]
        work_tests::count_install(commit);
        #[cfg(not(test))]
        commit();
        // Apply same-turn `persist` slot writes strictly AFTER durable store commit (`LLP 1229.002` D5.2)!
        if let (Some(staged), Some(port)) = (&staged_collection, &state.collection_port) {
            if !staged.persist_writes.is_empty() {
                port.borrow_mut()
                    .apply_post_commit_persist(&staged.persist_writes);
            }
        }
        if let Some(cont) = immediate_slate.take() {
            self.run_slate_continuation(&mut written, cont);
            written.sort_unstable();
            written.dedup();
        }
        Ok(self.rested(written))
    }
}

fn region_fault(
    plan: &Plan,
    failure: rows::Failure,
    refuse: &mut impl FnMut(ActionError, CoreFault) -> CoreFault,
) -> CoreFault {
    match failure {
        rows::Failure::Trap(trap) => refuse(region_refusal(plan, trap), CoreFault::InvalidPlan),
        rows::Failure::Fault(fault) => fault,
    }
}

/// A region's refusal as its turn reports it. A row slot's refused value is the refusal
/// a root slot's write has, naming the slot: a number that is not finite, or a value of
/// another kind (LLP 1190 C10).
pub(super) fn region_refusal(plan: &Plan, e: Trap) -> ActionError {
    match e {
        Trap::SlotValue { slot, typed } => {
            let cause = if typed {
                exact_core_eval::ValueError::NonFinite
            } else {
                exact_core_eval::ValueError::Type
            };
            ActionError::write(cause, plan.str(plan.slots[slot].name))
        }
        e => ActionError::Trap(e),
    }
}
