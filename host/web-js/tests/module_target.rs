use std::path::Path;
use std::process::Command;

#[test]
fn web_js_inlines_source_and_names_the_use_in_a_compiled_component_refusal() {
    let dir =
        std::env::temp_dir().join(format!("exact-web-component-target-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let source = dir.join("app.contract");
    std::fs::write(&source, "component App\n  view\n    column\n      Badge(label=\"a\")\n      Badge(label=\"b\")\ncomponent Badge\n  props\n    label: string\n  view\n    text label\n").unwrap();
    let compiled = contract::compile_path(&source).unwrap();
    assert_eq!(compiled.component_uses.len(), 2);
    let encoded = dir.join("app.plan");
    std::fs::write(&encoded, compiled.encode()).unwrap();

    let mut failures = Vec::new();
    for (mode, flags) in [
        ("release", &[][..]),
        ("development", &["--sites", "--dev-reload"][..]),
    ] {
        let out = dir.join(mode);
        let build = |input: &Path| {
            Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
                .arg("js")
                .arg(input)
                .arg("-o")
                .arg(&out)
                .args(flags)
                .output()
                .unwrap()
        };
        let output = build(&source);
        if !output.status.success() {
            failures.push(format!("{mode} source: {output:?}"));
            continue;
        }
        let plan_bytes = std::fs::read(out.join("app.plan")).unwrap();
        let js = std::fs::read(out.join("app.js")).unwrap();
        let plan = exact_plan::Plan::decode(&plan_bytes).unwrap();
        if !plan.component_defs.is_empty() || plan.nodes.len() != 3 {
            failures.push(format!(
                "{mode}: expected an inline root with two text nodes"
            ));
        }
        let denied = build(&encoded);
        let stderr = String::from_utf8_lossy(&denied.stderr);
        if denied.status.code() != Some(1)
            || !stderr.contains("component `Badge` at component use 0")
            || !stderr.contains("Rebuild for web from Contract source")
            || std::fs::read(out.join("app.js")).unwrap() != js
            || std::fs::read(out.join("app.plan")).unwrap() != plan_bytes
        {
            failures.push(format!("{mode} compiled plan: {denied:?}"));
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn web_js_refuses_the_same_package_use_from_source_and_encoded_plan() {
    let dir = std::env::temp_dir().join(format!("exact-web-module-target-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let result = run(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    result.unwrap();
}

fn run(dir: &Path) -> Result<(), String> {
    let source = dir.join("app.contract");
    let fixture = contract::root::sdk_root()
        .join("contract/cli/tests/fixtures/standard_modules/local-auth.contract");
    std::fs::copy(fixture, &source).unwrap();
    let (plan, map) = contract::compile_path_all(&source, true).unwrap();
    let bytes = plan.encode();
    let encoded = dir.join("app.plan");
    std::fs::write(&encoded, &bytes).unwrap();
    let map = map.unwrap();
    let sidecar = contract::module_plan_map(&plan, &bytes, &map, false).unwrap();
    std::fs::write(dir.join("app.plan.map.json"), sidecar).unwrap();

    let mut failures = Vec::new();
    for input in [&source, &encoded] {
        let out = dir.join("out");
        let output = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
            .arg("js")
            .arg(input)
            .arg("-o")
            .arg(&out)
            .arg("--dev-reload")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.code() != Some(1)
            || out.exists()
            || !stderr.contains("app.contract:2:")
            || !stderr.contains("contract-module-target-unsupported")
            || (input == &source) != stderr.contains("use authenticate")
        {
            failures.push(format!("{}: {output:?}\n{stderr}", input.display()));
        }
    }
    let unrelated = dir.join("unrelated.txt");
    std::fs::write(&unrelated, "private-marker\nprivate-marker\n").unwrap();
    let mut edited: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("app.plan.map.json")).unwrap()).unwrap();
    edited["moduleUses"]["authenticate"][0] = serde_json::json!(unrelated);
    std::fs::write(dir.join("app.plan.map.json"), edited.to_string()).unwrap();
    let result = web(&encoded, &dir.join("out"));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("unrelated.txt:2:") && !stderr.contains("private-marker"),
        "{stderr}"
    );
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

#[test]
fn a_source_error_keeps_the_development_watch_inputs() {
    let dir = std::env::temp_dir().join(format!("exact-web-module-watch-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let source = dir.join("app.contract");
    std::fs::write(
        &source,
        r#"use absent from "./absent.contract"
component App
  view
    text "Watch"
"#,
    )
    .unwrap();
    let out = dir.join("out");
    let result = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
        .arg("js")
        .arg(source)
        .arg("-o")
        .arg(&out)
        .arg("--dev-reload")
        .output()
        .unwrap();
    let inputs = std::fs::read_to_string(out.join("dev-sources.json"));
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(inputs.unwrap().contains("absent.contract"));
}

fn web(input: &Path, out: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
        .arg("js")
        .arg(input)
        .arg("-o")
        .arg(out)
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn encoded_web_admits_only_the_declaration_selected_at_compile() {
    let dir = std::env::temp_dir().join(format!("exact-web-override-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let run = || {
        let source = dir.join("app.contract");
        std::fs::write(
            &source,
            include_str!(
                "../../../contract/cli/tests/fixtures/standard_modules/clipboard.contract"
            ),
        )
        .unwrap();
        let mut declaration: serde_json::Value = serde_json::from_str(include_str!(
            "../../../modules/registry/declarations/clipboard.json"
        ))
        .unwrap();
        let package = declaration["name"].as_str().unwrap().to_owned();
        declaration["targetRefusals"]["web"] = serde_json::json!("Clipboard override refuses web");
        let workspace = dir.join("packages/clipboard");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("exact.json"), declaration.to_string()).unwrap();
        std::fs::write(
            workspace.join("package.json"),
            serde_json::json!({"name": package, "exports": "./exact.json"}).to_string(),
        )
        .unwrap();
        std::fs::write(
            dir.join("package.json"),
            serde_json::json!({"workspaces": ["packages/*"], "dependencies": { (package.clone()): "workspace:*" }}).to_string(),
        )
        .unwrap();
        let link = dir.join("node_modules").join(package);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&workspace, &link).unwrap();
        let (plan, map) = contract::compile_path_all(&source, true).unwrap();
        let bytes = plan.encode();
        let encoded = dir.join("app.plan");
        std::fs::write(&encoded, &bytes).unwrap();
        std::fs::write(
            dir.join("app.plan.map.json"),
            contract::module_plan_map(&plan, &bytes, &map.unwrap(), false).unwrap(),
        )
        .unwrap();
        let out = dir.join("out");
        for input in [&source, &encoded] {
            let result = web(input, &out);
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert_eq!(result.status.code(), Some(1), "{stderr}");
            assert!(
                stderr.contains("contract-module-target-unsupported")
                    && stderr.contains("Clipboard override refuses web"),
                "{stderr}"
            );
        }
        std::fs::remove_file(link).unwrap();
        let result = web(&encoded, &out);
        assert_eq!(result.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("contract-use-standard-unavailable")
        );
        assert!(!out.exists());
    };
    let result = std::panic::catch_unwind(run);
    std::fs::remove_dir_all(dir).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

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
    std::fs::create_dir(&dir).unwrap();
    let plan = contract::compile("shape Profile\n  subject: string\nsource whoAmI() as shape Profile\n  url \"https://example.test/me\"\n  header \"Authorization\" \"Bearer test\"\ncomponent App\n  state ids = [\"one\"]\n  resource profile = whoAmI() as shape Profile else empty(subject=\"\")\n  resource notes = notesFor(profile.subject) as shape Profile else empty(subject=\"\")\n  resource publicNote = publicNotes() as shape Profile else empty(subject=\"\")\n  resource details = detailFor(profile.subject, x) for x in ids as shape string\n  view\n    text profile.subject + notes.subject + publicNote.subject + details.join(\",\")\n").unwrap();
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
        let over = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
            .arg("js")
            .arg(&held)
            .arg("-o")
            .arg(held.parent().unwrap())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&over.stderr);
        if over.status.success()
            || !said.contains(&format!("output directory's {name} is the input plan"))
            || std::fs::read(&held).unwrap() != input
            || std::fs::read_dir(held.parent().unwrap()).unwrap().count() != 1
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
    failures.extend(packaged_without(&dir, &encoded, SUBJECT));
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
fn packaged_without(app: &Path, plan: &Path, private: &str) -> Vec<String> {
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
        "assets": [],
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
    std::fs::copy(app.join("index.html"), clean.join("index.html")).unwrap();
    let envelope =
        serde_json::json!({ "exact": 1, "plan": card(&clean.join("app.plan")), "assets": [] });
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
