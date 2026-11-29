#![forbid(unsafe_code)]
//! Ahead-of-time register compiler for the strict module profile (LLP 1189).
use exact_js_syntax::{hir::*, Diagnostic, Mode, Options, Result};
use exact_js_vm_api::{
    bytecode::{BytecodeArtifact, Constant, Function as Body, FunctionMeta, HandlerRange, Op},
    platform::HostEntry,
    JsRealm,
};
use std::collections::BTreeMap;
#[cfg(all(test, debug_assertions))]
mod arguments_tests;
mod captures;
mod classes;
mod expression;
mod intrinsics;
mod modules;
mod peephole;
mod provenance;
mod statement;
mod suspension;
pub use modules::compile_graph;
pub use provenance::{compile_graph_with_provenance, Provenance};

/// The same verifier is used at build and by the release realm at load.
pub fn compile_and_verify<R: JsRealm>(
    source: &str,
    mode: Mode,
    options: &Options,
) -> Result<(BytecodeArtifact, R::VerifiedBytecode)> {
    compile::<R>(&exact_js_syntax::parse(source, mode, options)?)
}
/// The artifact before verification, for a host that verifies it against
/// the units it links.
pub fn compile_artifact(module: &Module) -> Result<BytecodeArtifact> {
    unlinked_platform(module.analysis.required_units, &[])?;
    Compiler::new(module).module()
}

/// Refuses a required platform unit whose module is not among `embedded`.
pub(crate) fn unlinked_platform(required: u32, embedded: &[&str]) -> Result<()> {
    let missing: Vec<_> = exact_js_vm_api::platform::MODULES
        .iter()
        .filter(|(unit, module)| required & *unit as u32 != 0 && !embedded.contains(module))
        .map(|(_, module)| *module)
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(vec![Diagnostic::new(
        "s2.platform-unit",
        format!(
            "The program reaches platform globals whose modules are not linked: {}. Link the graph with them",
            missing.join(", ")
        ),
        Span::default(),
    )])
}
pub fn compile<R: JsRealm>(module: &Module) -> Result<(BytecodeArtifact, R::VerifiedBytecode)> {
    let artifact = compile_artifact(module)?;
    let verified = R::verify_bytecode(&artifact.encode()).map_err(|e| {
        vec![Diagnostic::new(
            "s2.verification",
            format!("{}: {}", e.code, e.message),
            Span::default(),
        )]
    })?;
    Ok((artifact, verified))
}
type Reg = u32;
type Patch = usize;
const INIT_STATE: u32 = 0;
const INIT_ERROR: u32 = 1;
const GLOBAL_OBJECT: u32 = 2;
const SYMBOL_REGISTRY: u32 = 3;
const WELL_KNOWN: u32 = 4;
struct Compiler<'a> {
    #[cfg(test)]
    eager_key_conversion: bool,
    /// Development only: every function that names `arguments` makes it at entry.
    #[cfg(test)]
    eager_arguments: bool,
    m: &'a Module,
    p: BytecodeArtifact,
    globals: BTreeMap<Id, u32>,
    strings: BTreeMap<Vec<u8>, u32>,
    /// One strings-object slot per tagged template in the source, however
    /// many times its code is emitted (a finally block is emitted per exit).
    templates: BTreeMap<usize, u32>,
    numbers: BTreeMap<u64, u32>,
    frames: Vec<Frame>,
    eval: Option<u32>,
    errors: BTreeMap<String, u32>,
    dynamics: std::collections::BTreeSet<String>,
    expose_globals: bool,
    core_globals: std::collections::BTreeSet<String>,
    graph: Option<modules::GraphSlots<'a>>,
    provenance: Option<Provenance>,
    position: Option<Span>,
    part: usize,
    host_entries: BTreeMap<Id, HostEntry<'a>>,
    needs_cell: Vec<bool>,
    needs_tdz: Vec<bool>,
}
#[derive(Clone, Copy)]
enum Exit {
    Return(Reg),
    Break(usize),
    Continue(usize),
}
struct Target {
    labels: Vec<String>,
    is_loop: bool,
    unlabelled: bool,
    depth: usize,
    continue_depth: usize,
    breaks: Vec<Patch>,
    continues: Vec<Patch>,
}
struct Frame {
    body: Body,
    min_regs: u32,
    next: Reg,
    locals: BTreeMap<Id, Reg>,
    free: Vec<Id>,
    since_check: u32,
    targets: Vec<Target>,
    finalizers: Vec<(Reg, Vec<(Patch, Exit)>)>,
    derived_receiver: Option<Id>,
    asynchronous: bool,
    /// An async generator's `return` awaits its operand where it stands.
    async_generator: bool,
    /// The `arguments` binding this function makes at its first use, not at entry.
    lazy_arguments: Option<Id>,
    positions: Vec<Option<(usize, Span)>>,
}
impl Frame {
    fn new(name: &str, args: u32) -> Self {
        Self {
            body: Body::new(name, args.max(1)),
            min_regs: args.max(1),
            next: args,
            locals: BTreeMap::new(),
            free: vec![],
            since_check: 1024,
            targets: vec![],
            finalizers: vec![],
            derived_receiver: None,
            asynchronous: false,
            async_generator: false,
            lazy_arguments: None,
            positions: vec![],
        }
    }
}
impl<'a> Compiler<'a> {
    fn new(m: &'a Module) -> Self {
        let mut p = BytecodeArtifact::new(vec![]);
        p.required_units = m.analysis.required_units;
        let globals = m
            .symbols
            .iter()
            .enumerate()
            .filter(|(_, s)| s.global)
            .enumerate()
            .map(|(i, (id, _))| (id, i as u32 + 5))
            .collect::<BTreeMap<_, _>>();
        p.globals = 5 + globals.len() as u32;
        let analysis = captures::analyze(m, &[(0, &m.body)]);
        Self {
            #[cfg(test)]
            eager_key_conversion: false,
            #[cfg(test)]
            eager_arguments: false,
            m,
            p,
            globals,
            strings: BTreeMap::new(),
            templates: BTreeMap::new(),
            numbers: BTreeMap::new(),
            frames: vec![],
            eval: None,
            errors: BTreeMap::new(),
            dynamics: Default::default(),
            expose_globals: false,
            core_globals: Default::default(),
            graph: None,
            provenance: None,
            position: None,
            part: 0,
            host_entries: BTreeMap::new(),
            needs_cell: analysis.needs_cell,
            needs_tdz: analysis.needs_tdz,
        }
    }
    fn uses_cell(&self, id: Id) -> bool {
        self.needs_cell[id]
    }
    fn checks_tdz(&self, id: Id) -> bool {
        self.needs_tdz[id]
    }
    fn err<T>(&self, span: Span, message: impl Into<String>) -> Result<T> {
        Err(vec![Diagnostic::new("s2.compile", message, span)])
    }
    fn frame(&mut self) -> &mut Frame {
        self.frames.last_mut().unwrap()
    }
    fn pc(&mut self) -> u32 {
        self.frame().body.code.len() as u32
    }
    fn regs(&mut self, n: u32) -> Reg {
        let f = self.frame();
        let r = f.next;
        f.next += n;
        f.body.reg_count = f.body.reg_count.max(f.next);
        r
    }
    fn reg(&mut self) -> Reg {
        self.regs(1)
    }
    fn emit(&mut self, op: Op, args: &[u32]) {
        let position = self.position.map(|span| (self.part, span));
        let trace = self.provenance.is_some();
        let f = self.frame();
        if f.since_check >= 1023 && op != Op::CheckFuel {
            f.body.emit(Op::CheckFuel, &[]);
            if trace {
                f.positions.push(position);
            }
            f.since_check = 0
        }
        f.body.emit(op, args);
        if trace {
            f.positions.push(position);
        }
        if op == Op::CheckFuel {
            f.since_check = 0
        } else {
            f.since_check += 1
        }
    }
    fn value(&mut self, op: Op, args: &[u32]) -> Reg {
        let r = self.reg();
        let mut operands = vec![r];
        operands.extend(args);
        self.emit(op, &operands);
        r
    }
    fn jump(&mut self, op: Op, args: &[u32]) -> Patch {
        let position = self.position.map(|span| (self.part, span));
        let trace = self.provenance.is_some();
        let f = self.frame();
        if f.since_check >= 1023 {
            f.body.emit(Op::CheckFuel, &[]);
            if trace {
                f.positions.push(position);
            }
            f.since_check = 0
        }
        let mut a = args.to_vec();
        a.push(0);
        f.body.emit_wide(op, &a);
        if trace {
            f.positions.push(position);
        }
        f.since_check += 1;
        f.body.code.len() - 4
    }
    fn patch(&mut self, p: Patch, target: u32) {
        self.frame().body.code[p..p + 4].copy_from_slice(&target.to_le_bytes())
    }
    fn here(&mut self, p: Patch) {
        let pc = self.pc();
        self.patch(p, pc)
    }
    fn back(&mut self, pc: u32) {
        self.emit(Op::CheckFuel, &[]);
        self.emit(Op::Jump, &[pc]);
    }
    fn string(&mut self, b: &[u8]) -> u32 {
        if let Some(k) = self.strings.get(b) {
            return *k;
        }
        let k = self.p.constants.len() as u32;
        self.p.constants.push(Constant::String(b.into()));
        self.strings.insert(b.into(), k);
        k
    }
    fn text(&mut self, b: &[u8]) -> Reg {
        let k = self.string(b);
        self.value(Op::LoadConst, &[k])
    }
    fn number(&mut self, n: f64) -> Reg {
        if n.to_bits() == (n as i32 as f64).to_bits() {
            return self.value(Op::LoadInt, &[n as i32 as u32]);
        }
        let k = *self.numbers.entry(n.to_bits()).or_insert_with(|| {
            let k = self.p.constants.len() as u32;
            self.p.constants.push(Constant::Number(n));
            k
        });
        self.value(Op::LoadConst, &[k])
    }
    fn site(&mut self) -> u32 {
        let f = self.frame();
        let s = f.body.sites;
        f.body.sites += 1;
        s
    }
    fn get(&mut self, obj: Reg, name: &str) -> Reg {
        let k = self.string(name.as_bytes());
        let s = self.site();
        self.value(Op::GetProp, &[obj, k, s])
    }
    fn set(&mut self, obj: Reg, name: &str, val: Reg) {
        let k = self.string(name.as_bytes());
        let s = self.site();
        self.emit(Op::SetProp, &[obj, k, val, s]);
    }
    fn shape(&mut self, names: impl Iterator<Item = &'a str>) -> u32 {
        let mut keys = vec![];
        for n in names {
            let k = self.string(n.as_bytes());
            if !keys.contains(&k) {
                keys.push(k)
            }
        }
        if let Some(i) = self.p.shapes.iter().position(|s| s == &keys) {
            i as u32
        } else {
            self.p.shapes.push(keys);
            self.p.shapes.len() as u32 - 1
        }
    }
    fn cell(&mut self, id: Id) -> Reg {
        if let Some(&r) = self.frame().locals.get(&id) {
            return r;
        }
        let f = self.frame();
        let slot = f.free.iter().position(|&i| i == id).unwrap_or_else(|| {
            f.free.push(id);
            f.free.len() - 1
        });
        self.value(Op::LoadUpvalue, &[slot as u32])
    }
    fn read(&mut self, id: Id) -> Reg {
        if self.frame().lazy_arguments == Some(id) {
            return self.lazy_arguments(id);
        }
        let r = self.raw_read(id);
        if self.checks_tdz(id) {
            let class = self.error_slot("ReferenceError");
            self.emit(Op::CheckBinding, &[r, SYMBOL_REGISTRY, class]);
        }
        r
    }
    /// The function's arguments object, made here if no use has made it.
    fn lazy_arguments(&mut self, id: Id) -> Reg {
        let r = self.raw_read(id);
        let none = self.value(Op::LoadUndef, &[]);
        let missing = self.value(Op::StrictEq, &[r, none]);
        let made = self.jump(Op::JumpIfFalse, &[missing]);
        let items = self.value(Op::RestArgs, &[1]);
        let object = self.call_core(b"\0arguments", &[items]);
        self.write(id, object);
        self.emit(Op::Move, &[r, object]);
        self.here(made);
        r
    }
    /// `arguments.length`: the frame's argument count while the function has
    /// not made its arguments object, the object's `length` once it has.
    fn lazy_argument_count(&mut self, id: Id) -> Reg {
        let r = self.raw_read(id);
        let none = self.value(Op::LoadUndef, &[]);
        let missing = self.value(Op::StrictEq, &[r, none]);
        let out = self.reg();
        let made = self.jump(Op::JumpIfFalse, &[missing]);
        let count = self.call_core(b"\0argumentCount", &[]);
        self.emit(Op::Move, &[out, count]);
        let end = self.jump(Op::Jump, &[]);
        self.here(made);
        let length = self.get(r, "length");
        self.emit(Op::Move, &[out, length]);
        self.here(end);
        out
    }
    fn raw_read(&mut self, id: Id) -> Reg {
        if let Some(&g) = self.globals.get(&id) {
            return self.value(Op::LoadGlobal, &[g]);
        }
        let is_local = self.frame().locals.contains_key(&id);
        let r = self.cell(id);
        if self.uses_cell(id) {
            self.value(Op::LoadCell, &[r])
        } else if is_local {
            self.value(Op::Move, &[r])
        } else {
            r
        }
    }
    fn write(&mut self, id: Id, v: Reg) {
        if let Some(&g) = self.globals.get(&id) {
            self.emit(Op::StoreGlobal, &[g, v]);
            return;
        }
        let r = self.cell(id);
        self.emit(
            if self.uses_cell(id) {
                Op::StoreCell
            } else {
                Op::Move
            },
            &[r, v],
        );
    }
    fn prepare(&mut self, owner: Id) {
        let mut undef: Option<Reg> = None;
        for (i, s) in self.m.symbols.iter().enumerate() {
            if !s.global && s.owner == owner {
                let uses_cell = self.uses_cell(i);
                if !uses_cell && s.lexical && !self.checks_tdz(i) {
                    let r = self.reg();
                    self.frame().locals.insert(i, r);
                    continue;
                }
                let initial = if s.lexical {
                    self.value(Op::LoadGlobal, &[SYMBOL_REGISTRY])
                } else {
                    *undef.get_or_insert_with(|| self.value(Op::LoadUndef, &[]))
                };
                let r = self.value(if uses_cell { Op::NewCell } else { Op::Move }, &[initial]);
                self.frame().locals.insert(i, r);
            }
        }
    }
    fn finish(&mut self) -> Result<(u32, Vec<Id>)> {
        let mut f = self.frames.pop().unwrap();
        peephole::optimize(&mut f.body, &mut f.positions, f.min_regs);
        if f.body.reg_count > 65535 {
            return self.err(Span::default(), "Function exceeds 65,535 registers");
        }
        let idx = self.p.functions.len() as u32;
        if let Some(provenance) = &mut self.provenance {
            provenance.record(f.positions);
        }
        let mut body = f.body;
        body.upvalues = f.free.len() as u32;
        self.p.functions.push(body);
        Ok((idx, f.free))
    }
    fn make_closure(&mut self, idx: u32, free: &[Id]) -> Reg {
        let base = self.regs(free.len() as u32);
        for (i, id) in free.iter().enumerate() {
            let r = self.cell(*id);
            self.emit(Op::Move, &[base + i as u32, r]);
        }
        self.value(Op::NewClosure, &[idx, base, free.len() as u32])
    }
    fn call_core(&mut self, name: &[u8], args: &[Reg]) -> Reg {
        let key = self.string(name);
        let target = self.value(Op::CoreGlobal, &[key]);
        let base = self.regs(args.len() as u32);
        for (i, &arg) in args.iter().enumerate() {
            self.emit(Op::Move, &[base + i as u32, arg]);
        }
        self.value(Op::Call, &[target, base, args.len() as u32])
    }
    fn closure(&mut self, fun: &'a Function) -> Result<Reg> {
        self.closure_with_init(fun, None)
    }
    fn closure_with_init(
        &mut self,
        fun: &'a Function,
        inline_init: Option<(&'a Function, usize, u32)>,
    ) -> Result<Reg> {
        self.frames
            .push(Frame::new("", 1 + fun.params.len() as u32));
        self.frame().derived_receiver = fun.receiver.filter(|_| fun.derived_constructor);
        self.frame().asynchronous = fun.asynchronous;
        self.frame().async_generator = fun.asynchronous && fun.generator;
        if fun.asynchronous && !fun.generator {
            self.call_core(b"\0asyncStart", &[]);
        }
        self.prepare(fun.scope);
        if let Some(id) = fun.receiver {
            self.write(id, 0)
        }
        if let Some(id) = fun.name {
            if self.frame().locals.contains_key(&id) {
                let me = self.value(Op::LoadClosure, &[]);
                self.write(id, me)
            }
        }
        if let Some((init, prefix_len, _)) = inline_init {
            self.emit_inlined_field_init(init, prefix_len)?;
        }
        // A plain function whose `arguments` no nested function captures
        // makes the object at its first use; until then `arguments.length` is
        // the frame's argument count. The frame keeps its original arguments,
        // so the object is the one entry would have made.
        if let Some(id) = fun.arguments {
            #[cfg(test)]
            let eager = self.eager_arguments;
            #[cfg(not(test))]
            let eager = false;
            if eager || self.m.symbols[id].captured || fun.generator || fun.asynchronous {
                let items = self.value(Op::RestArgs, &[1]);
                let object = self.call_core(b"\0arguments", &[items]);
                self.write(id, object);
            } else {
                self.frame().lazy_arguments = Some(id);
                let none = self.value(Op::LoadUndef, &[]);
                self.write(id, none);
            }
        }
        if let Some(id) = fun.new_target {
            let target = self.call_core(b"\0newTarget", &[]);
            self.write(id, target);
        }
        for (i, p) in fun.params.iter().enumerate() {
            self.bind(p, i as u32 + 1)?
        }
        if let Some(p) = &fun.rest {
            let rest = self.value(Op::RestArgs, &[1 + fun.params.len() as u32]);
            self.bind(p, rest)?
        }
        if fun.generator {
            let start = if fun.asynchronous {
                b"\0asyncGeneratorStart".as_slice()
            } else {
                b"\0generatorStart".as_slice()
            };
            self.call_core(start, &[]);
        }
        self.block(&fun.body)?;
        let u = self.value(Op::LoadUndef, &[]);
        self.return_value(u);
        let (idx, free) = self.finish()?;
        let initial_shape = inline_init.map_or(0, |(_, _, shape)| shape);
        self.wrap_closure(fun, idx, &free, initial_shape)
    }
    fn synthetic_ctor_with_init(
        &mut self,
        name: &str,
        init: &'a Function,
        prefix_len: usize,
        initial_shape: u32,
    ) -> Result<Reg> {
        self.frames.push(Frame::new("", 1));
        self.emit_inlined_field_init(init, prefix_len)?;
        let u = self.value(Op::LoadUndef, &[]);
        self.emit(Op::Return, &[u]);
        let (idx, free) = self.finish()?;
        let display_name = self.string(name.as_bytes());
        let source = self.string(b"");
        self.p.functions[idx as usize].meta = Some(FunctionMeta {
            display_name,
            source,
            length: 0,
            constructable: true,
            initial_shape,
        });
        Ok(self.make_closure(idx, &free))
    }
    fn emit_inlined_field_init(&mut self, init: &'a Function, prefix_len: usize) -> Result<()> {
        self.prepare(init.scope);
        if let Some(recv) = init.receiver {
            self.write(recv, 0);
        }
        let base = self.frame().next;
        for s in &init.body[..prefix_len] {
            if let StmtKind::Expr(Expr {
                kind: ExprKind::DefineField(_, Key::Named(name), val),
                ..
            }) = &s.kind
            {
                if !matches!(val.kind, ExprKind::Undefined) {
                    let v = self.expr(val)?;
                    self.set(0, name, v);
                    self.frame().next = base;
                }
            }
        }
        self.eval_statements(&init.body[prefix_len..])?;
        self.frame().next = base;
        Ok(())
    }
    fn host_closure(&mut self, fun: &Function, entry: HostEntry<'_>) -> Result<Reg> {
        self.frames.push(Frame::new("", 1 + entry.arguments));
        let op = if entry.asynchronous {
            Op::HostCall
        } else {
            Op::CallBuiltin
        };
        let answer = self.value(op, &[entry.operation, 1, entry.arguments]);
        self.emit(Op::Return, &[answer]);
        let (idx, free) = self.finish()?;
        self.wrap_closure(fun, idx, &free, 0)
    }
    fn wrap_closure(
        &mut self,
        fun: &Function,
        idx: u32,
        free: &[Id],
        initial_shape: u32,
    ) -> Result<Reg> {
        let name = self.string(fun.display_name.as_bytes());
        let source = self.string(fun.source.as_bytes());
        let length = fun
            .params
            .iter()
            .take_while(|p| !matches!(p.kind, PatternKind::Default(..)))
            .count() as u32;
        self.p.functions[idx as usize].meta = Some(FunctionMeta {
            display_name: name,
            source,
            length,
            constructable: fun.constructable,
            initial_shape,
        });
        let function = self.make_closure(idx, free);
        Ok(if fun.generator {
            let asynchronous = self.value(Op::LoadBool, &[u32::from(fun.asynchronous)]);
            self.call_core(b"\0generatorFunction", &[function, asynchronous])
        } else if fun.asynchronous {
            self.call_core(b"\0asyncFunction", &[function])
        } else {
            function
        })
    }
    fn module(self) -> Result<BytecodeArtifact> {
        exact_js_syntax::nesting::on_large_stack(move || self.module_here())
    }
    fn module_here(mut self) -> Result<BytecodeArtifact> {
        self.frames.push(Frame::new("", 0));
        self.prepare(0);
        self.block(&self.m.body)?;
        let u = self.value(Op::LoadUndef, &[]);
        self.emit(Op::Return, &[u]);
        let (run, _) = self.finish()?;
        let init = self.initializer(&[run], None)?;
        self.exports(init, &[], false)?;
        Ok(self.p)
    }
    fn initializer(&mut self, actions: &[u32], cached: Option<u32>) -> Result<u32> {
        self.frames.push(Frame::new("__init__", 0));
        let state = self.value(Op::LoadGlobal, &[INIT_STATE]);
        let init = self.jump(Op::JumpIfFalse, &[state]);
        let failed = self.number(2.);
        let failed = self.value(Op::StrictEq, &[failed, state]);
        let ok = self.jump(Op::JumpIfFalse, &[failed]);
        let e = self.value(Op::LoadGlobal, &[INIT_ERROR]);
        self.emit(Op::Throw, &[e]);
        self.here(ok);
        let u = if let Some(slot) = cached {
            self.value(Op::LoadGlobal, &[slot])
        } else {
            self.value(Op::LoadUndef, &[])
        };
        self.emit(Op::Return, &[u]);
        self.here(init);
        let start = self.pc();
        for g in [GLOBAL_OBJECT, SYMBOL_REGISTRY, WELL_KNOWN] {
            let obj = self.value(Op::NewObject, &[0]);
            self.emit(Op::StoreGlobal, &[g, obj]);
        }
        self.install_intrinsics()?;
        let u = actions
            .iter()
            .fold(None, |_, &action| {
                let body = self.make_closure(action, &[]);
                Some(self.value(Op::Call, &[body, 0, 0]))
            })
            .unwrap();
        if let Some(slot) = cached {
            self.emit(Op::StoreGlobal, &[slot, u]);
        }
        let yes = self.number(1.);
        self.emit(Op::StoreGlobal, &[INIT_STATE, yes]);
        self.emit(Op::Return, &[u]);
        let end = self.pc();
        let e = self.reg();
        self.frame().body.handlers.push(HandlerRange {
            start,
            end,
            handler_pc: end,
            catch_reg: e,
        });
        let failed = self.number(2.);
        self.emit(Op::StoreGlobal, &[INIT_STATE, failed]);
        self.emit(Op::StoreGlobal, &[INIT_ERROR, e]);
        self.emit(Op::Throw, &[e]);
        Ok(self.finish()?.0)
    }
    fn exports(&mut self, init: u32, direct: &[&str], async_init: bool) -> Result<()> {
        for (name, id) in &self.m.exports {
            if name == "__init__" {
                return self.err(
                    Span::default(),
                    "Export name __init__ is reserved for module evaluation",
                );
            }
            self.frames.push(Frame::new(name, 0));
            if direct.contains(&name.as_str()) {
                // A direct export is a top-level function, initialized when
                // the graph is instantiated, that the host calls while the
                // graph is suspended. Its module's cached error still holds.
                let declared = self.graph.as_ref().and_then(|g| g.declared(*id));
                let Some((state, error)) = declared else {
                    return self.err(
                        Span::default(),
                        &format!("Direct export {name} must name a top-level function declaration"),
                    );
                };
                let state = self.value(Op::LoadGlobal, &[state]);
                let failed = self.number(2.);
                let failed = self.value(Op::StrictEq, &[state, failed]);
                let ok = self.jump(Op::JumpIfFalse, &[failed]);
                let error = self.value(Op::LoadGlobal, &[error]);
                self.emit(Op::Throw, &[error]);
                self.here(ok);
            } else {
                if async_init {
                    self.call_core(b"\0asyncStart", &[]);
                }
                let f = self.make_closure(init, &[]);
                let initialized = self.value(Op::Call, &[f, 0, 0]);
                if async_init {
                    self.await_value(initialized);
                }
            }
            let val = self.read(*id);
            let ty = self.value(Op::TypeOf, &[val]);
            let fun = self.text(b"function");
            let callable = self.value(Op::StrictEq, &[ty, fun]);
            let skip = self.jump(Op::JumpIfFalse, &[callable]);
            let result = self.value(Op::CallExport, &[val]);
            self.emit(Op::Return, &[result]);
            self.here(skip);
            self.emit(Op::Return, &[val]);
            self.finish()?;
        }
        Ok(())
    }
}
