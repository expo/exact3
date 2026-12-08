use exact_static_web::{build, Build};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

const FIXTURE_ORIGIN: &str = "https://requests.example";
const DETAIL_DOCUMENT: &str = "routes/1.html";

#[test]
fn publish_route_requests() {
    let temp = tempfile::tempdir().unwrap();
    let out = std::env::var_os("EXACT_ROUTE_REQUESTS_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("site"));
    let control = std::env::var_os("EXACT_ROUTE_REQUESTS_MAIN_OUT").map(PathBuf::from);
    let ordinary_control = std::env::var_os("EXACT_ROUTE_REQUESTS_MAIN_SRC").is_none();
    let origin =
        std::env::var("EXACT_ROUTE_REQUESTS_ORIGIN").unwrap_or_else(|_| FIXTURE_ORIGIN.to_owned());
    let app = temp.path().join("fixture");
    fs::create_dir(&app).unwrap();
    fs::write(
        app.join("app.json"),
        include_str!("route-requests/app.json"),
    )
    .unwrap();
    let mut fixtures = vec![
        (
            "ordering".to_owned(),
            include_str!("route-requests/ordering.contract").to_owned(),
        ),
        (
            "requests".to_owned(),
            include_str!("route-requests/app.contract").to_owned(),
        ),
        (
            "control".to_owned(),
            include_str!("route-requests/control.contract").to_owned(),
        ),
        (
            "route-gate".to_owned(),
            include_str!("route-requests/route-gate.contract").to_owned(),
        ),
        (
            "route-gate-reversed".to_owned(),
            include_str!("route-requests/route-gate.contract").replace(
                r#"route.name == "detail" and query != "mute""#,
                r#"query != "mute" and route.name == "detail""#,
            ),
        ),
    ];
    // No path parameter, query or not-found route: the route table's URL reading encodes nothing,
    // and the page encodes a segment of its own, from state, so the activation needs an encoder.
    let unencoded = include_str!("route-requests/ordering.contract")
        .replace("  notfound\n", "")
        .replace("  action follow(url: string)\n    nav = go(nav, url)\n", "")
        .replace(" navigationKey=`${top(nav).id}` navigate=follow", "")
        .replace(
            "              text second.value testId=\"second\"\n",
            "              text second.value testId=\"second\"\n              text encodeRouteSegment(first.value == \"\" ? \"waiting\" : \"ready\") testId=\"encoded\"\n",
        );
    fixtures.push(("unencoded".to_owned(), unencoded));
    // A literal-only route table, whose URL reading encodes nothing, and a stateless view that
    // encodes a value read at run time: its activation declares the encoder itself.
    fixtures.push((
        "literal-encoder".to_owned(),
        include_str!("route-requests/literal-encoder.contract").to_owned(),
    ));
    for count in [8, 64] {
        let mut source = String::from(
            "routes nav\n  list \"/\" render=build\n    detail \"/items/:id\" render=request\n",
        );
        for index in 2..count {
            use std::fmt::Write;
            writeln!(source, "    filler{index} \"/filler-{index}\" render=build").unwrap();
        }
        source.push_str(include_str!("route-requests/ownership.contract"));
        fixtures.push((format!("owners{count}"), source));
    }
    for count in [2, 16] {
        let mut rows = String::new();
        let mut view = String::new();
        use std::fmt::Write;
        for index in 0..count {
            let argument = if index == 0 {
                "route.params.id".to_owned()
            } else {
                format!(r#"searchParam(route, "q") + "-{index}""#)
            };
            writeln!(rows, "  resource answer{index} = item({argument}) when detail as shape Reply else empty()").unwrap();
            writeln!(
                view,
                "        text answer{index}.value testId=\"shared-{index}\""
            )
            .unwrap();
        }
        fixtures.push((
            format!("shared{count}"),
            format!(
                r#"routes nav
  list "/" render=build
    detail "/items/:id" render=request
shape Reply
  value: string
source item(id: string) as shape Reply
  url "https://requests.example/api/item/{{id}}"
component App
  derive route = top(nav)
  derive detail = route.name == "detail"
{rows}  view
    main
      if detail
{view}      else
        link href="/items/7?q=blue" testId="item-link"
          text "Item 7"
"#
            ),
        ));
    }
    let ownership = fixtures
        .iter()
        .find(|(name, _)| name == "owners8")
        .unwrap()
        .1
        .clone();
    let controls = ownership
        .replace("  view\n", "  state selected = false\n  action choose(value: bool)\n    selected = value\n  state draft = \"initial\"\n  action edit(value: string)\n    draft = value\n  view\n")
        .replace("        text id", "        input type=\"checkbox\" checked=selected change=choose aria-label=\"Selected\"\n        input type=\"password\" value=draft change=edit aria-label=\"Draft\" testId=\"draft\"\n        text draft testId=\"draft-result\"\n        text id");
    let visit = ownership
        .replace("item(id: string)", "item(id: string, tab: string)")
        .replace("/api/item/{id}", "/api/item/{id}?tab={tab}")
        .replace("item(id) when detail", "item(id, route.tab) when detail")
        .replace("when detail and query != \"mute\"", "when false");
    let router_visit = visit
        .replace("route.tab", "nav.tab")
        .replace("  list ", "  tab list ")
        .replace(
            "\nshape Reply",
            "\n  tab other \"/other\" render=build\nshape Reply",
        );
    fixtures.extend([
        ("controls".to_owned(), controls),
        ("visit".to_owned(), visit),
        ("router-visit".to_owned(), router_visit),
        ("legacy".to_owned(), ownership.replace("detail", "legacy")),
        (
            "preparation".to_owned(),
            ownership.replace(
                "extra(id, query) when detail and query != \"mute\"",
                "extra(id, encodeRouteSegment(query)) when detail and query != \"\"",
            ),
        ),
        // Silent where it should be: the one row's gate is closed at `/items/7` and the one
        // resource the page asks there reads state, which the launch set refuses.
        (
            "silent".to_owned(),
            ownership
                .replace(
                    "item(id) when detail as",
                    "item(id) when detail and query == \"open\" as",
                )
                .replace("when detail and query != \"mute\"", "when false"),
        ),
        (
            "state-preparation".to_owned(),
            ownership
                .replace(
                    "extra(id, query) when detail and query != \"mute\"",
                    "extra(id, encodeRouteSegment(query + suffix)) when detail and query != \"\"",
                )
                .replace("state suffix = \"local\"", "state suffix = \"\""),
        ),
    ]);
    // The startup boundary's large view, its catalogue rendered by the client.
    let startup = include_str!("../../apps/web-fixture/delivery-turn/startup/app.contract");
    let built = "tab catalogue \"/\" render=build";
    assert_eq!(startup.matches(built).count(), 1);
    let startup = startup
        .replace(built, "tab catalogue \"/\" render=client")
        .replace(
            "https://delivery.example",
            &format!("{FIXTURE_ORIGIN}/api/startup"),
        );
    fixtures.push(("startup".to_owned(), startup));
    // Notes, asking the harness: `/api/notes` and `/api/notes/:id`.
    let notes = include_str!("../../apps/notes/app.contract");
    let notes = notes.replace("https://notes.example", &format!("{FIXTURE_ORIGIN}/api"));
    fixtures.push(("notes".to_owned(), notes));
    // Apps the subset law reads beside the fixtures, asking the harness at `/api/<app>/`.
    for (name, source, from) in [
        (
            "apple-tabs",
            include_str!("../../apps/apple-tabs/app.contract"),
            "https://products.example",
        ),
        (
            "navigation-forms",
            include_str!("../../apps/navigation-forms/app.contract"),
            "http://127.0.0.1:43189/api",
        ),
    ] {
        assert!(source.contains(from), "{name} asks {from}");
        let source = source.replace(from, &format!("{FIXTURE_ORIGIN}/api/{name}"));
        fixtures.push((name.to_owned(), source));
    }
    let mut compared = 0;
    let mut differences = Vec::new();
    let mut size_failures = Vec::new();
    let limits: toml::Value =
        toml::from_str(include_str!("../ratchets/route_requests.toml")).unwrap();
    let empty = toml::Table::new();
    for (name, source) in fixtures {
        let source = source.replace(FIXTURE_ORIGIN, &origin);
        fs::write(app.join("app.contract"), source).unwrap();
        if name == "notes" {
            let forma = include_str!("../../apps/notes/app.forma");
            fs::write(app.join("app.forma"), forma).unwrap();
        }
        for (mode, development) in [("release", false), ("development", true)] {
            let site = out.join(&name).join(mode);
            let result = build(&Build {
                app: app.clone(),
                out: site.clone(),
                development,
                fragment: None,
            });
            assert_eq!(result.exit_code, 0, "{name}/{mode}: {:?}", result.findings);
            fs::write(site.with_extension("json"), result.result.to_string()).unwrap();
            let apps = [
                "notes",
                "apple-tabs",
                "navigation-forms",
                "startup",
                "silent",
            ];
            let unrecorded = ["ordering", "unencoded", "literal-encoder"];
            if unrecorded.contains(&name.as_str()) || apps.contains(&name.as_str()) {
                continue;
            }
            let docs = limits["route_requests"]
                .get(&name)
                .and_then(|fixture| fixture.get(mode))
                .and_then(toml::Value::as_table)
                .unwrap_or(&empty);
            check_bytes(
                &site,
                &result.result["files"],
                docs,
                origin == FIXTURE_ORIGIN,
                &mut size_failures,
            );
            if let Some(control) = &control {
                let control = control.join(&name).join(mode);
                let launch = if ordinary_control && !development {
                    limits["route_requests"]["ordinary_launch_differences"].get(&name)
                } else {
                    None
                };
                compared += compare_publication(
                    &control,
                    &site,
                    |file| docs.contains_key(file),
                    launch.map(|digests| (origin.as_str(), digests)),
                    &mut differences,
                );
                if let ("owners8", Some(digests)) = (name.as_str(), launch) {
                    seeded_document_differs(
                        &temp.path().join("launch-seed"),
                        &control,
                        &site,
                        docs,
                        Some((&origin, digests)),
                    );
                }
            } else if name == "owners8" && !development {
                seeded_document_differs(&temp.path().join("seed"), &site, &site, docs, None);
            }
        }
    }
    if control.is_some() {
        assert!(
            compared >= 100,
            "the fixture matrix compared only {compared} files"
        );
        assert!(
            differences.is_empty(),
            "{compared} files compared with the control publication:\n{}",
            differences.join("\n")
        );
        println!("{compared} files checked against the control publication");
    }
    assert!(size_failures.is_empty(), "{}", size_failures.join("\n"));
}

fn compare_publication(
    control: &Path,
    site: &Path,
    selected: impl Fn(&str) -> bool,
    launch: Option<(&str, &toml::Value)>,
    differences: &mut Vec<String>,
) -> usize {
    let files = |path: &Path| {
        let receipt: serde_json::Value =
            serde_json::from_slice(&fs::read(path.with_extension("json")).unwrap()).unwrap();
        receipt["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["file"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let actual = files(site);
    assert_eq!(
        files(control),
        actual,
        "{} publishes the same files",
        site.display()
    );
    let mut compared = 0;
    for name in actual {
        let agrees = if let (DETAIL_DOCUMENT, Some((origin, digests))) = (name.as_str(), launch) {
            let expected = digests.as_array().unwrap();
            assert_eq!(expected.len(), 2, "ordinary and early document digests");
            launch_digests(&control.join(&name), &site.join(&name), origin).is_some_and(|pair| {
                pair.iter()
                    .zip(expected)
                    .all(|(actual, expected)| Some(actual.as_str()) == expected.as_str())
            })
        } else if selected(&name) {
            continue;
        } else {
            fs::read(site.join(&name)).unwrap() == fs::read(control.join(&name)).unwrap()
        };
        compared += 1;
        if !agrees {
            differences.push(site.join(name).display().to_string());
        }
    }
    compared
}

fn launch_digests(control: &Path, site: &Path, origin: &str) -> Option<[String; 2]> {
    let html = [control, site].map(|path| fs::read_to_string(path).unwrap());
    if origin != FIXTURE_ORIGIN && html.iter().any(|html| html.contains(FIXTURE_ORIGIN)) {
        return None;
    }
    // The browser fixture supplies a fresh loopback port for each run.
    let normalized = html.map(|html| html.replace(origin, FIXTURE_ORIGIN));
    let [ordinary, early] = normalized.each_ref().map(|html| html.as_bytes());
    let prefix = ordinary
        .iter()
        .zip(early)
        .take_while(|(a, b)| a == b)
        .count();
    let [ordinary, early] = [ordinary, early].map(|bytes| &bytes[prefix..]);
    let suffix = ordinary
        .iter()
        .rev()
        .zip(early.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    Some(
        [ordinary, early]
            .map(|bytes| format!("{:x}", Sha256::digest(&bytes[..bytes.len() - suffix]))),
    )
}

fn check_bytes(
    site: &Path,
    files: &serde_json::Value,
    limits: &toml::Table,
    measure: bool,
    failures: &mut Vec<String>,
) {
    let mut selected = 0;
    for file in files.as_array().unwrap() {
        let name = file["file"].as_str().unwrap();
        if !name.ends_with(".html") {
            continue;
        }
        let carries_receipt = fs::read_to_string(site.join(name))
            .unwrap()
            .contains("function routePop({key}){");
        let cap = limits.get(name);
        assert_eq!(carries_receipt, cap.is_some(), "{} {name}", site.display());
        let Some(cap) = cap else { continue };
        selected += 1;
        if !measure {
            continue;
        }
        for (index, key) in ["raw", "brotli"].into_iter().enumerate() {
            let count = file[key].as_u64().unwrap();
            let limit = cap[index].as_integer().unwrap() as u64;
            if count > limit {
                failures.push(format!(
                    "{} {name} {key}: {count} exceeds {limit}",
                    site.display()
                ));
            }
        }
    }
    assert_eq!(
        selected,
        limits.len(),
        "{} publishes each ratcheted document",
        site.display()
    );
}

fn seeded_document_differs(
    seed: &Path,
    control: &Path,
    site: &Path,
    limits: &toml::Table,
    launch: Option<(&str, &toml::Value)>,
) {
    let receipt = control.with_extension("json");
    let publication: serde_json::Value =
        serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    fs::copy(receipt, seed.with_extension("json")).unwrap();
    for row in publication["files"].as_array().unwrap() {
        let name = row["file"].as_str().unwrap();
        let file = seed.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut bytes = fs::read(control.join(name)).unwrap();
        if name == DETAIL_DOCUMENT {
            bytes.push(b' ');
        }
        fs::write(file, bytes).unwrap();
    }
    let mut differences = Vec::new();
    compare_publication(
        seed,
        site,
        |file| limits.contains_key(file),
        launch,
        &mut differences,
    );
    assert_eq!(
        differences,
        [site.join(DETAIL_DOCUMENT).display().to_string()]
    );
}

/// The resources a document's launch script starts, none when it has no launch script.
fn launch_starts(document: &Path) -> Option<Vec<usize>> {
    let html = fs::read_to_string(document).unwrap();
    let script = html.split_once("<script data-exact-route-requests>")?.1;
    let script = script.split_once("</script>").unwrap().0;
    let calls = script.split_once("try{for(const send of [").unwrap().1;
    let calls = calls.split_once("])send?.();").unwrap().0;
    let starts = calls.split("start(").skip(1);
    Some(
        starts
            .map(|s| s.split_once(',').unwrap().0.parse().unwrap())
            .collect(),
    )
}

/// Each condition the document's admission no longer asks for, as one fixture that only its
/// lifting admits (LLP 1162.000 D4): the document sends the row the page asks at launch.
#[test]
fn each_lifted_admission_condition_sends_its_row_from_the_document() {
    let source = include_str!("route-requests/app.contract");
    let replace = |pairs: &[(&str, &str)]| {
        let mut source = source.to_owned();
        for (from, to) in pairs {
            assert_eq!(source.matches(from).count(), 1, "{from}");
            source = source.replace(from, to);
        }
        source
    };
    let cases = [(
        "a plan with a mutation",
        replace(&[
            ("source secret()", "source save(id: string) as shape Reply\n  url \"https://requests.example/api/item/{id}\"\n  method \"PATCH\"\n  body json\nsource secret()"),
            ("  state count = 0\n", "  mutation saved as shape Reply refreshes first\n  state count = 0\n"),
            ("    count = count + 1\n", "    count = count + 1\n    send saved = save(id)\n"),
        ]),
        DETAIL_DOCUMENT,
        &[0, 1][..],
    ), (
        "a route rendered by the client",
        replace(&[("    detail \"/items/:id\" render=request\n", "    detail \"/items/:id\"\n")]),
        DETAIL_DOCUMENT,
        &[0, 1],
    ), (
        "a route with no path parameter in a plan with no query",
        replace(&[
            ("searchParam(route, \"q\")", "\"\""),
            ("/items/7?q=blue", "/items/7"),
            ("source secret()", "source secret(id: string)"),
            ("/api/secret\"", "/api/secret/{id}\""),
            ("secret() when", "secret(route.params.id) when"),
        ]),
        "protected/index.html",
        &[3],
    ), (
        "a row with no argument",
        source.to_owned(),
        "protected/index.html",
        &[3],
    )];
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("fixture");
    fs::create_dir(&app).unwrap();
    fs::write(
        app.join("app.json"),
        include_str!("route-requests/app.json"),
    )
    .unwrap();
    let mut failures = Vec::new();
    for (case, source, document, expected) in cases {
        fs::write(app.join("app.contract"), source).unwrap();
        for development in [false, true] {
            let out = temp.path().join(format!("{case}-{development}"));
            let result = build(&Build {
                app: app.clone(),
                out: out.clone(),
                development,
                fragment: None,
            });
            assert_eq!(result.exit_code, 0, "{case}: {:?}", result.findings);
            let starts = launch_starts(&out.join(document));
            if starts.as_deref() != Some(expected) {
                failures.push(format!("{case} ({development}): {starts:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Notes' launch script carries only what its rows use: no route reading where no row reads
/// the route, no argument comparison where no row has an argument, and no gate the route
/// decides (a path parameter of the document's route is never empty there).
#[test]
fn notes_documents_carry_only_what_their_rows_use() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("notes");
    fs::create_dir(&app).unwrap();
    for file in ["app.contract", "app.forma", "app.json"] {
        fs::copy(Path::new("../apps/notes").join(file), app.join(file)).unwrap();
    }
    let mut failures = Vec::new();
    for development in [false, true] {
        let out = temp.path().join(format!("{development}"));
        let result = build(&Build {
            app: app.clone(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let script = |document: &str| {
            let html = fs::read_to_string(out.join(document)).unwrap();
            let script = html
                .split_once("<script data-exact-route-requests>")
                .unwrap()
                .1;
            script.split_once("</script>").unwrap().0.to_owned()
        };
        let (list, note) = (script("index.html"), script(DETAIL_DOCUMENT));
        let calls = |script: &str| {
            let calls = script.split_once("try{for(const send of [").unwrap().1;
            calls.split_once("])send?.();").unwrap().0.to_owned()
        };
        let compares = "JSON.stringify(request[requestArgs])";
        for (holds, what) in [
            (calls(&list) == "start(0,0,[]),", "`/` sends allNotes alone"),
            (
                calls(&note) == "start(0,0,[]),start(1,1,[routeTop()[4][0]]),",
                "`/notes/:id` sends both rows ungated",
            ),
            (!list.contains("routeTop"), "`/` reads no route"),
            (note.contains("routeTop"), "`/notes/:id` reads its route"),
            (!list.contains(compares), "`/` compares no arguments"),
            (note.contains(compares), "`/notes/:id` compares arguments"),
        ] {
            if !holds {
                failures.push(format!("{what} ({development})"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Each published document that calls `urlEncode` defines it once across its inline scripts: an
/// activation that imports it from the launch script uses the launch script's definition. Every
/// app and contract fixture under `apps/` and `web/tests` is published in release and development.
#[test]
fn every_published_document_defines_its_encoder_once() {
    fn contracts(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() && path.file_name().unwrap() != ".exact" {
                contracts(&path, out);
            } else if path.extension().is_some_and(|e| e == "contract") {
                out.push(path);
            }
        }
    }
    fn documents(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                documents(&path, out);
            } else if path.extension().is_some_and(|e| e == "html") {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut offered = Vec::new();
    contracts(&root.join("apps"), &mut offered);
    contracts(&root.join("web/tests"), &mut offered);
    let temp = tempfile::tempdir().unwrap();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(16));
    let chunks = offered.chunks(offered.len().div_ceil(threads));
    let results = std::thread::scope(|scope| {
        let workers = chunks.enumerate().map(|(index, chunk)| {
            let temp = temp.path().join(index.to_string());
            scope.spawn(move || {
                let (mut accepted, mut checked, mut calling, mut failures) = (0, 0, 0, Vec::new());
                for (number, contract) in chunk.iter().enumerate() {
                    let dir = contract.parent().unwrap();
                    let own = contract.file_name().unwrap() == "app.contract"
                        && dir.join("app.json").is_file();
                    let app = if own {
                        dir.to_owned()
                    } else {
                        let app = temp.join(format!("app{number}"));
                        fs::create_dir_all(&app).unwrap();
                        fs::copy(contract, app.join("app.contract")).unwrap();
                        let json = dir.join("app.json");
                        let json = fs::read_to_string(json)
                            .unwrap_or_else(|_| include_str!("route-requests/app.json").into());
                        fs::write(app.join("app.json"), json).unwrap();
                        app
                    };
                    let name = contract.strip_prefix(root).unwrap().display().to_string();
                    for development in [false, true] {
                        let out = temp.join(format!("site{number}-{development}"));
                        let result = build(&Build {
                            app: app.clone(),
                            out: out.clone(),
                            development,
                            fragment: None,
                        });
                        if result.exit_code != 0 {
                            continue;
                        }
                        accepted += 1;
                        let mut pages = Vec::new();
                        documents(&out, &mut pages);
                        for page in pages {
                            checked += 1;
                            let html = fs::read_to_string(&page).unwrap();
                            let scripts = html.split("<script").skip(1).filter_map(|tag| {
                                let (attributes, body) = tag.split_once('>')?;
                                let inline =
                                    !attributes.contains("src=") && !attributes.contains("type=");
                                inline.then(|| body.split_once("</script>").map_or(body, |b| b.0))
                            });
                            let (mut calls, mut defines) = (false, 0);
                            for body in scripts {
                                calls |= body.contains("urlEncode(");
                                defines += body.matches("const urlEncode=").count();
                            }
                            if calls {
                                calling += 1;
                                if defines != 1 {
                                    let at = page.strip_prefix(&out).unwrap().display();
                                    let mode = if development {
                                        "development"
                                    } else {
                                        "release"
                                    };
                                    failures.push(format!("{name} {mode} {at}: {defines}"));
                                }
                            }
                        }
                        fs::remove_dir_all(&out).unwrap();
                    }
                }
                (accepted, checked, calling, failures)
            })
        });
        workers
            .collect::<Vec<_>>()
            .into_iter()
            .map(|w| w.join().unwrap())
            .collect::<Vec<_>>()
    });
    let (mut accepted, mut checked, mut calling, mut failures) = (0, 0, 0, Vec::new());
    for (a, c, k, f) in results {
        (accepted, checked, calling) = (accepted + a, checked + c, calling + k);
        failures.extend(f);
    }
    eprintln!(
        "encoder: {} contracts offered, {accepted} publications accepted, {checked} documents, \
         {calling} call urlEncode",
        offered.len()
    );
    assert!(
        accepted >= 300,
        "only {accepted} publications were accepted"
    );
    assert!(calling >= 100, "only {calling} documents call urlEncode");
    assert!(
        failures.is_empty(),
        "documents that call urlEncode and define it other than once:\n{}",
        failures.join("\n")
    );
}

/// A gate decided false at a document's route selects neither a launch script nor the deferred
/// startup boundary there (LLP 1162.000 D4): at `/other` the route binds no `id`, so `loaded`,
/// asked only where `route.params.id` is nonempty, cannot ask.
#[test]
fn a_gate_false_at_the_document_selects_no_deferred_start() {
    let source = include_str!("../../apps/web-fixture/delivery-turn/startup/app.contract");
    let gate = "inventory() when atCatalogue else";
    let built = "tab catalogue \"/\" render=build:";
    assert_eq!(source.matches(gate).count(), 1);
    assert_eq!(source.matches(built).count(), 1);
    let source = source
        .replace(gate, "inventory() when route.params.id != \"\" else")
        .replace(built, "tab catalogue \"/\" render=client:");
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    fs::create_dir(&app).unwrap();
    let json = include_str!("../../apps/web-fixture/delivery-turn/startup/app.json");
    fs::write(app.join("app.json"), json).unwrap();
    fs::write(app.join("app.contract"), source).unwrap();
    for development in [false, true] {
        let out = temp.path().join(format!("site-{development}"));
        let result = build(&Build {
            app: app.clone(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{development}: {:?}", result.findings);
        let other = fs::read_to_string(out.join("other/index.html")).unwrap();
        let launch = other.contains("<script data-exact-route-requests>");
        let deferred = other.contains("function startupBoundary(activate)");
        assert_eq!(
            (launch, deferred),
            (false, false),
            "development {development}: /other's launch script and deferred start"
        );
    }
}
