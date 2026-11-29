//! Translates verified register bytecode into safe Rust source code
//! compiled at app bake time (LLP 1189 exploration).
use crate::aot_analysis::{
    compute_liveness, core_global_is_elidable, decode_artifact, detect_suspensions,
    find_immutable_global_closures, format_bytes32, innermost_handler, is_pure_for_fuel,
    is_safepoint, live_regs_list, reg_io, DecodedArtifact, DecodedFunc,
};
use exact_js_vm_api::bytecode::{Constant, HandlerRange, Op};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Which functions in a bytecode artifact to translate to Rust.
pub enum Selection<'a> {
    All,
    Functions(&'a [u32]),
}

/// Options controlling Rust code generation.
pub struct AotOptions<'a> {
    pub selection: Selection<'a>,
    pub module_name: &'a str,
    /// Emit guarded direct static Rust calls for immutable module-global closures.
    pub direct_calls: bool,
    /// Elide redundant CheckBinding checks proven already checked in the block.
    pub elide_checks: bool,
    /// Hoist immutable closure upvalue reads to function entry.
    pub hoist_upvalues: bool,
}

impl Default for AotOptions<'_> {
    fn default() -> Self {
        Self {
            selection: Selection::All,
            module_name: "AOT_MODULE",
            direct_calls: true,
            elide_checks: true,
            hoist_upvalues: true,
        }
    }
}

/// Result of translating a bytecode artifact to safe Rust source.
pub struct AotOutput {
    pub rust_source: String,
    pub translated_functions: usize,
    pub total_functions: usize,
    pub static_instructions_translated: usize,
}

#[derive(Default)]
struct SiteCounters {
    call_sites: usize,
    elem_sites: usize,
    field_sites: usize,
    construct_sites: usize,
}

/// Translate `wire_bytes` into a self-contained safe Rust module.
pub fn emit_rust(wire_bytes: &[u8], opts: &AotOptions<'_>) -> Result<AotOutput, String> {
    let art = decode_artifact(wire_bytes)?;
    let selected: BTreeSet<u32> = match opts.selection {
        Selection::All => (0..art.functions.len() as u32).collect(),
        Selection::Functions(ids) => ids
            .iter()
            .copied()
            .filter(|&id| (id as usize) < art.functions.len())
            .collect(),
    };
    let immut_globals = if opts.direct_calls {
        find_immutable_global_closures(&art)
    } else {
        BTreeMap::new()
    };

    let mut out = String::with_capacity(selected.len() * 2048 + 4096);
    out.push_str("// Generated ahead-of-time safe Rust from verified Exact JS bytecode.\n");
    out.push_str("use exact_js_vm::{aot::{AotFail, AotResult, CompiledFunction, CompiledModule}, JsValue as V, Realm};\n");
    out.push_str("#[allow(unused_imports)] use exact_js_vm_api::bytecode::Op;\n");
    out.push_str("use exact_js_vm_api::Host;\n\n");

    let mut table_entries = String::new();
    let mut static_insts = 0usize;
    let mut sites = SiteCounters::default();

    for &fi in &selected {
        let f = &art.functions[fi as usize];
        static_insts += f.code.len();
        let resume_pcs = detect_suspensions(f, &art.constants);
        let is_resumable = !resume_pcs.is_empty();
        emit_function(
            &mut out,
            fi,
            f,
            &art,
            &selected,
            &immut_globals,
            &resume_pcs,
            &mut sites,
            opts,
        );
        let resume_expr = if is_resumable {
            format!("Some(aot_resume_{fi})")
        } else {
            "None".to_string()
        };
        let _ = writeln!(
            table_entries,
            "    CompiledFunction {{ func: {fi}, body_hash: {}, reg_count: {}, preserve_args: {}, entry: aot_fn_{fi}, resume: {resume_expr} }},",
            format_bytes32(&f.body_hash),
            f.reg_count,
            f.preserve_args
        );
    }

    let _ = writeln!(
        out,
        "static AOT_FUNCTIONS: &[CompiledFunction] = &[\n{table_entries}];\n"
    );
    let _ = writeln!(
        out,
        "pub static {}: CompiledModule = CompiledModule {{\n    bytecode_digest: {},\n    header_digest: {},\n    func_count: {},\n    call_sites: {},\n    elem_sites: {},\n    field_sites: {},\n    construct_sites: {},\n    functions: AOT_FUNCTIONS,\n}};",
        opts.module_name,
        format_bytes32(&art.module_digest),
        format_bytes32(&art.header_digest),
        art.functions.len(),
        sites.call_sites,
        sites.elem_sites,
        sites.field_sites,
        sites.construct_sites,
    );

    Ok(AotOutput {
        rust_source: out,
        translated_functions: selected.len(),
        total_functions: art.functions.len(),
        static_instructions_translated: static_insts,
    })
}

#[allow(clippy::too_many_arguments)]
fn emit_function(
    out: &mut String,
    fi: u32,
    f: &DecodedFunc,
    art: &DecodedArtifact,
    selected: &BTreeSet<u32>,
    immut_globals: &BTreeMap<u32, u32>,
    resume_pcs: &BTreeSet<u32>,
    sites: &mut SiteCounters,
    opts: &AotOptions<'_>,
) {
    let is_resumable = !resume_pcs.is_empty();
    let (live_in, live_out) = compute_liveness(f);

    let mut labels = BTreeSet::new();
    labels.insert(0u32);
    for inst in &f.code {
        match inst.op {
            Op::Jump => {
                labels.insert(inst.args[0]);
            }
            Op::JumpIfFalse | Op::JumpIfTrue => {
                labels.insert(inst.args[1]);
            }
            _ => {}
        }
    }
    for h in &f.handlers {
        labels.insert(h.handler_pc);
    }
    for &rpc in resume_pcs {
        labels.insert(rpc);
    }

    let mut used_regs = BTreeSet::new();
    if is_resumable {
        for r in 0..f.reg_count {
            used_regs.insert(r);
        }
    } else {
        for inst in &f.code {
            let (rs, ws) = reg_io(inst);
            for r in rs.into_iter().chain(ws) {
                used_regs.insert(r);
            }
        }
        for h in &f.handlers {
            used_regs.insert(h.catch_reg);
        }
    }

    let mut hoisted_upvalues = BTreeSet::new();
    if opts.hoist_upvalues && !is_resumable && f.upvalues > 0 {
        let mut upv_counts: BTreeMap<u32, usize> = BTreeMap::new();
        for inst in &f.code {
            if inst.op == Op::LoadUpvalue {
                *upv_counts.entry(inst.args[1]).or_default() += 1;
            }
        }
        for (u, cnt) in upv_counts {
            if cnt >= 2 {
                hoisted_upvalues.insert(u);
            }
        }
    }

    if is_resumable {
        let _ = writeln!(
            out,
            "fn aot_fn_{fi}(vm: &mut Realm, closure: V, args: &[V], host: &mut dyn Host) -> AotResult {{"
        );
        let _ = writeln!(
            out,
            "    aot_body_{fi}(vm, closure, 0, args, args.len(), false, host)"
        );
        let _ = writeln!(out, "}}");
        let _ = writeln!(
            out,
            "fn aot_resume_{fi}(vm: &mut Realm, closure: V, start_pc: u32, saved: &[V], argc: usize, host: &mut dyn Host) -> AotResult {{"
        );
        let _ = writeln!(
            out,
            "    aot_body_{fi}(vm, closure, start_pc, saved, argc, true, host)"
        );
        let _ = writeln!(out, "}}");
        let _ = writeln!(
            out,
            "fn aot_body_{fi}(vm: &mut Realm, closure: V, start_pc: u32, init: &[V], argc: usize, resumed: bool, host: &mut dyn Host) -> AotResult {{"
        );
    } else {
        let _ = writeln!(
            out,
            "fn aot_fn_{fi}(vm: &mut Realm, closure: V, args: &[V], host: &mut dyn Host) -> AotResult {{"
        );
        let _ = writeln!(out, "    let argc = args.len();");
    }

    for &r in &used_regs {
        let src = if is_resumable { "init" } else { "args" };
        let _ = writeln!(
            out,
            "    let mut r{r}: V = {src}.get({r}).copied().unwrap_or(V::UNDEFINED);"
        );
    }
    for &u in &hoisted_upvalues {
        let _ = writeln!(
            out,
            "    let upv{u}: V = vm.aot_load_upvalue(closure, {u})?;"
        );
    }

    let single_block = labels.len() == 1 && !is_resumable;
    if !single_block {
        let init_bb = if is_resumable { "start_pc" } else { "0" };
        let _ = writeln!(out, "    let mut bb: u32 = {init_bb};");
        let _ = writeln!(out, "    loop {{ match bb {{");
    }

    let label_vec: Vec<u32> = labels.iter().copied().collect();
    for (li, &start_pc) in label_vec.iter().enumerate() {
        let end_pc = label_vec
            .get(li + 1)
            .copied()
            .unwrap_or(f.code.len() as u32);
        let indent = if single_block { "    " } else { "        " };
        if !single_block {
            let _ = writeln!(out, "    {start_pc} => {{");
        }
        emit_super_block(
            out,
            indent,
            fi,
            f,
            art,
            selected,
            immut_globals,
            &live_in,
            &live_out,
            &hoisted_upvalues,
            start_pc as usize,
            end_pc as usize,
            !single_block,
            is_resumable,
            sites,
            opts,
        );
        if !single_block {
            let _ = writeln!(out, "    }}");
        }
    }

    if !single_block {
        let _ = writeln!(
            out,
            "    _ => return Err(AotFail::Failure(exact_js_vm_api::Failure::Thrown(\"invalid aot block\".into()))),"
        );
        let _ = writeln!(out, "    }} }}");
    }
    let _ = writeln!(out, "}}\n");
}

#[allow(clippy::too_many_arguments)]
fn emit_fallible_stmt(
    out: &mut String,
    ind: &str,
    fi: u32,
    pc: usize,
    handlers_len: usize,
    handler: Option<HandlerRange>,
    roots: &[u32],
    expr: &str,
    dest: Option<u32>,
) {
    if !roots.is_empty() {
        let _ = writeln!(out, "{ind}let _rm = vm.aot_roots_len();");
        let _ = write!(out, "{ind}vm.aot_roots_push(&[");
        for (i, r) in roots.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(out, "r{r}");
        }
        out.push_str("]);\n");
        let _ = writeln!(out, "{ind}let _r = {expr};");
        let _ = writeln!(out, "{ind}vm.aot_roots_truncate(_rm);");
    } else {
        let _ = writeln!(out, "{ind}let _r = {expr};");
    }
    if let Some(h) = handler {
        let _ = writeln!(out, "{ind}let _v = match _r {{");
        let _ = writeln!(out, "{ind}    Ok(v) => v,");
        let _ = writeln!(out, "{ind}    Err(err) => {{");
        let _ = writeln!(
            out,
            "{ind}        r{} = vm.aot_catch(err, {fi}, {pc}, {handlers_len})?;",
            h.catch_reg
        );
        let _ = writeln!(out, "{ind}        bb = {}; continue;", h.handler_pc);
        let _ = writeln!(out, "{ind}    }}");
        let _ = writeln!(out, "{ind}}};");
        if let Some(dr) = dest {
            let _ = writeln!(out, "{ind}r{dr} = _v;");
        }
    } else if let Some(dr) = dest {
        let _ = writeln!(out, "{ind}r{dr} = _r?;");
    } else {
        let _ = writeln!(out, "{ind}_r?;");
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_super_block(
    out: &mut String,
    ind: &str,
    fi: u32,
    f: &DecodedFunc,
    art: &DecodedArtifact,
    selected: &BTreeSet<u32>,
    immut_globals: &BTreeMap<u32, u32>,
    live_in: &[Vec<u64>],
    live_out: &[Vec<u64>],
    hoisted_upvalues: &BTreeSet<u32>,
    start: usize,
    end: usize,
    in_match: bool,
    is_resumable: bool,
    sites: &mut SiteCounters,
    opts: &AotOptions<'_>,
) {
    let mut core_reg: BTreeMap<u32, (usize, &[u8])> = BTreeMap::new();
    let mut global_reg: BTreeMap<u32, u32> = BTreeMap::new();
    let mut checked_bindings: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut terminated = false;

    let _ = writeln!(out, "{ind}let mut _pf: u64 = 0;");
    let _ = writeln!(out, "{ind}let mut _po: u64 = 0;");

    let sub_ind = format!("{ind}    ");

    for pc in start..end {
        let inst = &f.code[pc];
        let [a, b, c, d, e] = inst.args;
        let handler = innermost_handler(&f.handlers, pc as u32);
        let handlers_len = f.handlers.len();

        let invalidate = |r: u32,
                          core_reg: &mut BTreeMap<u32, (usize, &[u8])>,
                          global_reg: &mut BTreeMap<u32, u32>,
                          checked: &mut BTreeSet<(u32, u32)>| {
            core_reg.remove(&r);
            global_reg.remove(&r);
            checked.retain(|&(reg, _)| reg != r);
        };

        let roots_for = |need: bool| -> Vec<u32> {
            if need && is_safepoint(inst.op) {
                live_regs_list(&live_in[pc], f.reg_count)
            } else {
                Vec::new()
            }
        };

        // 1. Pure ops: accumulate `_pf` and `_po` with zero fuel checks or rooting.
        if is_pure_for_fuel(inst.op, &art.constants, inst) {
            match inst.op {
                Op::LoadInt => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::int({});", b as i32);
                }
                Op::LoadUndef => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::UNDEFINED;");
                }
                Op::LoadNull => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::NULL;");
                }
                Op::LoadBool => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::bool({});", b != 0);
                }
                Op::LoadConst => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let Constant::Number(n) = art.constants[b as usize] else {
                        unreachable!()
                    };
                    let _ = writeln!(
                        out,
                        "{ind}r{a} = V::number(f64::from_bits({:#x}));",
                        n.to_bits()
                    );
                }
                Op::Move => {
                    let prev_core = core_reg.get(&b).copied();
                    let prev_glob = global_reg.get(&b).copied();
                    let prev_chk: Vec<u32> = checked_bindings
                        .iter()
                        .filter(|&&(r, _)| r == b)
                        .map(|&(_, g)| g)
                        .collect();
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    if let Some(cval) = prev_core {
                        core_reg.insert(a, cval);
                    }
                    if let Some(gval) = prev_glob {
                        global_reg.insert(a, gval);
                    }
                    for g in prev_chk {
                        checked_bindings.insert((a, g));
                    }
                    if a != b {
                        let _ = writeln!(out, "{ind}r{a} = r{b};");
                    }
                }
                Op::LoadGlobal => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    global_reg.insert(a, b);
                    let _ = writeln!(out, "{ind}r{a} = vm.aot_load_global({b});");
                }
                Op::StoreGlobal => {
                    let _ = writeln!(out, "{ind}vm.aot_store_global({a}, r{b}, {fi})?;");
                }
                Op::LoadClosure => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = closure;");
                }
                Op::CheckFuel | Op::PushTry | Op::PopTry => {}
                Op::Not => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::bool(!vm.aot_truthy(r{b}));");
                }
                Op::IsObject => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::bool(r{b}.is_object());");
                }
                Op::ConstructorResult => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(
                        out,
                        "{ind}r{a} = if r{b}.is_object() {{ r{b} }} else {{ r{c} }};"
                    );
                }
                _ => unreachable!(),
            }
            let _ = writeln!(out, "{ind}_pf += 1; _po += 1;");
            continue;
        }

        // 2. CheckBinding: inline fast check (cold throw flushes & roots).
        if inst.op == Op::CheckBinding {
            if opts.elide_checks && checked_bindings.contains(&(a, b)) {
                let _ = writeln!(out, "{ind}_pf += 1; _po += 1;");
                continue;
            }
            let roots = roots_for(true);
            let _ = writeln!(out, "{ind}if r{a} == vm.aot_load_global({b}) {{");
            let _ = writeln!(
                out,
                "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
            );
            emit_fallible_stmt(
                out,
                &sub_ind,
                fi,
                pc,
                handlers_len,
                handler,
                &roots,
                &format!("vm.aot_check_binding_throw({c})"),
                None,
            );
            let _ = writeln!(out, "{ind}}} else {{ _pf += 1; _po += 1; }}");
            checked_bindings.insert((a, b));
            continue;
        }

        // 3. Dead CoreGlobal elision: skip helper lookup when only consumed by specialized Calls.
        if inst.op == Op::CoreGlobal {
            invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
            if let Some(Constant::String(s)) = art.constants.get(b as usize) {
                core_reg.insert(a, (b as usize, s.as_slice()));
                if !is_resumable
                    && core_global_is_elidable(f, pc, end, s.as_slice(), live_in, live_out)
                {
                    let _ = writeln!(out, "{ind}_pf += 1; _po += 1;");
                    continue;
                }
            }
            let _ = writeln!(
                out,
                "{ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
            );
            let roots = roots_for(true);
            emit_fallible_stmt(
                out,
                ind,
                fi,
                pc,
                handlers_len,
                handler,
                &roots,
                &format!("vm.aot_core_global({b})"),
                Some(a),
            );
            continue;
        }

        // 4. Control-flow terminators and branches (fall-through batches fuel!).
        match inst.op {
            Op::Jump => {
                let _ = writeln!(
                    out,
                    "{ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); bb = {a}; continue;"
                );
                terminated = true;
                break;
            }
            Op::JumpIfFalse | Op::JumpIfTrue => {
                let cond = if inst.op == Op::JumpIfTrue {
                    format!("vm.aot_truthy(r{a})")
                } else {
                    format!("!vm.aot_truthy(r{a})")
                };
                let _ = writeln!(
                    out,
                    "{ind}if {cond} {{ vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); bb = {b}; continue; }} else {{ _pf += 1; _po += 1; }}"
                );
                continue;
            }
            Op::Return => {
                let _ = writeln!(
                    out,
                    "{ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); return Ok(r{a});"
                );
                terminated = true;
                break;
            }
            Op::Throw => {
                let _ = writeln!(
                    out,
                    "{ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1);"
                );
                if let Some(h) = handler {
                    let _ = writeln!(
                        out,
                        "{ind}r{} = vm.aot_catch(AotFail::Throw(r{a}), {fi}, {pc}, {handlers_len})?;",
                        h.catch_reg
                    );
                    let _ = writeln!(out, "{ind}bb = {}; continue;", h.handler_pc);
                } else {
                    let _ = writeln!(out, "{ind}return Err(AotFail::Throw(r{a}));");
                }
                terminated = true;
                break;
            }
            _ => {}
        }

        // Helper for register slice literal `&[r_start, ...]`.
        let reg_slice = |start: u32, count: u32| -> String {
            let mut s = String::from("&[");
            for i in 0..count {
                if i > 0 {
                    s.push(',');
                }
                let _ = write!(s, "r{}", start + i);
            }
            s.push(']');
            s
        };

        // 5. Inline fast/slow-split ops: zero rooting & zero fuel checks on fast path!
        let mut handled_split = true;
        match inst.op {
            Op::LoadConst => {
                let slen = match &art.constants[b as usize] {
                    Constant::String(s) => s.len() as u64,
                    _ => 0,
                };
                let roots = roots_for(true);
                let _ = writeln!(
                    out,
                    "{ind}if let Some(_v) = vm.aot_const_string_fast({b}) {{"
                );
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += {}; _po += 1;", 1 + slen);
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_const_string_slow({b})"),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::LoadUpvalue => {
                if hoisted_upvalues.contains(&b) {
                    let _ = writeln!(out, "{ind}r{a} = upv{b}; _pf += 1; _po += 1;");
                } else {
                    let _ = writeln!(
                        out,
                        "{ind}if let Some(_v) = vm.aot_load_upvalue_fast(closure, {b}) {{"
                    );
                    let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1; _po += 1;");
                    let _ = writeln!(out, "{ind}}} else {{");
                    let _ = writeln!(
                        out,
                        "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                    );
                    emit_fallible_stmt(
                        out,
                        &sub_ind,
                        fi,
                        pc,
                        handlers_len,
                        handler,
                        &[],
                        &format!("vm.aot_load_upvalue(closure, {b})"),
                        Some(a),
                    );
                    let _ = writeln!(out, "{ind}}}");
                }
            }
            Op::LoadCell => {
                let _ = writeln!(out, "{ind}if let Some(_v) = vm.aot_load_cell_fast(r{b}) {{");
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &[],
                    &format!("vm.aot_load_cell(r{b})"),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::StoreCell => {
                let roots = roots_for(true);
                let _ = writeln!(out, "{ind}if vm.aot_store_cell_fast(r{a}, r{b}) {{");
                let _ = writeln!(out, "{sub_ind}_pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_store_cell(r{a}, r{b})"),
                    None,
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::NewCell => {
                let roots = roots_for(true);
                let _ = writeln!(out, "{ind}if let Some(_v) = vm.aot_new_cell_fast(r{b}) {{");
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_new_cell(r{b})"),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::NewObject => {
                let roots = roots_for(true);
                let _ = writeln!(out, "{ind}if let Some(_v) = vm.aot_new_object_fast({b}) {{");
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_new_object({b})"),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::NewArray => {
                let roots = roots_for(true);
                let _ = writeln!(out, "{ind}if let Some(_v) = vm.aot_new_array_fast() {{");
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    "vm.aot_new_array()",
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::NewClosure => {
                let upvs = reg_slice(c, d);
                let roots = roots_for(true);
                let _ = writeln!(
                    out,
                    "{ind}if let Some(_v) = vm.aot_new_closure_fast({b}, {upvs}) {{"
                );
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_new_closure({b}, {upvs})"),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::GetProp => {
                let gsite = f.site_base + d as usize;
                let roots = roots_for(true);
                let _ = writeln!(
                    out,
                    "{ind}if let Some((_v, _ef)) = vm.aot_get_prop_fast(r{b}, {gsite}) {{"
                );
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1 + _ef; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_get_prop_slow(r{b}, {c}, {d}, {gsite}, host)"),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::SetProp => {
                let gsite = f.site_base + d as usize;
                let roots = roots_for(true);
                let _ = writeln!(
                    out,
                    "{ind}if let Some(_ef) = vm.aot_set_prop_fast(r{a}, r{c}, {gsite}) {{"
                );
                let _ = writeln!(out, "{sub_ind}_pf += 1 + _ef; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_set_prop_slow(r{a}, {b}, r{c}, {d}, {gsite}, host)"),
                    None,
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::GetElem => {
                let esite = sites.elem_sites;
                sites.elem_sites += 1;
                let roots = roots_for(true);
                let _ = writeln!(
                    out,
                    "{ind}if let Some((_v, _ef)) = vm.aot_get_elem_fast(r{b}, r{c}, {esite}) {{"
                );
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1 + _ef; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_get_elem_slow(r{b}, r{c}, {esite}, host)"),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::SetElem => {
                let roots = roots_for(true);
                let _ = writeln!(out, "{ind}if vm.aot_set_elem_fast(r{a}, r{b}, r{c}) {{");
                let _ = writeln!(out, "{sub_ind}_pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_set_elem_slow(r{a}, r{b}, r{c}, host)"),
                    None,
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::StrictEq => {
                let _ = writeln!(
                    out,
                    "{ind}if let Some(_v) = Realm::aot_strict_eq_fast(r{b}, r{c}) {{"
                );
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &[],
                    &format!("vm.aot_strict_eq(r{b}, r{c})"),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::Eq => {
                let roots = roots_for(true);
                let _ = writeln!(
                    out,
                    "{ind}if let Some(_v) = Realm::aot_eq_fast(r{b}, r{c}) {{"
                );
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_eq(r{b}, r{c}, host)"),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod | Op::Increment | Op::Decrement => {
                let (fast_expr, slow_expr) = match inst.op {
                    Op::Add => (
                        "V::number(_x + _y)",
                        format!("vm.aot_add(r{b}, r{c}, host)"),
                    ),
                    Op::Sub => (
                        "V::number(_x - _y)",
                        format!("vm.aot_num_bin(Op::Sub, r{b}, r{c}, host)"),
                    ),
                    Op::Mul => (
                        "V::number(_x * _y)",
                        format!("vm.aot_num_bin(Op::Mul, r{b}, r{c}, host)"),
                    ),
                    Op::Div => (
                        "V::number(_x / _y)",
                        format!("vm.aot_num_bin(Op::Div, r{b}, r{c}, host)"),
                    ),
                    Op::Mod => (
                        "V::number(_x % _y)",
                        format!("vm.aot_num_bin(Op::Mod, r{b}, r{c}, host)"),
                    ),
                    Op::Increment => (
                        "V::number(_x + _y)",
                        format!("vm.aot_inc(r{b}, r{c}, host)"),
                    ),
                    Op::Decrement => (
                        "V::number(_x - _y)",
                        format!("vm.aot_dec(r{b}, r{c}, host)"),
                    ),
                    _ => unreachable!(),
                };
                let roots = roots_for(true);
                let _ = writeln!(
                    out,
                    "{ind}if let (Some(_x), Some(_y)) = (r{b}.as_number(), r{c}.as_number()) {{"
                );
                let _ = writeln!(out, "{sub_ind}r{a} = {fast_expr}; _pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &slow_expr,
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                let cmp = match inst.op {
                    Op::Lt => "_x < _y",
                    Op::Le => "_x <= _y",
                    Op::Gt => "_x > _y",
                    Op::Ge => "_x >= _y",
                    _ => unreachable!(),
                };
                let roots = roots_for(true);
                let _ = writeln!(
                    out,
                    "{ind}if let (Some(_x), Some(_y)) = (r{b}.as_number(), r{c}.as_number()) {{"
                );
                let _ = writeln!(out, "{sub_ind}r{a} = V::bool({cmp}); _pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_cmp(Op::{:?}, r{b}, r{c}, host)", inst.op),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::BitAnd | Op::BitOr | Op::BitXor | Op::Shl | Op::Shr | Op::UShr => {
                let roots = roots_for(true);
                let _ = writeln!(
                    out,
                    "{ind}if let Some(_v) = vm.aot_bit_bin_fast(Op::{:?}, r{b}, r{c}) {{",
                    inst.op
                );
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_bit_bin(Op::{:?}, r{b}, r{c}, host)", inst.op),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::ToNumber | Op::ToNumeric | Op::Neg => {
                let (fast_expr, slow_expr) = match inst.op {
                    Op::ToNumber => ("V::number(_x)", format!("vm.aot_to_number(r{b}, host)")),
                    Op::ToNumeric => ("V::number(_x)", format!("vm.aot_to_numeric(r{b}, host)")),
                    Op::Neg => ("V::number(-_x)", format!("vm.aot_neg(r{b}, host)")),
                    _ => unreachable!(),
                };
                let roots = roots_for(true);
                let _ = writeln!(out, "{ind}if let Some(_x) = r{b}.as_number() {{");
                let _ = writeln!(out, "{sub_ind}r{a} = {fast_expr}; _pf += 1; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &slow_expr,
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::TypeOf => {
                let roots = roots_for(true);
                let _ = writeln!(
                    out,
                    "{ind}if let Some((_v, _ef)) = vm.aot_typeof_fast(r{b}) {{"
                );
                let _ = writeln!(out, "{sub_ind}r{a} = _v; _pf += 1 + _ef; _po += 1;");
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_typeof(r{b})"),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            Op::Call
                if core_reg
                    .get(&b)
                    .is_some_and(|&(_, n)| n == b"\0publicField")
                    && d == 3 =>
            {
                let fsite = sites.field_sites;
                sites.field_sites += 1;
                let roots = roots_for(true);
                let _ = writeln!(
                    out,
                    "{ind}if let Some(_ef) = vm.aot_public_field_fast({fsite}, r{c}, r{}, r{}) {{",
                    c + 1,
                    c + 2
                );
                let _ = writeln!(out, "{sub_ind}r{a} = r{}; _pf += 1 + _ef; _po += 1;", c + 2);
                let _ = writeln!(out, "{ind}}} else {{");
                let _ = writeln!(
                    out,
                    "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
                );
                let _ = writeln!(out, "{sub_ind}vm.aot_set_pc({});", pc + 1);
                emit_fallible_stmt(
                    out,
                    &sub_ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!(
                        "vm.aot_public_field_slow({fsite}, r{c}, r{}, r{}, host)",
                        c + 1,
                        c + 2
                    ),
                    Some(a),
                );
                let _ = writeln!(out, "{ind}}}");
            }
            _ => {
                handled_split = false;
            }
        }

        if handled_split {
            let (_, writes) = reg_io(inst);
            for w in writes {
                invalidate(w, &mut core_reg, &mut global_reg, &mut checked_bindings);
            }
            continue;
        }

        // 6. General effectful / call instructions: flush `_pf + 1` and execute.
        let _ = writeln!(
            out,
            "{ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
        );

        let call_core = if inst.op == Op::Call {
            core_reg.get(&b).copied()
        } else {
            None
        };
        let call_global = if inst.op == Op::CallMethod {
            global_reg.get(&b).copied()
        } else {
            None
        };

        let all_regs_slice = || -> String {
            let mut s = String::from("&[");
            for r in 0..f.reg_count {
                if r > 0 {
                    s.push(',');
                }
                let _ = write!(s, "r{r}");
            }
            s.push(']');
            s
        };

        let roots = roots_for(true);

        match inst.op {
            Op::StoreGlobal => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_store_global({a}, r{b}, {fi})"),
                    None,
                );
            }
            Op::ArrayPush => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_array_push(r{a}, r{b})"),
                    None,
                );
            }
            Op::ArrayHole => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_array_hole(r{a})"),
                    None,
                );
            }
            Op::ArrayLen => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &[],
                    &format!("vm.aot_array_len(r{b})"),
                    Some(a),
                );
            }
            Op::DeleteProp => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_delete_prop(r{b}, {c}, host)"),
                    Some(a),
                );
            }
            Op::DeleteElem => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_delete_elem(r{b}, r{c}, host)"),
                    Some(a),
                );
            }
            Op::GetSuper => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_get_super(r{b}, r{c}, r{d}, host)"),
                    Some(a),
                );
            }
            Op::Call => {
                if let Some((key_idx, name)) = call_core {
                    match name {
                        b"\0generatorStart" | b"\0asyncGeneratorStart" => {
                            let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                            let async_flag = name == b"\0asyncGeneratorStart";
                            let snap = all_regs_slice();
                            let next_pc = pc + 1;
                            let _ = writeln!(
                                out,
                                "{ind}return vm.aot_generator_start({async_flag}, {next_pc}, {snap}, argc, host);"
                            );
                            if !in_match {
                                terminated = true;
                            }
                        }
                        b"\0asyncStart" => {
                            let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                            emit_fallible_stmt(
                                out,
                                ind,
                                fi,
                                pc,
                                handlers_len,
                                handler,
                                &roots,
                                "vm.aot_async_start()",
                                None,
                            );
                        }
                        b"\0yield" => {
                            let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                            let val_expr = if d >= 1 {
                                format!("r{c}")
                            } else {
                                "V::UNDEFINED".into()
                            };
                            let fwd_expr = if d >= 2 {
                                format!("r{}", c + 1)
                            } else {
                                "V::UNDEFINED".into()
                            };
                            let snap = all_regs_slice();
                            let next_pc = pc + 1;
                            let _ = writeln!(
                                out,
                                "{ind}return vm.aot_yield({val_expr}, {fwd_expr}, {next_pc}, {a}, {snap}, argc);"
                            );
                        }
                        b"\0await" => {
                            let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                            let val_expr = if d >= 1 {
                                format!("r{c}")
                            } else {
                                "V::UNDEFINED".into()
                            };
                            let snap = all_regs_slice();
                            let next_pc = pc + 1;
                            let _ = writeln!(
                                out,
                                "{ind}return vm.aot_await({val_expr}, {next_pc}, {a}, {snap}, argc, host);"
                            );
                        }
                        b"\0resumeKind" => {
                            emit_fallible_stmt(
                                out,
                                ind,
                                fi,
                                pc,
                                handlers_len,
                                handler,
                                &[],
                                "vm.aot_resume_kind()",
                                Some(a),
                            );
                        }
                        b"\0argumentCount" => {
                            emit_fallible_stmt(
                                out,
                                ind,
                                fi,
                                pc,
                                handlers_len,
                                handler,
                                &[],
                                "vm.aot_argument_count(argc)",
                                Some(a),
                            );
                        }
                        b"\0propertyKey" if d >= 1 => {
                            emit_fallible_stmt(
                                out,
                                ind,
                                fi,
                                pc,
                                handlers_len,
                                handler,
                                &roots,
                                &format!("vm.aot_property_key(r{c}, host)"),
                                Some(a),
                            );
                        }
                        b"\0function" => {
                            let sl = reg_slice(c, d);
                            emit_fallible_stmt(
                                out,
                                ind,
                                fi,
                                pc,
                                handlers_len,
                                handler,
                                &roots,
                                &format!("vm.aot_init_function({sl})"),
                                Some(a),
                            );
                        }
                        b"\0construct" if d >= 2 => {
                            let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                            let csite = sites.construct_sites;
                            sites.construct_sites += 1;
                            let rest = reg_slice(c + 2, d - 2);
                            emit_fallible_stmt(
                                out,
                                ind,
                                fi,
                                pc,
                                handlers_len,
                                handler,
                                &roots,
                                &format!(
                                    "vm.aot_construct_site({csite}, r{c}, r{}, {rest}, host)",
                                    c + 1
                                ),
                                Some(a),
                            );
                        }
                        _ => {
                            let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                            let sl = reg_slice(c, d);
                            emit_fallible_stmt(
                                out,
                                ind,
                                fi,
                                pc,
                                handlers_len,
                                handler,
                                &roots,
                                &format!("vm.aot_core_helper({key_idx}, {sl}, host)"),
                                Some(a),
                            );
                        }
                    }
                } else {
                    let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                    let csite = sites.call_sites;
                    sites.call_sites += 1;
                    let sl = reg_slice(c, d);
                    emit_fallible_stmt(
                        out,
                        ind,
                        fi,
                        pc,
                        handlers_len,
                        handler,
                        &roots,
                        &format!("vm.aot_call_site({csite}, r{b}, {sl}, host)"),
                        Some(a),
                    );
                }
            }
            Op::CallMethod => {
                let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                let csite = sites.call_sites;
                sites.call_sites += 1;
                let target_direct = call_global
                    .and_then(|g| immut_globals.get(&g).copied())
                    .filter(|fid| selected.contains(fid));
                if let Some(tf) = target_direct {
                    let tf_body = &art.functions[tf as usize];
                    let mut full = format!("&[r{c}");
                    for i in 0..e {
                        let _ = write!(full, ",r{}", d + i);
                    }
                    full.push(']');
                    let sl = reg_slice(d, e);
                    let expr = format!(
                        "if vm.aot_is_closure_cached({csite}, r{b}, {tf}) && vm.aot_can_recurse() {{ vm.aot_call_direct({tf}, {}, {}, aot_fn_{tf}, r{b}, {full}, host) }} else {{ vm.aot_call_method_site({csite}, r{b}, r{c}, {sl}, host) }}",
                        tf_body.reg_count, tf_body.preserve_args
                    );
                    emit_fallible_stmt(
                        out,
                        ind,
                        fi,
                        pc,
                        handlers_len,
                        handler,
                        &roots,
                        &expr,
                        Some(a),
                    );
                } else {
                    let sl = reg_slice(d, e);
                    emit_fallible_stmt(
                        out,
                        ind,
                        fi,
                        pc,
                        handlers_len,
                        handler,
                        &roots,
                        &format!("vm.aot_call_method_site({csite}, r{b}, r{c}, {sl}, host)"),
                        Some(a),
                    );
                }
            }
            Op::CallConstructor => {
                let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                let sl = reg_slice(d, e);
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_call_constructor(r{b}, r{c}, {sl}, host)"),
                    Some(a),
                );
            }
            Op::BitNot => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_bit_not(r{b}, host)"),
                    Some(a),
                );
            }
            Op::HasProperty => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_has_property(r{b}, r{c}, host)"),
                    Some(a),
                );
            }
            Op::InstanceOf => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_instance_of(r{b}, r{c}, host)"),
                    Some(a),
                );
            }
            Op::ErrorConstructor => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &[],
                    &format!("vm.aot_error_ctor({b})"),
                    Some(a),
                );
            }
            Op::RegistrySymbol => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_registry_symbol(r{b}, r{c})"),
                    Some(a),
                );
            }
            Op::RestArgs => {
                let src = if is_resumable { "init" } else { "args" };
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_rest_args({src}, {b})"),
                    Some(a),
                );
            }
            Op::CallExport => {
                let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                let src = if is_resumable { "init" } else { "args" };
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_call_export(r{b}, {src}, host)"),
                    Some(a),
                );
            }
            Op::StrConcat => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_str_concat(r{b}, r{c}, host)"),
                    Some(a),
                );
            }
            Op::StrLen => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &[],
                    &format!("vm.aot_str_len(r{b})"),
                    Some(a),
                );
            }
            Op::StrCharCodeAt => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &[],
                    &format!("vm.aot_str_char_code_at(r{b}, r{c})"),
                    Some(a),
                );
            }
            Op::StrSlice => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_str_slice(r{b}, r{c}, r{d})"),
                    Some(a),
                );
            }
            Op::IteratorStep => {
                let expr = format!("vm.aot_iterator_step(r{b}, r{c}, host)");
                if !roots.is_empty() {
                    let _ = writeln!(out, "{ind}let _rm = vm.aot_roots_len();");
                    let _ = write!(out, "{ind}vm.aot_roots_push(&[");
                    for (i, r) in roots.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        let _ = write!(out, "r{r}");
                    }
                    out.push_str("]);\n");
                    let _ = writeln!(out, "{ind}let _r = {expr};");
                    let _ = writeln!(out, "{ind}vm.aot_roots_truncate(_rm);");
                } else {
                    let _ = writeln!(out, "{ind}let _r = {expr};");
                }
                if let Some(h) = handler {
                    let _ = writeln!(out, "{ind}let (_iv, _in, _id) = match _r {{");
                    let _ = writeln!(out, "{ind}    Ok(t) => t,");
                    let _ = writeln!(out, "{ind}    Err(err) => {{");
                    let _ = writeln!(
                        out,
                        "{ind}        r{} = vm.aot_catch(err, {fi}, {pc}, {handlers_len})?;",
                        h.catch_reg
                    );
                    let _ = writeln!(out, "{ind}        bb = {}; continue;", h.handler_pc);
                    let _ = writeln!(out, "{ind}    }}");
                    let _ = writeln!(out, "{ind}}};");
                } else {
                    let _ = writeln!(out, "{ind}let (_iv, _in, _id) = _r?;");
                }
                let _ = writeln!(out, "{ind}r{a} = _iv; r{c} = _in; r{d} = _id;");
            }
            Op::NewClass => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_new_class(r{b}, r{c})"),
                    Some(a),
                );
            }
            Op::NewInstance => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_new_instance(r{b})"),
                    Some(a),
                );
            }
            Op::Constructor => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_constructor(r{b})"),
                    Some(a),
                );
            }
            Op::Getter => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_getter(r{b})"),
                    Some(a),
                );
            }
            Op::RegExpGlobal => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    "vm.aot_regexp_global()",
                    Some(a),
                );
            }
            Op::RegExpLiteral => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_regexp_literal({b}, {c})"),
                    Some(a),
                );
            }
            Op::TypedGlobal => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_typed_global({b})"),
                    Some(a),
                );
            }
            Op::BigIntLiteral => {
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!("vm.aot_bigint_literal({b})"),
                    Some(a),
                );
            }
            _ => {
                let (reads, writes) = reg_io(inst);
                let mut max_r = 0u32;
                for &r in reads.iter().chain(&writes) {
                    max_r = max_r.max(r);
                }
                let mut regs_arr = String::from("&[");
                for r in 0..=max_r {
                    if r > 0 {
                        regs_arr.push(',');
                    }
                    if reads.contains(&r) {
                        let _ = write!(regs_arr, "r{r}");
                    } else {
                        regs_arr.push_str("V::UNDEFINED");
                    }
                }
                regs_arr.push(']');
                let dest = writes.first().copied();
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    handlers_len,
                    handler,
                    &roots,
                    &format!(
                        "vm.aot_fallback_op(Op::{:?}, [{a},{b},{c},{d},{e}], {regs_arr}, host)",
                        inst.op
                    ),
                    dest,
                );
            }
        }

        let (_, writes) = reg_io(inst);
        for w in writes {
            invalidate(w, &mut core_reg, &mut global_reg, &mut checked_bindings);
        }
    }

    if !terminated {
        let _ = writeln!(
            out,
            "{ind}if _pf > 0 {{ vm.aot_spend(_pf)?; }} if _po > 0 {{ vm.aot_count_ops(_po); }}"
        );
        if in_match {
            let _ = writeln!(out, "{ind}bb = {end}; continue;");
        }
    }
}
