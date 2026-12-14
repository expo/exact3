use super::{build, fs, hourly, root, Options, Product, Result, Simulator};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

#[allow(dead_code)]
#[path = "../carrier/server.rs"]
mod http;

fn invocation_name() -> String {
    let stamp = SystemTime::UNIX_EPOCH
        .elapsed()
        .expect("read the fixture creation time");
    format!(
        "navigation-late-scroll-{}-{}",
        std::process::id(),
        stamp.as_nanos()
    )
}

#[derive(Debug)]
struct Directory(PathBuf);

impl Directory {
    fn create(path: PathBuf) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("remove navigation fixture {}: {error}", self.0.display());
            }
        }
    }
}

fn product_path(app: &str, development: bool) -> PathBuf {
    let flavour = if development {
        "development"
    } else {
        "release"
    };
    build::product_directory(&format!("simulator-{app}-{flavour}"))
}

fn build_fixture(app: &str, source: &Directory, development: bool) -> Result<(Directory, Product)> {
    let out = Directory::create(product_path(app, development))
        .map_err(|error| format!("stage product {app}: {error}"))?;
    let product = build::build_app_from(
        Options {
            simulator: true,
            development,
            reference: false,
        },
        app,
        &source.0.join("app.contract"),
    )?;
    Ok((out, product))
}

fn stage_source(app: &str, server_origin: &str) -> Result<Directory> {
    stage_http_fixture(app, include_str!("late_scroll.contract"), server_origin)
}

fn stage_http_fixture(app: &str, template: &str, server_origin: &str) -> Result<Directory> {
    let origin = "http://127.0.0.1:1";
    assert_eq!(template.matches(origin).count(), 1);
    stage_fixture(app, &template.replace(origin, server_origin))
}

#[test]
#[ignore = "holds an authored reply until the empty first revision is presented on UIKit"]
fn an_empty_first_navigation_publication_fails_the_first_frame_check() -> Result<()> {
    hourly::catalogue(true)?;
    let mut server = http::Server::new();
    let app = invocation_name();
    let path = stage_http_fixture(
        &app,
        include_str!("empty_first_scroll.contract"),
        &server.origin,
    )?;
    let mut device = Simulator::named(&app)?;
    for development in [true, false] {
        let (_out, product) = build_fixture(&app, &path, development)?;
        device.install(&product)?;
        let documents = device.documents(&product)?;
        let checkpoint = documents.join("empty-route-presented");
        let _ = fs::remove_file(&checkpoint);
        let _ = fs::remove_file(documents.join("navigation.json"));
        let pid = device.start(
            &product,
            &[
                "--navigation-suite",
                "--late-navigation-scroll",
                "yes",
                "--empty-navigation-scroll",
                "yes",
            ],
        )?;
        let deadline = Instant::now() + Duration::from_secs(12);
        while !checkpoint.is_file() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            checkpoint.is_file(),
            "the app did not present the empty route"
        );
        let mut socket = server.accept("/opening");
        http::Server::answer(&mut socket, 200, br#"{"label":"Loading document"}"#);
        let row = device.tree_in(&documents, "navigation.json", pid);
        device.stop(pid)?;
        let row = row?;
        eprintln!("empty first revision, development={development}: {row}");
        assert_eq!(
            row["firstFrame"],
            json!({
                "revision": 1, "containsLoadingLabel": false, "loadingVisible": false, "routeChildren": 0
            })
        );
        assert!(
            row["geometry"][0]["populatedRevision"]
                .as_u64()
                .is_some_and(|r| r > 1),
            "{row}"
        );
        assert_eq!(row["comparisons"], 3, "{row}");
        assert_eq!(
            row["failures"],
            json!(["stage 0 first presented revision shows the loading label in its route"]),
            "{row}"
        );
    }
    assert_eq!(server.received.len(), 2);
    device.delete()
}

fn stage_fixture(app: &str, contract: &str) -> Result<Directory> {
    let source = Directory::create(root().join("target").join(app))
        .map_err(|error| format!("stage fixture {app}: {error}"))?;
    fs::copy(
        root().join("apps/apple-navigation/app.json"),
        source.0.join("app.json"),
    )
    .map_err(|e| e.to_string())?;
    fs::write(source.0.join("app.contract"), contract).map_err(|e| e.to_string())?;
    Ok(source)
}

#[test]
#[ignore = "observes the first presented frame of a reselected tab on UIKit"]
fn a_retained_tab_follows_its_current_scroller_on_reselection() -> Result<()> {
    hourly::catalogue(true)?;
    let app = invocation_name();
    let path = stage_fixture(&app, include_str!("retained_scroll.contract"))?;
    let mut device = Simulator::named(&app)?;
    for development in [true, false] {
        let (_out, product) = build_fixture(&app, &path, development)?;
        device.install(&product)?;
        let seeds: &[&str] = if development {
            &["control", "retained-scroll-reselection"]
        } else {
            &["release"]
        };
        for &seed in seeds {
            let documents = device.documents(&product)?;
            let _ = fs::remove_file(documents.join("navigation.json"));
            let pid = device.start(
                &product,
                &[
                    "--navigation-suite",
                    "--retained-navigation-scroll",
                    "yes",
                    "--applier-seed",
                    seed,
                ],
            )?;
            let row = device.tree_in(&documents, "navigation.json", pid);
            device.stop(pid)?;
            let row = row?;
            eprintln!("{seed}: {row}");
            let expected = if seed == "retained-scroll-reselection" {
                json!(["stage 7 reselected tab's first frame follows the current scroller"])
            } else {
                json!([])
            };
            assert_eq!(row["failures"], expected, "{row}");
            assert_eq!(row["comparisons"], 16, "{row}");
            assert_eq!(row["geometry"].as_array().map(Vec::len), Some(4), "{row}");
        }
    }
    device.delete()
}

#[test]
fn late_scroll_sources_keep_each_invocations_http_origin() -> Result<()> {
    let a = http::Server::new();
    let b = http::Server::new();
    let first_name = invocation_name();
    let first = stage_source(&first_name, &a.origin)?;
    let second = stage_source(&invocation_name(), &b.origin)?;
    assert_ne!(
        first.0, second.0,
        "simulator invocations share a fixture source"
    );
    let duplicate = stage_source(&first_name, &b.origin).unwrap_err();
    assert!(duplicate.to_string().starts_with("stage fixture"));
    for (source, server) in [(first, a), (second, b)] {
        let contents =
            fs::read_to_string(source.0.join("app.contract")).map_err(|e| e.to_string())?;
        assert!(contents.contains(&server.origin));
        let path = source.0.clone();
        drop(source);
        assert!(!path.exists());
    }
    Ok(())
}

#[test]
fn a_refused_fixture_build_releases_both_owned_directories() -> Result<()> {
    let app = invocation_name();
    let source = stage_fixture(&app, "not a Contract program")?;
    let path = source.0.clone();
    let error = build_fixture(&app, &source, true).unwrap_err();
    assert!(
        error.to_string().contains("app compilation refused"),
        "{error}"
    );
    assert!(!product_path(&app, true).exists());
    drop(source);
    assert!(!path.exists());
    Ok(())
}

#[test]
#[ignore = "reads late and retired scroll views on an owned simulator"]
fn navigation_follows_a_scroller_only_while_it_is_mounted() -> Result<()> {
    hourly::catalogue(true)?;
    let app = invocation_name();
    let mut server = http::Server::new();
    let path = stage_source(&app, &server.origin)?;
    let product = |development| build_fixture(&app, &path, development);
    let products = [
        (
            product(true)?,
            &[
                "control",
                "chrome-scroll",
                "chrome-zero-scroll",
                "late-scroll-covered-first-frame",
                "late-scroll-eager-tab",
            ][..],
        ),
        (product(false)?, &["release"][..]),
    ];
    let mut device = Simulator::named(&app)?;
    let result = (|| -> Result<()> {
        let mut findings = Vec::new();
        for ((_out, product), seeds) in products {
            device.install(&product)?;
            for &seed in seeds {
                let requests = server.received.len();
                let row = read(&mut device, &product, &mut server, seed)?;
                let requests = server.received.len() - requests;
                eprintln!("{seed}: {requests} HTTP requests, {row}");
                let failures = row["failures"].as_array().ok_or("missing scroll checks")?;
                let first_frame = &row["firstFrame"];
                let covered = seed == "late-scroll-covered-first-frame";
                let eager_tab = seed == "late-scroll-eager-tab";
                let completed = row["comparisons"] == 35
                    && first_frame["revision"] == 1
                    && first_frame["containsLoadingLabel"] == true
                    && first_frame["loadingVisible"] == !covered
                    && row["geometry"][0]["inactiveEntries"]
                        .as_array()
                        .is_some_and(|entries| entries.len() == 1 && entries[0]["node"] == 0)
                    && row["geometry"][0]["controllers"] == if eager_tab { 2 } else { 1 }
                    && row["geometry"]
                        .as_array()
                        .is_some_and(|rows| rows.len() == 10)
                    && requests == 4
                    && !server.contacted();
                let expected: &[&str] = match seed {
                    "chrome-scroll" => &[
                        "stage 1 follows mounted document scroller",
                        "stage 2 scrolling collapses the large title",
                        "stage 6 follows mounted document scroller",
                        "stage 9 follows mounted document scroller",
                    ],
                    "chrome-zero-scroll" => {
                        &["stage 0 an absent scroll target ignores a view at node zero"]
                    }
                    "late-scroll-covered-first-frame" => {
                        &["stage 0 first presented revision shows the loading label in its route"]
                    }
                    "late-scroll-eager-tab" => &["stage 0 unvisited tab has no page controller"],
                    _ => &[],
                };
                let accepted = failures.len() == expected.len()
                    && failures.iter().zip(expected).all(|(failure, prefix)| {
                        failure
                            .as_str()
                            .is_some_and(|message| message.starts_with(prefix))
                    });
                if !completed || !accepted {
                    findings.push(format!("{seed}: {row}"));
                }
            }
        }
        if findings.is_empty() {
            Ok(())
        } else {
            Err(findings.join("\n").into())
        }
    })();
    let deleted = device.delete();
    result?;
    deleted
}

fn read(
    device: &mut Simulator,
    product: &Product,
    server: &mut http::Server,
    seed: &str,
) -> Result<Value> {
    let documents = device.documents(product)?;
    let result = documents.join("navigation.json");
    let checkpoints = [
        (0, "/page/home/0"),
        (3, "/page/home/1"),
        (5, "/page/detail/1"),
        (8, "/page/other/1"),
    ];
    let _ = fs::remove_file(&result);
    for (stage, _) in checkpoints {
        let _ = fs::remove_file(documents.join(format!("late-scroll-{stage}")));
    }
    let pid = device.start(
        product,
        &[
            "--navigation-suite",
            "--late-navigation-scroll",
            "yes",
            "--applier-seed",
            seed,
        ],
    )?;
    let mut reload = None;
    for (stage, path) in checkpoints {
        let ready = documents.join(format!("late-scroll-{stage}"));
        let deadline = Instant::now() + Duration::from_secs(12);
        while !ready.is_file() && !result.is_file() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !ready.is_file() {
            break;
        }
        let mut socket = server.accept(path);
        if stage == 3 {
            reload = Some(socket);
        } else {
            http::Server::answer(&mut socket, 200, br#"{"label":"Document ready"}"#);
            if stage == 5 {
                http::Server::aborted(&mut reload.take().expect("the reload was in flight"));
            }
        }
    }
    let row = device.tree_in(&documents, "navigation.json", pid);
    device.stop(pid)?;
    row
}

#[test]
fn an_impossible_literal_navigation_scroll_is_a_build_diagnostic() {
    let source = include_str!("late_scroll.contract");
    let closed = source.replace(
        r#"id="body""#,
        r#"id=(generation == 0 ? "body" : "results")"#,
    );
    let name = r#"navigationScroll="body""#;
    let missing = r#"navigationScroll="missing""#;
    assert_ne!(source, closed);
    assert_eq!(source.matches(name).count(), 1);
    for route in [source, &closed] {
        contract::compile(route).unwrap();
        let error = contract::compile(&route.replace(name, missing)).unwrap_err();
        assert_eq!(error.id, "lower-route-scroll");
        assert!(error.message.contains(missing), "{error}");
    }
    contract::compile(&closed.replace(name, r#"navigationScroll="results""#)).unwrap();
    let open = closed.replace(r#""results""#, "e.name");
    contract::compile(&open.replace(name, missing)).unwrap();
}
