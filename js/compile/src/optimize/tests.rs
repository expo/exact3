//! The oracle compiles the same source with the emitter alone, before any
//! simplification, suspension points included. The
//! generated programs expose reads after synchronous throws, throws into a
//! suspended yield, pending returns and nested finalizers across turns.
use super::{Graph, Omit, Site};
use crate::{compile_artifact, Compiler};
use exact_js_syntax::{Mode, Options};
use exact_js_vm::Realm;
use exact_js_vm_api::*;

struct Quiet;
impl Host for Quiet {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        unreachable!()
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        unreachable!()
    }
}

#[derive(Clone, Copy)]
enum Form {
    Reference,
    Current,
    ForgetHandlers,
    /// The passes run on the emitter's functions with one case left out, or
    /// with none.
    Omitting(Option<Omit>),
}

fn realm(source: &str, form: Form) -> Realm {
    admitted(source, form).unwrap()
}

/// The realm with the program loaded, or the verifier's refusal of it.
fn admitted(source: &str, form: Form) -> Result<Realm, String> {
    let m = exact_js_syntax::parse(source, Mode::Module, &Options::default()).unwrap();
    let a = match form {
        Form::Current => compile_artifact(&m).unwrap(),
        Form::Reference | Form::ForgetHandlers | Form::Omitting(_) => {
            let mut compiler = Compiler::new(&m);
            compiler.optimize = false;
            let mut a = compiler.module().unwrap();
            for f in &mut a.functions {
                let mut graph = Graph::decode(f);
                match form {
                    Form::ForgetHandlers => graph.unwind.fill(None),
                    Form::Omitting(omit) => graph.omit = omit,
                    _ => continue,
                }
                graph.forward(true);
                graph.remove_dead(f.reg_count as usize, true);
                if matches!(form, Form::Omitting(_)) {
                    graph.thread();
                }
                graph.encode(f, &mut Vec::new());
            }
            a
        }
    };
    let wire = a.encode();
    let mut realm = Realm::new(Default::default(), Default::default());
    let verified = Realm::verify_bytecode(&wire).map_err(|refusal| format!("{refusal:?}"))?;
    realm.load(verified).unwrap();
    Ok(realm)
}

/// A turn's answer, or how it failed.
fn outcome(r: &mut Realm, n: u32) -> String {
    match r.start_call(
        "step",
        &[Value::Number(f64::from(n))],
        &[Shape::Number],
        &Shape::String,
        &mut Quiet,
    ) {
        CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
        other => format!("{other:?}"),
    }
}

/// What a generated program answers in both modes and from each
/// continuation of the image taken after its first turn, or its refusal.
fn outcomes(source: &str, form: Form) -> Vec<String> {
    let mut seen = vec![];
    for mode in [0, 1] {
        let mut r = match admitted(source, form) {
            Ok(r) => r,
            Err(refusal) => {
                seen.push(refusal);
                continue;
            }
        };
        seen.push(outcome(&mut r, mode));
        let Ok(image) = r.snapshot() else {
            seen.push("no image".into());
            continue;
        };
        for a in [2, 3, 4] {
            let mut fork = Realm::fork(&image).unwrap();
            seen.extend([a, 2, 2, 2].map(|action| outcome(&mut fork, action)));
        }
    }
    seen
}

fn turn(r: &mut Realm, n: u32) -> String {
    match r.start_call(
        "step",
        &[Value::Number(f64::from(n))],
        &[Shape::Number],
        &Shape::String,
        &mut Quiet,
    ) {
        CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
        other => panic!("unexpected turn {other:?}"),
    }
}

fn turns(r: &mut Realm, actions: &[u32]) -> Vec<String> {
    actions.iter().map(|&a| turn(r, a)).collect()
}

fn program(before: &str, effect: &str, cleanup: &str, inner: bool) -> String {
    let body = format!("{before}; {effect}; x=91; log+='n'+x;");
    let body = if inner {
        format!("try {{ {body} }} finally {{ log+='i'+x; x+=3; }}")
    } else {
        body
    };
    format!(
        r#"
let log='';
function fail(v) {{ if(v & 1) throw 13; return 2; }}
function* task(mode) {{
    let x=5, y=17;
    const obj={{get key() {{ return fail(mode); }} }};
    try {{ {body} }}
    catch(e) {{ log+='c'+x+','+e; y=x+2; yield y; }}
    finally {{ log+='f'+x; {cleanup}; log+='z'+x; }}
    return x+y;
}}
let gen;
export function step(action) {{
    try {{
        if(action<2) gen=task(action);
        const r=action===3 ? gen.throw(7) : action===4 ? gen.return(23) : gen.next(11);
        return log+'|'+r.done+'|'+r.value;
    }} catch(e) {{ return log+'!'+e; }}
}}"#
    )
}

/// The generated programs: what runs before the effect, the effect, the
/// finalizer's cleanup, and whether an inner finalizer encloses them.
fn programs() -> Vec<String> {
    let mut sources = vec![];
    for before in ["x=y", "x=mode ? 31 : 7", "y=x; x=y+mode"] {
        for effect in ["x=fail(mode)", "x=obj.key", "x=yield x", "x=yield* [x,y]"] {
            for cleanup in ["x+=1", "x+=yield y", "if(mode) return x"] {
                for inner in [false, true] {
                    sources.push(program(before, effect, cleanup, inner));
                }
            }
        }
    }
    sources
}

#[test]
fn generated_abrupt_exits_and_resumptions_match_previous_compiler() {
    let mut cases = 0;
    for source in programs() {
        for mode in [0, 1] {
            let mut reference = realm(&source, Form::Reference);
            let mut current = realm(&source, Form::Current);
            assert_eq!(
                turn(&mut current, mode),
                turn(&mut reference, mode),
                "{source}"
            );
            let old = reference.snapshot().unwrap();
            let new = current.snapshot().unwrap();
            let image = Realm::encode_snapshot(&new);
            for a in [2, 3, 4] {
                let actions = [a, 2, 2, 2];
                let expected = turns(&mut Realm::fork(&old).unwrap(), &actions);
                let mut fork = Realm::fork(&new).unwrap();
                let mut restored = Realm::from_checkpoint(&image, Default::default()).unwrap();
                assert_eq!(turns(&mut fork, &actions), expected, "{source} {mode} {a}");
                assert_eq!(
                    turns(&mut restored, &actions),
                    expected,
                    "{source} {mode} {a}"
                );
                assert_eq!(fork.fuel_spent(), restored.fuel_spent());
                assert_eq!(fork.charged_bytes(), restored.charged_bytes());
                assert_eq!(
                    Realm::encode_snapshot(&fork.snapshot().unwrap()).bytes,
                    Realm::encode_snapshot(&restored.snapshot().unwrap()).bytes
                );
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 432);
}

/// A suspension point writes its two destinations when it resumes. With
/// copies forwarded into them, or with the two free to share a register
/// with each other or with a name live after the point, generated programs
/// answer otherwise or are refused; with neither case left out the same
/// passes answer as the emitter alone.
#[test]
fn seeded_suspension_cases_left_out_change_generated_answers() {
    let cases = [Omit::SuspendCopies, Omit::SuspendConflicts];
    let mut differing = [0; 2];
    for source in programs() {
        let reference = outcomes(&source, Form::Reference);
        assert_eq!(
            outcomes(&source, Form::Omitting(None)),
            reference,
            "{source}"
        );
        for (count, case) in differing.iter_mut().zip(cases) {
            *count += usize::from(outcomes(&source, Form::Omitting(Some(case))) != reference);
        }
    }
    println!("programs differing with a case left out: {differing:?} of 72");
    assert!(differing.iter().all(|&n| n > 0), "{differing:?}");
}

#[test]
fn deleting_the_throw_edge_changes_a_generated_answer() {
    let source = program("x=y", "x=fail(mode)", "x+=1", false);
    let reference = turns(&mut realm(&source, Form::Reference), &[1, 2]);
    assert_eq!(
        turns(&mut realm(&source, Form::Current), &[1, 2]),
        reference
    );
    assert_ne!(
        turns(&mut realm(&source, Form::ForgetHandlers), &[1, 2]),
        reference
    );
}

#[test]
fn removed_copies_owe_no_dispatch_debit() {
    let source = "export function f(a,b){let x=a;let y=x;return y+b}";
    let m = exact_js_syntax::parse(source, Mode::Module, &Options::default()).unwrap();
    let mut c = Compiler::new(&m);
    c.optimize = false;
    let old = c.module().unwrap();
    let new = compile_artifact(&m).unwrap();
    let copies = |f: &super::Body| {
        Graph::decode(f)
            .sites
            .iter()
            .filter(|s| matches!(s, Site::Charged(i) if i.op == super::Op::Move))
            .count()
    };
    assert!(copies(&old.functions[0]) >= 4);
    assert_eq!(copies(&new.functions[0]), 0);
}

#[test]
fn conditional_exits_keep_effect_order_across_yield_and_finally() {
    for test in [
        "!((tick(1) && tick(2)) || tick(3))",
        "tick(4) && (yield tick(5)) || tick(6)",
        "!(tick(7) || (yield tick(8))) && tick(9)",
        "tick(10) && (mode ? tick(11) : tick(12))",
    ] {
        let source = format!(
            r#"
            let g, log='';
            function* run(mode) {{
                function tick(n) {{ log+=n+','; if(mode===1 && n%3===0) throw n; return n&1; }}
                try {{ if({test}) log+='Y'; else log+='N'; }}
                catch(e) {{log+='C'+e;}} finally {{log+='F';}}
                return 19;
            }}
            export function step(a) {{
                if(a<2) g=run(a);
                const r=a===3 ? g.return(42) : g.next(true);
                return log+'|'+r.done+'|'+r.value;
            }}"#
        );
        for mode in [0, 1] {
            for resume in [2, 3] {
                let steps = [mode, resume, 2];
                assert_eq!(
                    turns(&mut realm(&source, Form::Current), &steps),
                    turns(&mut realm(&source, Form::Reference), &steps),
                    "{test}"
                );
            }
        }
    }
}

#[test]
fn independent_scalar_temporaries_share_a_short_frame() {
    let source = "export function step(a,b){ let x=a; let y=b; let z=x+y; let q=z-y; let t=q+x; return t+z; }";
    let m = exact_js_syntax::parse(source, Mode::Module, &Options::default()).unwrap();
    let mut c = Compiler::new(&m);
    c.optimize = false;
    let old = c.module().unwrap();
    let new = compile_artifact(&m).unwrap();
    let (before, after) = (old.functions[0].reg_count, new.functions[0].reg_count);
    assert!(
        after <= 5 && after < before,
        "{before} -> {after} registers"
    );
}

#[cfg(debug_assertions)]
#[test]
fn every_fuel_cut_of_an_abrupt_resume_matches_scalar_dispatch() {
    let source = program("x=y", "x=yield x", "x+=yield y", true);
    let mut r = realm(&source, Form::Current);
    turn(&mut r, 0);
    let image = Realm::encode_snapshot(&r.snapshot().unwrap());
    for action in [2, 3, 4] {
        let call = |r: &mut Realm| {
            r.start_call(
                "step",
                &[Value::Number(f64::from(action))],
                &[Shape::Number],
                &Shape::String,
                &mut Quiet,
            )
        };
        let mut full =
            Realm::from_launch_snapshot(&image, Default::default(), Default::default()).unwrap();
        let before = full.fuel_spent();
        let expected = call(&mut full);
        let spent = full.fuel_spent() - before;
        for budget in 0..=spent + 1 {
            let limits = Limits {
                call_fuel: budget,
                ..Default::default()
            };
            let mut fast = Realm::from_launch_snapshot(&image, limits, Default::default()).unwrap();
            let mut scalar =
                Realm::from_launch_snapshot(&image, limits, Default::default()).unwrap();
            scalar.seed_general_dispatch();
            let actual = call(&mut fast);
            assert_eq!(actual, call(&mut scalar), "{action} at {budget}");
            assert_eq!(fast.fuel_spent(), scalar.fuel_spent());
            assert_eq!(fast.is_retired(), scalar.is_retired());
            if budget >= spent {
                assert_eq!(actual, expected);
                assert_eq!(
                    Realm::encode_snapshot(&fast.snapshot().unwrap()).bytes,
                    Realm::encode_snapshot(&scalar.snapshot().unwrap()).bytes
                );
            } else {
                assert_eq!(
                    actual,
                    CallOutcome::Settled(Err(Failure::Limit(LimitKind::Fuel)))
                );
            }
        }
    }
}

#[test]
fn a_window_argument_can_overwrite_only_a_value_dead_on_both_exits() {
    use super::{Body, HandlerRange, Op};
    for read_after_throw in [false, true] {
        let mut body = Body::new("", 6);
        body.emit(Op::LoadInt, &[2, 7]);
        body.emit(Op::Move, &[4, 2]);
        let start = body.emit(Op::CallMethod, &[1, 0, 3, 4, 1]);
        let end = body.emit(Op::Return, &[1]);
        let catch = body.emit(Op::Return, &[if read_after_throw { 2 } else { 5 }]);
        body.handlers.push(HandlerRange {
            start,
            end,
            handler_pc: catch,
            catch_reg: 5,
        });
        super::simplify(&mut body, &mut Vec::new(), 1, 11);
        let graph = Graph::decode(&body);
        let copies = graph
            .sites
            .iter()
            .filter(|site| matches!(site, Site::Charged(i) if i.op==Op::Move))
            .count();
        assert_eq!(
            copies,
            usize::from(read_after_throw),
            "read in handler {read_after_throw}"
        );
    }
}

/// A call can read a consecutive pair in the entry window. The argument
/// values must still be snapshots when evaluating a later argument writes
/// their source, throws, invokes user code or suspends.
#[test]
fn arguments_stay_in_order_when_the_call_reads_their_sources() {
    let source = r#"
function pair(a,b) { return 10*a+b; }
function direct(x,y) { return pair(x,y); }
function* suspended(x) { return pair(x, yield (x=8)); }
export function step() {
    let x=2, log="";
    const obj={get m(){ log+="g"; return pair; }};
    const v={valueOf(){log+="v"; return 3;}};
    const ok=obj.m(x, (x=+v));
    try { obj.m(x, (()=>{ log+="t"; throw 1; })()); } catch(e) {log+="c";}
    const g=suspended(4), first=g.next(), last=g.next(6);
    return [direct(1,7),ok,log,first.value,last.value].join("/");
}"#;
    let module = exact_js_syntax::parse(source, Mode::Module, &Default::default()).unwrap();
    let moves = |a: exact_js_vm_api::bytecode::BytecodeArtifact| {
        a.functions
            .iter()
            .map(|f| {
                Graph::decode(f)
                    .sites
                    .iter()
                    .filter(|s| matches!(s, Site::Charged(i) if i.op == super::Op::Move))
                    .count()
            })
            .sum::<usize>()
    };
    let before = moves(crate::compile_artifact_for_schedule_11(&module).unwrap());
    let after = moves(compile_artifact(&module).unwrap());
    assert!(after < before, "{after} moves, previously {before}");
    let mut r = realm(source, Form::Current);
    assert_eq!(turn(&mut r, 0), "17/23/gvgtc/8/46");
}

#[test]
fn a_redirected_definition_cannot_cross_a_write_to_its_destination() {
    use super::{Body, Op};
    let read = |clobber: bool, seed: bool| {
        let mut body = Body::new("step", 3);
        body.emit(Op::LoadInt, &[if seed { 1 } else { 2 }, 18]);
        if clobber {
            body.emit(Op::LoadInt, &[1, 7]);
            body.emit(Op::StoreGlobal, &[0, 1]);
        }
        if !seed {
            body.emit(Op::Move, &[1, 2]);
        }
        body.emit(Op::Return, &[1]);
        let mut graph = Graph::decode(&body);
        // Only register 1 is live after the copy.
        let mut live = vec![0; graph.sites.len() + 1];
        live[graph.sites.len() - 1] = 2;
        let changed = graph.destinations(&live, 1);
        graph.encode(&mut body, &mut Vec::new());
        let mut artifact = bytecode::BytecodeArtifact::new(vec![body]);
        artifact.globals = 1;
        let code = Realm::verify_bytecode(&artifact.encode()).unwrap();
        let mut realm = Realm::new(Default::default(), Default::default());
        realm.load(code).unwrap();
        let result = realm.start_call("step", &[], &[], &Shape::Number, &mut Quiet);
        (changed, result)
    };
    let answer = |n| CallOutcome::Settled(Ok(Value::Number(n)));
    assert_eq!(read(false, false), (true, answer(18.)));
    assert_eq!(read(true, false), (false, answer(18.)));
    assert_eq!(read(true, true).1, answer(7.));
}

#[test]
fn a_closure_inherits_only_initializations_that_reach_its_creation() {
    let source = r#"
export function step() {
    let value = 2;
    const good = () => () => ++value;
    const read = () => late;
    let caught = false;
    try { read(); } catch (e) { caught = e instanceof ReferenceError; }
    let late = 9;
    return [good()(), read(), caught].join("/");
}"#;
    let module = exact_js_syntax::parse(source, Mode::Module, &Default::default()).unwrap();
    let mut artifact = compile_artifact(&module).unwrap();
    let count = |a: &bytecode::BytecodeArtifact| {
        a.functions
            .iter()
            .map(|f| {
                Graph::decode(f)
                    .sites
                    .iter()
                    .filter(|s| matches!(s, Site::Charged(i) if i.op == super::Op::CheckBinding))
                    .count()
            })
            .sum::<usize>()
    };
    let old = crate::compile_artifact_for_schedule_11(&module).unwrap();
    assert!(
        count(&artifact) < count(&old),
        "{} checks, previously {}",
        count(&artifact),
        count(&old)
    );
    let run = |a: &bytecode::BytecodeArtifact| {
        let mut r = Realm::new(Default::default(), Default::default());
        r.load(Realm::verify_bytecode(&a.encode()).unwrap())
            .unwrap();
        turn(&mut r, 0)
    };
    assert_eq!(run(&artifact), "3/9/true");
    for f in &mut artifact.functions {
        let mut graph = Graph::decode(f);
        for site in &mut graph.sites {
            if matches!(site, Site::Charged(i) if i.op == super::Op::CheckBinding) {
                *site = Site::Bypass;
            }
        }
        graph.encode(f, &mut Vec::new());
    }
    assert_eq!(run(&artifact), "3/9/false");
}

#[test]
fn undefined_at_a_join_requires_every_incoming_path() {
    use super::{Body, Op};
    let read = |write: bool, seed: bool| {
        let mut f = Body::new("step", 3);
        f.emit(Op::LoadUndef, &[1]);
        let branch = f.emit_wide(Op::JumpIfTrue, &[0, 0]) as usize;
        if write {
            f.emit(Op::LoadInt, &[1, 23]);
        }
        let join = f.emit(Op::LoadUndef, &[1]);
        f.code[branch + 6..branch + 10].copy_from_slice(&join.to_le_bytes());
        f.emit(Op::LoadUndef, &[2]);
        f.emit(Op::StrictEq, &[0, 1, 2]);
        f.emit(Op::Return, &[0]);
        let mut g = Graph::decode(&f);
        if seed {
            g.sites[3] = Site::Bypass;
        }
        g.undefined(3);
        let redundant = matches!(g.sites[if write { 3 } else { 2 }], Site::Bypass);
        g.encode(&mut f, &mut Vec::new());
        let a = bytecode::BytecodeArtifact::new(vec![f]);
        let mut r = Realm::new(Default::default(), Default::default());
        r.load(Realm::verify_bytecode(&a.encode()).unwrap())
            .unwrap();
        let value = r.start_call(
            "step",
            &[Value::Bool(false), Value::Number(12.), Value::Number(34.)],
            &[Shape::Bool, Shape::Number, Shape::Number],
            &Shape::Bool,
            &mut Quiet,
        );
        (redundant, value)
    };
    let answer = |b| CallOutcome::Settled(Ok(Value::Bool(b)));
    assert_eq!(read(false, false), (true, answer(true)));
    assert_eq!(read(true, false), (false, answer(true)));
    assert_eq!(read(true, true), (true, answer(false)));
}

fn check_seeded_turns(source: &str, actions: &[u32], expected: &[&str], _seed: crate::Seeds) {
    let check = |r: &mut Realm| {
        let answers = turns(r, actions);
        if answers == expected {
            Ok(())
        } else {
            Err(answers)
        }
    };
    check(&mut realm(source, Form::Current)).expect("ordinary compiler");
    #[cfg(debug_assertions)]
    {
        let mut seeded = crate::temporaries_tests::realm(source, _seed);
        let answers = check(&mut seeded).expect_err("the law must refuse the compiler defect");
        eprintln!("expected {expected:?}, seeded compiler answered {answers:?}");
    }
}

#[test]
fn the_bottom_test_runs_before_entry_and_after_update_or_continue() {
    let source = r#"
export function step(n) {
    let log="", i=0;
    const stop={get n(){ log+="g"; return {valueOf(){log+="v"; return n;}}; }};
    for(;i<stop.n;i++) { try {log+=i; continue;} finally {log+="f";} }
    do {log+="d";} while(false);
    const iter={ [Symbol.iterator](){log+="I"; return this;},
        next(){log+="N"; return {value:1,done:false};}, return(){log+="R"; return {}; } };
    for(const x of iter) { log+=x; break; }
    for(const k in {a:1,b:2}) log+=k;
    return log;
}"#;
    check_seeded_turns(
        source,
        &[0, 2],
        &["gvdIN1Rab", "gv0fgv1fgvdIN1Rab"],
        crate::Seeds {
            skip_entry_test: true,
            ..Default::default()
        },
    );
}

#[test]
fn only_primitive_literals_leave_a_loop() {
    let source = r#"
export function step(n) {
    let reads=0, conversions=0, s=0;
    const o={get bound(){ reads++; return {valueOf(){ conversions++; return n; }}; }};
    for(let i=0;i<o.bound;i++) { s+=i*3; if ((i & 7) === 7 || o.bound === false || o === null) break; }
    return [s,reads,conversions].join("/");
}"#;
    let module = exact_js_syntax::parse(source, Mode::Module, &Default::default()).unwrap();
    let a = compile_artifact(&module).unwrap();
    let loop_loads = |a: &bytecode::BytecodeArtifact| {
        a.functions
            .iter()
            .find_map(|f| {
                let g = Graph::decode(f);
                let mut range = g.sites.iter().enumerate().find_map(|(pc, site)| {
                    let Site::Charged(i) = site else { return None };
                    match i.normal() {
                        super::Normal::Test(to) | super::Normal::Jump(to) if to < pc => {
                            Some(to..pc)
                        }
                        _ => None,
                    }
                })?;
                Some(range.any(|pc| {
                    let Site::Charged(i) = g.sites[pc] else {
                        return false;
                    };
                    match i.op {
                        super::Op::LoadInt => [1, 3, 7].contains(&i.args[1]),
                        super::Op::LoadBool | super::Op::LoadNull => true,
                        _ => false,
                    }
                }))
            })
            .expect("counted loop")
    };
    assert!(loop_loads(
        &crate::compile_artifact_for_schedule_11(&module).unwrap()
    ));
    assert!(!loop_loads(&a));
    check_seeded_turns(
        source,
        &[3],
        &["9/7/4"],
        crate::Seeds {
            hoist_loop_test: true,
            ..Default::default()
        },
    );
}

#[test]
fn a_single_call_argument_can_use_its_entry_register() {
    use super::{Body, Op};
    let mut f = Body::new("caller", 6);
    f.emit(Op::Move, &[3, 1]);
    f.emit(Op::CallMethod, &[5, 0, 4, 3, 1]);
    f.emit(Op::Return, &[5]);
    let in_place = |single_arguments| {
        let mut g = Graph::decode(&f);
        g.remove_dead(6, single_arguments);
        matches!(g.sites[0], Site::Bypass)
            && matches!(g.sites[1], Site::Charged(i) if i.args[3] == 1)
    };
    assert!(in_place(true));
    assert!(
        !in_place(false),
        "pinning the independent span keeps its copy"
    );
    let source = r#"
export function step(a) {
    const obj={m(v){return v;}};
    const first=obj.m(a);
    function read(x=y,y=7){return x;}
    try {read(undefined,9);} catch(e){return [first,e instanceof ReferenceError].join("/");}
    return "unchecked";
}"#;
    assert_eq!(turn(&mut realm(source, Form::Current), 4), "4/true");
}

#[test]
fn parameter_defaults_keep_the_dead_zone_and_simple_parameters_keep_their_values() {
    let source = r#"
export function step(n) {
    function simple(x,y) { const g=()=>x; y++; return [g(),y,arguments[1]]; }
    function defaults(x=()=>y,y=x()){return y;}
    let caught=false;
    try { defaults(); } catch(e) { caught=e instanceof ReferenceError; }
    function mixed(x=y,y) { return x; }
    let later=false;
    try { mixed(undefined,9); } catch(e) { later=e instanceof ReferenceError; }
    return [simple(3,n), caught, later].join("/");
}"#;
    check_seeded_turns(
        source,
        &[4],
        &["3,5,4/true/true"],
        crate::Seeds {
            in_place_defaults: true,
            ..Default::default()
        },
    );
}

#[test]
fn forwarding_an_argument_refuses_a_later_version_of_its_source() {
    use super::{Body, Op};
    let read = |seed| {
        let mut caller = Body::new("step", 6);
        caller.emit(Op::NewClosure, &[2, 1, 0, 0]);
        caller.emit(Op::Move, &[3, 0]);
        caller.emit(Op::LoadInt, &[0, 9]);
        caller.emit(Op::LoadUndef, &[4]);
        caller.emit(Op::CallMethod, &[5, 2, 4, 3, 1]);
        caller.emit(Op::Return, &[5]);
        let mut graph = Graph::decode(&caller);
        graph.forward(true);
        if seed {
            let Site::Charged(call) = &mut graph.sites[4] else {
                unreachable!()
            };
            call.args[3] = 0;
        }
        graph.encode(&mut caller, &mut Vec::new());
        let mut callee = Body::new("", 2);
        callee.emit(Op::Return, &[1]);
        let a = bytecode::BytecodeArtifact::new(vec![caller, callee]);
        let mut r = Realm::new(Default::default(), Default::default());
        r.load(Realm::verify_bytecode(&a.encode()).unwrap())
            .unwrap();
        r.start_call(
            "step",
            &[Value::Number(3.)],
            &[Shape::Number],
            &Shape::Number,
            &mut Quiet,
        )
    };
    assert_eq!(read(false), CallOutcome::Settled(Ok(Value::Number(3.))));
    assert_eq!(read(true), CallOutcome::Settled(Ok(Value::Number(9.))));
}

#[test]
fn coalescing_keeps_an_independent_receiver_apart_from_the_argument() {
    use super::{Body, Op};
    let mut f = Body::new("caller", 6);
    f.emit(Op::Move, &[4, 1]);
    f.emit(Op::CallMethod, &[5, 2, 0, 4, 1]);
    f.emit(Op::Return, &[1]);
    let mut graph = Graph::decode(&f);
    graph.remove_dead(6, true);
    assert!(matches!(graph.sites[1], Site::Charged(i) if !i.lends_window()));
}

#[test]
fn packing_keeps_an_independent_receiver_apart_from_the_argument() {
    use super::{Body, Op};
    let mut f = Body::new("caller", 5);
    f.emit(Op::CallMethod, &[4, 4, 0, 3, 1]);
    f.emit(Op::Return, &[3]);
    let mut graph = Graph::decode(&f);
    graph.pack(5, 1, true);
    assert!(matches!(graph.sites[0], Site::Charged(i) if !i.lends_window()));
}
