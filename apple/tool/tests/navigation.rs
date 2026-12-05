//! Route input, native navigation chrome and safe-area viewport selection.
#[path = "hourly/mod.rs"]
mod hourly;
use exact_apple_tool::{
    build::{self, Options, Product},
    root,
    simulator::Simulator,
    Result,
};
use std::fs;
#[test]
fn navigation_fixture_selects_native_links_chrome_and_viewport() {
    let p = contract::compile_path(&root().join("apps/apple-navigation/app.contract")).unwrap();
    assert!(exact_apple_tool::selection::navigation_chrome(&p));
}
#[test]
fn held_dialog_press_fixture_selects_dialog_commands() {
    let held = contract::compile_path(&root().join("apple/tool/tests/alerts/held_press.contract"))
        .unwrap();
    assert!(exact_apple_tool::plan_uses::dialog_commands_required(&held));
}

#[test]
#[ignore = "holds and releases a real UIKit press in development and release"]
fn held_dialog_press_uses_the_pressed_node() -> Result<()> {
    hourly::catalogue(true)?;
    let mut scene = serde_json::to_value(exact_scene::Revision::default()).unwrap();
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../scene/tables/scene.json")).unwrap();
    for table in schema["tables"].as_array().unwrap() {
        if table["feature"] == "native" || table["rows"] == "typography" {
            scene[table["rows"].as_str().unwrap()] = serde_json::json!([]);
        }
    }
    let scene = scene.to_string();
    let source = root().join("apple/tool/tests/alerts/held_press.contract");
    let products = [("development", true), ("release", false)]
        .into_iter()
        .map(|(profile, development)| {
            build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "apple-alerts",
                &source,
            )
            .map(|product| (profile, product))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut device =
        Simulator::named_for_automation(&format!("held-press-{}", std::process::id()))?;
    let result = (|| -> Result<_> {
        let mut failures = Vec::new();
        for (profile, product) in products {
            device.install(&product)?;
            let documents = device.documents(&product)?;
            let report = documents.join("held-press.json");
            for (leg, counts, location, dialog_open, runs) in [
                ("control", "Counts 1|1|0|0|0", "/", true, &[][..]),
                ("retired", "Counts 2|0|0|1|0", "/", true, &[false, true]),
                ("reused-node", "Counts 2|0|0|1|0", "/", true, &[false, true]),
                (
                    "retired-batch",
                    "Counts 2|0|0|1|0",
                    "/",
                    true,
                    &[false, false, false, false, false, false, false, false, true],
                ),
                ("ordinary-action", "Counts 1|0|0|0|1", "/", false, &[]),
                ("held-action", "Counts 1|0|0|0|1", "/", false, &[]),
                ("ordinary-link", "Counts 1|0|0|0|0", "/detail", true, &[]),
                ("held-link", "Counts 1|0|0|0|0", "/detail", true, &[]),
            ] {
                let runs = serde_json::json!(runs);
                match fs::remove_file(&report) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(format!(
                            "{profile} {leg}: remove the previous held-press report: {error}"
                        )
                        .into());
                    }
                }
                let pid = device.start(
                    &product,
                    &[
                        "--alerts-suite",
                        "--held-press",
                        leg,
                        "--held-press-scene",
                        &scene,
                    ],
                )?;
                let row = device.tree_in(&documents, "held-press.json", pid);
                device.stop(pid)?;
                let row = row?;
                eprintln!("{profile} {leg}: {row}");
                if row["pid"] != pid
                    || row["error"] != ""
                    || row["counts"] != counts
                    || row["runs"] != runs
                    || row["location"] != format!("Location {location}")
                    || row["dialogOpen"] != dialog_open
                {
                    failures.push(format!(
                        "{profile} {leg}: {row}; expected PID {pid}, {counts}, {runs}, Location {location}, dialog open {dialog_open}"
                    ));
                }
            }
        }
        Ok(failures)
    })();
    let deleted = device.delete();
    let failures = result?;
    deleted?;
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
#[ignore = "compares native navigation and viewport on an owned simulator"]
fn navigation_and_viewport_match_independent_uikit_controllers() -> Result<()> {
    hourly::catalogue(true)?;
    let product = build::build_app(
        Options {
            simulator: true,
            development: true,
            reference: false,
        },
        "apple-navigation",
    )?;
    let mut device = Simulator::named(&format!("native-navigation-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        let mut findings = Vec::new();
        device.install(&product)?;
        let release = build::build_app(
            Options {
                simulator: true,
                development: false,
                reference: false,
            },
            "apple-navigation",
        )?;
        // The reset runs as two sequences: one uncovers the window with no bar and then
        // restores the bar, the other does both in one turn. The seed that drops the origin
        // write is held on the first only: the direct reset makes no such write, so the seed
        // changes nothing there, and a direct reset that comes to write one is a finding.
        for (reset, seed, refusal) in [
            ("uncover", "control", ""),
            ("uncover", "href-lost", "href route URL"),
            ("uncover", "chrome-bar", "bar presence"),
            ("uncover", "chrome-scroll", "authored navigationScroll"),
            ("uncover", "chrome-large", "large title preference"),
            ("uncover", "viewport-cover", "viewport frame"),
            (
                "uncover",
                "viewport-never-insets",
                "automatic inset of 116 points",
            ),
            (
                "uncover",
                "viewport-loses-scroll-origin",
                "uncovered scroll returns to automatic insets at its origin",
            ),
            ("direct", "control", ""),
            ("uncover", "release", ""),
            ("direct", "release", ""),
        ] {
            let product = if seed == "release" {
                device.install(&release)?;
                &release
            } else {
                &product
            };
            let row = read_navigation(
                &mut device,
                product,
                &["--applier-seed", seed, "--navigation-reset", reset],
            )?;
            let f = row["failures"].as_array().ok_or("missing failures")?;
            if refusal.is_empty() {
                eprintln!("{reset} {seed}: {}", row["geometry"]);
                // Each of six stages also holds the two outlet comparisons.
                let counts = if reset == "direct" { (69, 8) } else { (70, 9) };
                if !f.is_empty()
                    || row["comparisons"] != counts.0
                    || row["geometryComparisons"] != counts.1
                {
                    findings.push(format!("{reset} {seed}: {row}"));
                }
                let writes = row["geometry"].as_array().and_then(|rows| {
                    rows.iter()
                        .rev()
                        .find_map(|row| row["originWrites"].as_u64())
                });
                if reset == "direct" && seed == "control" && writes != Some(0) {
                    findings.push(format!(
                        "the direct reset writes a scroll origin; hold its seed there: {row}"
                    ));
                }
            } else if !f.iter().any(|entry| {
                entry
                    .as_str()
                    .is_some_and(|message| message.contains(refusal))
            }) {
                findings.push(format!("{reset} {seed}: expected {refusal}: {row}"));
            }
            eprintln!(
                "{reset} {seed}: {} comparisons; {} refusals",
                row["comparisons"],
                f.len()
            );
        }
        // The covered stage with no bar is held to the independent controller's page. A
        // fixture whose header is given a height, none (what a header's cover kept from the
        // stage before leaves) or one point, is refused there by both of its lines.
        let fixture = fs::read_to_string(root().join("apps/apple-navigation/app.contract"))
            .map_err(|error| error.to_string())?;
        for height in [0, 1] {
            let seeded = fixture.replacen("header ", &format!("header height={height} "), 1);
            assert_ne!(seeded, fixture, "the fixture's first header takes a height");
            let source = root().join(format!("target/navigation-header-height-{height}"));
            fs::create_dir_all(&source).map_err(|error| error.to_string())?;
            fs::copy(
                root().join("apps/apple-navigation/app.json"),
                source.join("app.json"),
            )
            .map_err(|error| error.to_string())?;
            let path = source.join("app.contract");
            fs::write(&path, seeded).map_err(|error| error.to_string())?;
            let seeded = build::build_app_from(
                Options {
                    simulator: true,
                    development: true,
                    reference: false,
                },
                "apple-navigation",
                &path,
            )?;
            device.install(&seeded)?;
            let row = read_navigation(&mut device, &seeded, &["--applier-seed", "control"])?;
            let f = row["failures"].as_array().ok_or("missing failures")?;
            eprintln!("header height {height}: {f:?}");
            let wanted = [
                "stage 3 page header frame ",
                "stage 3 scroll content origin ",
            ];
            let refused = |line: &&str| {
                f.iter()
                    .any(|entry| entry.as_str().is_some_and(|m| m.starts_with(*line)))
            };
            if f.len() != 2 || !wanted.iter().all(refused) {
                findings.push(format!(
                    "header height {height}: expected {wanted:?}: {row}"
                ));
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

fn read_navigation(
    device: &mut Simulator,
    product: &Product,
    arguments: &[&str],
) -> Result<serde_json::Value> {
    let path = device.documents(product)?.join("navigation.json");
    let _ = fs::remove_file(path);
    let pid = device.start(product, &[&["--navigation-suite"], arguments].concat())?;
    let row = device.tree(product, "navigation.json", pid);
    device.stop(pid)?;
    row
}

#[test]
#[ignore = "awaited on UIKit: cover with a native bar budgets its top inset once"]
fn cover_with_native_bar_awaits_single_safe_area_inset() -> Result<()> {
    hourly::catalogue(true)?;
    let mut device = Simulator::named(&format!("navigation-inset-limit-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        const AWAITED: &str = "cover with a native bar budgets its top inset once";
        for development in [true, false] {
            let product = build::build_app(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "apple-navigation",
            )?;
            device.install(&product)?;
            let row = read_navigation(&mut device, &product, &["--scroll-inset-limit", "yes"])?;
            assert_eq!(row["comparisons"], 3, "{row}");
            assert_eq!(row["failures"], serde_json::json!([]), "{row}");
            let sequence = row["geometry"].as_array().ok_or("missing inset sequence")?;
            let [plain, padded] = sequence.as_slice() else {
                return Err(format!("wanted before and after authored padding: {row}").into());
            };
            for state in sequence {
                assert_eq!(state["cover"], true, "{state}");
                assert_eq!(state["barVisible"], true, "{state}");
                assert_eq!(state["automatic"], true, "{state}");
                assert_eq!(state["scrollSafeArea"], 168, "{state}");
            }
            let value = |state: &serde_json::Value, field: &str| {
                state[field]
                    .as_f64()
                    .unwrap_or_else(|| panic!("missing {field}: {state}"))
            };
            let authored = value(padded, "reportedInset");
            let native = value(plain, "nativeInset");
            let added = value(padded, "presentedMarker") - value(plain, "presentedMarker");
            assert!(
                added.abs() > 0.5,
                "{AWAITED} now holds; remove the awaited check entry: {row}"
            );
            assert_eq!(value(padded, "nativeInset"), native, "{row}");
            assert_eq!(
                value(padded, "marker") - value(plain, "marker"),
                authored,
                "{row}"
            );
            assert!(native > 0.0 && added == authored && authored > 0.0, "{row}");
            eprintln!(
                "awaited {AWAITED}: development={development}; UIKit={native}pt, author={authored}pt, marker moved {added}pt"
            );
        }
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[path = "navigation/inset_work.rs"]
mod inset_work;

#[path = "navigation/late_scroll.rs"]
mod late_scroll;

#[test]
#[ignore = "compares tab stacks and resource content on an owned simulator"]
fn selected_tab_content_matches_independent_uikit_stacks() -> Result<()> {
    hourly::catalogue(true)?;
    let product = build::build_app(
        Options {
            simulator: true,
            development: true,
            reference: false,
        },
        "apple-tabs",
    )?;
    let mut device = Simulator::named(&format!("tabs-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        device.install(&product)?;
        let mut failures = vec![];
        for seed in [
            "control",
            "appends-unbound-tab",
            "blank-tab-top",
            "resets-tab-stack",
            "shrinks-to-outlet",
            "covers-tab-content",
            "paints-over-tab-content",
        ] {
            let _ = fs::remove_file(device.documents(&product)?.join("tabs.json"));
            let pid = device.start(&product, &["--tabs-suite", "--applier-seed", seed])?;
            let row = device.tree(&product, "tabs.json", pid);
            device.screenshot(&format!("tabs-{seed}.png"))?;
            device.stop(pid)?;
            let row = row?;
            fs::write(
                root().join(format!("target/skelios/evidence/tabs-{seed}.json")),
                serde_json::to_vec_pretty(&row).unwrap(),
            )
            .unwrap();
            let refused = row["failures"].as_array().ok_or("missing failures")?;
            eprintln!(
                "{seed}: {} comparisons; {} refusals: {refused:?}",
                row["comparisons"],
                refused.len()
            );
            if (seed == "control") != refused.is_empty() {
                failures.push(format!("{seed}: {row}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[test]
fn routed_tabs_fixture_has_independent_stacks_and_a_resource() {
    let p = contract::compile_path(&root().join("apps/apple-tabs/app.contract")).unwrap();
    assert_eq!(p.routes.iter().filter(|r| r.tab).count(), 3);
    assert_eq!(p.resources.len(), 1);
}

#[path = "../../../session/ios/tests/support/shard_list.rs"]
mod shard_list;

#[test]
fn ignored_navigation_shards_cover_the_harness() {
    shard_list::assert_ignored_shards(
        &root(),
        "cargo test -p exact-apple-tool --test navigation",
        &[],
    );
}
