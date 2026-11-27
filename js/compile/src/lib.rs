#![forbid(unsafe_code)]
//! Ahead-of-time register compiler for the strict module profile (LLP 1189).
use exact_js_syntax::{Diagnostic, Mode, Options, Result, hir::*};
use exact_js_vm_api::{
    JsRealm,
    bytecode::{BytecodeArtifact, Constant, Function as Body, HandlerRange, Op},
};
use std::collections::BTreeMap;
mod classes;
mod expression;
mod intrinsics;
mod statement;
mod suspension;

/// The same verifier is used at build and by the release realm at load.
pub fn compile_and_verify<R: JsRealm>(
    source: &str,
    mode: Mode,
    options: &Options,
) -> Result<(BytecodeArtifact, R::VerifiedBytecode)> {
    compile::<R>(&exact_js_syntax::parse(source, mode, options)?)
}
pub fn compile<R: JsRealm>(module: &Module) -> Result<(BytecodeArtifact, R::VerifiedBytecode)> {
    let artifact = Compiler::new(module).module()?;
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
    m: &'a Module,
    p: BytecodeArtifact,
    globals: BTreeMap<Id, u32>,
    strings: BTreeMap<Vec<u8>, u32>,
    numbers: BTreeMap<u64, u32>,
    frames: Vec<Frame>,
    eval: Option<u32>,
    errors: BTreeMap<String, u32>,
    dynamics: std::collections::BTreeSet<String>,
    expose_globals: bool,
    core_globals: std::collections::BTreeSet<String>,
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
    next: Reg,
    locals: BTreeMap<Id, Reg>,
    free: Vec<Id>,
    since_check: u32,
    targets: Vec<Target>,
    finalizers: Vec<(Reg, Vec<(Patch, Exit)>)>,
    derived_receiver: Option<Id>,
    asynchronous: bool,
}
impl Frame {
    fn new(name: &str, args: u32) -> Self {
        Self {
            body: Body::new(name, args.max(1)),
            next: args,
            locals: BTreeMap::new(),
            free: vec![],
            since_check: 1024,
            targets: vec![],
            finalizers: vec![],
            derived_receiver: None,
            asynchronous: false,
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
        Self {
            m,
            p,
            globals,
            strings: BTreeMap::new(),
            numbers: BTreeMap::new(),
            frames: vec![],
            eval: None,
            errors: BTreeMap::new(),
            dynamics: Default::default(),
            expose_globals: false,
            core_globals: Default::default(),
        }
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
        let f = self.frame();
        if f.since_check >= 1023 && op != Op::CheckFuel {
            f.body.emit(Op::CheckFuel, &[]);
            f.since_check = 0
        }
        f.body.emit(op, args);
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
        let f = self.frame();
        if f.since_check >= 1023 {
            f.body.emit(Op::CheckFuel, &[]);
            f.since_check = 0
        }
        let mut a = args.to_vec();
        a.push(0);
        f.body.emit_wide(op, &a);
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
        let r = self.raw_read(id);
        if self.m.symbols[id].lexical {
            let class = self.error_slot("ReferenceError");
            self.emit(Op::CheckBinding, &[r, SYMBOL_REGISTRY, class]);
        }
        r
    }
    fn raw_read(&mut self, id: Id) -> Reg {
        if let Some(&g) = self.globals.get(&id) {
            return self.value(Op::LoadGlobal, &[g]);
        }
        let r = self.cell(id);
        self.value(
            if self.m.symbols[id].captured {
                Op::LoadCell
            } else {
                Op::Move
            },
            &[r],
        )
    }
    fn write(&mut self, id: Id, v: Reg) {
        if let Some(&g) = self.globals.get(&id) {
            self.emit(Op::StoreGlobal, &[g, v]);
            return;
        }
        let r = self.cell(id);
        self.emit(
            if self.m.symbols[id].captured {
                Op::StoreCell
            } else {
                Op::Move
            },
            &[r, v],
        );
    }
    fn prepare(&mut self, owner: Id) {
        let undef = self.value(Op::LoadUndef, &[]);
        for (i, s) in self.m.symbols.iter().enumerate() {
            if !s.global && s.owner == owner {
                let initial = if s.lexical {
                    self.value(Op::LoadGlobal, &[SYMBOL_REGISTRY])
                } else {
                    undef
                };
                let r = self.value(if s.captured { Op::NewCell } else { Op::Move }, &[initial]);
                self.frame().locals.insert(i, r);
            }
        }
    }
    fn finish(&mut self) -> Result<(u32, Vec<Id>)> {
        let f = self.frames.pop().unwrap();
        if f.body.reg_count > 65535 {
            return self.err(Span::default(), "Function exceeds 65,535 registers");
        }
        let idx = self.p.functions.len() as u32;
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
    fn internal(&mut self, name: &[u8], args: &[Reg]) -> Reg {
        let key = self.string(name);
        let target = self.value(Op::CoreGlobal, &[key]);
        let base = self.regs(args.len() as u32);
        for (i, &arg) in args.iter().enumerate() {
            self.emit(Op::Move, &[base + i as u32, arg]);
        }
        self.value(Op::Call, &[target, base, args.len() as u32])
    }
    fn closure(&mut self, fun: &'a Function) -> Result<Reg> {
        self.frames
            .push(Frame::new("", 1 + fun.params.len() as u32));
        self.frame().derived_receiver = fun.receiver.filter(|_| fun.derived_constructor);
        self.frame().asynchronous = fun.asynchronous;
        if fun.asynchronous && !fun.generator {
            self.internal(b"\0asyncStart", &[]);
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
        if let Some(id) = fun.arguments {
            let items = self.value(Op::RestArgs, &[1]);
            let object = self.internal(b"\0arguments", &[items]);
            self.write(id, object);
        }
        if let Some(id) = fun.new_target {
            let target = self.internal(b"\0newTarget", &[]);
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
            self.internal(start, &[]);
        }
        self.block(&fun.body)?;
        let u = self.value(Op::LoadUndef, &[]);
        self.return_value(u);
        let (idx, free) = self.finish()?;
        let closure = self.make_closure(idx, &free);
        let name = self.text(fun.display_name.as_bytes());
        let source = self.text(fun.source.as_bytes());
        let length = self.number(
            fun.params
                .iter()
                .take_while(|p| !matches!(p.kind, PatternKind::Default(..)))
                .count() as f64,
        );
        let constructable = self.value(Op::LoadBool, &[u32::from(fun.constructable)]);
        let function = self.internal(
            b"\0function",
            &[closure, name, length, source, constructable],
        );
        Ok(if fun.generator {
            let asynchronous = self.value(Op::LoadBool, &[u32::from(fun.asynchronous)]);
            self.internal(b"\0generatorFunction", &[function, asynchronous])
        } else if fun.asynchronous {
            self.internal(b"\0asyncFunction", &[function])
        } else {
            function
        })
    }
    fn module(mut self) -> Result<BytecodeArtifact> {
        self.frames.push(Frame::new("", 0));
        self.prepare(0);
        self.block(&self.m.body)?;
        let u = self.value(Op::LoadUndef, &[]);
        self.emit(Op::Return, &[u]);
        let (run, _) = self.finish()?;
        self.frames.push(Frame::new("__init__", 0));
        let state = self.value(Op::LoadGlobal, &[INIT_STATE]);
        let init = self.jump(Op::JumpIfFalse, &[state]);
        let failed = self.number(2.);
        let failed = self.value(Op::StrictEq, &[failed, state]);
        let ok = self.jump(Op::JumpIfFalse, &[failed]);
        let e = self.value(Op::LoadGlobal, &[INIT_ERROR]);
        self.emit(Op::Throw, &[e]);
        self.here(ok);
        let u = self.value(Op::LoadUndef, &[]);
        self.emit(Op::Return, &[u]);
        self.here(init);
        let start = self.pc();
        for g in [GLOBAL_OBJECT, SYMBOL_REGISTRY, WELL_KNOWN] {
            let obj = self.value(Op::NewObject, &[0]);
            self.emit(Op::StoreGlobal, &[g, obj]);
        }
        self.install_intrinsics()?;
        let body = self.make_closure(run, &[]);
        let u = self.value(Op::Call, &[body, 0, 0]);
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
        let (init, _) = self.finish()?;
        for (name, id) in &self.m.exports {
            if name == "__init__" {
                return self.err(
                    Span::default(),
                    "Export name __init__ is reserved for module evaluation",
                );
            }
            self.frames.push(Frame::new(name, 0));
            let f = self.make_closure(init, &[]);
            self.value(Op::Call, &[f, 0, 0]);
            let val = self.raw_read(*id);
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
        Ok(self.p)
    }
}
