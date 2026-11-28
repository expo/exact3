use exact_js_core_spike::{
    Config, Dispatch, FuelMode, Function, Instr, Kernel, Op, Program, RunError, RunState, Shape,
    Value, Vm, kernel,
};

fn program(code: Vec<Instr>, constants: Vec<Value>, shapes: Vec<Shape>, registers: u16) -> Program {
    Program {
        code,
        constants,
        keys: (0..8).collect(),
        shapes,
        functions: Vec::new(),
        entry: 0,
        registers,
        cache_sites: 4,
    }
}

fn small_loop(iterations: i32, extra_move: bool) -> Program {
    let mut code = vec![
        Instr::new(Op::Const, 0, 0, 0, 0),
        Instr::new(Op::Const, 1, 0, 0, 1),
        Instr::new(Op::Const, 2, 0, 0, 2),
        Instr::new(Op::Const, 4, 0, 0, 0),
        Instr::new(Op::Add, 4, 4, 2, 0),
    ];
    if extra_move {
        code.push(Instr::new(Op::Move, 5, 4, 0, 0));
    }
    code.extend([
        Instr::new(Op::Add, 0, 0, 2, 0),
        Instr::new(Op::Less, 3, 0, 1, 0),
        Instr::new(Op::JumpFalse, 3, 0, 0, 2),
        Instr::new(Op::Jump, 0, 0, 0, if extra_move { -5 } else { -4 }),
        Instr::new(Op::Halt, 4, 0, 0, 0),
    ]);
    program(
        code,
        vec![Value::int(0), Value::int(iterations), Value::int(1)],
        Vec::new(),
        6,
    )
}

fn complete(vm: &mut Vm) -> Value {
    match vm.run(u64::MAX / 4).unwrap() {
        RunState::Complete(value) => value,
        RunState::Stopped => panic!("unexpected stop"),
    }
}

#[test]
fn g1_is_dependency_free_safe_rust() {
    let manifest = include_str!("../Cargo.toml");
    assert!(!manifest.contains("[dependencies]"));
    let root = include_str!("../src/lib.rs");
    assert!(root.contains("#![forbid(unsafe_code)]"));
}

#[test]
fn g2_each_fuel_rule_stops_deterministically_and_resumes() {
    for fuel in [FuelMode::Instruction, FuelMode::Block, FuelMode::Edge] {
        let config = Config {
            fuel,
            dispatch: Dispatch::Match,
            ..Config::default()
        };
        let program = small_loop(16, false);
        let mut stopped = Vm::new(program.clone(), config).unwrap();
        assert_eq!(stopped.run(3).unwrap(), RunState::Stopped, "{fuel:?}");
        let image = stopped.image();
        let mut first = Vm::restore(program.clone(), &image).unwrap();
        let mut second = Vm::restore(program.clone(), &image).unwrap();
        assert_eq!(complete(&mut first), Value::int(16));
        assert_eq!(complete(&mut second), Value::int(16));
        assert_eq!(first.fuel_spent(), second.fuel_spent());
        let mut direct = Vm::new(program, config).unwrap();
        assert_eq!(complete(&mut direct), Value::int(16));
        assert_eq!(first.fuel_spent(), direct.fuel_spent());
    }
}

#[test]
fn g2_host_call_observes_fuel_before_the_call() {
    let program = program(
        vec![
            Instr::new(Op::Native, 0, 0, 0, 0),
            Instr::new(Op::Const, 1, 0, 0, 0),
            Instr::new(Op::Call, 2, 0, 1, 0),
            Instr::new(Op::Halt, 2, 0, 0, 0),
        ],
        vec![Value::int(-4)],
        Vec::new(),
        3,
    );
    let mut vm = Vm::new(program, Config::default()).unwrap();
    assert_eq!(complete(&mut vm), Value::int(4));
    assert_eq!(vm.stats().host_fuel, 2);
}

#[test]
fn g3_budget_refuses_the_same_allocation_without_changing_records() {
    let shape = Shape::data(&[0, 1, 2, 3]);
    let program = program(
        vec![
            Instr::new(Op::Const, 0, 0, 0, 0),
            Instr::new(Op::Const, 1, 0, 0, 0),
            Instr::new(Op::Const, 2, 0, 0, 0),
            Instr::new(Op::Const, 3, 0, 0, 0),
            Instr::new(Op::NewObject, 4, 0, 4, 0),
            Instr::new(Op::NewObject, 4, 0, 4, 0),
            Instr::new(Op::Halt, 4, 0, 0, 0),
        ],
        vec![Value::int(1)],
        vec![shape],
        5,
    );
    let config = Config {
        memory_budget: 95,
        collection_interval: 0,
        fuel: FuelMode::Instruction,
        ..Config::default()
    };
    let mut vm = Vm::new(program, config).unwrap();
    assert_eq!(vm.run(5).unwrap(), RunState::Stopped);
    let charged = vm.heap().charged();
    let cells = vm.heap().len();
    assert_eq!(vm.run(1), Err(RunError::Memory));
    assert_eq!(vm.heap().charged(), charged);
    assert_eq!(vm.heap().len(), cells);
    assert_eq!(vm.run(1), Err(RunError::Memory));
}

#[test]
fn g4_image_is_pointer_free_forkable_and_keeps_a_suspended_generator() {
    let program = kernel(Kernel::GeneratorNext);
    let config = Config {
        fuel: FuelMode::Instruction,
        ..Config::default()
    };
    let mut vm = Vm::new(program.clone(), config).unwrap();
    assert_eq!(vm.run(30).unwrap(), RunState::Stopped);
    let image = vm.image();
    assert!(image.starts_with(b"X3JSSP01"));
    let mut a = Vm::restore(program.clone(), &image).unwrap();
    let mut b = Vm::restore(program, &image).unwrap();
    assert_eq!(complete(&mut a), Value::number(1_000_000.0));
    assert_eq!(complete(&mut b), Value::number(1_000_000.0));
    assert_eq!(a.fuel_spent(), b.fuel_spent());
}

#[test]
fn g4_cache_state_never_changes_answer_or_fuel() {
    let program = kernel(Kernel::ReadPoly);
    let config = Config {
        collection_interval: 0,
        fuel: FuelMode::Instruction,
        ..Config::default()
    };
    let mut warm = Vm::new(program.clone(), config).unwrap();
    assert_eq!(warm.run(100).unwrap(), RunState::Stopped);
    let image = warm.image();
    let mut restored = Vm::restore(program, &image).unwrap();
    let before = warm.fuel_spent();
    warm.clear_caches();
    assert_eq!(complete(&mut warm), complete(&mut restored));
    assert_eq!(warm.fuel_spent() - before, restored.fuel_spent() - before);
}

#[test]
fn g6_collection_runs_in_allocating_kernels_and_preserves_the_answer() {
    let config = Config {
        collection_interval: 8,
        ..Config::default()
    };
    let mut vm = Vm::new(kernel(Kernel::IteratorResult), config).unwrap();
    assert_eq!(complete(&mut vm), Value::number(1_000_000.0));
    assert!(vm.stats().collections > 100_000);
    assert!(vm.heap().charged() < 1024);
}

#[test]
fn g7_ieee_numbers_and_integer_fast_path_agree() {
    assert_eq!(Value::number(1.5).as_number(), Some(1.5));
    assert_eq!(Value::int(2).as_number(), Some(2.0));
    assert!(Value::number(f64::NAN).as_number().unwrap().is_nan());
    let mut vm = Vm::new(
        program(
            vec![
                Instr::new(Op::Const, 0, 0, 0, 0),
                Instr::new(Op::Const, 1, 0, 0, 1),
                Instr::new(Op::Add, 2, 0, 1, 0),
                Instr::new(Op::Halt, 2, 0, 0, 0),
            ],
            vec![Value::number(1.5), Value::number(2.25)],
            Vec::new(),
            3,
        ),
        Config::default(),
    )
    .unwrap();
    assert_eq!(complete(&mut vm).as_number(), Some(3.75));
}

#[test]
fn g7_polymorphic_site_takes_correct_slow_paths() {
    let config = Config {
        cache_width: 4,
        collection_interval: 0,
        ..Config::default()
    };
    let mut vm = Vm::new(kernel(Kernel::ReadPoly), config).unwrap();
    assert_eq!(complete(&mut vm), Value::number(1_000_000.0));
    assert_eq!(vm.stats().slow_properties, 3);
    assert!(vm.stats().cache_hits > 2_900_000);
}

#[test]
fn g7_calls_bounds_and_holes_are_checked() {
    let non_callable = program(
        vec![
            Instr::new(Op::Const, 0, 0, 0, 0),
            Instr::new(Op::Call, 1, 0, 0, 0),
            Instr::new(Op::Halt, 1, 0, 0, 0),
        ],
        vec![Value::int(1)],
        Vec::new(),
        2,
    );
    assert_eq!(
        Vm::new(non_callable, Config::default()).unwrap().run(10),
        Err(RunError::Type("callable"))
    );
    for (index, error) in [(0, RunError::Hole), (1, RunError::Bounds)] {
        let array = program(
            vec![
                Instr::new(Op::Const, 0, 0, 0, 0),
                Instr::new(Op::NewArray, 1, 0, 1, 0),
                Instr::new(Op::Const, 2, 0, 0, 1),
                Instr::new(Op::GetElem, 3, 1, 2, 0),
                Instr::new(Op::Halt, 3, 0, 0, 0),
            ],
            vec![Value::HOLE, Value::int(index)],
            Vec::new(),
            4,
        );
        assert_eq!(
            Vm::new(array, Config::default()).unwrap().run(10),
            Err(error)
        );
    }
}

#[test]
fn seeds_fail_for_their_named_reason() {
    let mut bad_opcode = small_loop(16, false);
    bad_opcode.code[0].op = 255;
    assert_eq!(bad_opcode.verify(), Err("opcode"));

    let program = small_loop(16, false);
    let vm = Vm::new(program.clone(), Config::default()).unwrap();
    let mut image = vm.image();
    image[0] ^= 1;
    assert_eq!(Vm::restore(program, &image), Err(RunError::Image("magic")));
}

#[test]
fn counted_loop_law_refuses_the_seeded_extra_instruction() {
    for iterations in [16, 128] {
        let mut ordinary = Vm::new(
            small_loop(iterations, false),
            Config {
                fuel: FuelMode::Instruction,
                dispatch: Dispatch::Match,
                ..Config::default()
            },
        )
        .unwrap();
        let started = std::time::Instant::now();
        assert_eq!(complete(&mut ordinary), Value::int(iterations));
        let elapsed = started.elapsed();
        let bound = 5 * iterations as u64 + 5;
        assert!(ordinary.stats().instructions <= bound);
        eprintln!(
            "loop-law n={iterations} instructions={} bound={bound} elapsed_ns={}",
            ordinary.stats().instructions,
            elapsed.as_nanos()
        );
    }

    let mut seeded = Vm::new(
        small_loop(128, true),
        Config {
            fuel: FuelMode::Instruction,
            dispatch: Dispatch::Match,
            ..Config::default()
        },
    )
    .unwrap();
    assert_eq!(complete(&mut seeded), Value::int(128));
    assert!(seeded.stats().instructions > 5 * 128 + 5);
}

#[test]
fn verifier_seed_rejects_bad_function_entry() {
    let mut p = small_loop(16, false);
    p.functions.push(Function {
        entry: u32::MAX,
        registers: 1,
        parameters: 0,
        generator: false,
    });
    assert_eq!(p.verify(), Err("function"));
}
