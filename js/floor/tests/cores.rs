//! The dispatch cores against one another. Every kernel and every drawn
//! program runs on each core this build has, and each reading is compared
//! with the loop form's bit for bit: the answer or the refusal, the fuel
//! spent, the bytes allocated and, after a call that completed, the image
//! of the heap; whole, and with each call cut at every fuel budget.
#[allow(dead_code)]
#[path = "../../vm/src/loop_cases.rs"]
mod cases;
#[allow(dead_code)]
mod support;
use exact_js_floor::heap::Vm;
use exact_js_vm_api::Limits;
use support::*;

#[derive(Debug, PartialEq)]
struct Seen {
    answer: Answer,
    spent: u64,
    bytes: usize,
    image: Vec<u64>,
}
type Calls = Vec<(&'static str, Vec<i32>)>;

fn run(p: &Program, core: &str, calls: &Calls, cut: Option<(usize, u64)>) -> Vec<Seen> {
    let config = core_config(core);
    // SAFETY: the realm and its artifact are this test's own.
    let mut r = unsafe {
        let mut r = Vm::new(8 << 20);
        config.install(&mut r);
        r.load(&p.artifact, config.options());
        r
    };
    let mut out = vec![];
    for (i, (name, args)) in calls.iter().enumerate() {
        let mut limits = Limits {
            heap_bytes: 64 << 20,
            call_fuel: 1 << 40,
            ..Default::default()
        };
        if let Some((at, fuel)) = cut {
            if at == i {
                limits.call_fuel = fuel;
            }
        }
        let reading = floor(&mut r, name, args, limits);
        let whole = matches!(reading.answer, Answer::Number(_) | Answer::Thrown);
        // SAFETY: a call that completed left no frame; the realm is idle.
        let image = if whole { unsafe { r.image() } } else { vec![] };
        out.push(Seen {
            answer: reading.answer,
            spent: reading.spent,
            bytes: reading.bytes,
            image,
        });
        if !whole || cut.is_some_and(|(at, _)| at == i) {
            break;
        }
    }
    out
}

/// Compares every core with the first on `calls`; returns the readings
/// compared and the fuel refusals among them.
fn compare(what: &str, p: &Program, calls: &Calls, budgets: u64) -> (usize, usize) {
    let (mut compared, mut refusals) = (0, 0);
    let want = run(p, CORES[0], calls, None);
    for core in &CORES[1..] {
        let got = run(p, core, calls, None);
        assert_eq!(want, got, "{what}: {core} whole");
        compared += got.len();
    }
    for (i, w) in want.iter().enumerate() {
        let top = w.spent + 1;
        let step = (top / budgets).max(1);
        let mut b = 0;
        while b <= top {
            let x = run(p, CORES[0], calls, Some((i, b)));
            refusals += usize::from(x.last().is_some_and(|s| s.answer == Answer::Fuel));
            for core in &CORES[1..] {
                let y = run(p, core, calls, Some((i, b)));
                assert_eq!(x, y, "{what}: {core}, call {i} at fuel {b}");
                compared += y.len();
            }
            b += step;
        }
    }
    (compared, refusals)
}

#[test]
fn every_core_reads_as_the_loop_form_on_the_kernels() {
    let (mut compared, mut refusals) = (0, 0);
    for k in kernels::KERNELS {
        let p = Program::new(&kernels::source(k, 6));
        let calls = vec![("main", vec![]), ("main", vec![])];
        let (c, r) = compare(k.0, &p, &calls, u64::MAX);
        compared += c;
        refusals += r;
    }
    eprintln!("kernels: cores {CORES:?}, readings compared {compared}, fuel refusals {refusals}");
    assert!(refusals > 0);
}

#[test]
fn every_core_reads_as_the_loop_form_on_drawn_programs() {
    let p = Program::new(&format!(
        "{}\nexport function probe(i,n,r){{return main(i,n,{{x:5}},r)}}",
        cases::SOURCE
    ));
    let mut rng = cases::Rng(1);
    let (mut compared, mut refusals, mut drawn) = (0, 0, 0);
    while drawn < 24 {
        let case = cases::generate(&mut rng);
        if case.assembled {
            continue;
        }
        drawn += 1;
        let calls: Calls = case
            .calls
            .iter()
            .map(|&(s, n)| ("probe", vec![s as i32, n as i32, i32::from(case.record)]))
            .collect();
        let (c, r) = compare(&format!("{:?}", case.calls), &p, &calls, 96);
        compared += c;
        refusals += r;
    }
    eprintln!("drawn: cores {CORES:?}, readings compared {compared}, fuel refusals {refusals}");
    assert!(refusals > 0);
}
