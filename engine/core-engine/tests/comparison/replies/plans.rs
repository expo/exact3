use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Source,
    Call,
    Fetch,
    Graphql,
    Route,
    Mutation,
    CatalogueFetch,
    CatalogueRoute,
    CatalogueMutation,
    /// Notes and the plans shaped like it: a list at `/`, a note at `/notes/:id`.
    CatalogueNotes,
    CatalogueNotesMutation,
}

impl Kind {
    pub fn calls(self) -> bool {
        matches!(self, Self::Source | Self::Call)
    }
}

pub(super) struct Fixture {
    pub name: String,
    pub plan: Plan,
    pub kind: Kind,
}

const CALL: &str = r#"
component App
  state q = "start"
  state showing = true
  resource first = readFirst(q) when showing as shape number else empty()
  resource second = readSecond() as shape number
  action edit
    q = "next"
  action hide
    showing = false
  action refreshFirst
    refresh first
  view
    column
      text `${first} ${pending(first)} ${failed(first)}` testId="first"
      text `${second} ${pending(second)}` testId="second"
      button "Edit" press=edit testId="edit"
      button "Hide" press=hide testId="hide"
      button "Refresh" press=refreshFirst testId="refresh"
"#;

const SHAPE: &str = r#"shape Item
  name: string
  note: option<string>

shape Answer
  item: Item
  count: number

source readFirst(q: string) as shape Answer
  url "https://data.example.test/items/{q}"
  header "X-Query" "read-{q}"

source readSecond() as shape Answer
  url "https://data.example.test/items"
"#;

const FETCH: &str = r#"
component App
  state q = "start / +"
  state showing = true
  resource first = readFirst(q) when showing as shape Answer else empty(count=8)
  resource second = readSecond() as shape Answer
  action edit
    q = "next / +"
  action hide
    showing = false
  action refreshFirst
    refresh first
  view
    column
      text `${first.item.name} ${first.count} ${pending(first)} ${failed(first)}` testId="first"
      text `${second.count} ${pending(second)}` testId="second"
      button "Edit" press=edit testId="edit"
      button "Hide" press=hide testId="hide"
      button "Refresh" press=refreshFirst testId="refresh"
"#;

fn fixture(name: &str, source: &str, kind: Kind) -> Fixture {
    let source = source
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("button ") && !line.contains(" width=") {
                format!("{line} width=96")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let plan = contract::compile(&source).unwrap_or_else(|e| panic!("{name}: {e:?}\n{source}"));
    let plan = Plan::decode(&plan.encode()).unwrap();
    assert_eq!(
        plan.resources.len(),
        if kind == Kind::Route { 3 } else { 2 }
    );
    Fixture {
        name: name.into(),
        plan,
        kind,
    }
}

pub(super) fn fixtures() -> Vec<Fixture> {
    let mut out = vec![
        fixture(
            "source-slice",
            &CALL
                .replace("  action refreshFirst\n    refresh first\n", "")
                .replace(
                    "      button \"Refresh\" press=refreshFirst testId=\"refresh\"\n",
                    "",
                )
                .replace(" testId=\"edit\"", " testId=\"edit\" width=96")
                .replace(" testId=\"hide\"", " testId=\"hide\" width=96"),
            Kind::Source,
        ),
        fixture("app-source", CALL, Kind::Call),
        fixture("state-arguments", &format!("{SHAPE}{FETCH}"), Kind::Fetch),
        fixture(
            "declared-graphql",
            include_str!("../../../../core-plan/tests/fixtures/declared-source.contract"),
            Kind::Graphql,
        ),
        fixture(
            "same-http-request",
            &format!("{SHAPE}{FETCH}")
                .replace("items/{q}", "items/shared")
                .replace("read-{q}", "read-shared"),
            Kind::Fetch,
        ),
    ];
    let routed = FETCH
        .replacen(
            "component App\n",
            r#"component App
  derive routeId = top(nav).name == "item" ? top(nav).params.id : ""
  resource routed = readFirst(routeId) when routeId != "" as shape Answer
"#,
            1,
        )
        .replace(
            "      text `${second.count}",
            "      text `${routed.count}` testId=\"route\"\n      text `${second.count}",
        );
    out.push(fixture(
        "route-arguments",
        &format!("routes nav\n  home \"/\"\n    item \"/item/:id\"\n\n{SHAPE}{routed}"),
        Kind::Route,
    ));
    for (method, body) in [
        ("GET", ""),
        ("POST", "  body json\n"),
        ("PUT", "  body json\n"),
        ("PATCH", "  body json\n"),
        ("DELETE", ""),
    ] {
        for (mode, clause) in [
            ("newest", ""),
            ("queue", " queue"),
            ("parallel", " parallel"),
        ] {
            for refresh in ["", " refreshes first, second"] {
                let (twice, twice_button) = if mode == "newest" {
                    ("", "")
                } else {
                    (
                        r#"  action sendTwice
    send saved = save(q)
    send saved = save("second /")
"#,
                        r#"      button "Send twice" press=sendTwice testId="send-twice"
"#,
                    )
                };
                let source = format!(
                    "{SHAPE}\nsource save(q: string) as shape Answer\n  url \"https://data.example.test/saved/{{q}}\"\n  method \"{method}\"\n{body}\n{}",
                    FETCH.replacen("  action edit\n", &format!(
                        "  mutation saved as shape Answer{clause}{refresh}\n  action sendOne\n    send saved = save(q)\n{twice}  action edit\n"
                    ), 1).replace("      button \"Edit\"", &format!("      button \"Send\" press=sendOne testId=\"send\"\n{twice_button}      text `${{pending(saved)}} ${{failed(saved)}}` testId=\"saved\"\n      button \"Edit\""))
                );
                let name = format!(
                    "{}/{mode}/{}",
                    method.to_ascii_lowercase(),
                    if refresh.is_empty() {
                        "keep"
                    } else {
                        "refresh"
                    }
                );
                out.push(fixture(&name, &source, Kind::Mutation));
                if method == "POST" && mode == "parallel" && !refresh.is_empty() {
                    let shared = source
                        .replace("  action sendOne\n", "  mutation secondSave as shape Answer refreshes second\n  action sendOther\n    send secondSave = save(q)\n  action sendOne\n")
                        .replace("      button \"Send\"", "      button \"Send other\" press=sendOther testId=\"send-other\"\n      button \"Send\"");
                    out.push(fixture(
                        "mutations-sharing-a-refresh",
                        &shared,
                        Kind::Mutation,
                    ));
                }
            }
        }
    }
    out
}

pub(super) fn catalogue() -> Vec<Fixture> {
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    super::ledger::plan_census()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            if fields.next()? != "plan" {
                return None;
            }
            let (app, entry) = (fields.next()?, fields.next()?);
            if fields.next()? != "0" {
                return None;
            }
            let plan = super::ledger::compile_entry(&apps, app, entry);
            if plan.routes.is_empty() && plan.sources.is_empty() {
                return None;
            }
            let notes = plan
                .routes
                .iter()
                .any(|r| plan.str(r.pattern) == "/notes/:id");
            let kind = if notes && plan.mutations.is_empty() {
                Kind::CatalogueNotes
            } else if notes {
                Kind::CatalogueNotesMutation
            } else if !plan.mutations.is_empty() {
                Kind::CatalogueMutation
            } else if plan.routes.is_empty() {
                Kind::CatalogueFetch
            } else {
                Kind::CatalogueRoute
            };
            Some(Fixture {
                name: format!("{app}/{entry}"),
                plan,
                kind,
            })
        })
        .collect()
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
    assert_eq!(plans.len(), 32);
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
            if fixture.name == "web-fixture/layout-defaults/app" {
                assert!(
                    detail.is_some_and(|s| s.contains("Type(\"change\", \"First\")")
                        && s.contains("CommitRefused")
                        && s.contains("interim Press(Ok((Queued, Accepted)))"))
                );
                assert_eq!(class, "differs");
            } else {
                assert_eq!(class, "equal", "{} {label}: {detail:?}", fixture.name);
            }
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
    assert_eq!(plans.len(), 32);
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
                            reference_measured(
                                &fixture.plan,
                                VIEWPORT,
                                Box::new(exact_engine_cost::Font),
                            )
                            .unwrap(),
                            |_| Vec::new(),
                        )
                    },
                    exact_core_engine::HostInputs {
                        viewport: VIEWPORT,
                        platform: Box::new(exact_engine_cost::Font),
                        column: exact_kernel::style::metrics::column(),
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
    assert_eq!(total, 109);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
