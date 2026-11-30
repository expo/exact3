//! A register a handler reads is live at a suspension the handler covers
//! (LLP 1189, suspension points): a throw delivered to a suspended
//! generator, or raised by the generator it delegates to, leaves by the
//! handlers over the `Suspend` itself, whatever follows it.
//!
//! The compiler ends a protected range after the checks that follow a
//! point and delegates in a loop, which keeps what the handler reads live
//! after the point, so its own output never shows the difference. Each
//! program here is compiled, and then encoded again, once for every
//! instruction a handler of a generator covers, with the handlers over
//! that instruction narrowed to it alone; a delegation point is also
//! followed by a return of its iterator, so that nothing after it reads
//! what the handler does. Every such function runs as verified and with
//! liveness disabled (each point restoring every register but the two it
//! writes), and must answer alike.
use super::*;
use exact_js_compile::compile_artifact;
use exact_js_syntax::{parse, Mode};
use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op, SUSPEND_DELEGATE, WIDE};
use std::collections::BTreeSet;

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request")
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}

fn compiled(source: &str) -> BytecodeArtifact {
    let module = parse(source, Mode::Module, &Default::default()).unwrap();
    compile_artifact(&module).unwrap()
}

/// Each instruction of `function`: its byte offset, opcode and operands.
fn instructions(function: &Function) -> Vec<(u32, Op, Vec<u32>)> {
    let (code, mut at, mut out) = (&function.code, 0, Vec::new());
    while at < code.len() {
        let start = at as u32;
        let wide = code[at] == WIDE;
        at += usize::from(wide);
        let op = Op::decode(code[at]).unwrap();
        at += 1;
        let width = if wide { 4 } else { 1 };
        let args = (0..op.operands().len())
            .map(|k| {
                let bytes = &code[at + k * width..at + (k + 1) * width];
                bytes.iter().rev().fold(0, |v, &b| v << 8 | u32::from(b))
            })
            .collect();
        at += width * op.operands().len();
        out.push((start, op, args));
    }
    out
}

/// `artifact` with every handler of function `f` that covers the
/// instruction at byte `at` narrowed to it, ending at byte `end`.
fn narrowed(artifact: &BytecodeArtifact, f: usize, at: u32, end: u32) -> BytecodeArtifact {
    let mut artifact = artifact.clone();
    for handler in &mut artifact.functions[f].handlers {
        if (handler.start..handler.end).contains(&at) {
            (handler.start, handler.end) = (at, end);
        }
    }
    artifact
}

/// `artifact` with the instruction after the delegation point at index `i`
/// of function `f` replaced by a return of the point's iterator, so that
/// the point's normal edge reads that register alone.
fn returning(artifact: &BytecodeArtifact, f: usize, i: usize) -> Option<BytecodeArtifact> {
    let code = instructions(&artifact.functions[f]);
    let iterator = u8::try_from(code[i].2[2]).ok()?;
    let (next, end) = (code.get(i + 1)?.0 as usize, code.get(i + 2)?.0 as usize);
    let mut artifact = artifact.clone();
    let bytes = &mut artifact.functions[f].code[next..end];
    if bytes.len() < 2 {
        return None;
    }
    bytes.fill(Op::CheckFuel as u8);
    bytes[..2].copy_from_slice(&[Op::Return as u8, iterator]);
    Some(artifact)
}

/// `code` with liveness disabled: every point restores every register but
/// the two its resumption writes.
fn restoring_all(mut code: VerifiedBytecode) -> VerifiedBytecode {
    let program = Rc::get_mut(&mut code.0).unwrap();
    for body in &mut program.functions {
        if body.resume.is_empty() {
            continue;
        }
        let registers = body.registers;
        let values: Vec<u32> = body
            .resume
            .iter()
            .map(|point| body.unpack(body.code[point.pc as usize - 1].word).args[2])
            .collect();
        for (point, value) in body.resume.iter_mut().zip(values) {
            let all = liveness::Restored::AllBut {
                registers,
                dest: point.dest,
                mode: point.mode,
            };
            if point.delegate.is_some() {
                point.delegate = all.position(value).map(|slot| slot as u32);
            }
            point.registers = all;
        }
        body.slots = registers - 2;
    }
    code
}

fn answer(code: VerifiedBytecode) -> String {
    let limits = Limits {
        call_fuel: 1 << 16,
        ..Limits::default()
    };
    let mut realm = Realm::new(limits, SessionInputs::default());
    realm.load(code).unwrap();
    match realm.start_call("main", &[], &[], &Shape::String, &mut Local) {
        CallOutcome::Settled(Ok(v)) => v.text().to_owned(),
        other => format!("{other:?}"),
    }
}

/// The smallest function that tells, encoded: a delegating suspension
/// under a handler that covers it alone, a return of its iterator after
/// it, and a handler whose code returns a register set before it. With it,
/// the function's index, the point's and the iterator's register.
fn alone() -> (Vec<u8>, usize, usize, u32) {
    let artifact = compiled(
        "function* inner() { throw 9; }\nfunction* outer(kept) { try { yield* inner(); } catch (e) { return kept; } }\nexport function main() { return String(outer(42).next().value); }",
    );
    assert_eq!(
        answer(Realm::verify_bytecode(&artifact.encode()).unwrap()),
        "42"
    );
    let mut cases = Vec::new();
    for (f, function) in artifact.functions.iter().enumerate() {
        let code = instructions(function);
        for (i, (at, op, args)) in code.iter().enumerate() {
            if *op == Op::Suspend && args[4] == SUSPEND_DELEGATE {
                let alone = narrowed(&returning(&artifact, f, i).unwrap(), f, *at, code[i + 1].0);
                cases.push((alone.encode(), f, args[3] as usize, args[2]));
            }
        }
    }
    assert_eq!(cases.len(), 1);
    cases.pop().unwrap()
}

#[test]
fn a_register_a_handler_returns_survives_a_delegated_throw() {
    let (bytes, f, point, _) = alone();
    let code = Realm::verify_bytecode(&bytes).unwrap();
    assert!(code.0.functions[f].resume[point].delegate.is_some());
    assert_eq!(answer(code), "42");
}

/// A point that restores only what the instruction after it reads loses
/// the handler's register, and both checks here see it.
#[test]
fn seeded_a_point_restoring_only_what_follows_it_is_refused() {
    let (bytes, f, point, iterator) = alone();
    let mut code = Realm::verify_bytecode(&bytes).unwrap();
    let at = &mut Rc::get_mut(&mut code.0).unwrap().functions[f].resume[point];
    at.registers = liveness::Restored::Listed(vec![iterator]);
    at.delegate = Some(0);
    let seeded = answer(code);
    assert_ne!(seeded, "42");
    assert_ne!(
        seeded,
        answer(restoring_all(Realm::verify_bytecode(&bytes).unwrap()))
    );
}

/// Statements that leave by exception, each through another instruction:
/// reads, stores, calls, constructions, tests, bindings, iteration,
/// destructuring, classes, conversions, a frame's throw, a yield resumed
/// by a throw and a delegation whose generator throws.
const LEAVING: [&str; 26] = [
    "undefined.x;",
    "undefined[k];",
    "null.x = a;",
    "null[k] = a;",
    "k();",
    "k.none(a);",
    "new k(a);",
    "throw k;",
    "k in 1;",
    "b instanceof k;",
    "{ late; let late = a; }",
    "b.push(...a);",
    "for (const v of a) b.push(v);",
    "const {x} = null; b.push(x);",
    "const [y] = a; b.push(y);",
    "yield* a;",
    "yield* thrower();",
    "b.push(yield a);",
    "b.push(yield* inner());",
    "class X extends k {} b.push(X);",
    "b.push(Symbol.iterator + k);",
    "JSON.parse(k);",
    "b.push(({ get g() { throw k; } }).g);",
    "new (class { constructor() { throw k; } })();",
    "(() => { throw k; })();",
    "delete null.x;",
];

#[test]
fn generated_handlers_over_each_instruction_match_liveness_disabled() {
    let (mut functions, mut differ, mut refused, mut delegations) = (0, Vec::new(), 0, 0);
    let mut kinds = BTreeSet::new();
    for statement in LEAVING {
        let source = format!(
            "function* thrower() {{ throw 5; }}\nfunction* inner() {{ yield 1; yield 2; }}\nfunction* subject(kept, k, n) {{\n  let a = n + 1, b = [kept];\n  yield a;\n  try {{ {statement} }} catch (e) {{ return [kept, a, b.length, typeof e, k].join(); }}\n  return 'end' + kept + b.length;\n}}\nfunction send(g, kind) {{ return kind === 0 ? g.next(7) : kind === 1 ? g.throw(7) : g.return(7); }}\nexport function main() {{\n  const out = [];\n  for (const kind of [0, 1, 2]) {{\n    const g = subject(42, 'key', 1);\n    try {{ for (const sent of [0, kind, 0, kind, 0]) {{ const r = send(g, sent); out.push(String(r.value) + r.done); }} }}\n    catch (e) {{ out.push('T' + String(e)); }}\n  }}\n  return out.join('|');\n}}"
        );
        let artifact = compiled(&source);
        for (f, function) in artifact.functions.iter().enumerate() {
            let code = instructions(function);
            if function.handlers.is_empty() || code.iter().all(|(_, op, _)| *op != Op::Suspend) {
                continue;
            }
            for (i, (at, op, args)) in code.iter().enumerate() {
                if !function
                    .handlers
                    .iter()
                    .any(|h| (h.start..h.end).contains(at))
                {
                    continue;
                }
                let end = code
                    .get(i + 1)
                    .map_or(function.code.len() as u32, |next| next.0);
                let mut variants = vec![narrowed(&artifact, f, *at, end)];
                if *op == Op::Suspend && args[4] == SUSPEND_DELEGATE {
                    delegations += 1;
                    variants.extend(returning(&artifact, f, i).map(|a| narrowed(&a, f, *at, end)));
                }
                for variant in variants {
                    let bytes = variant.encode();
                    let Ok(verified) = Realm::verify_bytecode(&bytes) else {
                        refused += 1;
                        continue;
                    };
                    functions += 1;
                    kinds.insert(*op as u8);
                    let all = answer(restoring_all(Realm::verify_bytecode(&bytes).unwrap()));
                    let live = answer(verified);
                    if live != all {
                        differ.push(format!(
                            "{op:?} at {at} of `{statement}`:\n live {live}\n all  {all}"
                        ));
                    }
                }
            }
        }
    }
    println!(
        "{functions} functions over {} instruction kinds and {delegations} delegation points, {refused} refused, {} differ",
        kinds.len(),
        differ.len()
    );
    assert!(functions > 400 && kinds.len() >= 30 && delegations >= 3);
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}
