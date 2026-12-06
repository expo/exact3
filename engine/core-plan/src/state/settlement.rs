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
        if SELECT & crate::STATEFUL == 0 {
            return Err(ActionError::MissingRouter);
        }
        let state = self.state.as_mut().ok_or(ActionError::MissingRouter)?;
        let paint_rows = self.styles.as_ref().and_then(|s| s.paint());
        let publish_row =
            crate::field::repeated::<SELECT>(&self.plan, state.columns::<SELECT>(), paint_rows);
        let mut refusal = None;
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
        let operation = |turn: &mut Turn<'_>| {
            let ActionIntents {
                mut writes,
                mut journal,
                mut refresh,
                sends,
                commands,
                head,
            } = writes(&self.plan, state).map_err(|e| refuse(e, CoreFault::InvalidPlan))?;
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
            let mutation_changes = if DATA {
                state
                    .data
                    .as_ref()
                    .map(|data| data.mutations(&self.plan, sends, &writes, head, mutation_reply))
                    .transpose()?
                    .flatten()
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
            // Enforce compiled route guards across both navigation turns and reactive
            // state changes (e.g. sign-out) before router admission and resource settlement.
            enforce_turn_route_guards::<DATA>(&self.plan, state, &mut final_writes);
            // The router's last write wins, as state's does: the route link checks the
            // router the turn commits.
            if !admits(state, &self.plan, &final_writes) {
                return Err(refuse(ActionError::RouterRefused, CoreFault::InvalidPlan));
            }
            let clock = state.graph.clock_source();
            let clock_changed = state.now_ms != state.settled_ms;
            let mut affected = state.graph.clock_readers(clock_changed);
            let mut candidate = Candidate::default();
            let mut questions = BTreeMap::new();
            if let (true, Some(mutations)) = (DATA, &mutation_changes) {
                data::stage_mutations(state, turn, &mut candidate, &mut affected, mutations)?;
            }
            if let (true, Some(data)) = (DATA, &state.data) {
                affected.extend(refresh.iter().map(|&resource| data.binding(resource)));
                for (target, _, cause) in data.pending_failures() {
                    let crate::WorkTarget::Resource(resource) = *target else {
                        continue;
                    };
                    data::stage_reply(
                        &self.plan,
                        state,
                        turn,
                        &mut candidate,
                        &mut affected,
                        resource,
                        Err(cause.clone()),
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

            while let Some(index) = affected.pop_first() {
                runs += 1;
                let binding = &state.graph.bindings[index];
                let mut scope = Image::<DATA>::new(state, &candidate.changes);
                scope.questions = Some(&questions);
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
            let effects = (!commands.is_empty() || !timer_updates.is_empty()).then(|| {
                Box::new(PreparedEffects {
                    commands,
                    timer_updates,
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
                data.spent(cap, cause);
            }
        }
        let (prepared, written) = result.map_err(|v| refusal.unwrap_or(ActionError::Core(v)))?;
        let commit =
            || install::<DATA, SELECT>(state, &mut self.mounted, &mut self.journal, prepared);
        #[cfg(test)]
        work_tests::count_install(commit);
        #[cfg(not(test))]
        commit();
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
