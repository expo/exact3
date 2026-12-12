//! Route input, native navigation chrome and safe-area viewport selection.
#[path = "hourly/mod.rs"]
mod hourly;
#[path = "navigation/modal_sheet_bounds.rs"]
mod modal_sheet_bounds;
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
    assert!(exact_core_plan::dialog_commands_required(&held));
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

#[test]
#[ignore = "measures automatic scroll insets and authored padding on UIKit"]
fn automatic_route_insets_only_lay_out_readers() -> Result<()> {
    hourly::catalogue(true)?;
    let product = build::build_app(
        Options {
            simulator: true,
            development: true,
            reference: false,
        },
        "apple-navigation",
    )?;
    let mut device = Simulator::named(&format!("navigation-insets-{}", std::process::id()))?;
    let result = device
        .install(&product)
        .and_then(|_| read_navigation(&mut device, &product, &["--automatic-route-insets", "yes"]));
    device.delete()?;
    let row = result?;
    assert_eq!(row["failures"], serde_json::json!([]), "{row}");
    let sequence = row["geometry"].as_array().ok_or("missing inset sequence")?;
    let [initial, route, window, padded, changed] = sequence.as_slice() else {
        return Err(format!("expected five inset readings: {row}").into());
    };
    for state in sequence {
        assert_eq!(state["automatic"], true);
        assert_eq!(state["cover"], true);
    }
    let value = |state: &serde_json::Value, key: &str| state[key].as_f64().unwrap();
    assert!(value(initial, "native") > 0.);
    assert_eq!(value(route, "native") - value(initial, "native"), 11.);
    assert_eq!(value(window, "reported") - value(route, "reported"), 13.);
    for state in [route, window] {
        for key in ["layouts", "revision", "marker", "ordered"] {
            assert_eq!(state[key], initial[key], "{key}: {row}");
        }
    }
    assert_eq!(value(changed, "reported") - value(padded, "reported"), 17.);
    assert_eq!(value(changed, "marker") - value(padded, "marker"), 17.);
    assert!(value(changed, "layouts") > value(padded, "layouts"));
    Ok(())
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

/// Edits to `ModalPresent.swift` that bring back a fault, with the failure the probe gives.
const MODAL_PRESENT_SEEDS: &[(&str, &str, &str, &str)] = &[
    (
        // A modal is recorded as presented whether or not UIKit took it.
        "commits-declined",
        "  if canPresentModal(from: host), modal.presentingViewController == nil {\n",
        "  if !canPresentModal(from: host) { return true }\n  if modal.presentingViewController == nil {\n",
        "windowless: the answer true disagreed with what UIKit presented",
    ),
    (
        "no-sheet-transition",
        "performPlatformTransition { host.present(modal, animated: true) }",
        "host.present(modal, animated: false)",
        "the sheet appeared without a UIKit transition",
    ),
    (
        // A modal UIKit could not present waits for the next snapshot, however long.
        "never-retries",
        "completion: { _ in DispatchQueue.main.async { retry() } })",
        "completion: { _ in _ = retry })",
        "a modal waiting on a dismissal was never retried",
    ),
];

/// Edits to `ModalPresent.swift` that bring back a fault in the chain a session drives, with
/// the failure `ModalChainProbe.swift` gives.
const MODAL_CHAIN_SEEDS: &[(&str, &str, &str, &str)] = &[
    (
        // A group is recorded whether or not UIKit took it.
        "chain-records-declined",
        "        guard let host, presentModal(nav, from: host, retry: retry) else {\n",
        "        if let host { _ = presentModal(nav, from: host, retry: retry) }\n        guard host != nil else {\n",
        "a group UIKit did not present was recorded",
    ),
    (
        // A group presented out of order stays, so the group before it never presents.
        "chain-no-reconcile",
        "      navigation[shown[kept]]?.presentingViewController?.dismiss(animated: false)\n",
        "      _ = shown\n",
        "the chain [B] did not become [A, B]",
    ),
    (
        "no-sheet-dismissal",
        "performPlatformTransition { presenter.dismiss(animated: true) }",
        "presenter.dismiss(animated: false)",
        "the sheet disappeared without a UIKit transition",
    ),
    (
        // A retired group is asked to dismiss itself while it presents a kept one: UIKit
        // dismisses the kept one, and the retired group stays on screen.
        "chain-retire-dismisses-presented",
        "        nav.presentingViewController?.dismiss(animated: false)\n",
        "        if nav.presentingViewController != nil {\n          nav.dismiss(animated: false)\n        }\n",
        "the chain [A, B] did not become [B]",
    ),
    (
        // A group that was never recorded is not seen as waiting, so a window entry or a
        // retry presents nothing.
        "chain-unrecorded-not-waiting",
        "    shown(above: presenter) != desired\n",
        "    desired.contains { navigation[$0] != nil } && shown(above: presenter) != desired\n",
        "a group waiting for a window was not presented once its presenter entered one",
    ),
];

/// The failures `probe` (a Swift file beside this one, writing `<record>.json`) gives, built
/// with `ModalPresent.swift` after `edit` and run on `device`.
fn modal_present_failures(
    device: &mut Simulator,
    dir: &std::path::Path,
    (probe, record): (&str, &str),
    tag: &str,
    edit: Option<(&str, &str)>,
) -> Result<Vec<String>> {
    let mut helper = fs::read_to_string(root().join("apple/swift/ModalPresent.swift"))
        .map_err(|e| e.to_string())?;
    if let Some((anchor, replacement)) = edit {
        assert_eq!(
            helper.matches(anchor).count(),
            1,
            "{tag}: anchor {anchor:?}"
        );
        helper = helper.replace(anchor, replacement);
    }
    let helper_path = dir.join(format!("ModalPresent-{tag}.swift"));
    fs::write(&helper_path, helper).map_err(|e| e.to_string())?;
    let bundle = dir.join(format!("ModalProbe-{tag}.app"));
    fs::create_dir_all(&bundle).map_err(|e| e.to_string())?;
    let id = format!("org.exact.modal-probe.{tag}");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>ModalProbe</string>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleName</key><string>ModalProbe</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>MinimumOSVersion</key><string>17.0</string><key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
<key>UILaunchScreen</key><dict/>
<key>UIApplicationSceneManifest</key><dict>
  <key>UIApplicationSupportsMultipleScenes</key><false/>
  <key>UISceneConfigurations</key><dict>
    <key>UIWindowSceneSessionRoleApplication</key><array><dict>
      <key>UISceneConfigurationName</key><string>Exact</string>
      <key>UISceneClassName</key><string>UIWindowScene</string>
      <key>UISceneDelegateClassName</key><string>Probe.SceneDelegate</string>
    </dict></array>
  </dict>
</dict>
</dict></plist>"#
    );
    fs::write(bundle.join("Info.plist"), plist).map_err(|e| e.to_string())?;
    let executable = bundle.join("ModalProbe");
    let sdk = exact_apple_tool::sdk_tool(
        "xcrun",
        &exact_apple_tool::strings(&["--sdk", "iphonesimulator", "--show-sdk-path"]),
    )?;
    let mut args = exact_apple_tool::strings(&[
        "swiftc",
        "-sdk",
        &sdk,
        "-target",
        "arm64-apple-ios17.0-simulator",
        "-swift-version",
        "6",
        "-warnings-as-errors",
        "-module-name",
        "Probe",
    ]);
    args.extend([
        helper_path.display().to_string(),
        root()
            .join(format!("apple/tool/tests/navigation/{probe}.swift"))
            .display()
            .to_string(),
        "-o".into(),
        executable.display().to_string(),
    ]);
    exact_apple_tool::run_swift(&args, dir)?;
    exact_apple_tool::run(
        "/usr/bin/codesign",
        &exact_apple_tool::strings(&["--force", "--sign", "-", &bundle.display().to_string()]),
    )?;
    let product = build::Product {
        bundle,
        executable,
        identifier: id,
        executable_bytes: 0,
        bundle_bytes: 0,
        ledger: Default::default(),
    };
    device.install(&product)?;
    let record = format!("{record}.json");
    let _ = fs::remove_file(device.documents(&product)?.join(&record));
    let pid = device.start(&product, &[])?;
    let record = device.tree(&product, &record, pid);
    device.stop(pid)?;
    let failures = record?["failures"]
        .as_array()
        .ok_or("missing failures")?
        .iter()
        .map(|f| f.as_str().unwrap_or_default().to_string())
        .collect();
    Ok(failures)
}

/// Runs `probe` unedited, which must pass, then once with each seed, which must fail with
/// its message, on a Simulator of its own.
fn modal_probe_refuses_seeds(
    (probe, record): (&str, &str),
    seeds: &[(&str, &str, &str, &str)],
) -> Result<()> {
    let dir = root()
        .join("target")
        .join(record)
        .join(format!("{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut device = Simulator::named(&format!("{record}-probe-{}", std::process::id()))?;
    let outcome = (|| -> Result<()> {
        let failures = modal_present_failures(&mut device, &dir, (probe, record), "control", None)?;
        assert!(failures.is_empty(), "{probe}: {failures:?}");
        for (tag, anchor, replacement, message) in seeds {
            let edit = Some((*anchor, *replacement));
            let failures = modal_present_failures(&mut device, &dir, (probe, record), tag, edit)?;
            assert!(
                failures.iter().any(|f| f.starts_with(message)),
                "seed {tag} was not refused by {message:?}: {failures:?}"
            );
            eprintln!("seed {tag}: refused: {message}");
        }
        Ok(())
    })();
    let deleted = device.delete();
    let _ = fs::remove_dir_all(&dir);
    outcome?;
    deleted
}

#[test]
#[ignore = "presents and dismisses UIKit modals in a probe app on its own simulator"]
fn a_modal_waits_for_a_ready_presenter_and_is_presented_when_it_clears() -> Result<()> {
    modal_probe_refuses_seeds(("ModalPresentProbe", "modal-present"), MODAL_PRESENT_SEEDS)
}

#[test]
#[ignore = "presents, reorders and dismisses UIKit modal groups in a probe app on its own simulator"]
fn a_modal_chain_records_only_presented_groups_reorders_and_presents_on_window_entry() -> Result<()>
{
    modal_probe_refuses_seeds(("ModalChainProbe", "modal-chain"), MODAL_CHAIN_SEEDS)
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

#[test]
#[ignore = "drives a UIKit switch and slider in an owned simulator"]
fn native_form_controls_dispatch_typed_values() -> Result<()> {
    hourly::catalogue(true)?;
    let source = root().join("target/navigation-controls");
    fs::create_dir_all(&source).map_err(|e| e.to_string())?;
    fs::copy(
        root().join("apps/apple-navigation/app.json"),
        source.join("app.json"),
    )
    .map_err(|e| e.to_string())?;
    let path = source.join("app.contract");
    fs::write(&path, include_str!("navigation/form_controls.contract"))
        .map_err(|e| e.to_string())?;
    let product = build::build_app_from(
        Options {
            simulator: true,
            development: true,
            reference: false,
        },
        "navigation-controls",
        &path,
    )?;
    let mut device = Simulator::named(&format!("navigation-controls-{}", std::process::id()))?;
    let result = device
        .install(&product)
        .and_then(|_| read_navigation(&mut device, &product, &["--form-controls", "yes"]));
    device.delete()?;
    let row = result?;
    assert_eq!(row["failures"], serde_json::json!([]), "{row}");
    Ok(())
}
