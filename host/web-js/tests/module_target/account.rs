use std::path::Path;
use std::process::Command;

#[test]
fn inline_web_js_validates_required_account_manifest_before_emitting() {
    let dir = std::env::temp_dir().join(format!("exact-web-account-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let source = dir.join("app.contract");
    std::fs::write(&source, "shape Account\n  state: string\ncomponent App\n  resource account = exactAccount() as shape Account\n  view\n    text account.state\n").unwrap();
    for (mode, flags) in [
        ("release", &[][..]),
        ("development", &["--sites", "--dev-reload"][..]),
    ] {
        let out = dir.join(mode);
        let result = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
            .arg("js")
            .arg(&source)
            .arg("-o")
            .arg(&out)
            .args(flags)
            .output()
            .unwrap();
        assert!(!result.status.success());
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains("app-auth-required") && stderr.contains("exactAccount"),
            "{stderr}"
        );
        assert!(!out.join("app.js").exists());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn web_js_refuses_manifest_only_pkce_from_the_source_or_explicit_app() {
    let dir = std::env::temp_dir().join(format!("exact-web-pkce-{}", std::process::id()));
    let explicit = dir.join("explicit");
    std::fs::create_dir_all(&explicit).unwrap();
    let source = dir.join("app.contract");
    std::fs::write(&source, "component App\n  view\n    text \"Hello\"\n").unwrap();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../contract/tests/fixtures/account/app.json");
    for (app, flags) in [
        (&dir, &[][..]),
        (&explicit, &["--app", explicit.to_str().unwrap()][..]),
    ] {
        let declared = app.join("app.json");
        std::fs::copy(&fixture, &declared).unwrap();
        for mode in [&[][..], &["--sites", "--dev-reload"][..]] {
            let out = app.join("web");
            let result = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
                .arg("js")
                .arg(&source)
                .arg("-o")
                .arg(&out)
                .args(flags)
                .args(mode)
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(!result.status.success());
            assert!(
                stderr.contains("`auth`: account sign-in is not yet supported on the web target"),
                "{stderr}"
            );
            assert!(!out.exists());
        }
        std::fs::remove_file(declared).unwrap();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn precompiled_web_plans_cannot_hide_account_calls_by_omitting_signatures() {
    let root =
        std::env::temp_dir().join(format!("exact-web-account-bytecode-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let resource = "shape Account\n  state: string\ncomponent App\n  resource account = exactAccount() as shape Account\n  view\n    text account.state\n";
    let send = |name| {
        format!("shape Attempt\n  ok: bool\ncomponent App\n  mutation attempt as shape Attempt\n  action sign\n    send attempt = {name}()\n  view\n    button \"Sign\" press=sign\n")
    };
    for (name, source, forged_send) in [
        ("exactAccount", resource.to_owned(), false),
        ("exactAccount", send("exactSignIn"), true),
        ("exactSignIn", send("exactSignIn"), false),
        ("exactSignOut", send("exactSignOut"), false),
    ] {
        let mut plan = contract::compile(&source).unwrap();
        assert!(!plan.sources.is_empty());
        plan.sources.clear();
        if forged_send {
            let id = plan
                .strings
                .iter()
                .position(|name| name == "exactSignIn")
                .unwrap();
            plan.strings.set(id, "exactAccount");
        }
        let bytes = plan.encode();
        assert!(exact_plan::Plan::decode(&bytes).unwrap().sources.is_empty());
        let input = root.join(format!("{name}.plan"));
        std::fs::write(&input, bytes).unwrap();
        for (mode, flags) in [
            ("release", &[][..]),
            ("development", &["--sites", "--dev-reload"][..]),
        ] {
            let out = root.join(mode);
            let result = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
                .arg("js")
                .arg(&input)
                .arg("-o")
                .arg(&out)
                .args(flags)
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert_eq!(result.status.code(), Some(1), "{stderr}");
            assert!(
                stderr.contains(&format!("cannot answer `{name}`")),
                "{stderr}"
            );
            assert!(!out.exists());
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// A precompiled plan baked with one account's answers (a credentialed
/// profile and notes that read it; a list over it has no bake) publishes none
/// of them: not in the compiler's output, not in the distribution the web
/// build packages. The page leaves those answers, the list's elements with
/// them, out of its checkpoint and never seeds them from one; the public
/// answer is emitted, packaged and checkpointed as before.
#[test]
fn account_answers_leave_precompiled_web_output_and_the_page_checkpoint() {
    use exact_plan::{ResourcesId, Value};
    const SUBJECT: &str = "subject-of-account-a";
    let dir = std::env::temp_dir().join(format!("exact-web-baked-account-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.json"),
        r#"{"name":"Account","app":{"id":"test.account","name":"Account"}}"#,
    )
    .unwrap();
    let contract_path = dir.join("app.contract");
    std::fs::write(
        &contract_path,
        "shape Profile\n  subject: string\nsource whoAmI() as shape Profile\n  url \"https://example.test/me\"\n  header \"Authorization\" \"Bearer test\"\ncomponent App\n  state ids = [\"one\"]\n  resource profile = whoAmI() as shape Profile else empty(subject=\"\")\n  resource notes = notesFor(profile.subject) as shape Profile else empty(subject=\"\")\n  resource publicNote = publicNotes() as shape Profile else empty(subject=\"\")\n  resource details = detailFor(profile.subject, x) for x in ids as shape string\n  view\n    text profile.subject + notes.subject + publicNote.subject + details.join(\",\")\n",
    )
    .unwrap();
    let (plan, map) = contract::compile_web_source_captured(&contract_path, Some(&dir), true, None)
        .0
        .unwrap();
    let map = map.expect("source compile produces a source map");
    let mut b = exact_plan::builder::PlanBuilder::from_plan(plan);
    let record = |value| Value::record(vec![Value::str(value)]);
    for (i, value, args) in [
        (0, record(SUBJECT), vec![]),
        (1, record(SUBJECT), vec![Value::str(SUBJECT)]),
        (2, record("everyone"), vec![]),
    ] {
        b.set_resource_initial(ResourcesId(i), &value);
        b.set_resource_initial_args(ResourcesId(i), &args);
    }
    let baked = b.finish().unwrap();
    let scoped: Vec<_> = (baked.resource_sources().iter())
        .map(|source| source.account_scoped())
        .collect();
    assert_eq!(scoped, [true, true, false, true]);
    assert!(baked.resource_each(&baked.resources[3]).is_some());
    let holds = |bytes: &[u8], text: &str| bytes.windows(text.len()).any(|w| w == text.as_bytes());
    let encoded = dir.join("app.plan");
    let input = baked.encode();
    std::fs::write(&encoded, &input).unwrap();
    std::fs::write(
        contract::package_admission_path(&encoded),
        contract::saved_package_admission(&input, &map, None),
    )
    .unwrap();
    assert!(holds(&input, SUBJECT));
    let mut failures = Vec::new();
    for (mode, flags) in [
        ("release", &[][..]),
        ("development", &["--sites", "--dev-reload"][..]),
    ] {
        let out = dir.join(mode);
        let result = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
            .arg("js")
            .arg(&encoded)
            .arg("-o")
            .arg(&out)
            .args(flags)
            .output()
            .unwrap();
        if !result.status.success() {
            failures.push(format!("{mode}: {result:?}"));
            continue;
        }
        for entry in std::fs::read_dir(&out).unwrap() {
            let path = entry.unwrap().path();
            if holds(&std::fs::read(&path).unwrap(), SUBJECT) {
                failures.push(format!(
                    "{mode}: {} holds the account's answer",
                    path.display()
                ));
            }
        }
        let written = std::fs::read(out.join("app.plan")).unwrap();
        let sanitized = exact_plan::Plan::decode(&written).unwrap();
        let initial = |i: usize| sanitized.bytes(sanitized.resources[i].initial).len();
        if !holds(&written, "everyone") || (initial(0), initial(1)) != (0, 0) {
            failures.push(format!(
                "{mode}: app.plan keeps account answers or lost the public one"
            ));
        }
        // A directly rendered sanitized plan publishes its matching admission
        // sidecar so the sanitized output can be replayed cleanly.
        let replayed = dir.join(format!("{mode}-replay"));
        let replay = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
            .arg("js")
            .arg(out.join("app.plan"))
            .arg("-o")
            .arg(&replayed)
            .arg("--app")
            .arg(&dir)
            .output()
            .unwrap();
        if !replay.status.success() {
            failures.push(format!("{mode} replay: {replay:?}"));
        }
        let js = std::fs::read_to_string(out.join("app.js")).unwrap();
        let marked = |i: usize| js.contains(&format!("r_{i}.r.account=true;"));
        let unkept = |name: &str| js.contains(&format!("checkpoint().kept?.delete(\"{name}\");"));
        // A development reload carries none of them (checkpoint.js
        // `devResource`'s `account`): the two account rows a reload could
        // carry pass it, and no other row does.
        let flagged = |i: usize| js.contains(&format!(",0,1);r_{i}.r.account=true;"));
        let reloads = if mode == "development" { 2 } else { 0 };
        if js.matches(",0,1);").count() != reloads || (reloads > 0 && !(flagged(0) && flagged(1))) {
            failures.push(format!("{mode}: the reload's account flag: {js}"));
        }
        if !js.contains("everyone")
            || !(marked(0) && marked(1) && !marked(2) && marked(3))
            || !(unkept("profile") && unkept("notes") && !unkept("publicNote") && unkept("details"))
        {
            failures.push(format!("{mode}: {js}"));
        }
    }
    // The compiler writes its own `app.plan` and `app.bind.plan`, so it
    // refuses an output directory where either is the plan it reads, before
    // writing anything, and leaves that plan as it was.
    for name in ["app.plan", "app.bind.plan"] {
        let held = dir.join("over").join(name);
        std::fs::create_dir_all(held.parent().unwrap()).unwrap();
        std::fs::write(&held, &input).unwrap();
        std::fs::write(
            contract::package_admission_path(&held),
            contract::saved_package_admission(&input, &map, None),
        )
        .unwrap();
        let over = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
            .arg("js")
            .arg(&held)
            .arg("-o")
            .arg(held.parent().unwrap())
            .arg("--app")
            .arg(&dir)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&over.stderr);
        if over.status.success()
            || !said.contains(&format!("output directory's {name} is the input plan"))
            || std::fs::read(&held).unwrap() != input
            || std::fs::read_dir(held.parent().unwrap()).unwrap().count() != 2
        {
            failures.push(format!("over its input as {name}: {over:?}"));
        }
        std::fs::remove_dir_all(held.parent().unwrap()).unwrap();
    }
    // An output `app.plan` that is another name for the input (a hard link)
    // is replaced, and the input keeps its bytes.
    let linked = dir.join("linked");
    std::fs::create_dir_all(&linked).unwrap();
    std::fs::hard_link(&encoded, linked.join("app.plan")).unwrap();
    let beside = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
        .arg("js")
        .arg(&encoded)
        .arg("-o")
        .arg(&linked)
        .output()
        .unwrap();
    let replaced = std::fs::read(linked.join("app.plan")).unwrap();
    if !beside.status.success()
        || std::fs::read(&encoded).unwrap() != input
        || holds(&replaced, SUBJECT)
    {
        failures.push(format!("a hard link to its input: {beside:?}"));
    }
    failures.extend(packaged_without(&dir, &encoded, &map, SUBJECT));
    std::fs::remove_dir_all(dir).unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The command that runs Bun.
fn bun() -> Command {
    Command::new(std::env::var_os("BUN").unwrap_or_else(|| "bun".into()))
}

/// The SHA-256 of the file at `path`, in lowercase hex, as an envelope's card states it.
fn sha256(path: &Path) -> String {
    let script = "console.log(new Bun.CryptoHasher('sha256').update(require('fs').readFileSync(process.argv[1])).digest('hex'))";
    let out = bun().args(["-e", script]).arg(path).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().into()
}

/// What `host/web-js/build.mjs` packages from the precompiled plan `plan` of
/// the app at `app`, for a development and a production root, over a bake
/// whose envelope and update stream hold the plan: each file holding
/// `private`, a packaged plan that is not the compiler's, a production
/// envelope whose plan card is not the packaged plan's, and an update stream
/// carried rather than refused.
fn packaged_without(
    app: &Path,
    plan: &Path,
    map: &contract::SourceMap,
    private: &str,
) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Account","app":{"id":"test.account","name":"Account"}}"#,
    )
    .unwrap();
    // The production root carries the bake's head links from its page, its
    // envelope, and its auth pages under `.exact/`.
    std::fs::write(app.join("index.html"), "<!doctype html>\n").unwrap();
    let card = |path: &Path| {
        let bytes = std::fs::metadata(path).unwrap().len();
        serde_json::json!({ "url": "./app.plan", "sha256": sha256(path), "bytes": bytes })
    };
    let envelope = serde_json::json!({
        "exact": 1,
        "app": { "id": "test.account", "name": "Account" },
        "plan": card(plan),
    });
    std::fs::write(app.join("exact.json"), envelope.to_string()).unwrap();
    std::fs::create_dir_all(app.join(".exact/auth")).unwrap();
    std::fs::write(app.join(".exact/auth/client.json"), "{}\n").unwrap();
    let build = |plan: &Path, dist: &Path, flags: &[&str]| {
        bun()
            .arg("host/web-js/build.mjs")
            .arg("account")
            .arg("--plan")
            .arg(plan)
            .arg("--out")
            .arg(dist)
            .args(["--render", "none"])
            .args(flags)
            .current_dir(&root)
            .env("EXACT_APP_DIR", app)
            .env("EXACT_WEB_COMPILER", env!("CARGO_BIN_EXE_exact-web-js"))
            .output()
            .unwrap()
    };
    let mut failures = Vec::new();
    // Each file under `dist` that holds `private`, as failures; the count of files.
    let scan = |mode: &str, dist: &Path, failures: &mut Vec<String>| {
        let mut files = 0;
        let mut stack = vec![dist.to_path_buf()];
        while let Some(at) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&at) else {
                continue;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                files += 1;
                let bytes = std::fs::read(&path).unwrap();
                if bytes
                    .windows(private.len())
                    .any(|w| w == private.as_bytes())
                {
                    failures.push(format!(
                        "{mode}: {} holds the account's answer",
                        path.display()
                    ));
                }
            }
        }
        files
    };
    for (mode, flags) in [("dev", &[][..]), ("production", &["--production"][..])] {
        let dist = app.join(format!("dist-{mode}"));
        let built = build(plan, &dist, flags);
        if !built.status.success() {
            failures.push(format!("{mode} build: {built:?}"));
            continue;
        }
        let files = scan(mode, &dist, &mut failures);
        let packaged = std::fs::read(dist.join("app.plan")).unwrap();
        if files < 10 || packaged != std::fs::read(dist.join(".gen/app.plan")).unwrap() {
            failures.push(format!(
                "{mode}: {files} files; app.plan is not the compiler's"
            ));
        }
        if mode == "production" {
            let published: serde_json::Value =
                serde_json::from_slice(&std::fs::read(dist.join("exact.json")).unwrap()).unwrap();
            if published["plan"] != card(&dist.join("app.plan")) {
                failures.push(format!(
                    "{mode}: exact.json states another plan: {published}"
                ));
            }
        }
    }
    // An update stream's blob holds a plan with the account's answers: a
    // production root refuses it before publishing anything, both over that
    // plan and over a later bake whose own plan is already clean.
    let clean = app.join("clean");
    std::fs::create_dir_all(&clean).unwrap();
    std::fs::copy(app.join("dist-production/app.plan"), clean.join("app.plan")).unwrap();
    let clean_bytes = std::fs::read(clean.join("app.plan")).unwrap();
    std::fs::write(
        contract::package_admission_path(&clean.join("app.plan")),
        contract::saved_package_admission(&clean_bytes, map, None),
    )
    .unwrap();
    std::fs::copy(app.join("index.html"), clean.join("index.html")).unwrap();
    let envelope = serde_json::json!({ "exact": 1, "plan": card(&clean.join("app.plan")) });
    std::fs::write(clean.join("exact.json"), envelope.to_string()).unwrap();
    // The clean bake's plan is the one the compiler packages from it.
    let dist = clean.join("dist-dev");
    let built = build(&clean.join("app.plan"), &dist, &[]);
    let packaged = std::fs::read(dist.join("app.plan")).ok();
    if !built.status.success() || packaged != std::fs::read(clean.join("app.plan")).ok() {
        failures.push(format!("the clean bake's plan is not clean: {built:?}"));
    }
    for (bake, input) in [(app, plan), (&*clean, &*clean.join("app.plan"))] {
        let blobs = bake.join(".exact/blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::copy(plan, blobs.join(sha256(plan))).unwrap();
        let dist = bake.join("dist-streams");
        let refused = build(input, &dist, &["--production"]);
        let said = String::from_utf8_lossy(&refused.stderr);
        if refused.status.success() || !said.contains("[web-plan-update-streams]") || dist.exists()
        {
            failures.push(format!(
                "update streams of {}: {refused:?}",
                input.display()
            ));
        }
        scan("update streams", &dist, &mut failures);
        std::fs::remove_dir_all(bake.join(".exact")).unwrap();
    }
    failures
}

#[test]
fn web_js_refuses_generated_shell_manifest_pkce() {
    let dir = std::env::temp_dir().join(format!("exact-web-shell-pkce-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".shells")).unwrap();
    let app_json = dir.join("app.json");
    std::fs::write(
        &app_json,
        r#"{"name":"Plain","app":{"id":"test.plain","name":"Plain"}}"#,
    )
    .unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../contract/tests/fixtures/account/app.json");
    std::fs::copy(&fixture, dir.join(".shells/app.json")).unwrap();
    std::fs::write(dir.join(".shells/app-source.sha256"), sha256(&app_json)).unwrap();
    let source = dir.join("app.contract");
    std::fs::write(&source, "component App\n  view\n    text \"Hello\"\n").unwrap();
    for mode in [&[][..], &["--sites", "--dev-reload"][..]] {
        let out = dir.join("web");
        let result = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
            .arg("js")
            .arg(&source)
            .arg("-o")
            .arg(&out)
            .args(mode)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success(), "{stderr}");
        assert!(
            stderr.contains("`auth`: account sign-in is not yet supported on the web target"),
            "{stderr}"
        );
        assert!(!out.exists());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saved_bake_refuses_carried_watch_plan_with_account_answers() {
    use exact_plan::{ResourcesId, Value};
    const SUBJECT: &str = "watch-account-secret";
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("exact-web-watch-account-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("plans")).unwrap();
    std::fs::write(
        dir.join("app.json"),
        r#"{"name":"WatchAccount","app":{"id":"test.watchaccount","name":"WatchAccount"},"watch":{"source":"watch.contract","component":"WatchApp"}}"#,
    )
    .unwrap();
    let app_contract = dir.join("app.contract");
    std::fs::write(&app_contract, "component App\n  view\n    text \"Clean\"\n").unwrap();
    let watch_contract = dir.join("watch.contract");
    std::fs::write(
        &watch_contract,
        "shape Profile\n  subject: string\nsource whoAmI() as shape Profile\n  url \"https://example.test/me\"\n  header \"Authorization\" \"Bearer test\"\ncomponent WatchApp\n  resource profile = whoAmI() as shape Profile else empty(subject=\"\")\n  view\n    text profile.subject\n",
    )
    .unwrap();
    let (app_plan, app_map) =
        contract::compile_web_source_captured(&app_contract, Some(&dir), true, None)
            .0
            .unwrap();
    let app_map = app_map.expect("app compile produces a source map");
    let app_bytes = app_plan.encode();
    let app_plan_path = dir.join("app.plan");
    std::fs::write(&app_plan_path, &app_bytes).unwrap();
    std::fs::write(
        contract::package_admission_path(&app_plan_path),
        contract::saved_package_admission(&app_bytes, &app_map, None),
    )
    .unwrap();

    let (watch_plan, watch_map) =
        contract::compile_web_source_captured(&watch_contract, Some(&dir), true, None)
            .0
            .unwrap();
    let watch_map = watch_map.expect("watch compile produces a source map");
    let mut b = exact_plan::builder::PlanBuilder::from_plan(watch_plan);
    b.set_resource_initial(ResourcesId(0), &Value::record(vec![Value::str(SUBJECT)]));
    b.set_resource_initial_args(ResourcesId(0), &[]);
    let baked_watch = b.finish().unwrap().encode();
    let watch_plan_path = dir.join("plans/watch.plan");
    std::fs::write(&watch_plan_path, &baked_watch).unwrap();
    let mut watch_sidecar: serde_json::Value = serde_json::from_str(
        &contract::saved_package_admission(&baked_watch, &watch_map, None),
    )
    .unwrap();
    watch_sidecar["role"] = "watch".into();
    std::fs::write(
        contract::package_admission_path(&watch_plan_path),
        watch_sidecar.to_string(),
    )
    .unwrap();

    std::fs::write(dir.join("index.html"), "<!doctype html>\n").unwrap();
    let envelope = serde_json::json!({
        "exact": 1,
        "app": { "id": "test.watchaccount", "name": "WatchAccount" },
        "plan": {
            "url": "./app.plan",
            "sha256": sha256(&app_plan_path),
            "bytes": app_bytes.len(),
        },
    });
    std::fs::write(dir.join("exact.json"), envelope.to_string()).unwrap();

    let dist = dir.join("dist-production");
    let refused = bun()
        .arg("host/web-js/build.mjs")
        .arg("watchaccount")
        .arg("--plan")
        .arg(&app_plan_path)
        .arg("--out")
        .arg(&dist)
        .args(["--render", "none", "--production"])
        .current_dir(&root)
        .env("EXACT_APP_DIR", &dir)
        .env("EXACT_WEB_COMPILER", env!("CARGO_BIN_EXE_exact-web-js"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        stderr.contains("web-plan-account-answers"),
        "expected carried watch plan account refusal, got: {stderr}"
    );
    assert!(!dist.exists());
    std::fs::remove_dir_all(dir).unwrap();
}
