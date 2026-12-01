#![forbid(unsafe_code)]
//! Ahead-of-time register compiler for the strict module profile (LLP 1189).
use exact_js_syntax::{hir::*, Diagnostic, Mode, Options, Result};
use exact_js_vm_api::{
    bytecode::{
        BytecodeArtifact, Constant, Function as Body, HandlerRange, Op, SUSPEND_AWAIT,
        SUSPEND_DELEGATE, SUSPEND_FORWARD, SUSPEND_START, SUSPEND_YIELD,
    },
    platform::HostEntry,
    JsRealm,
};
use std::collections::BTreeMap;
#[cfg(all(test, debug_assertions))]
mod arguments_tests;
#[cfg(all(test, debug_assertions))]
mod binding_tests;
mod classes;
mod expression;
mod intrinsics;
mod modules;
mod operands;
mod optimize;
mod provenance;
mod statement;
mod suspension;
#[cfg(all(test, debug_assertions))]
mod temporaries_tests;
pub use modules::compile_graph;
pub use operands::Seeds;
pub use provenance::{
    compile_graph_for_authoring, compile_graph_for_schedule_11, compile_graph_with_provenance,
    Provenance,
};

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

/// The schedule-11 emitter used by the cross-schedule conformance cases.
pub fn compile_artifact_for_schedule_11(module: &Module) -> Result<BytecodeArtifact> {
    unlinked_platform(module.analysis.required_units, &[])?;
    Compiler::with_artifact(module, BytecodeArtifact::new(Vec::new())).module()
}

/// The artifact as a compiler before fuel schedule 10 wrote it: every
/// captured binding in a cell, every function, class field, literal property
/// and spread made through its helper and every `for`-`of` stepped through
/// its protocol. It holds none of the instructions that replace them, so a
/// test in any build can run it as a program of an earlier schedule.
pub fn compile_artifact_with_helpers(module: &Module) -> Result<BytecodeArtifact> {
    unlinked_platform(module.analysis.required_units, &[])?;
    let mut compiler = Compiler::new(module);
    compiler.helpers = true;
    compiler.module()
}

/// Development only: the artifact as the compiler emits it with `seeds`,
/// each restoring a general form a counted law refuses.
#[cfg(debug_assertions)]
pub fn compile_artifact_seeded(module: &Module, seeds: Seeds) -> Result<BytecodeArtifact> {
    unlinked_platform(module.analysis.required_units, &[])?;
    let mut compiler = Compiler::new(module);
    compiler.seeds = seeds;
    compiler.module()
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
    #[cfg(debug_assertions)]
    seeds: operands::Seeds,
    /// The code of a schedule before the compiled forms': every captured
    /// binding lives in a cell, functions, class fields, literal properties
    /// and spreads are made through their helpers and a `for`-`of` steps
    /// through its protocol (`compile_artifact_with_helpers`).
    helpers: bool,
    optimize: bool,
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
    inputs: u32,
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
    /// A synchronous generator or an async function suspends at `Suspend`
    /// points, numbered in the order they are emitted from 0, a generator's
    /// start.
    suspends: Option<u32>,
    /// The `arguments` binding this function makes at its first use, not at entry.
    lazy_arguments: Option<Id>,
    /// Local immutable uncaptured `const x = []` bindings allocated only on an
    /// operation other than `x.length`.
    lazy_arrays: std::collections::BTreeSet<Id>,
    positions: Vec<Option<(usize, Span)>>,
    /// Bindings proven initialised where the compiler stands, and the order
    /// they were proven in, so a scope's end forgets its own.
    proven: std::collections::BTreeSet<Id>,
    proven_order: Vec<Id>,
    /// Bindings declared in this function's blocks outside a `switch`'s
    /// cases, and those of them a fresh scope has made without a marker.
    declared: std::collections::BTreeSet<Id>,
    unmarked: std::collections::BTreeSet<Id>,
    /// Set while a `switch` makes its cases' bindings.
    in_switch: bool,
    /// The offset of the last instruction emitted, when it wrote a fresh
    /// register no jump lands after, and that register.
    last: Option<(usize, Reg)>,
    /// The registers below this one hold the function's locals: entry code
    /// writes them, so no later store may move that write elsewhere.
    locals_end: Reg,
    loop_literals: Vec<(statement::LoopLiteral, Reg)>,
}
impl Frame {
    fn new(name: &str, args: u32) -> Self {
        Self {
            body: Body::new(name, args.max(1)),
            inputs: args,
            next: args,
            locals: BTreeMap::new(),
            free: vec![],
            since_check: 1024,
            targets: vec![],
            finalizers: vec![],
            derived_receiver: None,
            asynchronous: false,
            async_generator: false,
            suspends: None,
            lazy_arguments: None,
            lazy_arrays: Default::default(),
            positions: vec![],
            proven: Default::default(),
            proven_order: vec![],
            declared: Default::default(),
            unmarked: Default::default(),
            in_switch: false,
            last: None,
            locals_end: 0,
            loop_literals: Vec::new(),
        }
    }
}
impl<'a> Compiler<'a> {
    fn new(m: &'a Module) -> Self {
        Self::with_artifact(m, BytecodeArtifact::compiled())
    }
    fn with_artifact(m: &'a Module, mut p: BytecodeArtifact) -> Self {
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
        Self {
            #[cfg(test)]
            eager_key_conversion: false,
            #[cfg(test)]
            eager_arguments: false,
            #[cfg(debug_assertions)]
            seeds: Default::default(),
            helpers: false,
            optimize: true,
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
        }
    }
    fn err<T>(&self, span: Span, message: impl Into<String>) -> Result<T> {
        Err(vec![Diagnostic::new("s2.compile", message, span)])
    }
    fn frame(&mut self) -> &mut Frame {
        self.frames.last_mut().unwrap()
    }
    /// The offset of the next instruction, which a jump or handler may name.
    fn pc(&mut self) -> u32 {
        let f = self.frame();
        f.last = None;
        f.body.code.len() as u32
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
        self.emit_at(op, args);
    }
    /// Emits an instruction and answers its offset.
    fn emit_at(&mut self, op: Op, args: &[u32]) -> usize {
        let position = self.position.map(|span| (self.part, span));
        let trace = self.provenance.is_some();
        let f = self.frame();
        f.last = None;
        if f.since_check >= 1023 && op != Op::CheckFuel {
            f.body.emit(Op::CheckFuel, &[]);
            if trace {
                f.positions.push(position);
            }
            f.since_check = 0
        }
        let at = f.body.emit(op, args) as usize;
        if trace {
            f.positions.push(position);
        }
        if op == Op::CheckFuel {
            f.since_check = 0
        } else {
            f.since_check += 1
        }
        at
    }
    fn value(&mut self, op: Op, args: &[u32]) -> Reg {
        let r = self.reg();
        let mut operands = vec![r];
        operands.extend(args);
        let at = self.emit_at(op, &operands);
        self.frame().last = Some((at, r));
        r
    }
    fn jump(&mut self, op: Op, args: &[u32]) -> Patch {
        let position = self.position.map(|span| (self.part, span));
        let trace = self.provenance.is_some();
        let f = self.frame();
        f.last = None;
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
        let f = self.frame();
        f.last = None;
        f.body.code[p..p + 4].copy_from_slice(&target.to_le_bytes())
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
    /// Whether the binding lives in a cell its closures share. A captured
    /// binding held by value lives in a register of its function, and each
    /// closure that reads it holds a copy in its own words.
    pub(crate) fn in_cell(&self, id: Id) -> bool {
        let s = &self.m.symbols[id];
        if self.seeded(|s| s.values) {
            return false;
        }
        let by_value = s.by_value && (!s.redeclared || self.seeded(|s| s.redeclared_values));
        s.captured && (!by_value || self.helpers || self.seeded(|s| s.cells))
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
        if self.frame().lazy_arrays.contains(&id) {
            let r = self.frame().locals[&id];
            self.check(id, r);
            self.emit(Op::EnsureArray, &[r]);
            return self.value(Op::Move, &[r]);
        }
        let r = self.raw_read(id);
        self.check(id, r);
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
        let count = if self.helpers {
            self.call_core(b"\0argumentCount", &[])
        } else {
            self.value(Op::ArgumentCount, &[])
        };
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
        let local = self.frame().locals.contains_key(&id);
        let r = self.cell(id);
        if self.in_cell(id) {
            self.value(Op::LoadCell, &[r])
        } else if local {
            self.value(Op::Move, &[r])
        } else {
            // A capture held by value: the upvalue is the value.
            r
        }
    }
    fn write(&mut self, id: Id, v: Reg) {
        if let Some(&g) = self.globals.get(&id) {
            self.emit(Op::StoreGlobal, &[g, v]);
            return;
        }
        if !self.in_cell(id) && !self.frame().locals.contains_key(&id) {
            // Only its own function writes a binding that is not in a cell;
            // the unsound seed drops the write its copies cannot see.
            assert!(self.seeded(|s| s.values));
            return;
        }
        let r = self.cell(id);
        self.emit(
            if self.in_cell(id) {
                Op::StoreCell
            } else {
                Op::Move
            },
            &[r, v],
        );
    }
    /// Registers for the bindings `owner` holds, each with its first value:
    /// a marker for a lexical binding that needs one, `undefined` otherwise.
    /// `body` is the function's statements, whose block declarations a fresh
    /// scope makes.
    fn prepare(&mut self, owner: Id, body: &[Stmt]) {
        let mut declared = Default::default();
        if !self.seeded(|s| s.check_bindings) {
            Self::declared_in(body, &mut declared);
        }
        // The general form loads `undefined` once and copies it into each
        // local; a local no closure shares is loaded in place, and the shared
        // `undefined` and marker are loaded only if a cell needs them.
        let general = self.seeded(|s| s.copy_operands);
        let mut undef = general.then(|| self.value(Op::LoadUndef, &[]));
        let mut marker = None;
        for (i, s) in self.m.symbols.iter().enumerate() {
            if !s.global && s.owner == owner && !self.frame().locals.contains_key(&i) {
                let in_cell = self.in_cell(i);
                if !general && !s.lexical && !in_cell {
                    let r = self.value(Op::LoadUndef, &[]);
                    self.frame().locals.insert(i, r);
                    continue;
                }
                if s.lexical && !in_cell && declared.contains(&i) {
                    // No marker, here or at its scope: a use not proven is
                    // in its dead zone (a loop's head reads it before the
                    // scope that declares it is made).
                    let r = self.reg();
                    let f = self.frame();
                    f.locals.insert(i, r);
                    f.unmarked.insert(i);
                    continue;
                }
                let initial = match (s.lexical, undef, marker) {
                    (true, _, Some(m)) if !general => m,
                    (true, _, _) => {
                        let m = self.value(Op::LoadGlobal, &[SYMBOL_REGISTRY]);
                        marker = Some(m);
                        m
                    }
                    (false, Some(u), _) => u,
                    (false, None, _) => {
                        let u = self.value(Op::LoadUndef, &[]);
                        undef = Some(u);
                        u
                    }
                };
                let r = self.value(if in_cell { Op::NewCell } else { Op::Move }, &[initial]);
                self.frame().locals.insert(i, r);
            }
        }
        let f = self.frame();
        f.declared = declared;
        f.locals_end = f.next;
    }
    fn finish(&mut self) -> Result<(u32, Vec<Id>)> {
        let mut f = self.frames.pop().unwrap();
        if f.body.reg_count > 65535 {
            return self.err(Span::default(), "Function exceeds 65,535 registers");
        }
        if self.optimize && !self.helpers {
            optimize::simplify(
                &mut f.body,
                &mut f.positions,
                f.inputs,
                self.p.fuel_schedule(),
            );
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
        let (idx, free) = self.compile_closure_body(fun)?;
        self.wrap_closure(fun, idx, &free)
    }
    fn compile_closure_body(&mut self, fun: &'a Function) -> Result<(u32, Vec<Id>)> {
        self.frames
            .push(Frame::new("", 1 + fun.params.len() as u32));
        self.frame().derived_receiver = fun.receiver.filter(|_| fun.derived_constructor);
        self.frame().asynchronous = fun.asynchronous;
        self.frame().async_generator = fun.asynchronous && fun.generator;
        if fun.asynchronous && !fun.generator {
            self.call_core(b"\0asyncStart", &[]);
            if !self.helpers {
                self.frame().suspends = Some(0);
            }
        }
        // Simple parameters have no intervening initializer that can read a
        // later binding before it is initialized. Keep its incoming argument.
        let simple = self.p.fuel_schedule() >= 12
            && self.optimize
            && !self.helpers
            && (self.seeded(|s| s.in_place_defaults)
                || fun
                    .params
                    .iter()
                    .all(|p| matches!(p.kind, PatternKind::Id(_))));
        for (i, p) in fun.params.iter().enumerate() {
            if let PatternKind::Id(id) = p.kind {
                let s = &self.m.symbols[id];
                if !self.in_cell(id)
                    && (simple || !s.lexical)
                    && !s.global
                    && !self.seeded(|s| s.copy_operands)
                {
                    self.frame().locals.insert(id, i as u32 + 1);
                }
            }
        }
        if let Some(id) = fun.receiver {
            let s = &self.m.symbols[id];
            if !self.in_cell(id) && !s.lexical && !s.global && !self.seeded(|s| s.copy_operands) {
                self.frame().locals.insert(id, 0);
            }
        }
        self.prepare(fun.scope, &fun.body);
        if let Some(id) = fun.receiver {
            if self.frame().locals.get(&id) != Some(&0) {
                self.write(id, 0)
            }
        }
        if let Some(id) = fun.name {
            if self.frame().locals.contains_key(&id) {
                let me = self.value(Op::LoadClosure, &[]);
                self.write(id, me)
            }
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
        if fun.generator && fun.asynchronous {
            self.call_core(b"\0asyncGeneratorStart", &[]);
        } else if fun.generator && self.helpers {
            self.call_core(b"\0generatorStart", &[]);
        } else if fun.generator {
            self.frame().suspends = Some(0);
            let unused = self.reg();
            self.suspend(unused, SUSPEND_START);
        }
        self.block(&fun.body)?;
        let u = self.value(Op::LoadUndef, &[]);
        self.return_value(u);
        self.finish()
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
        self.wrap_closure(fun, idx, &free)
    }
    fn wrap_closure(&mut self, fun: &Function, idx: u32, free: &[Id]) -> Result<Reg> {
        let length = fun
            .params
            .iter()
            .take_while(|p| !matches!(p.kind, PatternKind::Default(..)))
            .count() as f64;
        let function = if self.helpers || self.seeded(|s| s.function_helper) {
            // Each argument of the helper is made in its place in the call's window.
            let key = self.string(b"\0function");
            let target = self.value(Op::CoreGlobal, &[key]);
            let base = self.regs(5);
            let closure = self.make_closure(idx, free);
            self.into(closure, base);
            let name = self.text(fun.display_name.as_bytes());
            self.into(name, base + 1);
            let length = self.number(length);
            self.into(length, base + 2);
            let source = self.text(fun.source.as_bytes());
            self.into(source, base + 3);
            let constructable = self.value(Op::LoadBool, &[u32::from(fun.constructable)]);
            self.into(constructable, base + 4);
            self.value(Op::Call, &[target, base, 5])
        } else {
            // One instruction makes the function from a window of its
            // captures, name and source (LLP 1189 §12.5).
            let captures = free.len() as u32;
            let base = self.regs(captures + 2);
            for (i, id) in free.iter().enumerate() {
                let r = self.cell(*id);
                self.into(r, base + i as u32);
            }
            let name = self.text(fun.display_name.as_bytes());
            self.into(name, base + captures);
            let source = self.text(fun.source.as_bytes());
            self.into(source, base + captures + 1);
            let constructs = fun.constructable || self.seeded(|s| s.functions_construct);
            let form = 2 * length as u32 + u32::from(constructs);
            self.value(Op::NewFunction, &[idx, base, captures + 2, form])
        };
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
        self.prepare(0, &[]);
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
