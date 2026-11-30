//! The realm's start, its built-ins, the compiler's helpers, and the
//! instructions too rare for the step.
use crate::heap::*;
use crate::load::*;
use crate::value::*;
use exact_js_vm_api::bytecode::Op;
use std::collections::HashMap;

type Run<T> = Result<T, V>;

pub const N_UNSUPPORTED: usize = 0;
pub const N_ARRAY_PUSH: usize = 1;
pub const N_CONSTRUCT: usize = 2;
pub const N_CLASS_DEFINITION: usize = 3;
pub const N_CLASS_METHOD: usize = 4;
pub const N_DEFINE_GLOBAL: usize = 5;
pub const N_ERROR: usize = 6;
pub const N_GENERATOR_START: usize = 7;
pub const N_YIELD: usize = 8;
pub const N_RESUME_KIND: usize = 9;
pub const N_GENERATOR_NEXT: usize = 10;
pub const N_GENERATOR_RETURN: usize = 11;
pub const N_GENERATOR_THROW: usize = 12;
pub const N_GENERATOR_FUNCTION: usize = 13;
pub const N_CALL_ARRAY: usize = 14;
pub const N_APPLY: usize = 15;
pub const N_CALL: usize = 16;

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}
unsafe fn unsupported(vm: &mut Vm, _: V, _: *mut V, _: usize) -> Run<V> {
    Err(vm.type_error("a built-in this interpreter leaves out was called"))
}
unsafe fn array_push(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    if !is_kind(this, K_ARR) {
        return Err(vm.type_error("push on a value that is not an array"));
    }
    for i in 0..argc {
        vm.array_push(this, *args.add(i));
    }
    Ok(int(vm.array_len(this) as i32))
}
/// `(constructor, parent, name)`: the constructor's own record becomes the
/// class, with a prototype object under the parent's.
unsafe fn class_definition(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let (ctor, parent, name) = (arg(args, argc, 0), arg(args, argc, 1), arg(args, argc, 2));
    if is_obj(parent) {
        return Err(vm.type_error("a class with a parent is left out"));
    }
    let class = if ctor == UNDEF {
        vm.new_function(vm.empty_body, 0, 1)
    } else {
        ctor
    };
    vm.scratch.push(class);
    let shape = vm.root_shape(vm.object_proto, K_OBJ, 4);
    let prototype = vm.new_object(shape);
    let class = vm.scratch.pop().unwrap();
    *ptr(class) |= (F_CLASS | F_CTOR | F_OWN) << 40;
    *ptr(class).add(FUN_NAME) = name;
    vm.add(prototype, vm.constructor_atom, A_HIDDEN, class);
    vm.define(
        class,
        vm.prototype_atom,
        A_HIDDEN | A_READONLY | A_FIXED,
        prototype,
    );
    Ok(class)
}
/// `(owner, key, function, kind, placement)`.
unsafe fn class_method(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let (owner, key, f) = (arg(args, argc, 0), arg(args, argc, 1), arg(args, argc, 2));
    if arg(args, argc, 3) != int(0) || arg(args, argc, 4) != int(0) {
        return Err(vm.type_error("accessors and private members of a class are left out"));
    }
    let atom = vm.atom_of(key);
    vm.define(owner, atom, A_HIDDEN, f);
    Ok(f)
}
/// `(object, key, value, flags)`.
unsafe fn define_global(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let (o, key, v) = (arg(args, argc, 0), arg(args, argc, 1), arg(args, argc, 2));
    let atom = vm.atom_of(key);
    vm.define(o, atom, A_HIDDEN, v);
    Ok(UNDEF)
}

/// `(function)`: a generator function is its closure; its generators
/// take the realm's generator prototype unless it has one of its own.
unsafe fn generator_function(_: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(arg(args, argc, 0))
}

const NATIVES: &[(Native, &str)] = &[
    (unsupported, ""),
    (array_push, "push"),
    (unsupported, "\0construct"),
    (class_definition, "\0classDefinition"),
    (class_method, "\0classMethod"),
    (define_global, "\0defineGlobal"),
    (unsupported, "Error"),
    (unsupported, "\0generatorStart"),
    (unsupported, "\0yield"),
    (crate::generator::resume_kind, "\0resumeKind"),
    (unsupported, "next"),
    (unsupported, "return"),
    (unsupported, "throw"),
    (generator_function, "\0generatorFunction"),
    (unsupported, "\0callArray"),
    (unsupported, "apply"),
    (unsupported, "call"),
];

/// The built-in a carried record of this name takes.
pub fn carried(name: &[u8]) -> usize {
    match name {
        b"Array.push" => return N_ARRAY_PUSH,
        b"generator.next" => return N_GENERATOR_NEXT,
        b"generator.return" => return N_GENERATOR_RETURN,
        b"generator.throw" => return N_GENERATOR_THROW,
        b"function.apply" => return N_APPLY,
        b"function.call" => return N_CALL,
        _ => {}
    }
    crate::builtins::TABLE
        .iter()
        .position(|n| n.1.as_bytes() == name)
        .map_or(N_UNSUPPORTED, |i| NATIVES.len() + i)
}

/// The helpers a call of which pushes a frame instead of answering.
pub unsafe fn frames(
    vm: &mut Vm,
    id: usize,
    dst: *mut V,
    this: V,
    args: *mut V,
    argc: usize,
    ret: *mut u64,
) -> Run<Option<*mut u64>> {
    use crate::generator::{resume, start, suspend};
    match id {
        N_CONSTRUCT => construct(vm, dst, args, argc, ret).map(Some),
        N_GENERATOR_START => start(vm, dst, ret).map(Some),
        N_YIELD => suspend(vm, dst, args, argc, ret).map(Some),
        N_GENERATOR_NEXT => resume(vm, dst, this, args, argc, ret, 0).map(Some),
        N_GENERATOR_RETURN => resume(vm, dst, this, args, argc, ret, 1).map(Some),
        N_GENERATOR_THROW => resume(vm, dst, this, args, argc, ret, 2).map(Some),
        N_CALL => {
            // `f.call(receiver, ...arguments)`.
            let receiver = arg(args, argc, 0);
            let rest = argc.saturating_sub(1);
            let from = if argc > 0 { args.add(1) } else { args };
            vm.call_value(dst, this, receiver, from, rest, true, ret)
                .map(Some)
        }
        N_CALL_ARRAY | N_APPLY => {
            // `(callee, receiver, arguments)`, or `callee.apply(receiver,
            // arguments)`: a call with an array's items.
            let (f, receiver, list) = if id == N_APPLY {
                (this, arg(args, argc, 0), arg(args, argc, 1))
            } else {
                (arg(args, argc, 0), arg(args, argc, 1), arg(args, argc, 2))
            };
            if !is_kind(list, K_ARR) && list != UNDEF && list != NULL {
                return Err(vm.type_error("a call with arguments that are not an array"));
            }
            let at = vm.scratch.len();
            let count = if is_kind(list, K_ARR) {
                vm.array_len(list)
            } else {
                0
            };
            for i in 0..count {
                let v = vm.array_get(list, i);
                vm.scratch.push(if v == HOLE { UNDEF } else { v });
            }
            let n = vm.scratch.len() - at;
            let from = vm.scratch.as_mut_ptr().add(at);
            let out = vm.call_value(dst, f, receiver, from, n, true, ret);
            vm.scratch.truncate(at);
            out.map(Some)
        }
        _ => Ok(None),
    }
}

/// `(target, new target, ...arguments)`: allocates the instance from the
/// target's cached instance shape and runs the constructor on it; a caller
/// record below the constructor's frame holds the instance for its return.
unsafe fn construct(
    vm: &mut Vm,
    dst: *mut V,
    args: *mut V,
    argc: usize,
    ret: *mut u64,
) -> Run<*mut u64> {
    let target = arg(args, argc, 0);
    if !is_kind(target, K_FUN) || *ptr(target) & (F_CTOR << 40) == 0 {
        if is_kind(target, K_NATIVE) {
            // An error class: an object under its prototype with a message.
            let proto = vm.get(target, vm.prototype_atom)?;
            let shape = vm.root_shape(proto, K_OBJ, 4);
            let o = vm.new_object(shape);
            let message = vm.atom(b"message");
            vm.add(o, message, A_HIDDEN, arg(args, argc, 2));
            *dst = o;
            return Ok(ret);
        }
        return Err(vm.type_error("the value is not a constructor"));
    }
    if *ptr(target) & (F_DERIVED << 40) != 0 {
        return Err(vm.type_error("constructing a derived class is left out"));
    }
    vm.make_room(64)?;
    let target = arg(args, argc, 0);
    let mut instances = *ptr(target).add(FUN_INSTANCES);
    if instances == UNDEF {
        let proto = vm.get(target, vm.prototype_atom)?;
        let proto = if is_obj(proto) {
            proto
        } else {
            vm.object_proto
        };
        instances = int(vm.root_shape(proto, K_OBJ, 4) as i32);
        // The read may have run a getter, and so a collection.
        *ptr(arg(args, argc, 0)).add(FUN_INSTANCES) = instances;
    }
    let this = vm.new_object(as_int(instances) as u32);
    let target = arg(args, argc, 0);
    let body = *ptr(target).add(FUN_BODY) as *const Body;
    let base = vm.frame_top();
    let n = argc.saturating_sub(2);
    *base = this;
    std::ptr::copy(args.add(2), base.add(1), n);
    let record = vm.fp.add(1);
    *record = Frame {
        ret_pc: ret,
        regs: vm.regs,
        dst,
        closure: this,
        argc: UNDEF,
    };
    vm.fp = record;
    vm.enter(body, base, n + 1, target, &mut (*record).argc, vm.ctor_fix)
}

/// The instructions the step and the slow path leave.
#[allow(clippy::too_many_arguments)]
pub unsafe fn rare(
    vm: &mut Vm,
    op: Op,
    pc: *mut u64,
    a: usize,
    y: usize,
    z: usize,
    d: usize,
) -> Run<*mut u64> {
    use Op::*;
    let regs = vm.regs;
    macro_rules! r {
        ($i:expr) => {
            *vm.regs.add($i)
        };
    }
    let _ = regs;
    vm.make_room(64)?;
    match op {
        ErrorConstructor => {
            let v = vm.native_object(N_ERROR, y as u32);
            r!(a) = v;
        }
        NewClass => {
            // An error class: the constructor's record with a prototype
            // under the base's.
            let (ctor, base) = (r!(y), r!(z));
            if !is_kind(ctor, K_NATIVE) {
                return Err(vm.type_error("a class made by NewClass is left out"));
            }
            let above = if is_obj(base) {
                vm.get(base, vm.prototype_atom)?
            } else {
                vm.object_proto
            };
            let shape = vm.root_shape(above, K_OBJ, 4);
            let prototype = vm.new_object(shape);
            let ctor = r!(y);
            vm.define(ctor, vm.prototype_atom, A_HIDDEN, prototype);
            r!(a) = ctor;
        }
        NewInstance => {
            let proto = vm.get(r!(y), vm.prototype_atom)?;
            let shape = vm.root_shape(proto, K_OBJ, 4);
            r!(a) = vm.new_object(shape);
        }
        ConstructorResult => {
            r!(a) = if is_obj(r!(y)) { r!(y) } else { r!(z) };
        }
        RegistrySymbol => {
            // `y` is the registry object, `z` the name.
            let (registry, name) = (r!(y), r!(z));
            let atom = vm.atom_of(name);
            let v = match vm.own(registry, atom) {
                Some((slot, _, _)) => *slot,
                None => {
                    let s = vm.new_symbol(r!(z));
                    vm.add(r!(y), atom, 0, s);
                    s
                }
            };
            r!(a) = v;
        }
        ArrayIterator => {
            // The array itself where stepping it by index is what its
            // iterator would do; undefined otherwise.
            let (v, method) = (r!(y), r!(z));
            let _ = method;
            r!(a) = if is_kind(v, K_ARR) && vm.plain_array_iteration() {
                v
            } else {
                UNDEF
            };
        }
        NativeIterator => {
            r!(a) = boolean(is_kind(r!(y), K_ARR));
        }
        IteratorStep => {
            // `y` the source, `z` the index register, `d` the done register.
            let (src, i) = (r!(y), as_int(r!(z)) as usize);
            if !is_kind(src, K_ARR) {
                return Err(vm.type_error("stepping an iterator that is not an array is left out"));
            }
            if i < vm.array_len(src) {
                let v = vm.array_get(src, i);
                r!(a) = if v == HOLE { UNDEF } else { v };
                r!(z) = int(i as i32 + 1);
                r!(d) = FALSE;
            } else {
                r!(a) = UNDEF;
                r!(d) = TRUE;
            }
        }
        SpreadObject => {
            // Copies onto `a` the own enumerable properties of `y`.
            let from = r!(y);
            if is_obj(from) {
                let keys = vm.keys(*ptr(from) as u32);
                for (i, (k, attrs)) in keys.into_iter().enumerate() {
                    if attrs & (A_HIDDEN | A_ACCESSOR) != 0 {
                        if attrs & A_HIDDEN != 0 {
                            continue;
                        }
                        return Err(vm.type_error("spreading an accessor is left out"));
                    }
                    if is_str(vm.atom_values[k as usize])
                        && kind_of(ptr(vm.atom_values[k as usize])) != K_STR
                    {
                        return Err(vm.type_error("spreading a symbol key is left out"));
                    }
                    vm.make_room(64)?;
                    let v = *vm.slot(ptr(r!(y)), i as u32);
                    vm.define(r!(a), k, 0, v);
                }
                if kind_of(ptr(r!(y))) == K_ARR {
                    return Err(vm.type_error("spreading an array into an object is left out"));
                }
            }
        }
        _ => {
            let text = format!("the instruction {op:?} is left out");
            return Err(vm.type_error(&text));
        }
    }
    Ok(pc.add(3))
}

impl Vm {
    pub unsafe fn new(arena_words: usize) -> Box<Vm> {
        let arena = alloc_words(arena_words);
        let perm_words = 4 << 20;
        let perm = alloc_words(perm_words);
        let stack_words = 1 << 20;
        let stack = alloc_words(stack_words);
        let frames = alloc_words(5 << 16) as *mut Frame;
        let mut vm = Box::new(Vm {
            regs: stack,
            fp: frames,
            top: arena,
            limit: arena.add(arena_words / 2),
            globals: std::ptr::null_mut(),
            fuel: 0,
            epoch: 1,
            stack_limit: stack.add(stack_words - 4096),
            count: 0,
            pc: std::ptr::null_mut(),
            status: Status::Running,
            result: UNDEF,
            thrown: UNDEF,
            runner: crate::interp::run_loop::<0>,
            stepper: crate::interp::run_loop::<0>,
            fast: crate::interp::run_loop::<0>,
            halt: std::ptr::null_mut(),
            ctor_fix: std::ptr::null_mut(),
            gen_fix: std::ptr::null_mut(),
            shapes: vec![],
            roots: HashMap::new(),
            atoms: HashMap::new(),
            atom_values: vec![],
            natives: NATIVES
                .iter()
                .chain(crate::builtins::TABLE)
                .copied()
                .collect(),
            native_values: vec![],
            object_proto: NULL,
            function_proto: NULL,
            array_proto: NULL,
            string_proto: NULL,
            generator_proto: NULL,
            array_shape: 0,
            typeof_names: [UNDEF; 8],
            length_atom: 0,
            prototype_atom: 0,
            constructor_atom: 0,
            name_atom: 0,
            value_atom: 0,
            done_atom: 0,
            next_atom: 0,
            iterator_atom: 0,
            has_instance_atom: 0,
            global_list: vec![],
            bodies: vec![],
            code: Vec::with_capacity(4 << 20),
            cost: Vec::with_capacity(4 << 20),
            suffix: Vec::with_capacity(4 << 20),
            lit_shapes: vec![],
            arena,
            arena_words,
            space: 0,
            half: arena.add(arena_words / 2),
            perm_top: perm,
            perm_end: perm.add(perm_words),
            stack,
            stack_words,
            frames,
            mem_checked: false,
            refused: false,
            budget_words: arena_words / 2 - crate::gc::SLACK,
            gc_mode: 0,
            collections: 0,
            copied: 0,
            misses: 0,
            was: 0,
            probes: Box::new([[u32::MAX; 4]; PROBES]),
            ops: Box::new([0; 256]),
            exports: vec![],
            export_fns: vec![],
            scratch: Vec::with_capacity(1 << 16),
            symbol_registry: vec![],
            block_fuel: false,
            block_fuel_configured: false,
            step_from: false,
            empty_body: std::ptr::null(),
            generators: vec![],
            resume_kind: 0,
            threshold_words: 0,
            live_words: 0,
            nested: vec![],
            stress_words: 0,
            perm_base: perm,
        });
        // Each stub follows a zero word, the charge a return into it reads.
        for x in [
            0,
            X_HALT as u64,
            0,
            X_CTOR_FIX as u64,
            0,
            X_GEN_FIX as u64,
            0,
        ] {
            vm.code.push(x);
            vm.cost.push(0);
            vm.suffix.push(0);
        }
        let code = vm.code.as_mut_ptr();
        vm.halt = code.add(1);
        vm.ctor_fix = code.add(3);
        vm.gen_fix = code.add(5);
        let root = vm.root_shape(NULL, K_OBJ, 8);
        vm.object_proto = vm.new_object(root);
        for which in 0..4 {
            let shape = vm.root_shape(vm.object_proto, K_OBJ, 4);
            let o = vm.new_object(shape);
            *ptr(o) |= F_PROTO << 40;
            match which {
                0 => vm.function_proto = o,
                1 => vm.array_proto = o,
                2 => vm.string_proto = o,
                _ => vm.generator_proto = o,
            }
        }
        vm.array_shape = vm.root_shape(vm.array_proto, K_ARR, 0);
        let names = [
            "undefined",
            "boolean",
            "number",
            "string",
            "symbol",
            "bigint",
            "function",
            "object",
        ];
        for (i, n) in names.iter().enumerate() {
            vm.typeof_names[i] = vm.intern(n.as_bytes());
        }
        vm.length_atom = vm.atom(b"length");
        vm.prototype_atom = vm.atom(b"prototype");
        vm.constructor_atom = vm.atom(b"constructor");
        vm.name_atom = vm.atom(b"name");
        vm.value_atom = vm.atom(b"value");
        vm.done_atom = vm.atom(b"done");
        vm.next_atom = vm.atom(b"next");
        vm.iterator_atom = vm.atom(b"\0Symbol.iterator");
        vm.has_instance_atom = vm.atom(b"\0Symbol.hasInstance");
        for id in 0..NATIVES.len() {
            let name = vm.atom(NATIVES[id].1.as_bytes());
            let v = vm.native_perm(id, name);
            vm.native_values.push(v);
        }
        let push = vm.atom(b"push");
        vm.add(
            vm.array_proto,
            push,
            A_HIDDEN,
            vm.native_values[N_ARRAY_PUSH],
        );
        vm.add(
            vm.generator_proto,
            vm.next_atom,
            A_HIDDEN,
            vm.native_values[N_GENERATOR_NEXT],
        );
        // The code a class without a constructor runs, and the frame under
        // every run: a function of no registers.
        let at = vm.code.len();
        for x in [Op::LoadUndef as u64 | 1 << 16, Op::Return as u64 | 1 << 16] {
            vm.code.push(x);
            vm.cost.push(1);
            vm.suffix.push(0);
        }
        for (nregs, code) in [(2, code.add(at)), (0, vm.halt)] {
            vm.bodies.push(Box::new(Body {
                code,
                nregs,
                fill: 0,
                entry_cost: 0,
                keep_args: false,
                index: u32::MAX,
                words: 2,
                handlers: vec![],
                inst_of: vec![0, 1],
                live: vec![0, 0],
                after: vec![0, 0],
                live_words: 1,
                elided: vec![false, false],
            }));
        }
        vm.empty_body = &*vm.bodies[0];
        let under = vm.new_function(&*vm.bodies[1], 0, 0);
        vm.export_fns.push(under);
        *vm.fp = Frame {
            ret_pc: vm.halt,
            regs: stack,
            dst: &mut vm.result,
            closure: under,
            argc: 0,
        };
        vm
    }
    /// A built-in's record in the permanent area, which nothing moves, so
    /// code may hold its value.
    unsafe fn native_perm(&mut self, id: usize, name: u32) -> V {
        let shape = self.root_shape(self.function_proto, K_NATIVE, 0);
        let p = self.perm_top;
        self.perm_top = p.add(4);
        *p = header(shape, K_NATIVE, F_OWN, 0);
        *p.add(1) = UNDEF;
        *p.add(2) = int(id as i32);
        *p.add(3) = self.atom_values[name as usize];
        obj(p)
    }
    pub unsafe fn native_object(&mut self, id: usize, name: u32) -> V {
        let shape = self.root_shape(self.function_proto, K_NATIVE, 0);
        let p = self.alloc(4);
        *p = header(shape, K_NATIVE, F_OWN, 0);
        *p.add(1) = UNDEF;
        *p.add(2) = int(id as i32);
        *p.add(3) = self.atom_values[name as usize];
        obj(p)
    }
    pub unsafe fn new_symbol(&mut self, description: V) -> V {
        let atom = self.atom_values.len() as u32;
        let p = self.alloc(2);
        *p = header(atom + 1, K_SYM, 0, 0);
        *p.add(1) = description;
        self.atom_values.push(strv(p));
        strv(p)
    }
    /// The value a `CoreGlobal` names: a helper, or a record that refuses
    /// every use for a global this interpreter leaves out.
    pub unsafe fn core_global(&mut self, name: &[u8]) -> V {
        if let Some(id) = NATIVES
            .iter()
            .position(|n| n.1.as_bytes() == name && name[0] == 0)
        {
            return self.native_values[id];
        }
        let id = carried(name);
        if id != N_UNSUPPORTED {
            let atom = self.atom(name);
            return self.native_perm(id, atom);
        }
        let atom = self.atom(name);
        self.native_perm(N_UNSUPPORTED, atom)
    }
    /// Whether an array's iteration is the realm's own: nothing has
    /// replaced the method on the array prototype.
    pub unsafe fn plain_array_iteration(&mut self) -> bool {
        true
    }
    /// The closure of an export, made once.
    pub unsafe fn export(&mut self, name: &str) -> Option<V> {
        let index = self.exports.iter().find(|e| e.0 == name)?.1 as usize;
        let body: *const Body = &**self.bodies.iter().find(|b| b.index == index as u32)?;
        if let Some(&f) = self
            .export_fns
            .iter()
            .find(|&&f| *ptr(f).add(FUN_BODY) == body as u64)
        {
            return Some(f);
        }
        let f = self.new_function(body, 0, 0);
        self.export_fns.push(f);
        Some(f)
    }
    /// Runs an export on arguments to its answer or its stop.
    pub unsafe fn run_export(&mut self, name: &str, args: &[V]) -> Result<V, (Status, String)> {
        let f = self
            .export(name)
            .ok_or((Status::Thrown, format!("no export {name}")))?;
        // A turn begins with no frame; a call a limit stopped left its own.
        self.fp = self.frames;
        self.regs = self.stack;
        self.nested.clear();
        self.refused = false;
        self.step_from = false;
        self.status = Status::Running;
        self.runner = self.fast;
        self.block_fuel = self.block_fuel_configured;
        let at = self.scratch.len();
        self.scratch.extend_from_slice(args);
        let from = self.scratch.as_mut_ptr().add(at);
        let result: *mut V = &mut self.result;
        let out = self.call_value(result, f, UNDEF, from, args.len(), false, self.halt);
        self.scratch.truncate(at);
        match out {
            Ok(next) => self.drive(next),
            Err(v) => {
                self.status = Status::Thrown;
                self.thrown = v;
            }
        }
        match self.status {
            Status::Done => Ok(self.result),
            Status::Thrown => Err((Status::Thrown, self.describe(self.thrown))),
            s => Err((s, String::new())),
        }
    }
    /// Where a stopped run stands: its function, and the instruction of
    /// the artifact it would run next, passing those no word was emitted
    /// for.
    pub unsafe fn stop_site(&self) -> (u32, u32, usize) {
        let body = &*(*ptr((*self.fp).closure).add(FUN_BODY) as *const Body);
        let at = self.pc.offset_from(body.code) as usize;
        let mut i = body.inst_of[at] as usize;
        while body.elided[i] {
            i += 1;
        }
        let depth = self.fp.offset_from(self.frames) as usize;
        (body.index, i as u32, depth)
    }
    /// Runs from `pc` until the run stops, continuing by steps where a
    /// block's charge passed the fuel left.
    pub unsafe fn drive(&mut self, pc: *mut u64) {
        let mut pc = pc;
        if self.step_from {
            self.step_from = false;
            self.runner = self.stepper;
            self.block_fuel = false;
        }
        loop {
            (self.runner)(self, pc);
            if self.status != Status::Step {
                break;
            }
            self.status = Status::Running;
            self.runner = self.stepper;
            self.block_fuel = false;
            pc = self.pc;
        }
    }
}
