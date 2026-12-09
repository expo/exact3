//! Unified `exact_core_eval` execution adapter for PIC `ComponentDef`s
//! (`LLP 1228.002` D2.1, `LLP 1227.003` D2.3 / D3, `LLP 1229.003` D3.2 / D4.1–D4.2).
//!
//! Enforces the normative execution-def rule: every executable site evaluates
//! strictly against its row-owning `code_owner_def` (NEVER the visual
//! `mount_parent`), so `SlotFill` resolves Caller's `slot 0` and `import 0`
//! while `DeriveKind::SlotParam` reads Callee's evaluated `slot_outlets.param_args`.
//! Executes through the single `exact_core_eval::run_with_fuel` kernel with
//! shared `Fuel`, full `calls::resolve_call` roster, `LoadIndex`/`LoadBound`,
//! and synchronous `Opcode::Emit` re-entry.

use super::store::FrameLoadPhase;
use super::turn::L1Journal;
use super::FrameArena;
use alloc::rc::Rc;
use alloc::vec::Vec;
use exact_core_eval::{
    check_value, run_with_fuel, Fuel, ResourcePart, Scope, Step, Trap, ValueError,
};
use exact_core_frames_api::{
    ArmOccurrence, ComponentHost, EmitOutcome, Env, FrameId, FrameSlotKey, ReadDomain, ScopeId,
};
use exact_plan::pic::DefSlices;
use exact_plan::{Code, DeriveKind, EnvKey, Plan, SlotsId, StrId, Value, WritesRange};

struct ArenaEvalScope<'a> {
    arena: &'a mut FrameArena,
    env: Env,
    arm: ArmOccurrence,
    domain: ReadDomain,
    params: &'a [Value],
    allowed_writes: Option<WritesRange>,
    journal: Option<&'a mut L1Journal>,
    in_init: bool,
    emit_depth: usize,
}

impl Scope for ArenaEvalScope<'_> {
    fn is_pic_def(&self) -> bool {
        true
    }

    fn unicode_scalar_order(&self) -> bool {
        true
    }

    fn clock(&mut self) -> Option<f64> {
        Some(self.arena.now_ms)
    }

    fn resolve_str<'a>(&'a self, plan: &'a Plan, index: u32, pc: usize) -> Result<&'a str, Trap> {
        let sid = self
            .arena
            .resolve_str(self.env.code_owner_def, index)
            .ok_or(Trap::Malformed { pc })?;
        plan.strings
            .get(sid.0 as usize)
            .ok_or(Trap::Malformed { pc })
    }

    fn resolve_record_arity(&self, plan: &Plan, index: u32, pc: usize) -> Result<usize, Trap> {
        let tid = self
            .arena
            .resolve_type(self.env.code_owner_def, index)
            .ok_or(Trap::Malformed { pc })?;
        plan.types
            .get(tid.0 as usize)
            .map(|t| t.fields.len as usize)
            .ok_or(Trap::Malformed { pc })
    }

    fn resolve_slot_len(&self, _plan: &Plan) -> usize {
        self.arena
            .slices
            .get(self.env.code_owner_def.0 as usize)
            .map_or(0, |s| DefSlices::len(s.slots))
    }

    fn resolve_derive_len(&self, _plan: &Plan) -> usize {
        self.arena
            .slices
            .get(self.env.code_owner_def.0 as usize)
            .map_or(0, |s| DefSlices::len(s.derives))
    }

    fn resolve_resource_len(&self, _plan: &Plan) -> usize {
        self.arena
            .slices
            .get(self.env.code_owner_def.0 as usize)
            .map_or(0, |s| DefSlices::len(s.resources))
    }

    fn resolve_mutation_len(&self, _plan: &Plan) -> usize {
        self.arena
            .slices
            .get(self.env.code_owner_def.0 as usize)
            .map_or(0, |s| DefSlices::len(s.mutations))
    }

    fn resolve_str_len(&self, plan: &Plan) -> usize {
        if self.env.code_owner_def.is_root() {
            plan.strings.len()
        } else {
            self.arena
                .imports
                .get(self.env.code_owner_def.0 as usize)
                .map_or(0, |i| i.strs.len())
        }
    }

    fn executable(&self, _id: u32) -> Option<Rc<[Step]>> {
        None
    }

    fn cut(&self, _region: Option<u32>) -> Option<u16> {
        Some(0)
    }

    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        let local_slot = slot.0;
        let key = FrameSlotKey {
            frame: self.env.frame,
            arm_occurrence: self.arm,
            slot: local_slot,
        };
        if self.domain == ReadDomain::Optimistic {
            // Unified `guard_domain = fold_by_OpId(confirmed ⊕ staged_slots)` (`LLP 1229.002` D3.2).
            if let Some(opt) = self
                .arena
                .frames
                .get(self.env.frame.0 as usize)
                .and_then(|o| o.as_ref())
                .and_then(|f| f.folded_optimistic_slot(&(self.arm, local_slot)))
            {
                return Ok(opt.clone());
            }
            if let Some(j) = self.journal.as_deref() {
                if let Some(staged) = j.staged_slots.get(&key) {
                    return Ok(staged.clone());
                }
            }
            return self
                .arena
                .read_frame_slot(self.env.frame, self.arm, local_slot, ReadDomain::Confirmed)
                .map_err(|_| Trap::BadScope {
                    pc,
                    depth: local_slot as u16,
                });
        }
        if let Some(j) = self.journal.as_deref() {
            if let Some(staged) = j.staged_slots.get(&key) {
                return Ok(staged.clone());
            }
        }
        self.arena
            .read_frame_slot(self.env.frame, self.arm, local_slot, self.domain)
            .map_err(|_| Trap::BadScope {
                pc,
                depth: local_slot as u16,
            })
    }

    fn store(&mut self, slot: SlotsId, value: Value, pc: usize) -> Result<(), Trap> {
        let local_slot = slot.0;
        let key = FrameSlotKey {
            frame: self.env.frame,
            arm_occurrence: self.arm,
            slot: local_slot,
        };
        if self.journal.is_none() {
            return Err(Trap::WriteNotDeclared {
                pc,
                slot: local_slot,
            });
        }
        let s = *self
            .arena
            .slices
            .get(self.env.code_owner_def.0 as usize)
            .ok_or(Trap::Malformed { pc })?;
        if (local_slot as usize) >= DefSlices::len(s.slots) {
            return Err(Trap::WriteNotDeclared {
                pc,
                slot: local_slot,
            });
        }
        // Enforce declared `actions.writes` (`LLP 1229.003` D4.2).
        if let Some(writes) = self.allowed_writes {
            let declared = writes.iter().any(|wid| {
                self.arena
                    .plan
                    .writes
                    .get(s.writes.0 + wid.0 as usize)
                    .is_some_and(|w| w.slot == slot)
            });
            if !declared {
                return Err(Trap::WriteNotDeclared {
                    pc,
                    slot: local_slot,
                });
            }
        }
        // Enforce slot type & finiteness check (`LLP 1229.003` D4.2).
        let slot_row = self
            .arena
            .plan
            .slots
            .get(s.slots.0 + local_slot as usize)
            .ok_or(Trap::WriteNotDeclared {
                pc,
                slot: local_slot,
            })?;
        let resolved_ty = self
            .arena
            .resolve_type(self.env.code_owner_def, slot_row.ty.0)
            .ok_or(Trap::Malformed { pc })?;
        if let Err(err) = check_value(&self.arena.plan, resolved_ty, &value, false) {
            return Err(Trap::SlotValue {
                slot: local_slot as usize,
                typed: matches!(err, ValueError::NonFinite),
            });
        }
        let j = self.journal.as_deref_mut().expect("checked");
        j.staged_slots.insert(key, value);
        Ok(())
    }

    fn eval_derive_with_fuel(
        &mut self,
        index: u32,
        fuel: &mut Fuel,
        depth: usize,
        pc: usize,
    ) -> Result<Value, Trap> {
        let env = self.env;
        let arm = self.arm;
        let domain = self.domain;
        let in_init = self.in_init;
        let emit_depth = self.emit_depth;
        self.arena.eval_derive_in_env_with_fuel(
            env,
            arm,
            index,
            domain,
            fuel,
            depth,
            in_init,
            emit_depth,
            self.journal.as_deref_mut(),
            pc,
        )
    }

    fn resource(&mut self, index: u32, part: ResourcePart, pc: usize) -> Result<Value, Trap> {
        let s = self
            .arena
            .slices
            .get(self.env.code_owner_def.0 as usize)
            .ok_or(Trap::Malformed { pc })?;
        if (index as usize) >= DefSlices::len(s.resources) {
            return Err(Trap::Malformed { pc });
        }
        let state = self.arena.frame_resource_state(self.env.frame, index);
        Ok(match part {
            ResourcePart::Value => state
                .and_then(|r| r.current.clone())
                .unwrap_or(Value::Option(None)),
            ResourcePart::Pending => Value::Bool(state.map_or(true, |r| r.is_loading())),
            ResourcePart::Failed => {
                Value::Bool(state.is_some_and(|r| matches!(r.phase, FrameLoadPhase::Failed(_))))
            }
            ResourcePart::Current => return self.current_resource(index, pc),
        })
    }

    fn current_resource(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        let s = self
            .arena
            .slices
            .get(self.env.code_owner_def.0 as usize)
            .ok_or(Trap::Malformed { pc })?;
        if (index as usize) >= DefSlices::len(s.resources) {
            return Err(Trap::Malformed { pc });
        }
        let has = self
            .arena
            .frame_resource_state(self.env.frame, index)
            .is_some_and(|r| r.has_current());
        Ok(Value::Bool(has))
    }

    fn resource_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        let s = self
            .arena
            .slices
            .get(self.env.code_owner_def.0 as usize)
            .ok_or(Trap::Malformed { pc })?;
        if index >= DefSlices::len(s.resources) {
            return Err(Trap::Malformed { pc });
        }
        Ok(
            match self
                .arena
                .frame_resource_state(self.env.frame, index as u32)
                .and_then(|r| r.err().cloned())
            {
                Some(e) => Value::some(e),
                None => Value::Option(None),
            },
        )
    }

    fn mutation(&mut self, index: usize, failed: bool, pc: usize) -> Result<Value, Trap> {
        let s = self
            .arena
            .slices
            .get(self.env.code_owner_def.0 as usize)
            .ok_or(Trap::Malformed { pc })?;
        if index >= DefSlices::len(s.mutations) {
            return Err(Trap::Malformed { pc });
        }
        let state = self
            .arena
            .frame_mutation_state(self.env.frame, index as u32);
        Ok(Value::Bool(if failed {
            state.is_some_and(|m| m.is_failed())
        } else {
            state.is_some_and(|m| m.is_pending())
        }))
    }

    fn mutation_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        let s = self
            .arena
            .slices
            .get(self.env.code_owner_def.0 as usize)
            .ok_or(Trap::Malformed { pc })?;
        if index >= DefSlices::len(s.mutations) {
            return Err(Trap::Malformed { pc });
        }
        Ok(
            match self
                .arena
                .frame_mutation_state(self.env.frame, index as u32)
                .and_then(|m| m.failure().cloned())
            {
                Some(e) => Value::some(e),
                None => Value::Option(None),
            },
        )
    }

    fn send(
        &mut self,
        index: usize,
        source: StrId,
        args: Vec<Value>,
        pc: usize,
    ) -> Result<(), Trap> {
        let sid = self
            .arena
            .resolve_str(self.env.code_owner_def, source.0)
            .ok_or(Trap::Malformed { pc })?;
        let source_name = self
            .arena
            .plan
            .strings
            .get(sid.0 as usize)
            .ok_or(Trap::Malformed { pc })?
            .into();
        let def = self.env.code_owner_def;
        let frame = self.env.frame;
        let lifetime = self
            .arena
            .frame_lifetime(frame)
            .ok_or(Trap::Malformed { pc })?;
        let s = self
            .arena
            .slices
            .get(def.0 as usize)
            .ok_or(Trap::Malformed { pc })?;
        let mut_row = self
            .arena
            .plan
            .mutations
            .get(s.mutations.0 + index)
            .ok_or(Trap::Malformed { pc })?;
        let mut refreshes = Vec::new();
        for rr in mut_row.refreshes.iter() {
            if let Some(rf) = self
                .arena
                .plan
                .mutation_refreshes
                .get(s.mutation_refreshes.0 + rr.0 as usize)
            {
                refreshes.push(rf.resource.0);
            }
        }
        let Some(j) = self.journal.as_deref_mut() else {
            return Err(Trap::Malformed { pc });
        };
        j.staged_sends.push(super::turn::StagedSend {
            owner_frame: frame,
            owner_lifetime: lifetime,
            owner_def: def,
            local_mutation: index as u32,
            source_name,
            args,
            refreshes,
        });
        Ok(())
    }

    fn refresh(&mut self, resource: usize, pc: usize) -> Result<(), Trap> {
        let frame = self.env.frame;
        let lifetime = self
            .arena
            .frame_lifetime(frame)
            .ok_or(Trap::Malformed { pc })?;
        let Some(j) = self.journal.as_deref_mut() else {
            return Err(Trap::Malformed { pc });
        };
        j.staged_refreshes.push((frame, lifetime, resource as u32));
        Ok(())
    }

    fn command(&mut self, name: StrId, args: Vec<Value>, pc: usize) -> Result<(), Trap> {
        let sid = self
            .arena
            .resolve_str(self.env.code_owner_def, name.0)
            .ok_or(Trap::Malformed { pc })?;
        let cmd_name = self
            .arena
            .plan
            .strings
            .get(sid.0 as usize)
            .ok_or(Trap::Malformed { pc })?
            .into();
        let Some(j) = self.journal.as_deref_mut() else {
            return Err(Trap::Malformed { pc });
        };
        j.staged_commands.push((self.env.frame, cmd_name, args));
        Ok(())
    }

    fn collection_write(&mut self, site: u16, payload: Value, pc: usize) -> Result<Value, Trap> {
        let Some(j) = self.journal.as_deref_mut() else {
            return Err(Trap::Malformed { pc });
        };
        let def = self.env.code_owner_def;
        let arena = &*self.arena;
        crate::state::hooks::eval_collection_write_in_def(
            &arena.plan,
            def.0,
            |local_col| arena.resolve_collection(def, local_col),
            |local_ty| arena.resolve_type(def, local_ty),
            &arena.collection_port,
            j.collection_turn_id,
            &mut j.collection_draw_order,
            &mut j.staged_collection_writes,
            site,
            payload,
            pc,
        )
    }

    fn collection_status(&mut self, packed: u16, pc: usize) -> Result<Value, Trap> {
        crate::state::hooks::eval_collection_status(&self.arena.collection_port, packed, pc)
    }

    fn load_env(&self, key: EnvKey, _pc: usize) -> Result<Value, Trap> {
        Ok(self.arena.host_env[key as usize].clone())
    }

    fn load_session_slot(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        let global_slot = self
            .arena
            .resolve_session_slot(self.env.code_owner_def, index)
            .ok_or(Trap::Malformed { pc })?;
        if let Some(j) = self.journal.as_deref() {
            if let Some(staged) = j.staged_session_slots.get(&global_slot) {
                return Ok(staged.clone());
            }
        }
        self.arena
            .session_slots
            .get(&global_slot)
            .cloned()
            .ok_or(Trap::BadScope {
                pc,
                depth: index as u16,
            })
    }

    fn store_session_slot(&mut self, index: u32, value: Value, pc: usize) -> Result<(), Trap> {
        let Some(j) = self.journal.as_deref_mut() else {
            return Err(Trap::WriteNotDeclared { pc, slot: index });
        };
        let global_slot = self
            .arena
            .resolve_session_slot(self.env.code_owner_def, index)
            .ok_or(Trap::Malformed { pc })?;
        j.staged_session_slots.insert(global_slot, value);
        Ok(())
    }

    fn emit_event(
        &mut self,
        event_idx: u16,
        args: Vec<Value>,
        fuel: &mut Fuel,
        pc: usize,
    ) -> Result<EmitOutcome, Trap> {
        let Some(j) = self.journal.as_deref_mut() else {
            return Err(Trap::Malformed { pc });
        };
        self.arena.dispatch_emit_in_journal(
            self.env.frame,
            event_idx as u32,
            &args,
            fuel,
            self.emit_depth,
            pc,
            j,
        )
    }

    fn param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        self.params
            .get(index as usize)
            .cloned()
            .ok_or(Trap::BadParam { pc, index })
    }

    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.arena
            .frames
            .get(self.env.frame.0 as usize)
            .and_then(|o| o.as_ref())
            .and_then(|f| f.captured_indices.get(depth as usize).copied())
            .map(|i| Value::Number(i as f64))
            .ok_or(Trap::BadScope { pc, depth })
    }

    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.arena
            .frames
            .get(self.env.frame.0 as usize)
            .and_then(|o| o.as_ref())
            .and_then(|f| f.captured_bounds.get(depth as usize))
            .cloned()
            .ok_or(Trap::BadScope { pc, depth })
    }

    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        // Read captured caller lexical binders (`LLP 1227.003` D3.2).
        self.arena
            .frames
            .get(self.env.frame.0 as usize)
            .and_then(|o| o.as_ref())
            .and_then(|f| f.caller.as_ref())
            .and_then(|c| c.captured_locals.get(depth as usize))
            .cloned()
            .ok_or(Trap::BadScope { pc, depth })
    }
}

impl FrameArena {
    /// Initialize all frame-root slots of `frame` using its def's `slots[i].init` bodies.
    /// Evaluates `LoadDerive` **uncached** and propagates all traps/type errors (`LLP 1229.003` D3.3 / D4.2).
    pub(crate) fn initialize_frame_slots(&mut self, frame: FrameId) -> Result<(), Trap> {
        let def = self
            .frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .map(|f| f.def)
            .ok_or(Trap::Malformed { pc: 0 })?;
        let s = *self
            .slices
            .get(def.0 as usize)
            .ok_or(Trap::Malformed { pc: 0 })?;
        let count = DefSlices::len(s.slots);
        let env = Env::new(frame, ScopeId::ROOT, def);
        let mut fuel = Fuel::default();
        for li in 0..count {
            let slot_row = self.plan.slots[s.slots.0 + li].clone();
            if slot_row.owner.is_some() {
                continue;
            }
            let init_val = self.eval_code_with_fuel(
                env,
                ArmOccurrence::NONE,
                slot_row.init,
                ReadDomain::Confirmed,
                &[],
                None,
                None,
                &mut fuel,
                0,
                true,
                0,
            )?;
            let resolved_ty = self
                .resolve_type(def, slot_row.ty.0)
                .ok_or(Trap::Malformed { pc: 0 })?;
            if let Err(err) = check_value(&self.plan, resolved_ty, &init_val, false) {
                return Err(Trap::SlotValue {
                    slot: li,
                    typed: matches!(err, ValueError::NonFinite),
                });
            }
            if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
                f.slots
                    .insert((ArmOccurrence::NONE, li as u32), init_val.clone());
                f.initial_slots
                    .insert((ArmOccurrence::NONE, li as u32), init_val);
            }
        }
        // Initialize frame-owned default resource/mutation state maps cleanly.
        let n_res = DefSlices::len(s.resources);
        let n_mut = DefSlices::len(s.mutations);
        if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
            for r in 0..n_res {
                f.resources.entry(r as u32).or_default();
            }
            for m in 0..n_mut {
                let cap = match self
                    .plan
                    .mutations
                    .get(s.mutations.0 + m)
                    .map(|row| row.mode)
                {
                    Some(exact_plan::MutationMode::Queue) => 16,
                    _ => 0,
                };
                f.mutations
                    .entry(m as u32)
                    .or_insert_with(|| super::store::FrameMutationState {
                        cap,
                        ..Default::default()
                    });
            }
        }
        Ok(())
    }

    /// Evaluate a def-relative bytecode body strictly in `env` (`code_owner_def`!) and `domain`.
    pub fn eval_code_in_env(
        &mut self,
        env: Env,
        arm: ArmOccurrence,
        code: Code,
        domain: ReadDomain,
        params: &[Value],
    ) -> Result<Value, Trap> {
        let mut fuel = Fuel::default();
        self.eval_code_with_fuel(
            env, arm, code, domain, params, None, None, &mut fuel, 0, false, 0,
        )
    }

    /// Evaluate a turn body inside an active cross-frame [`L1Journal`], threading shared [`Fuel`]
    /// and synchronous `emit_depth`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn eval_turn_in_env(
        &mut self,
        env: Env,
        arm: ArmOccurrence,
        code: Code,
        params: &[Value],
        allowed_writes: Option<WritesRange>,
        journal: &mut L1Journal,
        fuel: &mut Fuel,
        emit_depth: usize,
    ) -> Result<Value, Trap> {
        self.eval_code_with_fuel(
            env,
            arm,
            code,
            // Handlers ALWAYS read Confirmed state (never Optimistic preview overlays)!
            ReadDomain::Confirmed,
            params,
            allowed_writes,
            Some(journal),
            fuel,
            0,
            false,
            emit_depth,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn eval_code_with_fuel(
        &mut self,
        env: Env,
        arm: ArmOccurrence,
        code: Code,
        domain: ReadDomain,
        params: &[Value],
        allowed_writes: Option<WritesRange>,
        journal: Option<&mut L1Journal>,
        fuel: &mut Fuel,
        depth: usize,
        in_init: bool,
        emit_depth: usize,
    ) -> Result<Value, Trap> {
        let steps = self.lower_body(env.code_owner_def, code)?;
        let plan = self.plan.clone();
        let mut scope = ArenaEvalScope {
            arena: self,
            env,
            arm,
            domain,
            params,
            allowed_writes,
            journal,
            in_init,
            emit_depth,
        };
        run_with_fuel(&steps, &plan, &mut scope, fuel, depth, 0)
    }

    /// Evaluate a def-local derive (`Prop`, `Context`, `SlotParam`, `Ordinary`, or `EventGuard`)
    /// strictly against `env.code_owner_def` and `domain` (`LLP 1227.003` D2.3 / D3).
    pub fn eval_derive_in_env(
        &mut self,
        env: Env,
        arm: ArmOccurrence,
        local_derive: u32,
        domain: ReadDomain,
    ) -> Result<Value, Trap> {
        let mut fuel = Fuel::default();
        self.eval_derive_in_env_with_fuel(
            env,
            arm,
            local_derive,
            domain,
            &mut fuel,
            0,
            false,
            0,
            None,
            0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn eval_derive_in_env_with_fuel(
        &mut self,
        env: Env,
        arm: ArmOccurrence,
        local_derive: u32,
        domain: ReadDomain,
        fuel: &mut Fuel,
        depth: usize,
        in_init: bool,
        emit_depth: usize,
        journal: Option<&mut L1Journal>,
        pc: usize,
    ) -> Result<Value, Trap> {
        let s = self
            .slices
            .get(env.code_owner_def.0 as usize)
            .copied()
            .ok_or(Trap::Malformed { pc })?;
        if (local_derive as usize) >= DefSlices::len(s.derives) {
            return Err(Trap::Malformed { pc });
        }
        let d_row = self
            .plan
            .derives
            .get(s.derives.0 + local_derive as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc })?;

        match d_row.kind {
            DeriveKind::Prop => {
                let caller = self
                    .frames
                    .get(env.frame.0 as usize)
                    .and_then(|o| o.as_ref())
                    .and_then(|f| f.caller.clone())
                    .ok_or(Trap::Malformed { pc })?;
                let cs = *self
                    .slices
                    .get(caller.caller_def.0 as usize)
                    .ok_or(Trap::Malformed { pc })?;
                if (caller.use_local_idx as usize) >= DefSlices::len(cs.component_uses) {
                    return Err(Trap::Malformed { pc });
                }
                let use_row = self
                    .plan
                    .component_uses
                    .get(cs.component_uses.0 + caller.use_local_idx as usize)
                    .ok_or(Trap::Malformed { pc })?;
                let arg_local = use_row.args.start + local_derive;
                if arg_local < use_row.args.start + use_row.args.len {
                    let arg_code = self
                        .plan
                        .args
                        .get(cs.args.0 + arg_local as usize)
                        .ok_or(Trap::Malformed { pc })?
                        .expr;
                    let caller_env =
                        Env::new(caller.caller_frame, ScopeId::ROOT, caller.caller_def);
                    return self.eval_code_with_fuel(
                        caller_env,
                        ArmOccurrence::NONE,
                        arg_code,
                        domain,
                        &[],
                        None,
                        journal,
                        fuel,
                        depth,
                        in_init,
                        emit_depth,
                    );
                }
                if domain == ReadDomain::Optimistic {
                    if let Some(v) = caller
                        .optimistic_props
                        .as_ref()
                        .and_then(|m| m.get(&local_derive))
                    {
                        return Ok(v.clone());
                    }
                }
                caller
                    .confirmed_props
                    .get(local_derive as usize)
                    .cloned()
                    .ok_or(Trap::Malformed { pc })
            }
            DeriveKind::Context => {
                let def_row = self.plan.pic_defs.get(env.code_owner_def.0 as usize);
                let ctx_idx = def_row.map_or(0, |d| local_derive.saturating_sub(d.props_end));
                let context_id = self
                    .imports
                    .get(env.code_owner_def.0 as usize)
                    .and_then(|i| i.contexts.get(ctx_idx as usize).copied())
                    .unwrap_or(ctx_idx as u16);
                let cell = self
                    .frames
                    .get(env.frame.0 as usize)
                    .and_then(|o| o.as_ref())
                    .and_then(|f| f.resolved_contexts.get(&context_id).copied());
                if let Some(cid) = cell {
                    if let Some(v) = self.contexts.read(cid) {
                        return Ok(v.clone());
                    }
                }
                self.eval_code_with_fuel(
                    env,
                    arm,
                    d_row.body,
                    domain,
                    &[],
                    None,
                    journal,
                    fuel,
                    depth,
                    in_init,
                    emit_depth,
                )
            }
            DeriveKind::SlotParam => {
                // Slot-parameter binders are forbidden during root/frame-root `Init` (`1229.003` D3.3).
                if in_init {
                    return Err(Trap::BadScope { pc, depth: 0 });
                }
                let def_row = self.plan.pic_defs.get(env.code_owner_def.0 as usize);
                let sp_idx = def_row.map_or(0, |d| local_derive.saturating_sub(d.contexts_end));
                self.frames
                    .get(env.frame.0 as usize)
                    .and_then(|o| o.as_ref())
                    .and_then(|f| f.slot_param_scopes.get(&env.scope))
                    .and_then(|vals| vals.get(sp_idx as usize))
                    .cloned()
                    .ok_or(Trap::BadScope {
                        pc,
                        depth: sp_idx as u16,
                    })
            }
            DeriveKind::Ordinary | DeriveKind::SharingThunk | DeriveKind::EventGuard => {
                // During `Init`, evaluate `LoadDerive` strictly uncached (`LLP 1229.003` D3.3).
                let cache_eligible = !in_init && journal.is_none();
                let cache_key = (
                    env.frame,
                    arm,
                    local_derive,
                    domain == ReadDomain::Optimistic,
                );
                if cache_eligible {
                    if let Some(cached) = self.derive_cache.get(&cache_key) {
                        return Ok(cached.clone());
                    }
                }
                let val = self.eval_code_with_fuel(
                    env,
                    arm,
                    d_row.body,
                    domain,
                    &[],
                    None,
                    journal,
                    fuel,
                    depth,
                    in_init,
                    emit_depth,
                )?;
                if cache_eligible {
                    self.derive_cache.insert(cache_key, val.clone());
                }
                Ok(val)
            }
        }
    }

    /// Evaluate a `SlotFill` body strictly in **Caller's** `code_owner_def` and
    /// `caller_frame` while feeding Callee's evaluated `slot_outlets.param_args`
    /// into `projected_scope` (`LLP 1228.002` D2.1).
    pub fn eval_slot_fill(
        &mut self,
        caller_frame: FrameId,
        callee_frame: FrameId,
        callee_outlet_local_idx: u32,
        fill_expr: Code,
        domain: ReadDomain,
    ) -> Result<Value, Trap> {
        let caller_def = self
            .frames
            .get(caller_frame.0 as usize)
            .and_then(|o| o.as_ref())
            .map(|f| f.def)
            .ok_or(Trap::Malformed { pc: 0 })?;
        let callee_def = self
            .frames
            .get(callee_frame.0 as usize)
            .and_then(|o| o.as_ref())
            .map(|f| f.def)
            .ok_or(Trap::Malformed { pc: 0 })?;

        let callee_s = *self
            .slices
            .get(callee_def.0 as usize)
            .ok_or(Trap::Malformed { pc: 0 })?;
        if (callee_outlet_local_idx as usize) >= DefSlices::len(callee_s.slot_outlets) {
            return Err(Trap::Malformed { pc: 0 });
        }
        let outlet = self
            .plan
            .slot_outlets
            .get(callee_s.slot_outlets.0 + callee_outlet_local_idx as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc: 0 })?;
        let callee_env = Env::new(callee_frame, ScopeId::ROOT, callee_def);
        let mut evaluated_params = Vec::with_capacity(outlet.param_args.len as usize);
        let mut fuel = Fuel::default();
        for arg_id in outlet.param_args.iter() {
            let arg_code = self
                .plan
                .args
                .get(callee_s.args.0 + arg_id.0 as usize)
                .ok_or(Trap::Malformed { pc: 0 })?
                .expr;
            let v = self.eval_code_with_fuel(
                callee_env,
                ArmOccurrence::NONE,
                arg_code,
                domain,
                &[],
                None,
                None,
                &mut fuel,
                0,
                false,
                0,
            )?;
            evaluated_params.push(v);
        }

        let scope_id = ScopeId(self.next_scope);
        self.next_scope += 1;
        if let Some(Some(cf)) = self.frames.get_mut(caller_frame.0 as usize) {
            cf.slot_param_scopes.insert(scope_id, evaluated_params);
        }

        let caller_env = Env::new(caller_frame, scope_id, caller_def);
        let result = self.eval_code_with_fuel(
            caller_env,
            ArmOccurrence::NONE,
            fill_expr,
            domain,
            &[],
            None,
            None,
            &mut fuel,
            0,
            false,
            0,
        );

        if let Some(Some(cf)) = self.frames.get_mut(caller_frame.0 as usize) {
            cf.slot_param_scopes.remove(&scope_id);
        }
        result
    }

    /// Evaluate a route `ChromeFill` body in `route_frame`'s `code_owner_def` (`LLP 1228.002` D2.1).
    pub fn eval_chrome_fill(
        &mut self,
        route_frame: FrameId,
        chrome_expr: Code,
        domain: ReadDomain,
    ) -> Result<Value, Trap> {
        let route_def = self
            .frames
            .get(route_frame.0 as usize)
            .and_then(|o| o.as_ref())
            .map(|f| f.def)
            .ok_or(Trap::Malformed { pc: 0 })?;
        let env = Env::new(route_frame, ScopeId::ROOT, route_def);
        self.eval_code_in_env(env, ArmOccurrence::NONE, chrome_expr, domain, &[])
    }
}
