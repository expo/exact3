//! The realm's start, its built-ins, the compiler's helpers, and the
//! instructions too rare for the step.
use crate::heap::*;
use crate::load::*;
use crate::value::*;
use exact_js_vm_api::bytecode::Op;
use std::collections::HashMap;

type Run<T> = Result<T, V>;

pub const N_UNSUPPORTED: usize = 0;
/// The keys of the realm's member table that are not a group's: the
/// well-known symbols, the error constructors, the symbol registry, each
/// built-in global by name and the getters of built-in accessors.
pub const WELL_KNOWN: u32 = u32::MAX;
pub const ERRORS: u32 = u32::MAX - 1;
pub const REGISTRY: u32 = u32::MAX - 2;
pub const GLOBALS: u32 = u32::MAX - 3;
pub const GETTERS: u32 = u32::MAX - 4;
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
    Err(vm.leaves_out("a built-in this interpreter leaves out was called"))
}
unsafe fn array_push(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    crate::arrays::array(vm, this, "push")?;
    for i in 0..argc {
        vm.array_push(this, *args.add(i));
    }
    Ok(int(vm.array_len(this) as i32))
}
/// `(constructor, parent, name)`: the constructor's own record becomes the
/// class, with a prototype object under the parent's.
unsafe fn class_definition(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let parent = arg(args, argc, 1);
    // A heritage: a constructor whose prototype is a record or null.
    let above = if parent == NULL {
        NULL
    } else if is_obj(parent) {
        if !matches!(kind_of(ptr(parent)), K_FUN | K_NATIVE | K_BOUND) {
            return Err(vm.type_error("a class heritage that is not a constructor"));
        }
        let p = vm.get(parent, vm.prototype_atom)?;
        if !is_obj(p) && p != NULL {
            return Err(vm.type_error("a class heritage whose prototype is not an object"));
        }
        p
    } else if arg(args, argc, 3) == TRUE {
        return Err(vm.type_error("a class heritage that is not a constructor"));
    } else {
        vm.object_proto
    };
    vm.scratch.push(above);
    vm.make_room(64)?;
    let above = vm.scratch.pop().unwrap();
    let (ctor, parent, name) = (arg(args, argc, 0), arg(args, argc, 1), arg(args, argc, 2));
    let class = if ctor == UNDEF {
        vm.new_function(vm.empty_body, 0, 1)
    } else {
        ctor
    };
    if is_obj(parent) {
        *ptr(class) |= F_DERIVED << 40;
        vm.set_proto(class, parent);
    }
    vm.scratch.push(class);
    let shape = vm.root_shape(above, K_OBJ, 4);
    let prototype = vm.new_object(shape);
    let class = vm.scratch.pop().unwrap();
    *ptr(class) |= (F_CLASS | F_CTOR | F_OWN) << 40;
    *ptr(class).add(FUN_NAME) = name;
    vm.function_name_length(class);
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
    let owner = arg(args, argc, 0);
    let owner = if arg(args, argc, 4) == int(2) {
        // An instance's private method lives on the class's prototype.
        vm.get(owner, vm.prototype_atom)?
    } else {
        owner
    };
    let (key, f) = (arg(args, argc, 1), arg(args, argc, 2));
    let kind = arg(args, argc, 3);
    if arg(args, argc, 4) != int(0)
        && is_kind(f, K_FUN)
        && is_str(key)
        && kind_of(ptr(key)) == K_SYM
    {
        // A private method's name is its private name: `#m`, `get #m`.
        let d = *ptr(key).add(1);
        let mut text = match kind {
            k if k == int(1) => b"get #".to_vec(),
            k if k == int(2) => b"set #".to_vec(),
            _ => b"#".to_vec(),
        };
        if is_str(d) {
            text.extend_from_slice(vm.bytes(d));
        }
        let name = vm.intern(&text);
        *ptr(f).add(FUN_NAME) = name;
        if let Some((slot, _, _)) = vm.own(f, vm.name_atom) {
            *slot = name;
        }
    }
    if kind != int(0) {
        let atom = crate::forms::key_atom(vm, key)?;
        let at = vm.scratch.len();
        vm.scratch.extend_from_slice(&[owner, f]);
        let out = vm.define_accessor(at, atom, at + 1, kind == int(1), false);
        let f = vm.scratch[at + 1];
        vm.scratch.truncate(at);
        return out.map(|_| f);
    }
    let atom = crate::forms::key_atom(vm, key)?;
    vm.make_room(64)?;
    let (owner, f) = if arg(args, argc, 4) == int(2) {
        (
            vm.get(arg(args, argc, 0), vm.prototype_atom)?,
            arg(args, argc, 2),
        )
    } else {
        (arg(args, argc, 0), arg(args, argc, 2))
    };
    vm.define(owner, atom, A_HIDDEN, f);
    Ok(f)
}
/// `(object, key, value, flags)`.
unsafe fn define_global(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let (o, key, v) = (arg(args, argc, 0), arg(args, argc, 1), arg(args, argc, 2));
    let atom = vm.atom_of(key);
    // The global value properties are fixed; the rest are methods'.
    let fixed = matches!(
        vm.bytes(vm.atom_values[atom as usize]),
        b"Infinity" | b"NaN" | b"undefined"
    );
    let attrs = if fixed {
        A_HIDDEN | A_READONLY | A_FIXED
    } else {
        A_HIDDEN
    };
    vm.define(o, atom, attrs, v);
    Ok(UNDEF)
}

/// `(function, asynchronous)`: a generator function gets its own
/// `prototype`, under %GeneratorPrototype% or %AsyncGeneratorPrototype%,
/// which its generators take; `(function)` alone, an async function, is
/// its closure.
unsafe fn generator_function(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let f = arg(args, argc, 0);
    if argc < 2 || !is_kind(f, K_FUN) {
        return Ok(f);
    }
    let asynchronous = arg(args, argc, 1) == TRUE;
    vm.scratch.push(f);
    let room = vm.make_room(32);
    if let Err(e) = room {
        vm.scratch.pop();
        return Err(e);
    }
    let parent = if asynchronous {
        vm.collection_proto(b"AsyncGenerator")
    } else {
        vm.generator_proto
    };
    let shape = vm.root_shape(parent, K_OBJ, 4);
    let o = vm.new_object(shape);
    let f = vm.scratch.pop().unwrap();
    // Writable, not enumerable, not configurable.
    vm.define(f, vm.prototype_atom, A_HIDDEN | A_FIXED, o);
    Ok(f)
}

/// `(closure, name, length, source, constructable)`: the closure takes its
/// name, length and whether it constructs, as `NewFunction` gives them.
unsafe fn function_helper(_: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let f = arg(args, argc, 0);
    if is_kind(f, K_FUN) {
        let p = ptr(f);
        let length = to_f64(arg(args, argc, 2)) as i32;
        let constructs = arg(args, argc, 4) == TRUE;
        *p.add(FUN_NAME) = arg(args, argc, 1);
        *p.add(FUN_INFO) = int(2 * length + i32::from(constructs));
        if constructs {
            *p |= F_CTOR << 40;
        } else {
            *p &= !(F_CTOR << 40);
        }
    }
    Ok(f)
}

/// The built-ins that read a record's own properties, prototype or
/// extensibility (see `Vm::reflective`).
const REFLECTIVE: &[&str] = &[
    "Object.keys",
    "Object.getOwnPropertyNames",
    "Object.getOwnPropertySymbols",
    "Object.getOwnPropertyDescriptor",
    "Object.getOwnPropertyDescriptors",
    "Object.defineProperty",
    "Object.defineProperties",
    "Object.getPrototypeOf",
    "Object.isExtensible",
    "Object.preventExtensions",
    "Object.freeze",
    "Object.seal",
    "Object.isFrozen",
    "Object.isSealed",
    "Object.assign",
    "Object.entries",
    "Object.values",
    "Reflect.ownKeys",
    "Reflect.getOwnPropertyDescriptor",
    "Reflect.defineProperty",
    "Reflect.getPrototypeOf",
    "Reflect.isExtensible",
    "Reflect.preventExtensions",
    "object.hasOwnProperty",
    "object.propertyIsEnumerable",
    "object.toString",
    "Array.isArray",
    "JSON.stringify",
    "\0copyDataProperties",
    "\0objectRest",
    "\0forIn",
];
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
    (crate::builtins::proto_literal, "\0protoLiteral"),
    (new_target, "\0newTarget"),
    (super_base, "\0superBase"),
    (bind_derived_this, "\0bindDerivedThis"),
    (checked_this, "\0checkedThis"),
    (derived_result, "\0derivedResult"),
    (initialize_instance, "\0initializeInstance"),
    (unsupported, "\0math"),
    (function_helper, "\0function"),
    // An async function is made as any function; its body's first
    // instruction, `\0asyncStart`, is where the floor refuses it.
    (generator_function, "\0asyncFunction"),
    (unsupported, "\0asyncStart"),
    (unsupported, "\0constructArray"),
    (unsupported, "\0asyncGeneratorStart"),
    (unsupported, "\0await"),
];
/// An async generator's start and its awaits.
pub const N_ASYNC_GEN_START: usize = NATIVES.len() - 2;
pub const N_AWAIT: usize = NATIVES.len() - 1;
/// Construction with an array of arguments.
pub const N_CONSTRUCT_ARRAY: usize = NATIVES.len() - 3;
/// The helper that makes an async function's frame a driven generator.
pub const N_ASYNC_START: usize = NATIVES.len() - 4;
pub const NATIVES_LEN: usize = NATIVES.len();
/// A `Math` function the core built-ins compute.
pub const N_MATH: usize = NATIVES.len() - 7;

/// The built-in a carried record of this name takes.
pub fn carried(name: &[u8]) -> usize {
    match name {
        b"Array.push" => return N_ARRAY_PUSH,
        b"generator.next" => return N_GENERATOR_NEXT,
        b"generator.return" => return N_GENERATOR_RETURN,
        b"generator.throw" => return N_GENERATOR_THROW,
        b"function.apply" => return N_APPLY,
        b"function.call" => return N_CALL,
        b"array.push" => return N_ARRAY_PUSH,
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
        N_ASYNC_START => crate::promises::async_start(vm, dst, ret).map(Some),
        N_CONSTRUCT_ARRAY => crate::reflect::construct_array(vm, dst, args, argc, ret).map(Some),
        N_GENERATOR_START => start(vm, dst, None, ret).map(Some),
        N_YIELD => {
            if (*vm.fp).ret_pc == vm.gen_fix && vm.is_async_gen((*vm.fp.sub(1)).closure) {
                crate::asyncgen::before_yield(vm, args, argc)?;
            }
            suspend(vm, dst, None, args, argc, ret).map(Some)
        }
        N_ASYNC_GEN_START => crate::asyncgen::start(vm, dst, ret).map(Some),
        N_AWAIT => crate::asyncgen::await_helper(vm, dst, args, argc, ret).map(Some),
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
                vm.visit(1)?;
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
pub(crate) unsafe fn construct(
    vm: &mut Vm,
    dst: *mut V,
    args: *mut V,
    argc: usize,
    ret: *mut u64,
) -> Run<*mut u64> {
    // Room first: nothing read below is held across a collection.
    vm.make_room(64)?;
    let mut target = arg(args, argc, 0);
    // A class with no constructor of its own passes the construction to
    // its parent; its instances still take the new target's prototype.
    while is_kind(target, K_FUN)
        && *ptr(target) & (F_DERIVED << 40) != 0
        && *ptr(target).add(FUN_BODY) == vm.empty_body as u64
    {
        if vm.own(target, vm.init_atom).is_some() {
            // Its fields are defined once the parent has made the record:
            // the construction runs nested, then each class's fields, the
            // parent's first.
            return derived_with_fields(vm, dst, args, argc, ret);
        }
        target = vm.proto_of(target);
    }
    if is_kind(target, K_BOUND) {
        // A bound function constructs its target with the bound arguments
        // first; a new target that was the bound function is its target.
        let p = ptr(target);
        let (inner, extra) = (*p.add(2), *p.add(4));
        if !crate::reflect::is_constructor(vm, inner) {
            return Err(vm.type_error("the value is not a constructor"));
        }
        let new_target = match arg(args, argc, 1) {
            t if t == target => inner,
            t => t,
        };
        let mut all = vec![inner, new_target];
        if extra != UNDEF {
            for i in 0..vm.array_len(extra) {
                all.push(vm.array_get(extra, i));
            }
        }
        all.extend_from_slice(std::slice::from_raw_parts(
            args.add(2),
            argc.saturating_sub(2),
        ));
        *dst = vm.construct_nested(&all)?;
        return Ok(ret);
    }
    if !is_kind(target, K_FUN) || *ptr(target) & (F_CTOR << 40) == 0 {
        if is_kind(target, K_NATIVE) && as_int(*ptr(target).add(2)) as usize == N_ERROR {
            // An error class: an object under the new target's prototype
            // with a message.
            let new_target = arg(args, argc, 1);
            let from = if is_kind(new_target, K_FUN) {
                new_target
            } else {
                target
            };
            if vm.bytes(*ptr(target).add(3)) == b"AggregateError" {
                return Err(vm.leaves_out("constructing the built-in AggregateError is left out"));
            }
            let proto = vm.get(from, vm.prototype_atom)?;
            vm.scratch.push(proto);
            let room = vm.make_room(16);
            let proto = vm.scratch.pop().unwrap();
            room?;
            let shape = vm.root_shape(proto, K_OBJ, 4);
            let o = vm.new_object(shape);
            // The message, as text, only where one is given; the cause only
            // where the options have one.
            let at = vm.scratch.len();
            vm.scratch.push(o);
            let out = (|| -> Run<()> {
                let message = arg(args, argc, 2);
                if message != UNDEF {
                    let text = vm.to_text(message)?;
                    vm.make_room(16 + text.len() / 8)?;
                    let m = vm.new_string(&text);
                    let a = vm.atom(b"message");
                    vm.add(vm.scratch[at], a, A_HIDDEN, m);
                }
                let options = arg(args, argc, 3);
                let cause = vm.atom(b"cause");
                if is_obj(options) && vm.has(options, vm.atom_values[cause as usize])? {
                    let c = vm.get(arg(args, argc, 3), cause)?;
                    vm.scratch.push(c);
                    let room = vm.make_room(16);
                    let c = vm.scratch.pop().unwrap();
                    room?;
                    vm.add(vm.scratch[at], cause, A_HIDDEN, c);
                }
                Ok(())
            })();
            let o = vm.scratch[at];
            vm.scratch.truncate(at);
            out?;
            *dst = o;
            return Ok(ret);
        }
        let new_target = arg(args, argc, 1);
        if is_kind(target, K_NATIVE) && vm.bytes(*ptr(target).add(3)) == b"Iterator" {
            // The abstract %Iterator%: only a subclass constructs, an
            // ordinary record under the new target's prototype.
            if !is_obj(new_target) || new_target == target {
                return Err(vm.type_error("Iterator is abstract and cannot be constructed"));
            }
            vm.scratch.push(new_target);
            let proto = vm.get(new_target, vm.prototype_atom);
            vm.scratch.pop();
            let proto = proto?;
            let proto = if is_obj(proto) {
                proto
            } else {
                vm.collection_proto(b"Iterator")
            };
            vm.scratch.push(proto);
            let room = vm.make_room(16);
            let proto = vm.scratch.pop().unwrap();
            room?;
            let shape = vm.root_shape(proto, K_OBJ, 4);
            *dst = vm.new_object(shape);
            return Ok(ret);
        }
        if is_kind(target, K_NATIVE) && is_obj(new_target) && new_target != target {
            // A subclass of a built-in, or a new target given: the built-in
            // makes its record, which then takes the new target's prototype.
            vm.scratch.push(new_target);
            *args = target;
            *args.add(1) = target;
            let made = construct(vm, dst, args, argc, ret);
            let new_target = vm.scratch.pop().unwrap();
            let next = made?;
            vm.scratch.push(new_target);
            let proto = vm.get(new_target, vm.prototype_atom);
            vm.scratch.pop();
            let proto = proto?;
            if is_obj(proto) && is_obj(*dst) && vm.proto_of(*dst) != proto {
                vm.set_proto(*dst, proto);
            }
            return Ok(next);
        }
        if is_kind(target, K_NATIVE) {
            let name = String::from_utf8_lossy(vm.bytes(*ptr(target).add(3))).into_owned();
            let name = name.strip_prefix("global.").unwrap_or(&name).to_string();
            let set = name == "Set" || name == "WeakSet";
            if set || name == "Map" || name == "WeakMap" {
                // A map or a set, from nothing or from an array's items.
                let proto = vm.get(arg(args, argc, 0), vm.prototype_atom)?;
                let shape = vm.root_shape(proto, K_MAP, 0);
                let mut m = vm.new_object(shape);
                *ptr(m).add(3) = int(0);
                let weak = name.starts_with("Weak");
                *ptr(m) |= (if set { crate::builtins::F_SET } else { 0 }
                    | if weak { crate::builtins::F_WEAK } else { 0 })
                    << 40;
                let items = arg(args, argc, 2);
                if is_kind(items, K_MAP) {
                    // Another map's entries, or another set's members.
                    let used = as_int(*ptr(items).add(3)) as usize;
                    for i in (0..used).step_by(2) {
                        vm.visit(1)?;
                        let rows = ptr(*ptr(arg(args, argc, 2)).add(2));
                        crate::builtins::map_put(vm, m, *rows.add(2 + i), *rows.add(3 + i));
                    }
                } else if items != UNDEF && items != NULL {
                    let items = if is_kind(items, K_ARR) {
                        items
                    } else {
                        // Any iterable: its items read first, the map rooted
                        // while the iteration runs.
                        let at = vm.scratch.len();
                        vm.scratch.push(m);
                        let list = crate::reflect::iterate_all(vm, items);
                        let list = match list {
                            Ok(list) => list,
                            Err(e) => {
                                vm.scratch.truncate(at);
                                return Err(e);
                            }
                        };
                        vm.scratch.extend_from_slice(&list);
                        let made = vm.make_room(16 + list.len());
                        let list = vm.scratch[at + 1..].to_vec();
                        let arr = vm.array_from(&list);
                        m = vm.scratch[at];
                        vm.scratch.truncate(at);
                        made?;
                        arr
                    };
                    for i in 0..vm.array_len(items) {
                        vm.visit(1)?;
                        let item = vm.array_get(items, i);
                        let (k, v) = if set {
                            (item, item)
                        } else if is_kind(item, K_ARR) && vm.array_len(item) >= 2 {
                            (vm.array_get(item, 0), vm.array_get(item, 1))
                        } else {
                            return Err(vm.type_error("a map entry that is not a pair"));
                        };
                        crate::builtins::map_put(vm, m, k, v);
                    }
                }
                *dst = m;
                return Ok(ret);
            }
            if name == "Function" {
                return Err(vm.type_error("EvalError: Dynamic code generation is disabled"));
            }
            if name == "ArrayBuffer" {
                let n = argc.saturating_sub(2);
                *dst = crate::typed::construct_buffer(vm, args.add(2), n)?;
                return Ok(ret);
            }
            if let Some(kind) = crate::typed::type_of(name.as_bytes()) {
                let n = argc.saturating_sub(2);
                *dst = crate::typed::construct_view(vm, kind, args.add(2), n)?;
                return Ok(ret);
            }
            if name == "DataView" {
                let n = argc.saturating_sub(2);
                *dst = crate::dataview::construct(vm, args.add(2), n)?;
                return Ok(ret);
            }
            if name == "Object" {
                let n = argc.saturating_sub(2);
                *dst = crate::helpers::object_call(vm, UNDEF, args.add(2), n)?;
                return Ok(ret);
            }
            if matches!(name.as_str(), "String" | "Number" | "Boolean") {
                // A wrapper of the primitive the call would answer.
                let n = argc.saturating_sub(2);
                let f = vm.core_global(name.as_bytes());
                let prim = vm.call(f, UNDEF, std::slice::from_raw_parts(args.add(2), n))?;
                *dst = vm.wrapper(prim)?;
                return Ok(ret);
            }
            if name == "Proxy" {
                let n = argc.saturating_sub(2);
                *dst = crate::proxies::construct_proxy(vm, args.add(2), n)?;
                return Ok(ret);
            }
            if name == "Date" {
                let n = argc.saturating_sub(2);
                *dst = crate::dates::construct_date(vm, args.add(2), n)?;
                return Ok(ret);
            }
            if name == "RegExp" {
                let n = argc.saturating_sub(2);
                *dst = crate::regexps::construct_regexp(vm, args.add(2), n)?;
                return Ok(ret);
            }
            if name == "Promise" {
                let n = argc.saturating_sub(2);
                let p = crate::promises::construct_promise(vm, args.add(2), n)?;
                *dst = p;
                return Ok(ret);
            }
            if name == "Array" {
                // `new Array(length)` is that many holes; otherwise the items.
                let n = argc.saturating_sub(2);
                let length = match arg(args, argc, 2) {
                    v if n == 1 && is_int(v) && as_int(v) >= 0 => Some(as_int(v) as usize),
                    _ => None,
                };
                vm.make_room(16 + 2 * length.unwrap_or(n))?;
                let a = vm.new_array(length.unwrap_or(n));
                for i in 0..length.unwrap_or(n) {
                    vm.visit(1)?;
                    let v = if length.is_some() {
                        HOLE
                    } else {
                        *args.add(2 + i)
                    };
                    vm.array_push(a, v);
                }
                *dst = a;
                return Ok(ret);
            }
            return Err(vm.leaves_out(&format!("constructing the built-in {name} is left out")));
        }
        return Err(vm.type_error("the value is not a constructor"));
    }
    let n = argc.saturating_sub(2);
    let derived = *ptr(target) & (F_DERIVED << 40) != 0;
    let this = if derived {
        // Unbound until the parent's constructor returns; the caller
        // record names the new target for it.
        UNDEF
    } else {
        let new_target = match arg(args, argc, 1) {
            t if is_kind(t, K_FUN) => t,
            _ => target,
        };
        let mut instances = *ptr(new_target).add(FUN_INSTANCES);
        if instances == UNDEF {
            vm.scratch.push(target);
            let proto = vm.get(new_target, vm.prototype_atom)?;
            target = vm.scratch.pop().unwrap();
            let proto = if is_obj(proto) {
                proto
            } else {
                vm.object_proto
            };
            instances = int(vm.root_shape(proto, K_OBJ, 4) as i32);
            // The read may have run a getter, and so a collection.
            let new_target = match arg(args, argc, 1) {
                t if is_kind(t, K_FUN) => t,
                _ => target,
            };
            *ptr(new_target).add(FUN_INSTANCES) = instances;
        }
        let this = vm.new_object(as_int(instances) as u32);
        if let Some((init, _, _)) = vm.own(target, vm.init_atom) {
            // The class's fields are set before its constructor runs.
            let init = *init;
            let at = vm.scratch.len();
            vm.scratch.extend_from_slice(&[target, this]);
            let out = vm.call(init, this, &[]);
            let this = vm.scratch[at + 1];
            target = vm.scratch[at];
            vm.scratch.truncate(at);
            out?;
            this
        } else {
            this
        }
    };
    let body = *ptr(target).add(FUN_BODY) as *const Body;
    if !derived && body == vm.empty_body {
        // No constructor to run: the instance is the answer.
        *dst = this;
        return Ok(ret);
    }
    let base = vm.frame_top();
    if vm.fp.add(2) > vm.frames_limit {
        return Err(vm.type_error("RangeError: call stack depth"));
    }
    *base = this;
    std::ptr::copy(args.add(2), base.add(1), n);
    let record = vm.fp.add(1);
    *record = Frame {
        ret_pc: ret,
        regs: vm.regs,
        dst,
        closure: if derived { arg(args, argc, 1) } else { this },
        argc: UNDEF,
    };
    vm.fp = record;
    vm.enter(body, base, n + 1, target, &mut (*record).argc, vm.ctor_fix)
}

/// `new.target` in the constructor running: a derived constructor's
/// caller record names it; a base constructor's instance leads to it.
unsafe fn new_target(vm: &mut Vm, _: V, _: *mut V, _: usize) -> Run<V> {
    let f = *vm.fp;
    if f.ret_pc != vm.ctor_fix {
        return Ok(UNDEF);
    }
    let record = *vm.fp.sub(1);
    if *ptr(f.closure) & (F_DERIVED << 40) != 0 {
        return Ok(record.closure);
    }
    let proto = vm.proto_of(record.closure);
    vm.get(proto, vm.constructor_atom)
}
unsafe fn super_base(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(vm.proto_of(arg(args, argc, 0)))
}
unsafe fn bind_derived_this(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    if arg(args, argc, 0) != UNDEF {
        return Err(vm.type_error("ReferenceError: super already called"));
    }
    Ok(UNDEF)
}
unsafe fn checked_this(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    match arg(args, argc, 0) {
        UNDEF => Err(vm.type_error("ReferenceError: this is uninitialized")),
        v => Ok(v),
    }
}
unsafe fn derived_result(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    match (arg(args, argc, 0), arg(args, argc, 1)) {
        (v, _) if is_obj(v) => Ok(v),
        (UNDEF, UNDEF) => Err(vm.type_error("ReferenceError: this is uninitialized")),
        (UNDEF, receiver) => Ok(receiver),
        _ => Err(vm.type_error("a constructor answered a value that is not an object")),
    }
}
/// `(class, instance)`: the class's fields set on an instance its parent
/// made.
unsafe fn initialize_instance(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let class = arg(args, argc, 0);
    if is_obj(class) {
        if let Some((init, _, _)) = vm.own(class, vm.init_atom) {
            let init = *init;
            vm.call(init, arg(args, argc, 1), &[])?;
        }
    }
    Ok(arg(args, argc, 1))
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
            let name = vm.bytes(vm.atom_values[y]).to_vec();
            r!(a) = vm.error_ctor(&name);
        }
        NewClass => {
            // An error class: the constructor's record with a prototype
            // under the base's.
            let (ctor, base) = (r!(y), r!(z));
            if !is_kind(ctor, K_NATIVE) {
                return Err(vm.leaves_out("a class made by NewClass is left out"));
            }
            // The class is the permanent constructor; its prototype is the
            // realm's for the name, under `Error.prototype`.
            let _ = base;
            let name = vm.bytes(*ptr(ctor).add(3)).to_vec();
            vm.make_room(64)?;
            vm.error_proto(&name);
            r!(a) = vm.error_ctor(&name);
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
                    let known = vm.well_known(&vm.bytes(r!(z)).to_vec());
                    let s = known.unwrap_or_else(|| vm.new_symbol(r!(z)));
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
            r!(a) = if is_kind(v, K_ARR) && vm.plain_array_iteration(method) {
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
                return Err(vm.leaves_out("stepping an iterator that is not an array is left out"));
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
        SpreadObject => spread_into(vm, a, y)?,
        NewPromise => {
            r!(a) = vm.new_promise();
        }
        ResolvePromise | RejectPromise => {
            let (p, v) = (r!(a), r!(y));
            if op == ResolvePromise {
                vm.resolve_promise(p, v)?;
            } else {
                vm.settle(p, 2, v)?;
            }
        }
        PromiseThen => {
            // A reaction of the closure to the promise, answered as the
            // promise its result settles.
            let child = vm.new_promise();
            vm.scratch.push(child);
            let out = vm.react(r!(y), r!(z), UNDEF, child, UNDEF);
            let child = vm.scratch.pop().unwrap();
            out?;
            r!(a) = child;
        }
        QueueMicrotask => {
            let f = vm.regs.add(a);
            crate::promises::queue_microtask(vm, UNDEF, f, 1)?;
        }
        HostCall | CallBuiltin => {
            let v = crate::seam::host_call(vm, op == HostCall, y as u32, z, d)?;
            r!(a) = v;
        }
        _ => {
            let text = format!("the instruction {op:?} is left out");
            return Err(vm.leaves_out(&text));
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
        let frame_count = 1 << 16;
        let frames = alloc_words(5 * frame_count) as *mut Frame;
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
            allocations: 0,
            read_hits: 0,
            counting: false,
            pc: std::ptr::null_mut(),
            status: Status::Running,
            result: Box::into_raw(Box::new(UNDEF)),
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
            reflective: NATIVES
                .iter()
                .chain(crate::builtins::TABLE)
                .map(|n| REFLECTIVE.contains(&n.1))
                .collect(),
            requires: NATIVES
                .iter()
                .chain(crate::builtins::TABLE)
                .map(|n| {
                    if n.1.starts_with("Reflect.")
                        && n.1 != "Reflect.apply"
                        && n.1 != "Reflect.construct"
                    {
                        1
                    } else if n.1.starts_with("string.") {
                        2
                    } else {
                        0
                    }
                })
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
            init_atom: 0,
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
            frames_limit: frames.add(frame_count - 16),
            mem_checked: false,
            refused: false,
            left_out: String::new(),
            members: HashMap::new(),
            error_protos: vec![],
            jobs: vec![],
            regexps: vec![],
            regexp_index: HashMap::new(),
            raised: 0,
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
            random_seed: [0; 32],
            random_position: 0,
            work_carry: 0,
            reserved: 0,
            unpaid: 0,
            step_owed: false,
            gc_at: std::ptr::null_mut(),
            work: std::cell::Cell::new(0),
            peak_words: 0,
            vm_names: None,
            walked: 0,
            iteration_ids: (0, 0),
            iterator_proto_atom: u32::MAX,
            prim_protos: [UNDEF; 4],
            host: None,
            pending: vec![],
            next_request: 1,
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
        vm.init_atom = vm.atom(b"\0fields");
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
                source: UNDEF,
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
            dst: vm.result,
            closure: under,
            argc: 0,
        };
        // %IteratorPrototype% sits between Object.prototype and the
        // generators' prototype.
        let iterators = vm.collection_proto(b"Iterator");
        vm.set_proto(vm.generator_proto, iterators);
        vm
    }
    /// A built-in's record in the permanent area, which nothing moves, so
    /// code may hold its value.
    pub(crate) unsafe fn native_perm(&mut self, id: usize, name: u32) -> V {
        let shape = self.root_shape(self.function_proto, K_NATIVE, 0);
        let p = self.perm_top;
        assert!(p.add(4) <= self.perm_end, "permanent area full");
        self.perm_top = p.add(4);
        self.perm_pressure();
        *p = header(shape, K_NATIVE, 0, 0);
        *p.add(1) = UNDEF;
        *p.add(2) = int(id as i32);
        *p.add(3) = self.atom_values[name as usize];
        obj(p)
    }
    pub unsafe fn native_object(&mut self, id: usize, name: u32) -> V {
        let shape = self.root_shape(self.function_proto, K_NATIVE, 0);
        let p = self.alloc(4);
        *p = header(shape, K_NATIVE, 0, 0);
        *p.add(1) = UNDEF;
        *p.add(2) = int(id as i32);
        *p.add(3) = self.atom_values[name as usize];
        obj(p)
    }
    /// A well-known symbol: permanent, keyed by the atom the realm's own
    /// lookups use (`\0Symbol.iterator` and the rest).
    pub unsafe fn well_known(&mut self, name: &[u8]) -> Option<V> {
        const NAMES: &[&[u8]] = &[
            b"iterator",
            b"asyncIterator",
            b"hasInstance",
            b"toPrimitive",
            b"toStringTag",
            b"species",
            b"isConcatSpreadable",
            b"unscopables",
            b"match",
            b"matchAll",
            b"replace",
            b"search",
            b"split",
        ];
        if !NAMES.contains(&name) {
            return None;
        }
        let mut key = b"\0Symbol.".to_vec();
        key.extend_from_slice(name);
        let atom = self.atom(&key);
        if let Some(&Some(v)) = self.members.get(&(WELL_KNOWN, atom)) {
            return Some(v);
        }
        let description = self.intern(&key[1..]);
        let p = self.perm_top;
        self.perm_top = p.add(2);
        *p = header(atom + 1, K_SYM, 0, 0);
        *p.add(1) = description;
        self.members.insert((WELL_KNOWN, atom), Some(strv(p)));
        Some(strv(p))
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
        // One record a name, wherever the program names it.
        let atom = self.atom(name);
        if let Some(&Some(v)) = self.members.get(&(GLOBALS, atom)) {
            return v;
        }
        let id = carried(name);
        let v = self.native_perm(
            if id != N_UNSUPPORTED {
                id
            } else {
                N_UNSUPPORTED
            },
            atom,
        );
        self.members.insert((GLOBALS, atom), Some(v));
        if crate::typed::type_of(name).is_some() {
            // Each typed array constructor inherits from %TypedArray%.
            let parent = self.core_global(b"TypedArray");
            self.set_proto(v, parent);
        }
        v
    }
    /// Whether an array's iteration is the realm's own: nothing has
    /// replaced the method on the array prototype.
    /// Whether an array with no own properties steps by index: the method
    /// a read of its `@@iterator` would find is `Array.prototype`'s own
    /// (or the built-in it answers by name), and that is plain.
    pub unsafe fn array_iterates_plainly(&mut self, a: V) -> Option<bool> {
        if *ptr(a) as u32 != self.array_shape {
            return None;
        }
        let at = self.iterator_atom;
        let method = match self.own(self.array_proto, at) {
            Some((slot, attrs, _)) if attrs & A_ACCESSOR == 0 => *slot,
            Some(_) => return None,
            None => return None,
        };
        Some(self.plain_array_iteration(method))
    }
    pub unsafe fn plain_array_iteration(&mut self, method: V) -> bool {
        if self.iteration_ids.0 == 0 {
            self.iteration_ids = (carried(b"array.values"), carried(b"arrayIterator.next"));
        }
        let (values, next_id) = self.iteration_ids;
        let builtin =
            |v: V, id: usize| is_kind(v, K_NATIVE) && as_int(*ptr(v).add(2)) as usize == id;
        if !builtin(method, values) {
            return false;
        }
        let proto = self.array_iterator_proto();
        let next = self.next_atom;
        match self.own(proto, next) {
            Some((slot, attrs, _)) if attrs & A_ACCESSOR == 0 => builtin(*slot, next_id),
            _ => false,
        }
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
        self.step_owed = false;
        self.work_carry = 0;
        self.reserved = 0;
        self.unpaid = 0;
        self.status = Status::Running;
        self.runner = self.fast;
        self.block_fuel = self.block_fuel_configured;
        let at = self.scratch.len();
        self.scratch.extend_from_slice(args);
        let from = self.scratch.as_mut_ptr().add(at);
        let result = self.result;
        let out = self.call_value(result, f, UNDEF, from, args.len(), false, self.halt);
        self.scratch.truncate(at);
        match out {
            Ok(next) => self.drive(next),
            Err(_) if self.status == Status::LeftOut => {}
            Err(v) => {
                self.status = Status::Thrown;
                self.thrown = v;
            }
        }
        if self.status == Status::Done && !self.jobs.is_empty() {
            // The call's own work is done: its microtasks run now.
            let answer = *self.result;
            self.scratch.push(answer);
            self.status = Status::Running;
            let drained = self.drain();
            let answer = self.scratch.pop().unwrap();
            match drained {
                Ok(()) => {
                    *self.result = answer;
                    self.status = Status::Done;
                }
                // A job's throw is the call's failure.
                Err(e) if self.status == Status::Running => {
                    self.status = Status::Thrown;
                    self.thrown = e;
                }
                Err(_) => {}
            }
        }
        match self.status {
            Status::Done => Ok(*self.result),
            Status::LeftOut => Err((Status::LeftOut, self.left_out.replace('\0', ""))),
            Status::Thrown => Err((Status::Thrown, self.describe_thrown(self.thrown))),
            s => Err((s, String::new())),
        }
    }
    /// A thrown value as text: a record by its own `message`, if it has one.
    pub unsafe fn describe_thrown(&mut self, v: V) -> String {
        if is_obj(v) && kind_of(ptr(v)) == K_OBJ {
            let m = self.atom(b"message");
            if let Some((slot, attrs, _)) = self.own(v, m) {
                if attrs & A_ACCESSOR == 0 {
                    return format!("[record] {}", self.describe(*slot));
                }
            }
        }
        self.describe(v)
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

/// Copies onto register `a`'s record the own enumerable properties of the
/// value in register `y`.
pub unsafe fn spread_into(vm: &mut Vm, a: usize, y: usize) -> Run<()> {
    let regs = vm.regs;
    macro_rules! r {
        ($i:expr) => {
            *regs.add($i)
        };
    }
    // Copies onto `a` the own enumerable properties of `y`.
    let from = r!(y);
    if is_obj(from) {
        let keys = vm.charged_keys(*ptr(from) as u32)?;
        for (i, (k, attrs)) in keys.into_iter().enumerate() {
            if attrs & A_HIDDEN != 0 {
                continue;
            }
            let v = if attrs & A_ACCESSOR != 0 {
                // A getter is called, its answer copied.
                let getter = *ptr(*vm.slot(ptr(r!(y)), i as u32)).add(2);
                if getter == UNDEF {
                    UNDEF
                } else {
                    let v = vm.call(getter, r!(y), &[])?;
                    // The call may have collected: the registers moved.
                    let regs = vm.regs;
                    let _ = regs;
                    v
                }
            } else {
                *vm.slot(ptr(r!(y)), i as u32)
            };
            vm.scratch.push(v);
            vm.make_room(64)?;
            let v = vm.scratch.pop().unwrap();
            let regs = vm.regs;
            vm.define(*regs.add(a), k, 0, v);
        }
        if kind_of(ptr(r!(y))) == K_ARR {
            return Err(vm.leaves_out("spreading an array into an object is left out"));
        }
    }
    Ok(())
}

/// Construction through classes with fields and no constructor of their
/// own: the nearest class with one constructs, then the fields of each
/// skipped class run on the record, the parent's first.
unsafe fn derived_with_fields(
    vm: &mut Vm,
    dst: *mut V,
    args: *mut V,
    argc: usize,
    ret: *mut u64,
) -> Run<*mut u64> {
    let at = vm.scratch.len();
    let mut target = arg(args, argc, 0);
    let mut inits = vec![];
    while is_kind(target, K_FUN)
        && *ptr(target) & (F_DERIVED << 40) != 0
        && *ptr(target).add(FUN_BODY) == vm.empty_body as u64
    {
        if let Some((init, _, _)) = vm.own(target, vm.init_atom) {
            inits.push(*init);
        }
        target = vm.proto_of(target);
    }
    vm.scratch.extend(inits.iter().rev());
    let n = inits.len();
    let mut all = vec![target, arg(args, argc, 1)];
    all.extend((2..argc).map(|i| *args.add(i)));
    let out = vm.construct_nested(&all).and_then(|o| {
        vm.scratch.push(o);
        for k in 0..n {
            let (f, o) = (vm.scratch[at + k], vm.scratch[at + n]);
            vm.call(f, o, &[])?;
        }
        Ok(vm.scratch[at + n])
    });
    vm.scratch.truncate(at);
    *dst = out?;
    let after = (*ret.sub(1) >> 32) as u32;
    vm.block_charge(after);
    Ok(ret)
}
