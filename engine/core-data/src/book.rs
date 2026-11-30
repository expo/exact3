use super::*;
use exact_plan::SlotsId;
use std::any::Any;

pub struct MutationEffects {
    pub flags: Vec<(usize, bool, bool)>,
    pub value: Option<(SlotsId, Value)>,
    pub refresh: Vec<usize>,
    prepared: Box<dyn Any>,
}

/// The implementation is named only by a selected source link. Prepared
/// work crosses back into the same book after the core seals the turn.
pub trait Book {
    #[cfg(debug_assertions)]
    fn retained_work(&self) -> String;
    fn resources(&self) -> usize;
    fn due(&self) -> Option<(f64, Due)>;
    fn set_follow(&mut self, index: usize, armed: bool, now: f64);
    fn defer(&mut self, index: usize, deferred: bool) -> bool;
    fn waiting(&self, index: usize) -> usize;
    fn stand_in(&self, index: usize) -> &Value;
    fn binding(&self, index: usize) -> usize;
    fn bind(&mut self, index: usize, binding: usize);
    fn cell(&self, index: usize, part: ResourcePart) -> usize;
    fn ask(
        &self,
        index: usize,
        plan: &Plan,
        run: Run,
        scope: &mut dyn Scope,
        force: bool,
    ) -> Result<Option<Question>, Trap>;
    fn state(&self, cap: Capability) -> TicketState;
    /// The target of a live capability, from its issuing record.
    fn target(&self, cap: Capability) -> Option<Target>;
    fn is_http(&self, target: Target) -> bool;
    /// The type a reply to this target settles: the resource's or the mutation's.
    fn reply_type(&self, plan: &Plan, target: Target) -> TypesId;
    /// The reply to `target`, decoded against `held`, the value a resource holds.
    fn decode(
        &self,
        plan: &Plan,
        target: Target,
        body: &[u8],
        held: Option<&Value>,
    ) -> Option<Value>;
    fn take_calls(&mut self) -> Vec<Issued>;
    fn take_http(&mut self) -> Vec<IssuedHttp>;
    fn take_cancelled(&mut self) -> Vec<u64>;
    fn take_events(&mut self) -> Events;
    fn reserve_failure(&mut self) -> Result<(), CoreFault>;
    fn pending_failures(&self) -> &[(Target, u64)];
    fn settled_failures(&mut self);
    fn spent(&mut self, cap: Capability, refused: bool);
    fn mutations(
        &self,
        plan: &Plan,
        sends: Vec<Send>,
        writes: &[(SlotsId, Value)],
        head: Option<usize>,
        landed: Option<(Capability, Option<Value>)>,
    ) -> Result<Option<MutationEffects>, CoreFault>;
    fn prepare(
        &mut self,
        plan: &Plan,
        turn: &mut Turn<'_>,
        questions: BTreeMap<usize, Question>,
        mutations: Option<MutationEffects>,
    ) -> Result<Box<dyn Any>, CoreFault>;
    fn install(&mut self, prepared: Box<dyn Any>, now: f64);
}

impl<const SENDS: bool, const CALLS: bool> Book for Data<SENDS, CALLS> {
    #[cfg(debug_assertions)]
    fn retained_work(&self) -> String {
        let live: BTreeMap<_, _> = self.live.iter().collect();
        format!("tickets {} {live:?} retired {:?} pending {:?} sent {} mutations {:?} due {:?} writers {:?}",
            self.next,self.retired.iter().collect::<Vec<_>>(),self.pending_failures,self.sent,self.mutations,self.due(),self.refresh_writers)
    }

    fn due(&self) -> Option<(f64, Due)> {
        if SENDS {
            Data::due(self)
        } else {
            None
        }
    }
    fn set_follow(&mut self, index: usize, armed: bool, now: f64) {
        if SENDS {
            Data::set_follow(self, index, armed, now);
        }
    }
    fn defer(&mut self, index: usize, deferred: bool) -> bool {
        SENDS && Data::defer(self, index, deferred)
    }
    fn waiting(&self, index: usize) -> usize {
        if SENDS {
            Data::waiting(self, index)
        } else {
            0
        }
    }
    fn resources(&self) -> usize {
        self.resources.len()
    }

    fn stand_in(&self, index: usize) -> &Value {
        &self.resources[index].placeholder
    }

    fn binding(&self, index: usize) -> usize {
        self.resources[index].binding
    }

    fn bind(&mut self, index: usize, binding: usize) {
        self.resources[index].binding = binding;
    }

    fn cell(&self, index: usize, part: ResourcePart) -> usize {
        Data::cell(self, index, part)
    }

    fn ask(
        &self,
        index: usize,
        plan: &Plan,
        run: Run,
        scope: &mut dyn Scope,
        force: bool,
    ) -> Result<Option<Question>, Trap> {
        self.resources[index].ask(plan, run, scope, force)
    }

    fn state(&self, cap: Capability) -> TicketState {
        Data::state(self, cap)
    }

    fn is_http(&self, target: Target) -> bool {
        match target {
            Target::Resource(index) => self.resources[index].is_http(),
            Target::Mutation { fetch, .. } => fetch.is_some(),
        }
    }

    fn target(&self, cap: Capability) -> Option<Target> {
        Data::target(self, cap)
    }

    fn reply_type(&self, plan: &Plan, target: Target) -> TypesId {
        match target {
            Target::Resource(index) => self.resources[index].ty,
            Target::Mutation { index, .. } => plan.mutations[index].ty,
        }
    }

    fn decode(
        &self,
        plan: &Plan,
        target: Target,
        body: &[u8],
        held: Option<&Value>,
    ) -> Option<Value> {
        match target {
            Target::Resource(index) => self.resources[index].decode(plan, body, held),
            Target::Mutation { index, fetch } => self.decode_mutation(plan, index, fetch?, body),
        }
    }

    fn take_calls(&mut self) -> Vec<Issued> {
        Data::take_calls(self)
    }

    fn take_http(&mut self) -> Vec<IssuedHttp> {
        Data::take_http(self)
    }

    fn take_cancelled(&mut self) -> Vec<u64> {
        Data::take_cancelled(self)
    }

    fn take_events(&mut self) -> Events {
        Data::take_events(self)
    }

    fn reserve_failure(&mut self) -> Result<(), CoreFault> {
        Data::reserve_failure(self)
    }

    fn pending_failures(&self) -> &[(Target, u64)] {
        Data::pending_failures(self)
    }

    fn settled_failures(&mut self) {
        Data::settled_failures(self);
    }

    fn spent(&mut self, cap: Capability, refused: bool) {
        Data::spent(self, cap, refused);
    }

    fn mutations(
        &self,
        plan: &Plan,
        sends: Vec<Send>,
        writes: &[(SlotsId, Value)],
        head: Option<usize>,
        landed: Option<(Capability, Option<Value>)>,
    ) -> Result<Option<MutationEffects>, CoreFault> {
        if !SENDS {
            return Ok(None);
        }
        let assigned: std::collections::BTreeSet<_> = writes
            .iter()
            .filter_map(|(id, _)| self.mutation_by_slot.get(id).copied())
            .collect();
        if assigned.is_empty()
            && head.is_none()
            && sends.is_empty()
            && landed.is_none()
            && !self
                .pending_failures()
                .iter()
                .any(|(t, _)| matches!(t, Target::Mutation { .. }))
        {
            return Ok(None);
        }
        let mut changes = Data::mutations(self, plan, sends, assigned, head, landed)?;
        let flags = changes.flags().collect();
        let value = changes.value.take();
        let refresh = changes.refresh.clone();
        Ok(Some(MutationEffects {
            flags,
            value,
            refresh,
            prepared: Box::new(changes),
        }))
    }

    fn prepare(
        &mut self,
        plan: &Plan,
        turn: &mut Turn<'_>,
        questions: BTreeMap<usize, Question>,
        mutations: Option<MutationEffects>,
    ) -> Result<Box<dyn Any>, CoreFault> {
        let bits = if let Some(mutations) = mutations {
            *mutations
                .prepared
                .downcast::<MutationChanges>()
                .map_err(|_| CoreFault::InvalidPlan)?
        } else {
            MutationChanges::default()
        };
        Ok(Box::new(Data::prepare(self, plan, turn, questions, bits)?))
    }

    fn install(&mut self, prepared: Box<dyn Any>, now: f64) {
        Data::install(
            self,
            *prepared
                .downcast::<Prepared>()
                .expect("same source work book"),
            now,
        );
    }
}
