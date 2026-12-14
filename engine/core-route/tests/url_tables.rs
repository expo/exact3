mod support;

use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::*;
use exact_core_route::canonical_url;
use exact_location::*;
use exact_plan::{builder::PlanBuilder, Plan, SourcesId};
use std::path::Path;
use support::{variants, Entry};

fn check<E: Engine>(
    engine: &mut E,
    plan: &Plan,
    entry: Entry,
    url: &str,
    expected: &Result<String, Refusal>,
    turns: &mut u64,
    failures: &mut Vec<String>,
) {
    let before = engine.url();
    let admitted = entry.open(plan, url);
    if !entry.agrees(plan, url, &admitted) {
        failures.push(format!(
            "{entry:?} {url}: {admitted:?} differs from reference"
        ));
    }
    let actual = match entry {
        Entry::Strict => engine.open(url),
        Entry::Web => admitted.and_then(|url| engine.open(&url)),
    };
    let name = std::any::type_name::<E>();
    if &actual != expected {
        failures.push(format!("{name} {url}: {actual:?} != {expected:?}"));
    }
    // Keep the previous last record in view so a shorter log is detected too.
    let from = turns.saturating_sub(1);
    let recorded = match engine.turns(from).len() {
        0 if from != 0 => engine.turns(0).len() as u64,
        len => from + len as u64,
    };
    match actual {
        Ok(canonical) => {
            if engine.url() != canonical {
                failures.push(format!("{name} {url}: url() is not {canonical}"));
            }
        }
        Err(_) => {
            if engine.url() != before {
                failures.push(format!("{name} refusal changes URL: {url}"));
            }
            if recorded != *turns {
                failures.push(format!("{name} refusal runs a turn: {url}"));
            }
        }
    }
    *turns = recorded;
}

#[test]
fn interim_routed_fixtures_round_trip_root_urls() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut apps = vec![root.join("apps/notes")];
    let mut fixtures: Vec<_> = std::fs::read_dir(root.join("apps/web-fixture"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("app.contract").is_file())
        .collect();
    fixtures.sort();
    apps.extend(fixtures);
    let mut failures = vec![];
    let mut checked = 0;
    let mut tables = 0;
    let letter_fixture = root.join("apps/web-fixture/data");
    let mut plans: Vec<_> = apps
        .iter()
        .map(|app| {
            let plan = contract::compile_path(&app.join("app.contract")).unwrap();
            if app != &letter_fixture {
                return plan;
            }
            let source = plan
                .sources
                .iter()
                .position(|source| plan.str(source.name) == "countLetters")
                .expect("the letter-count fixture declares its source");
            // Both engines can open the fixture while its answer is pending.
            let mut builder = PlanBuilder::from_plan(plan);
            builder.fetch(
                SourcesId(source as u32),
                "GET",
                "https://fixture.example/letters/{text}",
                "https://fixture.example",
                &["text"],
                &[],
                "",
                "",
                "",
            );
            builder.finish().unwrap()
        })
        .collect();
    plans.push(
        contract::compile(
            r#"routes nav
  home "/"
  other "/other"
component Home
  derive a = searchParam(top(nav), "a")
  derive z = searchParam(top(nav), "z")
  view
    text a
"#,
        )
        .unwrap(),
    );
    for plan in plans {
        if plan.router.is_none() {
            continue;
        }
        let params: Vec<Vec<_>> = plan
            .routes
            .iter()
            .map(|r| {
                plan.str(r.pattern)
                    .split('/')
                    .filter_map(|s| s.strip_prefix(':'))
                    .map(|name| Param {
                        name,
                        kind: exact_location::Kind::Text,
                        required: true,
                    })
                    .chain(plan.query_params.iter().map(|q| Param {
                        name: plan.str(q.name),
                        kind: exact_location::Kind::Text,
                        required: false,
                    }))
                    .collect()
            })
            .collect();
        let rows: Vec<_> = plan
            .routes
            .iter()
            .zip(&params)
            .filter(|(r, _)| !r.notfound)
            .map(|(r, params)| Route {
                name: plan.str(r.name),
                pattern: plan.str(r.pattern),
                params,
                places: &[Place::Main],
                contexts: &[],
                default_context: None,
                outlets: &[],
                parent: r.parent.map(|p| plan.str(plan.routes[p.0 as usize].name)),
                presentation: Presentation::Column,
            })
            .collect();
        let pages = plan.routes.iter().filter_map(|r| {
            Some((
                plan.str(r.name),
                exact_location::StaticPages::new(plan.route_static_pages(r)?),
            ))
        });
        let table = Routes::with_static_pages(&rows, pages).unwrap();
        let mut interim = engine(&plan);
        let mut interim_turns = interim.turns(0).len() as u64;
        for row in &rows {
            let prefix = row.pattern.split(':').next().unwrap();
            let prefixes = [prefix.to_owned(), "/missing/".into(), format!("{prefix}/")];
            for prefix in prefixes {
                for capture in [
                    "", "1", "2", "a%20b", "%31", "%2f", "%ZZ", "%ff", ".", "..", "a+b", "é",
                    "%C3%A9",
                ] {
                    let mut suffixes: Vec<String> = ["", "/", "?", "?q=1", "?id=1", "?id=1&id=2"]
                        .map(str::to_owned)
                        .into();
                    for query in &plan.query_params {
                        let name = plan.str(query.name);
                        suffixes.extend([
                            format!("?{name}=storage"),
                            "?undeclared=1".into(),
                            format!("?{name}=1&{name}=2"),
                            format!("?{name}="),
                            format!("?{name}=a%20b%2b%26%C3%A9"),
                        ]);
                    }
                    if let [a, b, ..] = plan.query_params.as_slice() {
                        let (a, b) = (plan.str(a.name), plan.str(b.name));
                        suffixes.extend([format!("?{a}=1&{b}=2"), format!("?{b}=2&{a}=1")]);
                    }
                    for suffix in suffixes {
                        let url = format!("{prefix}{capture}{suffix}");
                        for raw in variants(&plan, &url) {
                            for entry in [Entry::Strict, Entry::Web] {
                                let expected = match entry {
                                    Entry::Strict => {
                                        match table.open(&raw).and_then(|v| table.url(&v)) {
                                            Err(e)
                                                if e.reason == Reason::UnknownRoute
                                                    && plan.routes.iter().any(|r| r.notfound) =>
                                            {
                                                entry.expected(&plan, &raw)
                                            }
                                            result => result,
                                        }
                                    }
                                    Entry::Web => entry.expected(&plan, &raw),
                                };
                                check(
                                    &mut interim,
                                    &plan,
                                    entry,
                                    &raw,
                                    &expected,
                                    &mut interim_turns,
                                    &mut failures,
                                );
                                checked += 1;
                            }
                        }
                    }
                }
            }
        }
        tables += 1;
    }
    println!(
        "routed fixtures: {tables} tables, {checked} entry cases, {} disagreements",
        failures.len()
    );
    assert!(tables >= 3);
    assert!(checked >= 1404);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn engine(plan: &Plan) -> CoreEngine {
    struct Fixed;
    impl StyledPlatform for Fixed {
        fn measure(&self, r: &Measurement<'_>) -> Metrics {
            let size = r.runs[0].style.font_size;
            Metrics {
                width: 40.,
                height: size,
                baseline: size,
            }
        }
    }
    CoreEngine::new(
        plan.clone(),
        1,
        HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(Fixed),
            column: exact_kernel_style::style::metrics::column(),
        },
    )
    .unwrap()
}

fn construction(plan: &Plan) -> Result<(), String> {
    struct Fixed;
    impl StyledPlatform for Fixed {
        fn measure(&self, r: &Measurement<'_>) -> Metrics {
            let size = r.runs[0].style.font_size;
            Metrics {
                width: 40.,
                height: size,
                baseline: size,
            }
        }
    }
    CoreEngine::new(
        plan.clone(),
        1,
        HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(Fixed),
            column: exact_kernel_style::style::metrics::column(),
        },
    )
    .map(|_| ())
}

#[test]
fn invalid_plan_routes_refuse_construction_with_the_route_and_location_reason() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes/app.contract");
    let original = contract::compile_path(&root).unwrap();
    for (route, pattern) in [(0, "/notes/:id"), (1, "/notes/:missing"), (1, "/")] {
        let mut plan = original.clone();
        let pattern_id = exact_plan::StrId(plan.strings.len() as u32);
        plan.strings.push(pattern);
        plan.routes[route].pattern = pattern_id;
        let reason = canonical_url(&plan, None).unwrap_err();
        assert_eq!(reason.reason, Reason::Table);
        assert_eq!(reason.detail, plan.str(plan.routes[1].name));
        assert_eq!(construction(&plan).unwrap_err(), reason.to_string());
    }
}

#[test]
fn refusals_carry_the_location_reason_detail_and_fix() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes/app.contract");
    let plan = contract::compile_path(&root).unwrap();
    for url in [
        "/notes/1?q=1",
        "/notes/1?id=1",
        "/notes/%ZZ",
        "/notes/%ff",
        "/notes/%2f",
        "/notes/é",
    ] {
        println!("{url}: {}", canonical_url(&plan, Some(url)).unwrap_err());
    }
}

fn location_definition_cases() -> Vec<(Plan, String, String)> {
    let mut cases = vec![];
    for name in ["MixedCase", "snake_case", "$id", "_id", "a0"] {
        let plan = contract::compile(&format!("routes nav\n  home \"/\"\n  item \"/item/:{name}\"\ncomponent App\n  view\n    text \"ok\"\n")).unwrap();
        cases.push((plan, "/item/%31".into(), "/item/1".into()));
    }
    for key in [
        "MixedCase",
        "snake_case",
        "a b",
        "é",
        "\u{feff}key",
        "a&=+",
        "\u{1}",
    ] {
        let literal = serde_json::to_string(key).unwrap();
        let plan = contract::compile(&format!("routes nav\n  home \"/\"\ncomponent App\n  derive q = searchParam(top(nav), {literal})\n  view\n    text q\n")).unwrap();
        let encoded: String = key.bytes().map(|b| format!("%{b:02x}")).collect();
        let canonical: String = key
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                    char::from(b).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        cases.push((
            plan,
            format!("/?{encoded}=text"),
            format!("/?{canonical}=text"),
        ));
    }
    let plan = contract::compile("routes nav\n  home \"/\"\n  item \"/item/:id\"\n  notfound\ncomponent App\n  derive q = searchParam(top(nav), \"q\")\n  view\n    text top(nav).name testId=\"route\"\n").unwrap();
    for (raw, expected) in [
        ("/missing/%61?%71=hello", "/missing/a?q=hello"),
        ("/what", "/what"),
        ("/unknown/", "/unknown/"),
        ("/unknown//%61", "/unknown//a"),
        ("/unknown/a%2fb", "/unknown/a%2Fb"),
    ] {
        cases.push((plan.clone(), raw.into(), expected.into()));
    }
    for value in ["%00", "%01", "%09", "%0a", "%7f", "%c2%85"]
        .into_iter()
        .map(str::to_owned)
        .chain(["x".repeat(257), "x".repeat(65536)])
    {
        for prefix in ["/item/", "/?q=", "/unknown?q="] {
            cases.push((
                plan.clone(),
                format!("{prefix}{value}"),
                format!("{prefix}{}", value.to_ascii_uppercase()).replace('X', "x"),
            ));
        }
    }
    cases
}

fn definition_failures(
    entry: impl Fn(&Plan, Entry, &str) -> Result<String, Refusal>,
) -> Vec<String> {
    let mut failures = vec![];
    for (plan, raw, expected) in location_definition_cases() {
        for kind in [Entry::Strict, Entry::Web] {
            let actual = entry(&plan, kind, &raw);
            if actual != Ok(expected.clone()) {
                failures.push(format!(
                    "{kind:?} {:?}: {actual:?}",
                    raw.chars().take(100).collect::<String>()
                ));
            }
        }
    }
    failures
}

#[test]
fn location_definition_names_notfound_and_text_on_interim() {
    let mut failures = definition_failures(|plan, entry, raw| entry.open(plan, raw));
    for (plan, raw, expected) in location_definition_cases() {
        if canonical_url(&plan, None).is_err() {
            continue;
        }
        let mut interim = engine(&plan);
        let mut interim_turns = interim.turns(0).len() as u64;
        for entry in [Entry::Strict, Entry::Web] {
            check(
                &mut interim,
                &plan,
                entry,
                &raw,
                &Ok(expected.clone()),
                &mut interim_turns,
                &mut failures,
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn seeded_location_trial_restrictions_are_refused() {
    for cause in 0..3 {
        let failures = definition_failures(|plan, entry, raw| {
            let seed = match cause {
                0 => {
                    plan.query_params
                        .iter()
                        .any(|q| plan.str(q.name) == "MixedCase")
                        || plan
                            .routes
                            .iter()
                            .any(|r| plan.str(r.pattern).contains(":MixedCase"))
                }
                1 => raw.starts_with("/missing/") && plan.routes.iter().any(|r| r.notfound),
                _ => raw.contains("%01"),
            };
            if seed {
                Err(Refusal {
                    reason: Reason::Type,
                    detail: "seeded restriction".into(),
                    fix: "accept the definition's location",
                })
            } else {
                entry.open(plan, raw)
            }
        });
        assert!(!failures.is_empty(), "cause {cause} escaped the URL table");
        println!("cause {cause}: URL table refuses the seed");
    }
}

#[test]
fn notfound_is_selected_and_absent_fallback_refuses_without_a_turn() {
    let plan = location_definition_cases()
        .into_iter()
        .find(|(p, _, _)| p.routes.iter().any(|r| r.notfound))
        .unwrap()
        .0;
    let mut interim = engine(&plan);
    fn selected<E: Engine>(engine: &mut E, url: &str) {
        assert_eq!(engine.open(url), Ok(url.into()));
        let Answered::Node(Some(node)) = engine
            .sync(Question::Find {
                test_id: "route".into(),
            })
            .unwrap()
        else {
            panic!("missing route view");
        };
        assert_eq!(
            engine.sync(Question::Text { node }),
            Ok(Answered::Texts(vec!["notfound".into()]))
        );
    }
    for entry in [Entry::Strict, Entry::Web] {
        let url = entry.open(&plan, "/missing/%61?q=text").unwrap();
        assert_eq!(url, "/missing/a?q=text");
        selected(&mut interim, &url);
    }
    let mut no_fallback = plan;
    no_fallback.routes.retain(|r| !r.notfound);
    let mut interim = engine(&no_fallback);
    let mut interim_turns = interim.turns(0).len() as u64;
    let mut failures = vec![];
    for entry in [Entry::Strict, Entry::Web] {
        let expected = entry.open(&no_fallback, "/unknown");
        assert_eq!(expected.as_ref().unwrap_err().reason, Reason::UnknownRoute);
        check(
            &mut interim,
            &no_fallback,
            entry,
            "/unknown",
            &expected,
            &mut interim_turns,
            &mut failures,
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
