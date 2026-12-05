mod support;

use exact_core_engine::{monospace_host, CoreEngine, DEFAULT_VIEWPORT};
use exact_engine_api::Engine;
use exact_location::*;
use std::path::Path;
use support::{variants, Entry};

fn route(name: &'static str, pattern: &'static str) -> Route<'static> {
    Route {
        name,
        pattern,
        params: if name == "note" {
            &[Param {
                name: "id",
                kind: Kind::Text,
                required: true,
            }]
        } else {
            &[]
        },
        places: &[Place::Main],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: None,
        presentation: Presentation::Column,
    }
}

fn agrees(
    expected: &Result<String, Refusal>,
    actual: &Result<String, Refusal>,
    current: &str,
) -> bool {
    actual == expected && actual.as_ref().map_or(true, |u| u == current)
}

#[test]
fn generated_urls_agree_with_location() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let table = Routes::new(Box::leak(Box::new([route("note", "/notes/:id")]))).unwrap();
    let plan = contract::compile_path(&root.join("apps/notes/app.contract")).unwrap();
    let mut interim = CoreEngine::new(plan.clone(), 1, monospace_host(DEFAULT_VIEWPORT)).unwrap();
    let mut differences = vec![];
    let mut spelling_differences = 0;
    let mut checked = 0;
    for prefix in ["/notes/", "/missing/", "/notes//"] {
        for capture in [
            "1", "2", "a%20b", "%31", "%2f", "%ZZ", "%ff", ".", "..", "a+b", "é", "%C3%A9",
        ] {
            for suffix in ["", "/", "?", "?q=1", "?id=1", "?id=1&id=2"] {
                let url = format!("{prefix}{capture}{suffix}");
                for raw in variants(&plan, &url) {
                    for entry in [Entry::Strict, Entry::Web] {
                        let expected = match entry {
                            Entry::Strict => match table.open(&raw).and_then(|v| table.url(&v)) {
                                Err(e)
                                    if e.reason == Reason::UnknownRoute
                                        && plan.routes.iter().any(|r| r.notfound) =>
                                {
                                    entry.expected(&plan, &raw)
                                }
                                result => result,
                            },
                            Entry::Web => entry.expected(&plan, &raw),
                        };
                        let admitted = entry.open(&plan, &raw);
                        if !entry.agrees(&plan, &raw, &admitted) {
                            differences
                                .push(format!("{entry:?} {raw}: {admitted:?} != {expected:?}"));
                        }
                        let actual = match entry {
                            Entry::Strict => interim.open(&raw),
                            Entry::Web => admitted.clone().and_then(|u| interim.open(&u)),
                        };
                        let current = interim.url();
                        if actual.as_ref().ok() != expected.as_ref().ok() {
                            spelling_differences += 1;
                        }
                        if !agrees(&expected, &actual, &current) {
                            differences.push(format!(
                                "interim {entry:?} {raw:?}: {actual:?} != {expected:?}; url={current:?}"
                            ));
                        }
                        checked += 1;
                    }
                }
            }
        }
    }
    println!("detail domain: {checked} entry cases; acceptance/spelling disagreements {spelling_differences:?}; full disagreements {}", differences.len());
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn seeded_raw_router_entry_is_refused_by_the_comparison() {
    let rows = [route("note", "/notes/:id")];
    let location = Routes::new(&rows).unwrap();
    let raw = "/notes/%31";
    let expected = location.open(raw).and_then(|v| location.url(&v));
    let table = exact_route::Table {
        routes: vec![
            exact_route::Route {
                name: "home".into(),
                pattern: "/".into(),
                parent: None,
                tab: false,
                notfound: false,
            },
            exact_route::Route {
                name: "note".into(),
                pattern: "/notes/:id".into(),
                parent: Some(0),
                tab: false,
                notfound: false,
            },
        ],
    };
    let (router, refusal) = exact_route::Router::launch(&table, raw);
    assert!(refusal.is_none());
    let forwarded = exact_route::top(&router).unwrap().location();
    assert!(!agrees(&expected, &Ok(forwarded.clone()), &forwarded));
    println!(
        "raw-router seed refused: {forwarded} != {}",
        expected.unwrap()
    );
}
