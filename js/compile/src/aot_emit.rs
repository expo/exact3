//! Super-block Rust code emission for ahead-of-time bytecode translation.
use crate::aot::AotOptions;
use crate::aot_analysis::{
    core_global_is_elidable, innermost_handler, is_pure_for_fuel, is_safepoint, live_regs_list,
    reg_io, DecodedArtifact, DecodedFunc, Inst,
};
use exact_js_vm_api::bytecode::{Constant, HandlerRange, Op};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Default)]
pub(crate) struct SiteCounters {
    pub(crate) call_sites: usize,
    pub(crate) elem_sites: usize,
    pub(crate) set_elem_sites: usize,
    pub(crate) field_sites: usize,
    pub(crate) construct_sites: usize,
    pub(crate) has_sites: usize,
    pub(crate) instanceof_sites: usize,
    pub(crate) regsym_sites: usize,
}

pub(crate) struct EmitCtx<'a> {
    pub(crate) fi: u32,
    pub(crate) f: &'a DecodedFunc,
    pub(crate) art: &'a DecodedArtifact,
    pub(crate) selected: &'a BTreeSet<u32>,
    pub(crate) immut_globals: &'a BTreeMap<u32, u32>,
    pub(crate) live_in: &'a [Vec<u64>],
    pub(crate) live_out: &'a [Vec<u64>],
    pub(crate) hoisted_upvalues: &'a BTreeSet<u32>,
    pub(crate) shadow_cells: &'a BTreeSet<u32>,
    pub(crate) in_match: bool,
    pub(crate) is_resumable: bool,
    pub(crate) opts: &'a AotOptions<'a>,
}

pub(crate) fn reg_slice(start: u32, count: u32) -> String {
    let mut s = String::from("&[");
    for i in 0..count {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, "r{}", start + i);
    }
    s.push(']');
    s
}

pub(crate) fn all_regs_slice(reg_count: u32) -> String {
    let mut s = String::from("&[");
    for r in 0..reg_count {
        if r > 0 {
            s.push(',');
        }
        let _ = write!(s, "r{r}");
    }
    s.push(']');
    s
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_fallible_stmt(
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

/// Emits a fast/slow split where `fast_cond` runs with zero rooting and batched fuel,
/// and the `else` cold branch flushes `_pf + 1`, roots live registers, and calls `slow_expr`.
#[allow(clippy::too_many_arguments)]
fn emit_split(
    out: &mut String,
    ind: &str,
    sub_ind: &str,
    ctx: &EmitCtx<'_>,
    pc: usize,
    handler: Option<HandlerRange>,
    roots: &[u32],
    fast_cond: &str,
    fast_body: &str,
    slow_expr: &str,
    dest: Option<u32>,
    slow_post: Option<&str>,
) {
    let _ = writeln!(out, "{ind}if {fast_cond} {{");
    let _ = writeln!(out, "{sub_ind}{fast_body}");
    let _ = writeln!(out, "{ind}}} else {{");
    let _ = writeln!(
        out,
        "{sub_ind}vm.aot_spend(_pf + 1)?; vm.aot_count_ops(_po + 1); _pf = 0; _po = 0;"
    );
    emit_fallible_stmt(
        out,
        sub_ind,
        ctx.fi,
        pc,
        ctx.f.handlers.len(),
        handler,
        roots,
        slow_expr,
        dest,
    );
    if let Some(post) = slow_post {
        let _ = writeln!(out, "{sub_ind}{post}");
    }
    let _ = writeln!(out, "{ind}}}");
}

pub(crate) fn emit_super_block(
    out: &mut String,
    ind: &str,
    ctx: &EmitCtx<'_>,
    start: usize,
    end: usize,
    sites: &mut SiteCounters,
) {
    let f = ctx.f;
    let art = ctx.art;
    let fi = ctx.fi;
    let handlers_len = f.handlers.len();
    let mut core_reg: BTreeMap<u32, (usize, &[u8])> = BTreeMap::new();
    let mut global_reg: BTreeMap<u32, u32> = BTreeMap::new();
    let mut checked_bindings: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut terminated = false;

    let _ = writeln!(out, "{ind}let mut _pf: u64 = 0;");
    let _ = writeln!(out, "{ind}let mut _po: u64 = 0;");
    let sub_ind = format!("{ind}    ");

    for pc in start..end {
        let inst = &f.code[pc];
        let [a, b, c, _, _] = inst.args;
        let handler = innermost_handler(&f.handlers, pc as u32);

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
                let mut v = live_regs_list(&ctx.live_in[pc], f.reg_count);
                // Shadowed cell values live in `cv{c}` may hold handles not copied into `r*`
                // yet, so root live cell handles (already in `live_in`) or wait: `cv{c}` is
                // ALWAYS stored inside heap cell `r{c}`, and `r{c}` is rooted whenever the
                // cell is live! Wait: if `LoadCell` was replaced by `cv{c}`, `live_in` still
                // contains `c` because liveness ran on the original bytecode! So heap cell
                // `r{c}` is ALWAYS rooted and GC marks `r{c}` -> `cv{c}` automatically!
                v.shrink_to_fit();
                v
            } else {
                Vec::new()
            }
        };

        // 1. Pure ops.
        if is_pure_for_fuel(inst.op, &art.constants, inst) {
            emit_pure_op(
                out,
                ind,
                fi,
                inst,
                art,
                &mut core_reg,
                &mut global_reg,
                &mut checked_bindings,
            );
            let _ = writeln!(out, "{ind}_pf += 1; _po += 1;");
            continue;
        }

        // 2. CheckBinding: inline fast compare.
        if inst.op == Op::CheckBinding {
            if ctx.opts.elide_checks && checked_bindings.contains(&(a, b)) {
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

        // 3. Dead CoreGlobal elision (non-resumable functions only).
        if inst.op == Op::CoreGlobal {
            invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
            if let Some(Constant::String(s)) = art.constants.get(b as usize) {
                core_reg.insert(a, (b as usize, s.as_slice()));
                if !ctx.is_resumable
                    && core_global_is_elidable(f, pc, end, s.as_slice(), ctx.live_in, ctx.live_out)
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

        // 5. Fast/slow-split ops (zero rooting & zero fuel checks on fast path).
        if emit_fast_slow_op(
            out, ind, &sub_ind, ctx, pc, inst, handler, &core_reg, sites, &roots_for,
        ) {
            let (_, writes) = reg_io(inst);
            for w in writes {
                invalidate(w, &mut core_reg, &mut global_reg, &mut checked_bindings);
            }
            continue;
        }

        // 6. Effectful / call instructions.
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
        let roots = roots_for(true);

        if crate::aot::emit_effectful_op(
            out,
            ind,
            ctx,
            pc,
            inst,
            handler,
            &roots,
            call_core,
            call_global,
            sites,
        ) {
            terminated = true;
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
        if ctx.in_match {
            let _ = writeln!(out, "{ind}bb = {end}; continue;");
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_pure_op(
    out: &mut String,
    ind: &str,
    fi: u32,
    inst: &Inst,
    art: &DecodedArtifact,
    core_reg: &mut BTreeMap<u32, (usize, &[u8])>,
    global_reg: &mut BTreeMap<u32, u32>,
    checked_bindings: &mut BTreeSet<(u32, u32)>,
) {
    let [a, b, c, _, _] = inst.args;
    let inv = |r: u32,
               cr: &mut BTreeMap<u32, (usize, &[u8])>,
               gr: &mut BTreeMap<u32, u32>,
               cb: &mut BTreeSet<(u32, u32)>| {
        cr.remove(&r);
        gr.remove(&r);
        cb.retain(|&(reg, _)| reg != r);
    };
    match inst.op {
        Op::LoadInt => {
            inv(a, core_reg, global_reg, checked_bindings);
            let _ = writeln!(out, "{ind}r{a} = V::int({});", b as i32);
        }
        Op::LoadUndef => {
            inv(a, core_reg, global_reg, checked_bindings);
            let _ = writeln!(out, "{ind}r{a} = V::UNDEFINED;");
        }
        Op::LoadNull => {
            inv(a, core_reg, global_reg, checked_bindings);
            let _ = writeln!(out, "{ind}r{a} = V::NULL;");
        }
        Op::LoadBool => {
            inv(a, core_reg, global_reg, checked_bindings);
            let _ = writeln!(out, "{ind}r{a} = V::bool({});", b != 0);
        }
        Op::LoadConst => {
            inv(a, core_reg, global_reg, checked_bindings);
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
            inv(a, core_reg, global_reg, checked_bindings);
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
            inv(a, core_reg, global_reg, checked_bindings);
            global_reg.insert(a, b);
            let _ = writeln!(out, "{ind}r{a} = vm.aot_load_global({b});");
        }
        Op::StoreGlobal => {
            let _ = writeln!(out, "{ind}vm.aot_store_global({a}, r{b}, {fi})?;");
        }
        Op::LoadClosure => {
            inv(a, core_reg, global_reg, checked_bindings);
            let _ = writeln!(out, "{ind}r{a} = closure;");
        }
        Op::CheckFuel | Op::PushTry | Op::PopTry => {}
        Op::Not => {
            inv(a, core_reg, global_reg, checked_bindings);
            let _ = writeln!(out, "{ind}r{a} = V::bool(!vm.aot_truthy(r{b}));");
        }
        Op::IsObject => {
            inv(a, core_reg, global_reg, checked_bindings);
            let _ = writeln!(out, "{ind}r{a} = V::bool(r{b}.is_object());");
        }
        Op::ConstructorResult => {
            inv(a, core_reg, global_reg, checked_bindings);
            let _ = writeln!(
                out,
                "{ind}r{a} = if r{b}.is_object() {{ r{b} }} else {{ r{c} }};"
            );
        }
        _ => unreachable!(),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_fast_slow_op(
    out: &mut String,
    ind: &str,
    sub_ind: &str,
    ctx: &EmitCtx<'_>,
    pc: usize,
    inst: &Inst,
    handler: Option<HandlerRange>,
    core_reg: &BTreeMap<u32, (usize, &[u8])>,
    sites: &mut SiteCounters,
    roots_for: &impl Fn(bool) -> Vec<u32>,
) -> bool {
    let [a, b, c, d, _] = inst.args;
    let f = ctx.f;
    let art = ctx.art;
    match inst.op {
        Op::LoadConst => {
            let slen = match &art.constants[b as usize] {
                Constant::String(s) => s.len() as u64,
                _ => 0,
            };
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some(_v) = vm.aot_const_string_fast({b})"),
                &format!("r{a} = _v; _pf += {}; _po += 1;", 1 + slen),
                &format!("vm.aot_const_string_slow({b})"),
                Some(a),
                None,
            );
        }
        Op::LoadUpvalue => {
            if ctx.hoisted_upvalues.contains(&b) {
                let _ = writeln!(out, "{ind}r{a} = upv{b}; _pf += 1; _po += 1;");
            } else {
                emit_split(
                    out,
                    ind,
                    sub_ind,
                    ctx,
                    pc,
                    handler,
                    &[],
                    &format!("let Some(_v) = vm.aot_load_upvalue_fast(closure, {b})"),
                    &format!("r{a} = _v; _pf += 1; _po += 1;"),
                    &format!("vm.aot_load_upvalue(closure, {b})"),
                    Some(a),
                    None,
                );
            }
        }
        Op::LoadCell => {
            if ctx.shadow_cells.contains(&b) {
                let _ = writeln!(out, "{ind}r{a} = cv{b}; _pf += 1; _po += 1;");
            } else {
                emit_split(
                    out,
                    ind,
                    sub_ind,
                    ctx,
                    pc,
                    handler,
                    &[],
                    &format!("let Some(_v) = vm.aot_load_cell_fast(r{b})"),
                    &format!("r{a} = _v; _pf += 1; _po += 1;"),
                    &format!("vm.aot_load_cell(r{b})"),
                    Some(a),
                    None,
                );
            }
        }
        Op::StoreCell => {
            let roots = roots_for(true);
            let shadow = ctx.shadow_cells.contains(&a);
            let fast_body = if shadow {
                format!("cv{a} = r{b}; _pf += 1; _po += 1;")
            } else {
                "_pf += 1; _po += 1;".to_string()
            };
            let slow_post = if shadow {
                Some(format!("cv{a} = r{b};"))
            } else {
                None
            };
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("vm.aot_store_cell_fast(r{a}, r{b})"),
                &fast_body,
                &format!("vm.aot_store_cell(r{a}, r{b})"),
                None,
                slow_post.as_deref(),
            );
        }
        Op::NewCell => {
            let roots = roots_for(true);
            let shadow = ctx.shadow_cells.contains(&a);
            let fast_body = if shadow {
                format!("r{a} = _v; cv{a} = r{b}; _pf += 1; _po += 1;")
            } else {
                format!("r{a} = _v; _pf += 1; _po += 1;")
            };
            let slow_post = if shadow {
                Some(format!("cv{a} = r{b};"))
            } else {
                None
            };
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some(_v) = vm.aot_new_cell_fast(r{b})"),
                &fast_body,
                &format!("vm.aot_new_cell(r{b})"),
                Some(a),
                slow_post.as_deref(),
            );
        }
        Op::NewObject => {
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some(_v) = vm.aot_new_object_fast({b})"),
                &format!("r{a} = _v; _pf += 1; _po += 1;"),
                &format!("vm.aot_new_object({b})"),
                Some(a),
                None,
            );
        }
        Op::NewArray => {
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                "let Some(_v) = vm.aot_new_array_fast()",
                &format!("r{a} = _v; _pf += 1; _po += 1;"),
                "vm.aot_new_array()",
                Some(a),
                None,
            );
        }
        Op::NewClosure => {
            let upvs = reg_slice(c, d);
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some(_v) = vm.aot_new_closure_fast({b}, {upvs})"),
                &format!("r{a} = _v; _pf += 1; _po += 1;"),
                &format!("vm.aot_new_closure({b}, {upvs})"),
                Some(a),
                None,
            );
        }
        Op::GetProp => {
            let gsite = f.site_base + d as usize;
            let is_len = matches!(
                art.constants.get(c as usize),
                Some(Constant::String(s)) if s.as_slice() == b"length"
            );
            let fast_fn = if is_len {
                "aot_get_prop_len_fast"
            } else {
                "aot_get_prop_fast"
            };
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some((_v, _ef)) = vm.{fast_fn}(r{b}, {gsite})"),
                &format!("r{a} = _v; _pf += 1 + _ef; _po += 1;"),
                &format!("vm.aot_get_prop_slow(r{b}, {c}, {d}, {gsite}, host)"),
                Some(a),
                None,
            );
        }
        Op::SetProp => {
            let gsite = f.site_base + d as usize;
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some(_ef) = vm.aot_set_prop_fast(r{a}, r{c}, {gsite})"),
                "_pf += 1 + _ef; _po += 1;",
                &format!("vm.aot_set_prop_slow(r{a}, {b}, r{c}, {d}, {gsite}, host)"),
                None,
                None,
            );
        }
        Op::GetElem => {
            let esite = sites.elem_sites;
            sites.elem_sites += 1;
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some((_v, _ef)) = vm.aot_get_elem_fast(r{b}, r{c}, {esite})"),
                &format!("r{a} = _v; _pf += 1 + _ef; _po += 1;"),
                &format!("vm.aot_get_elem_slow(r{b}, r{c}, {esite}, host)"),
                Some(a),
                None,
            );
        }
        Op::SetElem => {
            let sesite = sites.set_elem_sites;
            sites.set_elem_sites += 1;
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some(_ef) = vm.aot_set_elem_fast({sesite}, r{a}, r{b}, r{c})"),
                "_pf += 1 + _ef; _po += 1;",
                &format!("vm.aot_set_elem_slow({sesite}, r{a}, r{b}, r{c}, host)"),
                None,
                None,
            );
        }
        Op::StrictEq => {
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &[],
                &format!("let Some((_v, _ef)) = vm.aot_strict_eq_fast(r{b}, r{c})"),
                &format!("r{a} = _v; _pf += 1 + _ef; _po += 1;"),
                &format!("vm.aot_strict_eq(r{b}, r{c})"),
                Some(a),
                None,
            );
        }
        Op::Eq => {
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some(_v) = Realm::aot_eq_fast(r{b}, r{c})"),
                &format!("r{a} = _v; _pf += 1; _po += 1;"),
                &format!("vm.aot_eq(r{b}, r{c}, host)"),
                Some(a),
                None,
            );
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
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let (Some(_x), Some(_y)) = (r{b}.as_number(), r{c}.as_number())"),
                &format!("r{a} = {fast_expr}; _pf += 1; _po += 1;"),
                &slow_expr,
                Some(a),
                None,
            );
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
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let (Some(_x), Some(_y)) = (r{b}.as_number(), r{c}.as_number())"),
                &format!("r{a} = V::bool({cmp}); _pf += 1; _po += 1;"),
                &format!("vm.aot_cmp(Op::{:?}, r{b}, r{c}, host)", inst.op),
                Some(a),
                None,
            );
        }
        Op::BitAnd | Op::BitOr | Op::BitXor | Op::Shl | Op::Shr | Op::UShr => {
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!(
                    "let Some(_v) = vm.aot_bit_bin_fast(Op::{:?}, r{b}, r{c})",
                    inst.op
                ),
                &format!("r{a} = _v; _pf += 1; _po += 1;"),
                &format!("vm.aot_bit_bin(Op::{:?}, r{b}, r{c}, host)", inst.op),
                Some(a),
                None,
            );
        }
        Op::ToNumber | Op::ToNumeric | Op::Neg => {
            let (fast_expr, slow_expr) = match inst.op {
                Op::ToNumber => ("V::number(_x)", format!("vm.aot_to_number(r{b}, host)")),
                Op::ToNumeric => ("V::number(_x)", format!("vm.aot_to_numeric(r{b}, host)")),
                Op::Neg => ("V::number(-_x)", format!("vm.aot_neg(r{b}, host)")),
                _ => unreachable!(),
            };
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some(_x) = r{b}.as_number()"),
                &format!("r{a} = {fast_expr}; _pf += 1; _po += 1;"),
                &slow_expr,
                Some(a),
                None,
            );
        }
        Op::TypeOf => {
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some((_v, _ef)) = vm.aot_typeof_fast(r{b})"),
                &format!("r{a} = _v; _pf += 1 + _ef; _po += 1;"),
                &format!("vm.aot_typeof(r{b})"),
                Some(a),
                None,
            );
        }
        Op::HasProperty => {
            let hsite = sites.has_sites;
            sites.has_sites += 1;
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some((_v, _ef)) = vm.aot_has_property_fast({hsite}, r{b}, r{c})"),
                &format!("r{a} = _v; _pf += 1 + _ef; _po += 1;"),
                &format!("vm.aot_has_property_slow({hsite}, r{b}, r{c}, host)"),
                Some(a),
                None,
            );
        }
        Op::InstanceOf => {
            let isite = sites.instanceof_sites;
            sites.instanceof_sites += 1;
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some((_v, _ef)) = vm.aot_instance_of_fast({isite}, r{b}, r{c})"),
                &format!("r{a} = _v; _pf += 1 + _ef; _po += 1;"),
                &format!("vm.aot_instance_of_slow({isite}, r{b}, r{c}, host)"),
                Some(a),
                None,
            );
        }
        Op::RegistrySymbol => {
            let rsite = sites.regsym_sites;
            sites.regsym_sites += 1;
            let roots = roots_for(true);
            emit_split(
                out,
                ind,
                sub_ind,
                ctx,
                pc,
                handler,
                &roots,
                &format!("let Some((_v, _ef)) = vm.aot_registry_symbol_fast({rsite}, r{b}, r{c})"),
                &format!("r{a} = _v; _pf += 1 + _ef; _po += 1;"),
                &format!("vm.aot_registry_symbol_slow({rsite}, r{b}, r{c})"),
                Some(a),
                None,
            );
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
                sub_ind,
                ctx.fi,
                pc,
                f.handlers.len(),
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
        _ => return false,
    }
    true
}
