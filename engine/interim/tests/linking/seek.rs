use super::*;

fn check_seek_driver(symbols: &str, selected: bool) -> Result<(), String> {
    let driver: Vec<_> = symbols
        .lines()
        .filter(|line| {
            [
                "::drive_seek",
                "::apply_seek_phases",
                "::apply_into_views",
                "::update_into_views",
                "::settle_into_view_phase",
                "::created_views",
                "::SeekHost>::",
                "instance::Tree>::scroll_into_view",
                "instance::Tree>::into_view_json",
                "into_view::IntoView>::from_command",
                "into_view::IntoView>::queue_command",
                "RawVec<exact_runner::instance::collection::into_view::IntoView>>::grow_one",
                "::begin_request",
                "::inner_target",
                "::continue_document_commit",
            ]
            .iter()
            .any(|name| line.contains(name))
        })
        .collect();
    let entries = driver
        .iter()
        .filter(|line| line.trim_end().ends_with("::drive_seek"))
        .count();
    if (selected && entries == 1) || (!selected && driver.is_empty()) {
        Ok(())
    } else {
        Err(format!(
            "expected selected = {selected}, found {entries} entries: {driver:?}"
        ))
    }
}

#[test]
fn the_seek_link_check_refuses_an_unselected_body_and_missing_or_duplicate_entries() {
    let entry = "1000 t exact_runner::runner::into_view::drive_seek";
    let closure = "1001 t exact_runner::runner::into_view::drive_seek::{closure#0}";
    assert!(check_seek_driver(closure, false).is_err());
    let adapter = "1002 t <exact_runner::runner::Runner<D> as exact_runner::runner::into_view::SeekHost>::publish";
    assert!(check_seek_driver(adapter, false).is_err());
    let parser = "1003 t <exact_runner::instance::collection::into_view::IntoView>::from_command::{closure#0}";
    assert!(check_seek_driver(parser, false).is_err());
    assert!(check_seek_driver(closure, true).is_err());
    assert!(check_seek_driver(&format!("{entry}\n{entry}"), true).is_err());
    assert_eq!(
        check_seek_driver(&format!("{entry}\n{closure}"), true),
        Ok(())
    );
    assert_eq!(check_seek_driver("", false), Ok(()));
}

#[test]
#[ignore = "links matched optimized list products"]
fn list_products_link_the_seek_driver_only_by_use() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let mut build = cargo_at(&root, &scratch_parent(&root), false);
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
    let fixtures = [("list-without-seek", false), ("list-with-seek", true)];
    build.args(["--example", "core-host"]);
    for (name, _) in fixtures {
        build.args(["--example", name]);
    }
    let binaries = tools::artifacts(&mut build);
    let output = tempfile::tempdir().unwrap();
    let mut failures = Vec::new();
    let hello = &binaries["core-host"];
    match check_seek_driver(&demangled_symbols(hello), false) {
        Ok(()) => println!("core-host: 0 seek symbols"),
        Err(error) => failures.push(format!("core-host: {error}")),
    }
    for (name, selected) in fixtures {
        let command = if selected {
            "    scrollIntoView(\"feed\", 80)\n"
        } else {
            ""
        };
        let source = format!(
            r#"component App
  state count = 0
  action go
    count = count + 1
{command}  view
    column
      button "Go" press=go testId="go"
      list id="feed" virtualized=true width=180 height=80 estimated-item-height=20
        for i in range(81) key=i
          text `${{i}}` height=20 testId=(i == 80 ? "last" : "")
"#
        );
        let plan = contract::compile(&source).unwrap().encode();
        let links = exact_engine_interim::Interim::required_links(&plan).unwrap();
        assert_eq!(links.lists.unwrap().has_seek(), selected, "{name} registry");
        let delivered = output.path().join(format!("{name}.plan"));
        std::fs::write(&delivered, plan).unwrap();
        let binary = &binaries[name];
        let result = Command::new(binary).arg(&delivered).output().unwrap();
        if !result.status.success() {
            failures.push(format!(
                "{name}: {}",
                String::from_utf8_lossy(&result.stderr)
            ));
        }
        let bytes = stripped_bytes(binary, &output.path().join(name));
        println!("{name}: {bytes} stripped bytes");
        match check_seek_driver(&demangled_symbols(binary), selected) {
            Ok(()) if selected => println!("{name}: 1 seek entry"),
            Ok(()) => println!("{name}: 0 seek symbols"),
            Err(error) => failures.push(format!("{name}: {error}")),
        }
        if selected {
            let fixed = &binaries["list-without-seek"];
            let result = Command::new(fixed).arg(&delivered).output().unwrap();
            let error = String::from_utf8_lossy(&result.stderr);
            let reason = "missing links: seek; supply these capability links";
            if result.status.success() || !error.contains(reason) {
                failures.push(format!(
                    "replacement plan: expected {reason}, found {error}"
                ));
            } else {
                println!("replacement plan refused at load: {reason}");
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "restores a direct cleanup phase in an optimized list product without seek"]
fn seek_link_check_refuses_a_direct_cleanup_phase() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let seed = archive_main(&root, "HEAD");
    for path in [
        "runner/src/runner/reorder.rs",
        "runner/src/runner/reorder_group.rs",
    ] {
        std::fs::copy(root.join(path), seed.path().join(path)).unwrap();
    }
    // Both of the lists entry's commits, as a direct call each: with one caller the
    // continuation is inlined into it and names no symbol of its own.
    for path in ["runner/src/runner/apply.rs", "runner/src/runner/lists.rs"] {
        let source = std::fs::read_to_string(root.join(path)).unwrap();
        let (staged, direct) = (
            "self.stage_cleanup(stage, &cleanup)",
            "{ let _ = stage; self.kernel.continue_document_commit(&cleanup) }",
        );
        assert_eq!(
            source.matches(staged).count(),
            1,
            "{path} cleanup phase anchor"
        );
        std::fs::write(seed.path().join(path), source.replacen(staged, direct, 1)).unwrap();
    }
    let mut build = cargo_at(seed.path(), &seed.path().join("target"), false);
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
        "--example",
        "list-without-seek",
    ]);
    for package in ["exact-kernel", "exact-runner"] {
        build.args([
            "--config",
            &format!("profile.release.package.{package}.opt-level=3"),
        ]);
    }
    let binary = &tools::artifacts(&mut build)["list-without-seek"];
    let source = r#"component App
  state count = 0
  action go
    count = count + 1
  view
    column
      button "Go" press=go testId="go"
      list id="feed" virtualized=true width=180 height=80 estimated-item-height=20
        for i in range(81) key=i
          text `${i}` height=20 testId=(i == 80 ? "last" : "")
"#;
    let delivered = seed.path().join("list.plan");
    std::fs::write(&delivered, contract::compile(source).unwrap().encode()).unwrap();
    let result = Command::new(binary).arg(&delivered).output().unwrap();
    assert!(
        result.status.success(),
        "the direct-phase seed still runs a list: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let error = check_seek_driver(&demangled_symbols(binary), false)
        .expect_err("a direct cleanup phase links the kernel's continuation");
    assert!(error.contains("::continue_document_commit"), "{error}");
    println!("list-without-seek: {error}");
}
