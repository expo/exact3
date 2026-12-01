//! The judge: `js/vm` and the floor run one verified artifact, call by
//! call, live, forked and restored, and every reading is compared: the
//! answer or the refusal, the fuel spent, and the heap.
//!
//! What the two engines can be compared on today:
//! - the answer or the refusal of every call, whole and at every fuel
//!   budget up to one past the larger spend;
//! - the fuel each call spends (the floor keeps its own schedule,
//!   `SCHEDULE.md`, whose units are not `js/vm`'s, so the whole-call fuel
//!   is a reading, not a law);
//! - the least heap limit at which each call completes, found on each side
//!   (`js/vm` charges its realm, the floor its words in use, so the two
//!   thresholds are readings), and the floor's answer at limits from its
//!   own threshold up against `js/vm`'s answer: the floor's refusal is
//!   monotone in the limit, so every one of them must complete.
//!
//! A limit retires a `js/vm` realm, so a cut is observable only as its
//! refusal. The floor's restore reads its own image; `js/vm`'s restores
//! its checkpoint.
pub mod kernels;
use exact_js_floor::{gc, heap::Vm, value::*, Config, Stop};
use exact_js_syntax::Mode;
use exact_js_vm::{Realm, VerifiedBytecode};
use exact_js_vm_api::{bytecode::BytecodeArtifact, *};

pub struct Quiet;
impl Host for Quiet {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected post")
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected host call")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Number(u64),
    Thrown,
    Fuel,
    Heap,
    /// The floor met something it leaves out.
    LeftOut(String),
    Other(String),
}
impl Answer {
    fn number(n: f64) -> Self {
        Self::Number(if n.is_nan() {
            f64::NAN.to_bits()
        } else {
            n.to_bits()
        })
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub answer: Answer,
    pub spent: u64,
    pub bytes: usize,
}

pub struct Program {
    pub artifact: BytecodeArtifact,
    pub verified: VerifiedBytecode,
}
impl Program {
    pub fn new(source: &str) -> Self {
        let m = exact_js_syntax::parse(source, Mode::Module, &Default::default()).unwrap();
        let artifact = exact_js_compile::compile_artifact(&m).unwrap();
        let verified =
            exact_js_vm::verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
        Self { artifact, verified }
    }
    pub fn oracle(&self) -> Realm {
        // Typed arrays when the program names them, with their 64-bit kinds.
        let typed =
            self.artifact.required_units & exact_js_vm_api::BuiltinUnit::TypedArrays as u32 != 0;
        let mut r = if typed {
            Realm::with_builtins(
                Default::default(),
                Default::default(),
                &exact_js_bigint::BigIntTypedArrays,
            )
            .with_bigint_provider(&exact_js_bigint::BigInts)
        } else if self.artifact.required_units & exact_js_vm_api::BuiltinUnit::BigInt as u32 != 0 {
            Realm::new(Default::default(), Default::default())
                .with_bigint_provider(&exact_js_bigint::BigInts)
        } else {
            Realm::new(Default::default(), Default::default())
        };
        if self.artifact.required_units & exact_js_vm_api::BuiltinUnit::RegExp as u32 != 0 {
            r = r.with_regexp(&exact_js_regexp::RegExp);
        }
        r.load(self.verified.clone()).unwrap();
        r
    }
    pub fn floor(&self) -> Box<Vm> {
        // SAFETY: the verified artifact and all its realm state are local.
        unsafe {
            let mut r = Vm::new(8 << 20);
            config().install(&mut r);
            r.load(&self.artifact, config().options());
            r.fuel = i64::MAX / 2;
            r
        }
    }
}
/// The configuration the readings are timed in, on the dispatch core the
/// variable `FLOOR_CORE` names: the loop form when it is unset.
pub fn config() -> Config {
    core_config(&std::env::var("FLOOR_CORE").unwrap_or_default())
}
/// The dispatch cores this build has, the loop form first.
pub const CORES: &[&str] = &["loop", "table"];
pub fn core_config(core: &str) -> Config {
    assert!(core.is_empty() || CORES.contains(&core), "no core {core}");
    Config {
        fuel: 2,
        mem: true,
        roots: 2,
        threaded: core.starts_with("table"),
        ..Default::default()
    }
}
pub fn oracle(r: &mut Realm, name: &str, args: &[i32], limits: Limits) -> Reading {
    r.measure_call_limits(limits);
    let at = r.fuel_spent();
    let values: Vec<_> = args.iter().map(|&i| Value::Number(i.into())).collect();
    let result = r.start_call(
        name,
        &values,
        &vec![Shape::Number; args.len()],
        &Shape::Number,
        &mut Quiet,
    );
    let answer = match result {
        CallOutcome::Settled(Ok(Value::Number(n))) => Answer::number(n),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Fuel))) => Answer::Fuel,
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Heap))) => Answer::Heap,
        CallOutcome::Settled(Err(Failure::Thrown(_))) => Answer::Thrown,
        e => Answer::Other(format!("{e:?}")),
    };
    Reading {
        answer,
        spent: r.fuel_spent() - at,
        bytes: r.charged_bytes(),
    }
}
pub fn floor(r: &mut Vm, name: &str, args: &[i32], limits: Limits) -> Reading {
    let args: Vec<_> = args.iter().map(|&i| int(i)).collect();
    r.fuel = i64::try_from(limits.call_fuel).unwrap();
    r.budget_words = (limits.heap_bytes / 8).min(r.arena_words / 2 - gc::SLACK);
    // A heap-limited reading runs under a dense collection schedule, a
    // collection every 256 words allocated: still fixed by allocation
    // alone, so the limit stays monotone, and the collector runs often
    // enough to meet what a short call holds.
    r.stress_words = if limits.heap_bytes < 64 << 20 { 256 } else { 0 };
    unsafe {
        gc::set_limit(r);
        // A fault the floor raises as a panic is a reading like any other.
        let run =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| r.run_export(name, &args)));
        let Ok(run) = run else {
            return Reading {
                answer: Answer::Other("fault".into()),
                spent: 0,
                bytes: 0,
            };
        };
        let answer = match run {
            Ok(v) if is_num(v) => Answer::number(to_f64(v)),
            Ok(v) => Answer::Other(format!("not a number: {}", r.describe(v))),
            Err((Stop::Fuel, _)) => Answer::Fuel,
            Err((Stop::Heap, _)) => Answer::Heap,
            Err((Stop::Thrown, _)) => Answer::Thrown,
            Err((Stop::LeftOut, why)) => Answer::LeftOut(why),
            other => Answer::Other(format!("{other:?}")),
        };
        let bytes = r.top.offset_from(r.arena.add(r.space)) as usize * 8;
        Reading {
            answer,
            spent: limits.call_fuel - r.fuel.max(0) as u64,
            bytes,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Boundary {
    None,
    Fork,
    Restore,
}
#[derive(Clone, Debug)]
pub struct Case {
    pub calls: Vec<(&'static str, Vec<i32>)>,
    /// A fork or a restore after the call of this index.
    pub boundary: (Boundary, usize),
}
#[derive(Clone, Copy, Debug)]
enum Limit {
    Fuel(u64),
    Heap(usize),
}
/// A mutation of a floor realm, made before the call of the given index.
pub type Seed<'a> = &'a dyn Fn(&mut Vm, usize);

fn limits(limited: Option<(usize, Limit)>, i: usize) -> Limits {
    let mut l = Limits {
        heap_bytes: 64 << 20,
        call_fuel: 1 << 40,
        ..Default::default()
    };
    match limited {
        Some((at, Limit::Fuel(f))) if at == i => l.call_fuel = f,
        Some((at, Limit::Heap(b))) if at == i => l.heap_bytes = b,
        _ => {}
    }
    l
}
fn run_oracle(p: &Program, case: &Case, limited: Option<(usize, Limit)>) -> Vec<Reading> {
    let mut r = p.oracle();
    let mut out = vec![];
    for (i, (name, args)) in case.calls.iter().enumerate() {
        let reading = oracle(&mut r, name, args, limits(limited, i));
        let stop = !matches!(reading.answer, Answer::Number(_) | Answer::Thrown);
        out.push(reading);
        if stop || limited.is_some_and(|(at, _)| at == i) {
            break;
        }
        if case.boundary.1 == i && case.boundary.0 != Boundary::None {
            let snapshot = r.snapshot().unwrap();
            r = if case.boundary.0 == Boundary::Restore {
                let bytes = Realm::encode_snapshot(&snapshot);
                Realm::from_checkpoint(&bytes, limits(None, 0)).unwrap()
            } else {
                Realm::fork(&snapshot).unwrap()
            };
        }
    }
    out
}
fn run_floor(
    p: &Program,
    case: &Case,
    limited: Option<(usize, Limit)>,
    seed: Option<Seed>,
) -> Vec<Reading> {
    let mut r = p.floor();
    let mut out = vec![];
    for (i, (name, args)) in case.calls.iter().enumerate() {
        if let Some(seed) = seed {
            seed(&mut r, i);
        }
        let reading = floor(&mut r, name, args, limits(limited, i));
        let stop = !matches!(reading.answer, Answer::Number(_) | Answer::Thrown);
        out.push(reading);
        if stop || limited.is_some_and(|(at, _)| at == i) {
            break;
        }
        if case.boundary.1 == i && case.boundary.0 != Boundary::None {
            // SAFETY: the copy is of a realm this test owns.
            r = unsafe {
                if case.boundary.0 == Boundary::Restore {
                    let image = r.write_image();
                    Vm::read_image(&image, r.arena_words, &p.artifact, config().options())
                } else {
                    r.fork(&p.artifact, config().options())
                }
            };
            config().install(&mut r);
        }
    }
    out
}

/// What the judge compared and how much of it agreed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tally {
    /// Calls both engines ran whole, and those whose answers agree.
    pub calls: usize,
    pub answers: usize,
    /// Of those, the calls whose fuel agrees.
    pub fuel: usize,
    /// Calls the floor could not run.
    pub left_out: usize,
    /// Fuel budgets tried, and those with the same answer or refusal.
    pub cuts: usize,
    pub cuts_agree: usize,
    /// Calls whose least completing heap limit agrees.
    pub thresholds: usize,
    /// Heap limits tried on the floor from its threshold up, and those
    /// that answer as `js/vm` answers unlimited.
    pub heap_points: usize,
    pub heap_agree: usize,
    pub first: Option<String>,
}
impl Tally {
    pub fn add(&mut self, o: &Tally) {
        self.calls += o.calls;
        self.answers += o.answers;
        self.fuel += o.fuel;
        self.left_out += o.left_out;
        self.cuts += o.cuts;
        self.cuts_agree += o.cuts_agree;
        self.thresholds += o.thresholds;
        self.heap_points += o.heap_points;
        self.heap_agree += o.heap_agree;
        if self.first.is_none() {
            self.first.clone_from(&o.first);
        }
    }
    fn note(&mut self, what: String) {
        if self.first.is_none() {
            self.first = Some(what);
        }
    }
}

/// The least limit at which call `i` completes on one side, found by
/// halving between a limit that stops and one that does not.
fn threshold(mut stops: impl FnMut(usize) -> bool, high: usize) -> Option<usize> {
    if stops(high) {
        return None;
    }
    let (mut lo, mut hi) = (0usize, high);
    if !stops(lo) {
        return Some(0);
    }
    while hi - lo > 8 {
        let mid = (lo + hi) / 2 / 8 * 8;
        if stops(mid) {
            lo = mid
        } else {
            hi = mid
        }
    }
    Some(hi)
}

/// Runs `case` on both engines and tallies every reading. `budgets`
/// bounds the fuel budgets tried a call; past it they are sampled evenly.
pub fn judge(p: &Program, case: &Case, seed: Option<Seed>, budgets: u64) -> Tally {
    let mut t = Tally::default();
    let want = run_oracle(p, case, None);
    let got = run_floor(p, case, None, seed);
    let mut whole = 0;
    for (i, (w, g)) in want.iter().zip(&got).enumerate() {
        if let Answer::LeftOut(why) = &g.answer {
            t.left_out += 1;
            t.note(format!("call {i}: left out: {why}"));
            break;
        }
        t.calls += 1;
        whole = i + 1;
        if w.answer == g.answer {
            t.answers += 1;
        } else {
            t.note(format!(
                "call {i}: js/vm {:?}, floor {:?}",
                w.answer, g.answer
            ));
        }
        t.fuel += usize::from(w.spent == g.spent);
    }
    for i in 0..whole {
        let top = want[i].spent.max(got[i].spent) + 1;
        let step = (top / budgets.max(1)).max(1);
        let mut b = 0;
        while b <= top {
            let x = run_oracle(p, case, Some((i, Limit::Fuel(b))));
            let y = run_floor(p, case, Some((i, Limit::Fuel(b))), seed);
            t.cuts += 1;
            let (x, y) = (x.get(i).map(|r| &r.answer), y.get(i).map(|r| &r.answer));
            if x == y {
                t.cuts_agree += 1;
            } else if x != Some(&Answer::Fuel) && y != Some(&Answer::Fuel) {
                t.note(format!("call {i} at fuel {b}: js/vm {x:?}, floor {y:?}"));
            }
            b += step;
        }
        let stops_vm = |bytes: usize| {
            let r = run_oracle(p, case, Some((i, Limit::Heap(bytes))));
            r.get(i).is_none_or(|r| r.answer == Answer::Heap)
        };
        let stops_floor = |bytes: usize| {
            let r = run_floor(p, case, Some((i, Limit::Heap(bytes))), seed);
            r.get(i).is_none_or(|r| r.answer == Answer::Heap)
        };
        let vm_least = threshold(stops_vm, 16 << 20);
        let floor_least = threshold(stops_floor, 16 << 20);
        t.thresholds += usize::from(vm_least == floor_least);
        // From the floor's own threshold up its collector runs at the
        // limit: every answer there must be the unlimited one.
        if let Some(least) = floor_least {
            for k in 0..32 {
                let bytes = least + 8 * k;
                let y = run_floor(p, case, Some((i, Limit::Heap(bytes))), seed);
                t.heap_points += 1;
                match y.get(i).map(|r| &r.answer) {
                    Some(a) if *a == want[i].answer => t.heap_agree += 1,
                    other => t.note(format!(
                        "call {i} at heap {bytes}: js/vm {:?}, floor {other:?}",
                        want[i].answer
                    )),
                }
            }
        }
    }
    t
}
