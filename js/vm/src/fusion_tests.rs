//! A fused word completes its instructions as their own words would. Each
//! call here runs twice at every fuel budget within a window of its cost
//! and one past it: once as loaded, and once with every fused word
//! dispatched as its first instruction alone. The two answer or fail alike,
//! spend the same fuel, stop at the same instruction of every frame with
//! the same registers, and leave the same image.
use super::*;
use crate::{verify, Realm};
use exact_js_syntax::{Mode, Options};
use exact_js_vm_api::bytecode::{BytecodeArtifact, Function};
use exact_js_vm_api::{
    CallOutcome, EncodedSnapshot, Host, HostArg, HostValue, JsRealm, Limits, RequestId,
    SessionInputs, Shape, Value,
};

struct Quiet;
impl Host for Quiet {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        unreachable!()
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        unreachable!()
    }
}

/// Every fused form: each comparison with a branch of either sense (the
/// first operand of `||` branches when true), on
/// numbers and on values the general path compares; a module binding, a
/// captured variable through its cell with and without a check, read
/// before it is initialised too; a constant and a sum or a bitwise
/// operator, on integers, on numbers that are not, and on values the
/// general path converts; two copies, and `undefined` and a copy; a loop's
/// back edge.
const SOURCE: &str = r#"
let G = 3;
const mixed = [1, "2", null, undefined, {}, true, 2.5, "x", 0, -1];
function tests(n, a, b) {
    let s = 0;
    for (let i = 0; i < n; i++) {
        s += i;
        if (i <= a) s += 1;
        if (!(i <= b)) s += 2;
        if (i > b) s += 3;
        if (!(i > a)) s += 4;
        if (i >= a) s += 5;
        if (!(i >= b)) s += 6;
        if (!(i < a)) s += 7;
        if (a === b) s += 8;
        if (a !== i) s += 9;
        if (a == null) s += 10;
        if (b != null) s += 11;
        if (i < a || i <= b) s += 12;
        if (i <= a || i >= b) s += 13;
        if (i > b || i >= a) s += 14;
        if (i >= b || i > a) s += 15;
        if (a === b || a == null) s += 16;
        if (b == null || a === i) s += 17;
        s = s + 1;
        s += (a & 3) + (i | 4) + (i ^ 6) + (i << 2) + (-i >> 1) + (-i >>> 1);
        s += (i * 1e10 + 0.5) | 0;
    }
    return s + G;
}
function pair(x, y) {
    return tests(x, y, x) + tests(1, x, y);
}
function cells(n) {
    let c = 0;
    const twice = () => c + c;
    const bump = () => { c = c + 1; return c; };
    let s = 0;
    for (let i = 0;; i++) { if (i >= n) break; s += bump() + twice(); }
    return s;
}
function captured(p) {
    return () => { p = p + 2; return p; };
}
function early() {
    const read = () => late;
    try { return read(); } catch (e) { return -7; } finally { G = G + 1; }
    let late = 1;
}
export function run(k) {
    if (k < 100) return String(tests(k % 4, mixed[k % 10], mixed[(k * 7 + 3) % 10]));
    if (k < 110) return String(cells(k - 100));
    if (k < 120) { const next = captured(k); return String(next() + next()); }
    if (k < 130) return String(pair(k - 120, mixed[k % 10]));
    return String(early());
}
"#;

fn loaded(wire: &[u8]) -> Realm {
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(Realm::verify_bytecode(wire).unwrap()).unwrap();
    r
}

/// The opcode of each fused word in the loaded program.
fn fused_words(r: &Realm) -> Vec<u8> {
    let program = r.program().unwrap();
    program
        .functions
        .iter()
        .flat_map(|f| f.code.iter().map(|cell| cell.word))
        .filter(|w| w.scalar().0 != w.0 && w.reduction_index().is_none())
        .map(|w| w.0 as u8)
        .collect()
}

fn call(r: &mut Realm, export: &str, argument: u32) -> CallOutcome {
    r.start_call(
        export,
        &[Value::Number(f64::from(argument))],
        &[Shape::Number],
        &Shape::String,
        &mut Quiet,
    )
}

/// Runs `export(argument)` from `image` at every budget within `window` of
/// its cost, fused and not, and answers the first difference between the
/// two.
fn difference(
    image: &EncodedSnapshot,
    export: &str,
    argument: u32,
    window: u64,
    mutate: impl Fn(&mut Realm),
) -> Option<String> {
    let restored = |fuel: u64, unfused: bool| {
        let limits = Limits {
            call_fuel: fuel,
            ..Default::default()
        };
        let mut r = Realm::from_launch_snapshot(image, limits, Default::default()).unwrap();
        r.unfused = unfused;
        if !unfused {
            mutate(&mut r);
        }
        r
    };
    let mut whole = restored(Limits::default().call_fuel, true);
    let before = whole.fuel_spent();
    let expected = call(&mut whole, export, argument);
    let spent = whole.fuel_spent() - before;
    for budget in spent.saturating_sub(window)..=spent + 1 {
        let (mut fused, mut scalar) = (restored(budget, false), restored(budget, true));
        let (got, want) = (
            call(&mut fused, export, argument),
            call(&mut scalar, export, argument),
        );
        let at = format!("{export}({argument}) at fuel {budget} of {spent}");
        if got != want {
            return Some(format!("{at}: {got:?}, not {want:?}"));
        }
        if budget >= spent && got != expected {
            return Some(format!("{at}: {got:?}, not the whole call's {expected:?}"));
        }
        // Where each stopped: every frame's index and the registers, before
        // retirement cleared them.
        if fused.cut != scalar.cut {
            return Some(format!(
                "{at}: stopped at {:?}, not {:?}",
                fused.cut.as_ref().map(|(frames, _)| frames),
                scalar.cut.as_ref().map(|(frames, _)| frames)
            ));
        }
        if fused.fuel_spent() != scalar.fuel_spent() || fused.is_retired() != scalar.is_retired() {
            return Some(format!(
                "{at}: spent {}, not {}",
                fused.fuel_spent(),
                scalar.fuel_spent()
            ));
        }
        if budget >= spent
            && Realm::encode_snapshot(&fused.snapshot().unwrap()).bytes
                != Realm::encode_snapshot(&scalar.snapshot().unwrap()).bytes
        {
            return Some(format!("{at}: the images differ"));
        }
    }
    None
}

fn compiled() -> (EncodedSnapshot, Vec<u8>) {
    let m = exact_js_syntax::parse(SOURCE, Mode::Module, &Options::default()).unwrap();
    let wire = exact_js_compile::compile_artifact(&m).unwrap().encode();
    let r = loaded(&wire);
    let words = fused_words(&r);
    (Realm::encode_snapshot(&r.snapshot().unwrap()), words)
}

/// A call's own instructions spend under 1,500 units; the rest of its cost
/// is spent before them, alike in both runs.
const OWN: u64 = 1600;
#[test]
fn a_fused_word_is_its_instructions_at_every_fuel_cut() {
    let (image, words) = compiled();
    let missing: Vec<u8> = (FUSED..FUSED + SCALAR.len() as u8)
        .filter(|opcode| !words.contains(opcode))
        .map(|opcode| opcode - FUSED)
        .collect();
    assert!(
        missing.is_empty(),
        "missing fused words {missing:?}: schedule 12 rotates conditional back edges; cells exercises CheckFuel/Jump on its unconditional back edge"
    );
    // Numbers; a string, null, undefined, an object and a boolean beside
    // numbers; cells; a captured parameter; a read before initialisation.
    for argument in [19, 18, 11, 2, 3, 15, 6, 103, 112, 121, 122, 126, 140] {
        assert_eq!(difference(&image, "run", argument, OWN, |_| {}), None);
    }
    // And from no fuel at all.
    for argument in [19, 122, 140] {
        assert_eq!(difference(&image, "run", argument, u64::MAX, |_| {}), None);
    }
}

/// A program whose test at 2 branches, for an argument of one, to the
/// instruction at `taken`: 5 is the second instruction of the fused pair
/// `Le`, `JumpIfFalse` at 4.
fn pair_program(taken: usize) -> Vec<u8> {
    use exact_js_vm_api::bytecode::Op::*;
    // Branch targets are byte offsets, known once the code is laid out.
    let assemble = |taken: u32, greater: u32| {
        let mut f = Function::new("run", 5);
        let mut at = vec![];
        for (op, args) in [
            (LoadInt, &[2, 1][..]),
            (LoadBool, &[1, 0]),
            (StrictEq, &[3, 0, 2]),
            (JumpIfTrue, &[3, taken]),
            (Le, &[1, 0, 2]),
            (JumpIfFalse, &[1, greater]),
            (Return, &[2]),
            (LoadInt, &[4, 9]),
            (Return, &[4]),
        ] {
            at.push(f.emit(op, args));
        }
        (f, at)
    };
    let (_, at) = assemble(0, 0);
    let (f, _) = assemble(at[taken], at[7]);
    BytecodeArtifact::new(vec![f]).encode()
}

/// What the pair program answers for `n` with `fuel`, fused or not, and
/// the fuel it spent.
fn pair_run(wire: &[u8], n: i32, unfused: bool, fuel: u64) -> (Result<V, String>, u64) {
    let program = verify::verify_checkpoint_bytecode(wire, verify::LINKED).unwrap();
    let mut r = Realm::new(Limits::default(), SessionInputs::default());
    r.state.program = Some(program);
    r.unfused = unfused;
    r.remaining = fuel;
    let before = r.state.fuel;
    let result = r
        .run(0, V::UNDEFINED, &[V::int(n)], &mut Quiet)
        .map_err(|e| format!("{e:?}"));
    (result, r.state.fuel - before)
}

/// A branch into the second instruction of a fused pair meets that
/// instruction's own word: for an argument of one the test at 2 jumps to
/// the branch at 5 with the register the pair's test would have written
/// still false, so the branch is taken and the call answers 9; a pair
/// entered at its test computes `1 <= 1`, falls through and answers 1.
#[test]
fn a_branch_into_a_fused_pair_runs_the_instruction_it_names() {
    let wire = pair_program(5);
    {
        let p = verify::verify_checkpoint_bytecode(&wire, verify::LINKED).unwrap();
        let fused: Vec<u8> = p.0.functions[0]
            .code
            .iter()
            .map(|c| c.word.0 as u8)
            .collect();
        assert_eq!((fused[2], fused[4]), (F_STRICT_EQ_JT, F_LE_JF));
    }
    let run = |n: i32, unfused: bool, fuel: u64| pair_run(&wire, n, unfused, fuel);
    for (n, answer) in [(0, 1), (1, 9), (5, 9)] {
        assert_eq!(run(n, true, 100).0, Ok(V::int(answer)));
        assert_eq!(run(n, false, 100).0, Ok(V::int(answer)));
        for fuel in 0..12 {
            assert_eq!(run(n, false, fuel), run(n, true, fuel), "{n} at {fuel}");
        }
    }
}

/// Seeded: the branch moved by one instruction, onto the pair's test,
/// re-evaluates it, so an argument of one answers 1 where the check wants
/// 9.
#[test]
fn seeded_a_branch_onto_the_pair_test_is_refused() {
    let wire = pair_program(4);
    assert_eq!(pair_run(&wire, 1, false, 100).0, Ok(V::int(1)));
    assert_eq!(pair_run(&wire, 1, true, 100).0, Ok(V::int(1)));
}

/// The check refuses a fused test that branches on the opposite sense, a
/// fused constant or copy that names another integer or register, and
/// fused instructions that take no fuel.
#[test]
fn seeded_a_wrong_branch_and_an_unpaid_instruction_are_refused() {
    let (image, _) = compiled();
    let flipped = |r: &mut Realm| {
        let program = std::rc::Rc::get_mut(&mut r.state.program.as_mut().unwrap().0).unwrap();
        let cells = program.functions.iter_mut().flat_map(|f| f.code.iter_mut());
        for word in cells.map(|cell| &mut cell.word) {
            if (F_LT_JF..=F_EQ_JT).contains(&(word.0 as u8)) {
                word.0 ^= 1;
            }
        }
    };
    assert!(difference(&image, "run", 19, OWN, flipped).is_some());
    let renamed = |opcodes: &'static [u8], bit: u32| {
        move |r: &mut Realm| {
            let program = std::rc::Rc::get_mut(&mut r.state.program.as_mut().unwrap().0).unwrap();
            let cells = program.functions.iter_mut().flat_map(|f| f.code.iter_mut());
            for word in cells.map(|cell| &mut cell.word) {
                if opcodes.contains(&(word.0 as u8)) {
                    word.0 ^= 1 << bit;
                }
            }
        }
    };
    assert!(difference(&image, "run", 19, OWN, renamed(&[F_INT_BITWISE], 20)).is_some());
    for copy in [F_MOVE_MOVE, F_UNDEF_MOVE] {
        let other = renamed(
            if copy == F_MOVE_MOVE {
                &[F_MOVE_MOVE]
            } else {
                &[F_UNDEF_MOVE]
            },
            MOVE_SHIFT,
        );
        assert!(
            difference(&image, "run", 122, OWN, other).is_some(),
            "{copy}"
        );
    }
    let unpaid = |r: &mut Realm| r.fused_unpaid = true;
    assert!(difference(&image, "run", 19, OWN, unpaid).is_some());
    // A fused copy stopped by the fuel that makes its second copy anyway
    // spends, answers and retires alike: only where it stopped differs.
    let late = |r: &mut Realm| r.fused_late_copy = true;
    let found = difference(&image, "run", 122, OWN, late).unwrap_or_default();
    assert!(found.contains("stopped at"), "{found}");
}
