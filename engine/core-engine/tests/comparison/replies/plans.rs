use super::*;

include!("fixtures.rs");

struct Font;

impl exact_engine_api::Platform for Font {
    fn measure(&self, text: &str, size: f32, width: f32) -> exact_engine_api::Metrics {
        let natural = text.chars().count() as f32 * size * 0.5;
        let lines = if width > 0. {
            (natural / width).ceil().max(1.)
        } else {
            text.len().max(1) as f32
        };
        exact_engine_api::Metrics {
            width: natural.min(width),
            height: size * lines,
            baseline: size * 0.8,
        }
    }
}

impl exact_scene::text::StyledPlatform for Font {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> exact_engine_api::Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        exact_engine_api::Platform::measure(self, &text, r.runs[0].style.font_size, width)
    }
}

/// Replay the unmodified catalogue at a second body size. Every comparison still
/// includes hits, measured frames, requests, turn verdicts and the canonical URL.
#[cfg(not(exact_native))]
#[test]
#[ignore = "drives every admitted route or source plan"]
fn catalogue_drives_at_twenty_point_body() {
    let viewport = Viewport {
        font: 20.,
        ..VIEWPORT
    };
    let plans = catalogue();
    assert_eq!(plans.len(), 37);
    for fixture in plans {
        let run = |label, steps: &[Input], seed| {
            run_schedule(
                &fixture,
                label,
                steps,
                || {
                    Carrier::new(reference_host_at(&fixture.plan, viewport).unwrap(), |_| {
                        Vec::new()
                    })
                },
                measured_at(viewport),
                true,
                seed,
            )
        };
        let mut classes = BTreeMap::new();
        let mut schedules = 0;
        for (label, steps) in extra_schedules(&fixture) {
            let Ran::Class(class, detail) = run(label, &steps, strict::Seed::None) else {
                panic!("{} was admitted", fixture.name);
            };
            schedules += 1;
            *classes.entry(class).or_insert(0usize) += 1;
            // One plan's column is a sum of text heights off the grid at this body, as its
            // row of `replies-ledger.tsv` reads at 16 points.
            let expected = match fixture.name.as_str() {
                "web-fixture/layout-defaults/app" => "unit",
                _ => "equal",
            };
            assert_eq!(class, expected, "{} {label}: {detail:?}", fixture.name);
        }
        assert!(schedules > 0);
        println!("body20 {} {classes:?}", fixture.name);
    }
}

#[cfg(not(exact_native))]
#[test]
#[ignore = "draws request schedules on the eight newly admitted catalogue plans"]
fn drawn_catalogue_requests_at_twenty_point_body() {
    use Input::{Drain, Open, Press, Reply};
    let viewport = Viewport {
        font: 20.,
        ..VIEWPORT
    };
    let fail = Answer::Failure(FailureKind::Network);
    let scalar = Answer::Bytes(br#"{"title":"received"}"#);
    let rows = Answer::Bytes(br#"[{"id":"a","title":"A"},{"id":"b","title":"B"}]"#);
    let text = Answer::Bytes(br#""received""#);
    let nested = Answer::Bytes(br#"[{"number":7,"bool":true,"string":"row","optional":null,"list_option":[],"record_option":{"name":"kept"},"list":[],"record":{"name":"tag"}}]"#);
    let mut plans = 0;
    for fixture in catalogue() {
        let options: Vec<Input> = match fixture.name.as_str() {
            "web-fixture/requests/app" | "web-fixture/requests/branches.contract" => vec![
                Press("save"),
                Drain(false, scalar),
                Drain(true, fail),
                Reply(0, scalar),
                Drain(false, Answer::Mistyped),
            ],
            "web-fixture/requests/scalar.contract" => vec![
                Press("save"),
                Drain(false, scalar),
                Drain(true, rows),
                Reply(0, fail),
                Drain(false, fail),
            ],
            "web-fixture/saves/app" => vec![
                Press("save"),
                Press("pair"),
                Press("assign"),
                Press("changeId"),
                Drain(true, scalar),
                Drain(false, rows),
                Drain(false, fail),
                Reply(0, rows),
            ],
            "web-fixture/feed/app" => vec![
                Press("refresh"),
                Press("toggle"),
                Drain(true, rows),
                Drain(false, fail),
                Drain(false, Answer::Bytes(b"[]")),
                Reply(0, rows),
            ],
            "web-fixture/sources/app" => vec![
                Reply(0, nested),
                Reply(0, fail),
                Reply(0, Answer::Bytes(b"[]")),
                Reply(0, Answer::Mistyped),
            ],
            "web-fixture/src3-items/app" => vec![
                Press("restore"),
                Press("remove"),
                Press("refresh"),
                Drain(false, text),
                Drain(true, fail),
                Reply(0, text),
            ],
            "web-fixture/turn-shop/back-members/app" => vec![
                Open("/detail"),
                Open("/"),
                Open("/other"),
                Drain(false, text),
                Drain(true, fail),
            ],
            _ => continue,
        };
        plans += 1;
        for seed in 1..=64 {
            let mut rng = contract_difftest::rng::Rng::new(seed);
            let steps: Vec<_> = (0..12)
                .map(|_| options[rng.range(0, options.len() - 1)].clone())
                .collect();
            let run = |seed| {
                run_schedule(
                    &fixture,
                    "draw",
                    &steps,
                    || {
                        Carrier::new(reference_host_at(&fixture.plan, viewport).unwrap(), |_| {
                            Vec::new()
                        })
                    },
                    measured_at(viewport),
                    true,
                    seed,
                )
            };
            match run(strict::Seed::None) {
                Ran::Class("equal", None) => {}
                Ran::Class(class, detail) => {
                    panic!("{} draw {seed}: {class} {detail:?} {steps:?}", fixture.name)
                }
                _ => panic!("{} was admitted", fixture.name),
            }
            if seed == 1 {
                assert!(matches!(
                    run(strict::Seed::TallerText),
                    Ran::Class("differs", _)
                ));
            }
        }
        println!("{}: 64 exact draws", fixture.name);
    }
    assert_eq!(plans, 8);
}

/// The cost fixtures' ordinary host supplies the same font to both subjects.
#[cfg(not(exact_native))]
#[test]
#[ignore = "drives every admitted route or source on the cost host"]
fn catalogue_drives_on_the_cost_host() {
    let plans = catalogue();
    assert_eq!(plans.len(), 37);
    let mut differences = Vec::new();
    let mut total = 0;
    for fixture in plans {
        let schedules = extra_schedules(&fixture);
        assert!(!schedules.is_empty());
        for (index, (label, steps)) in schedules.into_iter().enumerate() {
            total += 1;
            let run = |seed| {
                run_schedule(
                    &fixture,
                    label,
                    &steps,
                    || {
                        Carrier::new(
                            reference_measured(&fixture.plan, VIEWPORT, Box::new(Font)).unwrap(),
                            |_| Vec::new(),
                        )
                    },
                    exact_core_engine::HostInputs {
                        viewport: VIEWPORT,
                        platform: Box::new(Font),
                        column: exact_style_api::css::metrics::column(),
                    },
                    true,
                    seed,
                )
            };
            if index == 0 {
                assert!(
                    matches!(run(strict::Seed::WrongUrl), Ran::Class("differs", _)),
                    "{} {label}",
                    fixture.name
                );
                let Ran::Class("differs", Some(detail)) = run(strict::Seed::MoveFrame) else {
                    panic!("{} {label}: moved frame was missed", fixture.name)
                };
                assert!(detail.contains(" x"), "{} {label}: {detail}", fixture.name);
            }
            match run(strict::Seed::None) {
                Ran::Class("equal", None) => {}
                Ran::Class(class, detail) => {
                    differences.push(format!("{} {label}: {class} {detail:?}", fixture.name))
                }
                _ => panic!("{} was admitted", fixture.name),
            }
        }
    }
    assert_eq!(total, 127);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
