//! Explicit `Env = (FrameId, ScopeId, code_owner_def)` + `ReadDomain` PIC
//! bytecode evaluator (`LLP 1228.002` D2.1, `LLP 1227.003` D2.3 / D3).
//!
//! Enforces the normative execution-def rule: every executable site evaluates
//! strictly against its row-owning `code_owner_def` (NEVER the visual
//! `mount_parent`), so `SlotFill` resolves Caller's `slot 0` and `import 0`
//! while `DeriveKind::SlotParam` reads Callee's evaluated `slot_outlets.param_args`.

use super::turn::L1Journal;
use super::FrameArena;
use alloc::vec::Vec;
use exact_core_eval::frame_ops::{lower_pic_body, run_pic, FrameScope};
use exact_core_eval::Trap;
use exact_core_frames_api::{
    ArmOccurrence, ComponentHost, DefId, Env, FrameId, FrameSlotKey, ReadDomain, ScopeId,
};
use exact_plan::pic::DefSlices;
use exact_plan::{Code, DeriveKind, EnvKey, PlanError, TypesId, Value};

struct ArenaEvalScope<'a> {
    arena: &'a mut FrameArena,
    env: Env,
    arm: ArmOccurrence,
    domain: ReadDomain,
    params: &'a [Value],
    journal: Option<&'a mut L1Journal>,
}

impl FrameScope for ArenaEvalScope<'_> {
    fn resolve_str(&self, index: u32, pc: usize) -> Result<&str, Trap> {
        let sid = self
            .arena
            .resolve_str(self.env.code_owner_def, index)
            .ok_or(Trap::Malformed { pc })?;
        self.arena
            .plan
            .strings
            .get(sid.0 as usize)
            .ok_or(Trap::Malformed { pc })
    }

    fn resolve_record_type(&self, index: u32, pc: usize) -> Result<(TypesId, usize), Trap> {
        let tid = self
            .arena
            .resolve_type(self.env.code_owner_def, index)
            .ok_or(Trap::Malformed { pc })?;
        let ty = self
            .arena
            .plan
            .types
            .get(tid.0 as usize)
            .ok_or(Trap::Malformed { pc })?;
        Ok((tid, ty.fields.len as usize))
    }

    fn load_slot(&mut self, local_slot: u32, pc: usize) -> Result<Value, Trap> {
        let key = FrameSlotKey {
            frame: self.env.frame,
            arm_occurrence: self.arm,
            slot: local_slot,
        };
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

    fn store_slot(&mut self, local_slot: u32, value: Value, pc: usize) -> Result<(), Trap> {
        let key = FrameSlotKey {
            frame: self.env.frame,
            arm_occurrence: self.arm,
            slot: local_slot,
        };
        let Some(j) = self.journal.as_deref_mut() else {
            return Err(Trap::WriteNotDeclared {
                pc,
                slot: local_slot,
            });
        };
        // Verify slot exists in `code_owner_def` slice.
        let s = self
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
        j.staged_slots.insert(key, value);
        Ok(())
    }

    fn load_derive(&mut self, local_derive: u32, pc: usize) -> Result<Value, Trap> {
        self.arena
            .eval_derive_in_env(self.env, self.arm, local_derive, self.domain)
            .map_err(|_| Trap::Malformed { pc })
    }

    fn load_resource(
        &mut self,
        _local_resource: u32,
        facet: u8,
        _pc: usize,
    ) -> Result<Value, Trap> {
        match facet {
            1 => Ok(Value::Bool(true)),  // pending
            2 => Ok(Value::Bool(false)), // failed
            3 => Ok(Value::Option(None)),
            4 => Ok(Value::Bool(false)), // current
            _ => Ok(Value::Unit),
        }
    }

    fn load_mutation(
        &mut self,
        _local_mutation: u32,
        facet: u8,
        _pc: usize,
    ) -> Result<Value, Trap> {
        match facet {
            0 | 1 => Ok(Value::Bool(false)),
            _ => Ok(Value::Option(None)),
        }
    }

    fn send(
        &mut self,
        local_mutation: u32,
        str_import: u32,
        args: Vec<Value>,
        pc: usize,
    ) -> Result<(), Trap> {
        let source_name = self.resolve_str(str_import, pc)?.into();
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
            .get(s.mutations.0 + local_mutation as usize)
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
            local_mutation,
            source_name,
            args,
            refreshes,
        });
        Ok(())
    }

    fn refresh(&mut self, local_resource: u32, pc: usize) -> Result<(), Trap> {
        let frame = self.env.frame;
        let lifetime = self
            .arena
            .frame_lifetime(frame)
            .ok_or(Trap::Malformed { pc })?;
        let Some(j) = self.journal.as_deref_mut() else {
            return Err(Trap::Malformed { pc });
        };
        j.staged_refreshes.push((frame, lifetime, local_resource));
        Ok(())
    }

    fn command(&mut self, _str_import: u32, _args: Vec<Value>, _pc: usize) -> Result<(), Trap> {
        Ok(())
    }

    fn collection_write(
        &mut self,
        local_site: u16,
        payload: Value,
        pc: usize,
    ) -> Result<Value, Trap> {
        let s = self
            .arena
            .slices
            .get(self.env.code_owner_def.0 as usize)
            .ok_or(Trap::Malformed { pc })?;
        let cw = self
            .arena
            .plan
            .collection_writes
            .get(s.collection_writes.0 + local_site as usize)
            .ok_or(Trap::Malformed { pc })?;
        let col_global = if self.env.code_owner_def.is_root() {
            cw.collection.0
        } else {
            *self
                .arena
                .imports
                .get(self.env.code_owner_def.0 as usize)
                .and_then(|i| i.collections.get(cw.collection.0 as usize))
                .ok_or(Trap::Malformed { pc })?
        };
        let Some(j) = self.journal.as_deref_mut() else {
            return Err(Trap::Malformed { pc });
        };
        // Enforce the 8-write cap across the full synchronous emit call path (LLP 1227.003 D1.4).
        if j.staged_collection_writes.len() >= 8 {
            return Err(Trap::CollectionRefused {
                reason: "collection write cap (8) exceeded across synchronous emit chain".into(),
            });
        }
        let seq = j.staged_collection_writes.len() as u32;
        let ret = if cw.verb == exact_plan::CollectionWriteVerb::Add {
            let key = alloc::format!("{:016x}{:016x}", self.env.frame.0 as u64, seq as u64);
            Value::str(&key)
        } else {
            Value::Unit
        };
        j.staged_collection_writes
            .push(super::turn::StagedCollectionWrite {
                owner_frame: self.env.frame,
                collection: col_global,
                site_group: cw.site_group,
                verb: cw.verb,
                payload,
            });
        Ok(ret)
    }

    fn collection_status(&mut self, _packed: u16, _pc: usize) -> Result<Value, Trap> {
        Ok(Value::Bool(false))
    }

    fn load_env(&self, key: EnvKey, _pc: usize) -> Result<Value, Trap> {
        Ok(self.arena.host_env[key as usize].clone())
    }

    fn load_param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        self.params
            .get(index as usize)
            .cloned()
            .ok_or(Trap::BadParam { pc, index })
    }

    fn load_item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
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
    pub(crate) fn initialize_frame_slots(&mut self, frame: FrameId) -> Result<(), PlanError> {
        let def = self
            .frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .map(|f| f.def)
            .unwrap_or(DefId::ROOT);
        let s = self.slices[def.0 as usize];
        let count = DefSlices::len(s.slots);
        let env = Env::new(frame, ScopeId::ROOT, def);
        for li in 0..count {
            let slot_row = self.plan.slots[s.slots.0 + li].clone();
            if slot_row.owner.is_some() {
                continue;
            }
            let init_val = self
                .eval_code_in_env(
                    env,
                    ArmOccurrence::NONE,
                    slot_row.init,
                    ReadDomain::Confirmed,
                    &[],
                )
                .unwrap_or(Value::Unit);
            if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
                f.slots
                    .insert((ArmOccurrence::NONE, li as u32), init_val.clone());
                f.initial_slots
                    .insert((ArmOccurrence::NONE, li as u32), init_val);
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
        let bytes = self.plan.code_in_def(env.code_owner_def.0, code).to_vec();
        let steps = lower_pic_body(&bytes).map_err(|_| Trap::Malformed { pc: 0 })?;
        let mut scope = ArenaEvalScope {
            arena: self,
            env,
            arm,
            domain,
            params,
            journal: None,
        };
        run_pic(&steps, &mut scope)
    }

    /// Evaluate a turn body inside an active cross-frame [`L1Journal`].
    pub(crate) fn eval_turn_in_env(
        &mut self,
        env: Env,
        arm: ArmOccurrence,
        code: Code,
        params: &[Value],
        journal: &mut L1Journal,
    ) -> Result<Value, Trap> {
        let bytes = self.plan.code_in_def(env.code_owner_def.0, code).to_vec();
        let steps = lower_pic_body(&bytes).map_err(|_| Trap::Malformed { pc: 0 })?;
        let mut scope = ArenaEvalScope {
            arena: self,
            env,
            arm,
            // Handlers ALWAYS read Confirmed state (never Optimistic preview overlays)!
            domain: ReadDomain::Confirmed,
            params,
            journal: Some(journal),
        };
        run_pic(&steps, &mut scope)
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
        let s = self
            .slices
            .get(env.code_owner_def.0 as usize)
            .copied()
            .ok_or(Trap::Malformed { pc: 0 })?;
        let d_row = self
            .plan
            .derives
            .get(s.derives.0 + local_derive as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc: 0 })?;

        match d_row.kind {
            DeriveKind::Prop => {
                // Re-evaluate the caller's argument expression in the requested `ReadDomain`
                // so view reads (`Optimistic`) observe parent's optimistic overlay while
                // handler reads (`Confirmed`) observe parent's confirmed base state!
                let caller = self
                    .frames
                    .get(env.frame.0 as usize)
                    .and_then(|o| o.as_ref())
                    .and_then(|f| f.caller.clone())
                    .ok_or(Trap::Malformed { pc: 0 })?;
                let cs = self.slices[caller.caller_def.0 as usize];
                let use_row =
                    &self.plan.component_uses[cs.component_uses.0 + caller.use_local_idx as usize];
                let arg_local = use_row.args.start + local_derive;
                if arg_local < use_row.args.start + use_row.args.len {
                    let arg_code = self.plan.args[cs.args.0 + arg_local as usize].expr;
                    let caller_env =
                        Env::new(caller.caller_frame, ScopeId::ROOT, caller.caller_def);
                    return self.eval_code_in_env(
                        caller_env,
                        ArmOccurrence::NONE,
                        arg_code,
                        domain,
                        &[],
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
                    .ok_or(Trap::Malformed { pc: 0 })
            }
            DeriveKind::Context => {
                // Resolve context ordinal from `def_imports` `ImportKind::Context` (or local index).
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
                // Fallback to declared default body on the context derive.
                self.eval_code_in_env(env, arm, d_row.body, domain, &[])
            }
            DeriveKind::SlotParam => {
                // Read projected callee `slot_outlet.param_args` value bound into `env.scope`.
                let def_row = self.plan.pic_defs.get(env.code_owner_def.0 as usize);
                let sp_idx = def_row.map_or(0, |d| local_derive.saturating_sub(d.contexts_end));
                self.frames
                    .get(env.frame.0 as usize)
                    .and_then(|o| o.as_ref())
                    .and_then(|f| f.slot_param_scopes.get(&env.scope))
                    .and_then(|vals| vals.get(sp_idx as usize))
                    .cloned()
                    .ok_or(Trap::BadScope {
                        pc: 0,
                        depth: sp_idx as u16,
                    })
            }
            DeriveKind::Ordinary | DeriveKind::SharingThunk | DeriveKind::EventGuard => {
                self.eval_code_in_env(env, arm, d_row.body, domain, &[])
            }
        }
    }

    /// Evaluate a `SlotFill` body strictly in **Caller's** `code_owner_def` and
    /// `caller_frame` while feeding Callee's evaluated `slot_outlets.param_args`
    /// into `projected_scope` (`LLP 1228.002` D2.1).
    ///
    /// Guarantees Caller's `LoadSlot(0)` and `Str(0)` resolve strictly against
    /// Caller's frame and Caller's `def_imports`, NEVER Callee's!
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

        // 1. Evaluate Callee's `slot_outlet.param_args` in Callee's frame & code_owner_def.
        let callee_s = self.slices[callee_def.0 as usize];
        let outlet = self
            .plan
            .slot_outlets
            .get(callee_s.slot_outlets.0 + callee_outlet_local_idx as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc: 0 })?;
        let callee_env = Env::new(callee_frame, ScopeId::ROOT, callee_def);
        let mut evaluated_params = Vec::with_capacity(outlet.param_args.len as usize);
        for arg_id in outlet.param_args.iter() {
            let arg_code = self.plan.args[callee_s.args.0 + arg_id.0 as usize].expr;
            let v =
                self.eval_code_in_env(callee_env, ArmOccurrence::NONE, arg_code, domain, &[])?;
            evaluated_params.push(v);
        }

        // 2. Bind evaluated callee slot params into a fresh projected scope on Caller.
        let scope_id = ScopeId(self.next_scope);
        self.next_scope += 1;
        if let Some(Some(cf)) = self.frames.get_mut(caller_frame.0 as usize) {
            cf.slot_param_scopes.insert(scope_id, evaluated_params);
        }

        // 3. Evaluate the fill expression strictly in Caller's `code_owner_def` & `caller_frame`!
        let caller_env = Env::new(caller_frame, scope_id, caller_def);
        let result = self.eval_code_in_env(caller_env, ArmOccurrence::NONE, fill_expr, domain, &[]);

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
