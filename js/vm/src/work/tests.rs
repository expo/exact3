use super::*;
use exact_js_builtins_core::{Group, Operation};
use exact_js_vm_api::bytecode::{BytecodeArtifact, Constant, Function, Op};
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
enum Case {
    StringEqual,
    ShapeLookup,
    ElementIndex,
    ArrayAt,
    DictionaryDelete,
    EnumerateKeys,
    ModuleNamespace,
    ImportOptions,
    ArgumentCount,
    DefineFields,
    NativeIterator,
    NewFunction,
    SpreadObject,
}

#[derive(Clone, Copy, Debug)]
enum Entry {
    Opcode(Op),
    Builtin(Group, Operation),
}

mod coverage;
use coverage::{BUILTINS, OPCODES};

struct Local;
impl Host for Local {
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected host call")
    }

    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request")
    }
}

fn fixture(entry: Entry, case: Case, size: usize) -> (Realm, Vec<V>, V) {
    let mut r = Realm::new(Limits::default(), SessionInputs::default());
    let mut f = Function::new("run", 4);
    let mut constants = vec![];
    let mut shapes: Vec<Vec<u32>> = vec![];
    let name = vec![b'8'; size];
    let (args, want) = match case {
        Case::StringEqual => {
            let x = r.text(&name).unwrap();
            r.root(x).unwrap();
            let y = r.text(&name).unwrap();
            assert_ne!(x, y);
            r.root(y).unwrap();
            if let Entry::Opcode(op) = entry {
                f.emit(op, &[3, 0, 1]);
            }
            (vec![x, y], V::bool(true))
        }
        Case::ShapeLookup => {
            let id = r.transition(shape::ShapeId(0), &name).unwrap();
            let obj = r
                .record(K::Object, &[V::number(f64::from(id.0)), V::int(23)], None)
                .unwrap();
            r.root(obj).unwrap();
            match entry {
                Entry::Opcode(Op::HasProperty) => {
                    let key = r.text(&name).unwrap();
                    r.root(key).unwrap();
                    f.emit(Op::HasProperty, &[3, 1, 0]);
                    (vec![obj, key], V::bool(true))
                }
                Entry::Opcode(Op::GetSuper) => {
                    let key = r.text(&name).unwrap();
                    r.root(key).unwrap();
                    f.emit(Op::GetSuper, &[3, 0, 1, 0]);
                    (vec![obj, key], V::int(23))
                }
                Entry::Opcode(Op::GetProp) => {
                    f.sites = 1;
                    constants.push(Constant::String(name));
                    f.emit(Op::GetProp, &[3, 0, 0, 0]);
                    (vec![obj], V::int(23))
                }
                _ => unreachable!(),
            }
        }
        Case::ElementIndex => {
            let array = r.record(K::Array, &[V::int(23)], None).unwrap();
            r.root(array).unwrap();
            let key = r.text(&name).unwrap();
            r.root(key).unwrap();
            f.emit(Op::GetElem, &[3, 0, 1]);
            (vec![array, key], V::UNDEFINED)
        }
        Case::ArrayAt => {
            let mut values = vec![V::int(7); size];
            values[size - 1] = V::int(23);
            let array = r.record(K::Array, &values, None).unwrap();
            r.root(array).unwrap();
            (vec![array, V::int(-1)], V::int(23))
        }
        Case::DictionaryDelete | Case::EnumerateKeys => {
            let obj = dictionary(&mut r, size);
            r.root(obj).unwrap();
            match entry {
                Entry::Opcode(Op::DeleteProp) => {
                    constants.push(Constant::String(b"field-0000".to_vec()));
                    f.emit(Op::DeleteProp, &[3, 0, 0]);
                    (vec![obj], V::bool(true))
                }
                Entry::Opcode(Op::DeleteElem) => {
                    let key = r.text(b"field-0000").unwrap();
                    r.root(key).unwrap();
                    f.emit(Op::DeleteElem, &[3, 0, 1]);
                    (vec![obj, key], V::bool(true))
                }
                Entry::Builtin(_, Operation::GetOwnPropertySymbols) => (vec![obj], V::number(0.)),
                Entry::Builtin(..) => (vec![obj], V::number(size as f64)),
                _ => unreachable!(),
            }
        }
        Case::ModuleNamespace => {
            let registry = r.empty_object().unwrap();
            r.state.globals.resize(6, V::UNDEFINED);
            r.state.globals[4] = registry;
            let mut args = Vec::new();
            for i in 0..size {
                let name = r.text(format!("export{i}").as_bytes()).unwrap();
                r.root(name).unwrap();
                args.extend([name, V::int(5)]);
            }
            f.reg_count = (args.len() + 4) as u32;
            f.emit(Op::NewModuleNamespace, &[3, 0, args.len() as u32]);
            (args, V::number(size as f64))
        }
        // A function that reads its own argument count, called with `size`
        // arguments: the helper reads the calling frame.
        Case::ArgumentCount => {
            let (target, out) = (size as u32 + 1, size as u32 + 2);
            f.reg_count = size as u32 + 4;
            constants.push(Constant::String(b"\0argumentCount".to_vec()));
            f.emit(Op::CoreGlobal, &[target, 0]);
            f.emit(Op::Call, &[out, target, out, 0]);
            f.emit(Op::Return, &[out]);
            // The first register is the receiver, which the count excludes.
            let mut args = vec![V::int(7); size + 1];
            args[0] = V::UNDEFINED;
            (args, V::number(size as f64))
        }
        // One instruction defining `size` fields on an empty object.
        Case::DefineFields => {
            let object = r.empty_object().unwrap();
            r.root(object).unwrap();
            for i in 0..size {
                constants.push(Constant::String(format!("field-{i:04}").into_bytes()));
            }
            shapes.push((0..size as u32).collect());
            f.reg_count = size as u32 + 4;
            f.emit(Op::DefineFields, &[0, 0, 1, size as u32]);
            let mut args = vec![V::int(7); size + 1];
            args[0] = object;
            (args, V::int(7))
        }
        // The question asked of two values that are no iterator and no method.
        Case::NativeIterator => {
            f.emit(Op::NativeIterator, &[3, 0, 1]);
            (vec![V::int(7), V::int(7)], V::bool(false))
        }
        // One instruction copying an ordinary object of `size` properties.
        Case::SpreadObject => {
            let source = r.empty_object().unwrap();
            r.root(source).unwrap();
            for i in 0..size {
                r.named(source, format!("field-{i:04}").as_bytes(), V::int(7))
                    .unwrap();
            }
            let target = r.empty_object().unwrap();
            r.root(target).unwrap();
            f.emit(Op::SpreadObject, &[1, 0]);
            (vec![source, target, V::int(7), V::int(7)], V::int(7))
        }
        // A function of no captures, made with its name, length and source.
        Case::NewFunction => {
            let text = r.text(b"f").unwrap();
            r.root(text).unwrap();
            f.reg_count = 5;
            f.emit(Op::NewFunction, &[4, 0, 0, 4]);
            (vec![text, V::int(0), text, V::bool(false)], V::bool(false))
        }
        Case::ImportOptions => {
            let attrs = dictionary(&mut r, size);
            r.root(attrs).unwrap();
            for slot in 1..=size {
                r.set_flags(attrs, slot * 2, descriptors::WRITE).unwrap();
            }
            let options = r.empty_object().unwrap();
            r.root(options).unwrap();
            r.named(options, b"with", attrs).unwrap();
            f.emit(Op::CheckImportOptions, &[0]);
            (vec![options], V::UNDEFINED)
        }
    };
    f.emit(Op::Return, &[3]);
    let mut a = BytecodeArtifact::new(vec![f]);
    a.constants = constants;
    a.shapes = shapes;
    // Install verified code before holding temporary operand roots.
    let program = Realm::verify_bytecode(&a.encode()).unwrap();
    if matches!(case, Case::DefineFields) {
        r.constant_strings = program.0.empty_string_cache();
    }
    r.state.program = Some(program);
    (r, args, want)
}

fn dictionary(r: &mut Realm, size: usize) -> V {
    let mut words = vec![V::number(f64::from(u32::MAX))];
    for i in 0..size {
        let key = r.text(format!("field-{i:04}").as_bytes()).unwrap();
        r.root(key).unwrap();
        words.extend([key, V::int(7)]);
    }
    r.record(K::Object, &words, None).unwrap()
}

fn measure(
    entry: Entry,
    case: Case,
    size: usize,
    fuel: u64,
    seed: bool,
) -> (Run<V>, V, Reading, u64) {
    let (mut r, args, expected) = fixture(entry, case, size);
    let before = matches!(case, Case::DictionaryDelete)
        .then(|| r.state.heap.bytes(args[0]).unwrap().to_vec());
    r.remaining = fuel;
    let start = r.state.fuel;
    r.work_reading.set(Some(Reading {
        start,
        ..Reading::default()
    }));
    let time = Instant::now();
    let result = match entry {
        Entry::Builtin(group, op) if matches!(case, Case::ArrayAt) => (|| {
            if seed {
                r.dense_array(args[0])?;
            }
            r.core_call((group, op), args[0], &args[1..], &mut Local)
        })(),
        Entry::Builtin(..) if matches!(case, Case::ArgumentCount) => {
            r.run(0, V::UNDEFINED, &args, &mut Local)
        }
        Entry::Builtin(group, op) => r
            .core_call((group, op), V::UNDEFINED, &args, &mut Local)
            .and_then(|answer| {
                if matches!(case, Case::EnumerateKeys) {
                    r.array_length(answer).map(|len| V::number(len as f64))
                } else {
                    Ok(answer)
                }
            }),
        Entry::Opcode(_) => r
            .run(0, V::UNDEFINED, &args, &mut Local)
            .and_then(|answer| {
                if matches!(case, Case::ModuleNamespace) {
                    r.state
                        .heap
                        .bytes(answer)
                        .map(|bytes| V::number((bytes.len() / 16 - 1) as f64))
                } else {
                    Ok(answer)
                }
            }),
    };
    if fuel == 1 {
        if let Some(before) = before {
            assert_eq!(r.state.heap.bytes(args[0]).unwrap(), before);
        }
    }
    let reading = r.work_reading.get().unwrap();
    let spent = r.state.fuel - start;
    println!(
        "{case:?} {entry:?} size={size} budget={fuel} work={} fuel={spent} unpaid={} batch={} time={:?} result={result:?}",
        reading.work,
        reading.unpaid,
        reading.batch,
        time.elapsed()
    );
    (result, expected, reading, spent)
}

fn bounded_at(reading: Reading, fuel: u64) -> bool {
    reading.work <= 8 && fuel <= 8
}

#[test]
fn seeded_operations_pay_before_work() {
    let mut failures = Vec::new();
    let instructions = Op::ALL.iter().filter_map(|&op| {
        OPCODES
            .iter()
            .find(|&(candidate, _)| op == *candidate)
            .map(|&(_, case)| (Entry::Opcode(op), case))
    });
    let builtins = (0..=u16::MAX)
        .filter_map(exact_js_builtins_core::identity)
        .filter_map(|(group, op)| {
            BUILTINS
                .iter()
                .find(|&(g, o, _)| *g == group && *o == op)
                .map(|&(_, _, case)| (Entry::Builtin(group, op), case))
        });
    let mut exercised = 0;
    for (entry, case) in instructions.chain(builtins) {
        exercised += 1;
        let sizes = match case {
            Case::StringEqual | Case::ShapeLookup | Case::ElementIndex => [768, 6144],
            Case::DictionaryDelete
            | Case::EnumerateKeys
            | Case::ModuleNamespace
            | Case::ImportOptions
            | Case::ArrayAt
            | Case::ArgumentCount
            | Case::DefineFields
            | Case::NativeIterator
            | Case::NewFunction
            | Case::SpreadObject => [16, 128],
        };
        for size in sizes {
            let (result, expected, reading, spent) = measure(entry, case, size, 1_000_000, false);
            let enough = match case {
                Case::ArrayAt | Case::ArgumentCount | Case::NativeIterator | Case::NewFunction => {
                    bounded_at(reading, spent)
                }
                Case::ElementIndex => true,
                _ => reading.work >= size as u64,
            };
            if result != Ok(expected)
                || !enough
                || reading.unpaid != 0
                || reading.work > WORK_PER_FUEL * spent
                || reading.batch > 4096
            {
                failures.push((entry, size, result, reading, spent));
            }
            let budget = u64::from(!matches!(
                case,
                Case::ArrayAt | Case::ArgumentCount | Case::NativeIterator | Case::NewFunction
            ));
            let (stopped, _, refused, _) = measure(entry, case, size, budget, false);
            if stopped != Err(Failure::Limit(LimitKind::Fuel)) || refused.unpaid != 0 {
                failures.push((entry, size, stopped, refused, 1));
            }
        }
    }
    assert_eq!(exercised, OPCODES.len() + BUILTINS.len());
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn seeded_array_at_refuses_a_retained_array_scan() {
    let entry = Entry::Builtin(Group::Array, Operation::At);
    for retained in [16, 128] {
        let (answer, expected, reading, fuel) =
            measure(entry, Case::ArrayAt, retained, 1_000_000, true);
        assert_eq!(answer, Ok(expected));
        assert!(!bounded_at(reading, fuel), "the seed must exceed the bound");
    }
}

#[test]
fn seeded_a_late_debit_cannot_cover_work_already_done() {
    let mut r = Realm::new(Limits::default(), SessionInputs::default());
    for units in [32, 256] {
        let start = r.state.fuel;
        r.work_reading.set(Some(Reading {
            start,
            ..Reading::default()
        }));
        observe(&r.work_reading, r.state.fuel, units);
        r.spend(units as u64).unwrap();
        let reading = r.work_reading.get().unwrap();
        assert!(reading.work <= (r.state.fuel - start) * WORK_PER_FUEL);
        assert_eq!(reading.unpaid, units as u64);
    }
}

#[test]
fn parsing_index_digits_has_constant_cost_for_long_keys() {
    let mut r = Realm::new(Limits::default(), SessionInputs::default());
    for size in [1, 8, 768, 6144] {
        r.remaining = 1_000_000;
        let key = r.text(&vec![b'8'; size]).unwrap();
        r.root(key).unwrap();
        let start = r.state.fuel;
        let time = Instant::now();
        r.work_reading.set(Some(Reading {
            start,
            ..Reading::default()
        }));
        let result = r.element_index(key).unwrap();
        let measured = r.work_reading.get().unwrap();
        println!(
            "IndexDigits size={size} work={} fuel={} time={:?}",
            measured.work,
            r.state.fuel - start,
            time.elapsed()
        );
        assert_eq!(measured.unpaid, 0);
        assert_eq!(measured.work, if size <= 10 { size as u64 } else { 0 });
        assert_eq!(
            result,
            match size {
                1 => Some(8),
                8 => Some(88_888_888),
                _ => None,
            }
        );
    }
}

#[test]
fn collection_charges_the_declared_mark_stack_reserve() {
    for cells in [64, 512] {
        let limits = Limits {
            heap_bytes: 72 << 10,
            ..Limits::default()
        };
        let mut r = Realm::new(limits, SessionInputs::default());
        let mut refs = Vec::with_capacity(cells);
        for _ in 0..cells {
            let cell = r.record(K::Cell, &[V::int(1)], None).unwrap();
            r.root(cell).unwrap();
            refs.push(cell);
        }
        let root = r.record(K::Array, &refs, None).unwrap();
        r.roots.clear();
        r.root(root).unwrap();
        let measure = |r: &mut Realm, seeded: bool| {
            let before = r.state.fuel;
            let t = Instant::now();
            if seeded {
                r.collect_with_reserve(&[], None, r.mark_stack.capacity())
                    .unwrap();
            } else {
                r.collect().unwrap();
            }
            let fuel = r.state.fuel - before;
            println!(
                "MarkStack cells={cells} capacity={} fuel={fuel} time={:?}",
                r.mark_stack.capacity(),
                t.elapsed()
            );
            fuel
        };
        let first = measure(&mut r, false);
        r.mark_stack
            .reserve(cells + gc::mark_reserve(limits.heap_bytes));
        assert_eq!(measure(&mut r, false), first);
        if cells > gc::mark_reserve(limits.heap_bytes) {
            assert_ne!(measure(&mut r, true), first);
        }
    }
}

/// The argument-count helper reads the frame that calls it; with none it
/// refuses rather than answer zero.
#[test]
fn an_argument_count_with_no_calling_frame_is_refused() {
    let mut r = Realm::new(Limits::default(), SessionInputs::default());
    let answer = r.core_call(
        (Group::Global, Operation::ArgumentCount),
        V::UNDEFINED,
        &[],
        &mut Local,
    );
    assert!(answer.is_err(), "{answer:?}");
}
