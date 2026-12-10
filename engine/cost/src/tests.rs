use super::*;

#[path = "turn_tests.rs"]
mod turn_tests;
#[path = "wide_tests.rs"]
mod wide_tests;

const NOTES_DECODE_ALLOWANCE: f64 = 122.0;
const ROWS_DECODE_ALLOWANCE: f64 = 123.0;

fn decoder_allowance(family: &str) -> f64 {
    match family {
        "notes" => NOTES_DECODE_ALLOWANCE,
        "rows" => ROWS_DECODE_ALLOWANCE,
        _ => panic!("unknown decoder allowance family: {family}"),
    }
}

fn notes() -> Vec<u8> {
    contract::compile_path(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes/app.contract"),
    )
    .unwrap()
    .encode()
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

fn finish(errors: Vec<String>) {
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

fn noise_supported(spread: f64) -> bool {
    spread.is_finite()
        && (0. ..=RATIO_NOISE).contains(&spread)
        && RATIO_NOISE <= 0.05
        && law(3. * 1.1 / (1. + spread), 2., Some(3.)).is_err()
}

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
        vec![format!(
            "decoder fitted {per_byte}/byte exceeds allowance {allowance} plus 5%; reduce decoder work"
        )]
    } else {
        vec![]
    }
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
        assert_eq!(verdict.is_ok(), passes);
    }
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
        let checks = assess(&cells, false, name == "unchanged-linear", 0.);
        let failures: Vec<_> = checks
            .iter()
            .filter(|(_, r, b)| law(*r, *b, None).is_err())
            .map(|(k, _, _)| k.as_str())
            .collect();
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
    finish(wide_tests::window_tests::window_blocking());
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
                    let reply = exact_data_seam::Outcome::Response(exact_data_seam::Response {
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
                            exact_data_seam::fetches::decode_source_reply(&plan, ty, "rows", reply)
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
