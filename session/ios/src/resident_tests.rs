use super::*;
use exact_apple_tool::build;

#[path = "app_calls_tests.rs"]
mod app_calls;
mod borrowed_simulator;
#[path = "caltrain_tests.rs"]
mod caltrain;

pub(super) fn stage_app(source: &Path, destination: PathBuf) -> PathBuf {
    exact_session::copy_app(source, &destination).unwrap();
    destination
}

#[test]
fn unpresentable_app_source_plan_is_refused_before_build() {
    let scratch = caltrain::Scratch::new();
    let app = scratch.0.join("input");
    let out = scratch.0.join("output");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("app.json"),
        include_str!("../tests/call-fixture/app.json"),
    )
    .unwrap();
    let refusal = |style: &str| {
        fs::write(
            app.join("app.contract"),
            format!(
                "shape Label\n  title: string\n\ncomponent App\n  resource first = greet() as shape Label\n  view\n    column {style}\n      text first.title\n"
            ),
        )
        .unwrap();
        let error = Ios::launch("refuse-plan", &app, &out)
            .err()
            .expect("the plan is refused");
        assert!(!out.exists(), "refusal created the host output");
        error
    };
    let both = refusal(r#"font-family="monospace""#);
    assert!(
        both.contains("app.contract:7:5: UIKit cannot present font_family on plan node 0"),
        "{both}"
    );
    assert!(
        both.contains("app sources greet need a data carrier"),
        "{both}"
    );
    let without_style = refusal("");
    assert!(
        without_style.contains("app sources greet need a data carrier"),
        "{without_style}"
    );
}

#[test]
#[ignore = "refuses a seeded endpoint after leasing a real simulator"]
fn failed_launch_releases_device_and_lease() {
    if let Ok(id) = std::env::var("EXACT_TEST_BOOTED_SIMULATOR") {
        borrowed_simulator::borrowed_launch_refusal_and_release_preserve_foreign_apps(&id);
    }
    let name = format!("failed-{}", std::process::id());
    let root = std::env::temp_dir().join(format!("ex-ios-{name}"));
    let app = stage_app(
        &exact_apple_tool::root().join("apps/notes"),
        root.join("app"),
    );
    let socket = root.join("occupied.sock");
    fs::write(&socket, "occupied endpoint").unwrap();
    let launched = Ios::launch_on(
        &name,
        &app,
        &root,
        true,
        exact_session::CarrierStarts::default(),
        || socket.clone(),
    );
    let error = launched
        .map(drop)
        .expect_err("the occupied endpoint refuses after leasing");
    assert!(
        error.contains(&socket.display().to_string()) && error.contains("already exists"),
        "{error}"
    );
    assert!(exact_apple_tool::simulator::leases(&root)
        .unwrap()
        .is_empty());
    assert!(!exact_session_host::lease::Registry::machine()
        .unwrap()
        .list()
        .unwrap()
        .iter()
        .any(|lease| lease.holder.session == name));
    fs::remove_dir_all(root).unwrap();
}

#[derive(Clone, Copy, Debug)]
enum Seed {
    None,
    Notes,
    Design,
    Identity,
}

fn launch(seed: Seed, id: &str, app: &Path, out: &Path) -> Result<Ios, String> {
    if matches!(seed, Seed::Design) && !app.join("app.forma").exists() {
        return Err("seed: a design file is required".into());
    }
    let notes = exact_apple_tool::root().join("apps/notes");
    let input = if matches!(seed, Seed::Notes) {
        &notes
    } else {
        app
    };
    let source = stage_app(
        input,
        out.join(format!("{id}-{}", contract::Manifest::read(app)?.id)),
    );
    if matches!(seed, Seed::Identity) {
        let manifest = source.join("app.json");
        let mut json = contract::Manifest::read(&source)?.json;
        json["app"]["id"] = serde_json::json!("com.exact.fixed");
        fs::write(manifest, json.to_string()).map_err(|e| e.to_string())?;
    }
    Ios::launch(id, &source, out)
}

fn acceptance(seed: Seed, outside: &Path, out: &Path, hello: bool) -> Vec<String> {
    let mut failures = Vec::new();
    let mut products = Vec::new();
    for (app, text) in [
        (exact_apple_tool::root().join("apps/hello"), "Hello world"),
        (outside.to_path_buf(), "Outside resident"),
        (exact_apple_tool::root().join("apps/notes"), "Groceries"),
    ] {
        if text == "Hello world" && !hello {
            continue;
        }
        // The same session suffix makes identity depend on the manifest alone.
        let id = format!("resident-{}", std::process::id());
        let started = Instant::now();
        match launch(seed, &id, &app, out) {
            Err(e) => failures.push(format!("{text}: {e}")),
            Ok(mut host) => {
                let result = host.send(Record::Open("/".into()));
                if !matches!(result.result, Ok(Answered::Opened(Ok(_)))) {
                    failures.push(format!("{text}: {result:?}"));
                }
                if text == "Groceries" {
                    if let Ok(Answered::Requests(work)) = host.send(Record::Requests).result {
                        for work in work {
                            let answer = host.send(Record::Reply {
                                capability: work.capability,
                                reply: exact_session_host::Completion::Response {
                                    status: 200,
                                    headers: vec![],
                                    body: fs::read(app.join("data/notes.json")).unwrap(),
                                },
                            });
                            assert!(matches!(
                                answer.result,
                                Ok(Answered::Replied(exact_session_host::Verdict::Accepted))
                            ));
                        }
                    }
                }
                if text == "Outside resident" {
                    let read = host.send(Record::Texts("outside".into())).result;
                    if !matches!(&read, Ok(Answered::Texts(t)) if t == &[text]) {
                        failures.push(format!("{text}: texts {read:?}"));
                    }
                }
                assert!(host.send(Record::Revisions).result.is_ok());
                let shown: Vec<_> = host
                    .presentation
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|row| row[2].as_array().unwrap())
                    .filter_map(Value::as_str)
                    .collect();
                if !shown.contains(&text) {
                    failures.push(format!("{text}: UIKit shows {shown:?}"));
                }
                let manifest = contract::Manifest::read(&app).unwrap();
                if !host
                    .product
                    .identifier
                    .contains(&format!(".{}.", manifest.id))
                {
                    failures.push(format!(
                        "identity: {} lacks {}",
                        host.product.identifier, manifest.id
                    ));
                }
                eprintln!(
                    "{seed:?} {text}: {shown:?}; {}; first Open {:.3}s",
                    host.product.identifier,
                    started.elapsed().as_secs_f64()
                );
                if !app.join("app.forma").exists() {
                    let before = host.at;
                    let refusal = host.send(Record::SetToken {
                        name: "ink".into(),
                        value: "#ffffff".into(),
                        range: None,
                    });
                    let message = format!("{:?}", refusal.result);
                    if !message.contains("set-token")
                        || !message.contains("app.forma")
                        || !message.contains("add")
                        || host.at != before
                    {
                        failures.push(format!("missing design: {refusal:?}"));
                    }
                    assert!(host.send(Record::Relaunch).result.is_ok());
                }
                let product: build::Product =
                    serde_json::from_slice(&fs::read(out.join(&id).join("product.json")).unwrap())
                        .unwrap();
                // Keep each bundle after the next launch reuses its output directory.
                let kept = out.join(format!("kept-{}.app", products.len()));
                checked(exact_apple_tool::run(
                    "cp",
                    &[
                        "-R".into(),
                        product.bundle.display().to_string(),
                        kept.display().to_string(),
                    ],
                ))
                .unwrap();
                products.push(build::Product {
                    bundle: kept,
                    ..product
                });
            }
        }
    }
    if products.len() > 1 {
        let device = Simulator::named(&format!("identities-{}", std::process::id())).unwrap();
        let mut containers = std::collections::BTreeSet::new();
        for product in &products {
            device.install(product).unwrap();
        }
        for product in &products {
            containers.insert(device.documents(product).unwrap());
        }
        if containers.len() != products.len() {
            failures.push("identity: apps overwrite one another".into());
        }
    }
    failures
}

#[test]
#[ignore = "creates and deletes dedicated iOS simulators"]
fn resident_apps_and_three_launcher_seeds() {
    resident_check(true);
}

#[test]
#[ignore = "creates and deletes dedicated iOS simulators"]
fn resident_routed_fixture_and_three_launcher_seeds() {
    resident_check(false);
}

fn resident_check(hello: bool) {
    let out = std::env::temp_dir().join(format!("resident-apps-{}", std::process::id()));
    fs::create_dir_all(&out).unwrap();
    let outside = out.join("outside");
    fs::create_dir(&outside).unwrap();
    for name in ["app.contract", "app.json"] {
        fs::copy(
            exact_apple_tool::root().join("apps/hello").join(name),
            outside.join(name),
        )
        .unwrap();
    }
    // With hello, the outside app is hello's plain source, built without navigation; without
    // it, the routed fixture.
    let contract = match hello {
        true => "component Hello\n  view\n    text \"Outside resident\" testId=\"outside\"\n",
        false => "routes nav\n  home \"/\"\n  notfound\n\ncomponent Hello\n  view\n    main navigationKey=`${top(nav).id}` width=\"100%\" height=\"100%\"\n      text \"Outside resident\" testId=\"outside\"\n",
    };
    fs::write(outside.join("app.contract"), contract).unwrap();
    let manifest = outside.join("app.json");
    fs::write(
        &manifest,
        fs::read_to_string(&manifest)
            .unwrap()
            .replace("com.exact.hello", "com.exact.outside"),
    )
    .unwrap();
    let control = acceptance(Seed::None, &outside, &out.join("control"), hello);
    assert!(control.is_empty(), "{}", control.join("\n"));
    for seed in [Seed::Notes, Seed::Design, Seed::Identity] {
        let dir = out.join(format!("{seed:?}"));
        fs::create_dir_all(&dir).unwrap();
        let failures = acceptance(seed, &outside, &dir, hello);
        assert!(!failures.is_empty(), "{seed:?} escaped acceptance");
        eprintln!("seed {seed:?} refused: {}", failures.join("; "));
    }
    fs::remove_dir_all(out).unwrap();
}

#[test]
fn resident_missing_design_names_the_operation_token_and_fix() {
    let source = exact_apple_tool::root().join("apps/hello/app.contract");
    let error = design::prepare(Path::new("unused"), &source, None, "ink", "#ffffff").unwrap_err();
    assert!(
        error.contains("set-token ink")
            && error.contains("app.forma")
            && error.contains("add app.forma"),
        "{error}"
    );
}

#[test]
#[ignore = "run through dead_holder_reopens_the_same_session"]
fn crash_holder_child() {
    let out =
        PathBuf::from(std::env::var_os("EXACT_IOS_CRASH_DIR").expect("run the parent crash check"));
    let id = std::env::var("EXACT_IOS_CRASH_SESSION").unwrap();
    let app = out.join("app");
    let disposable = std::env::var_os("EXACT_IOS_CRASH_TEST_DEVICE").is_some();
    let scratch = disposable.then(|| caltrain::Scratch::at(out.clone()));
    let mut host = if let Some(scratch) = &scratch {
        scratch.launch_from(&id, &app)
    } else {
        Ios::launch(&id, &app, &out)
    }
    .unwrap();
    assert!(host.send(Record::Open("/".into())).result.is_ok());
    let marker = host
        .device
        .as_ref()
        .unwrap()
        .documents(&host.product)
        .unwrap()
        .join("dead-holder-data");
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    fs::write(&marker, "previous holder").unwrap();
    let identity = exact_session_host::lease::process_identity(host.pid as u32)
        .unwrap()
        .unwrap();
    fs::write(
        out.join("ready.next"),
        serde_json::json!({"device":host.device_id(),
        "socket":host.socket.to_str().unwrap(),"marker":marker,"pid":host.pid,"process":identity})
        .to_string(),
    )
    .unwrap();
    fs::rename(out.join("ready.next"), out.join("ready.json")).unwrap();
    loop {
        std::thread::park();
    }
}

#[test]
#[ignore = "kills its own holder process and reclaims its real simulator"]
fn dead_holder_reopens_the_same_session() {
    crash_and_reopen(false);
}

#[test]
#[ignore = "kills a test holder and reaps its simulator by id through the machine pool"]
fn dead_test_holder_deletes_only_its_device() {
    crash_and_reopen(true);
}

fn crash_and_reopen(disposable: bool) {
    use std::{
        os::unix::fs::FileTypeExt,
        process::{Child, Command, Stdio},
    };
    struct ChildGuard {
        child: Child,
        socket: Option<PathBuf>,
    }
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if self.child.try_wait().unwrap().is_none() {
                let _ = self.child.kill();
            }
            let _ = self.child.wait();
            if let Some(path) = &self.socket {
                if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
                    let _ = fs::remove_file(path);
                }
            }
        }
    }
    let id = format!("crash-{}", std::process::id());
    let out = exact_apple_tool::root().join(format!(
        "target/reclaim-{}-{}",
        std::process::id(),
        exact_session_host::lease::now_ms()
    ));
    let app = stage_app(
        &exact_apple_tool::root().join("apps/hello"),
        out.join("app"),
    );
    let _keeper = (!disposable)
        .then(|| Ios::launch(&format!("keep-{}", std::process::id()), &app, &out).unwrap());
    let _scratch = disposable.then(|| caltrain::Scratch::at(out.clone()));
    let mut command = Command::new(std::env::current_exe().unwrap());
    if disposable {
        command.env("EXACT_IOS_CRASH_TEST_DEVICE", "1");
    }
    let child = command
        .args(["--ignored", "--exact", "resident_tests::crash_holder_child"])
        .env("EXACT_IOS_CRASH_DIR", &out)
        .env("EXACT_IOS_CRASH_SESSION", &id)
        .stdout(Stdio::null())
        .stderr(fs::File::create(out.join("child.log")).unwrap())
        .spawn()
        .unwrap();
    let mut child = ChildGuard {
        child,
        socket: None,
    };
    let until = Instant::now() + Duration::from_secs(180);
    let ready: Value = loop {
        if let Ok(bytes) = fs::read(out.join("ready.json")) {
            break serde_json::from_slice(&bytes).unwrap();
        }
        assert!(
            Instant::now() < until,
            "holder did not become ready; inspect child.log"
        );
        assert!(
            child.child.try_wait().unwrap().is_none(),
            "holder exited; inspect child.log"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let path = PathBuf::from(ready["socket"].as_str().unwrap());
    let owned = if disposable {
        path == out.join("host.sock")
    } else {
        path.to_string_lossy()
            .starts_with(&format!("/tmp/ex3-ios-{id}"))
    };
    assert!(owned);
    child.socket = Some(path);
    child.child.kill().unwrap();
    child.child.wait().unwrap();
    if disposable {
        assert_test_device_reaped(&id, &app, ready["device"].as_str().unwrap());
        return;
    }
    let mut next = Ios::launch(&id, &app, &out).unwrap();
    assert_ne!(&next.socket, child.socket.as_ref().unwrap());
    assert_eq!(next.device_id(), ready["device"].as_str());
    assert!(next.send(Record::Open("/".into())).result.is_ok());
    assert!(!Path::new(ready["marker"].as_str().unwrap()).exists());
    assert_ne!(
        exact_session_host::lease::process_identity(ready["pid"].as_u64().unwrap() as u32)
            .unwrap()
            .as_deref(),
        ready["process"].as_str()
    );
}

fn assert_test_device_reaped(id: &str, app: &Path, dead: &str) {
    let simctl = |args: &[&str]| {
        exact_apple_tool::run(
            "xcrun",
            &exact_apple_tool::strings(&[&["simctl"], args].concat()),
        )
        .unwrap()
    };
    let devices =
        || -> Value { serde_json::from_str(&simctl(&["list", "devices", "-j"])).unwrap() };
    let list = devices();
    let pin = exact_apple_tool::simulator::pin();
    let device = list["devices"][pin.runtime]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["udid"] == dead))
        .expect("the killed test held a simulator on the pinned runtime");
    assert_eq!(device["deviceTypeIdentifier"], pin.device_type);
    assert_eq!(device["state"], "Booted");
    let registry = exact_session_host::lease::Registry::machine().unwrap();
    assert!(
        registry.list().unwrap().iter().any(|lease| {
            lease.resource == format!("simulator:pool:{dead}")
                && lease.holder.session == id
                && !lease.alive
        }),
        "the killed test left a dead machine lease"
    );

    struct Foreign(String);
    impl Drop for Foreign {
        fn drop(&mut self) {
            let _ = exact_apple_tool::run(
                "xcrun",
                &exact_apple_tool::strings(&["simctl", "delete", &self.0]),
            );
        }
    }
    let foreign = Foreign(simctl(&[
        "create",
        device["name"].as_str().unwrap(),
        pin.device_type,
        pin.runtime,
    ]));
    let scratch = caltrain::Scratch::new();
    let mut next = scratch.launch_from(id, app).unwrap();
    let has = |list: &Value, id: &str| {
        list["devices"][pin.runtime]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["udid"] == id)
    };
    let list = devices();
    assert!(
        !has(&list, dead),
        "the next acquisition reaps the dead device"
    );
    assert!(
        has(&list, &foreign.0),
        "the outside device with the same name survives"
    );
    assert!(!registry
        .list()
        .unwrap()
        .iter()
        .any(|l| l.resource == format!("simulator:pool:{dead}")));
    let live = next.device_id().unwrap().to_string();
    assert!(matches!(
        next.send(Record::Close).result,
        Ok(Answered::Closed)
    ));
    assert!(!has(&devices(), &live), "close deletes the test device");
}

#[test]
fn typed_prepare_refuses_a_missing_captured_design() {
    let scratch = caltrain::Scratch::at(
        std::env::temp_dir().join(format!("ex-ios-typed-prepare-{}", std::process::id())),
    );
    let app = &scratch.0;
    let source = app.join("app.contract");
    let design = app.join("design/ink.forma");
    fs::create_dir_all(design.parent().unwrap()).unwrap();
    let before = "component App\n  view\n    column testId=\"sample\" row-gap=8\n      text \"First\" color=\"fixture.ink\"\n      text \"Second\"\n";
    fs::write(&source, before).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"app":{"id":"typed-prepare","name":"Typed prepare"},"forma":"design/ink.forma"}"#,
    )
    .unwrap();
    fs::write(
        &design,
        "forma fixture\n\ntheme\n  fixture.ink = #1d4ed8  scheme=fixed\n",
    )
    .unwrap();

    let record = Record::SetStyle {
        test_id: "sample".into(),
        property: "row-gap".into(),
        value: "16".into(),
    };
    let prepare = || edit::prepare_style(&source, &record, None, None, None);
    assert!(prepare().unwrap().after.contains("row-gap=16"));
    fs::remove_file(&design).unwrap();
    for directory in [false, true] {
        if directory {
            fs::create_dir(&design).unwrap();
        }
        let error = prepare().expect_err("captured input must refuse the edit");
        assert_eq!(error.id, "session.refused");
        assert!(
            error
                .message
                .contains("captured compiler input design/ink.forma"),
            "{error:?}"
        );
        assert!(
            error
                .message
                .contains("restore it or close and reopen the iOS host"),
            "{error:?}"
        );
        assert_eq!(fs::read_to_string(&source).unwrap(), before);
    }
}

#[test]
fn style_preparation_accepts_held_design_and_the_import_spelling_it_reads() {
    let scratch = caltrain::Scratch::at(
        std::env::temp_dir().join(format!("ex-ios-held-inputs-{}", std::process::id())),
    );
    let app = &scratch.0;
    let source = app.join("app.contract");
    let design = app.join("design.forma");
    let alias = app.join("alias.contract");
    let original = app.join("original.contract");
    let icon = app.join("assets/example.svg");
    fs::create_dir_all(icon.parent().unwrap()).unwrap();
    fs::write(&icon, r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="M0 0h10v10z"/></svg>"#).unwrap();
    fs::write(&original, "component Part\n  view\n    text \"Part\"\n").unwrap();
    std::os::unix::fs::symlink(&original, &alias).unwrap();
    fs::write(&source, "use Part from \"./alias.contract\"\ncomponent App\n  view\n    column testId=\"sample\"\n      Part()\n      text \"First\" color=\"fixture.ink\"\n").unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"app":{"id":"held-inputs","name":"Held inputs"},"forma":"design.forma"}"#,
    )
    .unwrap();
    let previous = "forma fixture\n\ntheme\n  fixture.ink = #1d4ed8  scheme=fixed\n";
    fs::write(
        &design,
        format!("{previous}\nicons\n  fixture.star = icon(svg \"example.svg\")\n"),
    )
    .unwrap();
    let plan = contract::compile_path(&source).unwrap().encode();
    fs::write(app.join("hello.plan"), plan).unwrap();
    let (held, publication, _) =
        design::prepare(app, &source, None, "fixture.ink", "#b91c1c").unwrap();
    assert!(publication.is_some());
    let without_icon = previous.replace("#1d4ed8", "#b91c1c");

    let captured = edit::CompilerInputs::read(app).unwrap();
    fs::remove_file(&alias).unwrap();
    fs::copy(&original, &alias).unwrap();
    let record = Record::SetStyle {
        test_id: "sample".into(),
        property: "row-gap".into(),
        value: "16".into(),
    };
    assert!(captured.check(app).is_ok());
    for (missing, held) in [
        (&design, held.as_str()),
        (&icon, without_icon.as_str()),
        (&original, held.as_str()),
    ] {
        let before = fs::read(missing).unwrap();
        fs::remove_file(missing).unwrap();
        assert!(
            captured.check(app).is_err(),
            "the launch census included {missing:?}"
        );
        let edit =
            edit::prepare_style(&source, &record, None, Some((&design, held)), None).unwrap();
        let overlays = contract::CompileOverlays::default().with_design_text(&design, held.into());
        exact_session::edit::mapped_with_design(&edit, &overlays).unwrap();
        assert!(edit.after.contains("row-gap=16"));
        fs::write(missing, before).unwrap();
    }
    fs::remove_file(&alias).unwrap();
    let error = edit::prepare_style(&source, &record, None, None, None).unwrap_err();
    assert!(
        error
            .message
            .contains("captured compiler input alias.contract:"),
        "{error:?}"
    );
    assert!(!error.message.contains(app.to_str().unwrap()), "{error:?}");
    fs::copy(&original, &alias).unwrap();
    fs::remove_file(app.join("app.json")).unwrap();
    let beside = source.with_extension("forma");
    let edit = edit::prepare_style(&source, &record, None, Some((&beside, &held)), None).unwrap();
    let overlays = contract::CompileOverlays::default().with_design_text(&beside, held);
    exact_session::edit::mapped_with_design(&edit, &overlays).unwrap();
}

#[test]
fn replacement_compile_refusal_leaves_no_output() {
    let scratch = caltrain::Scratch::at(
        std::env::temp_dir().join(format!("ex-ios-compile-replace-{}", std::process::id())),
    );
    let app = scratch.0.join("app");
    fs::create_dir_all(app.join("design")).unwrap();
    fs::write(
        app.join("app.contract"),
        "component App\n  view\n    text \"First\" testId=\"sample\" color=\"fixture.ink\"\n",
    )
    .unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"app":{"id":"typed-replace","name":"Typed replace"},"forma":"design/ink.forma"}"#,
    )
    .unwrap();
    fs::write(
        app.join("design/ink.forma"),
        "forma fixture\n\ntheme\n  fixture.ink = #1d4ed8  scheme=fixed\n",
    )
    .unwrap();
    let active_root = scratch.0.join("started");
    let active = Resident::launch("started", &active_root, &app).unwrap();
    let capture = active_root.join("source");
    let source = capture.join("app.contract");
    let design = capture.join("design/ink.forma");
    let replacement = scratch.0.join("replacement-edit-a");
    let published = fs::read(active_root.join("product.json")).unwrap();
    let prepared = edit::prepare_style(
        &source,
        &Record::SetStyle {
            test_id: "sample".into(),
            property: "opacity".into(),
            value: "0.5".into(),
        },
        None,
        None,
        None,
    )
    .unwrap();
    let candidate = || {
        edit::replace_publication(
            &active,
            "edit-a",
            &replacement,
            &source,
            Some(&prepared.after),
            None,
            None,
        )
    };
    let original = fs::read(&design).unwrap();
    fs::remove_file(&design).unwrap();
    let result = candidate().err().expect("missing design");
    assert!(!replacement.exists(), "a refused compile left its output");
    assert!(
        result.contains("captured compiler input design/ink.forma:"),
        "{result}"
    );
    assert!(
        result.contains("restore it or close and reopen the iOS host"),
        "{result}"
    );
    assert!(!result.contains(scratch.0.to_str().unwrap()), "{result}");
    assert_eq!(fs::read_to_string(&source).unwrap(), prepared.before);
    assert_eq!(
        fs::read(active_root.join("product.json")).unwrap(),
        published
    );
    assert!(matches!(
        fs::File::open(&active_root).unwrap().try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    fs::write(&design, original).unwrap();
    fs::remove_file(capture.join("app.json")).unwrap();
    let result = candidate().err().expect("missing manifest");
    assert!(!replacement.exists(), "a refused replay left its output");
    assert!(result.contains("app.json"), "{result}");
    assert_eq!(
        fs::read(active_root.join("product.json")).unwrap(),
        published
    );
}

#[test]
#[ignore = "seeds a real file reset failure on the simulator"]
fn seeded_failed_reset_leaves_the_live_app_and_journal() {
    let name = format!("reset-{}", std::process::id());
    let root = std::env::temp_dir().join(format!("ex-ios-{name}"));
    let app = stage_app(
        &exact_apple_tool::root().join("apps/notes"),
        root.join("app"),
    );
    let mut host = Ios::launch(&name, &app, &root).unwrap();
    assert!(matches!(
        host.send(Record::Open("/nowhere".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    let before = host.send(Record::Url);
    let pid = host.pid;
    let journal = host.journal.clone();
    let unchanged = |host: &mut Ios, refused: Answer, cause: &str| {
        assert!(
            matches!(&refused.result, Err(error) if error.message.contains(cause)),
            "{refused:?}"
        );
        assert_eq!(refused.at, before.at);
        assert_eq!(host.journal, journal);
        assert_eq!(host.pid, pid, "failed reset replaced the live process");
        assert_eq!(
            serde_json::to_value(host.send(Record::Url)).unwrap(),
            serde_json::to_value(&before).unwrap()
        );
    };
    let design = host.lease.with_file_name("source").join("app.forma");
    let saved = design.with_extension("saved");
    fs::rename(&design, &saved).unwrap();
    fs::create_dir(&design).unwrap();

    let refused = host.send(Record::Relaunch);
    fs::remove_dir(&design).unwrap();
    fs::rename(&saved, &design).unwrap();
    unchanged(&mut host, refused, "captured compiler input app.forma");

    let saved_socket = host.socket.with_extension("saved");
    fs::rename(&host.socket, &saved_socket).unwrap();
    fs::create_dir(&host.socket).unwrap();
    let refused = host.send(Record::Relaunch);
    fs::remove_dir(&host.socket).unwrap();
    fs::rename(saved_socket, &host.socket).unwrap();
    unchanged(&mut host, refused, "is a directory");

    assert!(host.send(Record::Relaunch).result.is_ok());
    assert!(host.journal.is_empty());
    assert!(host.send(Record::Open("/".into())).result.is_ok());
    host.send(Record::Close).result.unwrap();
    fs::remove_dir_all(root).unwrap();
}

fn check_listener_seed(
    name: &str,
    source: &str,
    seed: &str,
    expected: (&str, usize),
    check: impl Fn(&mut Ios) -> Result<(), &'static str>,
) {
    for rows in [8, 64] {
        let root =
            std::env::temp_dir().join(format!("ex-ios-{name}-{}-{rows}", std::process::id()));
        let app = root.join("app");
        fs::create_dir_all(&app).unwrap();
        let retained = (0..rows)
            .map(|row| format!("      text \"Retained {row}\"\n"))
            .collect::<String>();
        fs::write(app.join("app.contract"), format!("{source}{retained}")).unwrap();
        fs::write(
            app.join("app.json"),
            serde_json::json!({"name":"Input", "app":{"id":name,"name":"Input"}}).to_string(),
        )
        .unwrap();
        let mut host = Ios::launch(name, &app, &root).unwrap();
        for variant in ["count-style-replay", seed] {
            host.stop().unwrap();
            fs::remove_file(&host.socket).unwrap();
            host.start_with(variant).unwrap();
            let opened = host.send(Record::Open("/".into()));
            assert!(
                matches!(opened.result, Ok(Answered::Opened(Ok(_)))),
                "{opened:?}"
            );
            let before = host.journal.len();
            let records = host.edit_work.get("records").copied().unwrap_or_default();
            let started = Instant::now();
            let answer = check(&mut host);
            let elapsed = started.elapsed();
            let journaled = host.journal.len() - before;
            let published = host.at.presented - opened.at.presented;
            assert_eq!(published, 0);
            if variant == seed {
                let (reason, writes) = expected;
                assert_eq!(answer, Err(reason));
                assert_eq!(journaled, writes);
                eprintln!("{name}, {rows} retained labels: seed refused ({reason}), {elapsed:?}");
            } else {
                assert_eq!(answer, Ok(()));
                let sent = host.edit_work["records"] - records;
                let expected_records = if name == "frame-seed" { 6 } else { 1 };
                assert_eq!((sent, published, journaled), (expected_records, 0, 0));
                eprintln!("{name}, {rows} retained labels: {sent} record, {published} publications, {journaled} journal writes, {elapsed:?}");
            }
        }
        drop(host);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
#[ignore = "opens and refuses a frame on one real iOS simulator at a time"]
fn seeded_frame_refusal_is_not_an_open_success() {
    check_listener_seed(
        "frame-seed",
        include_str!("../tests/support/refused_frame.contract"),
        "ignores-open-frame-refusal",
        ("open succeeded without a frame", 1),
        |host| match host.send(Record::Open("/invalid".into())).result {
            Err(d)
                if d.message
                    .contains("navigationScroll `content` names 2 nodes") =>
            {
                Ok(())
            }
            Ok(Answered::Opened(Ok(_))) => Err("open succeeded without a frame"),
            other => panic!("unexpected frame answer: {other:?}"),
        },
    );
    let mut stderr = std::io::stderr();
    let _ = writeln!(stderr);
    let _ = writeln!(
        stderr,
        "seed refused: ignores-open-frame-refusal :: open without a frame"
    );
}

#[test]
#[ignore = "steps the resident clock on an owned iOS simulator"]
fn literal_turn_presents_after_a_platform_colour_refusal() {
    let scratch = caltrain::Scratch::new();
    let source = scratch.0.join("app");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("app.json"),
        r#"{"name":"Colour recovery","app":{"name":"Colour recovery","id":"colour-recovery"}}"#,
    )
    .unwrap();
    fs::write(
        source.join("app.contract"),
        r##"component App
  state step = 0
  derive ink = step == 0 ? "red" : step == 1 ? "-exact-fill" : "#123456"
  action tick
    step = step + 1
  task timer mount
    every(1000, tick)
  view
    text step == 0 ? "First literal" : step == 1 ? "Role turn" : "Later literal" color=ink
"##,
    )
    .unwrap();
    let mut host = scratch.launch_from("colour-recovery", &source).unwrap();
    let opened = host.send(Record::Open("/".into()));
    assert!(
        matches!(opened.result, Ok(Answered::Opened(Ok(_)))),
        "{opened:?}"
    );
    let observe = |host: &mut Ios, revision, texts: &[&str], colour| {
        let answer = host.send(Record::Texts(String::new()));
        assert!(
            matches!(answer.result, Ok(Answered::Texts(ref actual)) if actual == texts),
            "{answer:?}"
        );
        assert_eq!(
            answer.at,
            Revisions {
                applied: revision,
                presented: revision
            }
        );
        let nodes = host.presentation.as_array().unwrap();
        assert_eq!(nodes.len(), 1, "{nodes:?}");
        assert_eq!(nodes[0][2], serde_json::json!([texts[0]]));
        assert_eq!(nodes[0][3], colour);
    };
    let tick = |host: &mut Ios| {
        let answer = host.send(Record::Clock {
            by_ms: Some(1000.0),
        });
        assert!(
            matches!(answer.result, Ok(Answered::Clocked { .. })),
            "{answer:?}"
        );
    };
    observe(&mut host, 1, &["First literal"], "#ff0000ff");
    tick(&mut host);
    let refusal = concat!(
        "the scene cannot carry this colour space or platform role; ",
        "add its colour record before painting it"
    );
    observe(&mut host, 1, &["First literal", refusal], "#ff0000ff");
    tick(&mut host);
    observe(&mut host, 2, &["Later literal"], "#123456ff");
}

#[test]
#[ignore = "refuses cold and live opens on one real iOS simulator"]
fn a_refused_open_keeps_the_accepted_url() {
    let root = std::env::temp_dir().join(format!("ex-ios-open-{}", std::process::id()));
    let source = root.join("app");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("app.contract"),
        include_str!("../tests/support/refused_frame.contract"),
    )
    .unwrap();
    fs::write(
        source.join("app.json"),
        r#"{"name":"Fixture","app":{"name":"Fixture","id":"open-state"}}"#,
    )
    .unwrap();
    let mut host = Ios::launch("open-state", &source, &root).unwrap();
    let state = |host: &mut Ios| {
        let answer = host.send(Record::Url);
        let Ok(Answered::Url(url)) = answer.result else {
            panic!("{answer:?}")
        };
        url
    };
    let open = |host: &mut Ios, url: &str| host.send(Record::Open(url.into()));
    let check = |host: &mut Ios| {
        let cold = open(host, "/invalid");
        let cold_url = state(host);
        let accepted = open(host, "/");
        assert!(
            matches!(accepted.result, Ok(Answered::Opened(Ok(_)))),
            "{accepted:?}"
        );
        let Ok(Answered::Requests(before)) = host.send(Record::Requests).result else {
            panic!("the accepted route did not answer requests");
        };
        assert_eq!(before.len(), 1);
        let live = open(host, "/invalid");
        let live_url = state(host);
        for refused in [&cold, &live] {
            let d = refused.result.as_ref().unwrap_err();
            assert_eq!(d.id, "session.refused");
            assert!(
                d.message
                    .contains("navigationScroll `content` names 2 nodes"),
                "{d:?}"
            );
        }
        (cold_url, live_url, before.into_iter().next().unwrap())
    };
    let (cold, live, issued) = check(&mut host);
    assert!(cold.is_empty(), "a cold refusal boots {cold:?}");
    assert_eq!(live, "/", "a live refusal keeps the accepted route");
    let Ok(Answered::Requests(after)) = host.send(Record::Requests).result else {
        panic!("the restored route did not answer requests");
    };
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].capability, issued.capability);
    let delivered = host.send(Record::Reply {
        capability: issued.capability,
        reply: exact_session_host::Completion::Response {
            status: 200,
            headers: vec![],
            body: br#"{"text":"!"}"#.to_vec(),
        },
    });
    assert!(
        matches!(
            delivered.result,
            Ok(Answered::Replied(exact_session_host::Verdict::Accepted))
        ),
        "{delivered:?}"
    );
    let text = host.send(Record::Texts("ready".into()));
    assert!(
        matches!(text.result, Ok(Answered::Texts(ref texts)) if texts == &["Ready!"]),
        "{text:?}"
    );
    host.seed = "leaves-refused-open".into();
    host.send(Record::Relaunch).result.unwrap();
    let (cold, live, _) = check(&mut host);
    assert_eq!((cold.as_str(), live.as_str()), ("/invalid", "/invalid"));
    let mut stderr = std::io::stderr();
    let _ = writeln!(stderr);
    let _ = writeln!(
        stderr,
        "seed refused: leaves-refused-open :: routes advanced to /invalid"
    );
    drop(host);
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "checks absent input admission on one real iOS simulator at a time"]
fn seeded_missing_press_is_not_a_journal_event() {
    check_listener_seed(
        "inputs-seed",
        include_str!("../tests/support/native-input.contract"),
        "accepts-missing-press",
        ("missing press recorded as input", 1),
        |host| match host.send(Record::Press("missing".into())).result {
            Err(d) => {
                assert_eq!(d.id, "session.no-target");
                assert!(d.message.contains("press `missing`"));
                Ok(())
            }
            Ok(Answered::Input {
                verdict: exact_session_host::Verdict::Accepted,
                ..
            }) => Err("missing press recorded as input"),
            other => panic!("unexpected input answer: {other:?}"),
        },
    );
}

#[test]
#[ignore = "checks the name of a refused press on one real iOS simulator at a time"]
fn seeded_wrong_input_kind_is_not_an_absent_id() {
    check_listener_seed(
        "wrong-input-kind",
        include_str!("../tests/support/native-input.contract"),
        "mislabels-input-kind",
        ("present text called absent", 0),
        |host| {
            let error = host.send(Record::Press("count".into())).result.unwrap_err();
            assert!(error.message.contains("press `count`"));
            match error.id.as_str() {
                "session.refused" => Ok(()),
                "session.no-target" => Err("present text called absent"),
                other => panic!("unexpected input diagnostic: {other}"),
            }
        },
    );
}

#[test]
#[ignore = "presents and retries an open with a prior image completion on a real simulator"]
fn open_answers_for_its_own_frame() {
    let root = std::env::temp_dir().join(format!("ex-ios-open-frame-{}", std::process::id()));
    let app = root.join("app");
    fs::create_dir_all(app.join("assets")).unwrap();
    fs::copy(
        exact_apple_tool::root().join("apps/apple-images/assets/sample.png"),
        app.join("assets/sample.png"),
    )
    .unwrap();
    fs::write(
        app.join("app.contract"),
        include_str!("../tests/support/open-attribution.contract"),
    )
    .unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Fixture","app":{"name":"Fixture","id":"open-frame"}}"#,
    )
    .unwrap();
    let mut host = Ios::launch("open-frame", &app, &root).unwrap();
    let mut differences = Vec::new();
    for variant in [
        "",
        "previous-image-report",
        "open-frame-retry",
        "large-previous-image-report",
        "large-open-frame-retry",
        "misattributes-previous-image-report",
        "misattributes-open-frame-retry",
    ] {
        if !variant.is_empty() {
            host.seed = variant.into();
            host.send(Record::Relaunch).result.unwrap();
        }
        let home = host.send(Record::Open("/".into()));
        assert!(
            matches!(home.result, Ok(Answered::Opened(Ok(_)))),
            "{home:?}"
        );
        if variant.ends_with("previous-image-report") {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                host.send(Record::Revisions).result.unwrap();
                let proof: Value = serde_json::from_slice(
                    &fs::read(host.witness.with_extension("images.json")).unwrap(),
                )
                .unwrap();
                if proof
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|image| image["hasImage"] == true)
                {
                    break;
                }
                assert!(
                    Instant::now() < until,
                    "the previous page did not decode its asset"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let before = host.journal.len();
        let attempts = host
            .edit_work
            .get("open-publication-attempts")
            .copied()
            .unwrap_or(0);
        let size = if variant.starts_with("large-") {
            "large"
        } else {
            "small"
        };
        let detail = format!("/detail/{size}");
        let started = Instant::now();
        let answer = host.send(Record::Open(detail.clone()));
        let elapsed = started.elapsed();
        let attempts = host
            .edit_work
            .get("open-publication-attempts")
            .copied()
            .unwrap_or(0)
            - attempts;
        if variant.starts_with("misattributes-") {
            match answer.result {
                Err(d)
                    if d.id == "session.refused"
                        && if variant.ends_with("previous-image-report") {
                            d.message.contains("image size WrongSession")
                        } else {
                            d.message.contains("base")
                        } =>
                {
                    assert_eq!(host.journal.len(), before);
                    eprintln!(
                        "{variant} refused the good open: {} ({elapsed:?})",
                        d.message
                    );
                }
                other => differences.push(format!("{variant}: {other:?}")),
            }
        } else {
            match answer.result {
                Ok(Answered::Opened(Ok(url))) if url == detail => {
                    if !variant.is_empty() {
                        assert_eq!(
                            attempts,
                            if variant.ends_with("open-frame-retry") {
                                2
                            } else {
                                1
                            }
                        );
                    }
                    let content = host.send(Record::Texts("detail".into()));
                    if !matches!(content.result, Ok(Answered::Texts(ref texts)) if texts == &["Detail"])
                    {
                        differences.push(format!("{variant}: {content:?}"));
                    }
                    assert_eq!(host.journal.len(), before + 1);
                    eprintln!(
                        "{variant}: one accepted open, {attempts} measured attempts in {elapsed:?}"
                    );
                }
                other => differences.push(format!("{variant}: {other:?}")),
            }
        }
    }
    drop(host);
    fs::remove_dir_all(root).unwrap();
    assert!(differences.is_empty(), "{differences:#?}");
}

#[test]
#[ignore = "checks real UIKit sheet and alert dispatch and the former dispatch paths"]
fn dialog_input_uses_the_presented_control_and_its_delivery() {
    for rows in [8, 64] {
        let root =
            std::env::temp_dir().join(format!("ex-ios-dialog-input-{}-{rows}", std::process::id()));
        let app = root.join("app");
        fs::create_dir_all(&app).unwrap();
        let mut source = include_str!("../tests/support/dialog-input.contract").to_string();
        for row in 0..rows {
            source += &format!("      text \"Row {row}\"\n");
        }
        fs::write(app.join("app.contract"), source).unwrap();
        fs::write(
            app.join("app.json"),
            r#"{"name":"Fixture","app":{"name":"Fixture","id":"dialog-input"}}"#,
        )
        .unwrap();
        let mut host = Ios::launch("dialog-input", &app, &root).unwrap();
        for (seed, target) in [
            ("", "close-sheet"),
            ("sheet-through-alert", "close-sheet"),
            ("", "refuse-action"),
            ("last-alert-turn", "refuse-action"),
        ] {
            host.seed = seed.into();
            host.send(Record::Relaunch).result.unwrap();
            let opened = host.send(Record::Open("/".into()));
            assert!(
                matches!(opened.result, Ok(Answered::Opened(Ok(_)))),
                "{opened:?}"
            );
            let press = |host: &mut Ios, id: &str| host.send(Record::Press(id.into()));
            let show = if target == "close-sheet" {
                "open-sheet"
            } else {
                "open-alert"
            };
            let shown = press(&mut host, show);
            assert!(
                matches!(
                    shown.result,
                    Ok(Answered::Input {
                        verdict: exact_session_host::Verdict::Accepted,
                        ..
                    })
                ),
                "{shown:?}"
            );
            let count = |host: &Ios| {
                fs::read_to_string(&host.witness)
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
            };
            let before = count(&host);
            let started = Instant::now();
            let answer = press(&mut host, target);
            let elapsed = started.elapsed();
            let deliveries = count(&host) - before;
            use exact_session_host::Verdict;
            match (seed, target, answer.result) {
                (
                    "",
                    "close-sheet",
                    Ok(Answered::Input {
                        verdict: Verdict::Accepted,
                        ..
                    }),
                )
                | (
                    "",
                    "refuse-action",
                    Ok(Answered::Input {
                        verdict: Verdict::CommitRefused,
                        ..
                    }),
                )
                | (
                    "last-alert-turn",
                    _,
                    Ok(Answered::Input {
                        verdict: Verdict::Accepted,
                        ..
                    }),
                ) => {
                    assert_eq!(deliveries, 2, "one activation and its separate close event");
                    let status = host.send(Record::Texts("status".into()));
                    assert!(
                        matches!(status.result, Ok(Answered::Texts(ref texts)) if texts == &["Closed 1"]),
                        "{status:?}"
                    );
                }
                ("sheet-through-alert", _, Err(d)) => {
                    assert!(
                        d.message.contains("alert action is disabled or retired"),
                        "{d:?}"
                    );
                    assert_eq!(deliveries, 0);
                }
                (_, _, other) => panic!("{seed} {target} with {rows} rows: {other:?}"),
            }
            eprintln!("{seed} {target}, {rows} rows: {deliveries} native deliveries, {elapsed:?}");
        }
        drop(host);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
#[ignore = "checks point admission and focus changes on an iOS simulator"]
fn targeted_native_input_rejects_a_lost_hit() {
    crate::control_session_tests::resident_type_preserves_readonly_marked_text();
    crate::control_session_tests::resident_change_only_field_commits_on_blur();
    crate::control_session_tests::resident_type_obeys_the_field_policy_before_mutating();
    for rows in [8, 64] {
        let root = std::env::temp_dir().join(format!("ex-ios-hit-{}-{rows}", std::process::id()));
        let app = root.join("app");
        fs::create_dir_all(&app).unwrap();
        let mut source = include_str!("../tests/support/covered-input.contract").to_owned();
        for i in 0..rows {
            source += &format!("      text \"Row {i}\"\n");
        }
        fs::write(app.join("app.contract"), source).unwrap();
        fs::write(
            app.join("app.json"),
            r#"{"name":"Fixture","app":{"name":"Fixture","id":"input-hit"}}"#,
        )
        .unwrap();
        let mut host = Ios::launch("input-hit", &app, &root).unwrap();
        for variant in [
            "",
            "ignores-input-hit",
            "focus-obstruction",
            "ignores-focus-obstruction",
        ] {
            host.seed = variant.into();
            host.send(Record::Relaunch).result.unwrap();
            let opened = host.send(Record::Open("/".into()));
            assert!(
                matches!(opened.result, Ok(Answered::Opened(Ok(_)))),
                "{opened:?}"
            );
            if variant.ends_with("focus-obstruction") {
                let uncovered = host.send(Record::Press("uncover".into()));
                assert!(
                    matches!(
                        uncovered.result,
                        Ok(Answered::Input {
                            verdict: exact_session_host::Verdict::Accepted,
                            ..
                        })
                    ),
                    "{uncovered:?}"
                );
            }
            let before = host.journal.len();
            let started = Instant::now();
            let typed = host.send(Record::Type {
                test_id: "field".into(),
                text: "Changed".into(),
            });
            let typed_time = started.elapsed();
            let seeded = variant.starts_with("ignores-");
            if seeded {
                assert!(
                    matches!(
                        typed.result,
                        Ok(Answered::Input {
                            verdict: exact_session_host::Verdict::Accepted,
                            ..
                        })
                    ),
                    "{typed:?}"
                );
            } else {
                let error = typed.result.unwrap_err();
                let expected = if variant.is_empty() {
                    "enable and reveal"
                } else {
                    "lost its hit target"
                };
                assert!(error.message.contains(expected), "{error:?}");
            }
            let scrolled = if variant.ends_with("focus-obstruction") {
                false
            } else {
                let started = Instant::now();
                let scroll = host.send(Record::Scroll {
                    test_id: "list".into(),
                    motion: exact_session_host::ScrollMotion::End,
                });
                eprintln!("{rows} rows, {variant} scroll: {:?}", started.elapsed());
                if seeded {
                    assert!(
                        matches!(scroll.result, Ok(Answered::Scrolled { position, .. }) if position.offset > 0.),
                        "{scroll:?}"
                    );
                    true
                } else {
                    assert!(scroll
                        .result
                        .unwrap_err()
                        .message
                        .contains("enable and reveal"));
                    false
                }
            };
            assert_eq!(
                host.journal.len() - before,
                usize::from(seeded) + usize::from(scrolled)
            );
            let expected = if seeded { "Changed" } else { "Initial" };
            let shown = host.send(Record::Texts("draft".into()));
            assert!(
                matches!(shown.result, Ok(Answered::Texts(ref text)) if text == &[expected]),
                "{shown:?}"
            );
            if variant == "ignores-input-hit" {
                let mut stderr = std::io::stderr();
                let _ = writeln!(stderr);
                let _ = writeln!(
                    stderr,
                    "seed refused: ignores-input-hit :: hit check bypassed"
                );
            }
            eprintln!("{rows} rows, {variant} type: {typed_time:?}");
        }
        drop(host);
        fs::remove_dir_all(root).unwrap();
    }
}
