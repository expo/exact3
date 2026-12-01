//! Classes and generator functions as the compiler's helpers make them:
//! a class's constructor record and prototype, its methods (a private
//! method named by its private name), and a generator function's own
//! prototype.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}

/// `(constructor, parent, name)`: the constructor's own record becomes the
/// class, with a prototype object under the parent's.
pub unsafe fn class_definition(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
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
pub unsafe fn class_method(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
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
    let atom = crate::forms::key_atom(vm, key)?;
    if arg(args, argc, 4) != int(2) && is_obj(arg(args, argc, 0)) {
        // A method may not replace a member that is not configurable: a
        // static named `prototype`.
        if let Some((_, attrs, _)) = vm.own(arg(args, argc, 0), atom) {
            if attrs & A_FIXED != 0 {
                return Err(vm.type_error("redefining a property that is not configurable"));
            }
        }
    }
    let owner = if arg(args, argc, 4) == int(2) {
        owner
    } else {
        arg(args, argc, 0)
    };
    if kind != int(0) {
        let at = vm.scratch.len();
        vm.scratch.extend_from_slice(&[owner, f]);
        let out = vm.define_accessor(at, atom, at + 1, kind == int(1), false);
        let f = vm.scratch[at + 1];
        vm.scratch.truncate(at);
        return out.map(|_| f);
    }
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
/// `(function, asynchronous)`: a generator function gets its own
/// `prototype`, under %GeneratorPrototype% or %AsyncGeneratorPrototype%,
/// which its generators take; `(function)` alone, an async function, is
/// its closure.
pub unsafe fn generator_function(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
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
