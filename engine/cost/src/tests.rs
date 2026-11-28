use super::*;
use serde_json::json;

fn seeded_ceiling_and_ratio_growth_are_refused() {
    assert!(calibration(1, 1000, 1000).is_ok());
    assert!(calibration(1, 1000, 1030).is_err());
    assert!(calibration(25001, 1_000_000, 1_000_000).is_err());
    assert!(calibration(51, 1000, 1000).is_err());
    assert!(ceiling(101, 100).is_err());
    assert!(ceiling(99, 100).is_ok());
    assert!(law(4., 2., Some(3.)).is_err());
    assert!(law(1.8, 2., Some(3.)).is_err());
    assert!(law(1.95, 2., Some(3.)).is_ok());
    assert!(law(3., 2., Some(3.)).is_ok());
    assert!(law(3.3, 2., Some(3.)).is_err());
    assert!(law(3.149, 2., Some(3.)).is_ok());
    assert!(law(3.151, 2., Some(3.)).is_err());
    assert!(law(1.26, 1.25, None).is_err());
    assert!(noise_supported(0.04));
    assert!(!noise_supported(0.049));
    assert!(!noise_supported(f64::NAN));
    assert!(law(1., 2., None).is_ok());
    assert!(law(f64::NAN, 2., None).is_err());
    assert!(law(3., 2., Some(f64::NAN)).is_err());
}

fn notes() -> Vec<u8> {
    contract::compile_path(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes/app.contract"),
    )
    .unwrap()
    .encode()
}
fn samples(
    plan: &[u8],
    engine: &str,
    n: usize,
    turn: usize,
    rows: bool,
    repeats: usize,
) -> Vec<Sample> {
    if cfg!(debug_assertions) {
        panic!("cost requires cargo test --release");
    }
    let mut out = vec![];
    for i in 0..repeats + 2 {
        let refused = turn == if rows { 5 } else { 8 };
        let s = match (engine, rows, refused) {
            ("shell", _, true) => run_refused(shell(plan), n),
            ("interim", _, true) => run_refused(interim(plan), n),
            ("shell", false, false) => run(shell(plan), n, turn),
            ("interim", false, false) => run(interim(plan), n, turn),
            ("interim", true, false) => rows_run(interim(plan), n, turn),
            ("shell", true, false) => rows_run(shell(plan), n, turn),
            _ => panic!("unknown engine or subject"),
        };
        if (rows && turn == 2) || (!rows && turn == 3) {
            assert_eq!(s.revisions, 0, "unchanged replies publish nothing");
        }
        if !rows && !refused {
            assert_eq!(
                s.changed,
                match turn {
                    1 => 2 * n + 2,
                    2 | 5 | 7 => 1,
                    3 => 0,
                    4 => 6,
                    6 => 5,
                    _ => unreachable!(),
                }
            );
        }
        if i >= 2 {
            out.push(s);
        }
    }
    out
}
fn low(v: impl Iterator<Item = u64>) -> f64 {
    v.min().unwrap() as f64
}
#[derive(Clone)]
struct Cell {
    n: usize,
    body: usize,
    phases: Vec<(String, f64)>,
    publications: Vec<usize>,
}
fn cell(v: &[Sample], n: usize) -> Cell {
    assert!(v.iter().all(|s| s.publications == v[0].publications));
    assert!(v.iter().all(|s| s
        .phases
        .iter()
        .map(|p| &p.0)
        .eq(v[0].phases.iter().map(|p| &p.0))));
    Cell {
        n,
        body: bodies(n, false).len(),
        publications: v[0].publications.clone(),
        phases: v[0]
            .phases
            .iter()
            .enumerate()
            .map(|(i, (name, _))| {
                (
                    name.clone(),
                    low(v.iter().map(|s| s.phases[i].1.instructions)),
                )
            })
            .collect(),
    }
}
fn residual(work: f64, bytes: usize, slope: f64) -> f64 {
    assert!(
        work.is_finite() && work >= 0. && slope.is_finite() && slope >= 0.,
        "invalid residual model; qualify finite work and a nonnegative byte allowance"
    );
    (work - slope * bytes as f64).max(1.)
}
fn legacy_assess(
    cells: &[Cell],
    control: bool,
    unchanged: bool,
    slope: f64,
) -> Vec<(String, f64, f64)> {
    let mut out = vec![];
    let (first, last) = (&cells[0], &cells[cells.len() - 1]);
    let total = |c: &Cell| c.phases.iter().map(|p| p.1).sum::<f64>();
    if control {
        for pair in cells.windows(2) {
            out.push((
                format!("control.{}-{}", pair[0].n, pair[1].n),
                total(&pair[1]) / total(&pair[0]),
                12.,
            ));
        }
    } else if unchanged {
        for c in cells {
            out.push((
                format!("unchanged-budget.{}", c.n),
                total(c) / (100_000. + 64. * c.body as f64),
                1.,
            ));
        }
    } else {
        for (i, (name, _)) in first.phases.iter().enumerate() {
            if name == "layout+scene" {
                continue;
            }
            let reply = ["list-reply", "refresh-reply"].contains(&name.as_str());
            let end = (i + 1..first.phases.len())
                .find(|j| first.phases[*j].0 != "layout+scene")
                .unwrap_or(first.phases.len());
            let stage = |c: &Cell| c.phases[i..end].iter().map(|p| p.1).sum::<f64>();
            let action = |c: &Cell| {
                if reply {
                    residual(stage(c), c.body, slope)
                } else {
                    stage(c)
                }
            };
            let (x, y) = (action(first), action(last));
            out.push((
                format!("{name}{}.10-10000", if reply { "-residual" } else { "" }),
                y / x,
                1.25,
            ));
        }
    }
    let mut p = 0;
    for (i, (name, a)) in first.phases.iter().enumerate() {
        if name != "layout+scene" {
            continue;
        }
        let k = first.publications[p];
        let big = last.publications[p];
        assert!(cells
            .iter()
            .all(|c| c.publications.len() == first.publications.len()));
        let ratio = last.phases[i].1 / a
            * if k == 0 {
                assert_eq!(big, 0);
                1.
            } else {
                assert!(big > 0);
                k as f64 / big as f64
            };
        out.push((
            format!(
                "publication-{p}-{}.10-10000",
                if k == 0 { "empty" } else { "per-node" }
            ),
            ratio,
            1.25,
        ));
        p += 1;
    }
    out
}
fn assess(cells: &[Cell], control: bool, unchanged: bool, slope: f64) -> Vec<(String, f64, f64)> {
    let stripped: Vec<_> = cells
        .iter()
        .map(|c| Cell {
            phases: c
                .phases
                .iter()
                .filter(|p| !p.0.starts_with("acknowledge"))
                .cloned()
                .collect(),
            ..c.clone()
        })
        .collect();
    let mut out = legacy_assess(&stripped, control, unchanged, slope);
    for i in 1..cells.len() - 1 {
        for (key, r, b) in legacy_assess(
            &[stripped[0].clone(), stripped[i].clone()],
            false,
            unchanged,
            slope,
        ) {
            if (!control || key.starts_with("publication-")) && !key.starts_with("unchanged-budget")
            {
                out.push((key.replace("10-10000", &format!("10-{}", cells[i].n)), r, b));
            }
        }
    }
    let acks: Vec<_> = cells
        .iter()
        .map(|c| {
            c.phases
                .iter()
                .filter(|p| p.0 == "acknowledge")
                .map(|p| p.1)
                .collect::<Vec<_>>()
        })
        .collect();
    for (i, first) in acks[0].iter().enumerate() {
        for (c, ack) in cells.iter().zip(&acks).skip(1) {
            out.push((format!("acknowledge-{i}.10-{}", c.n), ack[i] / first, 1.25));
        }
    }
    if unchanged {
        let surplus = |c: &Cell| residual(c.phases.iter().map(|p| p.1).sum::<f64>(), c.body, slope);
        for c in &stripped[1..] {
            let (x, y) = (surplus(&stripped[0]), surplus(c));
            out.push((format!("unchanged-residual.10-{}", c.n), y / x, 1.25));
        }
    }
    out
}
fn table(name: &str) -> toml::Table {
    toml::from_str(
        &std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(name))
            .unwrap(),
    )
    .unwrap()
}
fn finish(errors: Vec<String>) {
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
fn blocking() -> Vec<String> {
    let plan = notes();
    let generated = rows_plan();
    assert!(
        table("awaited.toml")["subjects"]
            .as_table()
            .unwrap()
            .is_empty(),
        "both subjects construct; remove stale subject entries"
    );
    let limits = table("ratchets.toml");
    let mut errors = vec![];
    for (family, p, turns, engines) in [
        ("notes", &plan, 8, &["shell", "interim"][..]),
        ("rows", &generated, 5, &["shell", "interim"][..]),
    ] {
        let refused = refused_plan(family);
        for engine in engines {
            for n in [10, 100] {
                for turn in 1..=turns {
                    let v = samples(
                        if turn == turns { &refused } else { p },
                        engine,
                        n,
                        turn,
                        family == "rows",
                        5,
                    );
                    let count = median(
                        v.iter()
                            .map(|s| {
                                s.phases
                                    .iter()
                                    .filter(|p| p.0 != "acknowledge")
                                    .map(|p| p.1.instructions)
                                    .sum()
                            })
                            .collect(),
                    );
                    let key = format!("{family}.{engine}.{n}.{turn}");
                    println!(
                        "{}",
                        json!({"ceiling":key,"measured":count,"summary":summary(&v)})
                    );
                    match limits["ceilings"]
                        .get(&key)
                        .and_then(toml::Value::as_integer)
                        .filter(|n| *n > 0)
                    {
                        Some(limit) => {
                            if let Err(e) = ceiling(count, limit as u64) {
                                errors.push(format!("{key}: {e}"));
                            }
                        }
                        None => errors.push(format!("{key}: record today's measurement plus 5%")),
                    }
                }
            }
        }
    }
    errors
}
fn instrument() -> Vec<String> {
    let plan = notes();
    let empty = median(
        (0..100)
            .map(|_| measured(|| std::hint::black_box(())).1.instructions)
            .collect(),
    );
    let mut errors = vec![];
    if empty > 25_000 {
        errors.push(format!(
            "empty bracket {empty} exceeds 25000; qualify the counter"
        ));
    }
    for engine in ["shell", "interim"] {
        let batch = || {
            median(
                samples(&plan, engine, 100, 5, false, 15)
                    .iter()
                    .map(|s| s.cost().instructions)
                    .collect(),
            )
        };
        let (x, y) = (batch(), batch());
        let difference = x.abs_diff(y) as f64 / x.min(y) as f64;
        println!("instrument {engine}: {x}, {y}; difference {difference}; empty {empty}");
        if let Err(e) = calibration(empty, x, y) {
            errors.push(format!("{engine}: {e}"));
        }
    }
    errors
}
#[test]
#[ignore = "hourly: complete scaling at 10, 100, 1000 and 10000"]
fn hourly() {
    turn_tests::five_turn_workloads_keep_one_record_and_encode_no_json();
    all_readings(true);
}
#[test]
#[ignore = "measurement: one complete run without accepting awaited entries"]
fn variation() {
    all_readings(false);
}
fn all_readings(acceptance: bool) {
    let start = std::time::Instant::now();
    let mut errors = decoder_errors();
    let (mut baseline, mut work) = replay();
    let (widened, wide_work) = wide_tests::replay();
    work.extend(wide_work);
    errors.extend(wide_tests::window_tests::window_hourly());
    for (key, ratio, bound) in rows::positioned_press_laws() {
        println!("LAW {}", json!({"key":key,"ratio":ratio,"bound":bound}));
        baseline.push((key, ratio, bound));
    }
    // Recorded work is evidence, not a verdict: two replays of one tree differ by more
    // than the noise allowance. The blocking suite holds references on main.
    let profile = work_profile(include_str!("../readings.jsonl"));
    for line in work_growth(&work, &profile, RATIO_NOISE) {
        println!("EVIDENCE {line}");
    }
    for (file, facts) in [("awaited.toml", baseline), ("widened.toml", widened)] {
        let awaited = table(file);
        let mut seen = std::collections::BTreeSet::new();
        for (key, ratio, bound) in facts {
            seen.insert(key.clone());
            if acceptance {
                if let Err(e) = obligation(
                    ratio,
                    bound,
                    awaited["laws"].get(&key).and_then(toml::Value::as_float),
                ) {
                    errors.push(format!("{key}: {e}"));
                }
            }
        }
        for key in awaited["laws"].as_table().unwrap().keys() {
            if !seen.contains(key) {
                errors.push(format!("{key}: stale awaited law"));
            }
        }
    }
    println!("REPLAY_SECONDS {}", start.elapsed().as_secs_f64());
    finish(errors);
}
type Reading = (Vec<(String, f64, f64)>, Vec<(String, f64)>);
fn replay() -> Reading {
    let mut facts = vec![];
    let mut work = vec![];
    let (plan, generated) = (notes(), rows_plan());
    for (family, base, turns, engines) in [
        ("notes", &plan, 8, &["shell", "interim"][..]),
        ("rows", &generated, 5, &["shell", "interim"][..]),
    ] {
        let refused = refused_plan(family);
        for engine in engines {
            for turn in 1..=turns {
                let mut cells = vec![];
                for n in [10, 100, 1000, 10000] {
                    let v = samples(
                        if turn == turns { &refused } else { base },
                        engine,
                        n,
                        turn,
                        family == "rows",
                        7,
                    );
                    if *engine == "shell" {
                        let reference = if turn == turns {
                            run_refused(interim(&refused), n)
                        } else if family == "rows" {
                            rows_run(interim(base), n, turn)
                        } else {
                            run(interim(base), n, turn)
                        };
                        same(&v[0], &reference)
                            .unwrap_or_else(|why| panic!("{family} {n} {turn}: {why}"));
                    }
                    let mut c = cell(&v, n);
                    c.body += usize::from(
                        (family == "notes" && [2, 7].contains(&turn))
                            || (family == "rows" && turn == 3),
                    );
                    let record = json!({"family":family,"engine":engine,"n":n,"turn":turn,"body":c.body,"phase_statistics":c.phases,"summary":summary(&v)});
                    work.extend(record_work(&record, "baseline"));
                    println!("{record}");
                    cells.push(c);
                }
                let slope = decoder_allowance(family);
                let control = (family == "notes" && turn == 1) || (family == "rows" && turn == 4);
                let unchanged = (family == "notes" && turn == 3) || (family == "rows" && turn == 2);
                for (metric, ratio, bound) in assess(&cells, control, unchanged, slope) {
                    let key = format!("{family}.{engine}.{turn}.{metric}");
                    println!("LAW {}", json!({"key":key,"ratio":ratio,"bound":bound}));
                    facts.push((key, ratio, bound));
                }
            }
        }
    }
    (facts, work)
}

struct Seed {
    n: usize,
    power: u32,
    mode: &'static str,
    mounted: Vec<u64>,
}
impl Seed {
    fn work(&self) {
        let mut value = 1u64;
        if ["mounted-walk", "publish-one-walk"].contains(&self.mode) {
            for view in &self.mounted {
                value = std::hint::black_box(value.wrapping_add(*view));
            }
            std::hint::black_box(value);
            return;
        }
        let count = match self.mode {
            "small-linear" => 100_000 + self.n * 10,
            "refused-linear" | "unchanged-linear" => self.n * 64,
            _ => self.n.pow(self.power) * 64,
        };
        for i in 0..count {
            value = std::hint::black_box(value.wrapping_add(i as u64));
        }
        std::hint::black_box(value);
    }
}
impl Engine for Seed {
    type Capability = ();
    fn info(_: &()) -> CapabilityInfo {
        panic!("seed issues no work")
    }
    fn post(&mut self, _: Event) -> Verdict {
        Verdict::Queued
    }
    fn run(&mut self) -> Verdict {
        if self.mode != "publish-one-walk" {
            self.work();
        }
        if self.mode == "refused-linear" {
            Verdict::CommitRefused
        } else {
            Verdict::Accepted
        }
    }
    fn deliver(&mut self, _: &(), _: Reply) -> Verdict {
        if self.mode != "publish-one-walk" {
            self.work();
        }
        if self.mode == "refused-linear" {
            Verdict::CommitRefused
        } else {
            Verdict::Accepted
        }
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        if self.mode == "old" || self.mode == "publish-one-walk" {
            self.work();
        }
        Ok(
            if !["old", "refused-linear", "unchanged-linear"].contains(&self.mode) {
                Some({
                    let mut r = Revision::default();
                    r.nodes.push(Default::default());
                    r
                })
            } else {
                None
            },
        )
    }
    fn sync(&mut self, _: Question) -> Result<Answered, Verdict> {
        panic!("seed needs no lookup")
    }
    fn take_work(&mut self) -> Vec<Work<()>> {
        vec![]
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        vec![]
    }
    fn resize(&mut self, _: Viewport) -> Verdict {
        panic!("seed needs no layout")
    }
    fn acknowledge(&mut self, _: Acknowledgement) -> Verdict {
        if self.mode == "ack-walk" {
            self.work();
            Verdict::Accepted
        } else {
            panic!("seed publishes nothing")
        }
    }
    fn refuse(&mut self, _: Acknowledgement) -> Verdict {
        panic!("seed publishes nothing")
    }
    fn open(&mut self, _: &str) -> Result<String, Refusal> {
        Ok("/".into())
    }
    fn url(&self) -> String {
        "/".into()
    }
    fn turns(&self, _: u64) -> Vec<Turn> {
        vec![]
    }
}
fn seed_ratio(power: u32, reply: bool, publication: bool) -> f64 {
    let mut costs = vec![];
    for n in [100, 1000] {
        let mut e = Seed {
            n,
            power,
            mode: "old",
            mounted: vec![],
        };
        costs.push(median(
            (0..9)
                .map(|_| {
                    measured(|| {
                        if publication {
                            e.take_revision().unwrap();
                        } else if reply {
                            e.deliver(&(), response(b"unchanged"));
                        } else {
                            e.run();
                        }
                    })
                    .1
                    .instructions
                })
                .collect(),
        ) as f64);
    }
    costs[1] / costs[0]
}
fn seeded_engines_are_judged_through_the_interface() {
    for (power, reply, publication, passes) in [
        (2, false, false, false),
        (1, true, false, false),
        (0, false, false, true),
        (1, false, true, false),
        (0, false, true, true),
    ] {
        let ratio = seed_ratio(power, reply, publication);
        let verdict = law(ratio, 1.25, None);
        println!(
            "seed power={power} reply={reply} publication={publication}: {ratio}, {verdict:?}"
        );
        assert_eq!(verdict.is_ok(), passes);
    }
}
#[test]
#[ignore = "negative command: the acceptance law must refuse this engine"]
fn seeded_quadratic_acceptance_fails() {
    law(seed_ratio(2, false, false), 1.25, None).unwrap();
}

#[test]
#[cfg_attr(
    any(debug_assertions, not(target_os = "macos")),
    ignore = "requires optimized macOS instruction counters"
)]
fn seeded_blocking_acceptance() {
    seeded_ceiling_and_ratio_growth_are_refused();
    seeded_flat_laws();
    seeded_engines_are_judged_through_the_interface();
    let mut errors = recorded_limits_only_fall();
    errors.extend(measured_noise());
    errors.extend(instrument());
    errors.extend(blocking());
    errors.extend(wide_tests::window_tests::window_blocking());
    finish(errors);
}

fn recorded_limits_only_fall() -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut errors = vec![];
    for (file, section) in [
        ("ratchets.toml", "ceilings"),
        ("awaited.toml", "laws"),
        ("awaited.toml", "decode"),
        ("widened.toml", "laws"),
        ("readings.jsonl", "profile"),
    ] {
        let path = format!("engine/cost/{file}");
        let listing = std::process::Command::new("git")
            .current_dir(&root)
            .args(["ls-tree", "main", "--", &path])
            .output()
            .unwrap();
        assert!(
            listing.status.success(),
            "read main before checking ratchets"
        );
        if listing.stdout.is_empty() {
            continue;
        }
        let old = std::process::Command::new("git")
            .current_dir(&root)
            .args(["show", &format!("main:{path}")])
            .output()
            .unwrap();
        assert!(old.status.success(), "read the ratchet recorded on main");
        if section == "profile" {
            let previous = work_profile(std::str::from_utf8(&old.stdout).unwrap());
            let current: Vec<_> = work_profile(include_str!("../readings.jsonl"))
                .into_iter()
                .filter(|(key, _)| previous.contains_key(key))
                .collect();
            errors.extend(work_growth(&current, &previous, 0.));
            continue;
        }
        let previous: toml::Table =
            toml::from_str(std::str::from_utf8(&old.stdout).unwrap()).unwrap();
        let current = table(file);
        for (key, value) in current[section].as_table().unwrap() {
            if let Some(prior) = previous[section].get(key) {
                let number = |v: &toml::Value| {
                    v.as_float()
                        .unwrap_or_else(|| v.as_integer().unwrap() as f64)
                };
                if number(value) > number(prior) {
                    errors.push(format!("{path} {key}: recorded limits may only fall"));
                }
            }
        }
    }

    errors
}

fn refused_plan(family: &str) -> Vec<u8> {
    let base = if family == "notes" {
        include_str!("../../../apps/notes/app.contract")
    } else {
        include_str!("rows.contract")
    };
    let base = base.replace("color=\"note.ink\"", "color=\"black\"");
    let base = base.replacen("  view\n", "  state divisor = 1\n  derive checked = 1 / divisor\n  action refuse\n    divisor = 0\n  view\n", 1);
    let marker = if family == "notes" {
        "      for e in stack"
    } else {
        "      for item in list"
    };
    contract::compile(&base.replacen(
        marker,
        &format!(
            "      button press=refuse testId=\"refuse\"\n        text `${{checked}}`\n{marker}"
        ),
        1,
    ))
    .unwrap()
    .encode()
}
fn seeded_flat_laws() {
    for (name, k, expected) in [
        ("small-linear", 1, vec!["press.10-10000"]),
        ("mounted-walk", 1, vec!["press.10-10000"]),
        ("refused-linear", 0, vec!["refused.10-10000"]),
        (
            "publish-one-walk",
            1,
            vec!["publication-0-per-node.10-10000"],
        ),
        (
            "unchanged-linear",
            0,
            vec!["unchanged-budget.1000", "unchanged-budget.10000"],
        ),
    ] {
        let mut cells = vec![];
        let mut local_costs = vec![];
        for n in [10, 100, 1000, 10000] {
            let mut e = Seed {
                n,
                power: 0,
                mode: name,
                mounted: (0..n as u64).collect(),
            };
            let a = low((0..3).map(|_| {
                let reply = response(b"unchanged");
                measured(|| {
                    let v = e.deliver(&(), reply);
                    assert_eq!(
                        v,
                        if name == "refused-linear" {
                            Verdict::CommitRefused
                        } else {
                            Verdict::Accepted
                        }
                    );
                })
                .1
                .instructions
            }));
            let p = low((0..3).map(|_| {
                measured(|| {
                    let r = e.take_revision().unwrap();
                    assert_eq!(r.as_ref().map_or(0, |r| r.nodes.len()), k);
                })
                .1
                .instructions
            }));
            local_costs.push(a);
            let label = if name == "refused-linear" {
                "refused"
            } else if name == "unchanged-linear" {
                "list-reply"
            } else {
                "press"
            };
            let mut c = Cell {
                n,
                body: b"unchanged".len(),
                phases: vec![(label.into(), a), ("layout+scene".into(), p)],
                publications: vec![k],
            };
            if name == "publish-one-walk" {
                c.phases.remove(0);
            }
            cells.push(c);
        }
        if name == "publish-one-walk" {
            assert!(
                law(local_costs[3] / local_costs[0], 1.25, None).is_ok(),
                "publication work must leave actual delivery flat"
            );
        }
        if name == "small-linear" {
            let total = |i: usize| cells[i].phases.iter().map(|p| p.1).sum::<f64>();
            let old = total(2) / total(1);
            assert!(law(old, 2., None).is_ok());
            println!("small-linear 100-to-1000: {old}; old law passes");
        }
        let checks = assess(&cells, false, name == "unchanged-linear", 0.);
        let failures: Vec<_> = checks
            .iter()
            .filter(|(_, r, b)| law(*r, *b, None).is_err())
            .map(|(k, _, _)| k.as_str())
            .collect();
        println!("seed {name}: {checks:?}; refused {failures:?}");
        assert!(!failures.is_empty(), "{name}");
        let prefix = expected[0].split('.').next().unwrap();
        assert!(
            failures.iter().all(|k| k.starts_with(prefix)
                || (name == "unchanged-linear" && k.starts_with("unchanged-residual"))),
            "{name}: {failures:?}"
        );
    }
}

#[test]
#[ignore = "measurement: shared source decoder per-byte fit"]
fn decoder_fit() {
    finish(decoder_errors());
}
fn decoder_errors() -> Vec<String> {
    let mut errors = vec![];
    for (family, bytes, source) in [
        ("notes", notes(), "allNotes"),
        ("rows", rows_plan(), "rows"),
    ] {
        let plan = exact_plan::Plan::decode(&bytes).unwrap();
        let ty = plan
            .resources
            .iter()
            .find(|r| plan.str(r.name) == "list")
            .unwrap()
            .ty;
        let mut points = vec![];
        for n in [10, 100, 1000, 10000] {
            let body = bodies(n, true);
            let cost = low((0..5).map(|_| {
                let reply = exact_runner::Outcome::Response(exact_runner::Response {
                    status: 200,
                    headers: vec![],
                    body: body.clone(),
                });
                let (value, cost) = measured(|| {
                    exact_runner::runner::decode_source_reply(&plan, ty, source, reply).unwrap()
                });
                std::hint::black_box(value);
                cost.instructions
            }));
            points.push((body.len() as f64, cost));
        }
        let (slope, intercept, residual) = decoder_model(&points);
        errors.extend(
            decoder_check(&points, decoder_allowance(family))
                .into_iter()
                .map(|e| format!("{family}: {e}")),
        );
        println!(
            "FIT {}",
            json!({"family":family,"points":points,"slope":slope,"intercept":intercept,"max_residual":residual})
        );
    }
    errors
}

fn measured_noise() -> Vec<String> {
    use std::collections::BTreeMap;
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("variation.jsonl"),
    )
    .unwrap();
    let records: Vec<Value> = text
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    for r in records.iter().filter(|r| r["kind"] == "rejected") {
        let v: Vec<f64> = serde_json::from_value(r["ratios"].clone()).unwrap();
        let spread = v.iter().copied().fold(0., f64::max)
            / v.iter().copied().fold(f64::INFINITY, f64::min)
            - 1.;
        assert!(
            !noise_supported(spread),
            "the noisy k=3 study is refused by the same qualification"
        );
    }
    let mut groups = BTreeMap::<(u64, String, String, usize), Vec<Cell>>::new();
    for r in records.iter().filter(|r| r["kind"] == "cell") {
        let key = (
            r["run"].as_u64().unwrap(),
            r["family"].as_str().unwrap().into(),
            r["engine"].as_str().unwrap().into(),
            r["turn"].as_u64().unwrap() as usize,
        );
        groups.entry(key).or_default().push(Cell {
            n: r["n"].as_u64().unwrap() as usize,
            body: r["body"].as_u64().unwrap() as usize,
            phases: serde_json::from_value(r["minimum_phases"].clone()).unwrap(),
            publications: serde_json::from_value(r["publications"].clone()).unwrap(),
        });
    }
    assert_eq!(groups.len(), 130, "retain five complete 104-cell runs");
    let mut ratios = BTreeMap::<String, Vec<f64>>::new();
    for ((run, family, engine, turn), mut cells) in groups {
        cells.sort_by_key(|c| c.n);
        assert_eq!(
            cells.iter().map(|c| c.n).collect::<Vec<_>>(),
            [10, 100, 1000, 10000]
        );
        let control = (family == "notes" && turn == 1) || (family == "rows" && turn == 4);
        let unchanged = (family == "notes" && turn == 3) || (family == "rows" && turn == 2);
        for (metric, ratio, _) in legacy_assess(
            &cells,
            control,
            unchanged,
            if family == "notes" { 122. } else { 123. },
        ) {
            let key = format!("{family}.{engine}.{turn}.{metric}");
            let recorded = records
                .iter()
                .find(|r| r["kind"] == "law" && r["run"] == run && r["key"] == key)
                .unwrap()["ratio"]
                .as_f64()
                .unwrap();
            assert!(
                (recorded - ratio).abs() <= ratio * 1e-12,
                "variation ratios use the replay evaluator"
            );
            ratios.entry(key).or_default().push(ratio);
        }
    }
    assert_eq!(ratios.len(), 84);
    let mut errors = vec![];
    for engine in ["shell", "interim"] {
        let (key, spread) = ratios
            .iter()
            .filter(|(k, _)| k.split('.').nth(1) == Some(engine))
            .map(|(k, v)| {
                assert_eq!(v.len(), 5);
                (
                    k,
                    v.iter().copied().fold(0., f64::max)
                        / v.iter().copied().fold(f64::INFINITY, f64::min)
                        - 1.,
                )
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        println!("ratio variation {engine}: {spread} at {key}; allowance {RATIO_NOISE}");
        if !noise_supported(spread) {
            errors.push(format!("{engine}: increase readings; the measured noise must fit and still refuse a 10% rise"));
        }
    }
    errors
}

fn noise_supported(spread: f64) -> bool {
    spread.is_finite()
        && (0. ..=RATIO_NOISE).contains(&spread)
        && RATIO_NOISE <= 0.05
        && law(3. * 1.1 / (1. + spread), 2., Some(3.)).is_err()
}

#[path = "turn_tests.rs"]
mod turn_tests;
#[path = "wide_tests.rs"]
mod wide_tests;

fn decoder_model(points: &[(f64, f64)]) -> (f64, f64, f64) {
    let count = points.len() as f64;
    let x = points.iter().map(|p| p.0).sum::<f64>() / count;
    let y = points.iter().map(|p| p.1).sum::<f64>() / count;
    let slope = points.iter().map(|p| (p.0 - x) * (p.1 - y)).sum::<f64>()
        / points.iter().map(|p| (p.0 - x).powi(2)).sum::<f64>();
    let intercept = y - slope * x;
    let residual = points
        .iter()
        .map(|p| (p.1 - intercept - slope * p.0).abs())
        .fold(0., f64::max);
    (slope, intercept, residual)
}
fn decoder_check(points: &[(f64, f64)], allowance: f64) -> Vec<String> {
    if !allowance.is_finite() || allowance <= 0. {
        return vec![
            "decoder allowance must be positive and finite; record a valid byte budget".into(),
        ];
    }
    let (per_byte, _, _) = decoder_model(points);
    if !per_byte.is_finite() || per_byte <= 0. || per_byte > allowance * 1.05 {
        vec![format!("decoder fitted {per_byte}/byte exceeds allowance {allowance} plus 5%; reduce decoder work")]
    } else {
        vec![]
    }
}
#[test]
fn seeded_quadratic_decoder_is_refused() {
    let linear: Vec<_> = [10., 100., 1000., 10000.]
        .into_iter()
        .map(|n| (n, 1000. + 122. * n))
        .collect();
    assert!(decoder_check(&linear, 122.).is_empty());
    let quadratic: Vec<_> = linear
        .iter()
        .map(|&(n, _)| (n, 1000. + 122. * n * n))
        .collect();
    let refused = decoder_check(&quadratic, 122.);
    println!("quadratic decoder refused: {refused:?}");
    assert_eq!(refused.len(), 1);
}

#[test]
#[cfg_attr(
    any(debug_assertions, not(target_os = "macos")),
    ignore = "requires optimized macOS instruction counters"
)]
fn seeded_measured_quadratic_decoder_is_refused() {
    let plan = exact_plan::Plan::decode(&rows_plan()).unwrap();
    let ty = plan
        .resources
        .iter()
        .find(|r| plan.str(r.name) == "list")
        .unwrap()
        .ty;
    let points = |quadratic: bool| {
        [10, 100, 1000, 10000]
            .into_iter()
            .map(|n| {
                let body = bodies(n, true);
                let cost = low((0..3).map(|_| {
                    let reply = exact_runner::Outcome::Response(exact_runner::Response {
                        status: 200,
                        headers: vec![],
                        body: body.clone(),
                    });
                    let count = if quadratic {
                        body.len() * body.len() / 1000
                    } else {
                        0
                    };
                    let (value, cost) = measured(|| {
                        let value =
                            exact_runner::runner::decode_source_reply(&plan, ty, "rows", reply)
                                .unwrap();
                        let mut sum = 0u64;
                        for i in 0..count {
                            sum = std::hint::black_box(sum.wrapping_add(i as u64));
                        }
                        std::hint::black_box(sum);
                        value
                    });
                    std::hint::black_box(value);
                    cost.instructions
                }));
                (body.len() as f64, cost)
            })
            .collect::<Vec<_>>()
    };
    let allowance = decoder_allowance("rows");
    assert!(decoder_check(&points(false), allowance).is_empty());
    let refused = decoder_check(&points(true), allowance);
    println!("measured quadratic decoder refused: {refused:?}");
    assert!(!refused.is_empty());
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "requires macOS instruction counters"
)]
fn seeded_acknowledgement_work_is_refused_in_its_phase() {
    let cells: Vec<_> = [10, 100, 1000, 10000]
        .into_iter()
        .map(|n| {
            let mut engine = Seed {
                n,
                power: 1,
                mode: "ack-walk",
                mounted: vec![],
            };
            let readings: Vec<_> = (0..3)
                .map(|_| {
                    measured(|| accepted(engine.acknowledge(Acknowledgement::new(7, 1, 1))))
                        .1
                        .instructions as f64
                })
                .collect();
            Cell {
                n,
                body: 0,
                publications: vec![],
                phases: vec![(
                    "acknowledge".into(),
                    readings.into_iter().fold(f64::INFINITY, f64::min),
                )],
            }
        })
        .collect();
    let failures: Vec<_> = assess(&cells, false, false, 0.)
        .into_iter()
        .filter(|(_, r, b)| r > b)
        .collect();
    assert!(!failures.is_empty());
    assert!(failures
        .iter()
        .all(|(k, _, _)| k.starts_with("acknowledge")));
    println!("acknowledgement seed refused: {failures:?}");
}

fn decoder_allowance(family: &str) -> f64 {
    let source = include_str!("../awaited.toml");
    let decode = source
        .split_once("[decode]")
        .expect("declare decoder allowances")
        .1
        .split_once("[laws]")
        .expect("declare laws after decoder allowances")
        .0;
    let values: toml::Table = toml::from_str(decode).unwrap();
    values[family]
        .as_float()
        .expect("declare a per-byte float allowance")
}

fn work_profile(text: &str) -> std::collections::BTreeMap<String, f64> {
    text.lines()
        .flat_map(|line| {
            let record: Value = serde_json::from_str(line).unwrap();
            match record["record_type"].as_str() {
                Some(kind @ ("baseline" | "widened")) => record_work(&record, kind),
                _ => vec![],
            }
        })
        .collect()
}

fn record_work(record: &Value, kind: &str) -> Vec<(String, f64)> {
    let (fields, phases) = match kind {
        "baseline" => (&["family", "engine", "turn", "n"][..], "phase_statistics"),
        "widened" => (
            &["family", "engine", "kind", "position", "mode", "n"][..],
            "phases",
        ),
        _ => panic!("declare a profile record kind"),
    };
    let identity = fields
        .iter()
        .map(|field| match &record[*field] {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => panic!("profile field {field} is required"),
        })
        .collect::<Vec<_>>()
        .join(".");
    let values: Vec<(String, f64)> = serde_json::from_value(
        record
            .get("reference_phases")
            .unwrap_or(&record[phases])
            .clone(),
    )
    .unwrap();
    values
        .into_iter()
        .enumerate()
        .map(|(i, (phase, cost))| (format!("{kind}.{identity}.{i}.{phase}"), cost))
        .collect()
}
fn work_growth(
    current: &[(String, f64)],
    previous: &std::collections::BTreeMap<String, f64>,
    noise: f64,
) -> Vec<String> {
    current
        .iter()
        .filter_map(|(key, cost)| match previous.get(key) {
            Some(old) if cost.is_finite() && *cost > 0. && *cost <= old * (1. + noise) => None,
            Some(old) => Some(format!(
                "{key}: work {cost} exceeds recorded {old} plus {}%; reduce work",
                noise * 100.
            )),
            None => Some(format!(
                "{key}: missing work profile; record the measured phase"
            )),
        })
        .collect()
}
#[test]
fn seeded_work_growth_refuses_growth_and_accepts_shrinkage() {
    assert!(calibration(7286, 3_134_702, 3_015_890).is_err());
    let previous = [("small".into(), 100.), ("large".into(), 300.)]
        .into_iter()
        .collect();
    let shrunk = vec![("small".into(), 40.), ("large".into(), 240.)];
    assert!(law(240. / 40., 1.25, Some(3.)).is_err());
    assert!(obligation(240. / 40., 1.25, Some(3.)).is_ok());
    assert!(work_growth(&shrunk, &previous, RATIO_NOISE).is_empty());
    assert_eq!(
        work_growth(&[("small".into(), 101.)], &previous, 0.).len(),
        1
    );
    let increased = vec![("small".into(), 100.), ("large".into(), 330.)];
    assert_eq!(work_growth(&increased, &previous, RATIO_NOISE).len(), 1);
    assert_eq!(
        work_growth(&[("new".into(), 1.)], &previous, RATIO_NOISE).len(),
        1
    );
}

#[test]
fn seeded_paid_bytes_allow_shrinkage_and_refuse_surplus() {
    let cells: Vec<_> = [10, 100, 1000, 10000]
        .into_iter()
        .map(|n| Cell {
            n,
            body: n * 100,
            publications: vec![0],
            phases: vec![
                ("list-reply".into(), 1000. + (n * 2000) as f64),
                ("layout+scene".into(), 100.),
            ],
        })
        .collect();
    for slope in [f64::NAN, f64::INFINITY, -1.] {
        assert!(std::panic::catch_unwind(|| assess(&cells, false, true, slope)).is_err());
        assert!(!decoder_check(&[(1., 2.), (2., 3.)], slope).is_empty());
    }
    for unchanged in [false, true] {
        let failures: Vec<_> = assess(&cells, false, unchanged, 122.)
            .into_iter()
            .filter(|(_, r, b)| law(*r, *b, None).is_err())
            .collect();
        assert!(
            failures.is_empty(),
            "paid bytes must permit smaller work: {failures:?}"
        );
        let mut surplus = cells.clone();
        surplus[3].phases[0].1 += 1_000_000_000.;
        let failures: Vec<_> = assess(&surplus, false, unchanged, 122.)
            .into_iter()
            .filter(|(_, r, b)| law(*r, *b, None).is_err())
            .collect();
        assert!(
            failures.iter().any(|(k, _, _)| k.contains("residual")),
            "surplus must refuse its residual law"
        );
        assert!(
            failures
                .iter()
                .all(|(k, _, _)| k.contains("residual") || k.starts_with("unchanged-budget")),
            "{failures:?}"
        );
    }
}
