use super::*;

/// Restore a fresh `Vm` from a relocatable `IBS0` snapshot, verifying integrity and the
/// complete bounded heap representation BEFORE installing heap bytes, rebinding external
/// `data_ptr`s, or recompiling live `RegExpCell`s.
pub fn restore_snapshot(bytes: &[u8], config: VmConfig) -> Result<Vm, VmError> {
    if bytes.len() < HEADER_LEN || &bytes[0..4] != SNAPSHOT_MAGIC {
        return Err(VmError::Verify("invalid IBS0 magic".into()));
    }
    let ver = rd_u32_le(bytes, 4);
    if ver != SNAPSHOT_VERSION {
        return Err(VmError::Verify(format!("unsupported IBS0 version {ver}")));
    }
    let expected_checksum = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    let actual_checksum = fnv1a64(&bytes[HEADER_LEN..]);
    if actual_checksum != expected_checksum {
        return Err(VmError::Verify("IBS0 snapshot checksum mismatch".into()));
    }

    let mut r = Reader::new(&bytes[HEADER_LEN..]);
    let locked_down = r.bool_u8()?;
    let rng_state = r.u64()?;

    // 1. Intrinsics
    let intr_len = r.u32()? as usize;
    if intr_len != 64 {
        return Err(VmError::Verify("invalid IBS0 intrinsics table".into()));
    }
    let mut intr_vec = Vec::with_capacity(intr_len);
    for _ in 0..intr_len {
        intr_vec.push(r.ptr()?.raw());
    }
    let intrinsics = Intrinsics::from_u32_slice(&intr_vec)
        .ok_or_else(|| VmError::Verify("invalid IBS0 intrinsics table".into()))?;

    // 2. AtomTable
    let atom_len = r.u32()? as usize;
    let mut atoms = AtomTable::with_capacity(atom_len.min(4096));
    for _ in 0..atom_len {
        let s = r.str()?;
        atoms.push_restored(s, r.ptr()?);
    }

    // 3. SymbolTable
    let sym_len = r.u32()? as usize;
    let mut descriptions = Vec::with_capacity(sym_len.min(1024));
    for _ in 0..sym_len {
        if r.bool_u8()? {
            descriptions.push(Some(r.str()?));
        } else {
            descriptions.push(None);
        }
    }
    let gf_len = r.u32()? as usize;
    let mut global_for = HashMap::with_capacity(gf_len.min(1024));
    let mut registered = HashSet::with_capacity(gf_len.min(1024));
    for _ in 0..gf_len {
        let k = r.str()?;
        let id = SymbolId(r.u32()?);
        global_for.insert(k, id);
        registered.insert(id.0);
    }
    let symbols = SymbolTable {
        descriptions,
        global_for,
        registered,
    };

    // 4. ShapeTable
    let proto_epoch = r.u32()?;
    let frozen_empty_shape = r.u32()?;
    let sh_len = r.u32()? as usize;
    let mut shapes_vec = Vec::with_capacity(sh_len.min(4096));
    for _ in 0..sh_len {
        let id = r.u32()?;
        let parent = r.u32()?;
        let key = r.u32()?;
        let slot = r.u16()?;
        let prop_count = r.u16()?;
        let attrs = r.u8()?;
        let flags = r.u16()?;
        let tlen = r.u32()? as usize;
        let mut transitions = Vec::with_capacity(tlen.min(256));
        for _ in 0..tlen {
            let a = r.u32()?;
            let at = r.u8()?;
            let ch = r.u32()?;
            transitions.push((a, at, ch));
        }
        let prop_map = if (flags & SHAPE_FLAG_DICT) != 0 {
            let mlen = r.u32()? as usize;
            let mut map = crate::shape::FxHashMap::with_capacity_and_hasher(
                mlen.min(1024),
                crate::shape::FxBuildHasher,
            );
            for _ in 0..mlen {
                let k = r.u32()?;
                let pslot = r.u16()?;
                let pattrs = r.u8()?;
                map.insert(
                    k,
                    PropDesc {
                        slot: pslot,
                        attrs: pattrs,
                    },
                );
            }
            Some(Box::new(map))
        } else {
            None
        };
        shapes_vec.push(Shape {
            id,
            parent,
            key,
            slot,
            prop_count,
            attrs,
            flags,
            transitions,
            prop_map,
        });
    }
    let shapes = ShapeTable {
        shapes: shapes_vec,
        proto_epoch,
        frozen_empty_shape,
        mutation_epoch: 0,
        approx_bytes: 0,
        charged_bytes: 0,
    };

    // 5. Heap regions + externals
    let tpl = r.bytes()?;
    let saved_old_start = r.u32()?;
    let old_in_b = r.bool_u8()?;
    let old_bytes = r.bytes()?;
    let ext_len = r.u32()? as usize;
    let mut externals = Vec::with_capacity(ext_len.min(1024));
    for _ in 0..ext_len {
        let live = r.bool_u8()?;
        let data = if live {
            r.bytes()?.to_vec().into_boxed_slice()
        } else {
            Box::new([])
        };
        externals.push(ExternalPayload {
            data,
            marked: live,
            live,
        });
    }

    // 6. Live RegExpCell offsets
    let re_len = r.u32()? as usize;
    let mut regexp_ptrs = Vec::with_capacity(re_len.min(1024));
    for _ in 0..re_len {
        regexp_ptrs.push(r.ptr()?);
    }

    // 7. Embedded `.ibc` modules + materialized per-module string caches
    let mod_count = r.u32()? as usize;
    let active_module = r.u32()?;
    let mut saved_modules = Vec::with_capacity(mod_count.min(64));
    for _ in 0..mod_count {
        let mod_bytes = r.bytes()?;
        let ms_len = r.u32()? as usize;
        let mut mod_strings = Vec::with_capacity(ms_len.min(4096));
        for _ in 0..ms_len {
            mod_strings.push(r.ptr()?);
        }
        saved_modules.push((mod_bytes, mod_strings));
    }

    // 8. Bound callbacks + promise tables
    let ps_len = r.u32()? as usize;
    let mut promise_settled = Vec::with_capacity(ps_len.min(1024));
    for _ in 0..ps_len {
        promise_settled.push(r.bool_u8()?);
    }
    let cr_len = r.u32()? as usize;
    let mut combinator_remaining = Vec::with_capacity(cr_len.min(1024));
    for _ in 0..cr_len {
        combinator_remaining.push(r.u32()?);
    }
    let cb_len = r.u32()? as usize;
    let mut bound_callbacks = Vec::with_capacity(cb_len.min(1024));
    for _ in 0..cb_len {
        let tag = r.u8()?;
        let cb = match tag {
            0 => BoundCallback::PromiseResolve {
                promise: r.ptr()?,
                settled_id: r.u32()?,
            },
            1 => BoundCallback::PromiseReject {
                promise: r.ptr()?,
                settled_id: r.u32()?,
            },
            2 => BoundCallback::PromiseFinally {
                on_finally: Value(r.u64()?),
                is_reject: r.bool_u8()?,
            },
            3 => BoundCallback::PromiseCombStep {
                kind: r.u8()?,
                is_reject: r.bool_u8()?,
                index: r.u32()?,
                out_promise: r.ptr()?,
                results_arr: r.ptr()?,
                counter_id: r.u32()?,
                settled_id: r.u32()?,
            },
            4 => {
                let target = Value(r.u64()?);
                let this_arg = Value(r.u64()?);
                let n = r.u32()? as usize;
                let mut preset_args = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    preset_args.push(Value(r.u64()?));
                }
                BoundCallback::BoundFn {
                    target,
                    this_arg,
                    preset_args,
                }
            }
            5 => BoundCallback::ProxyRevoke { proxy: r.ptr()? },
            6 => BoundCallback::IteratorNext {
                kind: iter_kind_from_u8(r.u8()?)?,
                target: Value(r.u64()?),
                index: r.u32()?,
                clear_epoch: r.u32()?,
                exhausted: r.bool_u8()?,
            },
            _ => {
                return Err(VmError::Verify(format!(
                    "invalid IBS0 BoundCallback tag {tag}"
                )));
            }
        };
        bound_callbacks.push(cb);
    }

    let mut web_slots = [Value::UNDEFINED; 4];
    for ws in &mut web_slots {
        *ws = Value(r.u64()?);
    }
    let abort_signal_atom = r.u32()?;
    let ext_n = r.u32()? as usize;
    let mut ext_natives = Vec::with_capacity(ext_n.min(64));
    for _ in 0..ext_n {
        ext_natives.push((r.u16()?, r.str()?));
    }

    if r.pos != r.data.len() {
        return Err(VmError::Verify("trailing bytes in IBS0 snapshot".into()));
    }

    // Complete pre-install validation of the bounded heap & root graph!
    validate_snapshot_image(
        tpl,
        saved_old_start,
        old_bytes,
        &externals,
        &intrinsics,
        &atoms,
        &shapes,
        &regexp_ptrs,
        &saved_modules,
        active_module,
        &promise_settled,
        &combinator_remaining,
        &bound_callbacks,
        &web_slots,
        abort_signal_atom,
    )?;

    // Construct fresh VM shell and check geometry BEFORE installing heap bytes.
    let want_lockdown = config.lockdown;
    let mut vm = Vm::new_empty(config)?;
    if vm.heap.old_start_for(old_in_b) != saved_old_start {
        return Err(VmError::Verify(format!(
            "IBS0 snapshot heap geometry mismatch: expected old_start={saved_old_start}, got {}",
            vm.heap.old_start_for(old_in_b)
        )));
    }
    vm.heap
        .restore_snapshot_regions(tpl, old_in_b, old_bytes, externals)
        .map_err(|_| VmError::OutOfMemory)?;

    vm.locked_down = locked_down;
    vm.rng_state = rng_state;
    vm.roots.intrinsics = intrinsics;
    vm.roots.atoms = atoms;
    vm.roots.atoms.set_limit(vm.heap.max_heap_bytes);
    vm.wk = crate::vm::WellKnownAtoms::intern_all(&mut vm.roots.atoms);
    vm.sync_atom_aux_bytes().map_err(|_| VmError::OutOfMemory)?;
    vm.symbols = symbols;
    vm.shapes = shapes;
    vm.roots.promise_settled = promise_settled;
    vm.roots.combinator_remaining = combinator_remaining;
    vm.roots.bound_callbacks = bound_callbacks;
    vm.roots.web_slots = web_slots;
    vm.roots.abort_signal_atom = abort_signal_atom;
    crate::host::rebind_snapshot_ext_natives(&mut vm, &ext_natives)?;

    // Recompile only the verified live RegExpCells into the fresh VM's RegExpCache.
    for ptr in regexp_ptrs {
        let (src, flags) = unsafe {
            let c = &*(vm.heap.ptr_to_raw(ptr) as *const RegExpCell);
            (heap_string_to_rust(vm.heap.cage_base(), c.source), c.flags)
        };
        let (compiled_id, _) = vm
            .regexps
            .compile_or_get(&src, flags)
            .map_err(VmError::Verify)?;
        unsafe {
            let c = vm.heap.ptr_to_raw(ptr) as *mut RegExpCell;
            (*c).header = CellHeader::new(CellKind::RegExp, 0, 0, compiled_id);
        }
    }

    if !saved_modules.is_empty() {
        for (mod_bytes, mod_strings) in saved_modules {
            let mid = vm.load_module_id(mod_bytes.to_vec())? as usize;
            vm.roots.mod_strings[mid] = mod_strings;
        }
        vm.activate_module(active_module);
    }

    if want_lockdown && !vm.locked_down {
        vm.lockdown_intrinsics();
    }

    vm.sync_state_from_heap();
    Ok(vm)
}

impl Vm {
    /// Boot a fresh `Vm` directly from a compacted `IBS0` launch snapshot using the given
    /// `max_heap_bytes` cap (skipping intrinsic bootstrap and module top-level init).
    ///
    /// @ref LLP 0003#5-relocatable-offset32-snapshots-cratesibex-vmsrcsnapshotrs — Vm::from_snapshot helper
    pub fn from_snapshot(bytes: &[u8], max_heap_bytes: usize) -> Result<Self, VmError> {
        let cfg = VmConfig {
            max_heap_bytes,
            ..VmConfig::default()
        };
        restore_snapshot(bytes, cfg)
    }

    /// Invoke a global function by name on `globalThis` (with `this = globalThis`) and drain
    /// microtasks before returning its result.
    pub fn call_global(&mut self, name: &str, args: &[Value]) -> Result<Value, VmError> {
        let callee = self.get_global(name);
        if !callee.is_object() {
            return Err(VmError::Thrown(format!(
                "TypeError: global '{name}' is not a function"
            )));
        }
        let this_val = Value::from_object(self.roots.intrinsics.global_obj);
        let res = match self.call_value(callee, this_val, args) {
            Ok(v) => v,
            Err(exc) => {
                self.roots.pending_exception = exc;
                return Err(VmError::Thrown(self.format_value(exc)));
            }
        };
        let saved = self.push_root(res);
        self.drain_microtasks()?;
        let final_res = self.root_at(saved);
        self.pop_roots(saved);
        Ok(final_res)
    }
}
