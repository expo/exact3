use super::*;
use exact_engine_interim::Interim;

const PLAIN: &str = include_str!("../fixtures/scroll_only.contract");
const NAVIGATION: &str = include_str!("../fixtures/scroll_navigation.contract");

fn list_source(seek: bool) -> String {
    let command = if seek {
        "    scrollIntoView(\"feed\", 80)\n"
    } else {
        ""
    };
    format!(
        r#"component App
  state count = 0
  action go
    count = count + 1
{command}  view
    column
      button "Go" press=go testId="go"
      list id="feed" testId="scroller" virtualized=true width=180 height=80 estimated-item-height=20
        for i in range(81) key=i
          text `${{i}}` height=20 testId=(i == 80 ? "last" : "")
"#
    )
}

fn window_symbol(name: &str) -> bool {
    name.contains("exact_runner::instance::Tree>::update_collection")
        || (name.contains("exact_runner::instance::collection::")
            && [
                "::realize_window",
                "::release_other_pins",
                "::feedback_walk",
                "::release_pins",
                "::begin_into_view",
                "::prepare_feedback",
            ]
            .iter()
            .any(|method| name.contains(method)))
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn build_products(
    root: &Path,
    target: &Path,
    names: &[&str],
) -> std::collections::BTreeMap<String, PathBuf> {
    let mut build = cargo_at(root, target, false);
    build.args([
        "build",
        "--locked",
        "-p",
        "exact-engine-interim",
        "--release",
        "--config",
        "profile.release.lto=\"fat\"",
        "--config",
        "profile.release.opt-level=\"z\"",
        "--config",
        "profile.release.strip=false",
    ]);
    for package in ["exact-kernel", "exact-runner"] {
        build.args([
            "--config",
            &format!("profile.release.package.{package}.opt-level=3"),
        ]);
    }
    for name in names {
        build.args(["--example", name]);
    }
    tools::artifacts(&mut build)
}

fn check_window(rows: &[(u64, String)], selected: bool) -> Result<usize, String> {
    let feedback: Vec<_> = rows
        .iter()
        .filter(|(bytes, name)| *bytes != 0 && name.ends_with("::collection_feedback_turn"))
        .collect();
    let lookup = rows.iter().find(|(bytes, name)| {
        *bytes != 0
            && name.ends_with("exact_runner::instance::collection::traversal::find_collection")
    });
    let window: Vec<_> = rows
        .iter()
        .filter(|(bytes, name)| *bytes != 0 && window_symbol(name))
        .collect();
    if window.is_empty() == selected
        || feedback.len() != usize::from(selected)
        || (!selected && lookup.is_some())
    {
        return Err(format!(
            "lists selected = {selected}, feedback body {feedback:?}, collection lookup {lookup:?}, window symbols {window:?}"
        ));
    }
    Ok(window.len())
}

fn run_scroll_plan(binary: &Path, plan: &Path) -> Result<(), String> {
    let result = Command::new(binary).arg(plan).output().unwrap();
    if result.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&result.stderr).into_owned())
    }
}

#[test]
#[ignore = "links matched optimized scroll and list products"]
fn collection_window_links_only_with_lists() {
    let products = [
        (
            "core-host",
            include_str!("../../../../apps/hello/app.contract"),
            false,
            false,
        ),
        ("scroll-only", PLAIN, true, false),
        ("scroll-navigation", NAVIGATION, true, false),
        ("scroll-list-no-seek", &list_source(false), true, true),
        ("scroll-list-seek", &list_source(true), true, true),
        ("scroll-any-plan", NAVIGATION, true, true),
    ];
    let root = root();
    let target = scratch_parent(&root).join("link-window");
    let binaries = build_products(&root, &target, &products.map(|(name, ..)| name));
    let output = tempfile::tempdir().unwrap();
    let mut failures = Vec::new();
    for (name, source, inputs, selected) in products {
        let plan = contract::compile(source).unwrap().encode();
        let links = Interim::required_links(&plan).unwrap();
        assert_eq!(Interim::required_inputs(&plan).unwrap(), inputs, "{name}");
        assert_eq!(
            links.router.is_some(),
            matches!(name, "scroll-navigation" | "scroll-any-plan"),
            "{name}"
        );
        assert_eq!(
            links.lists.is_some(),
            name.starts_with("scroll-list-"),
            "{name}"
        );
        if let Some(lists) = links.lists {
            assert_eq!(lists.has_seek(), name == "scroll-list-seek", "{name}");
        }
        let delivered = output.path().join(format!("{name}.plan"));
        std::fs::write(&delivered, plan).unwrap();
        let binary = &binaries[name];
        if let Err(error) = run_scroll_plan(binary, &delivered) {
            failures.push(format!("{name}: {error}"));
        }
        if name == "scroll-list-seek" {
            if let Err(error) = run_scroll_plan(&binaries["scroll-any-plan"], &delivered) {
                failures.push(format!("scroll-any-plan with a list: {error}"));
            }
        }
        let stripped = stripped_bytes(binary, &output.path().join(name));
        let rows = named_text(binary);
        let collection: u64 = rows
            .iter()
            .filter(|(_, name)| name.contains("exact_runner::instance::collection::"))
            .map(|(bytes, _)| bytes)
            .sum();
        println!("{name}: {stripped} B stripped, {collection} B collection symbols");
        match check_window(&rows, selected) {
            Ok(count) => println!("{name}: {count} window symbols"),
            Err(error) => failures.push(format!("{name}: {error}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "restores a direct feedback call in an optimized control product"]
fn collection_window_link_check_refuses_direct_feedback() {
    let root = root();
    let seed = archive_main(&root, "HEAD");
    for path in [
        "runner/src/instance.rs",
        "runner/src/instance/collection/traversal.rs",
        "runner/src/runner.rs",
        "runner/src/runner/collection.rs",
        "runner/src/runner/links.rs",
        "runner/src/runner/reorder.rs",
        "runner/src/runner/reorder_group.rs",
        "engine/interim/examples/scroll-only.rs",
        "engine/interim/examples/support/scroll.rs",
    ] {
        std::fs::copy(root.join(path), seed.path().join(path)).unwrap();
    }
    let source_path = seed.path().join("runner/src/runner/collection.rs");
    let mut source = std::fs::read_to_string(&source_path).unwrap();
    for (indirect, direct) in [
        (
            "transact(self, lists, feedback, fill, result)",
            "{ let _ = transact; self.collection_feedback_turn(lists, feedback, fill, result) }",
        ),
        (
            "(lists.feedback)(&mut tree, &mut update, feedback, fill)",
            "tree.update_collection(&mut update, feedback, fill)",
        ),
    ] {
        assert_eq!(
            source.matches(indirect).count(),
            1,
            "{indirect} call anchor"
        );
        source = source.replacen(indirect, direct, 1);
    }
    std::fs::write(source_path, source).unwrap();
    let controls = [("scroll-only", PLAIN), ("scroll-navigation", NAVIGATION)];
    let binaries = build_products(
        seed.path(),
        &seed.path().join("target"),
        &controls.map(|(name, _)| name),
    );
    for (name, plan) in controls {
        let delivered = seed.path().join(format!("{name}.plan"));
        std::fs::write(&delivered, contract::compile(plan).unwrap().encode()).unwrap();
        let binary = &binaries[name];
        run_scroll_plan(binary, &delivered).expect("the direct-call seed still scrolls");
        let error =
            check_window(&named_text(binary), false).expect_err("the direct calls link windows");
        for symbol in [
            "::collection_feedback_turn",
            "::traversal::find_collection",
            "::release_other_pins",
            "::realize_window_with_row",
        ] {
            assert!(error.contains(symbol), "{name}: {error}");
        }
        println!("{name}: {error}");
    }
}

#[test]
#[ignore = "restores a direct collection lookup in an optimized product with no list"]
fn collection_lookup_link_check_refuses_a_direct_lookup_in_the_deferred_wake() {
    let root = root();
    let seed = archive_main(&root, "HEAD");
    for path in ["runner/src/instance/turn.rs", "runner/src/runner/lists.rs"] {
        std::fs::copy(root.join(path), seed.path().join(path)).unwrap();
    }
    let path = "runner/src/runner/collection.rs";
    let source = std::fs::read_to_string(root.join(path)).unwrap();
    // The deferred wake's turn record, which every product's settlement reaches, looking
    // its list up again by the tree's own lookup instead of the selected one.
    let selected = r#".record_mounted_collection_in_turn(turn, view);
                    }
                    self.tree
                        .as_mut()
                        .expect("booted")
                        .wake_collection_edge(view)?;
                    #[cfg(test)]
                    crate::instance::RefusalFault::check(&self.refusal_fault, "deferred_edge")?;"#;
    let direct = selected.replacen(".record_mounted_collection_", ".record_collection_", 1);
    assert_eq!(source.matches(&selected).count(), 1, "deferred wake anchor");
    std::fs::write(
        seed.path().join(path),
        source.replacen(&selected, &direct, 1),
    )
    .unwrap();
    let binaries = build_products(seed.path(), &seed.path().join("target"), &["core-host"]);
    let delivered = seed.path().join("core-host.plan");
    let hello = include_str!("../../../../apps/hello/app.contract");
    std::fs::write(&delivered, contract::compile(hello).unwrap().encode()).unwrap();
    let binary = &binaries["core-host"];
    run_scroll_plan(binary, &delivered).expect("the direct-lookup seed still opens hello");
    let error = check_window(&named_text(binary), false).expect_err("a direct lookup links it");
    assert!(error.contains("::traversal::find_collection"), "{error}");
    println!("core-host: {error}");
}
