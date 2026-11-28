use crate::{Function, Instr, Op, Program, Property, Shape, Value};

const MICRO_N: i32 = 1_000_000;
const COMPOSITE_N: i32 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kernel {
    Loop,
    Call0,
    Call1,
    Call3,
    Method,
    Native,
    Getter,
    ReadMono,
    ReadPoly,
    WriteMono,
    WritePoly,
    Object4,
    Array4,
    Closure1,
    New,
    GeneratorNext,
    IteratorResult,
    Schema,
    Effect,
}

pub const fn names() -> &'static [&'static str] {
    &[
        "loop",
        "call0",
        "call1",
        "call3",
        "method",
        "native",
        "getter",
        "read-mono",
        "read-poly",
        "write-mono",
        "write-poly",
        "object4",
        "array4",
        "closure1",
        "new",
        "generator-next",
        "iterator-result",
        "schema",
        "effect",
    ]
}

impl Kernel {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "loop" => Self::Loop,
            "call0" => Self::Call0,
            "call1" => Self::Call1,
            "call3" => Self::Call3,
            "method" => Self::Method,
            "native" => Self::Native,
            "getter" => Self::Getter,
            "read-mono" => Self::ReadMono,
            "read-poly" => Self::ReadPoly,
            "write-mono" => Self::WriteMono,
            "write-poly" => Self::WritePoly,
            "object4" => Self::Object4,
            "array4" => Self::Array4,
            "closure1" => Self::Closure1,
            "new" => Self::New,
            "generator-next" => Self::GeneratorNext,
            "iterator-result" => Self::IteratorResult,
            "schema" => Self::Schema,
            "effect" => Self::Effect,
            _ => return None,
        })
    }

    pub fn iterations(self) -> u64 {
        match self {
            Self::Schema | Self::Effect => COMPOSITE_N as u64,
            _ => MICRO_N as u64,
        }
    }

    pub fn answer(self) -> f64 {
        self.iterations() as f64
    }
}

struct Fun {
    registers: u16,
    parameters: u8,
    generator: bool,
    code: Vec<Instr>,
}

struct Build {
    code: Vec<Instr>,
    constants: Vec<Value>,
    shapes: Vec<Shape>,
    functions: Vec<Fun>,
    cache_sites: u16,
    registers: u16,
}

impl Build {
    fn new(n: i32) -> Self {
        Self {
            code: Vec::new(),
            constants: vec![
                Value::int(0),
                Value::int(n),
                Value::int(1),
                Value::boolean(false),
                Value::UNDEFINED,
                Value::int(2),
                Value::int(3),
                Value::int(4),
            ],
            shapes: Vec::new(),
            functions: Vec::new(),
            cache_sites: 0,
            registers: 32,
        }
    }

    fn ins(&mut self, op: Op, a: u8, b: u8, c: u8, imm: i32) {
        self.code.push(Instr::new(op, a, b, c, imm));
    }

    fn constant(&mut self, register: u8, index: i32) {
        self.ins(Op::Const, register, 0, 0, index);
    }

    fn shape(&mut self, keys: &[u16]) -> i32 {
        let index = self.shapes.len() as i32;
        self.shapes.push(Shape::data(keys));
        index
    }

    fn getter_shape(&mut self, key: u16) -> i32 {
        let index = self.shapes.len() as i32;
        self.shapes.push(Shape {
            keys: vec![key],
            kinds: vec![Property::Getter],
        });
        index
    }

    fn function(&mut self, parameters: u8, registers: u16, code: Vec<Instr>) -> i32 {
        let index = self.functions.len() as i32;
        self.functions.push(Fun {
            registers,
            parameters,
            generator: false,
            code,
        });
        index
    }

    fn generator(&mut self, registers: u16, code: Vec<Instr>) -> i32 {
        let index = self.functions.len() as i32;
        self.functions.push(Fun {
            registers,
            parameters: 0,
            generator: true,
            code,
        });
        index
    }

    fn loop_start(&mut self) -> usize {
        self.constant(0, 0);
        self.constant(1, 1);
        self.constant(2, 2);
        self.constant(4, 0);
        self.code.len()
    }

    fn loop_end(&mut self, start: usize, answer: u8) {
        let back = self.code.len();
        self.ins(Op::Loop, 0, 1, 2, start as i32 - back as i32);
        self.ins(Op::Halt, answer, 0, 0, 0);
    }

    fn finish(mut self) -> Program {
        let mut functions = Vec::with_capacity(self.functions.len());
        for function in self.functions {
            let entry = self.code.len() as u32;
            self.code.extend(function.code);
            functions.push(Function {
                entry,
                registers: function.registers,
                parameters: function.parameters,
                generator: function.generator,
            });
        }
        Program {
            code: self.code,
            constants: self.constants,
            keys: (0..16).collect(),
            shapes: self.shapes,
            functions,
            entry: 0,
            registers: self.registers,
            cache_sites: self.cache_sites,
        }
    }
}

fn return_const(index: i32) -> Vec<Instr> {
    vec![
        Instr::new(Op::Const, 0, 0, 0, index),
        Instr::new(Op::Return, 0, 0, 0, 0),
    ]
}

fn return_parameter(parameter: u8) -> Vec<Instr> {
    vec![Instr::new(Op::Return, parameter, 0, 0, 0)]
}

pub fn kernel(kind: Kernel) -> Program {
    match kind {
        Kernel::Loop => loop_kernel(),
        Kernel::Call0 => call_kernel(0),
        Kernel::Call1 => call_kernel(1),
        Kernel::Call3 => call_kernel(3),
        Kernel::Method => method_kernel(),
        Kernel::Native => native_kernel(),
        Kernel::Getter => getter_kernel(),
        Kernel::ReadMono => property_kernel(false, false),
        Kernel::ReadPoly => property_kernel(false, true),
        Kernel::WriteMono => property_kernel(true, false),
        Kernel::WritePoly => property_kernel(true, true),
        Kernel::Object4 => object_kernel(),
        Kernel::Array4 => array_kernel(),
        Kernel::Closure1 => closure_kernel(),
        Kernel::New => new_kernel(),
        Kernel::GeneratorNext => generator_kernel(),
        Kernel::IteratorResult => iterator_kernel(),
        Kernel::Schema => schema_kernel(),
        Kernel::Effect => effect_kernel(),
    }
}

fn loop_kernel() -> Program {
    // JS: for (let i=0;i<1000000;i++){sink=i;s++}
    let mut b = Build::new(MICRO_N);
    let start = b.loop_start();
    b.ins(Op::Add, 4, 4, 2, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn call_kernel(arguments: u8) -> Program {
    // JS: sink=f(), sink=f(1), or sink=f(0,0,1), then s++.
    let mut b = Build::new(MICRO_N);
    let function = b.function(
        arguments,
        u16::from(arguments.max(1)),
        if arguments == 0 {
            return_const(2)
        } else {
            return_parameter(arguments - 1)
        },
    );
    b.ins(Op::Closure, 5, 0, 0, function);
    for register in 0..arguments {
        b.constant(6 + register, if register + 1 == arguments { 2 } else { 0 });
    }
    let start = b.loop_start();
    b.ins(Op::Call, 10, 5, arguments, 0);
    b.ins(Op::Add, 4, 4, 10, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn method_kernel() -> Program {
    // JS: class C{m(){return 1}}; for (...) {sink=o.m();s++}
    let mut b = Build::new(MICRO_N);
    let function = b.function(0, 1, return_const(2));
    let proto_shape = b.shape(&[0]);
    let instance_shape = b.shape(&[]);
    b.ins(Op::Closure, 5, 0, 0, function);
    b.ins(Op::NewObject, 6, 5, 1, proto_shape);
    b.ins(Op::NewObject, 7, 0, 0, instance_shape);
    b.ins(Op::SetPrototype, 7, 6, 0, 0);
    b.cache_sites = 1;
    let start = b.loop_start();
    b.ins(Op::GetProp, 8, 7, 0, 0);
    b.ins(Op::Call, 9, 8, 0, 0);
    b.ins(Op::Add, 4, 4, 9, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn native_kernel() -> Program {
    // JS: const f=opaque(Math.abs); for (...) {sink=f(-1);s++}
    let mut b = Build::new(MICRO_N);
    b.ins(Op::Native, 5, 0, 0, 0);
    b.constants.push(Value::int(-1));
    b.constant(6, 8);
    let start = b.loop_start();
    b.ins(Op::Call, 7, 5, 1, 0);
    b.ins(Op::Add, 4, 4, 7, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn getter_kernel() -> Program {
    // JS: const o=opaque({get g(){return 1}}); for (...) {sink=o.g;s++}
    let mut b = Build::new(MICRO_N);
    let function = b.function(0, 1, return_const(2));
    let shape = b.getter_shape(0);
    b.ins(Op::Closure, 5, 0, 0, function);
    b.ins(Op::NewObject, 6, 5, 1, shape);
    b.cache_sites = 1;
    let start = b.loop_start();
    b.ins(Op::GetProp, 7, 6, 0, 0);
    b.ins(Op::Add, 4, 4, 7, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn property_kernel(write: bool, poly: bool) -> Program {
    // JS: read or write x at one site over one shape or three four-field shapes.
    let mut b = Build::new(MICRO_N);
    b.constant(8, 2);
    b.constant(9, 5);
    b.constant(10, 6);
    b.constant(11, 7);
    let shape0 = b.shape(&[0, 1, 2, 3]);
    b.ins(Op::NewObject, 5, 8, 4, shape0);
    if poly {
        let shape1 = b.shape(&[1, 0, 2, 3]);
        let shape2 = b.shape(&[1, 2, 0, 3]);
        b.ins(Op::NewObject, 6, 8, 4, shape1);
        b.ins(Op::NewObject, 7, 8, 4, shape2);
    }
    b.cache_sites = 1;
    let start = b.loop_start();
    let count = if poly { 3 } else { 1 };
    for offset in 0..count {
        if write {
            b.ins(Op::SetProp, 5 + offset, 2, 0, 0);
        } else {
            b.ins(Op::GetProp, 12, 5 + offset, 0, 0);
        }
    }
    b.ins(Op::Add, 4, 4, 2, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn object_kernel() -> Program {
    // JS: for (...) {sink={a:i,b:1,c:2,d:3};s++}
    let mut b = Build::new(MICRO_N);
    b.constant(5, 2);
    b.constant(6, 5);
    b.constant(7, 6);
    b.constant(8, 7);
    let shape = b.shape(&[0, 1, 2, 3]);
    let start = b.loop_start();
    b.ins(Op::NewObject, 9, 5, 4, shape);
    b.ins(Op::Add, 4, 4, 2, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn array_kernel() -> Program {
    // JS: const a=[0,1,2,3]; for (...) {a[0]=i;sink=a[0];s++}
    let mut b = Build::new(MICRO_N);
    b.constant(5, 0);
    b.constant(6, 2);
    b.constant(7, 5);
    b.constant(8, 6);
    b.ins(Op::NewArray, 9, 5, 4, 0);
    let start = b.loop_start();
    b.ins(Op::SetElem, 9, 5, 0, 0);
    b.ins(Op::GetElem, 10, 9, 5, 0);
    b.ins(Op::Add, 4, 4, 2, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn closure_kernel() -> Program {
    // JS: for (...) {sink=()=>i;s++}
    let mut b = Build::new(MICRO_N);
    let function = b.function(0, 1, return_parameter(0));
    let start = b.loop_start();
    b.ins(Op::Closure, 5, 0, 1, function);
    b.ins(Op::Add, 4, 4, 2, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn new_kernel() -> Program {
    // JS: class C{constructor(){}}; for (...) {sink=new K();s++}
    let mut b = Build::new(MICRO_N);
    let function = b.function(0, 1, return_const(4));
    let empty = b.shape(&[]);
    b.ins(Op::Closure, 5, 0, 0, function);
    let start = b.loop_start();
    b.ins(Op::New, 6, 5, 0, empty);
    b.ins(Op::Add, 4, 4, 2, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn generator_kernel() -> Program {
    // JS: const it=(function*(){let n=0;for(;;)yield ++n})(); it.next().value.
    let mut b = Build::new(MICRO_N);
    let code = vec![
        Instr::new(Op::Const, 0, 0, 0, 0),
        Instr::new(Op::Const, 1, 0, 0, 2),
        Instr::new(Op::Add, 0, 0, 1, 0),
        Instr::new(Op::Yield, 0, 0, 0, 0),
        Instr::new(Op::Jump, 0, 0, 0, -2),
    ];
    let function = b.generator(2, code);
    let result_shape = b.shape(&[0, 1]);
    b.ins(Op::Generator, 5, 0, 0, function);
    b.cache_sites = 1;
    let start = b.loop_start();
    b.ins(Op::Next, 6, 5, 0, result_shape);
    b.ins(Op::GetProp, 7, 6, 0, 0);
    b.ins(Op::Add, 4, 4, 2, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn iterator_kernel() -> Program {
    // JS: for (...) {sink={value:i,done:false};s++}
    let mut b = Build::new(MICRO_N);
    let result_shape = b.shape(&[0, 1]);
    b.constant(5, 3);
    let start = b.loop_start();
    b.ins(Op::IterResult, 6, 0, 5, result_shape);
    b.ins(Op::Add, 4, 4, 2, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn schema_kernel() -> Program {
    // JS: build leaf, middle and root four-field records; call four validators
    // through a table at every level; build one four-field result record.
    let mut b = Build::new(COMPOSITE_N);
    let validator = b.function(1, 1, return_parameter(0));
    for register in 8..12 {
        b.ins(Op::Closure, register, 0, 0, validator);
    }
    b.ins(Op::NewArray, 12, 8, 4, 0);
    b.constant(13, 2);
    b.constant(14, 5);
    b.constant(15, 6);
    b.constant(16, 7);
    let record = b.shape(&[0, 1, 2, 3]);
    b.cache_sites = 12;
    let start = b.loop_start();
    b.ins(Op::NewObject, 17, 13, 4, record);
    b.ins(Op::Move, 18, 17, 0, 0);
    b.ins(Op::Move, 19, 17, 0, 0);
    b.ins(Op::Move, 20, 17, 0, 0);
    b.ins(Op::NewObject, 21, 17, 4, record);
    b.ins(Op::Move, 22, 21, 0, 0);
    b.ins(Op::Move, 23, 21, 0, 0);
    b.ins(Op::Move, 24, 21, 0, 0);
    b.ins(Op::NewObject, 25, 21, 4, record);
    let mut site = 0;
    for (object, value_base) in [(17, 13), (21, 17), (25, 21)] {
        for offset in 0..4u8 {
            b.constant(26, [0, 2, 5, 6][usize::from(offset)]);
            b.ins(Op::GetElem, 27, 12, 26, 0);
            b.ins(Op::GetProp, 28, object, offset, site);
            // The call convention takes arguments immediately after the callee.
            b.ins(Op::Move, 29, 28, 0, 0);
            b.ins(Op::Move, 28, 27, 0, 0);
            b.ins(Op::Call, 30, 28, 1, 0);
            site += 1;
        }
        let _ = value_base;
    }
    b.ins(Op::NewObject, 31, 13, 4, record);
    b.ins(Op::Add, 4, 4, 2, 0);
    b.loop_end(start, 4);
    b.finish()
}

fn effect_kernel() -> Program {
    // JS: step a generator; allocate three closures; call each twice; s++.
    let mut b = Build::new(COMPOSITE_N);
    let closure = b.function(0, 1, return_const(2));
    let generator = b.generator(
        2,
        vec![
            Instr::new(Op::Const, 0, 0, 0, 0),
            Instr::new(Op::Const, 1, 0, 0, 2),
            Instr::new(Op::Add, 0, 0, 1, 0),
            Instr::new(Op::Yield, 0, 0, 0, 0),
            Instr::new(Op::Jump, 0, 0, 0, -2),
        ],
    );
    let result = b.shape(&[0, 1]);
    b.ins(Op::Generator, 5, 0, 0, generator);
    b.cache_sites = 1;
    let start = b.loop_start();
    b.ins(Op::Next, 6, 5, 0, result);
    b.ins(Op::GetProp, 7, 6, 0, 0);
    for callee in [8, 10, 12] {
        b.ins(Op::Closure, callee, 0, 1, closure);
        b.ins(Op::Call, callee + 1, callee, 0, 0);
        b.ins(Op::Call, callee + 1, callee, 0, 0);
    }
    b.ins(Op::Add, 4, 4, 2, 0);
    b.loop_end(start, 4);
    b.finish()
}
