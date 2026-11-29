//! Translates verified register bytecode into safe Rust source code
//! compiled at app bake time (LLP 1189 exploration).
use crate::aot_analysis::{
    bit_is_set, compute_liveness, decode_artifact, detect_suspensions,
    find_immutable_global_closures, find_shadowable_cells, format_bytes32, reg_io, DecodedArtifact,
    DecodedFunc, Inst,
};
use crate::aot_emit::{
    all_regs_slice, emit_fallible_stmt, emit_super_block, reg_slice, EmitCtx, SiteCounters,
};
use exact_js_vm_api::bytecode::{HandlerRange, Op};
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
    /// Shadow non-mutated local `NewCell`s in Rust locals to eliminate `LoadCell` lookups.
    pub shadow_cells: bool,
}

impl Default for AotOptions<'_> {
    fn default() -> Self {
        Self {
            selection: Selection::All,
            module_name: "AOT_MODULE",
            direct_calls: true,
            elide_checks: true,
            hoist_upvalues: true,
            shadow_cells: true,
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
        "pub static {}: CompiledModule = CompiledModule {{\n    bytecode_digest: {},\n    header_digest: {},\n    func_count: {},\n    call_sites: {},\n    elem_sites: {},\n    set_elem_sites: {},\n    field_sites: {},\n    construct_sites: {},\n    has_sites: {},\n    instanceof_sites: {},\n    regsym_sites: {},\n    functions: AOT_FUNCTIONS,\n}};",
        opts.module_name,
        format_bytes32(&art.module_digest),
        format_bytes32(&art.header_digest),
        art.functions.len(),
        sites.call_sites,
        sites.elem_sites,
        sites.set_elem_sites,
        sites.field_sites,
        sites.construct_sites,
        sites.has_sites,
        sites.instanceof_sites,
        sites.regsym_sites,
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
    let shadow_cells = if opts.shadow_cells && !is_resumable {
        find_shadowable_cells(f, art, &live_in)
    } else {
        BTreeSet::new()
    };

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

    let entry_live = live_in.first();
    for &r in &used_regs {
        if is_resumable {
            let _ = writeln!(
                out,
                "    let mut r{r}: V = init.get({r}).copied().unwrap_or(V::UNDEFINED);"
            );
        } else if entry_live.is_some_and(|bits| bit_is_set(bits, r)) {
            let _ = writeln!(
                out,
                "    let mut r{r}: V = args.get({r}).copied().unwrap_or(V::UNDEFINED);"
            );
        } else {
            let _ = writeln!(out, "    let mut r{r}: V = V::UNDEFINED;");
        }
    }
    for &c in &shadow_cells {
        let _ = writeln!(out, "    let mut cv{c}: V = V::UNDEFINED;");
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

    let ctx = EmitCtx {
        fi,
        f,
        art,
        selected,
        immut_globals,
        live_in: &live_in,
        live_out: &live_out,
        hoisted_upvalues: &hoisted_upvalues,
        shadow_cells: &shadow_cells,
        in_match: !single_block,
        is_resumable,
        opts,
    };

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
        emit_super_block(out, indent, &ctx, start_pc as usize, end_pc as usize, sites);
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

/// Emits calls and less-common effectful opcodes; returns `true` if block terminated.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_effectful_op(
    out: &mut String,
    ind: &str,
    ctx: &EmitCtx<'_>,
    pc: usize,
    inst: &Inst,
    handler: Option<HandlerRange>,
    roots: &[u32],
    call_core: Option<(usize, &[u8])>,
    call_global: Option<u32>,
    sites: &mut SiteCounters,
) -> bool {
    let [a, b, c, d, e] = inst.args;
    let fi = ctx.fi;
    let hl = ctx.f.handlers.len();
    let mut terminated = false;
    match inst.op {
        Op::StoreGlobal => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_store_global({a}, r{b}, {fi})"),
            None,
        ),
        Op::ArrayPush => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_array_push(r{a}, r{b})"),
            None,
        ),
        Op::ArrayHole => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_array_hole(r{a})"),
            None,
        ),
        Op::ArrayLen => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            &[],
            &format!("vm.aot_array_len(r{b})"),
            Some(a),
        ),
        Op::DeleteProp => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_delete_prop(r{b}, {c}, host)"),
            Some(a),
        ),
        Op::DeleteElem => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_delete_elem(r{b}, r{c}, host)"),
            Some(a),
        ),
        Op::GetSuper => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_get_super(r{b}, r{c}, r{d}, host)"),
            Some(a),
        ),
        Op::Call => {
            if let Some((key_idx, name)) = call_core {
                match name {
                    b"\0generatorStart" | b"\0asyncGeneratorStart" => {
                        let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                        let async_flag = name == b"\0asyncGeneratorStart";
                        let snap = all_regs_slice(ctx.f.reg_count);
                        let next_pc = pc + 1;
                        let _ = writeln!(
                            out,
                            "{ind}return vm.aot_generator_start({async_flag}, {next_pc}, {snap}, argc, host);"
                        );
                        if !ctx.in_match {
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
                            hl,
                            handler,
                            roots,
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
                        let snap = all_regs_slice(ctx.f.reg_count);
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
                        let snap = all_regs_slice(ctx.f.reg_count);
                        let next_pc = pc + 1;
                        let _ = writeln!(
                            out,
                            "{ind}return vm.aot_await({val_expr}, {next_pc}, {a}, {snap}, argc, host);"
                        );
                    }
                    b"\0resumeKind" => emit_fallible_stmt(
                        out,
                        ind,
                        fi,
                        pc,
                        hl,
                        handler,
                        &[],
                        "vm.aot_resume_kind()",
                        Some(a),
                    ),
                    b"\0argumentCount" => emit_fallible_stmt(
                        out,
                        ind,
                        fi,
                        pc,
                        hl,
                        handler,
                        &[],
                        "vm.aot_argument_count(argc)",
                        Some(a),
                    ),
                    b"\0propertyKey" if d >= 1 => emit_fallible_stmt(
                        out,
                        ind,
                        fi,
                        pc,
                        hl,
                        handler,
                        roots,
                        &format!("vm.aot_property_key(r{c}, host)"),
                        Some(a),
                    ),
                    b"\0function" => {
                        let sl = reg_slice(c, d);
                        emit_fallible_stmt(
                            out,
                            ind,
                            fi,
                            pc,
                            hl,
                            handler,
                            roots,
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
                            hl,
                            handler,
                            roots,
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
                            hl,
                            handler,
                            roots,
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
                    hl,
                    handler,
                    roots,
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
                .and_then(|g| ctx.immut_globals.get(&g).copied())
                .filter(|fid| ctx.selected.contains(fid));
            if let Some(tf) = target_direct {
                let tf_body = &ctx.art.functions[tf as usize];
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
                emit_fallible_stmt(out, ind, fi, pc, hl, handler, roots, &expr, Some(a));
            } else {
                let sl = reg_slice(d, e);
                emit_fallible_stmt(
                    out,
                    ind,
                    fi,
                    pc,
                    hl,
                    handler,
                    roots,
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
                hl,
                handler,
                roots,
                &format!("vm.aot_call_constructor(r{b}, r{c}, {sl}, host)"),
                Some(a),
            );
        }
        Op::BitNot => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_bit_not(r{b}, host)"),
            Some(a),
        ),
        Op::ErrorConstructor => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            &[],
            &format!("vm.aot_error_ctor({b})"),
            Some(a),
        ),
        Op::RestArgs => {
            let src = if ctx.is_resumable { "init" } else { "args" };
            emit_fallible_stmt(
                out,
                ind,
                fi,
                pc,
                hl,
                handler,
                roots,
                &format!("vm.aot_rest_args({src}, {b})"),
                Some(a),
            );
        }
        Op::CallExport => {
            let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
            let src = if ctx.is_resumable { "init" } else { "args" };
            emit_fallible_stmt(
                out,
                ind,
                fi,
                pc,
                hl,
                handler,
                roots,
                &format!("vm.aot_call_export(r{b}, {src}, host)"),
                Some(a),
            );
        }
        Op::StrConcat => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_str_concat(r{b}, r{c}, host)"),
            Some(a),
        ),
        Op::StrLen => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            &[],
            &format!("vm.aot_str_len(r{b})"),
            Some(a),
        ),
        Op::StrCharCodeAt => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            &[],
            &format!("vm.aot_str_char_code_at(r{b}, r{c})"),
            Some(a),
        ),
        Op::StrSlice => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_str_slice(r{b}, r{c}, r{d})"),
            Some(a),
        ),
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
                    "{ind}        r{} = vm.aot_catch(err, {fi}, {pc}, {hl})?;",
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
        Op::NewClass => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_new_class(r{b}, r{c})"),
            Some(a),
        ),
        Op::NewInstance => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_new_instance(r{b})"),
            Some(a),
        ),
        Op::Constructor => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_constructor(r{b})"),
            Some(a),
        ),
        Op::Getter => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_getter(r{b})"),
            Some(a),
        ),
        Op::RegExpGlobal => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            "vm.aot_regexp_global()",
            Some(a),
        ),
        Op::RegExpLiteral => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_regexp_literal({b}, {c})"),
            Some(a),
        ),
        Op::TypedGlobal => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_typed_global({b})"),
            Some(a),
        ),
        Op::BigIntLiteral => emit_fallible_stmt(
            out,
            ind,
            fi,
            pc,
            hl,
            handler,
            roots,
            &format!("vm.aot_bigint_literal({b})"),
            Some(a),
        ),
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
                hl,
                handler,
                roots,
                &format!(
                    "vm.aot_fallback_op(Op::{:?}, [{a},{b},{c},{d},{e}], {regs_arr}, host)",
                    inst.op
                ),
                dest,
            );
        }
    }
    terminated
}
