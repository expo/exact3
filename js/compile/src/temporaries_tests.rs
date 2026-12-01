//! Counted laws of the compiler's temporaries (LLP 1189 §12.4, stage C1):
//! instructions a loop iteration and registers a function, each at two sizes
//! eightfold apart, each refusing every seed that restores a general form,
//! each asserting the answer beside the count.
use super::{operands::Seeds, Compiler};
use exact_js_syntax::Mode;
use exact_js_vm::Realm;
use exact_js_vm_api::*;

pub(super) struct Quiet;
impl Host for Quiet {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        unreachable!()
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> std::result::Result<HostValue, String> {
        unreachable!()
    }
}

fn artifact(source: &str, seeds: Seeds, optimize: bool) -> bytecode::BytecodeArtifact {
    let module = exact_js_syntax::parse(source, Mode::Module, &Default::default()).unwrap();
    let mut compiler = Compiler::new(&module);
    compiler.seeds = seeds;
    compiler.optimize = optimize;
    compiler.module().unwrap()
}

pub(super) fn realm(source: &str, seeds: Seeds) -> Realm {
    loaded(&artifact(source, seeds, true))
}

fn loaded(artifact: &bytecode::BytecodeArtifact) -> Realm {
    let limits = Limits {
        call_fuel: 1 << 32,
        ..Default::default()
    };
    let mut realm = Realm::new(limits, Default::default());
    let code = Realm::verify_bytecode(&artifact.encode()).unwrap();
    realm.load(code).unwrap();
    realm
}

/// One warm call of `main(n)`: its answer and the instructions it executed.
fn instructions(artifact: &bytecode::BytecodeArtifact, n: usize) -> (f64, u64) {
    let mut realm = loaded(artifact);
    let run = |r: &mut Realm| match r.start_call(
        "main",
        &[Value::Number(n as f64)],
        &[Shape::Number],
        &Shape::Number,
        &mut Quiet,
    ) {
        CallOutcome::Settled(Ok(Value::Number(answer))) => answer,
        other => panic!("{other:?}"),
    };
    run(&mut realm);
    realm.reset_counts();
    let answer = run(&mut realm);
    let counts = realm.counts();
    let ops = counts.ops.iter().map(|c| c.get()).sum();
    (answer, ops)
}

const LOOP: &str = "export function main(n) {
    let s = 0;
    for (let i = 0; i < n; i++) { s += i & 1; }
    return s;
}";

/// A function whose one expression sums `n` locals.
fn sum_of_locals(n: usize) -> String {
    let names: Vec<String> = (0..n).map(|i| format!("v{i}")).collect();
    let lets: String = names
        .iter()
        .enumerate()
        .map(|(i, v)| format!("let {v} = {i}; "))
        .collect();
    format!(
        "export function main(n) {{ {lets}return n + {}; }}",
        names.join(" + ")
    )
}

fn seeds() -> [(&'static str, Seeds); 3] {
    [
        (
            "copy operands",
            Seeds {
                copy_operands: true,
                ..Default::default()
            },
        ),
        (
            "check bindings",
            Seeds {
                check_bindings: true,
                ..Default::default()
            },
        ),
        (
            "update temporaries",
            Seeds {
                update_temporaries: true,
                ..Default::default()
            },
        ),
    ]
}

/// Five words per iteration (bitwise and, sum, step, test and branch) and
/// 23 for entry and exit. The constant one is outside the loop.
fn loop_law(seeds: Seeds) -> Result<(), String> {
    let mut over = vec![];
    for n in [64, 512] {
        let (answer, ops) = instructions(&artifact(LOOP, seeds, true), n);
        eprintln!("  loop {n}: {ops} instructions, answer {answer}");
        if answer != (n / 2) as f64 {
            over.push(format!("{n}: answer {answer}"));
        }
        if ops > 5 * n as u64 + 23 {
            over.push(format!("{n}: {ops} over {}", 5 * n + 23));
        }
    }
    if over.is_empty() {
        Ok(())
    } else {
        Err(over.join(", "))
    }
}

/// Registers of a function whose one expression sums `n` locals: the
/// parameters, the locals, the `undefined` locals start from and at most
/// four temporaries, at 8 and 64 locals.
fn register_law(seeds: Seeds) -> Result<(), String> {
    let mut over = vec![];
    for n in [8, 64] {
        let source = sum_of_locals(n);
        // Check both the emitter's own budget and the file that runs. A
        // later pass can repair the extra copies seeded in the emitter.
        for optimize in [false, true] {
            let artifact = artifact(&source, seeds, optimize);
            let registers = artifact
                .functions
                .iter()
                .find(|f| f.name.is_empty() && f.reg_count as usize >= n)
                .map(|f| f.reg_count)
                .unwrap();
            let (answer, _) = instructions(&artifact, 1);
            let expected = 1 + n * (n - 1) / 2;
            eprintln!("  sum of {n}: {registers} registers, answer {answer}");
            if answer != expected as f64 {
                over.push(format!("{n}: answer {answer} for {expected}"));
            }
            if registers as usize > 2 + n + 5 {
                over.push(format!("{n}: {registers} registers over {}", 2 + n + 5));
            }
        }
    }
    if over.is_empty() {
        Ok(())
    } else {
        Err(over.join(", "))
    }
}

#[test]
fn seeded_a_loop_iteration_and_a_function_use_no_needless_temporaries() {
    let mut failures = vec![];
    for (name, law) in [
        ("loop", loop_law as fn(Seeds) -> Result<(), String>),
        ("registers", register_law),
    ] {
        if let Err(why) = law(Seeds::default()) {
            failures.push(format!("{name}: {why}"));
        }
        let mut refused = 0;
        for (seed, seeds) in seeds() {
            if law(seeds).is_err() {
                refused += 1;
                eprintln!("  {name} refuses {seed}");
            }
        }
        if refused == 0 {
            failures.push(format!("{name}: refuses no seed"));
        }
    }
    // Each seed is refused by some law.
    for (seed, seeds) in seeds() {
        if loop_law(seeds).is_ok() && register_law(seeds).is_ok() {
            failures.push(format!("{seed}: no law refuses it"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn forwarding_a_live_parameter_keeps_the_method_window() {
    let source = "class C { m(a) { this.n(a); return a; } n(x) { return x; } }
        const c = new C(); export function main() { return c.m(4); }";
    let module = exact_js_syntax::parse(source, Mode::Module, &Default::default()).unwrap();
    let copied = |artifact| {
        let mut realm = loaded(&artifact);
        for _ in 0..2 {
            realm.reset_counts();
            assert_eq!(
                realm.start_call("main", &[], &[], &Shape::Number, &mut Quiet),
                CallOutcome::Settled(Ok(Value::Number(4.)))
            );
        }
        realm.counts().copied_registers.get()
    };
    let previous = copied(crate::compile_artifact_for_schedule_11(&module).unwrap());
    assert_eq!(
        copied(crate::compile_artifact(&module).unwrap()),
        previous,
        "reading the live parameter after the method returns must preserve the outgoing window"
    );
}
