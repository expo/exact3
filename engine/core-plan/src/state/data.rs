use super::*;
use exact_core_data::{
    cell, Capability, Events, Issued, IssuedHttp, MutationEffects, Question, TicketState,
};
use exact_core_eval::ResourcePart::{self, Failed, Pending};

pub(super) fn sources(
    state: &mut State,
    core: &mut CoreSession,
    mutations: usize,
) -> Result<(), String> {
    if let Some(data) = &state.data {
        for index in 0..data.resources() {
            for value in [
                data.stand_in(index).clone(),
                Value::Bool(false),
                Value::Bool(false),
            ] {
                state
                    .graph
                    .source(core, value)
                    .map_err(|e| format!("{e:?}"))?;
            }
        }
    }
    for _ in 0..mutations * 2 {
        state
            .graph
            .source(core, Value::Bool(false))
            .map_err(|e| format!("{e:?}"))?;
    }
    Ok(())
}

pub(super) fn mutation_cell(start: usize, index: usize, failed: bool) -> usize {
    start + index * 2 + usize::from(failed)
}

pub(super) fn stage_mutations(
    state: &State,
    turn: &mut Turn<'_>,
    candidate: &mut Candidate<Value>,
    affected: &mut BTreeSet<usize>,
    mutations: &MutationEffects,
) -> Result<(), CoreFault> {
    for &(index, pending, failed) in &mutations.flags {
        for (is_failed, value) in [(false, pending), (true, failed)] {
            candidate.stage(
                &state.graph,
                turn,
                mutation_cell(state.mutation_start, index, is_failed),
                Value::Bool(value),
                affected,
                exact_core_eval::equivalent,
            )?;
        }
    }
    Ok(())
}

pub(super) fn ask(
    plan: &Plan,
    state: &State,
    resource: usize,
    scope: &mut dyn Scope,
    force: bool,
) -> Result<Option<Question>, Trap> {
    let data = state.data.as_ref().ok_or(Trap::Malformed { pc: 0 })?;
    data.ask(
        resource,
        plan,
        state.run.ok_or(Trap::Malformed { pc: 0 })?,
        scope,
        force,
    )
}

pub(super) fn boot_question(
    plan: &Plan,
    state: &mut State,
    changes: &BTreeMap<usize, Value>,
    questions: &mut BTreeMap<usize, Question>,
    resource: usize,
) -> Result<(), String> {
    let mut scope = Image::<true>::new(state, changes);
    let question = ask(plan, state, resource, &mut scope, false)
        .map_err(|e| format!("resource {resource}: {e:?}"))?;
    let reads = scope.reads;
    if let Some(question) = question {
        state.graph.slots[cell(plan, resource, Pending)].value = Value::Bool(question.pending());
        state.graph.slots[cell(plan, resource, Failed)].value = Value::Bool(question.failed());
        questions.insert(resource, question);
    }
    state
        .data
        .as_mut()
        .expect("selected resources")
        .bind(resource, state.graph.bindings.len());
    state.graph.subscribe(Binding {
        target: Destination::Resource(resource),
        body: Vec::new(),
        reads,
    });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stage_flags(
    plan: &Plan,
    state: &State,
    turn: &mut Turn<'_>,
    candidate: &mut Candidate<Value>,
    affected: &mut BTreeSet<usize>,
    resource: usize,
    pending: bool,
    failed: bool,
) -> Result<(), CoreFault> {
    for (part, value) in [(Pending, pending), (Failed, failed)] {
        candidate.stage(
            &state.graph,
            turn,
            cell(plan, resource, part),
            Value::Bool(value),
            affected,
            exact_core_eval::equivalent,
        )?;
    }
    Ok(())
}

pub(super) fn stage_reply(
    plan: &Plan,
    state: &State,
    turn: &mut Turn<'_>,
    candidate: &mut Candidate<Value>,
    affected: &mut BTreeSet<usize>,
    resource: usize,
    value: Option<Value>,
) -> Result<(), CoreFault> {
    stage_flags(
        plan,
        state,
        turn,
        candidate,
        affected,
        resource,
        false,
        value.is_none(),
    )?;
    if let Some(value) = value {
        candidate.stage(
            &state.graph,
            turn,
            cell(plan, resource, ResourcePart::Value),
            value,
            affected,
            exact_core_eval::equivalent,
        )?;
    }
    Ok(())
}

/// The committed writes at the carrier boundary. A continuation is a second turn and can
/// refuse after the mutation result has committed.
#[derive(Debug)]
pub struct Delivered {
    /// Whether the answer itself committed, before any follow-up turns.
    pub answer_committed: bool,
    pub writes: Vec<SlotsId>,
    pub refused: Option<(Option<ActionsId>, ActionError)>,
}

impl<const SELECT: u8> Session<'_, true, SELECT> {
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn retained_work(&self) -> Option<String> {
        self.state
            .as_ref()?
            .data
            .as_ref()
            .map(|d| d.retained_work())
    }

    pub fn resource_value(&self, index: usize) -> Option<&Value> {
        let state = self.state.as_ref()?;
        self.plan.resources.get(index)?;
        Some(&state.graph.slots[cell(self.plan, index, ResourcePart::Value)].value)
    }
    pub fn work_state(&self, cap: Capability) -> TicketState {
        self.state
            .as_ref()
            .and_then(|state| state.data.as_ref())
            .map_or(TicketState::Unknown, |data| data.state(cap))
    }

    pub fn take_calls(&mut self) -> Vec<Issued> {
        self.state
            .as_mut()
            .and_then(|state| state.data.as_mut())
            .map_or_else(Vec::new, |data| data.take_calls())
    }

    pub fn take_http(&mut self) -> Vec<IssuedHttp> {
        self.state
            .as_mut()
            .and_then(|state| state.data.as_mut())
            .map_or_else(Vec::new, |data| data.take_http())
    }

    /// The target of a live capability, from its issuing record.
    pub fn work_target(&self, cap: Capability) -> Option<exact_core_data::Target> {
        self.state.as_ref()?.data.as_ref()?.target(cap)
    }

    pub fn is_http(&self, cap: Capability) -> bool {
        let data = self.state.as_ref().and_then(|state| state.data.as_ref());
        data.zip(self.work_target(cap))
            .is_some_and(|(data, target)| data.is_http(target))
    }

    /// A reply decoded against the value its resource holds.
    pub fn decode_http(&self, cap: Capability, body: &[u8]) -> Option<Value> {
        let target = self.work_target(cap)?;
        let held = match target {
            exact_core_data::Target::Resource(index) => self.resource_value(index),
            _ => None,
        };
        self.state
            .as_ref()?
            .data
            .as_ref()?
            .decode(self.plan, target, body, held)
    }

    pub fn take_cancelled(&mut self) -> Vec<u64> {
        self.state
            .as_mut()
            .and_then(|state| state.data.as_mut())
            .map_or_else(Vec::new, |data| data.take_cancelled())
    }

    pub fn work_events(&mut self) -> Events {
        self.state
            .as_mut()
            .and_then(|state| state.data.as_mut())
            .map_or_else(Events::default, |data| data.take_events())
    }

    /// The result type from the issuing record of a live app call.
    pub fn call_type(&self, cap: Capability) -> Option<exact_plan::TypesId> {
        let data = self.state.as_ref()?.data.as_ref()?;
        let target = data.target(cap)?;
        (!data.is_http(target)).then(|| data.reply_type(self.plan, target))
    }

    /// Waiting sends exclude the in-flight head.
    pub fn queued(&self, index: usize) -> usize {
        self.state
            .as_ref()
            .and_then(|s| s.data.as_ref())
            .filter(|_| index < self.plan.mutations.len())
            .map_or(0, |d| d.waiting(index))
    }

    pub fn due(&self) -> Option<(f64, crate::Due)> {
        self.state.as_ref()?.data.as_ref()?.due()
    }

    /// Visit each eligible item through the cutoff. The visitor runs the item and returns
    /// whether it committed. A refusing mutation keeps its next arm for the next pass.
    pub fn visit_due(
        &mut self,
        through: f64,
        mut visit: impl FnMut(&mut Self, f64, crate::Due) -> bool,
    ) {
        let mut deferred = Vec::new();
        while let Some((at, due)) = self.due().filter(|(at, _)| *at <= through) {
            if !visit(self, at, due) {
                let index = match due {
                    crate::Due::Queue(i) | crate::Due::Then(i) => i,
                };
                let book = self.state.as_mut().unwrap().data.as_mut().unwrap();
                if book.defer(index, true) {
                    deferred.push(index);
                }
            }
        }
        if !deferred.is_empty() {
            let book = self.state.as_mut().unwrap().data.as_mut().unwrap();
            for i in deferred {
                book.defer(i, false);
            }
        }
    }

    /// Run the first due action or queue head in its own transaction.
    pub fn run_due(&mut self) -> Result<Vec<SlotsId>, ActionError> {
        let Some((at, due)) = self.due() else {
            return Ok(vec![]);
        };
        if SELECT & crate::SCHEDULED != 0 && self.state.as_ref().is_some_and(|s| s.schedule) {
            scheduled::step(self, at, due)
        } else {
            Err(ActionError::Core(CoreVerdict::Refused(
                exact_core::RefusalCause::Fault(CoreFault::InvalidPlan),
            )))
        }
    }

    /// Settle the answer at the delivery clock. Schedulers observe its committed work
    /// through `due` and can run it separately.
    pub fn settle_answer(
        &mut self,
        cap: Capability,
        value: Option<Value>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        let receipt = self.settle_reply(cap, value, |_, _| Ok(()))?;
        receipt.refused.map_or(Ok(receipt.writes), |(_, e)| Err(e))
    }

    /// Land the reply at the sampled delivery time. A refused reservation leaves both
    /// the clock and the capability available for retry.
    pub fn deliver_at(
        &mut self,
        cap: Capability,
        value: Option<Value>,
        now: Option<f64>,
    ) -> Result<Delivered, ActionError> {
        if SELECT & crate::SCHEDULED != 0 && self.state.as_ref().is_some_and(|s| s.schedule) {
            return scheduled::deliver(self, cap, value, now);
        }
        self.sampled(now, ActionError::MissingRouter, |s| {
            s.settle_reply(cap, value, |_, _| Ok(()))
        })
    }

    /// A delivery's outcome. A host recording writes on a refused continuation also reads
    /// the committed answer from `deliver_at`.
    pub fn settle_work(
        &mut self,
        cap: Capability,
        value: Option<Value>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        let receipt = self.deliver_at(cap, value, None)?;
        receipt.refused.map_or(Ok(receipt.writes), |(_, e)| Err(e))
    }

    pub(super) fn settle_reply(
        &mut self,
        cap: Capability,
        value: Option<Value>,
        before_settlement: impl FnOnce(&mut Turn<'_>, &State) -> Result<(), CoreFault>,
    ) -> Result<Delivered, ActionError> {
        let before = self.core.outcomes().len();
        let result = self.settle_with_reply(
            &Context::default(),
            |_, _| Ok(ActionIntents::default()),
            before_settlement,
            Some((cap, value)),
        );
        match result {
            Ok(writes) => Ok(Delivered {
                writes,
                refused: None,
                answer_committed: true,
            }),
            Err(error) => {
                if self.core.outcomes().len() == before
                    || !matches!(self.work_state(cap), TicketState::Consumed)
                {
                    return Err(error);
                }
                // A second refusal leaves the spent ticket's failure pending for a later turn.
                let Ok(writes) = self.settle(
                    &Context::default(),
                    |_, _| Ok(ActionIntents::default()),
                    |_, _| Ok(()),
                ) else {
                    return Err(error);
                };
                Ok(Delivered {
                    writes,
                    refused: Some((None, error)),
                    answer_committed: false,
                })
            }
        }
    }
}
