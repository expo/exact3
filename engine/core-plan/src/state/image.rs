use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;

pub(super) struct Image<'a, const DATA: bool> {
    pub(super) journal: Vec<String>,
    pub(super) context: Context<Value>,
    pub(super) state: &'a State,
    pub(super) deriving: u32,
    pub(super) questions: Option<&'a BTreeMap<usize, exact_core_data::Question>>,
    pub(super) changes: &'a BTreeMap<usize, Value>,
    pub(super) reads: BTreeSet<usize>,
    pub(super) params: &'a [Value],
    pub(super) allowed: Option<(&'a Plan, exact_plan::WritesRange)>,
    pub(super) writes: Vec<(SlotsId, Value)>,
    pub(super) refresh: BTreeSet<usize>,
    pub(super) sends: Vec<exact_core_data::Send>,
    pub(super) commands: Vec<(String, Vec<Value>)>,
    pub(super) did_reset: bool,
    pub(super) collection_writes: Vec<exact_core_eval::CollectionWriteIntent>,
    pub(super) collection_turn_id: u64,
    pub(super) collection_draw_order: u16,
    pub(super) slate_candidate: Option<&'a slate_runtime::SlateCandidate>,
}

impl<'a, const DATA: bool> Image<'a, DATA> {
    pub(super) fn new(state: &'a State, changes: &'a BTreeMap<usize, Value>) -> Self {
        Self {
            state,
            context: Default::default(),
            deriving: u32::MAX,
            questions: None,
            journal: Vec::new(),
            changes,
            reads: BTreeSet::new(),
            params: &[],
            allowed: None,
            writes: Vec::new(),
            refresh: BTreeSet::new(),
            sends: Vec::new(),
            commands: Vec::new(),
            did_reset: false,
            collection_writes: Vec::new(),
            collection_turn_id: 0,
            collection_draw_order: 0,
            slate_candidate: None,
        }
    }
}

impl<const DATA: bool> Scope for Image<'_, DATA> {
    fn note_route_reset(&mut self) {
        self.did_reset = true;
    }
    #[cfg(not(exact_core_no_std))]
    fn geometry(
        &mut self,
        op: exact_plan::Stdlib,
        args: &[Value],
        pc: usize,
    ) -> Result<Value, Trap> {
        hooks::eval_geometry(&self.state.geometry_frames, op, args, pc)
    }
    fn reads(&mut self) -> Option<&mut BTreeSet<usize>> {
        Some(&mut self.reads)
    }
    fn mutation(&mut self, index: usize, failed: bool, pc: usize) -> Result<Value, Trap> {
        if !DATA {
            return Ok(Value::Bool(false));
        }
        if failed {
            return Ok(Value::Bool(matches!(
                self.mutation_failure(index, pc)?,
                Value::Option(Some(_))
            )));
        }
        let cell = data::mutation_cell(self.state.mutation_start, index, false);
        self.state
            .graph
            .read(cell, self.changes, &mut self.reads)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }

    fn resource_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        if !DATA {
            return Err(Trap::Malformed { pc });
        }
        let cell = self
            .state
            .data
            .as_ref()
            .and_then(|d| d.failure_cell(index))
            .ok_or(Trap::Malformed { pc })?;
        self.state
            .graph
            .read(cell, self.changes, &mut self.reads)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }

    fn mutation_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        if !DATA {
            return Err(Trap::Malformed { pc });
        }
        let cell = data::mutation_cell(self.state.mutation_start, index, true);
        self.state
            .graph
            .read(cell, self.changes, &mut self.reads)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }

    fn send(
        &mut self,
        index: usize,
        source: exact_plan::StrId,
        args: Vec<Value>,
        pc: usize,
    ) -> Result<(), Trap> {
        if !DATA
            || self.state.data.is_none()
            || !self.allowed.is_some_and(|(plan, writes)| {
                let slot = plan.mutations[index].slot;
                writes.iter().any(|id| plan.write(id).slot == slot)
            })
        {
            return Err(Trap::Malformed { pc });
        }
        let key = if let Some((plan, _)) = self.allowed {
            if let Some(key_steps) = self
                .state
                .slate
                .as_deref()
                .and_then(|s| s.sends.get(index))
                .and_then(|s| s.key_steps.as_deref())
            {
                let mut key_scope = Image::<DATA>::new(self.state, self.changes);
                key_scope.context = self.context.clone();
                key_scope.params = &args;
                let key_val = eval(self.state.run, key_steps, plan, &mut key_scope)?;
                Some(slate_runtime::canonical_key_str(&key_val))
            } else {
                None
            }
        } else {
            None
        };
        self.sends.push(exact_core_data::Send {
            pc,
            index,
            source,
            args,
            key,
        });
        Ok(())
    }
    fn command(
        &mut self,
        name: exact_plan::StrId,
        args: Vec<Value>,
        pc: usize,
    ) -> Result<(), Trap> {
        let Some((plan, _)) = self.allowed else {
            return Err(Trap::Malformed { pc });
        };
        self.commands.push((plan.str(name).to_owned(), args));
        Ok(())
    }
    fn collection_write(&mut self, site: u16, payload: Value, pc: usize) -> Result<Value, Trap> {
        hooks::eval_collection_write(
            self.allowed.map(|(p, _)| p),
            &self.state.collection_port,
            self.collection_turn_id,
            &mut self.collection_draw_order,
            &mut self.collection_writes,
            site,
            payload,
            pc,
        )
    }
    fn collection_status(&mut self, packed: u16, pc: usize) -> Result<Value, Trap> {
        hooks::eval_collection_status(&self.state.collection_port, packed, pc)
    }
    fn refresh(&mut self, index: usize, pc: usize) -> Result<(), Trap> {
        if !DATA || self.allowed.is_none() {
            return Err(Trap::Malformed { pc });
        }
        self.refresh.insert(index);
        Ok(())
    }
    fn refuse(&mut self, intent: &str, message: &str) {
        self.journal
            .push(format!("router {intent} refused: {message}"));
    }
    fn param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        self.params
            .get(index as usize)
            .cloned()
            .ok_or(Trap::BadParam { pc, index })
    }
    fn store(&mut self, slot: SlotsId, value: Value, pc: usize) -> Result<(), Trap> {
        if !self
            .allowed
            .is_some_and(|(p, range)| range.iter().any(|id| p.write(id).slot == slot))
        {
            return Err(Trap::WriteNotDeclared { pc, slot: slot.0 });
        }
        if self.state.graph.slots[slot.0 as usize].cell.is_none()
            && self.context.owner_slot(slot.0).is_none()
        {
            return Err(Trap::BadScope { pc, depth: 0 });
        }
        #[cfg(not(exact_core_no_std))]
        if let Some(action) = self.state.running_action.get() {
            self.state
                .last_write_pcs
                .borrow_mut()
                .push((slot, (u64::from(action) << 32) | pc as u64));
        }
        self.writes.push((slot, value));
        Ok(())
    }
    fn clock(&mut self) -> Option<f64> {
        self.reads.insert(self.state.graph.clock_source());
        Some(self.state.now_ms)
    }
    fn routes(&self) -> Option<&exact_core_eval::routes::Routes> {
        self.state.routes.as_ref()
    }
    fn slot(&mut self, id: SlotsId, pc: usize) -> Result<Value, Trap> {
        let graph = &self.state.graph;
        let index = id.0 as usize;
        if graph.slots.get(index).is_some_and(|s| s.cell.is_none()) {
            return self
                .context
                .owner_slot(id.0)
                .map(|(_, v)| v.clone())
                .ok_or(Trap::BadScope { pc, depth: 0 });
        }
        let value = graph
            .read(index, self.changes, &mut self.reads)
            .cloned()
            .ok_or(Trap::Malformed { pc })?;
        #[cfg(not(exact_core_no_std))]
        if !self.changes.contains_key(&index) {
            if let Some((_, direct)) = self
                .state
                .pending_direct_slots
                .iter()
                .find(|(slot, _)| *slot == id)
            {
                return Ok(direct.clone());
            }
        }
        Ok(value)
    }
    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.context
            .bound(depth)
            .cloned()
            .ok_or(Trap::BadScope { pc, depth })
    }
    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.context
            .item(depth)
            .map(|(v, _)| v.clone())
            .ok_or(Trap::BadScope { pc, depth })
    }
    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.context
            .item(depth)
            .map(|(_, i)| Value::Number(i as f64))
            .ok_or(Trap::BadScope { pc, depth })
    }
    fn executable(&self, id: u32) -> Option<alloc::rc::Rc<[Step]>> {
        self.state.executable.get(&id).cloned()
    }
    fn cut(&self, region: Option<u32>) -> Option<u16> {
        self.context.cut(region)
    }
    fn derive(&mut self, i: u32, pc: usize) -> Result<Value, Trap> {
        let derived = self
            .state
            .derives
            .get(i as usize)
            .and_then(Option::as_ref)
            .ok_or(Trap::Malformed { pc })?;
        if i > self.deriving && derived.alias.is_some() {
            // The graph reserves a source per derive. An alias uses its original
            // slot, leaving the last reserved source free to record this wait.
            self.reads.insert(self.state.graph.clock_source() - 1);
        }
        self.slot(derived.slot, pc)
    }
    fn resource(
        &mut self,
        i: u32,
        part: exact_core_eval::ResourcePart,
        pc: usize,
    ) -> Result<Value, Trap> {
        if !DATA {
            return Err(Trap::Malformed { pc });
        }
        let plan = self.state.data.as_ref().ok_or(Trap::Malformed { pc })?;
        let cell =
            u32::try_from(plan.cell(i as usize, part)).map_err(|_| Trap::Malformed { pc })?;
        let value = self.slot(SlotsId(cell), pc)?;
        if matches!(part, exact_core_eval::ResourcePart::Value) {
            if let Some(items) = plan.aggregate(
                i as usize,
                self.questions.and_then(|q| q.get(&(i as usize))),
            ) {
                return Ok(items.clone());
            }
        }
        Ok(value)
    }

    fn resource_phase(&mut self, i: u32, kind: u8, pc: usize) -> Result<Value, Trap> {
        if !DATA {
            return Err(Trap::Malformed { pc });
        }
        let slate = self.state.slate.as_deref().ok_or(Trap::Malformed { pc })?;
        let load = self
            .slate_candidate
            .and_then(|c| c.load(slate, i as usize))
            .or_else(|| slate.loads.get(i as usize))
            .ok_or(Trap::Malformed { pc })?;
        let _ = self
            .state
            .graph
            .read(load.state_cell, self.changes, &mut self.reads);
        load.phase(kind)
            .map(Value::Bool)
            .ok_or(Trap::Malformed { pc })
    }

    fn load_resource_current(&mut self, i: u32, pc: usize) -> Result<Value, Trap> {
        if !DATA {
            return Err(Trap::Malformed { pc });
        }
        let slate = self.state.slate.as_deref().ok_or(Trap::Malformed { pc })?;
        let load = self
            .slate_candidate
            .and_then(|c| c.load(slate, i as usize))
            .or_else(|| slate.loads.get(i as usize))
            .ok_or(Trap::Malformed { pc })?;
        let _ = self
            .state
            .graph
            .read(load.state_cell, self.changes, &mut self.reads);
        Ok(match &load.payload {
            Some(v) => Value::some(v.clone()),
            None => Value::NONE,
        })
    }

    fn mutation_phase(&mut self, i: u32, kind: u8, pc: usize) -> Result<Value, Trap> {
        if !DATA {
            return Err(Trap::Malformed { pc });
        }
        let index = i as usize;
        let slate = self.state.slate.as_deref().ok_or(Trap::Malformed { pc })?;
        let send = self
            .slate_candidate
            .and_then(|c| c.send(slate, index))
            .or_else(|| slate.sends.get(index))
            .ok_or(Trap::Malformed { pc })?;
        let _ = self
            .state
            .graph
            .read(send.state_cell, self.changes, &mut self.reads);
        let (active_keys, waiting_keys) = self
            .slate_candidate
            .and_then(|c| c.send_queues.get(&index))
            .cloned()
            .unwrap_or_else(|| {
                self.state
                    .data
                    .as_ref()
                    .map_or((Vec::new(), Vec::new()), |d| {
                        let (_, a, w) = d.mutation_queue_state(index);
                        (a, w)
                    })
            });
        let held_keys = match self.slate_candidate {
            Some(c) => c.held_send_keys(slate, index),
            None => slate.held_send_keys(index),
        };
        send.phase(kind, &active_keys, &waiting_keys, &held_keys)
            .map(Value::Bool)
            .ok_or(Trap::Malformed { pc })
    }

    fn mutation_phase_keyed(
        &mut self,
        i: u32,
        kind: u8,
        key: Value,
        pc: usize,
    ) -> Result<Value, Trap> {
        if !DATA {
            return Err(Trap::Malformed { pc });
        }
        let index = i as usize;
        let slate = self.state.slate.as_deref().ok_or(Trap::Malformed { pc })?;
        let send = self
            .slate_candidate
            .and_then(|c| c.send(slate, index))
            .or_else(|| slate.sends.get(index))
            .ok_or(Trap::Malformed { pc })?;
        let _ = self
            .state
            .graph
            .read(send.state_cell, self.changes, &mut self.reads);
        let (active_keys, waiting_keys) = self
            .slate_candidate
            .and_then(|c| c.send_queues.get(&index))
            .cloned()
            .unwrap_or_else(|| {
                self.state
                    .data
                    .as_ref()
                    .map_or((Vec::new(), Vec::new()), |d| {
                        let (_, a, w) = d.mutation_queue_state(index);
                        (a, w)
                    })
            });
        let held_keys = match self.slate_candidate {
            Some(c) => c.held_send_keys(slate, index),
            None => slate.held_send_keys(index),
        };
        let key_str = slate_runtime::canonical_key_str(&key);
        send.phase_keyed(kind, &key_str, &active_keys, &waiting_keys, &held_keys)
            .map(Value::Bool)
            .ok_or(Trap::Malformed { pc })
    }
}
