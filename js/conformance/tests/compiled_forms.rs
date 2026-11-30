//! Generated families for the forms the compiler emits from fuel schedule 10
//! (LLP 1189 §12.5, stage C3). Each case runs in the form the compiler emits
//! and in the general form a seed restores; both must give the same answer or
//! error, live and in the realm restored from the first call's image, whose
//! fuel and charge must equal the live realm's. Under collection stress
//! (`EXACT_JS_GC_STRESS=1`) one case in ten runs. Each family refuses an
//! unsound seed.
#![cfg(debug_assertions)]
#[path = "compiled_forms/captures.rs"]
mod captures;
#[path = "compiled_forms/fields.rs"]
mod fields;
#[path = "compiled_forms/functions.rs"]
mod functions;
#[path = "compiled_forms/harness.rs"]
mod harness;
#[path = "compiled_forms/loops.rs"]
mod loops;
#[path = "compiled_forms/spreads.rs"]
mod spreads;
use exact_js_compile::Seeds;
use exact_js_vm::Seed;
use exact_js_vm_api::bytecode::Op;
use harness::{compare, readings, stressed, Form};

fn report(name: &str, outcome: &harness::Outcome) {
    eprintln!(
        "{name}: {} cases, {} end in an error, {} differ; executed {} against {}",
        outcome.cases,
        outcome.errors,
        outcome.differ.len(),
        outcome.executed.0,
        outcome.executed.1
    );
    assert!(
        outcome.differ.is_empty(),
        "{}",
        outcome.differ[..outcome.differ.len().min(5)].join("\n")
    );
}

/// A closure holds a binding by value where the binding in a cell gives the
/// same answer, and the family refuses holding every binding by value.
#[test]
fn seeded_captures_by_value_match_cells() {
    let cases = captures::cases();
    let cells = Form {
        seeds: Seeds {
            cells: true,
            ..Seeds::default()
        },
        seed: None,
    };
    let outcome = compare(&cases, Form::default(), cells, Op::NewCell);
    report("captures", &outcome);
    assert!(
        outcome.errors * 20 >= outcome.cases && outcome.errors * 2 < outcome.cases,
        "{} of {}",
        outcome.errors,
        outcome.cases
    );
    // Fewer cells are made, and some remain: the reassigned bindings.
    assert!(
        outcome.executed.0 > 0 && 3 * outcome.executed.0 < 2 * outcome.executed.1,
        "{:?}",
        outcome.executed
    );
    if stressed() {
        return;
    }
    assert!(outcome.cases >= 1500, "{}", outcome.cases);
    let values = Form {
        seeds: Seeds {
            values: true,
            ..Seeds::default()
        },
        seed: None,
    };
    let unsound = compare(&cases, values, cells, Op::NewCell);
    eprintln!(
        "every capture by value: {} differ, first {:?}",
        unsound.differ.len(),
        unsound.differ.first()
    );
    assert!(unsound.differ.len() >= 100);
}

/// A function that makes n closures over bindings nothing reassigns makes no
/// cell; seeded to keep cells it makes one a binding.
#[test]
fn seeded_unassigned_captures_make_no_cell() {
    for n in [8usize, 64] {
        let body = format!(
            "let s = 0; for (let i = 0; i < {n}; i++) {{ const a = i, b = i + p; const f = () => a + b + q; s += f(); }} return s;"
        );
        let source = harness::module("", &body);
        let (plain, made) = readings(&source, Seeds::default(), None, Op::NewCell);
        let seeds = Seeds {
            cells: true,
            ..Seeds::default()
        };
        let (seeded, cells) = readings(&source, seeds, None, Op::NewCell);
        assert_eq!(plain[0].0, seeded[0].0);
        assert_eq!(plain[0].0, format!("returned ={}", n * (n - 1) + n * 7));
        // Both calls of the reading are counted: under the seed two cells an
        // iteration and three a call.
        assert_eq!((made, cells), (0, 2 * (2 * n as u64 + 3)), "{n}");
        assert!(
            plain[0].1 < seeded[0].1,
            "fuel {} against {}",
            plain[0].1,
            seeded[0].1
        );
    }
}

/// One instruction makes the function the `\0function` helper completed,
/// and the family refuses making every function one that constructs.
#[test]
fn seeded_functions_made_by_one_instruction_match_the_helper() {
    let cases = functions::cases();
    let helper = Form {
        seeds: Seeds {
            function_helper: true,
            ..Seeds::default()
        },
        seed: None,
    };
    let outcome = compare(&cases, Form::default(), helper, Op::NewFunction);
    report("functions", &outcome);
    assert!(
        outcome.executed.0 > 0 && outcome.executed.1 == 0,
        "{:?}",
        outcome.executed
    );
    if stressed() {
        return;
    }
    assert!(outcome.cases >= 1300, "{}", outcome.cases);
    let construct = Form {
        seeds: Seeds {
            functions_construct: true,
            ..Seeds::default()
        },
        seed: None,
    };
    let unsound = compare(&cases, construct, helper, Op::NewFunction);
    eprintln!(
        "every function constructs: {} differ, first {:?}",
        unsound.differ.len(),
        unsound.differ.first()
    );
    assert!(unsound.differ.len() >= 100);
}

/// Making n functions executes n instructions that make one record each;
/// seeded to call the helper it executes none and spends more.
#[test]
fn seeded_a_function_is_one_instruction() {
    for n in [8usize, 64] {
        let body = format!(
            "let s = 0; for (let i = 0; i < {n}; i++) {{ const f = (a) => a + i + q; s += f(p); }} return s;"
        );
        let source = harness::module("", &body);
        let (plain, made) = readings(&source, Seeds::default(), None, Op::NewFunction);
        let seeds = Seeds {
            function_helper: true,
            ..Seeds::default()
        };
        let (seeded, helped) = readings(&source, seeds, None, Op::NewFunction);
        assert_eq!(plain[0].0, seeded[0].0);
        assert_eq!(plain[0].0, format!("returned ={}", n * (n - 1) / 2 + n * 7));
        // Both calls of the reading are counted, each making the n functions,
        // and the first makes the module's two.
        assert_eq!((made, helped), (2 * n as u64 + 2, 0), "{n}");
        // The helper form spends nine units a function that the instruction
        // does not: the helper's name, two more loads, the call and its five
        // arguments. The instruction pays one unit for the function's two
        // captures, which the helper form's `NewClosure` copies unpaid.
        assert_eq!(plain[1].1 + 8 * n as u64, seeded[1].1, "{n}");
    }
}

/// One instruction defines a run of constant fields as the helper defines
/// each, and the family refuses a run of fields that are not constants and
/// a run that assigns its fields.
#[test]
fn seeded_field_runs_match_the_helper() {
    let cases = fields::cases();
    let helper = Form {
        seeds: Seeds {
            field_helper: true,
            ..Seeds::default()
        },
        seed: None,
    };
    let outcome = compare(&cases, Form::default(), helper, Op::DefineFields);
    report("fields", &outcome);
    assert!(
        outcome.executed.0 > 0 && outcome.executed.1 == 0,
        "{:?}",
        outcome.executed
    );
    assert!(
        outcome.errors * 20 >= outcome.cases,
        "{} of {}",
        outcome.errors,
        outcome.cases
    );
    if stressed() {
        return;
    }
    assert!(outcome.cases >= 1700, "{}", outcome.cases);
    // The unsound seeds run one case in three.
    let cases: Vec<String> = cases.into_iter().step_by(3).collect();
    let any = Form {
        seeds: Seeds {
            field_runs_any: true,
            ..Seeds::default()
        },
        seed: None,
    };
    let assign = Form {
        seeds: Seeds::default(),
        seed: Some(Seed::FieldsAssign),
    };
    for (name, form) in [("runs of any fields", any), ("fields assigned", assign)] {
        let unsound = compare(&cases, form, helper, Op::DefineFields);
        eprintln!(
            "{name}: {} differ, first {:?}",
            unsound.differ.len(),
            unsound.differ.first()
        );
        assert!(unsound.differ.len() >= 40, "{name}");
    }
}

/// Making n instances of a class of five constant fields executes n
/// instructions and no helper; seeded to call the helper it executes five
/// helper calls an instance and spends more.
#[test]
fn seeded_a_run_of_fields_is_one_instruction() {
    for n in [8usize, 64] {
        let body = format!(
            "class K {{ a = 1; b = 'two'; c; d = null; e = true; }} let s = 0; for (let i = 0; i < {n}; i++) s += new K().a; return s;"
        );
        let source = harness::module("", &body);
        let helper = Seeds {
            field_helper: true,
            ..Seeds::default()
        };
        let count = |seeds, op| readings(&source, seeds, None, op);
        let (plain, runs) = count(Seeds::default(), Op::DefineFields);
        let (seeded, none) = count(helper, Op::DefineFields);
        assert_eq!(plain[0].0, seeded[0].0);
        assert_eq!(plain[0].0, format!("returned ={n}"));
        // Both calls of the reading are counted.
        assert_eq!((runs, none), (2 * n as u64, 0), "{n}");
        let helpers = count(Seeds::default(), Op::CoreGlobal).1;
        let helped = count(helper, Op::CoreGlobal).1;
        assert_eq!(helped - helpers, 2 * 5 * n as u64, "{n}");
        assert!(
            plain[1].1 + 30 * n as u64 <= seeded[1].1,
            "fuel {} against {}",
            plain[1].1,
            seeded[1].1
        );
    }
}

/// A `for`-`of` the engine steps gives what the protocol gives, and the
/// family refuses stepping an iterator whatever `next` it holds.
#[test]
fn seeded_loops_the_engine_steps_match_the_protocol() {
    let cases = loops::cases();
    let protocol = Form {
        seeds: Seeds::default(),
        seed: Some(Seed::IterationProtocol),
    };
    let outcome = compare(&cases, Form::default(), protocol, Op::IteratorStep);
    report("loops", &outcome);
    // The engine steps most loops; under the seed it steps only a subject
    // that has no iteration method.
    assert!(
        outcome.executed.0 > 4 * outcome.executed.1,
        "{:?}",
        outcome.executed
    );
    assert!(
        outcome.errors * 20 >= outcome.cases,
        "{} of {}",
        outcome.errors,
        outcome.cases
    );
    if stressed() {
        return;
    }
    assert!(outcome.cases >= 3400, "{}", outcome.cases);
    let cases: Vec<String> = cases.into_iter().step_by(3).collect();
    let unread = Form {
        seeds: Seeds::default(),
        seed: Some(Seed::IteratorNextUnread),
    };
    let unsound = compare(&cases, unread, protocol, Op::IteratorStep);
    eprintln!(
        "next unread: {} differ, first {:?}",
        unsound.differ.len(),
        unsound.differ.first()
    );
    assert!(unsound.differ.len() >= 40);
    let closed = Form {
        seeds: Seeds::default(),
        seed: Some(Seed::CloseAtZero),
    };
    let unsound = compare(&cases, closed, protocol, Op::IteratorStep);
    eprintln!(
        "closed at index zero: {} differ, first {:?}",
        unsound.differ.len(),
        unsound.differ.first()
    );
    assert!(!unsound.differ.is_empty());
}

/// A loop over an array of n elements executes n + 1 steps, makes no result
/// object and calls nothing; seeded to keep the protocol it calls `next`
/// n + 1 times and spends more.
#[test]
fn seeded_a_loop_over_an_array_calls_nothing() {
    for n in [8usize, 64] {
        let body = format!(
            "const a = []; for (let i = 0; i < {n}; i++) a.push(i); let s = 0; for (const v of a) s += v; return s;"
        );
        let source = harness::module("", &body);
        let seed = Some(Seed::IterationProtocol);
        let count = |seed, op| readings(&source, Seeds::default(), seed, op);
        let (plain, steps) = count(None, Op::IteratorStep);
        let (seeded, none) = count(seed, Op::IteratorStep);
        assert_eq!(plain[0].0, seeded[0].0);
        assert_eq!(plain[0].0, format!("returned ={}", n * (n - 1) / 2));
        // Both calls of the reading are counted.
        assert_eq!((steps, none), (2 * (n as u64 + 1), 0), "{n}");
        let calls = count(None, Op::CallMethod).1;
        let called = count(seed, Op::CallMethod).1;
        // The protocol calls the method once and `next` each turn.
        assert_eq!(called - calls, 2 * (n as u64 + 2), "{n}");
        assert!(
            plain[1].1 + 6 * n as u64 <= seeded[1].1,
            "fuel {} against {}",
            plain[1].1,
            seeded[1].1
        );
    }
}

/// A literal whose spreads and named properties are instructions gives what
/// the helpers give, and the family refuses copying the slots of a source
/// whatever attribute row it has.
#[test]
fn seeded_spread_literals_match_the_helpers() {
    let cases = spreads::cases();
    let helpers = Form {
        seeds: Seeds {
            literal_helpers: true,
            ..Seeds::default()
        },
        seed: None,
    };
    let outcome = compare(&cases, Form::default(), helpers, Op::SpreadObject);
    report("spreads", &outcome);
    assert!(
        outcome.executed.0 > 0 && outcome.executed.1 == 0,
        "{:?}",
        outcome.executed
    );
    // The instruction's own general path is the helper's code.
    let general = Form {
        seeds: Seeds::default(),
        seed: Some(Seed::SpreadHelper),
    };
    let outcome = compare(&cases, Form::default(), general, Op::SpreadObject);
    report("spreads, the instruction's general path", &outcome);
    if stressed() {
        return;
    }
    assert!(outcome.cases >= 1700, "{}", outcome.cases);
    let cases: Vec<String> = cases.into_iter().step_by(3).collect();
    let rows = Form {
        seeds: Seeds::default(),
        seed: Some(Seed::SpreadAttributeRows),
    };
    let unsound = compare(&cases, rows, helpers, Op::SpreadObject);
    eprintln!(
        "attribute rows ignored: {} differ, first {:?}",
        unsound.differ.len(),
        unsound.differ.first()
    );
    assert!(unsound.differ.len() >= 20);
    let dropped = Form {
        seeds: Seeds::default(),
        seed: Some(Seed::SpreadValueDropped),
    };
    let unsound = compare(&cases, dropped, helpers, Op::SpreadObject);
    eprintln!(
        "a literal's value dropped over a spread key: {} differ, first {:?}",
        unsound.differ.len(),
        unsound.differ.first()
    );
    assert!(!unsound.differ.is_empty());
}

/// Spreading an object of n properties n times executes n instructions and
/// no helper; seeded to call the helpers it calls two a literal and spends
/// more.
#[test]
fn seeded_a_spread_is_one_instruction() {
    for n in [8usize, 48] {
        let fields: String = (0..n).map(|i| format!("k{i}: {i}, ")).collect();
        let body = format!(
            "const s = {{ {fields} }}; let t = 0; for (let i = 0; i < {n}; i++) {{ const o = {{ ...s, extra: i }}; t += o.k1 + o.extra; }} return t;"
        );
        let source = harness::module("", &body);
        let helper = Seeds {
            literal_helpers: true,
            ..Seeds::default()
        };
        let count = |seeds, op| readings(&source, seeds, None, op);
        let (plain, spreads) = count(Seeds::default(), Op::SpreadObject);
        let (seeded, none) = count(helper, Op::SpreadObject);
        assert_eq!(plain[0].0, seeded[0].0);
        assert_eq!(plain[0].0, format!("returned ={}", n + n * (n - 1) / 2));
        // Both calls of the reading are counted.
        assert_eq!((spreads, none), (2 * n as u64, 0), "{n}");
        let helpers = count(Seeds::default(), Op::CoreGlobal).1;
        let helped = count(helper, Op::CoreGlobal).1;
        assert_eq!(helped - helpers, 2 * 2 * n as u64, "{n}");
        assert!(
            plain[1].1 < seeded[1].1,
            "fuel {} against {}",
            plain[1].1,
            seeded[1].1
        );
    }
}
