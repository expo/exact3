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
    NewFunction,
    DefineFields,
    ClassFields,
    ArrayIterator,
    NativeIterator,
    SpreadObject,
    Step,
    SpreadProxy,
    SpreadString,
    SpreadHoles,
    SpreadSparse,
    FieldsFrozen,
    FieldsSealed,
    FieldsProxy,
    StepMutated,
    NewFunctionFrame,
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
    // What the fixture builds is not read.
    r.remaining = 1 << 40;
    let mut f = Function::new("run", 4);
    let mut constants = vec![];
    let mut shapes: Vec<Vec<u32>> = vec![];
    let mut functions = vec![];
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
            r.state.sync_tables_charge();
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
        // One instruction defining `size` fields on an object with none:
        // a literal's named properties, or a class's fields on an instance.
        Case::DefineFields | Case::ClassFields => {
            let object = if matches!(case, Case::ClassFields) {
                r.instance(V::NULL).unwrap()
            } else {
                r.empty_object().unwrap()
            };
            r.root(object).unwrap();
            for i in 0..size {
                constants.push(Constant::String(format!("field-{i:04}").into_bytes()));
            }
            shapes.push((0..size as u32).collect());
            f.reg_count = size as u32 + 4;
            f.emit(Op::DefineFields, &[0, 0, 1, size as u32]);
            f.emit(Op::Move, &[3, 1]);
            let mut args = vec![V::int(7); size + 1];
            args[0] = object;
            (args, V::int(7))
        }
        // The iterator of an array of `size` elements, made without a call;
        // then the question whether the engine steps it.
        Case::ArrayIterator | Case::NativeIterator => {
            let array = r.record(K::Array, &vec![V::int(7); size], None).unwrap();
            r.root(array).unwrap();
            let values = V::builtin("array", b"values").unwrap();
            let next = V::builtin("iterator", b"next").unwrap();
            f.emit(Op::ArrayIterator, &[3, 0, 1]);
            if matches!(case, Case::ArrayIterator) {
                f.emit(Op::IsObject, &[3, 3]);
            } else {
                f.emit(Op::NativeIterator, &[3, 3, 2]);
            }
            (vec![array, values, next], V::bool(true))
        }
        // One instruction copying an ordinary object of `size` properties
        // onto an object with none.
        Case::SpreadObject => {
            let source = r.empty_object().unwrap();
            r.root(source).unwrap();
            let target = r.empty_object().unwrap();
            r.root(target).unwrap();
            for i in 0..size {
                r.named(source, format!("field-{i:04}").as_bytes(), V::int(7))
                    .unwrap();
            }
            f.emit(Op::SpreadObject, &[1, 0]);
            (vec![source, target, V::int(7), V::int(7)], V::int(7))
        }
        // A spread from a source the instruction copies through the general
        // code: a proxy of an object of `size` properties, a string of `size`
        // characters, an array of `size` elements between holes, and one of
        // `size` elements whose storage is a dictionary.
        Case::SpreadProxy | Case::SpreadString | Case::SpreadHoles | Case::SpreadSparse => {
            let source = match case {
                Case::SpreadProxy => {
                    let inner = r.empty_object().unwrap();
                    r.root(inner).unwrap();
                    for i in 0..size {
                        r.named(inner, format!("field-{i:04}").as_bytes(), V::int(7))
                            .unwrap();
                    }
                    let handler = r.empty_object().unwrap();
                    r.root(handler).unwrap();
                    r.new_proxy(inner, handler).unwrap()
                }
                Case::SpreadString => r.text(&name).unwrap(),
                Case::SpreadHoles => {
                    let values: Vec<V> = (0..2 * size)
                        .map(|i| if i % 2 == 0 { V::HOLE } else { V::int(7) })
                        .collect();
                    r.record(K::Array, &values, None).unwrap()
                }
                _ => {
                    let mut words = vec![V::number((4 * size) as f64)];
                    for i in 0..size {
                        words.extend([V::int(4 * i as i32 + 1), V::int(7)]);
                    }
                    let array = r.record(K::Array, &words, None).unwrap();
                    r.state.heap.entry_mut(array).unwrap().elements = ElementKind::Dictionary;
                    array
                }
            };
            r.root(source).unwrap();
            let target = r.empty_object().unwrap();
            r.root(target).unwrap();
            f.emit(Op::SpreadObject, &[1, 0]);
            (vec![source, target, V::int(7), V::int(7)], V::int(7))
        }
        // A run of `size` fields on an object that takes them one by one: a
        // frozen or sealed object, where the first throws, and a proxy.
        Case::FieldsFrozen | Case::FieldsSealed | Case::FieldsProxy => {
            let plain = r.empty_object().unwrap();
            r.root(plain).unwrap();
            let object = match case {
                Case::FieldsProxy => {
                    let handler = r.empty_object().unwrap();
                    r.root(handler).unwrap();
                    r.new_proxy(plain, handler).unwrap()
                }
                _ => r
                    .set_integrity(plain, matches!(case, Case::FieldsFrozen), true)
                    .unwrap(),
            };
            r.root(object).unwrap();
            for i in 0..size {
                constants.push(Constant::String(format!("field-{i:04}").into_bytes()));
            }
            shapes.push((0..size as u32).collect());
            f.reg_count = size as u32 + 4;
            f.emit(Op::DefineFields, &[0, 0, 1, size as u32]);
            f.emit(Op::Move, &[3, 1]);
            let mut args = vec![V::int(7); size + 1];
            args[0] = object;
            (args, V::int(7))
        }
        // One step of a map's iterator after the map was compacted under it,
        // so the step searches for its place among `2 * size` rows whose
        // order has gaps.
        Case::StepMutated => {
            let map = r
                .collection_new(Operation::NewMap, V::UNDEFINED, &mut Local)
                .unwrap();
            r.root(map).unwrap();
            for i in 0..4 * size {
                r.insert_row(map, V::int(i as i32), V::int(i as i32))
                    .unwrap();
            }
            let delete = |r: &mut Realm, key: usize| {
                let deleted = r
                    .collection_method(Operation::Delete, map, &[V::int(key as i32)], &mut Local)
                    .unwrap();
                assert_eq!(deleted, V::bool(true));
            };
            for key in (0..2 * size).step_by(2) {
                delete(&mut r, key);
            }
            // Deleting from the end until fewer than half the rows are left
            // compacts the table.
            for key in (3 * size - 1..4 * size).rev() {
                delete(&mut r, key);
            }
            let at = 3 * size as i32 - 2;
            let iterator = r
                .record(K::Iterator, &[map, V::int(1), V::int(at)], None)
                .unwrap();
            r.root(iterator).unwrap();
            f.emit(Op::IteratorStep, &[3, 0, 1, 2]);
            (vec![iterator, V::int(0), V::UNDEFINED], V::int(at))
        }
        // A function of `size` captures made in a frame of its own, called
        // with them, from the second register of its window.
        Case::NewFunctionFrame => {
            let text = r.text(b"f").unwrap();
            r.root(text).unwrap();
            let mut maker = Function::new("", size as u32 + 4);
            maker.emit(Op::NewFunction, &[0, 2, 1, size as u32 + 2, 1]);
            maker.emit(Op::Return, &[0]);
            let mut made = Function::new("", 1);
            made.upvalues = size as u32;
            made.emit(Op::Return, &[0]);
            functions.extend([maker, made]);
            let callee = size as u32 + 6;
            f.reg_count = size as u32 + 8;
            f.emit(Op::NewFunction, &[callee, 1, 0, 2, 0]);
            f.emit(Op::Call, &[3, callee, 2, size as u32 + 3]);
            let mut args = vec![V::int(7); size + 5];
            args[..3].fill(text);
            args[size + 3..].fill(text);
            let words = size + 1 + functions::FUNCTION_FIELDS;
            (args, V::number(words as f64))
        }
        // A function of `size` captures made from them, its name and its
        // source: the answer is the words of its record.
        Case::NewFunction => {
            let text = r.text(b"f").unwrap();
            r.root(text).unwrap();
            // A function with no name is no export.
            let mut made = Function::new("", 1);
            made.upvalues = size as u32;
            made.emit(Op::Return, &[0]);
            functions.push(made);
            f.reg_count = (size as u32 + 2).max(4);
            f.emit(Op::NewFunction, &[3, 1, 0, size as u32 + 2, 1]);
            let mut args = vec![V::int(7); size + 2];
            args[size..].fill(text);
            let words = size + 1 + functions::FUNCTION_FIELDS;
            (args, V::number(words as f64))
        }
        // One step of a set's iterator past `size` deleted rows to the
        // first row that is left.
        Case::Step => {
            let set = r
                .collection_new(Operation::NewSet, V::UNDEFINED, &mut Local)
                .unwrap();
            r.root(set).unwrap();
            for i in 0..2 * size {
                r.insert_row(set, V::int(i as i32), V::int(i as i32))
                    .unwrap();
            }
            for i in 0..size {
                let deleted = r
                    .collection_method(Operation::Delete, set, &[V::int(i as i32)], &mut Local)
                    .unwrap();
                assert_eq!(deleted, V::bool(true));
            }
            let iterator = r
                .record(K::Iterator, &[set, V::int(1), V::int(0)], None)
                .unwrap();
            r.root(iterator).unwrap();
            f.emit(Op::IteratorStep, &[3, 0, 1, 2]);
            (vec![iterator, V::int(0), V::UNDEFINED], V::int(size as i32))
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
    functions.insert(0, f);
    let mut a = BytecodeArtifact::new(functions);
    a.constants = constants;
    a.shapes = shapes;
    // Install verified code before holding temporary operand roots.
    let program = Realm::verify_bytecode(&a.encode()).unwrap();
    for fields in &program.0.shapes {
        let mut shape = shape::ShapeId(0);
        for &k in fields {
            let verify::Literal::String(bytes) = &program.0.constants[k as usize] else {
                unreachable!()
            };
            shape = r.transition(shape, bytes).unwrap();
        }
        r.state.layouts.push(shape);
    }
    r.constant_strings = program.0.empty_string_cache();
    r.state.program = Some(program);
    r.state.sync_tables_charge();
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
    let read = SIZED.iter().any(|(_, sized, _)| *sized as u8 == case as u8)
        || PATHS.iter().any(|(_, path, _)| *path as u8 == case as u8);
    if seed && read {
        r.seed(counts::Seed::WorkUnpaid);
    }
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
                let words = |bytes: &[u8]| bytes.len() / 8;
                match case {
                    Case::ModuleNamespace => r
                        .state
                        .heap
                        .bytes(answer)
                        .map(|bytes| V::number((words(bytes) / 2 - 1) as f64)),
                    Case::NewFunction | Case::NewFunctionFrame => r
                        .state
                        .heap
                        .bytes(answer)
                        .map(|bytes| V::number(words(bytes) as f64)),
                    _ => Ok(answer),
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
        "{case:?} {entry:?} size={size} budget={fuel} work={} done={} fuel={spent} unpaid={} batch={} time={:?} result={result:?}",
        reading.work,
        reading.done,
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
            | Case::NewFunction
            | Case::ArrayIterator
            | Case::NativeIterator
            | Case::SpreadObject => [16, 128],
            // A run holds at most 64 fields.
            Case::DefineFields => [16, 64],
            Case::ClassFields
            | Case::Step
            | Case::SpreadProxy
            | Case::SpreadString
            | Case::SpreadHoles
            | Case::SpreadSparse
            | Case::FieldsFrozen
            | Case::FieldsSealed
            | Case::FieldsProxy
            | Case::StepMutated
            | Case::NewFunctionFrame => unreachable!("read by the size law alone"),
        };
        for size in sizes {
            let (result, expected, reading, spent) = measure(entry, case, size, 1_000_000, false);
            let enough = match case {
                Case::ArrayAt
                | Case::ArgumentCount
                | Case::ArrayIterator
                | Case::NativeIterator => bounded_at(reading, spent),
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
                Case::ArrayAt | Case::ArgumentCount | Case::ArrayIterator | Case::NativeIterator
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

/// The instructions whose work grows with a size, and the sizes read: a
/// function's captures, the fields of a literal's or a class's run, the
/// properties a spread copies, and the rows one step of the engine visits.
/// A run and a shaped source hold at most 64; captures take the record
/// laid out without a vector (8) and the vector, pass one batch and reach
/// the most a verified function has; each row a step visits is a batch of
/// its own.
const SIZED: &[(Op, Case, &[usize])] = &[
    (
        Op::NewFunction,
        Case::NewFunction,
        &[8, 16, 128, 5000, 65_533],
    ),
    (Op::DefineFields, Case::DefineFields, &[16, 64]),
    (Op::DefineFields, Case::ClassFields, &[16, 64]),
    (Op::SpreadObject, Case::SpreadObject, &[16, 64]),
    (Op::IteratorStep, Case::Step, &[16, 128, 512]),
];

/// What the size law refuses in a case's readings with an ample budget and
/// with a budget of 1: work of at least the size is done and was paid for
/// before it was done, in batches of at most 4,096, and a budget of 1 stops
/// the instruction with nothing done beyond what that unit covers.
fn size_law(op: Op, case: Case, size: usize, seed: bool) -> Vec<String> {
    let mut refused = vec![];
    let entry = Entry::Opcode(op);
    let (result, expected, reading, spent) = measure(entry, case, size, 1 << 40, seed);
    // Work is metered, or each unit of it costs a unit of fuel, as a row a
    // step visits does.
    let paid = reading.work.max(spent);
    let size = size as u64;
    // A frozen or sealed object refuses the run's first field; a step
    // searches its place in steps of halves.
    let (answer, need) = match case {
        Case::FieldsFrozen | Case::FieldsSealed => (matches!(result, Err(Failure::Thrown(_))), 1),
        Case::StepMutated => (result == Ok(expected), size.ilog2() as u64),
        _ => (result == Ok(expected), size),
    };
    for (holds, what) in [
        (answer, "answer"),
        (reading.done >= need, "work done"),
        (paid >= need, "work paid"),
        (reading.unpaid == 0, "unpaid"),
        (reading.batch <= BATCH, "batch"),
    ] {
        if !holds {
            refused.push(format!("{case:?} {size}: {what}"));
        }
    }
    let (stopped, _, reading, _) = measure(entry, case, size as usize, 1, seed);
    if stopped != Err(Failure::Limit(LimitKind::Fuel)) || reading.unpaid != 0 {
        refused.push(format!("{case:?} {size}: budget of 1"));
    }
    // A budget that pays for the first batch alone, with a slack of 64 the
    // rest outweighs: the instruction stops, holding no more host memory
    // than twice what it has paid for.
    let slack = 64;
    if size > BATCH as u64 + WORK_PER_FUEL * slack
        && matches!(case, Case::NewFunction | Case::NewFunctionFrame)
    {
        let budget = BATCH as u64 / WORK_PER_FUEL + slack;
        let (stopped, _, reading, _) = measure(entry, case, size as usize, budget, seed);
        if stopped != Err(Failure::Limit(LimitKind::Fuel)) || reading.held as u64 > 2 * BATCH as u64
        {
            refused.push(format!(
                "{case:?} {size}: holds {} words for one batch",
                reading.held
            ));
        }
    }
    refused
}

/// The law holds at `size`, and refuses the instruction with its payment
/// removed (the seed) where its own unit of fuel does not cover the work.
fn sized(op: Op, case: Case, size: usize) {
    assert_eq!(size_law(op, case, size, false), Vec::<String>::new());
    let refused = size_law(op, case, size, true);
    assert!(
        size as u64 <= WORK_PER_FUEL || refused.iter().any(|r| r.ends_with("unpaid")),
        "{case:?} {size}: {refused:?}"
    );
}

/// The general paths of the sized instructions, at the sizes read: a
/// spread from a proxy, a string, an array with holes and a sparse array; a
/// run of fields on a frozen, a sealed and a proxy object; a step of a map's
/// iterator after the map was compacted under it; a function made from the
/// captures of a frame of its own. Where nothing but the instruction's own
/// payment covers the work, the law refuses the instruction with that
/// payment removed.
const PATHS: &[(Op, Case, bool)] = &[
    (Op::SpreadObject, Case::SpreadProxy, false),
    (Op::SpreadObject, Case::SpreadString, false),
    (Op::SpreadObject, Case::SpreadHoles, false),
    (Op::SpreadObject, Case::SpreadSparse, true),
    (Op::DefineFields, Case::FieldsFrozen, false),
    (Op::DefineFields, Case::FieldsSealed, false),
    (Op::DefineFields, Case::FieldsProxy, false),
    (Op::IteratorStep, Case::StepMutated, true),
    (Op::NewFunction, Case::NewFunctionFrame, true),
];

fn path(op: Op, case: Case, size: usize, own: bool) {
    if own {
        sized(op, case, size);
    } else {
        assert_eq!(size_law(op, case, size, false), Vec::<String>::new());
    }
}

#[test]
fn seeded_sized_instructions_pay_for_their_size_before_the_work() {
    for &(op, case, sizes) in SIZED {
        for &size in sizes {
            sized(op, case, size);
        }
    }
    for &(op, case, own) in PATHS {
        // A run holds at most 64 fields. A spread through the general code
        // grows its target as a dictionary, which the base pays for in
        // single payments past a batch from 1,024 properties, and searches
        // at each insertion (`dictionary-append-fuel` in
        // `js/vm/awaited.toml`).
        // A map is built by probes that read the table word by word up to
        // where they look, so the compacted map is kept small.
        let sizes: &[usize] = match op {
            Op::DefineFields | Op::SpreadObject => &[16, 64],
            Op::IteratorStep => &[16, 128],
            _ => &[16, 5000],
        };
        for &size in sizes {
            path(op, case, size, own);
        }
    }
}

/// The long pass, hourly: the law at every size from 1 to 64 for each
/// instruction; for a function also on both sides of every batch of
/// captures and at a stride to the most a verified function has; for a
/// step also past 1,000 and 5,000 rows. A spread from a source no shape
/// names is copied by the general code, which pays for every key it finds:
/// the law holds there, and the instruction has no payment of its own to
/// remove.
#[test]
#[ignore = "the long pass has its own hourly row"]
fn sized_instructions_pay_for_their_size_at_every_size() {
    for &(op, case, _) in SIZED {
        let more: Vec<usize> = match case {
            Case::NewFunction => (1..=15)
                .flat_map(|b| [b * BATCH - 1, b * BATCH, b * BATCH + 1])
                .chain((509..65_533).step_by(509))
                .chain([65_533])
                .collect(),
            Case::Step => vec![1_000, 5_000],
            _ => vec![],
        };
        for size in (1..=64).chain(more) {
            sized(op, case, size);
        }
    }
    for size in [65, 128, 1_000] {
        let refused = size_law(Op::SpreadObject, Case::SpreadObject, size, false);
        assert_eq!(refused, Vec::<String>::new());
    }
    for &(op, case, own) in PATHS {
        let started = Instant::now();
        let more: &[usize] = match op {
            Op::DefineFields => &[],
            Op::SpreadObject | Op::IteratorStep => &[1_000],
            _ => &[1_000, 20_000],
        };
        for size in (1..=64).chain(more.iter().copied()) {
            // A compacted map's search needs rows enough to have halves.
            // The instructions before a sized one, as the call of the
            // function that makes one, give credit that small sizes fit in.
            if case as u8 != Case::StepMutated as u8 || size >= 4 {
                path(op, case, size, own && size > 32);
            }
        }
        println!("{case:?} at length: {:?}", started.elapsed());
    }
}

/// A run of fields is one batch: the verifier refuses one of more than 64,
/// and a run defined field by field roots each name only while its field
/// is defined.
#[test]
fn a_run_of_fields_is_one_batch_and_keeps_no_root() {
    let run = |fields: u32| {
        let mut f = Function::new("run", fields + 4);
        f.emit(Op::DefineFields, &[0, 0, 1, fields]);
        f.emit(Op::Return, &[0]);
        let mut a = BytecodeArtifact::new(vec![f]);
        a.constants = (0..fields)
            .map(|i| Constant::String(format!("field-{i:04}").into_bytes()))
            .collect();
        a.shapes = vec![(0..fields).collect()];
        Realm::verify_bytecode(&a.encode()).map(drop)
    };
    assert!(run(64).is_ok());
    assert_eq!(
        run(65).unwrap_err().message,
        "one value for each of at most 64 fields"
    );
    // An object that has a property takes the run field by field.
    let (mut r, args, _) = fixture(Entry::Opcode(Op::DefineFields), Case::DefineFields, 64);
    r.named(args[0], b"held", V::int(1)).unwrap();
    r.regs = args.clone();
    r.remaining = 1 << 40;
    let roots = r.roots.len();
    r.define_fields(args[0], 0, 1, &mut Local).unwrap();
    assert_eq!(r.roots.len(), roots);
    assert_eq!(r.field_count(args[0]).unwrap(), 65);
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
