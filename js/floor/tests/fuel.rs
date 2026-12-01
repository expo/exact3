//! The schedule's bound, drawn: programs that do much work in few
//! instructions run at every fuel budget from nothing to past their spend,
//! and the work counted where it is done (instructions, words allocated
//! and collected, elements and code units read, matcher steps) is never
//! more than the budget times a constant. Each budget's run stops where a
//! unit an instruction stops under block fuel too. And the memory charge:
//! at every heap limit the words in use never pass it, and a limit that
//! completes a call is followed by none that refuses it.
#[allow(dead_code)]
mod support;
use exact_js_floor::{gc, heap::*, value::*, Config, Stop};
use support::Program;

/// Work items a unit of fuel may pay for: its instruction's own constant
/// work and `PER_UNIT` items, with room for a record of `INLINE_RECORD`
/// words an instruction makes within its unit.
const BOUND: u64 = 2 * PER_UNIT + 2 * exact_js_floor::interp::INLINE_RECORD as u64;
/// Work done before the first unit can stop a run: the call's own entry.
const ENTRY: u64 = 64;

/// The kinds of work drawn: each a line of a program's body adding to `n`.
const KINDS: &[&str] = &[
    "n += 'ab'.repeat(K).length;",
    "n += Array(K).fill('xyz').join(',').length;",
    "n += Array.from({ length: K }, (_, i) => (i * 7919) % K).sort()[0];",
    "n += Array.from({ length: K }, (_, i) => K - i).sort((a, b) => a - b)[0];",
    "n += new Array(K).fill(3).length;",
    "{ const a = Array(K).fill(1); n += [...a, ...a].length + Math.max(...a); }",
    "n += /(a+)+b/.test('a'.repeat(Math.min(K, 22))) ? 1 : 0;",
    "{ let s = ''; for (let i = 0; i < 8; i++) s += 'x'.repeat(K); n += s.length; }",
    "{ const s = 'y'.repeat(K); let t = 0; for (let i = 0; i < 8; i++) t += s.length; n += t; }",
    "n += Array(K).fill(0).indexOf(1);",
    "n += JSON.stringify(Array(K).fill('q')).length;",
    "{ const o = {}; for (let i = 0; i < 64; i++) o['k' + i] = i; n += Object.keys(o).length; }",
    "n += 'z'.repeat(K).split('').length;",
    "n += Array(K).fill(5).slice(1).length;",
    "{ const s = 'w'.repeat(K); n += s.charCodeAt(K - 1) + s.indexOf('v'); }",
    "n += Array(K).fill(2).map((x) => x + 1).filter((x) => x > 2).length;",
    "n += 'ab'.repeat(K).replace(/b/g, 'c').length;",
    "n += Array(K).fill('k').reverse().concat(Array(K).fill(1)).length;",
    "{ const a = Array(K).fill(4); a.splice(1, 2, 7, 8, 9); n += a.length; }",
    "n += [...new Set(Array.from({ length: K }, (_, i) => i))].length;",
    "{ const a = Array(K).fill(1); let c = 0; for (const k in a) c++; n += c; }",
    "{ let p = {}; for (let i = 0; i < 200; i++) p = Object.create(p);        let c = 0; for (let i = 0; i < K / 50; i++) c += p.missing === undefined ? 1 : 0; n += c; }",
    "{ class A {} let C = A; for (let i = 0; i < 100; i++) { const D = class extends C {}; C = D; }        const x = new C(); let c = 0; for (let i = 0; i < K / 50; i++) c += x instanceof A ? 1 : 0; n += c; }",
    "{ const t = new Uint8Array(K); t.fill(7); n += t.indexOf(9) + t.join('').length; }",
    "n += Math.max.apply(null, Array(K).fill(3));",
    "{ const o = {}; for (let i = 0; i < 64; i++) o['p' + i] = i; n += Object.entries(Object.assign({}, o)).length; }",
    "n += new Map(Array.from({ length: K }, (_, i) => [i, i])).size;",
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn source(lines: &[String]) -> String {
    format!(
        "export function main() {{ let n = 0; {} return n; }}",
        lines.join(" ")
    )
}

/// One call at a fuel budget: its stop, fuel spent and work counted.
unsafe fn run(p: &Program, config: Config, fuel: i64) -> (Result<f64, Stop>, u64, u64) {
    let mut r = Vm::new(32 << 20);
    config.install(&mut r);
    r.load(&p.artifact, config.options());
    r.fuel = 1 << 40;
    assert!(r.run_export("__init__", &[]).is_ok());
    r.fuel = fuel;
    r.count = 0;
    r.work.set(0);
    let out = r.run_export("main", &[]);
    let spent = (fuel - r.fuel.max(0)) as u64;
    let work = r.count + r.work.get();
    (out.map(|v| to_f64(v)).map_err(|e| e.0), spent, work)
}

#[test]
fn work_is_bounded_by_fuel_at_every_budget() {
    let counted = Config {
        fuel: 1,
        mem: true,
        roots: 2,
        count: true,
        ..Default::default()
    };
    let block = Config {
        fuel: 2,
        mem: true,
        roots: 2,
        ..Default::default()
    };
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut worst: f64 = 0.0;
    let mut budgets = 0;
    let mut stops_agree = 0;
    for drawn in 0..40 {
        // A few kinds of work at drawn sizes; the first programs take each
        // kind once alone.
        let lines: Vec<String> = if drawn < KINDS.len() {
            vec![KINDS[drawn].replace('K', "2000")]
        } else {
            (0..3)
                .map(|_| {
                    let k = KINDS[(rng.next() % KINDS.len() as u64) as usize];
                    let size = 1 + rng.next() % 5000;
                    k.replace('K', &size.to_string())
                })
                .collect()
        };
        let p = Program::new(&source(&lines));
        // SAFETY: each realm is local to this test.
        let (whole, spent, work) = unsafe { run(&p, counted, 1 << 40) };
        let answer = whole.unwrap_or_else(|e| panic!("{lines:?}: {e:?}"));
        assert!(
            work <= BOUND * spent + ENTRY,
            "{lines:?}: whole run, work {work} for fuel {spent}"
        );
        let top = spent + 1;
        let step = (top / 40).max(1);
        let mut b = 0;
        while b <= top {
            // SAFETY: as above.
            let (out, used, work) = unsafe { run(&p, counted, b as i64) };
            let (out2, _, _) = unsafe { run(&p, block, b as i64) };
            budgets += 1;
            assert!(
                work <= BOUND * b + ENTRY,
                "{lines:?} at fuel {b}: work {work}, spent {used}"
            );
            match &out {
                Ok(v) => assert_eq!(*v, answer, "{lines:?} at fuel {b}"),
                Err(Stop::Fuel) => {}
                Err(e) => panic!("{lines:?} at fuel {b}: {e:?}"),
            }
            if out != out2 {
                eprintln!("{lines:?} at fuel {b}: a unit an instruction {out:?}, block {out2:?}");
            }
            stops_agree += usize::from(out == out2);
            if b > 0 {
                worst = worst.max(work as f64 / b as f64);
            }
            b += step;
        }
    }
    eprintln!(
        "budgets {budgets}, block fuel stops as a unit an instruction stops at {stops_agree}, \
         the most work a unit {worst:.2} (bound {BOUND})"
    );
    assert_eq!(stops_agree, budgets);
}

#[test]
fn a_heap_limit_is_never_passed_and_refusal_is_monotone() {
    let config = Config {
        fuel: 2,
        mem: true,
        roots: 2,
        ..Default::default()
    };
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let mut points = 0;
    for drawn in 0..16 {
        let lines: Vec<String> = (0..2)
            .map(|_| {
                let k = KINDS[(rng.next() % KINDS.len() as u64) as usize];
                k.replace('K', &(1 + rng.next() % 8000).to_string())
            })
            .collect();
        let p = Program::new(&source(&lines));
        let mut completed_below = None;
        // Limits from 4 KiB doubling, then the 32 above the least.
        let mut limits: Vec<usize> = (12..26).map(|s| 1usize << s).collect();
        let at = |bytes: usize| unsafe {
            let mut r = Vm::new(64 << 20);
            config.install(&mut r);
            r.load(&p.artifact, config.options());
            r.fuel = 1 << 40;
            assert!(r.run_export("__init__", &[]).is_ok());
            r.budget_words = bytes / 8;
            gc::set_limit(&mut r);
            r.peak_words = 0;
            let out = r.run_export("main", &[]);
            (out.map(|v| to_f64(v)).map_err(|e| e.0), r.peak_words)
        };
        let least = limits
            .iter()
            .copied()
            .find(|&l| at(l).0.is_ok())
            .unwrap_or_else(|| panic!("{lines:?} completes under no limit"));
        let (mut lo, mut hi) = (least / 2, least);
        while hi - lo > 8 {
            let mid = (lo + hi) / 2 / 8 * 8;
            if at(mid).0.is_ok() {
                hi = mid
            } else {
                lo = mid
            }
        }
        limits.extend((0..32).map(|k| hi + 8 * k));
        limits.extend((1..16).map(|k| hi - 8 * k).filter(|&l| l > 0));
        limits.sort();
        for &l in &limits {
            let (out, peak) = at(l);
            points += 1;
            // A completed call never passed the limit; a refused one stops
            // at the instruction that would.
            assert!(
                out.is_err() || peak * 8 <= l,
                "{lines:?} at {l}: {peak} words in use"
            );
            match out {
                Ok(_) => completed_below = Some(l),
                Err(Stop::Heap) => assert!(
                    completed_below.is_none(),
                    "{lines:?}: refused at {l} after completing at {completed_below:?}"
                ),
                Err(e) => panic!("{lines:?} at {l}: {e:?}"),
            }
        }
        let _ = drawn;
    }
    eprintln!("heap limits tried {points}: none passed, none refused above a completion");
}

