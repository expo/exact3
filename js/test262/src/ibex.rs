//! The `ibex3` VM (`ibex-compile` + `ibex-vm`) as an engine under test
//! (LLP 1208 D5 Bar 2, LLP 1210.003 D3).
//!
//! Runs in Exact 3's hardened profile (`lockdown = true`, `allow_eval = false`):
//! strict scripts and ES modules execute directly without a function wrapper,
//! Stage-3 `Temporal` and disabled `eval`/`Function` are classified as
//! unsupported, and thrown errors are classified by their prototype/constructor
//! identity rather than a spoofable `.name` property.
use crate::run::End;
use crate::{Engine, Kind, Limits, Phase, Profile, Program, Refused};
use ibex_bc::verify_module_header;
use ibex_compile::{
    compile_source, compile_with_resolver, CompileOptions, ImportKind, ModuleFormat,
    ModuleResolver, ResolveError, ResolveRequest, ResolvedModule,
};
use ibex_value::{HeapPtr32, Value};
use ibex_vm::object::{
    alloc_object_with_proto, get_prop_result, prototype_of, put_own_prop_unchecked,
};
use ibex_vm::{
    alloc_external_native_fn, register_named_external_native, restore_snapshot, save_snapshot, Vm,
    VmConfig, VmError,
};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub struct IbexEngine;

const RESOLUTION_TAG: &str = "__t262_resolution__:";
const EVAL_DISABLED_MSG: &str = "eval() is disabled in capability-lockdown mode";
const FUNCTION_DISABLED_MSG: &str = "Function constructor is disabled in capability-safe mode";
const HOST_NATIVE_NAME: &str = "exact.test262.host";
const OP_DETACH_ARRAY_BUFFER: u16 = 0;

/// Per-run wall-clock deadline leaving headroom inside the 20 s worker timeout.
const WALL_DEADLINE: Duration = Duration::from_secs(18);

pub struct Unit {
    prelude_ibc: Option<Vec<u8>>,
    entry_ibc: Vec<u8>,
}

fn script_filename(path: &str) -> String {
    // Use `.cjs` so `ibex-compile`'s `SourceType::from_path` selects `SourceType::cjs()`
    // (pure ES Script goal, rather than Oxc's `Unambiguous` default which rejects
    // Annex B HTML comments in scripts).
    let stem = path
        .strip_suffix(".js")
        .or_else(|| path.strip_suffix(".mjs"))
        .or_else(|| path.strip_suffix(".cjs"))
        .or_else(|| path.strip_suffix(".ts"))
        .unwrap_or(path);
    format!("{stem}.cjs")
}

fn is_regexp_parse_error(msg: &str) -> bool {
    msg.contains("Invalid Unicode property escape")
        || msg.contains("Invalid empty capture group name in RegExp literal")
}

fn check_syntax(source: &str, is_module: bool, offset_base: usize) -> Result<(), Refused> {
    let allocator = Allocator::default();
    let ty = if is_module {
        SourceType::mjs()
    } else {
        SourceType::default().with_script(true)
    };
    let parsed = Parser::new(&allocator, source, ty).parse();
    if let Some(d) = parsed.diagnostics.first() {
        let at = d
            .labels
            .first()
            .map(|l| offset_base + l.offset() as usize)
            .unwrap_or(offset_base);
        return Err(Refused::Error {
            phase: Phase::Parse,
            name: "SyntaxError".into(),
            detail: d.message.to_string(),
            at: Some(at),
        });
    }
    let built = SemanticBuilder::new()
        .with_build_nodes(true)
        .with_check_syntax_error(true)
        .build(&parsed.program);
    if let Some(d) = built.diagnostics.first() {
        let at = d
            .labels
            .first()
            .map(|l| offset_base + l.offset() as usize)
            .unwrap_or(offset_base);
        return Err(Refused::Error {
            phase: Phase::Parse,
            name: "SyntaxError".into(),
            detail: d.message.to_string(),
            at: Some(at),
        });
    }
    Ok(())
}

struct Test262Resolver<'a> {
    entry_path: &'a str,
    entry_source: &'a str,
    prelude_len: usize,
    fixture: &'a dyn Fn(&str, &str) -> Option<String>,
    fixture_parse_error: Option<Refused>,
}

impl ModuleResolver for Test262Resolver<'_> {
    fn resolve(&mut self, req: ResolveRequest<'_>) -> Result<ResolvedModule, ResolveError> {
        let Some(importer) = req.importer_id else {
            return Ok(ResolvedModule {
                id: self.entry_path.to_string(),
                source: self.entry_source.to_string(),
                format: ModuleFormat::Esm,
                package_id: "test262".into(),
                side_effects: true,
                inject_globals: Vec::new(),
            });
        };
        let resolved_id = crate::suite::resolve(importer, req.specifier).ok_or_else(|| {
            ResolveError::new(format!(
                "{RESOLUTION_TAG}cannot resolve {:?} from {importer}",
                req.specifier
            ))
        })?;
        let source = (self.fixture)(importer, req.specifier).ok_or_else(|| {
            ResolveError::new(format!(
                "{RESOLUTION_TAG}missing fixture {:?} from {importer}",
                req.specifier
            ))
        })?;
        let format = if req.import_kind == ImportKind::Asset && resolved_id.ends_with(".json") {
            ModuleFormat::Json
        } else {
            if let Err(err) = check_syntax(&source, true, self.prelude_len) {
                if self.fixture_parse_error.is_none() {
                    let resolved_err = match err {
                        Refused::Error {
                            name, detail, at, ..
                        } => Refused::Error {
                            phase: Phase::Resolution,
                            name,
                            detail,
                            at,
                        },
                        other => other,
                    };
                    self.fixture_parse_error = Some(resolved_err);
                }
            }
            ModuleFormat::Esm
        };
        Ok(ResolvedModule {
            id: resolved_id,
            source,
            format,
            package_id: "test262".into(),
            side_effects: true,
            inject_globals: Vec::new(),
        })
    }
}

fn test262_host_dispatch(
    vm: &mut Vm,
    _this_val: Value,
    args: &[Value],
    op_id: u16,
) -> Result<Value, Value> {
    match op_id {
        OP_DETACH_ARRAY_BUFFER => {
            let buf = args.first().copied().unwrap_or(Value::UNDEFINED);
            vm.detach_array_buffer(buf)
                .map_err(|e| vm.make_type_error(&e.to_string()))?;
            Ok(Value::UNDEFINED)
        }
        _ => Err(vm.make_type_error("unknown test262 host op")),
    }
}

fn install_test262_host(vm: &mut Vm) -> Result<(), VmError> {
    let mod_id = register_named_external_native(HOST_NATIVE_NAME, test262_host_dispatch);
    let obj_proto = vm.roots.intrinsics.object_proto;
    let host_obj = alloc_object_with_proto(vm, obj_proto, 4).map_err(|_| VmError::OutOfMemory)?;
    let r_host = vm.push_root(Value::from_object(host_obj));

    let detach_fn =
        alloc_external_native_fn(vm, "detachArrayBuffer", mod_id, OP_DETACH_ARRAY_BUFFER)
            .map_err(|_| VmError::OutOfMemory)?;
    let r_detach = vm.push_root(Value::from_object(detach_fn));

    let host_ptr = vm.root_at(r_host).as_ptr().unwrap();
    let global_val = Value::from_object(vm.roots.intrinsics.global_obj);
    let global_atom = vm.roots.atoms.intern("global");
    put_own_prop_unchecked(vm, host_ptr, global_atom, global_val)
        .map_err(|_| VmError::OutOfMemory)?;

    let host_ptr = vm.root_at(r_host).as_ptr().unwrap();
    let detach_val = vm.root_at(r_detach);
    let detach_atom = vm.roots.atoms.intern("detachArrayBuffer");
    put_own_prop_unchecked(vm, host_ptr, detach_atom, detach_val)
        .map_err(|_| VmError::OutOfMemory)?;

    let host_val = vm.root_at(r_host);
    vm.pop_roots(r_host);
    vm.set_global("$262", host_val)?;
    Ok(())
}

fn global_error_proto(vm: &mut Vm, ctor_name: &str) -> Option<HeapPtr32> {
    let ctor = vm.get_global(ctor_name);
    if !ctor.is_object() {
        return None;
    }
    let proto = get_prop_result(vm, ctor, vm.wk.prototype, None).ok()?;
    if proto.is_object() {
        proto.as_ptr()
    } else {
        None
    }
}

fn intrinsic_error_name(vm: &mut Vm, val: Value) -> Option<&'static str> {
    if !val.is_object() {
        return None;
    }
    let r_val = vm.push_root(val);
    let uri_proto = global_error_proto(vm, "URIError");
    let eval_proto = global_error_proto(vm, "EvalError");
    let agg_proto = global_error_proto(vm, "AggregateError");
    let test262_proto = global_error_proto(vm, "Test262Error");
    let intr = vm.roots.intrinsics;
    let mut cur = vm.root_at(r_val);
    vm.pop_roots(r_val);

    let mut depth = 0usize;
    while depth < 64 {
        let proto = prototype_of(vm, cur);
        if proto.is_null() {
            return None;
        }
        if proto == intr.type_error_proto {
            return Some("TypeError");
        }
        if proto == intr.range_error_proto {
            return Some("RangeError");
        }
        if proto == intr.reference_error_proto {
            return Some("ReferenceError");
        }
        if proto == intr.syntax_error_proto {
            return Some("SyntaxError");
        }
        if uri_proto == Some(proto) {
            return Some("URIError");
        }
        if eval_proto == Some(proto) {
            return Some("EvalError");
        }
        if agg_proto == Some(proto) {
            return Some("AggregateError");
        }
        if test262_proto == Some(proto) {
            return Some("Test262Error");
        }
        if proto == intr.error_proto {
            return Some("Error");
        }
        cur = Value::from_object(proto);
        depth += 1;
    }
    None
}

fn classify_thrown_value(vm: &mut Vm, exc: Value) -> End {
    let r_exc = vm.push_root(exc);

    let message = if exc.is_object() {
        match get_prop_result(vm, exc, vm.wk.message, None) {
            Ok(m) if !m.is_undefined() => vm.format_value(m),
            _ => {
                let v = vm.root_at(r_exc);
                vm.format_value(v)
            }
        }
    } else {
        vm.format_value(exc)
    };

    let exc_live = vm.root_at(r_exc);
    let intrinsic = intrinsic_error_name(vm, exc_live);

    // Exact 3 hardened-profile refusals for eval/Function are classified as
    // unsupported per LLP 1208 D5 Bar 2 (never counted as a TypeError pass).
    if intrinsic == Some("TypeError") {
        if message == EVAL_DISABLED_MSG {
            vm.pop_roots(r_exc);
            return End::Unsupported("eval-disabled".into());
        }
        if message == FUNCTION_DISABLED_MSG {
            vm.pop_roots(r_exc);
            return End::Unsupported("Function-disabled".into());
        }
    }

    let name = if let Some(n) = intrinsic {
        Some(n.to_string())
    } else {
        let exc_live = vm.root_at(r_exc);
        if exc_live.is_object() {
            let obj_ctor = Value::from_object(vm.roots.intrinsics.object_ctor);
            match get_prop_result(vm, exc_live, vm.wk.constructor, None) {
                Ok(ctor) if ctor.is_object() && ctor != obj_ctor => {
                    match get_prop_result(vm, ctor, vm.wk.name, None) {
                        Ok(n) if n.is_string() => {
                            let s = vm.format_value(n);
                            if !s.is_empty() && s != "Object" {
                                Some(s)
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                }
                _ => None,
            }
        } else {
            None
        }
    };

    vm.pop_roots(r_exc);
    End::Threw { name, message }
}

fn map_vm_error(vm: &mut Vm, err: VmError) -> End {
    match err {
        VmError::Thrown(_) => {
            let exc = vm.roots.pending_exception;
            classify_thrown_value(vm, exc)
        }
        VmError::OutOfMemory => End::Trapped("heap limit".into()),
        VmError::BudgetExceeded => End::Trapped("fuel or wall limit".into()),
        VmError::Verify(detail) => End::RunRefused("ibex.verify".into(), detail),
        VmError::Internal(detail) => End::Trapped(format!("internal: {detail}")),
    }
}

fn snapshot_round_trip(vm: &mut Vm, limits: Limits) -> Result<(), String> {
    let snap = save_snapshot(vm).map_err(|e| format!("snapshot: {e}"))?;
    let cfg = VmConfig {
        max_heap_bytes: limits.heap_bytes,
        fuel_budget: limits.call_fuel.saturating_add(limits.task_fuel),
        lockdown: true,
        allow_eval: false,
        ..VmConfig::default()
    };
    let mut restored = restore_snapshot(&snap, cfg).map_err(|e| format!("restore: {e}"))?;
    let again = save_snapshot(&mut restored).map_err(|e| format!("re-snapshot: {e}"))?;
    if again != snap {
        return Err("the restored realm encodes a different snapshot".into());
    }
    Ok(())
}

impl Engine for IbexEngine {
    type Unit = Unit;

    fn name(&self) -> &'static str {
        "ibex"
    }

    fn profile(&self) -> Profile {
        Profile {
            sloppy: false,
            can_block: false,
            unsupported: &[
                // Stage-3 Temporal (outside ES2024; LLP 1208 D5 Bar 2).
                "Temporal",
                // Shared memory / blocking agents ([[CanBlock]] = false, zero COOP/COEP).
                "Atomics",
                "Atomics.waitAsync",
                "SharedArrayBuffer",
                // Multi-realm / host-only Test262 extensions outside single-realm capability-safe mode.
                "cross-realm",
                "ShadowRealm",
                "IsHTMLDDA",
                "host-gc-required",
            ],
            unsupported_prefixes: &[
                ("test/built-ins/Temporal/", "Temporal"),
                ("test/intl402/Temporal/", "Temporal"),
                ("test/language/eval-code/", "eval-disabled"),
                ("test/annexB/language/eval-code/", "eval-disabled"),
                ("test/built-ins/eval/", "eval-disabled"),
            ],
        }
    }

    fn compile(&self, program: &Program<'_>) -> Result<Unit, Refused> {
        match program.kind {
            Kind::Script { strict: false } => Err(Refused::Unsupported {
                code: "sloppy-mode".into(),
                detail: "ibex3 runs strict code only".into(),
                at: None,
            }),
            Kind::Script { strict: true } => {
                check_syntax(program.text, false, 0)?;
                let opts = CompileOptions {
                    is_typescript: false,
                    filename: script_filename(program.path),
                    return_module_namespace: false,
                    ..CompileOptions::default()
                };
                let entry_ibc = compile_source(program.text, &opts).map_err(|e| {
                    if is_regexp_parse_error(&e.message) {
                        Refused::Error {
                            phase: Phase::Parse,
                            name: "SyntaxError".into(),
                            detail: e.message,
                            at: Some(program.prelude_len),
                        }
                    } else {
                        Refused::Unsupported {
                            code: "ibex.compile".into(),
                            detail: e.message,
                            at: None,
                        }
                    }
                })?;
                verify_module_header(&entry_ibc).map_err(|e| Refused::Unsupported {
                    code: "ibex.verify".into(),
                    detail: e.to_string(),
                    at: None,
                })?;
                Ok(Unit {
                    prelude_ibc: None,
                    entry_ibc,
                })
            }
            Kind::Module => {
                let (prelude, test_src) = program.text.split_at(program.prelude_len);
                let prelude_ibc = if prelude.is_empty() {
                    None
                } else {
                    check_syntax(prelude, false, 0)?;
                    let prelude_opts = CompileOptions {
                        is_typescript: false,
                        filename: "test262_prelude.ibex_script".into(),
                        return_module_namespace: false,
                        ..CompileOptions::default()
                    };
                    let bytes = compile_source(prelude, &prelude_opts).map_err(|e| {
                        Refused::Unsupported {
                            code: "ibex.compile".into(),
                            detail: format!("in prelude: {}", e.message),
                            at: Some(0),
                        }
                    })?;
                    verify_module_header(&bytes).map_err(|e| Refused::Unsupported {
                        code: "ibex.verify".into(),
                        detail: e.to_string(),
                        at: Some(0),
                    })?;
                    Some(bytes)
                };

                check_syntax(test_src, true, program.prelude_len)?;

                let mut resolver = Test262Resolver {
                    entry_path: program.path,
                    entry_source: test_src,
                    prelude_len: program.prelude_len,
                    fixture: program.fixture,
                    fixture_parse_error: None,
                };
                let mod_opts = CompileOptions {
                    is_typescript: false,
                    filename: program.path.to_string(),
                    return_module_namespace: false,
                    ..CompileOptions::default()
                };
                let entry_ibc = match compile_with_resolver(program.path, &mut resolver, &mod_opts)
                {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        if let Some(parse_err) = resolver.fixture_parse_error {
                            return Err(parse_err);
                        }
                        let msg = e.message;
                        if msg.contains("does not provide an export named")
                            || msg.contains("has ambiguous star export")
                            || msg.contains(RESOLUTION_TAG)
                            || (msg.contains(".json:") && msg.contains("JSON"))
                        {
                            return Err(Refused::Error {
                                phase: Phase::Resolution,
                                name: "SyntaxError".into(),
                                detail: msg.replace(RESOLUTION_TAG, ""),
                                at: Some(program.prelude_len),
                            });
                        }
                        if msg.contains("SyntaxError: duplicate export")
                            || msg.contains("SyntaxError: duplicate default export")
                            || (msg.contains("SyntaxError: export ")
                                && msg.contains(" is not defined"))
                            || is_regexp_parse_error(&msg)
                        {
                            return Err(Refused::Error {
                                phase: Phase::Parse,
                                name: "SyntaxError".into(),
                                detail: msg,
                                at: Some(program.prelude_len),
                            });
                        }
                        return Err(Refused::Unsupported {
                            code: "ibex.compile".into(),
                            detail: msg,
                            at: None,
                        });
                    }
                };
                verify_module_header(&entry_ibc).map_err(|e| Refused::Unsupported {
                    code: "ibex.verify".into(),
                    detail: e.to_string(),
                    at: None,
                })?;
                Ok(Unit {
                    prelude_ibc,
                    entry_ibc,
                })
            }
        }
    }

    fn execute(&self, unit: Unit, limits: Limits, images: bool) -> (End, Option<String>) {
        let cfg = VmConfig {
            max_heap_bytes: limits.heap_bytes,
            fuel_budget: limits.call_fuel.saturating_add(limits.task_fuel),
            lockdown: true,
            allow_eval: false,
            ..VmConfig::default()
        };
        let mut vm = match Vm::new(cfg) {
            Ok(vm) => vm,
            Err(e) => return (End::Trapped(format!("vm init: {e}")), None),
        };
        // Warm `vm.roots.empty_str` so lazy implicit `Function.prototype.name`
        // lookups never observe an uninitialized null `empty_str` pointer.
        if vm.get_empty_str().is_err() {
            return (End::Trapped("heap limit".into()), None);
        }
        vm.set_deadline(Some(Instant::now() + WALL_DEADLINE));

        let printed_buf = Rc::new(RefCell::new(String::new()));
        let sink_buf = Rc::clone(&printed_buf);
        vm.print_sink = Some(Box::new(move |line: &str| {
            let mut buf = sink_buf.borrow_mut();
            buf.push_str(line);
            buf.push('\n');
        }));

        if let Err(e) = install_test262_host(&mut vm) {
            let printed = printed_buf.borrow().clone();
            return (map_vm_error(&mut vm, e), Some(printed));
        }

        if let Some(prelude_ibc) = unit.prelude_ibc {
            if let Err(e) = vm.run_module(prelude_ibc) {
                let end = map_vm_error(&mut vm, e);
                let printed = printed_buf.borrow().clone();
                return (end, Some(printed));
            }
        }

        let end = match vm.run_module(unit.entry_ibc) {
            Ok(val) => {
                if let Some(rej) = vm.promise_rejection(val) {
                    classify_thrown_value(&mut vm, rej)
                } else if let Err(e) = vm.drain_microtasks() {
                    map_vm_error(&mut vm, e)
                } else if images {
                    match snapshot_round_trip(&mut vm, limits) {
                        Ok(()) => End::Completed,
                        Err(e) => End::Trapped(format!("image after the run: {e}")),
                    }
                } else {
                    End::Completed
                }
            }
            Err(e) => map_vm_error(&mut vm, e),
        };
        let printed = printed_buf.borrow().clone();
        (end, Some(printed))
    }
}
